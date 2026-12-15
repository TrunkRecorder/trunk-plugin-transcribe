//! The speech-to-text services. Each is a [`Provider`], in a file of its own.
//!
//! To add one:
//! 1. write `src/provider/<name>.rs` with a type that implements [`Provider`];
//! 2. add it to [`Service`] (its doc comment is its name on the menu), [`Service::about`] and
//!    [`Service::open`]: the compiler says where.
//!
//! Settings, talkgroups, limits, retries, segments and the transcript's way back to the recorder are the plugin's,
//! the same for all. A service with OpenAI's API needs no code: it's "OpenAI-compatible server" in the settings.

mod assemblyai;
mod deepgram;
mod elevenlabs;
mod http;
mod openai;

use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use http::Http;

/// The services, as the settings' menu has them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    /// Deepgram
    #[default]
    Deepgram,
    /// OpenAI
    OpenAi,
    /// Groq
    Groq,
    /// AssemblyAI
    AssemblyAi,
    /// ElevenLabs
    ElevenLabs,
    /// OpenAI-compatible server
    Compatible,
}

/// What the plugin needs to know of a service before using it.
pub struct About {
    pub name: &'static str,
    /// Its address, unless the settings say another (empty: they must).
    pub server: &'static str,
    /// Its model, unless the settings say another.
    pub model: &'static str,
    pub needs_key: bool,
}

impl Service {
    pub fn about(self) -> About {
        let hosted = |name, server, model| About { name, server, model, needs_key: true };
        match self {
            Service::Deepgram => hosted("Deepgram", "https://api.deepgram.com", "nova-3"),
            Service::OpenAi => hosted("OpenAI", "https://api.openai.com/v1", "gpt-transcribe"),
            Service::Groq => hosted("Groq", "https://api.groq.com/openai/v1", "whisper-large-v3-turbo"),
            Service::AssemblyAi => hosted("AssemblyAI", "https://api.assemblyai.com", "assemblyai-stt-3-7"),
            Service::ElevenLabs => hosted("ElevenLabs", "https://api.elevenlabs.io", "scribe_v2"),
            Service::Compatible => About { name: "Server", server: "", model: "whisper-1", needs_key: false },
        }
    }

    pub fn open(self, account: Account) -> Box<dyn Provider> {
        match self {
            Service::Deepgram => Box::new(deepgram::Deepgram(account)),
            Service::OpenAi | Service::Groq | Service::Compatible => Box::new(openai::OpenAi(account)),
            Service::AssemblyAi => Box::new(assemblyai::AssemblyAi(account)),
            Service::ElevenLabs => Box::new(elevenlabs::ElevenLabs(account)),
        }
    }
}

/// How to reach a service, from the settings, checked and filled in.
#[derive(Clone, PartialEq)]
pub struct Account {
    pub service: Service,
    /// No trailing slash.
    pub server: String,
    pub key: String,
    pub model: String,
    /// BCP 47 ("en", "en-US"); empty: the service works it out.
    pub language: String,
    /// The user's extra options, for the service as they are: each replaces the provider's own of that name
    /// ([`Account::with_options`]).
    pub options: Vec<(String, String)>,
}

impl Account {
    /// What it's called on the dashboard: the service, and where when it isn't its own address.
    pub fn place(&self) -> String {
        let about = self.service.about();
        if self.server == about.server {
            return about.name.into();
        }
        let host = self.server.split_once("://").map_or(self.server.as_str(), |(_, r)| r).split('/').next().unwrap_or("");
        format!("{} at {host}", about.name)
    }

    /// `params` (a query's or a form's) with the user's options over them.
    pub fn with_options(&self, params: Vec<(&str, String)>) -> Vec<(String, String)> {
        let set = |name: &str| self.options.iter().any(|(k, _)| k == name);
        params.into_iter().filter(|(k, _)| !set(k)).map(|(k, v)| (k.to_string(), v)).chain(self.options.iter().cloned()).collect()
    }

    /// The language alone ("en" of "en-US"), for a service that takes no region.
    pub fn language_alone(&self) -> String {
        self.language.split(['-', '_']).next().unwrap_or("").to_lowercase()
    }

    /// The language to say a transcript is in: the one asked for, else the one the service `found`.
    pub fn language_or(&self, found: Option<&str>) -> String {
        if self.language.is_empty() { found.unwrap_or("").to_string() } else { self.language.clone() }
    }
}

/// A speech-to-text service.
pub trait Provider: Send + Sync {
    /// Transcribe `wav` (16-bit mono, 8 kHz), expecting `words`. It runs on a worker thread: take as long as it takes.
    fn transcribe(&self, http: &Http, wav: &[u8], words: &[String]) -> Result<Heard, Failure>;

    /// How much audio the service charges `ms` of it as, which is what the limits count.
    fn billed_ms(&self, ms: u64) -> u64 {
        ms
    }
}

/// What a service heard.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heard {
    /// All of it; empty when nothing was said.
    pub text: String,
    /// BCP 47; empty when not known.
    pub language: String,
    /// The text with its times, when the service gives them.
    pub pieces: Vec<Piece>,
    /// Each piece is a word (gathered into segments by the radio talking), not a phrase.
    pub by_word: bool,
}

/// A word or phrase, its times from the start of the audio. Its text has the space before it, if any: pieces are
/// joined as they are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Piece {
    pub start_ms: u32,
    pub end_ms: u32,
    pub text: String,
    /// 0–1.
    pub confidence: Option<f32>,
}

/// Seconds, as services give them, as ms.
fn ms(seconds: f64) -> u32 {
    (seconds * 1000.0).round().max(0.0) as u32
}

/// Why a call wasn't transcribed.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub why: String,
    pub then: Then,
    /// The service may have done the work, and charged for it: it counts towards the limits.
    pub charged: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Then {
    /// Try again, after this long if the service said.
    Retry(Option<Duration>),
    /// Trying again won't help this call.
    GiveUp,
    /// Nor any other, until the user fixes their account: a refused key, no credit.
    Account,
}

impl Failure {
    /// An answer that isn't what the service says it sends.
    fn unreadable(what: &str) -> Failure {
        Failure { why: format!("unexpected answer: {what}"), then: Then::GiveUp, charged: true }
    }
}

#[cfg(test)]
pub(crate) fn test_account(service: Service, server: &str) -> Account {
    let model = service.about().model.into();
    Account { service, server: server.into(), key: "k3y".into(), model, language: "en".into(), options: Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_replace_the_providers_own() {
        let mut a = test_account(Service::Deepgram, "");
        a.options = vec![("smart_format".into(), "false".into()), ("numerals".into(), "true".into())];
        let p = a.with_options(vec![("model", "nova-3".into()), ("smart_format", "true".into())]);
        let p: Vec<_> = p.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(p, [("model", "nova-3"), ("smart_format", "false"), ("numerals", "true")]);
    }

    #[test]
    fn a_place_says_where_when_its_not_the_services_own() {
        assert_eq!(test_account(Service::Groq, "https://api.groq.com/openai/v1").place(), "Groq");
        assert_eq!(test_account(Service::Compatible, "http://10.0.0.2:8000/v1").place(), "Server at 10.0.0.2:8000");
    }
}
