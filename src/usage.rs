//! The audio sent, by day and month, and the limits on it. Kept in the plugin's
//! data folder, so restarting doesn't start a day's limit again.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use chrono::{Datelike, Days, Months, NaiveDate};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default)]
pub struct Limits {
    pub day_ms: Option<u64>,
    pub month_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Used {
    date: NaiveDate,
    day_ms: u64,
    month_ms: u64,
    /// Today's, by system id.
    systems: BTreeMap<u32, u64>,
}

pub struct Usage {
    path: PathBuf,
    limits: Limits,
    used: Used,
}

/// Audio counted for a call about to be sent: [`Usage::give_back`] if it wasn't taken.
#[derive(Debug)]
pub struct Taken {
    date: NaiveDate,
    system: u32,
    ms: u64,
}

/// Why a call isn't sent. (The card counts calls by these.)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Full {
    Month,
    Day,
    System,
}

impl Full {
    pub fn reason(self) -> &'static str {
        match self {
            Full::Month => "monthly limit reached",
            Full::Day => "daily limit reached",
            Full::System => "system's daily limit reached",
        }
    }

    /// The day it starts again, when it was reached on `today`.
    fn until(self, today: NaiveDate) -> NaiveDate {
        match self {
            Full::Month => today.with_day(1).unwrap_or(today) + Months::new(1),
            Full::Day | Full::System => today + Days::new(1),
        }
    }
}

/// The limits that have been reached, until the day each starts again. A short call that still fits
/// doesn't end one: it would come and go with every call.
#[derive(Debug, Default)]
pub struct Reached(HashMap<(Full, u32), NaiveDate>);

impl Reached {
    /// `full` was reached (by `system`, when it's its own limit): the day it starts again, the first time.
    pub fn add(&mut self, today: NaiveDate, full: Full, system: u32) -> Option<NaiveDate> {
        let until = full.until(today);
        (self.0.insert((full, system), until) != Some(until)).then_some(until)
    }

    /// Those that have started again by `today`, taken off.
    pub fn over(&mut self, today: NaiveDate) -> Vec<(Full, u32)> {
        let over: Vec<_> = self.0.iter().filter(|(_, until)| **until <= today).map(|(k, _)| *k).collect();
        self.0.retain(|_, until| *until > today);
        over
    }
}

