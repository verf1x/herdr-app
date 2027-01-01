//! Prompt search and the message rail, using the same GPUI mouse path as the
//! conversation. Each turn has two items, with an even numbered prompt.
use super::{
    seek::{history, turns},
    *,
};
use gpui::{ScrollDelta, ScrollEvent, point, px};

fn over(scene: &mut Scene, selector: &'static str) {
    let point = scene
        .cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("no {selector}"))
        .center();
    scene
        .cx
        .simulate_mouse_move(point, None, Modifiers::default());
    scene.cx.run_until_parked();
}

fn wheel(scene: &mut Scene, selector: &'static str, dy: f32) {
    let position = scene.cx.debug_bounds(selector).unwrap().center();
    scene.cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
        ..Default::default()
    });
    scene.frame(20);
}

fn at(scene: &Scene) -> usize {
    scene.shell.read_with(&scene.cx, |s, cx| {
        let feed = s.model.read(cx).here().unwrap().feed.read(cx);
        let index = feed.list().logical_scroll_top().item_ix;
        feed.list_row(index).unwrap().place
    })
}

fn outline(scene: &mut Scene, n: usize, anchor: &str, at: u64) {
    let mut list = talk::prompts::Outline::default();
    for (i, item) in turns(0, n).iter().enumerate() {
        list.push(i, item)
    }
    scene.hear(vec![Word::News(News::Outline {
        chat: "a".into(),
        before: 2 * n,
        first: Some((anchor.into(), at)),
        prompts: list.prompts,
    })]);
}

#[gpui::test]
fn the_rail_keeps_both_ends_and_scrolls_one_prompt_at_a_time(cx: &mut TestAppContext) {
    let mut s = history(cx, 0, 300);
    let initial = at(&s);
    assert!(s.sees("message-rail") && s.sees("prompt-mark-19") && !s.sees("prompt-mark-20"));
    assert!(s.sees("active-prompt-299"));
    over(&mut s, "prompt-mark-0");
    assert!(s.sees("prompt-count: 1 of 300") && s.sees("prompt-reply: Delivery day 0."));
    wheel(&mut s, "prompt-mark-0", -7.);
    assert!(s.sees("prompt-0") && s.sees("active-prompt-0"));
    wheel(&mut s, "prompt-mark-0", 6.);
    wheel(&mut s, "prompt-mark-0", -8.);
    assert!(s.sees("active-prompt-0"));
    wheel(&mut s, "prompt-mark-0", -9.);
    assert!(s.sees("prompt-reply: Delivery day 1.") && s.sees("active-prompt-1"));
    wheel(&mut s, "prompt-1", -100.);
    assert!(s.sees("prompt-count: 3 of 300") && s.sees("active-prompt-2"));
    assert_eq!(at(&s), initial);
    s.press("prompt-2");
    assert!(!s.sees("prompts"));
    assert_eq!(at(&s), 4);
    s.press("prompt-mark-19");
    assert!(s.sees("said-i598"));
}

#[gpui::test]
fn moving_from_the_scale_into_the_preview_keeps_it_open(cx: &mut TestAppContext) {
    let mut s = history(cx, 0, 12);
    over(&mut s, "prompt-mark-5");
    assert!(s.sees("prompt-reply: Delivery day 5."));
    over(&mut s, "prompt-4");
    s.frame(150);
    assert!(s.sees("prompts"));
    over(&mut s, "row-b");
    s.frame(150);
    assert!(!s.sees("prompts"));
    over(&mut s, "prompt-mark-4");
    s.press("find-prompts");
    assert!(s.sees("close-prompts"));
    s.write("order 4");
    assert!(s.sees("prompt-count: 1 of 1"));
    s.press("close-prompts");
    s.write("answer");
    assert_eq!(s.field(), "answer");
}

