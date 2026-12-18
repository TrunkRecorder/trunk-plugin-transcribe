//! The plugin as the recorder runs it, against a stand-in for Deepgram.

use std::path::Path;

use serde_json::{Value, json};
use trunk_recorder_plugin::testing::{self, MockServer, Output};
use trunk_recorder_plugin::{EXIT_CONFIG, HostMessage, Outcome, PluginMessage, ProductData, SystemInfo, SystemKind};

use super::*;

const ANSWER: &str = r#"{"results":{"channels":[{"alternatives":[{"transcript":"Engine 4.","words":[
    {"word":"engine","start":0.1,"end":0.4,"confidence":0.9,"punctuated_word":"Engine"},{"word":"4","start":0.4,"end":0.6,"confidence":0.9,"punctuated_word":"4."}]}]}]}}"#;

fn deepgram() -> MockServer {
    MockServer::start(|_| (200, ANSWER.into()))
}

/// The settings for `server`, with `more`.
fn config(server: &MockServer, more: Value) -> Value {
    let mut c = json!({ "apiKey": "k", "server": server.url() });
    c.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    c
}

fn run(dir: &Path, config: Value, system: Value, calls: Vec<ConcludedCall>) -> Output {
    let mut h = testing::hello(dir, config);
    h.systems[0].config = system;
    testing::run::<Transcribe>(std::iter::once(HostMessage::Hello(h)).chain(calls.into_iter().map(HostMessage::CallConcluded)))
}

fn refuses(config: Value, system: Value) -> String {
    let out = run(&testing::temp_dir("transcribe"), config, system, vec![]);
    assert_eq!(out.exit_code, EXIT_CONFIG);
    out.status().unwrap().1
}

/// The reasons calls were skipped, sorted (calls are worked on at once).
fn skipped(out: &Output) -> Vec<String> {
    let mut r: Vec<String> = out.results().into_iter().filter(|r| r.1 == Outcome::Skipped).map(|r| r.2).collect();
    r.sort();
    r
}

#[test]
fn a_call_s_transcript_goes_back_to_the_recorder() {
    let (dir, s) = (testing::temp_dir("transcribe"), deepgram());
    let mut call = testing::call(&dir, "sys1", 101);
    call.call.transmission_id = "sys1-101-1234-1".into();
    let out = run(&dir, config(&s, json!({})), json!({}), vec![call.clone()]);
    assert_eq!(out.results(), [(call.path.clone(), Outcome::Ok, String::new(), String::new())]);
    let p = &out.products()[0];
    assert_eq!((p.transmission_id.as_str(), p.call.as_ref().unwrap().path.as_str()), ("sys1-101-1234-1", call.path.as_str()));
    let ProductData::Transcript(t) = &p.data else { panic!("{p:?}") };
    assert_eq!((t.text.as_str(), t.language.as_str(), t.model.as_str()), ("Engine 4.", "en", "nova-3"));
    assert_eq!((t.segments.len(), t.segments[0].text.as_str(), t.segments[0].unit), (1, "Engine 4.", Some(1234)));
    assert_eq!(s.requests()[0].body, std::fs::read(&call.files.wav).unwrap());
    assert_eq!(out.notices()["usage"].1, "Today 0 of 60 min · this month 0 min");
}

/// A system is transcribed unless it's turned off for the plugin, when the recorder leaves it out.
#[test]
fn a_system_with_nothing_set_is_transcribed() {
    let (dir, s) = (testing::temp_dir("transcribe"), deepgram());
    let out = run(&dir, config(&s, json!({})), Value::Null, vec![testing::call(&dir, "sys1", 101)]);
    assert_eq!((out.results()[0].1, out.products().len()), (Outcome::Ok, 1));

    let mut h = testing::hello(&dir, config(&s, json!({})));
    h.systems.clear();
    let none = testing::run::<Transcribe>([HostMessage::Hello(h)]);
    assert_eq!(none.exit_code, EXIT_CONFIG);
    assert!(none.status().unwrap().1.contains("No system is transcribed"));
}

