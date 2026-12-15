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
    /// All systems together, from midnight · 0: no limit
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

/// Those a system can set again for itself (a service of its own, say).
pub const SYSTEM_OVERRIDES: [&str; 6] = ["provider", "apiKey", "model", "language", "server", "options"];

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SystemConfig {
    /// Transcribe this system
    pub transcribe: bool,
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

/// The account `s`'s calls go to, checked; an error says what to fix.
pub fn account(all: &Config, s: &System<Config, SystemConfig>) -> Result<Account, String> {
    let own = &s.settings;
    let about = own.provider.about();
    // A system with a service of its own doesn't take the other service's key, model or server.
    let other = own.provider != all.provider;
    let of = |mine: &str, theirs: &str| if other && mine == theirs { String::new() } else { mine.trim().to_string() };
    let (key, model, server) = (of(&own.api_key, &all.api_key), of(&own.model, &all.model), of(&own.server, &all.server));
    let at = if other { format!("{}: ", s.short_name) } else { String::new() };

    if key.is_empty() && about.needs_key {
        return Err(format!("{at}{} needs an API key", about.name));
    }
    let server = if server.is_empty() { about.server.to_string() } else { server };
    if server.is_empty() {
        return Err(format!("{at}Server address: where is the OpenAI-compatible server?"));
    }
    if !(server.starts_with("https://") || server.starts_with("http://")) {
        return Err(format!("{at}Server address: a web address (https://…), not \"{server}\""));
    }
    let mut options = Vec::new();
    // (Those for the other service mean nothing to this one.)
    let inherited = other && own.options == all.options;
    for o in own.options.iter().filter(|o| !inherited && !o.trim().is_empty()) {
        let (k, v) = o.split_once('=').filter(|(k, _)| !k.trim().is_empty()).ok_or(format!("{at}Extra options: \"{o}\" isn't name=value"))?;
        options.push((k.trim().to_string(), v.trim().to_string()));
    }
    Ok(Account {
        service: own.provider,
        server: server.trim_end_matches('/').to_string(),
        key,
        model: if model.is_empty() { about.model.to_string() } else { model },
        language: own.language.trim().to_string(),
        options,
    })
}
