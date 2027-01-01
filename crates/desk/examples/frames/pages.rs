//! Repeat a short path in the tail, then keep going through new pages.
//! Count the work done *when the new items arrive* separately. No disk
//! or engine work is included in a UI frame.
use super::*;
use std::cell::RefCell;
use std::ops::Range;
use std::time::Duration;
use talk::history::{Cursor, PAGE, Page as Slice, Read};

const ITEMS: usize = 4000;

fn part(range: Range<usize>) -> Vec<Item> {
    range
        .map(|n| {
            let body = if n.is_multiple_of(2) {
                Body::User(Said {
                    transition: None,
                    text: format!("Order {}", n / 2),
                    files: vec![],
                    mid: false,
                    reached: Reached::Taken,
                    turn: None,
                })
            } else {
                Body::Text {
                    text: format!("Delivery **{}**. {}", n / 2, words(n, 12)),
                }
            };
            item(format!("i{n}"), !n.is_multiple_of(2), body)
        })
        .collect()
}

fn wheel(b: &mut Bench, dy: f32) -> f64 {
    b.cx.advance_clock(Duration::from_millis(16));
    b.timed(|_, window, cx| {
        let event = ScrollEvent {
            position: point(px(530.), px(250.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
            ..Default::default()
        };
        window.dispatch_event(event.to_platform_input(), cx);
    })
}

fn location(b: &mut Bench) -> (usize, gpui::Pixels) {
    b.cx.update_window(b.window.into(), |root, _, cx| {
        let shell = root.downcast::<Shell>().unwrap();
        let feed = shell.read(cx).model.read(cx).here().unwrap().feed.read(cx);
        let at = feed.list().logical_scroll_top();
        (feed.list_row(at.item_ix).unwrap().place, at.offset_in_item)
    })
    .unwrap()
}

pub(super) fn run(b: &mut Bench, reads: &RefCell<Vec<Read>>) {
    let chat = "c1".to_string();
    b.hear(vec![News::Rows {
        revision: [0; 2],
        rows: (1..=5)
            .map(|n| Row {
                status: Status::Idle,
                ..row(n, 0)
            })
            .collect(),
        gone: vec![],
    }]);
    b.go(1);
    let mut before = ITEMS - PAGE;
    b.hear(vec![News::Chat {
        chat: chat.clone(),
        start: before,
        items: part(before..ITEMS),
        head: Box::new(Head {
            paged: true,
            ..Head::default()
        }),
    }]);
    wheel(b, 259.);
    let start = location(b);
    b.see("paging", "end");
    let mut repeated = vec![];
    for _ in 0..4 {
        for dy in [83., -83.] {
            for _ in 0..60 {
                repeated.push(wheel(b, dy));
            }
        }
        assert_eq!(location(b), start);
        assert!(reads.borrow().is_empty());
    }
    b.tell("4,000 items, same 4,980 px up and back", repeated, 8.);

    let mut up = vec![];
    let mut arrived = vec![];
    while before > 0 {
        assert!(up.len() < 2400, "stalled before {before}");
        up.push(wheel(b, 287.));
        if reads.borrow().is_empty() {
            continue;
        }
        let read = reads.borrow_mut().pop().unwrap();
        assert!(reads.borrow().is_empty());
        let Cursor::Before(anchor) = read.cursor else {
            panic!("read in the wrong direction")
        };
        assert_eq!(anchor.id, format!("i{before}"));
        assert_eq!(read.limit, PAGE);
        let position = location(b);
        arrived.push(b.hear(vec![News::History {
            chat: chat.clone(),
            ticket: read.ticket,
            page: Some(Slice {
                start: before - PAGE,
                items: part(before - PAGE..before),
                newer: ITEMS - before,
            }),
        }]));
        before -= PAGE;
        assert_eq!(position, location(b));
    }
    b.see("paging", "begin");
    assert!(location(b).0 < PAGE * 2);
    assert_eq!(arrived.len(), ITEMS / PAGE - 1);
    let down = (0..up.len()).map(|_| wheel(b, -287.)).collect();
    b.see("paging", "return");
    assert_eq!(location(b), start);
    assert!(reads.borrow().is_empty());
    println!(
        "{} wheel frames each way and {} reads",
        up.len(),
        arrived.len()
    );
    b.tell("4,000 items, scrolling through new pages", up, 8.);
    b.tell("4,000 items, a new page arrives", arrived, 16.);
    b.tell("4,000 items, scrolling all the way back", down, 8.);
}

/// A single answer can cover hundreds of screens. The expanded group
/// has the same number of rows but no Markdown to lay out.
fn long(b: &mut Bench, n: usize, items: Vec<Item>, name: &str) {
    b.go(n);
    let elapsed = b.hear(vec![News::Chat {
        chat: format!("c{n}"),
        start: 0,
        items,
        head: Box::default(),
    }]);
    b.tell(&format!("opening {name}"), vec![elapsed], 100.);
    let feed =
        b.cx.update_window(b.window.into(), |root, _, cx| {
            let shell = root.downcast::<Shell>().unwrap();
            shell.read(cx).model.read(cx).here().unwrap().feed.clone()
        })
        .unwrap();
    if n == 3 {
        for index in 0..2 {
            let time = b.frame(|_, cx| {
                feed.update(cx, |feed, cx| {
                    let part = feed.list_row(index).unwrap().part;
                    assert!(matches!(
                        part,
                        feed::Part::Worked { open: false } | feed::Part::Group { open: false, .. }
                    ));
                    feed.flip(index, cx);
                })
            });
            b.tell(
                &format!("opening fold {} in {name}", index + 1),
                vec![time],
                16.,
            );
        }
    }
    let top = |b: &mut Bench| {
        b.cx.update_window(b.window.into(), |_, _, cx| {
            let feed = feed.read(cx);
            assert!(feed.list().item_count() >= ITEMS);
            feed.list().logical_scroll_top().item_ix
        })
        .unwrap()
    };
    let mut frames = vec![];
    b.see(name, "early");
    let dy = if n == 3 { -287. } else { 287. };
    for dy in [dy, -dy] {
        let start = top(b);
        for _ in 0..300 {
            frames.push(wheel(b, dy));
        }
        let end = top(b);
        if (n == 3) == (dy < 0.) {
            assert!(
                start.abs_diff(end) > 400,
                "did not scroll {name} from {start} to {end}"
            );
            b.see(name, "far");
        }
    }
    b.tell(&format!("scrolling {name}"), frames, 8.);
}

pub(super) fn turns(b: &mut Bench) {
    let text = (0..ITEMS)
        .map(|i| format!("Order **{i}**. {}\n\n", words(i, 12)))
        .collect();
    long(
        b,
        2,
        vec![item("answer".into(), true, Body::Text { text })],
        "4,000 paragraphs",
    );
    let mut steps = (0..ITEMS)
        .map(|i| {
            let step = Step {
                state: StepState::Done,
                ..Step::new(Act::Run {
                    command: format!("test {i}"),
                    about: String::new(),
                })
            };
            item(format!("s{i}"), false, Body::Step(step))
        })
        .collect::<Vec<_>>();
    steps.push(item(
        "done".into(),
        true,
        Body::Text {
            text: "Done".into(),
        },
    ));
    long(b, 3, steps, "4,000 steps");
}

pub(super) fn tables(b: &mut Bench) {
    b.go(4);
    let mut frames = vec![];
    for round in 0..30 {
        let mut text = "| A | B | C | D | E | F | G | H | I | J |\n".to_string();
        text.push_str(&"|---".repeat(10));
        text.push_str("|\n");
        for first in (10..100).step_by(10) {
            for n in first..first + 10 {
                text.push_str(&format!("| {} ", n + round));
            }
            text.push_str("|\n");
        }
        let hold = b.hear(vec![News::Chat {
            chat: "c4".into(),
            start: 0,
            items: vec![item(format!("table{round}"), true, Body::Text { text })],
            head: Box::default(),
        }]);
        frames.push(hold);
    }
    b.tell("a new table of 100 cells", frames, 16.);
    b.see("table", "ready");
}

/// Short replies leave a number of earlier turns visible. Count row
/// builds as well as time, since redrawing every turn here is still fast.
pub(super) fn words_above(b: &mut Bench) {
    b.go(5);
    let mut items = part(0..PAGE);
    items.last_mut().unwrap().over = false;
    b.hear(vec![News::Chat {
        chat: "c5".into(),
        start: 0,
        items,
        head: Box::new(Head {
            status: Status::Working,
            ..Head::default()
        }),
    }]);
    let feed =
        b.cx.update_window(b.window.into(), |root, _, cx| {
            let shell = root.downcast::<Shell>().unwrap();
            shell.read(cx).model.read(cx).here().unwrap().feed.clone()
        })
        .unwrap();
    let count = |b: &mut Bench| {
        b.cx.update_window(b.window.into(), |_, _, cx| feed.read(cx).rows_drawn())
            .unwrap()
    };
    let mut timings = vec![];
    let mut builds = vec![];
    b.cx.advance_clock(Duration::from_millis(650));
    b.frame(|_, _| {});
    for _ in 0..180 {
        let before = count(b);
        let update = News::Update {
            chat: "c5".into(),
            update: Box::new(Update {
                grown: vec![Grown {
                    place: PAGE - 1,
                    more: " ok".into(),
                }],
                ..Default::default()
            }),
        };
        let frame = b.hear(vec![update]);
        timings.push(frame);
        builds.push(count(b) - before);
    }
    let initial = builds[0];
    builds.sort_unstable();
    println!(
        "180 words: {initial} rows on first, {} median, {} worst",
        builds[90], builds[179]
    );
    assert!(initial >= 6 && (1..=6).contains(&builds[90]) && builds[90] * 2 < initial);
    b.tell("a new word with earlier turns visible", timings, 8.);
    b.see("words", "ready");
}
