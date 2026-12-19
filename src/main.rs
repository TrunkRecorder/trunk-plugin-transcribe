//! Transcribe — a Trunk Recorder Pro plugin that has recorded calls transcribed by a hosted speech-to-text service,
//! and gives the transcripts to the recorder, which keeps them with their calls and passes them to the other plugins.
//!
//! The services are in [`provider`], one file each; everything else is the same for all of them.

mod provider;
mod segments;
mod settings;
mod usage;

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use chrono::NaiveDate;
use trunk_recorder_plugin::{
    Attempt, CallQueue, ConcludedCall, Host, Manifest, Plugin, Product, QueueOptions, Report, Setup, State, TalkgroupFilter, Topic, Transcript, format,
};

use provider::{Account, Failure, Heard, Http, Provider, Then};
use settings::{Config, SYSTEM_OVERRIDES, SystemConfig, limit_ms};
use usage::{Full, Limits, Reached, Usage};

/// An account with a service, shared by the systems whose settings come to the same one (the copy's
/// service, with the model, language and options they set).
struct Service {
    account: Account,
    /// Its name on the dashboard, and its lane in the queue.
    place: String,
    provider: Box<dyn Provider>,
    /// The notice that says it was refused, while it is.
    notice: String,
    refused: AtomicBool,
}

/// A system that's transcribed.
struct Target {
    id: u32,
    service: Arc<Service>,
    filter: TalkgroupFilter,
    daily_limit: Option<u64>,
    words: Vec<String>,
}

/// What the workers share.
struct Desk {
    host: Host,
    http: Http,
    /// By short name; `names`, the short name by system id: the same after a rename.
    targets: HashMap<String, Arc<Target>>,
    names: HashMap<u32, String>,
    min_ms: i64,
    usage: Mutex<Usage>,
    /// What the notice about usage last said.
    usage_said: Mutex<String>,
    /// The limits reached, each with a notice while it is.
    reached: Mutex<Reached>,
    /// Set as the plugin stops: what's still with a service then is left for next time.
    stop_by: Mutex<Option<Instant>>,
}

impl Desk {
    /// The system `call` is transcribed for; or why it isn't.
    fn wanted(&self, call: &ConcludedCall) -> Result<&Arc<Target>, String> {
        let c = &call.call;
        let t = self.targets.get(self.names.get(&c.system_id).unwrap_or(&c.short_name)).ok_or("system not transcribed")?;
        if !t.filter.passes(c.talkgroup) {
            return Err("talkgroup filter".into());
        }
        if c.encrypted && !c.decrypted {
            return Err("encrypted".into());
        }
        if !c.has_audio() {
            return Err("no audio".into());
        }
        if c.audio_ms() < self.min_ms {
            return Err(format!("shorter than {} s", self.min_ms as f64 / 1000.0));
        }
        Ok(t)
    }

    /// One try at a call.
    fn work(self: &Arc<Self>, call: &ConcludedCall) -> Attempt {
        let t = match self.wanted(call) {
            Ok(t) => t,
            Err(why) => return Attempt::Skip(why),
        };
        let wav = match std::fs::read(&call.files.wav) {
            Ok(w) => w,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Attempt::Skip("its audio is gone".into()),
            Err(e) => return Attempt::Retry(format!("can't read the audio: {e}")),
        };
        let billed = t.service.provider.billed_ms(call.call.audio_ms().max(0) as u64);
        let today = chrono::Local::now().date_naive();
        let taken = self.usage.lock().unwrap().take(today, t.id, billed, t.daily_limit);
        let taken = match taken {
            Ok(taken) => taken,
            Err(full) => {
                self.say_reached(today, full, t, &call.call.short_name);
                return Attempt::Skip(full.reason().into());
            }
        };
        // Before it's sent: a plugin that's killed has still counted it.
        self.say_usage();

        let heard = self.ask(t, wav);
        if heard.as_ref().is_err_and(|f| !f.charged) {
            self.usage.lock().unwrap().give_back(taken);
            self.say_usage();
        }
        match heard {
            Ok(heard) => {
                if t.service.refused.swap(false, Ordering::Relaxed) {
                    self.host.clear_notice(&t.service.notice);
                }
                // (Noise, a key-up: nothing said makes no transcript.)
                if !heard.text.trim().is_empty() {
                    let segments = segments::segments(&heard, &call.call.src_list);
                    let transcript = Transcript { text: heard.text, language: heard.language, model: t.service.account.model.clone(), segments };
                    self.host.product(Product::of_call(&call.path, &call.call, transcript));
                }
                Attempt::Done { url: String::new() }
            }
            Err(Failure { why, then, .. }) => match then {
                Then::Retry(None) => Attempt::Retry(why),
                Then::Retry(Some(wait)) => Attempt::Wait(why, wait),
                Then::GiveUp => Attempt::Fail(why),
                Then::Account => {
                    t.service.refused.store(true, Ordering::Relaxed);
                    self.host.notice(&t.service.notice, State::Warning, format!("{} refused: check its API key and credit ({why})", t.service.place));
                    Attempt::Fail(why)
                }
            },
        }
    }

