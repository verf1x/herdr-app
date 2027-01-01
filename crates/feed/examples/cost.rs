//! What the feed costs: `cargo run --release -p feed --example cost [-- --check] [--shot <folder>] [--dark] [--native-fonts] [--plots] [--code]`.
//!
//! Real text layout, no window: the numbers are the main thread's work for a
//! frame, before the graphics card. `--check` ends with an error when a
//! figure is over its budget in docs/native/architecture.md.

use feed::{Feed, Rows, icons::Icons, look::Look};
use gpui::{
    AppContext, Entity, HeadlessAppContext, InputEvent, ScrollDelta, ScrollEvent, WindowHandle,
    point, px, size,
};
use std::{sync::Arc, time::Instant};
use talk::{Act, Body, Grown, Head, Item, Reached, Said, Status, Step, StepState, Update};

const TURNS: usize = 5000;

fn words(n: usize, count: usize) -> String {
    const WORDS: [&str; 16] = [
        "check", "login", "server", "button", "form", "list", "reply", "error", "request", "table",
        "screen", "field", "data", "speed", "window", "stream",
    ];
    (0..count)
        .map(|i| WORDS[(n * 7 + i * 13) % 16])
        .collect::<Vec<_>>()
        .join(" ")
}

fn code(n: usize, lines: usize) -> String {
    let body: String = (0..lines)
        .map(|i| {
            format!(
                "export const value{i} = compute({n}, \"{}\"); // {}\n",
                words(i, 3),
                words(i + n, 4)
            )
        })
        .collect();
    format!("```ts\n{body}```")
}

fn answer(n: usize) -> String {
    let rows: String = (0..6)
        .map(|i| format!("| {} | {} ms | {} |\n", words(i, 2), i * n, words(i + 3, 3)))
        .collect();
    format!(
        "## Step {n}\n\n{}.\n\n- {}\n- **{}**\n- `src/file{n}.ts`\n\n{}\n\n| Name | Time | Result |\n|---|---|---|\n{rows}\n{}\n\n",
        words(n, 40),
        words(n + 1, 8),
        words(n + 2, 5),
        code(n, 24),
        words(n + 9, 60)
    )
}

fn item(id: String, body: Body) -> Item {
    Item {
        id,
        at: 1_798_000_000_000,
        end: Some(1_798_000_065_000),
        over: false,
        body,
    }
}

fn talk(turns: usize) -> Vec<Item> {
    let mut items = vec![];
    for n in 0..turns {
        let said = Said {
            transition: None,
            text: format!("Next: {}", words(n, 12)),
            files: vec![],
            mid: false,
            reached: Reached::Taken,
            turn: Some("t".into()),
        };
        items.push(item(format!("u{n}"), Body::User(said)));
        for k in 0..3 {
            let mut step = Step::new(Act::Run {
                command: format!("npm run step-{n}-{k}"),
                about: String::new(),
            });
            step.state = StepState::Done;
            step.out = words(k, 30);
            items.push(item(format!("s{n}-{k}"), Body::Step(step)));
        }
        let mut answer = item(format!("a{n}"), Body::Text { text: answer(n) });
        answer.over = true;
        items.push(answer);
    }
    items
}

/// The agent is at work: the last turn grows.
fn head() -> Head {
    Head {
        status: Status::Working,
        since: 1_798_000_000_000,
        ..Head::default()
    }
}

struct Bench {
    cx: HeadlessAppContext,
    window: WindowHandle<Feed>,
    /// How many items there are; the last one is the answer that comes.
    count: usize,
    over: Vec<String>,
}

impl Bench {
    fn open(items: Vec<Item>) -> Self {
        let count = items.len();
        let text = gpui_platform::current_platform(true).text_system();
        let mut cx = HeadlessAppContext::with_platform(
            text,
            Arc::new(Icons),
            gpui_platform::current_headless_renderer,
        );
        let window = cx.open_window(size(px(900.), px(820.)), |_, cx| {
            gpui_base::init(cx);
            if std::env::args().any(|a| a == "--native-fonts") {
                let ui = include_bytes!("../../../assets/native-fonts/Geist-Regular.ttf");
                let code = include_bytes!("../../../assets/fonts/JetBrainsMono-Variable.ttf");
                cx.text_system()
                    .add_fonts(vec![ui.as_slice().into(), code.as_slice().into()])
                    .unwrap();
                feed::look::use_fonts("Geist".into(), "JetBrains Mono".into(), 14.);
            } else {
                feed::look::fonts(cx);
            }
            let dark = std::env::args().any(|a| a == "--dark");
            let look = if dark { Look::dark() } else { Look::light() };
            look.install(cx);
            cx.new(|cx| {
                let rows = Rows::new(0, items, &head());
                Feed::new(rows, head(), "/w/shop", "Claude Code", cx).goes_back(true)
            })
        });
        Self {
            cx,
            window: window.expect("a window without a screen"),
            count,
            over: vec![],
        }
    }