#[test]
fn only_the_calls_asked_for_are_sent() {
    let (dir, s) = (testing::temp_dir("transcribe"), deepgram());
    let call = |tg| testing::call(&dir, "sys1", tg);
    let (mut short, mut locked, mut opened, mut other) = (call(102), call(103), call(104), call(105));
    short.call.call_length_ms = 900;
    locked.call.encrypted = true;
    (opened.call.encrypted, opened.call.decrypted) = (true, true);
    (other.call.system_id, other.call.short_name) = (2, "sys2".into());
    let out = run(
        &dir,
        config(&s, json!({})),
        json!({ "talkgroupMode": "only", "talkgroupAllow": ["100-105"] }),
        vec![call(101), short, locked, opened, other, call(200)],
    );
    assert_eq!(skipped(&out), ["encrypted", "shorter than 1 s", "system not transcribed", "talkgroup filter"]);
    assert_eq!((out.products().len(), s.requests().len()), (2, 2));
}

/// Calls are 3 s: two fit in 0.1 minutes, however many are sent at once, and not one more after a restart.
#[test]
fn the_daily_limit_holds() {
    let (dir, s) = (testing::temp_dir("transcribe"), deepgram());
    let calls = || (101..106).map(|tg| testing::call(&dir, "sys1", tg)).collect::<Vec<_>>();
    let limit = || config(&s, json!({ "dailyMinutes": 0.1 }));
    let out = run(&dir, limit(), json!({}), calls());
    assert_eq!((out.products().len(), skipped(&out)), (2, vec!["daily limit reached".to_string(); 3]));
    let (state, said) = &out.notices()["limit-day"];
    assert_eq!(*state, State::Warning);
    assert!(said.starts_with("Daily limit of 0.1 min reached: calls past it are skipped until "), "{said}");
    let logged = out.messages.iter().filter(|m| matches!(m, PluginMessage::Log { message, .. } if message == said)).count();
    assert_eq!(logged, 1, "{:?}", out.messages);
    let again = run(&dir, limit(), json!({}), calls());
    assert_eq!((again.products().len(), s.requests().len()), (0, 2));
}

#[test]
fn a_systems_own_limit() {
    let (dir, s) = (testing::temp_dir("transcribe"), deepgram());
    let calls = (101..103).map(|tg| testing::call(&dir, "sys1", tg)).collect();
    let out = run(&dir, config(&s, json!({ "dailyMinutes": 0 })), json!({ "systemDailyMinutes": 0.05 }), calls);
    assert_eq!((out.products().len(), skipped(&out)), (1, vec!["system's daily limit reached".to_string()]));
    assert!(out.notices()["limit-system-1"].1.starts_with("sys1's daily limit of 0.05 min reached"), "{:?}", out.notices());
}