    /// Ask the service, on a thread of its own: stopping doesn't wait for a slow one, as the recorder wouldn't for
    /// the plugin, and the calls still queued would be lost with it.
    fn ask(self: &Arc<Self>, t: &Arc<Target>, wav: Vec<u8>) -> Result<Heard, Failure> {
        let (tx, rx) = mpsc::channel();
        let (desk, t) = (self.clone(), t.clone());
        std::thread::spawn(move || {
            let _ = tx.send(t.service.provider.transcribe(&desk.http, &wav, &t.words));
        });
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(r) => return r,
                Err(mpsc::RecvTimeoutError::Timeout) if self.stop_by.lock().unwrap().is_none_or(|by| Instant::now() < by) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => return Err(Failure { why: "stopped while waiting".into(), then: Then::Retry(None), charged: true }),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Failure { why: "its thread ended".into(), then: Then::GiveUp, charged: true }),
            }
        }
    }

    /// Save what's been used, and say it on the card when it's changed by a minute.
    fn say_usage(&self) {
        let text = {
            let usage = self.usage.lock().unwrap();
            if let Err(e) = usage.save() {
                self.host.notice("usage-file", State::Warning, format!("Can't save the minutes used: a restart would forget them ({e})"));
            }
            usage.describe()
        };
        let mut said = self.usage_said.lock().unwrap();
        if *said != text {
            self.host.notice("usage", State::Ok, text.clone());
            *said = text;
        }
    }

    /// Warn that a limit's been reached, and say when it starts again: once, on the card and in the log.
    fn say_reached(&self, today: NaiveDate, full: Full, t: &Target, system: &str) {
        let id = if full == Full::System { t.id } else { 0 };
        let Some(until) = self.reached.lock().unwrap().add(today, full, id) else { return };
        let limits = self.usage.lock().unwrap().limits();
        let (what, limit) = match full {
            Full::Month => ("Monthly limit".to_string(), limits.month_ms),
            Full::Day => ("Daily limit".to_string(), limits.day_ms),
            Full::System => (format!("{system}'s daily limit"), t.daily_limit),
        };
        let minutes = limit.unwrap_or(0) as f64 / 60_000.0;
        let text = format!("{what} of {minutes} min reached: calls past it are skipped until {}, 00:00", until.format("%b %-d"));
        self.host.notice(limit_notice(full, id), State::Warning, text.clone());
        self.host.warn(text);
    }

    /// Take away the warnings of limits that have started again.
    fn start_again(&self, today: NaiveDate) {
        let over = self.reached.lock().unwrap().over(today);
        for (full, id) in &over {
            self.host.clear_notice(limit_notice(*full, *id));
        }
        if !over.is_empty() {
            self.host.info("transcribing again: a new day's limit");
        }
    }
}

fn limit_notice(full: Full, system: u32) -> String {
    match full {
        Full::Month => "limit-month".into(),
        Full::Day => "limit-day".into(),
        Full::System => format!("limit-system-{system}"),
    }
}

struct Transcribe {
    desk: Arc<Desk>,
    queue: CallQueue,
}

impl Plugin for Transcribe {
    type Config = Config;
    type SystemConfig = SystemConfig;