impl Usage {
    /// What `path` says was used; with an error when it's there and can't be read (counting from nothing).
    pub fn load(path: &Path, limits: Limits) -> (Usage, Option<String>) {
        let (used, error) = match std::fs::read(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Used::default(), None),
            read => match read.map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())) {
                Ok(u) => (u, None),
                Err(e) => (Used::default(), Some(e)),
            },
        };
        (Usage { path: path.into(), limits, used }, error)
    }

    /// Start a new day (and month) if `today` is one.
    fn turn(&mut self, today: NaiveDate) {
        let was = self.used.date;
        if was == today {
            return;
        }
        if (was.year(), was.month()) != (today.year(), today.month()) {
            self.used.month_ms = 0;
        }
        self.used.day_ms = 0;
        self.used.systems.clear();
        self.used.date = today;
    }

    /// Count `ms` of `system`'s audio, if it fits in every limit: the limits are never passed, however many are sent at once.
    pub fn take(&mut self, today: NaiveDate, system: u32, ms: u64, system_limit: Option<u64>) -> Result<Taken, Full> {
        self.turn(today);
        let over = |used: u64, limit: Option<u64>| limit.is_some_and(|l| used + ms > l);
        let own = self.used.systems.get(&system).copied().unwrap_or(0);
        if over(self.used.month_ms, self.limits.month_ms) {
            return Err(Full::Month);
        }
        if over(self.used.day_ms, self.limits.day_ms) {
            return Err(Full::Day);
        }
        if over(own, system_limit) {
            return Err(Full::System);
        }
        self.used.month_ms += ms;
        self.used.day_ms += ms;
        *self.used.systems.entry(system).or_default() += ms;
        Ok(Taken { date: today, system, ms })
    }

    /// The service didn't take it: it doesn't count after all.
    pub fn give_back(&mut self, t: Taken) {
        let now = self.used.date;
        if (t.date.year(), t.date.month()) == (now.year(), now.month()) {
            self.used.month_ms = self.used.month_ms.saturating_sub(t.ms);
        }
        if t.date == now {
            self.used.day_ms = self.used.day_ms.saturating_sub(t.ms);
            if let Some(s) = self.used.systems.get_mut(&t.system) {
                *s = s.saturating_sub(t.ms);
            }
        }
    }

    /// Written whole or not at all.
    pub fn save(&self) -> std::io::Result<()> {
        let new = self.path.with_extension("json.new");
        std::fs::write(&new, serde_json::to_vec(&self.used)?)?;
        std::fs::rename(&new, &self.path)
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// "Today 12 of 60 min · this month 340 min"
    pub fn describe(&self) -> String {
        let of = |used: u64, limit: Option<u64>| match limit {
            Some(l) => format!("{} of {} min", used / 60_000, l as f64 / 60_000.0),
            None => format!("{} min", used / 60_000),
        };
        format!("Today {} · this month {}", of(self.used.day_ms, self.limits.day_ms), of(self.used.month_ms, self.limits.month_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trunk_recorder_plugin::testing::temp_dir;

    const MIN: u64 = 60_000;

    fn day(m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, m, d).unwrap()
    }

    fn usage(day: u64, month: u64) -> Usage {
        let limit = |m: u64| (m > 0).then_some(m * MIN);
        Usage::load(&temp_dir("usage").join("usage.json"), Limits { day_ms: limit(day), month_ms: limit(month) }).0
    }

    #[test]
    fn a_days_limit_is_never_passed_and_starts_again_the_next() {
        let mut u = usage(60, 0);
        u.take(day(12, 15), 1, 59 * MIN, None).unwrap();
        assert_eq!(u.take(day(12, 15), 1, 2 * MIN, None).unwrap_err(), Full::Day);
        u.take(day(12, 15), 1, MIN, None).unwrap();
        assert_eq!(u.take(day(12, 15), 1, 1, None).unwrap_err(), Full::Day);
        u.take(day(12, 16), 1, 2 * MIN, None).unwrap();
        assert_eq!(u.describe(), "Today 2 of 60 min · this month 62 min");
    }

    #[test]
    fn a_limit_reached_is_said_once_until_it_starts_again() {
        let mut r = Reached::default();
        assert_eq!(r.add(day(12, 16), Full::Day, 0), Some(day(12, 17)));
        assert_eq!(r.add(day(12, 16), Full::Day, 0), None);
        assert_eq!(r.add(day(12, 16), Full::System, 2), Some(day(12, 17)));
        assert_eq!(r.add(day(12, 31), Full::Month, 0), NaiveDate::from_ymd_opt(2027, 1, 1));
        assert!(r.over(day(12, 16)).is_empty());
        assert_eq!(r.over(day(12, 17)).len(), 2);
        assert_eq!(r.add(day(12, 17), Full::Day, 0), Some(day(12, 18)));
    }

    #[test]
    fn a_months_limit_spans_days() {
        let mut u = usage(0, 10);
        u.take(day(11, 29), 1, 6 * MIN, None).unwrap();
        assert_eq!(u.take(day(11, 30), 1, 6 * MIN, None).unwrap_err(), Full::Month);
        u.take(day(12, 1), 1, 6 * MIN, None).unwrap();
    }

    #[test]
    fn a_systems_limit_is_its_own() {
        let mut u = usage(60, 0);
        u.take(day(12, 15), 1, 5 * MIN, Some(5 * MIN)).unwrap();
        assert_eq!(u.take(day(12, 15), 1, MIN, Some(5 * MIN)).unwrap_err(), Full::System);
        u.take(day(12, 15), 2, MIN, Some(5 * MIN)).unwrap();
    }

    #[test]
    fn what_wasnt_taken_is_given_back_to_the_day_it_came_from() {
        let mut u = usage(10, 0);
        let t = u.take(day(12, 15), 1, 10 * MIN, None).unwrap();
        u.give_back(t);
        let t = u.take(day(12, 15), 1, 10 * MIN, None).unwrap();
        u.take(day(12, 16), 1, 4 * MIN, None).unwrap();
        u.give_back(t);
        assert_eq!(u.describe(), "Today 4 of 10 min · this month 4 min");
    }

    #[test]
    fn its_kept_across_restarts() {
        let mut u = usage(60, 0);
        u.take(day(12, 15), 1, 30 * MIN, None).unwrap();
        u.save().unwrap();
        let (mut again, error) = Usage::load(&u.path, u.limits);
        assert_eq!((&again.used, error), (&u.used, None));
        assert_eq!(again.take(day(12, 15), 1, 31 * MIN, None).unwrap_err(), Full::Day);
        std::fs::write(&u.path, "{").unwrap();
        assert!(Usage::load(&u.path, u.limits).1.is_some());
    }
}
