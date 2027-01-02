//! Independent sections of a 1,100 turn conversation. Simulate a reader,
//! a streaming agent and delayed engine results in the same window.
mod evicted;
mod opening;

use super::*;
use talk::history::{Cursor, Page as Slice, Read};

fn watch(from: usize, to: usize) -> Word {
    Word::News(News::Chat {
        chat: "a".into(),
        start: 2 * from,
        items: turns(from, to),
        head: Box::new(Head {
            paged: true,
            ..Default::default()
        }),
    })
}
fn reader(cx: &mut TestAppContext) -> Scene {
    let mut scene = Scene::three(cx);
    scene.hear(vec![watch(1000, 1100)]);
    scene.frame(500);
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::History { .. } | Request::Older { .. }))
    );
    scene
}

#[track_caller]
fn read(s: &mut Scene) -> Read {
    let mut pages = s.asked().into_iter().filter_map(|r| match r {
        Request::Older { .. } => panic!("a paged engine never needs a growing watch"),
        Request::History { chat, read } => {
            assert_eq!(chat, "a");
            Some(read)
        }
        _ => None,
    });
    let r = pages.next().expect("expected one independent read");
    assert_eq!(r.limit, 200);
    assert!(pages.next().is_none());
    r
}

fn response(r: &Read, start: usize, end: usize) -> Word {
    Word::News(News::History {
        chat: "a".into(),
        ticket: r.ticket,
        page: Some(Slice {
            start: start * 2,
            items: turns(start, end),
            newer: (1100 - end) * 2,
        }),
    })
}

fn none(r: &Read) -> Word {
    Word::News(News::History {
        chat: "a".into(),
        ticket: r.ticket,
        page: None,
    })
}

fn scroll_to_bottom(s: &mut Scene) {
    for _ in 0..70 {
        wheel(s, -600.);
        if s.sees("history-read") {
            return;
        }
    }
    panic!("a gap was not followed")
}

fn live(s: &Scene) -> (usize, usize) {
    s.shell.read_with(&s.cx, |shell, cx| {
        let feed = shell.model.read(cx).here().unwrap().feed.read(cx);
        (feed.latest().start(), feed.latest().end())
    })
}

#[gpui::test]
fn one_read_around_a_match_keeps_the_tail_streaming_and_the_draft(cx: &mut TestAppContext) {
    let mut s = reader(cx);
    s.write("my draft");
    s.seek("Delivery day 3.");
    s.found("Delivery day 3.", &[7]);
    let page = read(&mut s);
    assert_eq!(page.cursor, Cursor::At(7));
    s.hear(vec![response(&page, 0, 100)]);
    s.frame(70);
    assert_eq!(s.top(), (7, "Delivery day 3.".to_owned()));
    assert_eq!(live(&s), (2000, 2200));
    assert!(s.asked().is_empty());
    let was = offset(&s);
    s.keys("escape");
    s.adapter(true);
    s.hear(vec![Word::News(News::Update {
        chat: "a".into(),
        update: Box::new(Update {
            items: (2200..).zip(turns(1100, 1101)).collect(),
            ..Default::default()
        }),
    })]);
    s.frame(130);
    assert_eq!(offset(&s), was);
    assert_eq!(live(&s), (2000, 2202));
    s.control("New messages");
    assert_eq!(s.field(), "my draft");
    s.press("row-b");
    s.tell("b", Head::default());
    s.press("row-a");
    s.frame(230);
    assert_eq!(offset(&s), was);
    s.press("to-end");
    s.frame(60);
    assert_eq!(first(&s), 2000);
    assert!(s.sees("said-i2200"));
    assert!(!s.sees("to-end"));
    assert_eq!(s.field(), "my draft");
}

#[gpui::test]
fn the_latest_search_or_an_explicit_return_wins_over_delayed_pages(cx: &mut TestAppContext) {
    for extra in [0., 17., -17., 32.] {
        search_after_return(cx, extra);
    }
}

