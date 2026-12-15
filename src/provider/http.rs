//! Requests to a service, and what its answers mean: the same for every provider.

use std::time::Duration;

use serde_json::Value;
use trunk_recorder_plugin::http::Failure as Status;

use super::{Failure, Then};

/// A long call takes a service a while.
const TIMEOUT: Duration = Duration::from_secs(120);

pub struct Http(ureq::Agent);

impl Default for Http {
    fn default() -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .timeout_connect(Some(Duration::from_secs(15)))
            // An error's body says what's wrong.
            .http_status_as_error(false)
            .user_agent(concat!("trunk-pro-transcribe/", env!("CARGO_PKG_VERSION")))
            .build();
        Http(config.into())
    }
}

impl Http {
    /// POST `body`; the JSON it answers.
    pub fn post(&self, url: &str, query: &[(String, String)], headers: &[(&str, &str)], body: &[u8]) -> Result<Value, Failure> {
        let mut r = self.0.post(url).query_pairs(query.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        answer(r.send(body))
    }

    pub fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Value, Failure> {
        let mut r = self.0.get(url);
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        answer(r.call())
    }
}

fn answer(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, Failure> {
    let mut resp = r.map_err(|e| {
        // It may have had the audio and be working on it, unless it was never reached.
        let reached = matches!(&e, ureq::Error::Timeout(t) if !matches!(t, ureq::Timeout::Connect | ureq::Timeout::Resolve));
        Failure { why: e.to_string(), then: Then::Retry(None), charged: reached }
    })?;
    let status = resp.status().as_u16();
    let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string);
    let body = resp.body_mut().read_to_string();
    let failed = match Status::from_status(status, retry_after.as_deref()) {
        None => {
            let text = body.map_err(|e| Failure { why: format!("answer cut short: {e}"), then: Then::Retry(None), charged: true })?;
            return serde_json::from_str(&text).map_err(|_| Failure::unreadable(&short(&text)));
        }
        Some(f) => f,
    };
    let text = body.unwrap_or_default();
    let then = match failed {
        _ if status == 402 || out_of_credit(&text) => Then::Account,
        Status::Refused => Then::Account,
        Status::Busy(wait) => Then::Retry(wait),
        f if f.retry() => Then::Retry(None),
        _ => Then::GiveUp,
    };
    Err(Failure { why: format!("HTTP {status}: {}", said(&text)), then, charged: false })
}

/// The account can't pay for it, said with a status that means something else: OpenAI's 429, AssemblyAI's 400.
fn out_of_credit(body: &str) -> bool {
    ["credit_balance_exhausted", "insufficient_quota", "spend_limit_exceeded", "quota_exceeded", "account balance is negative"].iter().any(|s| body.contains(s))
}

/// What an error's body says, in whichever of the services' shapes it is.
fn said(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    ["/err_msg", "/error/message", "/error", "/detail/message", "/detail/0/msg", "/detail", "/message"]
        .iter()
        .find_map(|p| v.pointer(p)?.as_str().map(short))
        .unwrap_or_else(|| short(body))
}

fn short(s: &str) -> String {
    let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() { "nothing said".into() } else { line.chars().take(200).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trunk_recorder_plugin::testing::MockServer;

    fn failure(status: u16, body: &'static str) -> Failure {
        let s = MockServer::start(move |_| (status, body.into()));
        Http::default().get(s.url(), &[]).unwrap_err()
    }

    #[test]
    fn an_error_says_what_the_service_said() {
        for (body, says) in [
            (r#"{"err_code":"INVALID_AUTH","err_msg":"Invalid credentials.","request_id":"x"}"#, "Invalid credentials."),
            (r#"{"error":{"message":"Incorrect API key","type":"invalid_request_error"}}"#, "Incorrect API key"),
            (r#"{"error":"Authentication error"}"#, "Authentication error"),
            (r#"{"detail":{"status":"invalid_api_key","message":"Invalid API key"}}"#, "Invalid API key"),
            (r#"{"detail":[{"loc":["body"],"msg":"field required","type":"x"}]}"#, "field required"),
            ("<html>\n  no</html>", "<html> no</html>"),
            ("", "nothing said"),
        ] {
            assert_eq!(failure(401, body), Failure { why: format!("HTTP 401: {says}"), then: Then::Account, charged: false });
        }
    }

    #[test]
    fn what_to_do_next() {
        assert_eq!(failure(402, "").then, Then::Account);
        assert_eq!(failure(429, r#"{"error":{"message":"m","type":"insufficient_quota"}}"#).then, Then::Account);
        assert_eq!(failure(400, r#"{"error":"Your current account balance is negative."}"#).then, Then::Account);
        assert_eq!(failure(429, "").then, Then::Retry(None));
        assert_eq!(failure(500, "").then, Then::Retry(None));
        assert_eq!(failure(400, "").then, Then::GiveUp);
        let down = Http::default().get("http://127.0.0.1:9", &[]).unwrap_err();
        assert_eq!((down.then, down.charged), (Then::Retry(None), false));
        // The work was done, and the answer's no use.
        assert_eq!((failure(200, "hm").then, failure(200, "hm").charged), (Then::GiveUp, true));
    }
}