#[test]
fn a_refused_key_is_said_not_retried_and_costs_nothing() {
    let dir = testing::temp_dir("transcribe");
    let s = MockServer::start(|_| (401, r#"{"err_code":"INVALID_AUTH","err_msg":"Invalid credentials."}"#.into()));
    let out = run(&dir, config(&s, json!({})), json!({}), vec![testing::call(&dir, "sys1", 101)]);
    assert_eq!((out.results()[0].1, out.results()[0].2.as_str()), (Outcome::Failed, "HTTP 401: Invalid credentials."));
    assert!(out.notices()["account-0"].1.contains("API key"));
    assert_eq!(s.requests().len(), 1);
    let used: Value = serde_json::from_slice(&std::fs::read(dir.join("data/usage.json")).unwrap()).unwrap();
    assert_eq!(used["day_ms"], 0);
}

#[test]
fn nothing_said_is_done_with_no_transcript() {
    let dir = testing::temp_dir("transcribe");
    let s = MockServer::start(|_| (200, r#"{"results":{"channels":[{"alternatives":[{"transcript":"","words":[]}]}]}}"#.into()));
    let out = run(&dir, config(&s, json!({})), json!({}), vec![testing::call(&dir, "sys1", 101)]);
    assert_eq!((out.results()[0].1, out.products().len()), (Outcome::Ok, 0));
}

/// A service that's down, or slower than the recorder waits for a plugin to stop: the call is kept for next time.
#[test]
fn calls_left_are_kept_for_next_time() {
    let down = json!({ "apiKey": "k", "server": "http://127.0.0.1:9" });
    let slow = MockServer::start(|_| {
        std::thread::sleep(Duration::from_secs(60));
        (200, ANSWER.into())
    });
    for c in [down, config(&slow, json!({}))] {
        let dir = testing::temp_dir("transcribe");
        let started = Instant::now();
        let mut h = testing::hello(&dir, c);
        h.systems[0].config = json!({});
        let stop = HostMessage::Shutdown(serde_json::from_value(json!({ "grace_s": 3.0 })).unwrap());
        let out = testing::run::<Transcribe>([HostMessage::Hello(h), HostMessage::CallConcluded(testing::call(&dir, "sys1", 5)), stop]);
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
        assert!(out.results().is_empty(), "{:?}", out.results());
        assert_eq!(std::fs::read_to_string(dir.join("data/queue.jsonl")).unwrap().lines().count(), 1);
    }
}

/// A system sets its own model, language and options again; the service, its key and its server are the copy's.
#[test]
fn a_system_with_a_model_of_its_own() {
    let dir = testing::temp_dir("transcribe");
    let s = deepgram();
    let all = config(&s, json!({ "model": "nova-2", "words": ["Plano"] }));
    let hello = |settings: Value| {
        let mut h = testing::hello(&dir, all.clone());
        h.systems[0].config = json!({});
        let settings = {
            let mut c = all.clone();
            c.as_object_mut().unwrap().extend(settings.as_object().unwrap().clone());
            c
        };
        h.systems.push(SystemInfo {
            index: 1,
            id: 2,
            short_name: "sys2".into(),
            kind: SystemKind::P25,
            config: json!({ "systemWords": ["Frisco"] }),
            settings,
            ..Default::default()
        });
        HostMessage::Hello(h)
    };
    let mut call = testing::call(&dir, "sys2", 7);
    call.call.system_id = 2;
    let out = testing::run::<Transcribe>([hello(json!({ "model": "nova-3-medical", "language": "es" })), HostMessage::CallConcluded(call)]);
    assert_eq!(out.results()[0].1, Outcome::Ok, "{:?}", out.messages);
    let q = &s.requests()[0];
    assert!(q.path.contains("model=nova-3-medical") && q.path.contains("language=es"), "{}", q.path);
    // Its options are named, and the copy's service and key are the only ones.
    let bad = testing::run::<Transcribe>([hello(json!({ "options": ["numerals"] }))]);
    assert_eq!(bad.status().unwrap().1, "sys2: Extra options: \"numerals\" isn't name=value");
    assert_eq!(SYSTEM_OVERRIDES, ["model", "language", "options"]);
}

#[test]
fn settings_to_fix_are_said() {
    let on = || json!({});
    assert_eq!(refuses(json!({}), on()), "Deepgram needs an API key");
    assert!(refuses(json!({ "provider": "compatible" }), on()).contains("Server address"));
    assert!(refuses(json!({ "apiKey": "k", "server": "example.com" }), on()).contains("web address"));
    assert!(refuses(json!({ "apiKey": "k", "options": ["numerals"] }), on()).contains("name=value"));
    assert!(refuses(json!({ "apiKey": "k" }), json!({ "talkgroupMode": "only" })).contains("sys1's talkgroups"));
}

#[test]
fn the_keys_settings_name_are_in_the_form() {
    let m = trunk_recorder_plugin::describe::<Transcribe>();
    let form = m.config.unwrap();
    for k in SYSTEM_OVERRIDES {
        assert!(form["properties"][k].is_object(), "{k}");
    }
    assert_eq!(form["properties"]["apiKey"]["x-secret"], true);
    assert_eq!(form["properties"]["provider"]["x-enum-labels"], json!(["Deepgram", "OpenAI", "Groq", "AssemblyAI", "ElevenLabs", "OpenAI-compatible server"]));
}