fn search_after_return(cx: &mut TestAppContext, extra: f32) {
    let mut s = reader(cx);
    let mut size = s.cx.update(|window, _| window.viewport_size());
    size.height += gpui::px(extra);
    s.cx.simulate_resize(size);
    s.frame(250);
    s.seek("Delivery");
    s.found("Delivery", &[7, 1501]);
    let early = read(&mut s);
    assert_eq!(early.cursor, Cursor::At(1501));
    s.keys("enter");
    let late = read(&mut s);
    assert_eq!(late.cursor, Cursor::At(7));
    s.hear(vec![response(&early, 725, 825)]);
    assert!(s.sees("history-read"));
    assert_eq!(first(&s), 2000);
    s.hear(vec![response(&late, 0, 100)]);
    s.frame(80);
    assert_eq!(s.top().0, 7);
    s.keys("enter");
    let miss = read(&mut s);
    s.press("to-end");
    s.hear(vec![response(&miss, 725, 825)]);
    s.frame(110);
    assert_eq!(first(&s), 2000);
    assert!(!s.sees("history-read"));
    let selection = |s: &Scene| s.model(|m| m.seeks.as_ref().map(|seek| (seek.at, seek.places.clone())));
    let current = Some((1, Some(vec![7, 1501])));
    assert_eq!(selection(&s), current, "returning to the end discarded the search");
    s.keys("cmd-f");
    assert_eq!(selection(&s), current, "refocusing reset the results");
    s.keys("enter");
    assert_eq!(selection(&s).map(|p| p.0), Some(0), "Enter did not select the previous result");
    let cancelled = read(&mut s);
    s.keys("escape");
    s.hear(vec![response(&cancelled, 0, 100)]);
    assert_eq!(first(&s), 2000);
}

#[gpui::test]
fn acknowledging_home_without_a_page_leaves_retry_in_the_original_chat(cx: &mut TestAppContext) {
    let mut s = reader(cx);
    s.adapter(true);
    s.keys("home");
    let lost = read(&mut s);
    assert_eq!(lost.cursor, Cursor::First);
    assert_ne!(s.last.get(), 0);
    s.hear(vec![Word::News(News::Reply {
        to: s.last.get(),
        error: None,
    })]);
    s.write("draft");
    s.press("row-b");
    s.tell("b", Head::default());
    s.write("another");
    s.frame(11_000);
    s.hear(vec![response(&lost, 0, 100)]);
    assert_eq!(s.field(), "another");
    assert!(!s.sees("history-read") && !s.sees("said-i0"));
    s.press("row-a");
    s.frame(230);
    assert_eq!(s.field(), "draft");
    assert!(s.sees("said-i2198"));
    s.spoken_click("Try again");
    let retry = read(&mut s);
    assert_eq!(retry.cursor, Cursor::First);
    assert_ne!(retry.ticket, lost.ticket);
    s.hear(vec![response(&retry, 0, 100)]);
    assert!(s.sees("said-i0"));
    assert_eq!(s.field(), "draft");
}

#[gpui::test]
fn a_silent_search_page_cannot_time_out_the_next_match(cx: &mut TestAppContext) {
    let mut s = reader(cx);
    s.adapter(true);
    s.seek("Delivery");
    s.found("Delivery", &[7, 1501]);
    let lost = read(&mut s);
    s.frame(11_000);
    s.control("Try again");
    s.press("history-read");
    let retry = read(&mut s);
    assert_ne!(retry.ticket, lost.ticket);
    assert_eq!(retry.cursor, lost.cursor);
    s.frame(6_000);
    s.press("seek-up");
    let next = read(&mut s);
    assert_eq!(next.cursor, Cursor::At(7));
    s.frame(5_000);
    s.control("Loading…");
    s.hear(vec![response(&retry, 725, 825), response(&next, 0, 100)]);
    s.frame(100);
    assert_eq!(s.top().0, 7);
    s.hear(vec![response(&lost, 725, 825)]);
    s.frame(11_000);
    assert_eq!(s.top().0, 7);
    assert!(!s.sees("history-read"));
}

