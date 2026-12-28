//! Decides which readings of a variable are stored.
//!
//! History has to answer "did the value stay the same, or was data missing?".
//! So an unchanged value is stored again every `repeat_s`, the last moment a
//! value was still unchanged is stored just before a change, and when the
//! connection is lost the last value is stored once more marked bad, at the
//! last moment the server is known to have answered.
//!
//! No clocks and no network in here: the caller passes the time, in
//! milliseconds on the OPC UA server's clock.

use crate::config::Mode;
use kairox_core::{Point, Quality, Value};

/// A source time further ahead of the server than this is a wrong clock.
const FUTURE_MS: i64 = 3_600_000;
/// Source times before this are "not set" (1990).
const EPOCH_MS: i64 = 631_152_000_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rule {
    pub mode: Mode,
    pub speed_ms: i64,
    pub deadband: f64,
    pub repeat_ms: i64,
}

/// A reading as the server sent it.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub source_ts: Option<i64>,
    pub server_ts: Option<i64>,
    /// None when the server has no value to give (a bad reading).
    pub value: Option<Value>,
    pub quality: Quality,
}

/// What is remembered about one variable.
#[derive(Debug, Default, Clone)]
pub struct State {
    stored: Option<Point>,
    /// The newest reading, when the deadband kept it from being stored.
    skipped: Option<Point>,
    /// Data is missing up to now: store the next reading whatever it is.
    gap: bool,
}

impl State {
    /// State after a restart: `last` was the last value and a gap follows it.
    pub fn after_gap(last: Point) -> State {
        State { stored: Some(last), skipped: None, gap: true }
    }

    pub fn last(&self) -> Option<&Point> {
        self.skipped.as_ref().or(self.stored.as_ref())
    }

    pub fn in_gap(&self) -> bool {
        self.gap
    }

    fn store(&mut self, mut p: Point, out: &mut Vec<Point>) {
        if let Some(s) = &self.stored
            && p.ts <= s.ts
        {
            p.ts = s.ts + 1;
        }
        self.skipped = None;
        self.stored = Some(p.clone());
        out.push(p);
    }

    /// A reading arrived at `now`.
    pub fn reading(&mut self, r: Reading, rule: &Rule, now: i64, out: &mut Vec<Point>) {
        // A bad reading often has no value: keep the last one, marked bad.
        let (value, quality) = match r.value {
            Some(v) => (v, r.quality),
            None => match self.last() {
                Some(l) => (l.value.clone(), Quality::Bad),
                None => return,
            },
        };
        let usable = |t: &i64| *t > EPOCH_MS && *t <= now + FUTURE_MS;
        let ts = r.source_ts.filter(usable).or(r.server_ts.filter(usable)).unwrap_or(now);
        let point = |ts| Point { ts, value: value.clone(), quality, server_ts: r.server_ts.filter(usable) };

        if rule.mode == Mode::EveryCheck && !self.gap && self.stored.is_some() {
            // Stored by the next `tick`.
            self.skipped = Some(point(ts));
            return;
        }

        if self.gap || self.stored.is_none() {
            // A value that changed while we were away belongs at its own time.
            // An old, unchanged value is confirmed as of now.
            let slack = (2 * rule.speed_ms).max(5_000);
            let after_last = self.stored.as_ref().is_none_or(|s| ts > s.ts);
            let known_change = self.gap && after_last;
            self.gap = false;
            if after_last && ts + slack >= now {
                self.store(point(ts), out);
            } else {
                if known_change {
                    self.store(point(ts), out);
                }
                self.store(point(now), out);
            }
            return;
        }

        let last = self.stored.as_ref().expect("stored");
        // Not newer than what is stored, yet reported now: the device did not
        // give this change its own time.
        let ts = if ts <= last.ts { now.max(last.ts + 1) } else { ts };
        if last.quality == quality && !changed(&last.value, &value, rule.deadband) {
            self.skipped = Some(point(ts));
            return;
        }
        // The last moment before the change: the reading the deadband held
        // back, else the stored value one check earlier.
        let before = match self.skipped.take() {
            Some(s) if s.ts > last.ts && s.ts < ts => Some(s),
            _ => {
                let t = ts - rule.speed_ms;
                // Not for a value that changes at every check.
                (t - last.ts >= rule.speed_ms).then(|| Point { ts: t, server_ts: None, ..last.clone() })
            }
        };
        if let Some(b) = before {
            self.store(b, out);
        }
        self.store(point(ts), out);
    }

