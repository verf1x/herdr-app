//! No agent runs in these windows. Each simulated receipt goes to the id of
//! one of the requests actually observed at the engine boundary.
use super::*;
use gpui::{px, size};
use talk::dispatch::{Destination, Later, Paused, When};

const PROMPT: &str = "Check cart totals";

fn scene(cx: &mut TestAppContext, rows: Vec<Row>) -> Scene {
    let mut scene = Scene::new(cx, None, rows);
    scene.cx.simulate_resize(size(px(1350.), px(900.)));
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.write(PROMPT);
    scene.frame(240);
    scene.asked();
    scene
}

fn reply(to: u64, error: Option<Refusal>) -> Word {
    Word::News(News::Reply { to, error })
}

fn confirm(s: &mut Scene) {
    s.press("share-next");
    s.frame(240);
    assert!(s.sees("share-confirm"));
    assert!(outgoing(s).is_empty());
    s.press("share-confirm");
    s.frame(240);
}

fn outgoing(s: &mut Scene) -> Vec<Request> {
    s.asked()
        .into_iter()
        .filter(|r| {
            matches!(
                r,
                Request::New { .. }
                    | Request::Schedule { .. }
                    | Request::Send { .. }
                    | Request::Pass { .. }
            )
        })
        .collect()
}

#[gpui::test]
fn the_preview_is_separate_and_only_reviews_the_exact_recipient(cx: &mut TestAppContext) {
    let a = row("a", 1, Status::Idle);
    let b = Row {
        session: Some("cart".into()),
        ..row("b", 2, Status::Idle)
    };
    let mut s = scene(cx, vec![a.clone(), b.clone()]);
    s.press("share-button");
    s.frame(240);
    s.press("share-choice-0");
    s.press("share-choice-1");
    s.press("share-next");
    s.keys("escape");
    assert!(outgoing(&mut s).is_empty());
    assert_eq!(s.field(), PROMPT);
    s.press("share-button");
    s.frame(240);
    s.press("share-choice-0");
    s.press("share-choice-1");
    s.rows(
        vec![
            Row {
                session: Some("other".into()),
                ..b
            },
            row("c", 3, Status::Idle),
        ],
        &[],
    );
    confirm(&mut s);
    let requests = outgoing(&mut s);
    assert!(
        matches!(requests.as_slice(), [Request::Schedule{chat,message,to,when:When::Undo(_)}] if chat=="a" && message.text==PROMPT && **to == Destination::from(&a)),
        "{requests:?}"
    );
    s.hear(vec![reply(s.last.get(), Some(Refusal::InUse))]);
    assert!(!s.sees("share-confirm") && !s.sees("share-open-0") && !s.sees("share-open-1"));
    s.press("share-close");
    s.press("share-button");
    s.frame(240);
    assert!(s.sees("share-again") && outgoing(&mut s).is_empty());
    s.press("share-again");
    s.frame(240);
    assert!(s.sees("share-next") && !s.sees("share-confirm"));
    assert_eq!(s.field(), PROMPT);
}

#[gpui::test]
fn reviewing_a_recipient_does_not_authorize_a_reopened_chat(cx: &mut TestAppContext) {
    let b = Row {
        opening: 3,
        ..row("b", 2, Status::Idle)
    };
    let mut s = scene(cx, vec![row("a", 1, Status::Idle), b.clone()]);
    s.press("share-button");
    s.frame(240);
    s.press("share-choice-0");
    s.press("share-choice-1");
    s.rows(vec![Row { opening: 4, ..b }], &[]);
    confirm(&mut s);
    let requests = outgoing(&mut s);
    assert!(
        matches!(requests.as_slice(), [Request::Schedule{chat,..}] if chat=="a"),
        "{requests:?}"
    );
}

