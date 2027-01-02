//! A short tail which spans three physical reads but just one turn.
use super::*;

const END: usize = 567;
const TAIL: usize = END - 200;

fn conversation() -> Vec<Item> {
    let mut items = turns(0, 10);
    items.push(said(20, "Check the shop"));
    for n in 21..END - 1 {
        let mut step = Step::new(Act::Run {
            command: "cargo test".into(),
            about: String::new(),
        });
        step.state = StepState::Done;
        items.push(item(n, Body::Step(step)));
    }
    let mut answer = item(
        END - 1,
        Body::Text {
            text: "The shop is open.".into(),
        },
    );
    answer.over = true;
    items.push(answer);
    items
}

fn start(scene: &mut Scene, items: &[Item]) {
    scene.press("row-b");
    scene.hear(vec![Word::News(News::Chat {
        chat: "b".into(),
        start: TAIL,
        items: items[TAIL..].to_vec(),
        head: Box::new(Head {
            paged: true,
            ..Default::default()
        }),
    })]);
}

#[track_caller]
fn before(scene: &mut Scene, items: &[Item], at: usize) -> u64 {
    let calls = scene.asked();
    let mut matches = calls.iter().filter_map(|req| match req {
        Request::History { chat, read } => {
            assert_eq!(chat, "b");
            assert_eq!(read.limit, 200);
            assert_eq!(
                read.cursor,
                Cursor::Before(talk::history::Anchor::here(at, &items[at]))
            );
            Some(read.ticket)
        }
        _ => None,
    });
    let ticket = matches
        .next()
        .expect("fill a short tail before the first visible frame");
    assert!(matches.next().is_none());
    ticket
}

fn older(scene: &mut Scene, items: &[Item], ticket: u64, start: usize, end: usize) {
    scene.hear(vec![Word::News(News::History {
        chat: "b".into(),
        ticket,
        page: Some(Slice {
            start,
            items: items[start..end].to_vec(),
            newer: END - end,
        }),
    })]);
}

#[track_caller]
fn waiting(s: &mut Scene) {
    assert!(s.sees("last"));
    assert!(!s.sees("message-menu-566"));
    assert!(!s.sees("history-read"));
}

#[gpui::test]
fn a_short_tail_is_revealed_only_after_filling_the_screen(cx: &mut TestAppContext) {
    let mut s = Scene::three(cx);
    let items = conversation();
    start(&mut s, &items);
    waiting(&mut s);
    let first = before(&mut s, &items, TAIL);
    s.frame(170);
    waiting(&mut s);
    older(&mut s, &items, first, TAIL - 200, TAIL);
    let second = before(&mut s, &items, TAIL - 200);
    s.frame(110);
    waiting(&mut s);
    older(&mut s, &items, second, 0, TAIL - 200);
    assert!(!s.sees("last") && !s.sees("history-read"));
    assert!(s.sees("message-menu-20"));
    let end = s.cx.debug_bounds("message-menu-566").unwrap();
    s.frame(500);
    assert_eq!(s.cx.debug_bounds("message-menu-566"), Some(end));
    let feed = s.model(|m| m.here().unwrap().feed.clone());
    feed.read_with(&s.cx, |f, _| {
        assert_eq!(f.rows().start(), 0);
        assert!(f.list().is_following_tail());
        let bottom = f.list().viewport_bounds().bottom();
        assert!(end.bottom() <= bottom + gpui::px(1.) && end.bottom() > bottom - gpui::px(120.));
    });
}

#[gpui::test]
fn an_unavailable_prefix_reveals_the_tail_with_an_explicit_retry(cx: &mut TestAppContext) {
    let mut s = Scene::three(cx);
    let items = conversation();
    start(&mut s, &items);
    let ticket = before(&mut s, &items, TAIL);
    waiting(&mut s);
    s.hear(vec![Word::News(News::History {
        chat: "b".into(),
        ticket,
        page: None,
    })]);
    assert!(!s.sees("last") && s.sees("message-menu-566") && s.sees("history-read"));
    s.frame(500);
    assert!(
        !s.asked()
            .iter()
            .any(|r| matches!(r, Request::History { .. }))
    );
    s.press("history-read");
    assert_ne!(before(&mut s, &items, TAIL), ticket);
}