    /// Called at every check of the group while the server answers.
    pub fn tick(&mut self, rule: &Rule, now: i64, out: &mut Vec<Point>) {
        if self.gap {
            return;
        }
        let Some(last) = &self.stored else { return };
        let due = match rule.mode {
            Mode::EveryCheck => now > last.ts,
            Mode::OnChange => now - last.ts >= rule.repeat_ms,
        };
        if due {
            let l = self.last().expect("stored").clone();
            self.store(Point { ts: now, server_ts: None, ..l }, out);
        }
    }

    /// The server stopped answering; `alive` is when it last did.
    pub fn lost(&mut self, alive: i64, out: &mut Vec<Point>) {
        if self.gap {
            return;
        }
        let Some(l) = self.last().cloned() else { return };
        let ts = alive.max(l.ts + 1);
        // Confirm the last good value up to the moment of the loss.
        if self.stored.as_ref().is_some_and(|s| l.ts > s.ts) {
            self.store(l.clone(), out);
        }
        self.store(Point { ts, value: l.value, quality: Quality::Bad, server_ts: None }, out);
        self.gap = true;
    }
}

fn changed(old: &Value, new: &Value, deadband: f64) -> bool {
    match (old, new) {
        (Value::Long(a), Value::Long(b)) if deadband <= 0.0 => a != b,
        (Value::Long(_) | Value::Double(_), Value::Long(_) | Value::Double(_)) => {
            let d = (old.as_f64() - new.as_f64()).abs();
            if deadband > 0.0 { d > deadband } else { d != 0.0 }
        }
        _ => old != new,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: i64 = 1_800_000_000_000;

    fn rule(mode: Mode, deadband: f64) -> Rule {
        Rule { mode, speed_ms: 1000, deadband, repeat_ms: 600_000 }
    }

    fn r(ts: i64, v: f64) -> Reading {
        Reading { source_ts: Some(ts), server_ts: Some(ts), value: Some(Value::Double(v)), quality: Quality::Good }
    }

    fn short(out: &[Point]) -> Vec<(i64, f64, &'static str)> {
        out.iter().map(|p| (p.ts - T, p.value.as_f64(), p.quality.as_str())).collect()
    }

    #[test]
    fn unchanged_is_repeated_and_a_change_keeps_the_step() {
        let (mut s, rule, mut out) = (State::default(), rule(Mode::OnChange, 0.0), vec![]);
        s.reading(r(T, 5.0), &rule, T, &mut out);
        for t in (1000..=1_300_000).step_by(1000) {
            s.tick(&rule, T + t, &mut out);
        }
        s.reading(r(T + 1_400_000, 6.0), &rule, T + 1_400_000, &mut out);
        s.reading(r(T + 1_401_000, 7.0), &rule, T + 1_401_000, &mut out);
        assert_eq!(
            short(&out),
            [
                (0, 5.0, "good"),
                (600_000, 5.0, "good"),
                (1_200_000, 5.0, "good"),
                (1_399_000, 5.0, "good"),
                (1_400_000, 6.0, "good"),
                (1_401_000, 7.0, "good"),
            ]
        );
    }

    #[test]
    fn deadband_holds_small_changes_and_keeps_the_last_one() {
        let (mut s, rule, mut out) = (State::default(), rule(Mode::OnChange, 0.5), vec![]);
        for (i, v) in [10.0, 10.2, 10.4, 11.0].into_iter().enumerate() {
            let t = T + i as i64 * 1000;
            s.reading(r(t, v), &rule, t, &mut out);
        }
        assert_eq!(short(&out), [(0, 10.0, "good"), (2000, 10.4, "good"), (3000, 11.0, "good")]);
        // The repeat stores the newest value, not the older stored one.
        out.clear();
        s.reading(r(T + 4000, 11.1), &rule, T + 4000, &mut out);
        s.tick(&rule, T + 603_000, &mut out);
        assert_eq!(short(&out), [(603_000, 11.1, "good")]);
    }

    #[test]
    fn a_lost_connection_leaves_one_bad_mark() {
        let (mut s, rule, mut out) = (State::default(), rule(Mode::OnChange, 0.0), vec![]);
        s.reading(r(T, 5.0), &rule, T, &mut out);
        s.lost(T + 30_000, &mut out);
        s.lost(T + 40_000, &mut out);
        s.tick(&rule, T + 900_000, &mut out);
        // Back, value unchanged: the server still gives the old time.
        s.reading(r(T, 5.0), &rule, T + 3_600_000, &mut out);
        assert_eq!(short(&out), [(0, 5.0, "good"), (30_000, 5.0, "bad"), (3_600_000, 5.0, "good")]);
    }

    #[test]
    fn a_change_during_the_gap_keeps_its_own_time() {
        let (mut s, rule, mut out) = (State::default(), rule(Mode::OnChange, 5.0), vec![]);
        s.reading(r(T, 5.0), &rule, T, &mut out);
        s.lost(T + 30_000, &mut out);
        out.clear();
        s.reading(r(T + 100_000, 6.0), &rule, T + 3_600_000, &mut out);
        assert_eq!(short(&out), [(100_000, 6.0, "good"), (3_600_000, 6.0, "good")]);
    }

    #[test]
    fn an_old_first_value_is_stored_as_of_now() {
        let (mut s, rule, mut out) = (State::default(), rule(Mode::OnChange, 0.0), vec![]);
        s.reading(r(T - 86_400_000, 5.0), &rule, T, &mut out);
        assert_eq!(short(&out), [(0, 5.0, "good")]);
    }

    #[test]
    fn bad_readings_keep_the_last_value() {
        let (mut s, rule, mut out) = (State::default(), rule(Mode::OnChange, 0.0), vec![]);
        let bad = |t| Reading { source_ts: Some(t), server_ts: None, value: None, quality: Quality::Bad };
        s.reading(bad(T), &rule, T, &mut out);
        assert!(out.is_empty());
        s.reading(r(T + 1000, 5.0), &rule, T + 1000, &mut out);
        s.reading(bad(T + 2000), &rule, T + 2000, &mut out);
        s.reading(bad(T + 3000), &rule, T + 3000, &mut out);
        s.reading(r(T + 9000, 5.0), &rule, T + 9000, &mut out);
        assert_eq!(
            short(&out),
            [(1000, 5.0, "good"), (2000, 5.0, "bad"), (3000, 5.0, "bad"), (9000, 5.0, "good")]
        );
    }

    #[test]
    fn every_check_stores_each_time() {
        let (mut s, rule, mut out) = (State::default(), rule(Mode::EveryCheck, 0.0), vec![]);
        s.reading(r(T, 5.0), &rule, T, &mut out);
        s.tick(&rule, T + 1000, &mut out);
        s.reading(r(T + 1500, 6.0), &rule, T + 1500, &mut out);
        s.tick(&rule, T + 2000, &mut out);
        s.tick(&rule, T + 3000, &mut out);
        assert_eq!(
            short(&out),
            [(0, 5.0, "good"), (1000, 5.0, "good"), (2000, 6.0, "good"), (3000, 6.0, "good")]
        );
    }

    #[test]
    fn wrong_clocks_do_not_break_the_order() {
        let (mut s, rule, mut out) = (State::default(), rule(Mode::OnChange, 0.0), vec![]);
        // Year 2090, then "not set", then the same source time for a new value.
        s.reading(Reading { server_ts: Some(T), ..r(3_800_000_000_000, 1.0) }, &rule, T, &mut out);
        s.reading(Reading { source_ts: Some(0), server_ts: None, ..r(0, 2.0) }, &rule, T + 500, &mut out);
        s.reading(r(T + 500, 3.0), &rule, T + 900, &mut out);
        assert_eq!(short(&out), [(0, 1.0, "good"), (500, 2.0, "good"), (900, 3.0, "good")]);
    }

    #[test]
    fn a_restart_goes_on_after_the_gap() {
        let rule = rule(Mode::OnChange, 0.0);
        let mut out = vec![];
        let mut s = State::after_gap(Point::with_quality(T, Value::Double(5.0), Quality::Bad));
        s.tick(&rule, T + 700_000, &mut out);
        assert!(out.is_empty());
        s.reading(r(T - 1000, 5.0), &rule, T + 700_000, &mut out);
        assert_eq!(short(&out), [(700_000, 5.0, "good")]);
    }
}