#[gpui::test]
fn find_only_my_messages_keeps_the_draft_and_jumps_with_enter(cx: &mut TestAppContext) {
    let mut s = history(cx, 0, 40);
    s.write("draft");
    s.keys("cmd-shift-h");
    assert!(s.sees("close-prompts"));
    s.write("delivery");
    assert!(s.sees("no-prompts"));
    s.keys("enter");
    assert!(s.sees("no-prompts"));
    s.keys("cmd-a");
    s.write(" Order 1 ");
    assert!(s.sees("prompt-count: 11 of 11") && s.sees("prompt-reply: Delivery day 19."));
    s.keys("up up down");
    assert!(s.sees("prompt-count: 10 of 11"));
    s.keys("enter");
    assert_eq!(at(&s), 36);
    assert!(!s.sees("prompts"));
    assert_eq!(s.field(), "draft");
    s.write(" ready");
    assert_eq!(s.field(), "draft ready");
    assert!(
        !s.asked()
            .iter()
            .any(|r| matches!(r, Request::Send { .. } | Request::Look { .. }))
    );
}

#[gpui::test]
fn another_search_or_thread_retires_the_panel_even_in_a_narrow_window(cx: &mut TestAppContext) {
    let mut s = history(cx, 0, 12);
    s.cx.simulate_resize(gpui::size(px(660.), px(600.)));
    s.frame(120);
    assert!(!s.sees("message-rail"));
    s.keys("cmd-f");
    assert!(s.sees("seek"));
    s.keys("cmd-shift-h");
    assert!(!s.sees("seek") && s.sees("close-prompts"));
    s.keys("cmd-f");
    assert!(!s.sees("prompts") && s.sees("seek"));
    s.keys("cmd-shift-h escape");
    assert!(!s.sees("prompts"));
    s.keys("cmd-shift-h");
    s.press("row-b");
    s.tell("b", Head::default());
    s.press("row-a");
    assert!(!s.sees("prompts") && !s.sees("seek"));
}

#[gpui::test]
fn an_outline_is_anchored_and_a_pick_fetches_only_the_missing_range(cx: &mut TestAppContext) {
    let mut s = history(cx, 100, 110);
    s.keys("cmd-shift-h");
    s.write("order 42");
    assert!(s.sees("no-prompts"));
    outline(&mut s, 100, "other", 1);
    outline(&mut s, 100, "i200", 2);
    assert!(s.sees("no-prompts"));
    outline(&mut s, 100, "i200", 1);
    assert!(s.sees("prompt-count: 1 of 1") && s.sees("prompt-reply: Delivery day 42."));
    s.press("prompt-42");
    assert!(s.asked().contains(&Request::Older {
        chat: "a".into(),
        before: 200,
        count: 136
    }));
    s.hear(vec![Word::News(News::Older {
        chat: "a".into(),
        start: 64,
        items: turns(32, 100),
    })]);
    s.frame(100);
    assert_eq!(at(&s), 84);
    s.keys("cmd-shift-h");
    assert!(s.sees("prompt-count: 43 of 110"));
}

#[gpui::test]
fn a_page_that_arrived_before_its_outline_is_not_counted_twice(cx: &mut TestAppContext) {
    let mut s = history(cx, 100, 110);
    s.hear(vec![Word::News(News::Older {
        chat: "a".into(),
        start: 180,
        items: turns(90, 100),
    })]);
    outline(&mut s, 100, "i200", 1);
    s.keys("cmd-shift-h");
    assert!(s.sees("prompt-count: 110 of 110"));
    s.write("order 95");
    assert!(s.sees("prompt-count: 1 of 1"));
    s.press("prompt-95");
    assert_eq!(at(&s), 190);
    assert!(!s.asked().iter().any(|r| matches!(r, Request::Older { .. })));
}

#[gpui::test]
fn passing_over_a_thread_does_not_read_its_history(cx: &mut TestAppContext) {
    let mut s = Scene::three(cx);
    s.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 200,
        items: turns(100, 110),
        head: Box::default(),
    })]);
    s.frame(50);
    s.press("row-b");
    s.frame(300);
    assert!(
        !s.asked()
            .iter()
            .any(|r| matches!(r, Request::Outline { .. }))
    );
    s.press("row-a");
    s.frame(300);
    assert!(s.asked().contains(&Request::Outline {
        chat: "a".into(),
        before: 200
    }));
}