fn saved_page(cx: &mut TestAppContext, file: std::path::PathBuf) -> Scene {
    std::fs::write(&file, br#"{"open":"a"}"#).unwrap();
    let mut scene = Scene::starting(cx, Some(file));
    let watch = scene.watch.get();
    assert_ne!(watch, 0);
    scene.hear(vec![
        Word::Here,
        Word::News(News::Rows {
            revision: [1, 1],
            rows: vec![row("a", 1, Status::Idle)],
            gone: vec![],
        }),
    ]);
    assert_eq!(scene.watch.get(), watch);
    scene
}

#[gpui::test]
fn a_saved_page_can_receive_its_own_watch_after_the_greeting(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut scene = saved_page(cx, root.path().join("window.json"));
    let watch = scene.watch.get();
    scene.tell(
        "a",
        Head {
            watch: Some(watch),
            ..Head::default()
        },
    );
    assert!(scene.model(|m| m.here().is_some()));
    scene.frame(10_000);
    assert!(!scene.sees("history-read"));
}

#[gpui::test]
fn a_late_startup_refusal_cannot_overrule_a_successful_retry(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut scene = saved_page(cx, root.path().join("window.json"));
    let first = scene.watch.get();
    scene.frame(10_000);
    scene.press("history-read");
    let latest = scene.watch.get();
    assert_ne!(latest, first);
    scene.tell(
        "a",
        Head {
            watch: Some(latest),
            ..Head::default()
        },
    );
    scene.hear(vec![Word::News(News::Reply {
        to: first,
        error: Some(Refusal::NoChat),
    })]);
    assert!(scene.model(|m| m.here().is_some() && m.notice().is_none()));
    assert!(!scene.sees("history-read"));
}

#[gpui::test]
fn retrying_after_reconnect_retires_the_automatic_watch(cx: &mut TestAppContext) {
    let rows = || {
        Word::News(News::Rows {
            revision: [0; 2],
            rows: vec![row("a", 1, Status::Idle)],
            gone: vec![],
        })
    };
    let page = |watch, status| Head {
        watch: Some(watch),
        status,
        ..Head::default()
    };
    let mut scene = Scene::starting(cx, None);
    scene.hear(vec![Word::Here, rows()]);
    scene.go(Page::Chat("a".into()));
    let first = scene.watch.get();
    scene.hear(vec![Word::Away("offline".into()), Word::Here, rows()]);
    scene.frame(10_000);
    scene.press("history-read");
    let latest = scene.watch.get();
    assert_ne!(latest, first);
    scene.tell("a", page(first, Status::Working));
    assert!(scene.model(|m| m.here().is_none()));
    scene.tell("a", page(latest, Status::Idle));
    scene.tell("a", page(first, Status::Working));
    assert_eq!(scene.model(|m| m.here().unwrap().head.status), Status::Idle);
    scene.hear(vec![Word::Away("offline".into()), Word::Here, rows()]);
    scene.tell("a", page(latest, Status::Working));
    assert_eq!(
        scene.model(|m| m.here().unwrap().head.status),
        Status::Working
    );
}

#[gpui::test]
fn retrying_a_cached_page_keeps_its_text_and_ignores_retired_watches(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let first = scene.watch.get();
    scene.write("draft");
    let feed = scene.model(|m| m.here().unwrap().feed.clone());
    scene.press("row-b");
    scene.tell("b", Head::default());
    scene.press("row-a");
    let resume = scene.watch.get();
    assert_ne!(resume, first);
    scene.frame(10_000);
    assert!(scene.sees("history-read"));
    assert!(scene.sees("message-menu-0"));
    scene.press("history-read");
    let retry = scene.watch.get();
    assert_ne!(retry, resume);
    for late in [first, resume] {
        scene.tell(
            "a",
            Head {
                watch: Some(late),
                status: Status::Working,
                ..Head::default()
            },
        );
    }
    assert!(scene.sees("message-menu-0"));
    assert_eq!(scene.model(|m| m.here().unwrap().feed.clone()), feed);
    assert_eq!(scene.field(), "draft");
    scene.hear(vec![Word::Away("offline".into()), Word::Here]);
    scene.frame(10_000);
    assert!(scene.sees("history-read"));
    scene.press("history-read");
    let newest = scene.watch.get();
    assert_ne!(newest, retry);
    scene.tell(
        "a",
        Head {
            watch: Some(newest),
            ..Head::default()
        },
    );
    scene.tell(
        "a",
        Head {
            watch: Some(retry),
            status: Status::Working,
            ..Head::default()
        },
    );
    assert_eq!(scene.model(|m| m.here().unwrap().head.status), Status::Idle);
    assert!(!scene.sees("history-read"));
    assert_eq!(scene.field(), "draft");
}

#[gpui::test]
fn a_silent_initial_watch_can_be_retried_even_after_a_positive_reply(cx: &mut TestAppContext) {
    for accepted in [true, false] {
        let mut scene = Scene::three(cx);
        scene.press("row-b");
        let first = scene.watch.get();
        if accepted {
            scene.hear(vec![Word::News(News::Reply {
                to: first,
                error: None,
            })]);
        }
        scene.write("draft");
        scene.frame(10_000);
        assert!(scene.sees("history-read"));
        scene.press("history-read");
        assert_ne!(scene.watch.get(), first);
        let stale = Head {
            watch: Some(first),
            status: Status::Working,
            ..Head::default()
        };
        scene.tell("b", stale.clone());
        assert!(scene.model(|m| m.here().is_none()));
        scene.tell(
            "b",
            Head {
                watch: Some(scene.watch.get()),
                ..Head::default()
            },
        );
        if !accepted {
            scene.hear(vec![Word::News(News::Reply {
                to: first,
                error: Some(Refusal::NoChat),
            })]);
        }
        scene.tell("b", stale);
        assert!(scene.model(|m| m.here().is_some_and(|o| o.head.status == Status::Idle)));
        assert!(!scene.sees("history-read"));
        assert!(scene.model(|m| m.notice().is_none()));
        assert_eq!(scene.field(), "draft");
        scene.press("row-c");
        scene.tell("c", Head::default());
        scene.press("row-b");
        assert_eq!(scene.field(), "draft");
        scene.tell(
            "b",
            Head {
                watch: Some(scene.watch.get()),
                ..Head::default()
            },
        );
        scene.frame(10_000);
        assert!(!scene.sees("history-read"));
    }
}

#[gpui::test]
fn returning_to_an_unopened_thread_ignores_the_first_attempt(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.press("row-b");
    let first = scene.watch.get();
    scene.write("draft");
    scene.press("row-c");
    scene.tell("c", Head::default());
    scene.frame(10_000);
    assert!(!scene.sees("history-read"));
    scene.press("row-b");
    assert_ne!(scene.watch.get(), first);
    scene.tell(
        "b",
        Head {
            watch: Some(first),
            status: Status::Working,
            ..Head::default()
        },
    );
    assert!(scene.model(|m| m.here().is_none()));
    scene.frame(10_000);
    scene.press("history-read");
    scene.tell(
        "b",
        Head {
            watch: Some(scene.watch.get()),
            ..Head::default()
        },
    );
    assert_eq!(scene.field(), "draft");
    assert!(scene.model(|m| m.here().is_some()));
}

#[gpui::test]
fn a_silent_history_read_offers_a_retry_and_discards_the_late_page(cx: &mut TestAppContext) {
    let mut s = Scene::three(cx);
    let items = conversation();
    start(&mut s, &items);
    let ticket = before(&mut s, &items, TAIL);
    s.frame(230);
    assert!(!s.sees("last") && s.sees("message-menu-566"));
    s.write("draft");
    s.frame(10_000);
    assert!(s.sees("message-menu-566") && s.sees("history-read"));
    s.press("history-read");
    let retry = before(&mut s, &items, TAIL);
    assert_ne!(ticket, retry);
    older(&mut s, &items, ticket, TAIL - 200, TAIL);
    assert!(
        !s.asked()
            .iter()
            .any(|r| matches!(r, Request::History { .. }))
    );
    older(&mut s, &items, retry, TAIL - 200, TAIL);
    before(&mut s, &items, TAIL - 200);
    assert_eq!(s.field(), "draft");
    s.press("send");
    assert_eq!(s.sent(), [("draft".into(), false)]);
}

#[gpui::test]
fn a_missing_reply_cannot_hold_the_previous_chat_forever(cx: &mut TestAppContext) {
    let mut s = Scene::three(cx);
    let items = conversation();
    start(&mut s, &items);
    let ticket = before(&mut s, &items, TAIL);
    s.frame(210);
    waiting(&mut s);
    s.frame(20);
    assert!(!s.sees("last") && s.sees("message-menu-566"));
    older(&mut s, &items, ticket, TAIL - 200, TAIL);
    assert!(s.sees("message-menu-566"));
    before(&mut s, &items, TAIL - 200);
}

#[gpui::test]
fn a_second_click_wins_over_the_pending_page_and_its_timer(cx: &mut TestAppContext) {
    let mut s = Scene::three(cx);
    let items = conversation();
    start(&mut s, &items);
    let ticket = before(&mut s, &items, TAIL);
    waiting(&mut s);
    s.press("row-c");
    s.hear(vec![Word::News(News::Chat {
        chat: "c".into(),
        start: 0,
        items: turns(0, 4),
        head: Box::default(),
    })]);
    older(&mut s, &items, ticket, TAIL - 200, TAIL);
    s.frame(500);
    assert!(s.sees("message-menu-7") && !s.sees("message-menu-566") && !s.sees("last"));
    assert!(
        !s.asked()
            .iter()
            .any(|r| matches!(r, Request::History { .. }))
    );
}

#[gpui::test]
fn a_full_tail_or_a_saved_position_opens_without_a_prefix(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let watch = || {
        Word::News(News::Chat {
            chat: "b".into(),
            start: 600,
            items: turns(300, 400),
            head: Box::new(Head {
                paged: true,
                ..Default::default()
            }),
        })
    };
    let assert_local = |s: &mut Scene| {
        assert!(!s.sees("last"));
        assert!(
            !s.asked()
                .iter()
                .any(|r| matches!(r, Request::History { .. } | Request::Older { .. }))
        );
    };
    scene.press("row-b");
    scene.hear(vec![watch()]);
    assert_local(&mut scene);
    assert!(scene.sees("message-menu-799"));
    wheel(&mut scene, 300.);
    let was = location(&scene);
    scene.press("row-a");
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: turns(0, 4),
        head: Box::default(),
    })]);
    scene.press("row-b");
    scene.hear(vec![watch()]);
    assert_eq!(location(&scene), was);
    assert_local(&mut scene);
}

