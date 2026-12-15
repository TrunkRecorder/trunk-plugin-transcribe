//! Deepgram: <https://developers.deepgram.com/reference/speech-to-text/listen-pre-recorded>

use serde::Deserialize;

use super::{Account, Failure, Heard, Http, Piece, Provider, ms};

pub struct Deepgram(pub Account);

#[derive(Deserialize)]
struct Answer {
    results: Results,
}
#[derive(Deserialize)]
struct Results {
    channels: Vec<Channel>,
}
#[derive(Deserialize)]
struct Channel {
    alternatives: Vec<Alternative>,
    detected_language: Option<String>,
}
#[derive(Deserialize)]
struct Alternative {
    transcript: String,
    #[serde(default)]
    words: Vec<Word>,
}
#[derive(Deserialize)]
struct Word {
    word: String,
    punctuated_word: Option<String>,
    start: f64,
    end: f64,
    confidence: Option<f32>,
}

impl Provider for Deepgram {
    fn transcribe(&self, http: &Http, wav: &[u8], words: &[String]) -> Result<Heard, Failure> {
        let a = &self.0;
        let mut query = vec![("model", a.model.clone()), ("smart_format", "true".into())];
        query.push(if a.language.is_empty() { ("detect_language", "true".into()) } else { ("language", a.language.clone()) });
        // Nova-3 takes key terms; the models before it, keywords.
        let term = if a.model.starts_with("nova-3") { "keyterm" } else { "keywords" };
        query.extend(words.iter().map(|w| (term, w.clone())));
        let auth = format!("Token {}", a.key);
        let v = http.post(&format!("{}/v1/listen", a.server), &a.with_options(query), &[("Authorization", &auth), ("Content-Type", "audio/wav")], wav)?;
        let answer: Answer = serde_json::from_value(v).map_err(|e| Failure::unreadable(&e.to_string()))?;
        let channel = answer.results.channels.into_iter().next().ok_or_else(|| Failure::unreadable("no channels"))?;
        let language = a.language_or(channel.detected_language.as_deref());
        let Some(best) = channel.alternatives.into_iter().next() else { return Ok(Heard::default()) };
        let piece =
            |w: Word| Piece { start_ms: ms(w.start), end_ms: ms(w.end), text: format!(" {}", w.punctuated_word.unwrap_or(w.word)), confidence: w.confidence };
        Ok(Heard { text: best.transcript, language, pieces: best.words.into_iter().map(piece).collect(), by_word: true })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Service, test_account};
    use super::*;
    use trunk_recorder_plugin::testing::MockServer;

    const ANSWER: &str = r#"{"metadata":{"request_id":"r","duration":3.0},"results":{"channels":[{"detected_language":"es","alternatives":[{
        "transcript":"Engine 4, respond.","confidence":0.98,"words":[
        {"word":"engine","start":0.08,"end":0.4,"confidence":0.99,"punctuated_word":"Engine"},
        {"word":"4","start":0.4,"end":0.72,"confidence":0.97,"punctuated_word":"4,"},
        {"word":"respond","start":0.8,"end":1.3,"confidence":0.9}]}]}]}}"#;

    #[test]
    fn asks_and_reads() {
        let s = MockServer::start(|_| (200, ANSWER.into()));
        let heard = Deepgram(test_account(Service::Deepgram, s.url())).transcribe(&Http::default(), b"RIFF", &["K & R+Main".into(), "Medic 3".into()]).unwrap();
        assert_eq!((heard.text.as_str(), heard.language.as_str()), ("Engine 4, respond.", "en"));
        assert_eq!(heard.pieces[1], Piece { start_ms: 400, end_ms: 720, text: " 4,".into(), confidence: Some(0.97) });
        assert_eq!(heard.pieces[2].text, " respond");
        let r = &s.requests()[0];
        assert_eq!(r.path, "/v1/listen?model=nova-3&smart_format=true&language=en&keyterm=K%20%26%20R%2BMain&keyterm=Medic%203");
        assert_eq!((r.header("authorization"), r.header("content-type"), r.body.as_slice()), (Some("Token k3y"), Some("audio/wav"), b"RIFF".as_slice()));
    }

    #[test]
    fn an_older_model_and_no_language() {
        let s = MockServer::start(|_| (200, ANSWER.into()));
        let a = Account { model: "nova-2".into(), language: String::new(), ..test_account(Service::Deepgram, s.url()) };
        assert_eq!(Deepgram(a).transcribe(&Http::default(), b"", &["Plano".into()]).unwrap().language, "es");
        assert_eq!(s.requests()[0].path, "/v1/listen?model=nova-2&smart_format=true&detect_language=true&keywords=Plano");
    }
}