#[gpui::test]
fn an_empty_or_mismatched_page_waits_for_an_explicit_retry(cx: &mut TestAppContext) {
    let mut s = reader(cx);
    s.adapter(true);
    beginning(&mut s);
    let r = read(&mut s);
    let Cursor::Before(key) = &r.cursor else {
        panic!()
    };
    assert_eq!(
        (key.id.as_str(), key.hint, key.at),
        ("i2000", Some(2000), Some(1))
    );
    s.control("Loading…");
    s.hear(vec![response(&r, 899, 999)]);
    s.control("Try again");
    wheel(&mut s, 160.);
    assert!(s.asked().is_empty());
    s.press("history-read");
    let retry = read(&mut s);
    assert_ne!(r.ticket, retry.ticket);
    s.hear(vec![none(&retry)]);
    s.spoken_click("Try again");
    let last = read(&mut s);
    let y = |s: &mut Scene| s.cx.debug_bounds("said-i2000").unwrap().top();
    let before = y(&mut s);
    s.hear(vec![response(&last, 900, 1000)]);
    s.frame(70);
    assert_eq!(first(&s), 1800);
    assert_eq!(y(&mut s), before);
    assert!(!s.sees("history-read"));
    assert!(s.asked().is_empty());
}

#[gpui::test]
fn a_page_of_newer_items_joins_the_live_range_without_replacing_its_text(cx: &mut TestAppContext) {
    let mut s = reader(cx);
    s.seek("Delivery day 900.");
    s.found("Delivery day 900.", &[1801]);
    let page = read(&mut s);
    s.hear(vec![response(&page, 875, 975)]);
    s.keys("escape");
    scroll_to_bottom(&mut s);
    let after = read(&mut s);
    let Cursor::After(key) = &after.cursor else {
        panic!()
    };
    assert_eq!(key.id, "i1949");
    let mut first_answer = turns(1000, 1001).pop().unwrap();
    first_answer.body = Body::Text {
        text: "A live correction.".into(),
    };
    s.hear(vec![Word::News(News::Update {
        chat: "a".into(),
        update: Box::new(Update {
            items: vec![(2001, first_answer)],
            ..Default::default()
        }),
    })]);
    let was = offset(&s);
    s.hear(vec![response(&after, 975, 1075)]);
    s.frame(40);
    assert_eq!(offset(&s), was);
    assert_eq!(live(&s), (1750, 2200));
    assert!(!s.sees("history-read"));
    s.seek("live correction");
    s.found("live correction", &[2001]);
    assert_eq!(s.top(), (2001, "A live correction.".into()));
    assert!(s.asked().is_empty());
}

#[gpui::test]
fn a_watch_that_moved_a_thousand_turns_recovers_the_same_row_by_id(cx: &mut TestAppContext) {
    let mut s = reader(cx);
    s.write("Check the shop");
    wheel(&mut s, 290.);
    let was = offset(&s);
    let top = |s: &Scene| {
        s.shell.read_with(&s.cx, |shell, cx| {
            let feed = shell.model.read(cx).here().unwrap().feed.read(cx);
            feed.list_row(feed.list().logical_scroll_top().item_ix)
                .unwrap()
        })
    };
    let anchor = top(&s);
    s.hear(vec![Word::Away("offline".into())]);
    s.frame(350);
    assert!(s.sees("notice-away"));
    assert_eq!(offset(&s), was);
    s.hear(vec![Word::Here]);
    s.rows(vec![row("a", 1, Status::Idle)], &[]);
    s.hear(vec![watch(2000, 2100)]);
    let page = read(&mut s);
    let Cursor::Around(ref key) = page.cursor else {
        panic!()
    };
    assert_eq!(key.id, format!("i{}", anchor.place));
    s.hear(vec![Word::News(News::History {
        chat: "a".into(),
        ticket: page.ticket,
        page: Some(Slice {
            start: 2000,
            items: turns(1000, 1100),
            newer: 2000,
        }),
    })]);
    s.frame(80);
    assert_eq!(top(&s), anchor);
    assert_eq!(offset(&s).offset_in_item, was.offset_in_item);
    assert_eq!(live(&s), (4000, 4200));
    assert!(!s.sees("notice-away") && !s.sees("history-read"));
    s.press("to-end");
    assert!(s.sees("said-i4198"));
    s.press_right("message-menu-4199");
    s.press("line-0");
    let copied = s.cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("Delivery day 2099."));
    assert_eq!(s.field(), "Check the shop");
}