    fn manifest() -> Manifest {
        Manifest {
            name: "Transcribe".into(),
            subscribe: vec![Topic::CallConcluded],
            // What was decoded, not a smaller copy of it; every service takes it.
            audio_formats: vec![format::WAV.into()],
            system_overrides: SYSTEM_OVERRIDES.map(String::from).to_vec(),
            ..trunk_recorder_plugin::manifest!()
        }
    }

    fn start(host: Host, setup: Setup<Config, SystemConfig>) -> Result<Self, String> {
        let config = &setup.config;
        let mut services: Vec<Arc<Service>> = Vec::new();
        let (mut targets, mut names) = (HashMap::new(), HashMap::new());
        for s in &setup.systems {
            // (One that's turned off for the plugin isn't among them; one with nothing set is transcribed whole.)
            let own = s.config.clone().unwrap_or_default();
            let account = settings::account(config, s)?;
            let filter = own.talkgroups.filter_for(&s.short_name)?;
            let service = match services.iter().find(|x| x.account == account) {
                Some(x) => x.clone(),
                None => {
                    let provider = account.service.open(account.clone());
                    let notice = format!("account-{}", services.len());
                    let x = Arc::new(Service { place: account.place(), account, provider, notice, refused: AtomicBool::new(false) });
                    services.push(x.clone());
                    x
                }
            };
            let only = if filter.is_empty() { String::new() } else { format!(", talkgroups: {}", filter.describe()) };
            host.info(format!("transcribing {} with {} ({}){only}", s.short_name, service.place, service.account.model));
            if s.id != 0 {
                names.insert(s.id, s.short_name.clone());
            }
            let words = settings::words(&config.words, &own.system_words);
            targets.insert(s.short_name.clone(), Arc::new(Target { id: s.id, service, filter, daily_limit: limit_ms(own.system_daily_minutes), words }));
        }
        if targets.is_empty() {
            return Err("No system is transcribed: turn one on under Systems on this plugin's card in Setup".into());
        }
        let limits = Limits { day_ms: limit_ms(config.daily_minutes), month_ms: limit_ms(config.monthly_minutes) };
        let (usage, error) = Usage::load(&setup.data_dir.join("usage.json"), limits);
        if let Some(e) = error {
            host.warn(format!("can't read the minutes used, counting from 0: {e}"));
        }
        let desk = Arc::new(Desk {
            host: host.clone(),
            http: Http::default(),
            targets,
            names,
            min_ms: (config.min_seconds * 1000.0) as i64,
            usage: Mutex::new(usage),
            usage_said: Mutex::default(),
            reached: Mutex::default(),
            stop_by: Mutex::new(None),
        });
        let queue = start_queue(host, &setup.data_dir, config.at_once, &desk);
        Ok(Transcribe { desk, queue })
    }

    fn call_concluded(&mut self, call: ConcludedCall) -> Report {
        // (On every call, wanted or not: a warning doesn't outlast its day by long.)
        self.desk.start_again(chrono::Local::now().date_naive());
        // Those not for it are said at once, not behind the calls waiting for a service.
        match self.desk.wanted(&call) {
            Ok(_) => self.queue.push(call),
            Err(why) => Report::skipped(why),
        }
    }

    fn shutdown(&mut self, grace: Duration) {
        *self.desk.stop_by.lock().unwrap() = Some(Instant::now() + grace.mul_f64(0.6));
        self.queue.shutdown(grace);
    }
}

/// The queue, a lane for each service: one that's down holds up no other.
fn start_queue(host: Host, data_dir: &Path, threads: usize, desk: &Arc<Desk>) -> CallQueue {
    let opts = QueueOptions { threads: threads.clamp(1, 20), ..QueueOptions::saved_in(data_dir) };
    let (lanes, desk) = (desk.clone(), desk.clone());
    let lane = move |c: &ConcludedCall| lanes.wanted(c).map(|t| t.service.place.clone()).unwrap_or_default();
    CallQueue::start_by(host, opts, lane, move |c| desk.work(c))
}

fn main() {
    trunk_recorder_plugin::run::<Transcribe>();
}

#[cfg(test)]
mod tests;
