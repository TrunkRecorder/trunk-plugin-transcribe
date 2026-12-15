//! AssemblyAI: <https://www.assemblyai.com/docs/api-reference/transcripts/submit>. The audio is uploaded, its
//! transcript asked for, then asked after until it's done.

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Account, Failure, Heard, Http, Piece, Provider, Then};

pub struct AssemblyAi(pub Account);

/// Between asking after a transcript: it allows 60 a minute for each.
const POLL: Duration = Duration::from_millis(1500);
const PATIENCE: Duration = Duration::from_secs(180);

#[derive(Deserialize)]
struct Transcript {
    id: String,
    /// "queued", "processing", "completed" or "error".
    status: String,
    text: Option<String>,
    language_code: Option<String>,
    words: Option<Vec<Word>>,
    error: Option<String>,
}
#[derive(Deserialize)]
struct Word {
    text: String,
    /// ms.
    start: u32,
    end: u32,
    confidence: Option<f32>,
}

fn read(v: Value) -> Result<Transcript, Failure> {
    serde_json::from_value(v).map_err(|e| Failure::unreadable(&e.to_string()))
}

impl Provider for AssemblyAi {
    fn transcribe(&self, http: &Http, wav: &[u8], words: &[String]) -> Result<Heard, Failure> {
        let a = &self.0;
        let auth = ("Authorization", a.key.as_str());
        let json_body = ("Content-Type", "application/json");
        // (Nothing is charged for until the transcript is asked for.)
        let upload = http
            .post(&format!("{}/v2/upload", a.server), &[], &[auth, ("Content-Type", "application/octet-stream")], wav)
            .map_err(|f| Failure { charged: false, ..f })?;
        let audio_url = upload["upload_url"].as_str().ok_or_else(|| Failure::unreadable("no upload_url"))?;

        let mut ask = json!({ "audio_url": audio_url, "speech_models": [a.model] });
        if a.language.is_empty() {
            ask["language_detection"] = true.into();
        } else {
            ask["language_code"] = a.language.to_lowercase().replace('-', "_").into();
        }
        if !words.is_empty() {
            ask["keyterms_prompt"] = json!(words);
        }
        for (k, v) in &a.options {
            ask[k.as_str()] = serde_json::from_str(v).unwrap_or_else(|_| v.as_str().into());
        }
        let mut t = read(http.post(&format!("{}/v2/transcript", a.server), &[], &[auth, json_body], ask.to_string().as_bytes())?)?;

        let url = format!("{}/v2/transcript/{}", a.server, t.id);
        let started = Instant::now();
        loop {
            match t.status.as_str() {
                "completed" => break,
                "error" => {
                    let why = t.error.unwrap_or_else(|| "it failed".into());
                    // Asked to work out the language, it calls a call with no speech an error.
                    if why.contains("no spoken audio") {
                        return Ok(Heard::default());
                    }
                    return Err(Failure { why, then: Then::GiveUp, charged: false });
                }
                _ if started.elapsed() > PATIENCE => return Err(Failure { why: "timed out".into(), then: Then::Retry(None), charged: true }),
                _ => std::thread::sleep(POLL),
            }
            t = match http.get(&url, &[auth]) {
                Ok(v) => read(v)?,
                // It's still working on it, whatever became of asking.
                Err(Failure { then: Then::Retry(_), .. }) => Transcript { status: "processing".into(), ..t },
                Err(f) => return Err(Failure { charged: true, ..f }),
            };
        }
        let piece = |w: Word| Piece { start_ms: w.start, end_ms: w.end, text: format!(" {}", w.text), confidence: w.confidence };
        Ok(Heard {
            text: t.text.unwrap_or_default(),
            language: a.language_or(t.language_code.as_deref()),
            pieces: t.words.unwrap_or_default().into_iter().map(piece).collect(),
            by_word: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::super::{Service, test_account};
    use super::*;
    use trunk_recorder_plugin::testing::MockServer;

    /// The service: uploads, and transcripts that end as `end` the second time they're asked after (a 500 the first).
    fn service(end: &'static str) -> MockServer {
        let asked = AtomicUsize::new(0);
        MockServer::start(move |r| match (r.method.as_str(), r.path.as_str()) {
            ("POST", "/v2/upload") => (200, r#"{"upload_url":"https://cdn.example/1"}"#.into()),
            ("POST", "/v2/transcript") => (200, r#"{"id":"t1","status":"queued"}"#.into()),
            ("GET", "/v2/transcript/t1") if asked.fetch_add(1, Ordering::SeqCst) == 0 => (500, String::new()),
            ("GET", "/v2/transcript/t1") => (200, end.into()),
            _ => (404, r#"{"error":"Not found"}"#.into()),
        })
    }

    #[test]
    fn uploads_asks_and_waits() {
        let s = service(
            r#"{"id":"t1","status":"completed","text":"Engine four.","language_code":"en_us","words":[{"text":"Engine","start":100,"end":500,"confidence":0.9}]}"#,
        );
        let a = Account { language: "en-US".into(), options: vec![("format_text".into(), "false".into())], ..test_account(Service::AssemblyAi, s.url()) };
        let heard = AssemblyAi(a).transcribe(&Http::default(), b"RIFF", &["Medic 3".into()]).unwrap();
        assert_eq!((heard.text.as_str(), heard.language.as_str(), heard.pieces[0].end_ms), ("Engine four.", "en-US", 500));
        let r = s.requests();
        assert_eq!((r[0].body.as_slice(), r[0].header("authorization")), (b"RIFF".as_slice(), Some("k3y")));
        assert_eq!(
            serde_json::from_slice::<Value>(&r[1].body).unwrap(),
            json!({ "audio_url": "https://cdn.example/1", "speech_models": ["assemblyai-stt-3-7"], "language_code": "en_us", "keyterms_prompt": ["Medic 3"], "format_text": false })
        );
    }

    #[test]
    fn a_failure_there_says_why_and_no_speech_is_not_one() {
        let of = |end| AssemblyAi(test_account(Service::AssemblyAi, service(end).url())).transcribe(&Http::default(), b"", &[]);
        let e = of(r#"{"id":"t1","status":"error","error":"Audio duration is too short."}"#).unwrap_err();
        assert_eq!((e.why.as_str(), e.then), ("Audio duration is too short.", Then::GiveUp));
        let none = of(r#"{"id":"t1","status":"error","error":"language_detection cannot be performed on files with no spoken audio."}"#);
        assert_eq!(none.unwrap(), Heard::default());
    }
}