#[gpui::test]
fn the_current_answer_crosses_the_boundary_without_indexing_thoughts(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let mut items = turns(0, 8);
    let answer = items[1].clone();
    let mut index = talk::prompts::Outline::default();
    index.push(0, &items[0]);
    items.remove(0);
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 1,
        items,
        head: Box::default(),
    })]);
    scene.hear(vec![Word::News(News::Outline {
        chat: "a".into(),
        before: 1,
        first: Some((answer.id, answer.at)),
        prompts: index.prompts,
    })]);
    scene.frame(300);
    over(&mut scene, "prompt-mark-0");
    assert!(scene.sees("prompt-reply: Delivery day 0."));
    scene.hear(vec![Word::News(News::Update {
        chat: "a".into(),
        update: Box::new(Update {
            grown: vec![Grown {
                place: 1,
                more: " Before noon.".into(),
            }],
            ..Default::default()
        }),
    })]);
    assert!(scene.sees("prompt-reply: Delivery day 0. Before noon."));
    scene.press("find-prompts");
    scene.write("order 7");
    assert!(scene.sees("prompt-count: 1 of 1"));
    scene.hear(vec![Word::News(News::Update {
        chat: "a".into(),
        update: Box::new(Update {
            cut: Some(14),
            ..Default::default()
        }),
    })]);
    assert!(scene.sees("no-prompts"));
    scene.hear(vec![Word::News(News::Update {
        chat: "a".into(),
        update: Box::new(Update {
            items: turns(7, 8)
                .into_iter()
                .enumerate()
                .map(|(i, row)| (i + 14, row))
                .collect(),
            ..Default::default()
        }),
    })]);
    assert!(scene.sees("prompt-count: 1 of 1"));
}

#[gpui::test]
fn an_uncounted_record_waits_for_a_reader_then_keeps_the_same_prompt(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: turns(100, 110),
        head: Box::new(Head {
            earlier: true,
            ..Default::default()
        }),
    })]);
    scene.frame(500);
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Outline { .. }))
    );
    over(&mut scene, "prompt-mark-2");
    assert!(scene.sees("prompt-reply: Delivery day 102."));
    assert!(scene.asked().contains(&Request::Outline {
        chat: "a".into(),
        before: 0
    }));
    scene.hear(vec![Word::News(News::Counted {
        chat: "a".into(),
        added: 200,
    })]);
    outline(&mut scene, 100, "i200", 1);
    assert!(
        scene.sees("prompt-reply: Delivery day 102.") && scene.sees("prompt-count: 103 of 110")
    );
    scene.press("find-prompts");
    scene.write("order 42");
    scene.press("prompt-42");
    scene.press("row-b");
    scene.tell("b", Head::default());
    scene.hear(vec![Word::News(News::Older {
        chat: "a".into(),
        start: 64,
        items: turns(32, 100),
    })]);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
    assert!(!scene.sees("prompts"));
}

#[gpui::test]
fn a_search_match_can_continue_without_moving_the_original_feed(cx: &mut TestAppContext) {
    let mut s = history(cx, 0, 300);
    let before = at(&s);
    over(&mut s, "prompt-mark-0");
    s.press("find-prompts");
    s.write("Order 172");
    s.frame(100);
    assert!(s.sees("prompt-count: 1 of 1"));
    s.press("continue-prompt");
    assert!(s.sees("branch: Order 172") && !s.sees("prompts"));
    s.press("copy-brief");
    assert!(s.asked().iter().any(|r| matches!(r, Request::Kit {
        command:talk::kit::Kit::Transfer{pick:Some(o),copy:true,..}, ..
    } if o.through.as_ref().is_some_and(|t|t.id=="i344" && t.at==1))));
    assert_eq!(before, at(&s));
}