    /// One frame: what happens before it, the parsing it leads to, the drawing. Milliseconds of the main thread.
    fn frame(
        &mut self,
        happen: impl FnOnce(&Entity<Feed>, &mut gpui::Window, &mut gpui::App),
    ) -> f64 {
        let began = Instant::now();
        self.cx
            .update_window(self.window.into(), |root, window, cx| {
                happen(&root.downcast().expect("the feed"), window, cx);
            })
            .expect("the window");
        self.cx.run_until_parked();
        self.cx
            .update_window(self.window.into(), |_, window, cx| {
                window.draw(cx).clear(cx)
            })
            .expect("the window");
        began.elapsed().as_secs_f64() * 1000.
    }

    fn wheel(&mut self, dy: f32) -> f64 {
        self.frame(|_, window, cx| {
            let event = ScrollEvent {
                position: point(px(450.), px(400.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                ..Default::default()
            };
            window.dispatch_event(event.to_platform_input(), cx);
        })
    }

    fn say(&mut self, more: &str) -> f64 {
        let place = self.count - 1;
        let more = more.to_owned();
        let update = Update {
            grown: vec![Grown { place, more }],
            ..Update::default()
        };
        self.frame(|feed, _, cx| feed.update(cx, |feed, cx| feed.hear(update, cx)))
    }

    /// Another answer begins.
    fn begin(&mut self) {
        let text = Body::Text {
            text: String::new(),
        };
        let update = Update {
            items: vec![(self.count, item(format!("n{}", self.count), text))],
            ..Update::default()
        };
        self.count += 1;
        self.frame(|feed, _, cx| feed.update(cx, |feed, cx| feed.hear(update, cx)));
    }

    /// Prints a figure and holds its 99th of a hundred to `budget`.
    fn tell(&mut self, name: &str, mut all: Vec<f64>, budget: f64) {
        all.sort_by(f64::total_cmp);
        let part = |p: usize| all[(all.len() * p / 100).min(all.len() - 1)];
        println!(
            "{name:44} half {:5.2}  95th {:5.2}  99th {:5.2}  worst {:6.2} ms  of {budget}",
            part(50),
            part(95),
            part(99),
            part(100)
        );
        if part(99) > budget {
            self.over.push(name.to_owned());
        }
    }

    fn shot(&mut self, name: &str) {
        let Some(folder) = std::env::args().skip_while(|a| a != "--shot").nth(1) else {
            return;
        };
        let image = self
            .window
            .render_current_to_image(&mut self.cx)
            .expect("a picture");
        image
            .save(format!("{folder}/{name}.png"))
            .expect("the folder");
    }
}

/// Pieces of about `len` bytes, as a fast agent sends them between two frames.
fn pieces(text: &str, len: usize) -> impl Iterator<Item = &str> {
    text.as_bytes()
        .chunks(len)
        .map(|b| std::str::from_utf8(b).expect("plain words"))
}

/// Resident memory of this process, MB.
fn memory() -> f64 {
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<f64>()
        .expect("a number")
        / 1024.
}

fn plot_shapes(b: &mut Bench) -> usize {
    b.cx.update_window(b.window.into(), |root, _, cx| {
        let feed = root.downcast::<Feed>().unwrap();
        feed.read(cx).plot_shapes()
    })
    .unwrap()
}

fn moving_plot(b: &mut Bench) {
    // Use real pointer events. An unanswered press is a failure, even
    // when painting an unchanged area would easily pass the time limit.
    let point_at = |n: usize, y| point(px(225. + n as f32 * 2.), px(y));
    let button = gpui::MouseButton::Left;
    let press = |b: &mut Bench, y, down: bool| {
        b.frame(|_, window, cx| {
            let position = point_at(0, y);
            let event = if down {
                gpui::MouseDownEvent {
                    position,
                    button,
                    click_count: 1,
                    ..Default::default()
                }
                .to_platform_input()
            } else {
                gpui::MouseUpEvent {
                    position,
                    button,
                    click_count: 1,
                    ..Default::default()
                }
                .to_platform_input()
            };
            window.dispatch_event(event, cx);
        })
    };
    let y = (0..10)
        .find_map(|i| {
            let y = 10. + i as f32 * 10.;
            let before = plot_shapes(b);
            press(b, y, true);
            if plot_shapes(b) > before {
                Some(y)
            } else {
                press(b, y, false);
                None
            }
        })
        .expect("a slider that changes the plotted series");
    let before = plot_shapes(b);
    let all = (0..240)
        .map(|n| {
            b.frame(|_, window, cx| {
                let event = gpui::MouseMoveEvent {
                    position: point_at(n, y),
                    pressed_button: Some(button),
                    ..Default::default()
                };
                window.dispatch_event(event.to_platform_input(), cx);
            })
        })
        .collect();
    let made = plot_shapes(b) - before;
    assert!(made > 500, "only {made} paths during the drag");
    press(b, y, false);
    println!("240 slider movements produced {made} new paths");
    b.tell("8 series of 400 points with a slider", all, 6.);
}

/// Draw the same overlapping hexagons an even and an odd number of
/// times. Even-odd fill cancels every pair and leaves an invisible point.
fn overlapping_dots() {
    fn picture(n: usize) -> usize {
        let data = serde_json::json!({"type":"chart","kind":"scatter",
            "series":[{"values":vec![[1,1];n]}]});
        let text = format!("~~~visual\n{data}\n~~~");
        let mut b = Bench::open(vec![item("dots".into(), Body::Text { text })]);
        b.frame(|_, _, _| {});
        let image = b.window.render_current_to_image(&mut b.cx).unwrap();
        let pixels = image
            .enumerate_pixels()
            .filter(|(x, _, p)| {
                // Exclude the clock in the left margin.
                *x > image.width() / 4 && p[2].saturating_sub(p[0]) > 80 && p[2] > 150
            })
            .count();
        eprintln!("{n} overlapping points: {pixels} coloured pixels");
        b.shot(&format!("dots-{n}"));
        pixels
    }
    let odd = picture(61);
    let even = picture(62);
    assert!(
        odd >= 20 && even >= 20 && odd.abs_diff(even) <= odd / 10,
        "an even number of points punched a hole: {odd} vs {even}"
    );
}

fn minified(check: bool) {
    use feed::code::{Lang, Open, Spans};
    use std::hint::black_box;

    let lang = Lang::of("js").unwrap();
    let source = "log('shop',1);".repeat(150);
    let sample = |len| {
        let line = &source[..len];
        let mut times = Vec::with_capacity(400);
        let mut spans = Spans::new();
        for _ in 0..400 {
            spans.clear();
            let start = Instant::now();
            black_box(lang.line(black_box(line), Open::Nothing, &mut spans));
            times.push(start.elapsed());
        }
        times.sort_unstable();
        let median = times[200].as_secs_f64() * 1e6;
        let p99 = times[395].as_secs_f64() * 1e6;
        println!(
            "minified JS, {len} units, {} spans, median {median:.2} µs, p99 {p99:.2} µs",
            spans.len()
        );
        if check {
            assert_eq!(spans.is_empty(), len >= 2_000);
            assert!(p99 < 20_000.);
        }
        median
    };
    let short = sample(500);
    let long = sample(1_999);
    sample(2_000);
    if check {
        assert!(
            long < short * 6. + 1.,
            "four times as much text took too long"
        );
    }
}

fn main() {
    let code_only = std::env::args().any(|a| a == "--code");
    if code_only || !std::env::args().any(|a| a == "--native-fonts" || a == "--plots") {
        minified(std::env::args().any(|a| a == "--check"));
        if code_only {
            return;
        }
    }
    if std::env::args().any(|a| a == "--plots") {
        let series: Vec<_> = (0..8)
            .map(|j| {
                let values: Vec<_> = (0..400).map(|n| j * 100 + (n * 17 + j * 31) % 89).collect();
                serde_json::json!({"name":format!("Series {j}"), "values":values})
            })
            .collect();
        let data = serde_json::json!({"type":"chart","kind":"area","x":{"from":0,"to":399,"step":1},"series":series});
        let text = format!("~~~visual\n{data}\n~~~");
        let mut b = Bench::open(vec![item("plot".into(), Body::Text { text })]);
        b.frame(|_, _, _| {});
        let initial = plot_shapes(&mut b);
        let frames = (0..240)
            .map(|n| {
                b.frame(|_, w, cx| {
                    let event = gpui::MouseMoveEvent {
                        position: point(px(230. + n as f32 * 2.), px(150.)),
                        ..Default::default()
                    };
                    w.dispatch_event(event.to_platform_input(), cx);
                })
            })
            .collect();
        assert!(
            initial >= 16 && plot_shapes(&mut b) == initial,
            "a tooltip rebuilt the paths: {initial} to {}",
            plot_shapes(&mut b)
        );
        b.tell("8 series of 400 points with pointer", frames, 6.);
        let series:Vec<_>=(0..8).map(|i|serde_json::json!({"name":format!("Series {i}"),"values":format!("=100+k*sin(x/10+{i})")})).collect();
        let data = serde_json::json!({"inputs":[{"id":"k","value":20,"min":1,"max":100}],"body":[{"type":"chart","kind":"area","stack":true,"x":{"from":0,"to":399,"step":1},"series":series}]});
        let text = format!("~~~visual\n{data}\n~~~");
        let mut moving = Bench::open(vec![item("moving".into(), Body::Text { text })]);
        moving.frame(|_, _, _| {});
        moving.shot("drag-start");
        moving_plot(&mut moving);
        b.over.extend(moving.over.iter().cloned());
        moving.shot("drag-finish");
        overlapping_dots();
        if std::env::args().any(|a| a == "--check") && !b.over.is_empty() {
            std::process::exit(1);
        }
        return;
    }
    let mut empty = Bench::open(vec![]);
    empty.frame(|_, _, _| {});
    let before = memory();
    let items = talk(TURNS);
    let count = items.len();
    let mut b = Bench::open(items);
    let first = b.frame(|_, _, _| {});
    b.tell("the first frame of all of it", vec![first], 16.);
    b.shot("end");

    let up = (0..600).map(|_| b.wheel(83.)).collect();
    b.tell("scrolling up, 5,000 px a second", up, 4.);
    b.shot("middle");
    let jump = (0..60).map(|_| b.wheel(5000.)).collect();
    b.tell("scrolling up by six screens a frame", jump, 8.);

    println!(
        "memory of the talk after scrolling: {:.0} MB over an empty window of {before:.0} MB",
        memory() - before
    );

    // Apart from the memory above: what is freed stays with the process.
    let items = talk(TURNS);
    let began = Instant::now();
    drop(Rows::new(0, items.clone(), &head()));
    println!(
        "{TURNS} turns, {count} items, cut in {:.0} ms",
        began.elapsed().as_secs_f64() * 1000.
    );
    // As a window opens it: the engine gives the last 200 items at first.
    let began = Instant::now();
    let mut tail = Bench::open(items[count - 200..].to_vec());
    let opened = tail
        .frame(|_, _, _| {})
        .max(began.elapsed().as_secs_f64() * 1000.);
    drop(tail);
    b.tell("a talk opened, with its window", vec![opened], 100.);
    b.begin();
    let reply: String = (0..8).map(answer).collect();
    let both = pieces(&reply, 24)
        .take(600)
        .map(|p| b.say(p).max(b.wheel(40.)))
        .collect();
    b.tell("scrolling while an answer streams below", both, 4.);
    b.frame(|feed, _, cx| feed.update(cx, |feed, cx| feed.to_end(cx)));
    let stream = pieces(&reply, 24).map(|p| b.say(p)).collect();
    b.tell("following an answer as it streams", stream, 4.);
    b.shot("stream");

    b.begin();
    let long: String = (0..150).map(answer).collect();
    let all: Vec<f64> = pieces(&long, 200).map(|p| b.say(p)).collect();
    let tenth = all.len() / 10;
    println!("one answer of {} KB", long.len() / 1024);
    b.tell("  its first tenth", all[..tenth].to_vec(), 4.);
    b.tell("  its last tenth", all[all.len() - tenth..].to_vec(), 4.);

    b.begin();
    let file = code(1, 10_000);
    let all: Vec<f64> = pieces(&file, 1000).map(|p| b.say(p)).collect();
    println!("a code block of 10,000 lines");
    b.tell(
        "  its last tenth",
        all[all.len() - all.len() / 10..].to_vec(),
        4.,
    );
    let end = pieces("\n\nDone, and then on with it.", 9)
        .map(|p| b.say(p))
        .collect();
    b.tell("  the words after it", end, 4.);
    b.shot("code");

    if std::env::args().any(|a| a == "--check") && !b.over.is_empty() {
        eprintln!("over budget: {}", b.over.join(", "));
        std::process::exit(1);
    }
}