#[gpui::test]
fn the_empty_composer_pages_the_feed_but_home_and_end_still_edit_a_draft(cx: &mut TestAppContext) {
    let mut s = reader(cx);
    assert!(s.sees("field: lit"));
    let end = offset(&s);
    s.keys("pageup");
    s.frame(70);
    let mid = offset(&s);
    assert!(mid.item_ix < end.item_ix);
    assert!(s.sees("to-end"));
    s.keys("pagedown");
    s.frame(70);
    assert_eq!(offset(&s), end);
    assert!(s.asked().is_empty());
    s.keys("home");
    let fetch = read(&mut s);
    assert_eq!(fetch.cursor, Cursor::First);
    s.hear(vec![response(&fetch, 0, 100)]);
    s.frame(70);
    assert!(s.sees("said-i0"));
    assert_eq!(offset(&s), gpui::ListOffset::default());
    s.keys("end");
    s.frame(70);
    assert!(s.sees("said-i2198"));
    s.write("draft");
    s.keys("home");
    s.write("first ");
    s.keys("end");
    s.write(" last");
    assert_eq!(s.field(), "first draft last");
    assert!(s.asked().is_empty());
    s.keys("pageup");
    s.frame(80);
    assert!(s.sees("said-i2198"));
    assert!(!s.sees("to-end"));
}

#[gpui::test]
fn a_new_live_tail_supersedes_a_pending_read_after_a_cut(cx: &mut TestAppContext) {
    let mut s = reader(cx);
    s.keys("home");
    let back = read(&mut s);
    s.hear(vec![
        Word::News(News::Update {
            chat: "a".into(),
            update: Box::new(Update {
                cut: Some(0),
                items: (0..).zip(turns(50, 53)).collect(),
                ..Default::default()
            }),
        }),
        response(&back, 0, 100),
    ]);
    s.frame(60);
    assert!(!s.sees("history-read"));
    assert_eq!(live(&s), (0, 6));
    assert!(s.sees("said-i104") && !s.sees("said-i0"));
}

#[gpui::test]
fn after_a_short_watch_a_page_starting_with_a_reply_stays_under_the_pointer(
    cx: &mut TestAppContext,
) {
    let mut s = Scene::three(cx);
    let mut items = turns(20, 40);
    items.remove(0);
    s.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 41,
        items,
        head: Box::new(Head {
            paged: true,
            ..Default::default()
        }),
    })]);
    s.frame(350);
    s.asked();
    beginning(&mut s);
    let r = read(&mut s);
    wheel(&mut s, -5.);
    let was = offset(&s);
    assert_eq!(s.top(), (41, "Delivery day 20.".into()));
    assert_eq!(was.offset_in_item, gpui::px(5.));
    let mut earlier = turns(0, 21);
    earlier.pop();
    s.hear(vec![Word::News(News::History {
        chat: "a".into(),
        ticket: r.ticket,
        page: Some(Slice {
            start: 0,
            items: earlier,
            newer: 39,
        }),
    })]);
    s.frame(100);
    assert_eq!(s.top(), (41, "Delivery day 20.".into()));
    assert_eq!(offset(&s).offset_in_item, was.offset_in_item);
    assert!(s.asked().is_empty());
}

fn location(s: &Scene) -> (usize, gpui::Pixels) {
    s.shell.read_with(&s.cx, |shell, cx| {
        let feed = shell.model.read(cx).here().unwrap().feed.read(cx);
        let at = feed.list().logical_scroll_top();
        (feed.list_row(at.item_ix).unwrap().place, at.offset_in_item)
    })
}