#[gpui::test]
fn a_rail_jump_fetches_one_bounded_section_and_preserves_every_other_preview(
    cx: &mut TestAppContext,
) {
    use talk::history::{Cursor, Page as Slice};
    let mut s = Scene::three(cx);
    s.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 2000,
        items: turns(1000, 1100),
        head: Box::new(Head {
            paged: true,
            ..Default::default()
        }),
    })]);
    s.frame(450);
    outline(&mut s, 1000, "i2000", 1);
    s.keys("cmd-shift-h");
    s.write("order 42");
    // The other matches are 420..=429, with the most recent selected.
    assert!(s.sees("prompt-count: 11 of 11"));
    s.keys("up up up up up up up up up up");
    assert!(s.sees("prompt-count: 1 of 11"));
    s.press("prompt-42");
    let asked = s.asked();
    let mut history = asked.iter().filter_map(|r| {
        if let Request::History { read, .. } = r {
            Some(read)
        } else {
            None
        }
    });
    let read = history.next().unwrap();
    assert!(history.next().is_none());
    assert_eq!(read.limit, 200);
    let Cursor::Around(ref at_item) = read.cursor else {
        panic!()
    };
    assert_eq!(
        (at_item.id.as_str(), at_item.hint, at_item.at),
        ("i84", Some(84), Some(1))
    );
    s.hear(vec![Word::News(News::History {
        chat: "a".into(),
        ticket: read.ticket,
        page: Some(Slice {
            start: 34,
            items: turns(17, 117),
            newer: 1966,
        }),
    })]);
    s.frame(80);
    assert_eq!(at(&s), 84);
    assert!(s.asked().is_empty());
    s.keys("cmd-shift-h");
    assert!(s.sees("prompt-count: 43 of 1100"));
    s.write("order 527");
    assert!(s.sees("prompt-reply: Delivery day 527."));
    s.press("prompt-527");
    assert!(
        s.asked()
            .iter()
            .any(|r| matches!(r, Request::History { .. }))
    );
    s.press("row-b");
    s.tell("b", Head::default());
    s.press("row-a");
    s.frame(200);
    assert_eq!(at(&s), 84);
    assert!(!s.sees("history-read"));
}

#[gpui::test]
fn a_prompt_returns_verbatim_without_old_attachments_or_a_jump(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let mut items = turns(0, 100);
    let text = format!("Cart totals\n\n{}\n  final line", "1234 ".repeat(100));
    let Body::User(said) = &mut items[10].body else {
        unreachable!()
    };
    said.text.clone_from(&text);
    said.files.push("/w/shop/old.png".into());
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items,
        head: Box::default(),
    })]);
    scene.frame(240);
    scene.write("new draft");
    // At the live end a taller composer intentionally hides the first
    // visible line. A reader away from the end keeps the same paragraph.
    scene.press("prompt-mark-0");
    let before = at(&scene);
    scene.keys("cmd-shift-h");
    scene.write("cart totals");
    scene.keys("alt-enter");
    assert!(!scene.sees("prompts"));
    assert_eq!(scene.field(), format!("new draft\n\n{text}"));
    assert!(scene.desk(|d| d.draft().files.is_empty()));
    assert_eq!(at(&scene), before);
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::History { .. } | Request::Send { .. }))
    );
}

fn old_prompt(scene: &mut Scene, n: usize) -> u64 {
    scene.keys("cmd-shift-h");
    scene.write(&format!("order {n}"));
    scene.press("reuse-prompt");
    let requests = scene.asked();
    let mut history = requests.iter().filter_map(|r| match r {
        Request::History { read, .. } => Some(read),
        Request::Send { .. } | Request::Older { .. } => panic!("a recall is an independent read"),
        _ => None,
    });
    let read = history.next().unwrap();
    assert!(history.next().is_none());
    assert_eq!(read.limit, 1);
    let anchor = read.anchor().unwrap();
    assert_eq!(anchor.id, format!("i{}", n * 2));
    assert_eq!(anchor.at, Some(1));
    read.ticket
}

fn result(ticket: u64, n: usize, time: Time) -> Word {
    let mut item = turns(n, n + 1).remove(0);
    item.at = time;
    Word::News(News::History {
        chat: "a".into(),
        ticket,
        page: Some(talk::history::Page {
            start: 2 * n,
            items: vec![item],
            newer: 220 - 2 * n - 1,
        }),
    })
}

