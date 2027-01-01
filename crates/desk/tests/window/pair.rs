use super::*;
use gpui::{FileDropEvent, ScrollDelta, ScrollEvent, point, px, size};

fn resize(scene: &mut Scene, width: f32) {
    scene.cx.simulate_resize(size(px(width), px(830.)));
    scene.frame(240);
}

fn chat(scene: &mut Scene, id: &str, status: Status) -> gpui::ListState {
    let items = (0..100)
        .map(|n| Item {
            id: format!("row{n}"),
            at: n + 1,
            end: None,
            over: true,
            body: Body::Text {
                text: format!("Order {id} – {n}"),
            },
        })
        .collect();
    let mut head = Head {
        status,
        ..Head::default()
    };
    if status == Status::Blocked {
        head.asks.push(leave("same"));
    }
    scene.hear(vec![Word::News(News::Chat {
        chat: id.into(),
        start: 0,
        items,
        head: Box::new(head),
    })]);
    scene.frame(240);
    let feed = scene.model(|m| m.here().unwrap().feed.clone());
    feed.read_with(&scene.cx, |f, _| f.list().clone())
}

fn pair(cx: &mut TestAppContext, status: Status) -> (Scene, gpui::ListState, gpui::ListState) {
    let mut scene = Scene::new(cx, None, vec![row("a", 3, status), row("b", 2, status)]);
    resize(&mut scene, 1350.);
    scene.go(Page::Chat("a".into()));
    let first = chat(&mut scene, "a", status);
    scene.write("draft a");
    scene.press_right("row-b");
    scene.frame(240);
    scene.press("open-beside");
    scene.frame(240);
    assert!(scene.sees("pane-a") && scene.sees("pane-b"));
    assert_eq!(scene.field(), "");
    let second = chat(&mut scene, "b", status);
    scene.asked();
    (scene, first, second)
}

#[gpui::test]
fn two_threads_keep_separate_positions_and_drafts_when_focus_or_width_changes(
    cx: &mut TestAppContext,
) {
    let (mut scene, first, second) = pair(cx, Status::Idle);
    let a = scene.cx.debug_bounds("pane-a").unwrap();
    let b = scene.cx.debug_bounds("pane-b").unwrap();
    assert!(a.right() <= b.left());
    assert!(scene.sees("other-status"));
    scene.write("draft b");
    let initial = first.logical_scroll_top().item_ix;
    let position = scene.cx.debug_bounds("other-thread").unwrap().center();
    scene.cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(900.))),
        ..Default::default()
    });
    scene.frame(240);
    assert!(first.logical_scroll_top().item_ix < initial);
    assert!(second.is_following_tail());
    assert_eq!(scene.field(), "draft b");
    let scrolled = first.logical_scroll_top().item_ix;
    scene.press("other-thread");
    scene.frame(240);
    assert_eq!(scene.field(), "draft a");
    assert_eq!(first.logical_scroll_top().item_ix, scrolled);
    assert_eq!(scene.cx.debug_bounds("pane-a").unwrap().left(), a.left());
    assert_eq!(scene.cx.debug_bounds("pane-b").unwrap().left(), b.left());
    scene.keys("f6");
    assert_eq!(scene.field(), "draft b");
    let changes = |s: &mut Scene| {
        s.asked()
            .into_iter()
            .filter(|r| {
                matches!(
                    r,
                    Request::CloseIf { .. }
                        | Request::Close { .. }
                        | Request::Watch { .. }
                        | Request::Unwatch { .. }
                        | Request::WatchFrom { .. }
                )
            })
            .collect::<Vec<_>>()
    };
    assert!(changes(&mut scene).is_empty());
    resize(&mut scene, 820.);
    assert!(!scene.sees("other-thread"));
    assert_eq!(changes(&mut scene), [Request::Unwatch { chat: "a".into() }]);
    scene.press("focus-other");
    assert_eq!(scene.field(), "draft a");
    assert_eq!(
        changes(&mut scene),
        [
            Request::Unwatch { chat: "b".into() },
            Request::WatchFrom {
                chat: "a".into(),
                start: 0
            },
        ]
    );
    resize(&mut scene, 1350.);
    assert!(scene.sees("other-thread"));
    assert_eq!(
        changes(&mut scene),
        [Request::WatchFrom {
            chat: "b".into(),
            start: 0
        }]
    );
    scene.press("single-thread");
    scene.frame(240);
    assert!(!scene.sees("other-thread"));
    assert_eq!(scene.field(), "draft a");
    assert_eq!(changes(&mut scene), [Request::Unwatch { chat: "b".into() }]);
    scene.press("row-b");
    assert_eq!(scene.field(), "draft b");
}

