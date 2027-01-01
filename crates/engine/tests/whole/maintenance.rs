//! The local updater observes the engine without subscribing to chats or
//! starting model discovery. A refusal must leave the same host in place.
use super::*;

fn poll(view: &mut View, transition: Option<Transition>) -> Maintenance {
    let n = view.now().maintenance.len();
    assert_eq!(view.ask(Request::Maintenance { transition }), None);
    view.till("maintenance", |s| s.maintenance.len() > n)
        .maintenance[n]
        .clone()
}

#[test]
fn an_idle_update_waits_through_a_question_and_refuses_an_incompatible_window() {
    let mut rig = Rig::new("idle-update", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "ask", true);
    view.till("question", |s| s.head.status == Status::Blocked);
    let mut check = View::connection(&rig.home().engine().unwrap());
    let current = poll(&mut check, None);
    assert_eq!(current.version, VERSION);
    assert_eq!(current.windows, 1);
    assert!(
        current
            .busy
            .iter()
            .any(|label| label.contains(CHAT) && label.contains("ask"))
    );
    assert!(!current.leaving);
    for transition in [
        Transition {
            next: Some(VERSION),
            idle: true,
        },
        Transition {
            next: Some(VERSION + 1),
            idle: false,
        },
        Transition {
            next: None,
            idle: true,
        },
    ] {
        assert!(!poll(&mut check, Some(transition)).leaving);
    }
    assert!(rig.engine.try_wait().unwrap().is_none());
    view.answer(Answer::Allow);
    view.answered("ask");
    view.till("idle", |s| s.row().status == Status::Idle);
    let check_new = poll(
        &mut check,
        Some(Transition {
            next: Some(VERSION + 1),
            idle: false,
        }),
    );
    assert!(check_new.busy.is_empty() && check_new.windows > 0 && !check_new.leaving);
    assert!(
        poll(
            &mut check,
            Some(Transition {
                next: Some(VERSION),
                idle: true
            })
        )
        .leaving
    );
    until("engine ends", || rig.engine.try_wait().unwrap().is_some());
}

#[test]
fn a_compatible_update_rejoins_the_same_stream_and_preserves_a_waiting_send() {
    let mut rig = Rig::new("same-update", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("1", "count 200 every 5", true);
    view.till("first word", |s| !s.texts().is_empty());
    let old = rig.agent();
    assert!(alive(old));
    view.send("2", "check site", false);
    let mut check = View::connection(&rig.home().engine().unwrap());
    let next = Some(VERSION);
    let still = poll(&mut check, Some(Transition { next, idle: true }));
    assert!(!still.busy.is_empty() && !still.leaving);
    let go = poll(&mut check, Some(Transition { next, idle: false }));
    assert!(!go.busy.is_empty() && go.leaving);
    until("engine ends", || rig.engine.try_wait().unwrap().is_some());
    rig.again();
    let mut through = rig.view();
    through.watch();
    let seen = through.answered("check site");
    assert_eq!(
        seen.texts(),
        [&counted(200), "Done: count 200 every 5", "Done: check site"]
    );
    through.till("second turn completed", |s| {
        s.row().turn == 2 && s.row().status == Status::Idle
    });
    assert_eq!(rig.agent(), old);
    until("the previous host retires after the last reply", || {
        !alive(old)
    });
    through.send("3", "open shop", true);
    through.answered("open shop");
    assert_ne!(rig.agent(), old);
}