#[gpui::test]
fn the_same_wheel_travel_recovers_the_row_across_three_page_boundaries(cx: &mut TestAppContext) {
    let mut scene = reader(cx);
    wheel(&mut scene, 259.);
    let start = location(&scene);
    let mut first = 1000;
    let mut ticks = 0;
    while first > 700 {
        wheel(&mut scene, 287.);
        ticks += 1;
        assert!(ticks < 300);
        if scene.sees("history-read") {
            let at = location(&scene);
            let request = read(&mut scene);
            let Cursor::Before(ref anchor) = request.cursor else {
                panic!()
            };
            assert_eq!(anchor.id, format!("i{}", first * 2));
            scene.hear(vec![response(&request, first - 100, first)]);
            scene.frame(80);
            first -= 100;
            assert_eq!(location(&scene), at);
        }
    }
    assert!(location(&scene).0 < 1650);
    for _ in 0..ticks {
        wheel(&mut scene, -287.);
    }
    assert_eq!(location(&scene), start);
    assert!(scene.asked().is_empty());
}

#[gpui::test]
fn moving_through_an_empty_saved_chat_does_not_read_or_show_a_failure(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.hear(vec![watch(0, 0)]);
    scene.frame(350);
    scene.asked();
    scene.keys("home pageup pagedown end");
    scene.frame(200);
    assert!(scene.asked().is_empty());
    assert!(!scene.sees("history-read") && !scene.sees("to-end"));
    scene.write("order");
    assert_eq!(scene.field(), "order");
}

#[gpui::test]
fn the_next_word_only_builds_the_growing_turn(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let mut items = turns(0, 100);
    items.last_mut().unwrap().over = false;
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items,
        head: Box::new(Head {
            status: Status::Working,
            ..Default::default()
        }),
    })]);
    scene.frame(600);
    // Let the first screen finish preparing its margin, also on a
    // busy test machine where one pass might measure just one row.
    for _ in 0..32 {
        let callbacks = scene.cx.update(|window, cx| window.simulate_next_frame(cx));
        if callbacks == 0 {
            break;
        }
        scene.cx.run_until_parked();
    }
    let feed = scene.model(|m| m.here().unwrap().feed.clone());
    let grow = |s: &mut Scene| {
        let start = feed.read_with(&s.cx, |f, _| f.rows_drawn());
        s.hear(vec![Word::News(News::Update {
            chat: "a".into(),
            update: Box::new(Update {
                grown: vec![Grown {
                    place: 199,
                    more: " ok".into(),
                }],
                ..Default::default()
            }),
        })]);
        // The window can draw again between tokens, e.g. for a blinking
        // caret. Count both passes instead of sampling one frame.
        s.cx.update(|window, cx| window.draw(cx).clear(cx));
        feed.read_with(&s.cx, |f, _| f.rows_drawn() - start)
    };
    let first = grow(&mut scene);
    assert!(first >= 6, "{first}");
    for _ in 0..5 {
        let drawn = grow(&mut scene);
        assert!((1..=6).contains(&drawn), "built {drawn} after {first}");
    }
    let previous = feed.read_with(&scene.cx, |f, _| {
        assert!(
            f.rows()
                .words(199)
                .unwrap()
                .all()
                .ends_with(&" ok".repeat(6))
        );
        let row = (0..f.list().item_count())
            .find(|&n| {
                f.list_row(n).unwrap().place == 197
                    && matches!(f.list_row(n).unwrap().part, feed::Part::Words { .. })
            })
            .unwrap();
        f.list().bounds_for_item(row).unwrap()
    });
    let y = previous.top() + gpui::px(16.);
    let side = (previous.size.width - gpui::px(feed::WIDTH)).max(gpui::px(0.)) / 2.;
    let start = gpui::point(previous.left() + side + gpui::px(8.), y);
    let end = gpui::point(start.x + gpui::px(300.), y);
    let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::default());
    scene.cx.simulate_mouse_down(start, left, none);
    scene.cx.simulate_mouse_move(end, left, none);
    scene.cx.simulate_mouse_up(end, left, none);
    scene.cx.run_until_parked();
    grow(&mut scene);
    scene.keys("cmd-c");
    let copied = scene.cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("Delivery day 98."));
}
