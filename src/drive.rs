//! Hands and a stopwatch for `bench/`, only in a build with `--features bench`:
//! `{"drive": [step, …]}` on the control socket plays input into this window
//! from within, so the person's mouse and keyboard stay theirs, and answers
//! with what the frames cost meanwhile.
//!
//! Steps: `{"wheel": dy, "x", "y", "times", "every"}`, `{"click": [x, y]}`,
//! `{"key": "cmd-1"}`, `{"wait": ms}`.

use gpui::{AsyncWindowContext, InputEvent, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent, point, profiler, px};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn at(x: &Value, y: &Value) -> Point<Pixels> {
    point(px(x.as_f64().unwrap_or(0.) as f32), px(y.as_f64().unwrap_or(0.) as f32))
}

fn send(event: PlatformInput, cx: &mut AsyncWindowContext) {
    let _ = cx.update(|window, cx| {
        window.dispatch_event(event, cx);
    });
}

pub async fn run(steps: &Value, cx: &mut AsyncWindowContext) -> Value {
    profiler::set_trace_enabled(true);
    let mut frames = profiler::FrameTimingCollector::new();
    let began = Instant::now();
    for step in steps.as_array().into_iter().flatten() {
        if let Some(dy) = step["wheel"].as_f64() {
            let position = at(&step["x"], &step["y"]);
            let every = Duration::from_micros((step["every"].as_f64().unwrap_or(8.) * 1000.) as u64);
            // By the clock, not by sleeps in a row: a slow window gets the same
            // gesture as a fast one, only in fewer pieces.
            let (start, times) = (Instant::now(), step["times"].as_u64().unwrap_or(1) as u32);
            let mut done = 0;
            while done < times {
                let due = ((start.elapsed().as_nanos() / every.as_nanos().max(1)) as u32 + 1).min(times);
                if due > done {
                    let delta = ScrollDelta::Pixels(point(px(0.), px(dy as f32 * (due - done) as f32)));
                    send(ScrollEvent { position, delta, ..Default::default() }.to_platform_input(), cx);
                    done = due;
                }
                cx.background_executor().timer((start + every * done).saturating_duration_since(Instant::now())).await;
            }
        } else if let Some([x, y]) = step["click"].as_array().map(Vec::as_slice) {
            let position = at(x, y);
            send(MouseMoveEvent { position, ..Default::default() }.to_platform_input(), cx);
            send(MouseDownEvent { position, button: MouseButton::Left, click_count: 1, ..Default::default() }.to_platform_input(), cx);
            send(MouseUpEvent { position, button: MouseButton::Left, click_count: 1, ..Default::default() }.to_platform_input(), cx);
        } else if let Some(key) = step["key"].as_str() {
            match Keystroke::parse_with_os(key, gpui::OperatingSystem::Mac) {
                Ok(key) => drop(cx.update(|window, cx| window.dispatch_keystroke(key, cx))),
                Err(error) => return json!({ "error": error.to_string() }),
            }
        } else if let Some(ms) = step["wait"].as_u64() {
            cx.background_executor().timer(Duration::from_millis(ms)).await;
        } else {
            return json!({ "error": format!("no such step: {step}") });
        }
    }
    let took = began.elapsed();
    let events = frames.collect_unseen();
    profiler::set_trace_enabled(false);
    report(&events, took)
}

/// `work` is the main thread's time for a frame from its signal to its
/// submission, `gap` the time between two frames on the way to the screen.
fn report(events: &[profiler::FrameEvent], took: Duration) -> Value {
    let (mut work, mut draw, mut gap) = (vec![], vec![], vec![]);
    let (mut late, mut missed, mut drawn, mut before) = (0, 0, None, None::<Instant>);
    for event in events {
        match event {
            profiler::FrameEvent::Draw(frame) => {
                draw.push(frame.draw_duration());
                drawn = Some(*frame);
            }
            profiler::FrameEvent::Present(present) => {
                let Some(frame) = drawn.take() else { continue };
                work.extend(frame.work(present.present_start));
                late += u32::from(frame.is_late(present.present_start) == Some(true));
                missed += frame.missed_refreshes(present.present_start).unwrap_or(0);
                gap.extend(before.map(|b| present.present_start.duration_since(b)));
                before = Some(present.present_start);
            }
        }
    }
    json!({ "ms": took.as_millis() as u64, "frames": draw.len(), "late": late, "missed": missed, "work": spread(work), "draw": spread(draw), "gap": spread(gap) })
}

/// Milliseconds: the middle, the 95th and 99th of a hundred, the worst.
fn spread(mut all: Vec<Duration>) -> Value {
    all.sort();
    let part = |p: usize| all.get((all.len() * p / 100).min(all.len().saturating_sub(1))).map(|d| (d.as_secs_f64() * 1e5).round() / 100.);
    json!({ "p50": part(50), "p95": part(95), "p99": part(99), "max": part(100) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spread_names_the_middle_and_the_worst() {
        let all = (1..=100).rev().map(Duration::from_millis).collect();
        assert_eq!(spread(all), json!({ "p50": 51.0, "p95": 96.0, "p99": 100.0, "max": 100.0 }));
        assert_eq!(spread(vec![]), json!({ "p50": null, "p95": null, "p99": null, "max": null }));
    }
}
