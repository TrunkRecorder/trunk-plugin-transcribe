//! The settings, as the form has them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use trunk_recorder_plugin::{System, Talkgroups};

use crate::provider::{Account, Service};

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Service
    pub provider: Service,
    /// API key
    ///
    /// From the service's website
    #[schemars(extend("x-secret" = true))]
    pub api_key: String,
    /// Model
    ///
    /// Empty: nova-3 (Deepgram), gpt-transcribe (OpenAI), whisper-large-v3-turbo (Groq), assemblyai-stt-3-7 (AssemblyAI), scribe_v2 (ElevenLabs)
    pub model: String,
    /// Language
    ///
    /// en, es, en-US … · empty: the service works it out
    pub language: String,
    /// Words to expect
    ///
    /// Names and jargon: streets, towns, units. Some services charge extra for these
    pub words: Vec<String>,
    /// Daily limit, minutes
    ///
    /// All systems together, from midnight · 0: no limit. Every system that's on is transcribed
    #[schemars(range(min = 0.0))]
    pub daily_minutes: f64,
    /// Monthly limit, minutes
    ///
    /// All systems together, from the 1st · 0: no limit
    #[schemars(range(min = 0.0))]
    pub monthly_minutes: f64,
    /// Shortest call, s
    ///
    /// Shorter calls aren't sent
    #[schemars(range(min = 0.0, max = 60.0))]
    pub min_seconds: f64,
    /// Calls at once
    #[schemars(range(min = 1, max = 20))]
    pub at_once: usize,
    /// Server address
    ///
    /// Empty: the service's own · an OpenAI-compatible server's, e.g. http://192.168.1.10:8000/v1
    pub server: String,
    /// Extra options
    ///
    /// Passed to the service as they are, as name=value, e.g. numerals=true
    pub options: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            provider: Service::default(),
            api_key: String::new(),
            model: String::new(),
            language: "en".into(),
            words: Vec::new(),
            // A limit to start with: nobody's first bill should be a surprise.
            daily_minutes: 60.0,
            monthly_minutes: 0.0,
            min_seconds: 1.0,
            at_once: 4,
            server: String::new(),
            options: Vec::new(),
        }
    }
}

/// Those a system can set again for itself. The service, its key and its server are the copy's: a
/// system that needs another service is another copy of the plugin.
pub const SYSTEM_OVERRIDES: [&str; 3] = ["model", "language", "options"];

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SystemConfig {
    #[serde(flatten)]
    pub talkgroups: Talkgroups,
    /// This system's daily limit, minutes
    ///
    /// Within the limit for all systems · 0: only that one
    #[schemars(range(min = 0.0))]
    pub system_daily_minutes: f64,
    /// This system's words to expect
    ///
    /// Added to those for every system
    pub system_words: Vec<String>,
}

/// A limit in minutes as ms (0: none).
pub fn limit_ms(minutes: f64) -> Option<u64> {
    (minutes > 0.0).then_some((minutes * 60_000.0) as u64)
}

/// The words for a system: everyone's, then its own, each once.
pub fn words(all: &[String], own: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in all.iter().chain(own).map(|w| w.trim()).filter(|w| !w.is_empty()) {
        if !out.iter().any(|o| o == w) {
            out.push(w.into());
        }
    }
    out
}

/// The account `s`'s calls go to, checked; an error says what to fix. The service, key and server are
/// the copy's (`all`); the model, language and options are the system's own where it sets them again.
pub fn account(all: &Config, s: &System<Config, SystemConfig>) -> Result<Account, String> {
    let own = &s.settings;
    let about = all.provider.about();
    let (key, model) = (all.api_key.trim().to_string(), own.model.trim().to_string());

    if key.is_empty() && about.needs_key {
        return Err(format!("{} needs an API key", about.name));
    }
    let server = all.server.trim();
    let server = if server.is_empty() { about.server } else { server };
    if server.is_empty() {
        return Err("Server address: where is the OpenAI-compatible server?".into());
    }
    if !(server.starts_with("https://") || server.starts_with("http://")) {
        return Err(format!("Server address: a web address (https://…), not \"{server}\""));
    }
    // (Its own options are named, so the system to look at is too.)
    let at = if own.options == all.options { String::new() } else { format!("{}: ", s.short_name) };
    let mut options = Vec::new();
    for o in own.options.iter().filter(|o| !o.trim().is_empty()) {
        let (k, v) = o.split_once('=').filter(|(k, _)| !k.trim().is_empty()).ok_or(format!("{at}Extra options: \"{o}\" isn't name=value"))?;
        options.push((k.trim().to_string(), v.trim().to_string()));
    }
    Ok(Account {
        service: all.provider,
        server: server.trim_end_matches('/').to_string(),
        key,
        model: if model.is_empty() { about.model.to_string() } else { model },
        language: own.language.trim().to_string(),
        options,
    })
}