#[gpui::test]
fn a_cold_prompt_is_one_read_bound_to_its_ticket_message_and_draft(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 200,
        items: turns(100, 110),
        head: Box::new(Head {
            paged: true,
            ..Head::default()
        }),
    })]);
    scene.frame(450);
    scene.write("draft");
    scene.press("prompt-mark-0");
    outline(&mut scene, 100, "i200", 1);
    let before = at(&scene);
    let stale = old_prompt(&mut scene, 43);
    let current = old_prompt(&mut scene, 42);
    scene.hear(vec![result(stale, 43, 1)]);
    assert_eq!(scene.field(), "draft");
    scene.hear(vec![result(current, 42, 1)]);
    assert_eq!(scene.field(), "draft\n\nOrder 42");
    assert_eq!(at(&scene), before);
    let mismatch = old_prompt(&mut scene, 44);
    scene.hear(vec![result(mismatch, 44, 2)]);
    assert_eq!(scene.field(), "draft\n\nOrder 42");
    let left = old_prompt(&mut scene, 45);
    scene.press("row-b");
    scene.tell("b", Head::default());
    scene.write("other");
    scene.press("row-a");
    scene.hear(vec![result(left, 45, 1)]);
    assert_eq!(scene.field(), "draft\n\nOrder 42");
    scene.press("row-b");
    assert_eq!(scene.field(), "other");
    assert!(scene.sent().is_empty());
}

fn saved_prompts(scene: &mut Scene) -> u64 {
    scene.keys("cmd-shift-p");
    scene.write("recall-prompts");
    scene.press("found-0");
    let (ticket, query) = recall_request(scene);
    assert_eq!(query, talk::recall::Query::Search(String::new()));
    ticket
}

fn recall_request(scene: &mut Scene) -> (u64, talk::recall::Query) {
    let calls = scene.asked();
    let mut asks = calls.into_iter().filter_map(|r| match r {
        Request::Recall { ticket, query } => Some((ticket, query)),
        Request::History { .. }
        | Request::Watch { .. }
        | Request::Send { .. }
        | Request::Past { .. } => panic!("a saved prompt never opens a chat or contacts an agent"),
        _ => None,
    });
    let request = asks.next().expect("a single prompt request");
    assert!(asks.next().is_none());
    request
}

fn found_prompt(chat: &str) -> talk::recall::Hit {
    talk::recall::Hit {
        key: talk::recall::Key {
            chat: chat.into(),
            place: 2,
            id: "request".into(),
            at: 5,
            revision: 3,
        },
        folder: "/w/shop".into(),
        title: "shop".into(),
        agent: "claude".into(),
        preview: "Cart totals".into(),
    }
}

fn saved(scene: &mut Scene, ticket: u64, answer: talk::recall::Answer) {
    scene.hear(vec![Word::News(News::Recall { ticket, answer })]);
}

fn no_prompt_request(scene: &mut Scene) {
    let calls = scene.asked();
    assert!(
        !calls.iter().any(|r| matches!(
            r,
            Request::Recall { .. }
                | Request::History { .. }
                | Request::Watch { .. }
                | Request::Send { .. }
                | Request::Past { .. }
        )),
        "{calls:?}"
    );
}

#[gpui::test]
fn the_palette_searches_my_prompts_across_threads_and_inserts_only_on_a_press(
    cx: &mut TestAppContext,
) {
    use talk::recall::{Answer, Query};
    let mut scene = Scene::three(cx);
    scene.write("keep draft");
    let ticket = saved_prompts(&mut scene);
    scene.write("cart");
    assert_eq!(recall_request(&mut scene), (ticket, Query::Cancel));
    scene.frame(150);
    scene.write(" totals");
    scene.frame(150);
    no_prompt_request(&mut scene);
    scene.frame(80);
    let (new, query) = recall_request(&mut scene);
    assert_eq!(query, Query::Search("cart totals".into()));
    let old = found_prompt("b");
    let chosen = found_prompt("c");
    saved(&mut scene, ticket, Answer::Hits(vec![old.clone()]));
    assert!(!scene.sees("found-0"));
    saved(&mut scene, new, Answer::Hits(vec![old, chosen.clone()]));
    assert_eq!(scene.field(), "keep draft");
    scene.press("found-1");
    scene.keys("enter");
    let (get, query) = recall_request(&mut scene);
    assert_eq!(query, Query::Read(chosen.key));
    let full = format!("Cart totals\n\n{}\n  final line", "1234 ".repeat(120));
    saved(&mut scene, new, Answer::Text("late".into()));
    assert_eq!(scene.field(), "keep draft");
    saved(&mut scene, get, Answer::Text(full.clone()));
    assert_eq!(scene.field(), format!("keep draft\n\n{full}"));
    assert!(scene.desk(|d| d.draft().files.is_empty()));
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    no_prompt_request(&mut scene);
    scene.write("!");
    assert!(scene.field().ends_with("line!"));
}

