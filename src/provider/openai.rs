//! OpenAI, and everything with its API: Groq, and servers of one's own (whisper.cpp, Speaches, vLLM, LocalAI).
//! <https://developers.openai.com/api/docs/guides/speech-to-text>, <https://console.groq.com/docs/speech-to-text>

use serde::Deserialize;
use trunk_recorder_plugin::Multipart;

use super::{Account, Failure, Heard, Http, Piece, Provider, Service, ms};

pub struct OpenAi(pub Account);

#[derive(Deserialize)]
struct Answer {
    text: String,
    language: Option<String>,
    #[serde(default)]
    languages: Vec<Language>,
    segments: Option<Vec<Phrase>>,
}
#[derive(Deserialize)]
struct Language {
    code: String,
}
#[derive(Deserialize)]
struct Phrase {
    start: f64,
    end: f64,
    text: String,
    avg_logprob: Option<f32>,
    no_speech_prob: Option<f32>,
}

impl Phrase {
    /// Whisper makes words of noise: its own rule for a stretch with no speech in it.
    fn silence(&self) -> bool {
        self.no_speech_prob.is_some_and(|p| p > 0.6) && self.avg_logprob.is_some_and(|l| l < -1.0)
    }
}

impl Provider for OpenAi {
    fn transcribe(&self, http: &Http, wav: &[u8], words: &[String]) -> Result<Heard, Failure> {
        let a = &self.0;
        let mut fields = vec![("model", a.model.clone())];
        if a.model.starts_with("gpt-transcribe") {
            fields.push(("response_format", "json".into()));
            fields.extend((!a.language.is_empty()).then(|| ("languages[]", a.language_alone())));
            fields.extend(words.iter().map(|w| ("keywords[]", w.clone())));
        } else {
            // OpenAI's other GPT models give the text alone; Whisper, wherever it runs, phrases and their times.
            fields.push(("response_format", if a.model.starts_with("gpt-") { "json" } else { "verbose_json" }.into()));
            fields.extend((!a.language.is_empty()).then(|| ("language", a.language_alone())));
            fields.extend((!words.is_empty()).then(|| ("prompt", words.join(", "))));
        }
        let form = a.with_options(fields).iter().fold(Multipart::new(), |f, (k, v)| f.text(k, v));
        let (body, content_type) = form.file("file", "call.wav", "audio/wav", wav).finish();
        let auth = format!("Bearer {}", a.key);
        let mut headers = vec![("Content-Type", content_type.as_str())];
        if !a.key.is_empty() {
            headers.push(("Authorization", &auth));
        }
        // (The whole address is fine too, as servers' own pages give it.)
        let base = a.server.trim_end_matches("/audio/transcriptions");
        let v = http.post(&format!("{base}/audio/transcriptions"), &[], &headers, &body)?;
        let answer: Answer = serde_json::from_value(v).map_err(|e| Failure::unreadable(&e.to_string()))?;

        // (Whisper says "english", which isn't a language tag.)
        let found = answer.languages.first().map(|l| l.code.as_str()).or(answer.language.as_deref()).filter(|l| l.len() <= 3 || l.contains('-'));
        let language = a.language_or(found);
        let Some(mut phrases) = answer.segments.filter(|s| !s.is_empty()) else {
            return Ok(Heard { text: answer.text.trim().into(), language, ..Default::default() });
        };
        let all = phrases.len();
        phrases.retain(|p| !p.silence());
        let text = if phrases.len() == all { answer.text } else { phrases.iter().map(|p| p.text.as_str()).collect() };
        let piece = |p: Phrase| Piece { start_ms: ms(p.start), end_ms: ms(p.end), text: p.text, confidence: p.avg_logprob.map(|l| l.exp().min(1.0)) };
        Ok(Heard { text: text.trim().into(), language, pieces: phrases.into_iter().map(piece).collect(), by_word: false })
    }

    fn billed_ms(&self, ms: u64) -> u64 {
        // Groq charges for ten seconds at least.
        if self.0.service == Service::Groq { ms.max(10_000) } else { ms }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_account;
    use super::*;
    use trunk_recorder_plugin::testing::{MockServer, Request};

    fn field(r: &Request, name: &str) -> Option<String> {
        r.form_field(name).map(|v| String::from_utf8(v).unwrap())
    }

    #[test]
    fn gpt_transcribe() {
        let s = MockServer::start(|_| (200, r#"{"text":"Engine 4.","languages":[{"code":"en"}],"usage":{"type":"tokens"}}"#.into()));
        let a = Account { language: "en-US".into(), ..test_account(Service::OpenAi, s.url()) };
        let heard = OpenAi(a).transcribe(&Http::default(), b"RIFF", &["Medic 3".into()]).unwrap();
        assert_eq!(heard, Heard { text: "Engine 4.".into(), language: "en-US".into(), ..Default::default() });
        let r = &s.requests()[0];
        assert_eq!((r.path.as_str(), r.header("authorization")), ("/audio/transcriptions", Some("Bearer k3y")));
        assert_eq!(field(r, "model").unwrap(), "gpt-transcribe");
        assert_eq!((field(r, "languages[]").unwrap(), field(r, "keywords[]").unwrap()), ("en".into(), "Medic 3".into()));
        assert_eq!((field(r, "language"), field(r, "prompt")), (None, None));
        assert_eq!((field(r, "file").unwrap(), r.form_file_name("file").unwrap()), ("RIFF".into(), "call.wav".into()));
    }

    #[test]
    fn whisper_gives_phrases_and_noise_is_left_out() {
        let s = MockServer::start(|_| {
            let answer = r#"{"text":" Engine 4. Thanks for watching!","language":"english","duration":6.0,"segments":[
                {"id":0,"start":0.0,"end":2.5,"text":" Engine 4.","avg_logprob":-0.2,"no_speech_prob":0.01},
                {"id":1,"start":2.5,"end":6.0,"text":" Thanks for watching!","avg_logprob":-1.4,"no_speech_prob":0.9}]}"#;
            (200, answer.into())
        });
        let a = Account { language: String::new(), ..test_account(Service::Groq, s.url()) };
        let heard = OpenAi(a).transcribe(&Http::default(), b"", &["Plano".into(), "Medic".into()]).unwrap();
        assert_eq!((heard.text.as_str(), heard.language.as_str(), heard.pieces.len()), ("Engine 4.", "", 1));
        assert_eq!((heard.pieces[0].end_ms, heard.by_word), (2500, false));
        let r = &s.requests()[0];
        assert_eq!((field(r, "response_format").unwrap(), field(r, "prompt").unwrap()), ("verbose_json".into(), "Plano, Medic".into()));
        assert_eq!(field(r, "language"), None);
    }

    #[test]
    fn a_server_of_ones_own_needs_no_key_and_takes_its_whole_address() {
        let s = MockServer::start(|_| (200, r#"{"text":"hi"}"#.into()));
        let a = Account { key: String::new(), ..test_account(Service::Compatible, &format!("{}/v1/audio/transcriptions", s.url())) };
        assert_eq!(OpenAi(a).transcribe(&Http::default(), b"", &[]).unwrap().text, "hi");
        assert_eq!((s.requests()[0].path.as_str(), s.requests()[0].header("authorization")), ("/v1/audio/transcriptions", None));
    }

    #[test]
    fn groq_charges_ten_seconds_at_least() {
        let billed = |s| OpenAi(test_account(s, "")).billed_ms(3000);
        assert_eq!((billed(Service::Groq), billed(Service::OpenAi)), (10_000, 3000));
    }
}
