//! Optional timings for one GPUI application. Only fixed component names and
//! durations leave the UI thread. Disabled windows own no timer.
use gpui::{App, Global, Task};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Write;
use std::rc::Rc;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(16);
const EVERY: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Cost {
    count: u64,
    sum: Duration,
    longest: Duration,
    slow: u64,
}

fn ms(value: Duration) -> f64 {
    value.as_micros() as f64 / 1000.
}

impl Cost {
    fn record(&mut self, took: Duration) {
        self.count += 1;
        self.sum += took;
        self.longest = self.longest.max(took);
        self.slow += u64::from(took > Duration::from_millis(8));
    }

    fn summary(&self) -> Value {
        json!({
            "count": self.count,
            "avg_ms": ms(self.sum)/self.count.max(1) as f64,
            "max_ms": ms(self.longest),
            "over_8": self.slow,
        })
    }
}

struct Period {
    since: Instant,
    last: Instant,
    stall: Duration,
    parts: BTreeMap<&'static str, Cost>,
}

impl Period {
    fn new(now: Instant) -> Self {
        Self {
            since: now,
            last: now,
            stall: Duration::ZERO,
            parts: BTreeMap::new(),
        }
    }

    fn tick(&mut self, now: Instant) -> Option<Value> {
        self.stall = self.stall.max((now - self.last).saturating_sub(TICK));
        self.last = now;
        (now - self.since >= EVERY).then(|| self.finish(now))
    }

    fn finish(&mut self, now: Instant) -> Value {
        self.parts.entry("window").or_default();
        let parts: serde_json::Map<_, _> = self
            .parts
            .iter()
            .map(|(name, cost)| ((*name).into(), cost.summary()))
            .collect();
        let report =
            json!({"elapsed_ms":ms(now-self.since), "stall_ms":ms(self.stall), "parts":parts});
        *self = Self::new(now);
        report
    }
}

fn report(value: Value) {
    let _ = writeln!(std::io::stderr().lock(), "native-perf {value}");
}

struct Recording {
    data: Rc<RefCell<Period>>,
    _timer: Task<()>,
}
impl Global for Recording {}

pub fn active(cx: &App) -> bool {
    cx.has_global::<Recording>()
}

pub fn toggle(cx: &mut App) {
    if active(cx) {
        let session = cx.remove_global::<Recording>();
        report(session.data.borrow_mut().finish(Instant::now()));
        return;
    }
    let data = Rc::new(RefCell::new(Period::new(Instant::now())));
    let clock = data.clone();
    let task = cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(TICK).await;
            if let Some(value) = clock.borrow_mut().tick(Instant::now()) {
                report(value);
            }
        }
    });
    cx.set_global(Recording { data, _timer: task });
}

/// Measure assembly of a component, including early exits.
#[must_use]
pub struct Sample {
    name: &'static str,
    began: Instant,
    data: Rc<RefCell<Period>>,
}

impl Drop for Sample {
    fn drop(&mut self) {
        let took = self.began.elapsed();
        self.data
            .borrow_mut()
            .parts
            .entry(self.name)
            .or_default()
            .record(took);
    }
}

pub fn sample(name: &'static str, cx: &App) -> Option<Sample> {
    cx.try_global::<Recording>().map(|r| Sample {
        name,
        began: Instant::now(),
        data: r.data.clone(),
    })
}

/// A root render returns before GPUI lays out and paints its children. The
/// deferred effect runs after this draw. It does not request another frame.
pub fn frame(cx: &mut App) {
    if let Some(sample) = sample("window", cx) {
        cx.defer(move |_| drop(sample));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_excess_time_is_a_stall_and_a_new_period_starts_empty() {
        let began = Instant::now();
        let mut period = Period::new(began);
        for n in [2, 8, 11] {
            period
                .parts
                .entry("feed")
                .or_default()
                .record(Duration::from_millis(n));
        }
        let mut now = began;
        for _ in 0..310 {
            now += TICK;
            assert!(period.tick(now).is_none());
        }
        now += TICK + Duration::from_millis(48);
        let value = period.tick(now).unwrap();
        assert_eq!(value["elapsed_ms"], 5024.0);
        assert_eq!(value["stall_ms"], 48.0);
        assert_eq!(
            value["parts"]["feed"],
            json!({"count":3, "avg_ms":7., "max_ms":11., "over_8":1})
        );
        assert_eq!(value["parts"]["window"]["count"], 0);
        assert!(period.tick(now + TICK).is_none());
        let next = period.finish(now + TICK);
        assert_eq!(next["stall_ms"], 0.0);
        assert!(next["parts"].get("feed").is_none());
    }
}