#[gpui::test]
fn new_chats_wait_for_their_own_receipt_before_getting_identical_text(cx: &mut TestAppContext) {
    let mut s = scene(cx, vec![row("a", 1, Status::Idle)]);
    s.keys("cmd-shift-p");
    s.write("send to multiple");
    s.press("found-0");
    s.frame(240);
    s.write("big");
    assert!(!s.sees("share-choice-0") && !s.sees("share-choice-2"));
    s.press("share-choice-1");
    s.press("share-choice-3");
    confirm(&mut s);
    let issued = outgoing(&mut s);
    let [
        Request::New {
            chat: left,
            agent: first,
            settings: a,
            ..
        },
        Request::New {
            chat: right,
            agent: second,
            settings: b,
            ..
        },
    ] = issued.as_slice()
    else {
        panic!("{issued:?}")
    };
    assert_ne!(left, right);
    assert_eq!((first.as_str(), second.as_str()), ("claude", "codex"));
    assert_eq!(a, b);
    assert_eq!(a.model.as_deref(), Some("big"));
    assert_eq!(a.access, Some(Access::Plan));
    let last = s.last.get();
    s.hear(vec![reply(last, None), reply(last - 1, None)]);
    let requests = outgoing(&mut s);
    let [
        Request::Schedule {
            chat: r,
            to: rt,
            message: rm,
            when: rw,
        },
        Request::Schedule {
            chat: l,
            to: lt,
            message: lm,
            when: lw,
        },
    ] = requests.as_slice()
    else {
        panic!("{requests:?}")
    };
    assert_eq!((l, r), (left, right));
    assert_ne!(lm.id, rm.id);
    assert_eq!((lm.text.as_str(), rm.text.as_str()), (PROMPT, PROMPT));
    assert_eq!((lt.agent.as_str(), rt.agent.as_str()), ("claude", "codex"));
    assert_eq!(lw, rw);
    assert!(matches!(lw, When::Undo(_)));
    let last = s.last.get();
    s.hear(vec![
        reply(last - 1, None),
        reply(last, None),
        reply(last, None),
    ]);
    assert!(outgoing(&mut s).is_empty());
    let opened = |id: &str, to: &Destination| Row {
        agent: to.agent.clone(),
        settings: to.settings.clone(),
        ..row(id, 3, Status::Idle)
    };
    s.rows(vec![opened(left, lt), opened(right, rt)], &[]);
    s.frame(240);
    s.press("share-choice-0");
    s.press("share-choice-1");
    s.press("share-compare");
    s.tell(left, Head::default());
    s.tell(right, Head::default());
    s.frame(240);
    assert!(!s.sees("other-thread"));
    assert_eq!(s.desk(|d| d.page.clone()), Page::Chat(right.clone()));
    s.press("thread-tab-1");
    s.frame(240);
    assert_eq!(s.desk(|d| d.page.clone()), Page::Chat(left.clone()));
    assert!(outgoing(&mut s).is_empty());
    s.go(Page::Chat("a".into()));
    assert_eq!(s.field(), PROMPT);
}

#[gpui::test]
fn no_retry_after_a_failed_creation_or_disconnect_during_approval(cx: &mut TestAppContext) {
    let mut s = scene(cx, vec![row("a", 1, Status::Idle)]);
    s.press("share-button");
    s.frame(240);
    s.press("share-choice-1");
    s.press("share-choice-2");
    confirm(&mut s);
    assert!(matches!(
        &outgoing(&mut s)[..],
        [Request::New { .. }, Request::New { .. }]
    ));
    let last = s.last.get();
    s.hear(vec![
        reply(last, Some(Refusal::Exists)),
        Word::Away("offline".into()),
        Word::Here,
        reply(last - 1, None),
    ]);
    assert!(outgoing(&mut s).is_empty());
    assert_eq!(s.field(), PROMPT);
}

#[gpui::test]
fn paused_and_rejected_destinations_do_not_look_delivered(cx: &mut TestAppContext) {
    let mut s = scene(
        cx,
        vec![row("a", 3, Status::Idle), row("b", 2, Status::Idle)],
    );
    s.adapter(true);
    s.press("share-button");
    s.frame(240);
    s.press("share-choice-0");
    s.press("share-choice-1");
    confirm(&mut s);
    let last = s.last.get();
    for (i, request) in outgoing(&mut s).into_iter().enumerate() {
        let Request::Schedule {
            chat, message, to, ..
        } = request
        else {
            panic!()
        };
        let id = last - 1 + i as u64;
        if chat == "a" {
            s.hear(vec![reply(id, None)]);
            s.tell(
                "a",
                Head {
                    later: Some(Box::new(Later {
                        message,
                        to: *to,
                        at: 1,
                        undo: true,
                        after: None,
                        paused: Some(Paused::Changed),
                    })),
                    ..Default::default()
                },
            );
            assert!(
                s.tree()
                    .iter()
                    .any(|n| n["aria"]["description"] == feed::lang::book::SHARE_PAUSED.get())
            );
        } else {
            s.hear(vec![reply(id, Some(Refusal::InUse))]);
            assert!(s.tree().iter().any(
                |n| n["aria"]["description"] == feed::lang::book::OPEN_IN_ANOTHER_PROGRAM.get()
            ));
        }
    }
    assert!(s.sees("share-again"));
    assert_eq!(s.field(), PROMPT);
    assert!(outgoing(&mut s).is_empty());
}

#[gpui::test]
fn no_command_or_attachment_and_no_higher_access_than_the_source(cx: &mut TestAppContext) {
    let mut s = scene(
        cx,
        vec![
            row("a", 1, Status::Idle),
            Row {
                settings: Settings {
                    access: Some(Access::Full),
                    ..Default::default()
                },
                ..row("other", 2, Status::Idle)
            },
        ],
    );
    s.press("share-button");
    s.frame(240);
    s.write("thread other");
    assert!(!s.sees("share-choice-0") && !s.sees("share-choice-1"));
    s.keys("escape");
    s.keys("cmd-l cmd-a");
    s.write("/compact now");
    s.press("share-button");
    assert!(!s.sees("share-next"));
    s.press("attach");
    s.cx.simulate_path_prompt_response(|_| Some(vec!["/w/shop/cart.rs".into()]));
    s.cx.run_until_parked();
    s.keys("cmd-l cmd-a");
    s.write("with a file");
    s.press("share-button");
    assert!(!s.sees("share-next"));
    assert!(outgoing(&mut s).is_empty());
    assert_eq!(s.field(), "with a file");
}