#[gpui::test]
fn the_slow_engine_does_not_spend_the_time_to_fill_a_short_page(cx: &mut TestAppContext) {
    let mut s = Scene::three(cx);
    s.press("row-b");
    s.frame(250);
    assert!(!s.sees("last"));
    let items = conversation();
    s.hear(vec![Word::News(News::Chat {
        chat: "b".into(),
        start: TAIL,
        items: items[TAIL..].to_vec(),
        head: Box::new(Head {
            paged: true,
            ..Default::default()
        }),
    })]);
    assert!(!s.sees("last") && !s.sees("message-menu-566"));
    let ticket = before(&mut s, &items, TAIL);
    s.frame(125);
    older(&mut s, &items, ticket, TAIL - 200, TAIL);
    let ticket = before(&mut s, &items, TAIL - 200);
    s.frame(125);
    assert!(!s.sees("message-menu-566"));
    older(&mut s, &items, ticket, 0, TAIL - 200);
    assert!(s.sees("comes-in") && s.sees("message-menu-566"));
}

#[gpui::test]
fn one_tall_reply_already_fills_the_page(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let mut items = conversation();
    items.last_mut().unwrap().body = Body::Text {
        text: "The shop is open on Saturdays. ".repeat(600),
    };
    start(&mut scene, &items);
    assert!(!scene.sees("last"));
    assert!(scene.sees("message-menu-566"));
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::History { .. } | Request::Older { .. }))
    );
    let feed = scene.model(|m| m.here().unwrap().feed.clone());
    feed.read_with(&scene.cx, |f, _| {
        assert!(f.list().is_following_tail());
        assert!(f.list().max_offset_for_scrollbar().y > gpui::px(200.));
    });
}

#[gpui::test]
fn a_long_link_with_a_short_label_still_needs_the_prefix(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let mut items = conversation();
    items.last_mut().unwrap().body = Body::Text {
        text: format!("[Shop](https://shop.example/{})", "a".repeat(12_000)),
    };
    start(&mut scene, &items);
    waiting(&mut scene);
    let ticket = before(&mut scene, &items, TAIL);
    older(&mut scene, &items, ticket, TAIL - 200, TAIL);
    let ticket = before(&mut scene, &items, TAIL - 200);
    older(&mut scene, &items, ticket, 0, TAIL - 200);
    assert!(!scene.sees("last") && scene.sees("message-menu-566"));
    let was = scene.cx.debug_bounds("message-menu-20").unwrap();
    scene.frame(350);
    assert_eq!(scene.cx.debug_bounds("message-menu-20"), Some(was));
}