#[gpui::test]
fn matching_permission_ids_do_not_share_answers_or_late_refusals(cx: &mut TestAppContext) {
    let (mut scene, _, _) = pair(cx, Status::Blocked);
    scene.write("answer b");
    scene.keys("enter");
    let first = scene.last.get();
    assert!(scene.asked().iter().any(|r| matches!(r, Request::Answer {
        chat, ask, answer: Answer::Deny(text)
    } if chat == "b" && ask == "same" && text == "answer b")));
    scene.press("other-thread");
    scene.frame(240);
    assert_eq!(scene.field(), "draft a");
    scene.hear(vec![Word::News(News::Reply {
        to: first,
        error: Some(Refusal::InUse),
    })]);
    assert_eq!(scene.field(), "draft a");
    scene.keys("enter");
    assert!(scene.asked().iter().any(|r| matches!(r, Request::Answer {
        chat, ask, answer: Answer::Deny(text)
    } if chat == "a" && ask == "same" && text == "draft a")));
    scene.press("other-thread");
    assert_eq!(scene.field(), "answer b");
    scene.asked();
    scene.rows(vec![], &["b"]);
    scene.frame(240);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert!(!scene.sees("other-thread"));
    // Another client closed the chat. The keeper must forget it too,
    // before an engine restart can resume a now hidden conversation.
    assert!(
        scene
            .asked()
            .contains(&Request::Unwatch { chat: "b".into() })
    );
}

#[gpui::test]
fn a_drop_on_the_other_conversation_only_attaches_there(cx: &mut TestAppContext) {
    let (mut scene, _, _) = pair(cx, Status::Idle);
    scene.write("draft b");
    let position = scene.cx.debug_bounds("other-thread").unwrap().center();
    let paths = gpui::ExternalPaths([PathBuf::from("/w/shop/cart.png")].into_iter().collect());
    scene
        .cx
        .simulate_event(FileDropEvent::Entered { position, paths });
    scene.cx.simulate_event(FileDropEvent::Pending { position });
    scene.cx.simulate_event(FileDropEvent::Submit { position });
    scene.frame(240);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert_eq!(scene.field(), "draft a");
    assert_eq!(scene.desk(|d| d.draft().files), ["/w/shop/cart.png"]);
    scene.keys("f6");
    assert_eq!(scene.field(), "draft b");
    assert!(scene.desk(|d| d.draft().files.is_empty()));
}

#[gpui::test]
fn each_visible_form_keeps_its_progress_only_until_that_exact_question_retires(
    cx: &mut TestAppContext,
) {
    let (mut scene, _, _) = pair(cx, Status::Idle);
    let form = |first: &str| Head {
        status: Status::Blocked,
        asks: vec![cards::question("same", &[first, "last"])],
        ..Head::default()
    };
    scene.tell("a", form("first"));
    scene.tell("b", form("first"));
    scene.write("answer b");
    scene.keys("enter");
    assert!(scene.sees("asks: last"));
    scene.keys("f6");
    assert!(scene.sees("asks: first"));
    scene.keys("enter");
    assert!(scene.sees("asks: last"));
    scene.keys("f6");
    assert!(scene.sees("asks: last"));
    scene.write("finish b");
    scene.keys("enter");
    assert_eq!(
        scene.answers(),
        [Answer::Chosen(BTreeMap::from([
            ("first".into(), vec!["answer b".into()]),
            ("last".into(), vec!["finish b".into()]),
        ]))]
    );
    // The provider replaces A's form while B is active, reusing its ID.
    scene.tell("a", form("different"));
    scene.keys("f6");
    assert!(scene.sees("asks: different"));
    assert!(!scene.sees("asks: last"));
    scene.press("option-0");
    assert!(scene.sees("asks: different"));
    assert!(scene.answers().is_empty());
}

#[gpui::test]
fn retrying_a_silent_second_column_keeps_the_selected_field(cx: &mut TestAppContext) {
    let (mut scene, _, _) = pair(cx, Status::Idle);
    scene.write("draft b");
    resize(&mut scene, 820.);
    resize(&mut scene, 1350.);
    let first = scene.watch.get();
    scene.frame(10_020);
    assert!(scene.sees("other-history-read"));
    scene.asked();
    scene.press("other-history-read");
    assert_eq!(scene.field(), "draft b");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
    let next = scene.watch.get();
    assert_ne!(first, next);
    assert!(scene.asked().contains(&Request::WatchFrom {
        chat: "a".into(),
        start: 0
    }));
    let answer = |ticket| {
        Word::News(News::Chat {
            chat: "a".into(),
            start: 0,
            items: vec![],
            head: Box::new(Head {
                watch: Some(ticket),
                ..Head::default()
            }),
        })
    };
    scene.hear(vec![answer(first)]);
    scene.frame(10_020);
    assert!(scene.sees("other-history-read"));
    scene.hear(vec![answer(next)]);
    assert!(!scene.sees("other-history-read"));
    assert_eq!(scene.field(), "draft b");
}

#[gpui::test]
fn the_prompt_search_cannot_cover_or_take_input_from_the_other_column(cx: &mut TestAppContext) {
    let (mut scene, _, _) = pair(cx, Status::Idle);
    scene.hear(vec![Word::News(News::Chat {
        chat: "b".into(),
        start: 0,
        items: seek::turns(0, 40),
        head: Box::default(),
    })]);
    scene.frame(240);
    scene.write("draft b");
    scene.keys("cmd-shift-h");
    assert!(scene.sees("close-prompts"));
    scene.write("Order 1");
    scene.keys("f6");
    assert_eq!(scene.field(), "draft a");
    assert!(!scene.sees("close-prompts"));
    scene.write(" later");
    assert_eq!(scene.field(), "draft a later");
    scene.keys("f6");
    assert_eq!(scene.field(), "draft b");
}
