//! ElevenLabs: <https://elevenlabs.io/docs/api-reference/speech-to-text/convert>

use serde::Deserialize;
use trunk_recorder_plugin::Multipart;

use super::{Account, Failure, Heard, Http, Piece, Provider, ms};

pub struct ElevenLabs(pub Account);

#[derive(Deserialize)]
struct Answer {
    text: String,
    language_code: Option<String>,
    #[serde(default)]
    words: Vec<Word>,
}
#[derive(Deserialize)]
struct Word {
    text: String,
    /// "word", "spacing" (the space between two) or "audio_event".
    #[serde(rename = "type")]
    kind: String,
    start: Option<f64>,
    end: Option<f64>,
    logprob: Option<f32>,
}

impl Provider for ElevenLabs {
    fn transcribe(&self, http: &Http, wav: &[u8], words: &[String]) -> Result<Heard, Failure> {
        let a = &self.0;
        // What was said, not "(static)".
        let mut fields = vec![("model_id", a.model.clone()), ("tag_audio_events", "false".into()), ("timestamps_granularity", "word".into())];
        fields.extend((!a.language.is_empty()).then(|| ("language_code", a.language_alone())));
        fields.extend(words.iter().map(|w| ("keyterms", w.clone())));
        let form = a.with_options(fields).iter().fold(Multipart::new(), |f, (k, v)| f.text(k, v));
        let (body, content_type) = form.file("file", "call.wav", "audio/wav", wav).finish();
        let v = http.post(&format!("{}/v1/speech-to-text", a.server), &[], &[("xi-api-key", &a.key), ("Content-Type", &content_type)], &body)?;
        let answer: Answer = serde_json::from_value(v).map_err(|e| Failure::unreadable(&e.to_string()))?;

        let mut pieces: Vec<Piece> = Vec::new();
        let mut space = String::new();
        for w in answer.words {
            match (w.kind.as_str(), w.start, w.end) {
                ("spacing", ..) => space = w.text,
                ("word", Some(start), Some(end)) => {
                    let text = std::mem::take(&mut space) + &w.text;
                    pieces.push(Piece { start_ms: ms(start), end_ms: ms(end), text, confidence: w.logprob.map(|l| l.exp().min(1.0)) });
                }
                _ => {}
            }
        }
        Ok(Heard { text: answer.text.trim().into(), language: a.language_or(answer.language_code.as_deref()), pieces, by_word: true })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Service, test_account};
    use super::*;
    use trunk_recorder_plugin::testing::MockServer;

    #[test]
    fn asks_and_reads() {
        let s = MockServer::start(|_| {
            let answer = r#"{"language_code":"en","language_probability":0.98,"text":"Engine four","words":[
                {"text":"Engine","start":0.1,"end":0.5,"type":"word","logprob":0.0},{"text":" ","start":0.5,"end":0.6,"type":"spacing","logprob":0.0},
                {"text":"four","start":0.6,"end":0.9,"type":"word","logprob":-0.693147}]}"#;
            (200, answer.into())
        });
        let heard = ElevenLabs(test_account(Service::ElevenLabs, s.url())).transcribe(&Http::default(), b"RIFF", &["Medic 3".into()]).unwrap();
        assert_eq!(heard.text, "Engine four");
        assert_eq!(heard.pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), ["Engine", " four"]);
        assert!((heard.pieces[1].confidence.unwrap() - 0.5).abs() < 0.001);
        let r = &s.requests()[0];
        assert_eq!((r.path.as_str(), r.header("xi-api-key")), ("/v1/speech-to-text", Some("k3y")));
        assert_eq!((r.form_field("model_id").unwrap(), r.form_field("keyterms").unwrap()), (b"scribe_v2".to_vec(), b"Medic 3".to_vec()));
    }
}