#[gpui::test]
fn a_cancelled_or_stale_prompt_cannot_enter_the_next_draft(cx: &mut TestAppContext) {
    use talk::recall::{Answer, Query};
    let mut scene = Scene::three(cx);
    scene.write("first");
    let ticket = saved_prompts(&mut scene);
    let chosen = found_prompt("c");
    saved(
        &mut scene,
        ticket,
        Answer::Hits(vec![found_prompt("b"), chosen.clone()]),
    );
    scene.keys("down enter");
    let (get, query) = recall_request(&mut scene);
    assert_eq!(query, Query::Read(chosen.key.clone()));
    scene.keys("escape");
    assert_eq!(recall_request(&mut scene), (get, Query::Cancel));
    let other = saved_prompts(&mut scene);
    saved(&mut scene, get, Answer::Text("too late".into()));
    saved(&mut scene, other, Answer::Hits(vec![chosen]));
    scene.keys("enter");
    let (next, _) = recall_request(&mut scene);
    saved(&mut scene, next, Answer::Unavailable);
    assert_eq!(scene.field(), "first");
    scene.keys("escape");
    scene.go(Page::New);
    scene.asked();
    let ticket = saved_prompts(&mut scene);
    saved(&mut scene, ticket, Answer::Hits(vec![found_prompt("b")]));
    scene.keys("enter");
    let (next, _) = recall_request(&mut scene);
    scene.go(Page::Chat("a".into()));
    saved(&mut scene, next, Answer::Text("wrong draft".into()));
    assert_eq!(scene.field(), "first");
    scene.go(Page::New);
    assert_eq!(scene.field(), "");
}

#[gpui::test]
fn reconnecting_repeats_a_prompt_search_but_never_the_insertion(cx: &mut TestAppContext) {
    use talk::recall::{Answer, Query};
    let mut scene = Scene::three(cx);
    scene.write("draft");
    let ticket = saved_prompts(&mut scene);
    saved(&mut scene, ticket, Answer::Hits(vec![found_prompt("b")]));
    scene.keys("enter");
    let (read, _) = recall_request(&mut scene);
    scene.hear(vec![Word::Away("lost".into())]);
    assert!(!scene.sees("found-0"));
    saved(&mut scene, read, Answer::Text("old reply".into()));
    assert_eq!(scene.field(), "draft");
    scene.hear(vec![Word::Here]);
    let asks: Vec<_> = scene
        .asked()
        .into_iter()
        .filter_map(|r| match r {
            Request::Recall { ticket, query } => Some((ticket, query)),
            _ => None,
        })
        .collect();
    assert_eq!(asks.len(), 1);
    assert_ne!(asks[0].0, read);
    assert_eq!(asks[0].1, Query::Search(String::new()));
    saved(&mut scene, asks[0].0, Answer::Hits(vec![found_prompt("c")]));
    assert!(scene.sees("found-0"));
    scene.keys("escape");
    assert_eq!(scene.field(), "draft");
}

#[gpui::test]
fn the_up_arrow_starts_with_the_last_real_prompt_in_each_thread(cx: &mut TestAppContext) {
    let mut scene = history(cx, 0, 3);
    scene.keys("up up");
    assert_eq!(scene.field(), "Order 1");
    scene.go(Page::Chat("b".into()));
    let mut items = turns(10, 14);
    let Body::User(last) = &mut items[6].body else {
        unreachable!()
    };
    last.text = r#"  <thread kind="message">incomplete"#.into();
    scene.hear(vec![Word::News(News::Chat {
        chat: "b".into(),
        start: 0,
        head: Box::default(),
        items,
    })]);
    scene.keys("up");
    assert_eq!(scene.field(), "Order 12");
    scene.keys("down");
    assert_eq!(scene.field(), "");
    scene.go(Page::Chat("a".into()));
    assert_eq!(scene.field(), "Order 1");
}
