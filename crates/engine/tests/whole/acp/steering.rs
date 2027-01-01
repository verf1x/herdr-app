//! Race the steering receipt with the ordinary prompt and with a restart.
use super::*;

fn pending(on: bool) -> (Rig, View) {
    let rig = Rig::new("acp-steer", USUAL);
    rig.install_acp(".kimi-code/bin", "kimi");
    if on {
        std::fs::write(rig.root.join("agent/steering"), "").unwrap();
    }
    let mut view = rig.view();
    view.begin(&rig, "kimi");
    view.send("u1", "hang", true);
    let begun = view.till("busy", |s| {
        s.said("u1").is_some() && s.head.status == Status::Working
    });
    assert_eq!(begun.head.steers, on);
    (rig, view)
}

fn steered(rig: &Rig) -> String {
    std::fs::read_to_string(rig.root.join("agent/steered")).unwrap()
}

fn turns(rig: &Rig) -> String {
    std::fs::read_to_string(rig.root.join("agent/words")).unwrap()
}

// A fast turn can finish between two flushes. Its feed and its first
// sidebar row arrive separately, even when both already say Idle.
fn second_answer(view: &View, text: &str) -> Seen {
    view.answered(text);
    view.till("the second turn in the sidebar", |s| {
        s.row().turn >= 2 && s.row().status == Status::Idle
    })
}

#[test]
fn injected_messages_share_the_turn_and_an_attempt_crossing_its_end_gets_one_new_turn() {
    for timing in ["early", "late"] {
        let (rig, mut view) = pending(true);
        view.send("u2", "shop", true);
        let receipt = view.till("injected", |s| {
            s.said("u2")
                .is_some_and(|s| s.mid && s.reached == Reached::Taken)
        });
        assert_eq!(receipt.row().turn, 1);
        assert!(receipt.head.queue.is_empty());
        view.send("u3", timing, true);
        let end = second_answer(&view, timing);
        assert_eq!(end.items.iter().filter(|i| i.id == "u3").count(), 1);
        assert!(!end.said("u3").unwrap().mid);
        assert_eq!(end.row().turn, 2);
        assert_eq!(steered(&rig), format!("shop\n{timing}\n"));
        assert_eq!(turns(&rig), format!("hang\n{timing}\n"));
    }
}

#[test]
fn refused_or_unsupported_words_and_commands_stay_editable_until_their_turn() {
    for (on, words) in [(true, "refuse"), (true, "/review"), (false, "shop")] {
        let (rig, mut view) = pending(on);
        view.send("u2", words, true);
        let waiting = view.till("queued", |s| {
            s.head.queue.iter().any(|m| m.id == "u2" && !m.now)
        });
        assert!(waiting.said("u2").is_none());
        if words == "refuse" {
            assert_eq!(steered(&rig), "refuse\n");
        } else {
            assert_eq!(
                view.ask(Request::Deliver {
                    chat: CHAT.into(),
                    turn: 1,
                    message: "u2".into(),
                    target: None
                }),
                None
            );
            assert!(!rig.root.join("agent/steered").exists());
        }
        view.stop();
        let held = view.till("stopped", |s| s.row().ended == Ended::Stopped);
        assert_eq!(held.head.queue[0].text, words);
        assert_eq!(turns(&rig), "hang\n");
        assert_eq!(
            view.ask(Request::Deliver {
                chat: CHAT.into(),
                turn: held.row().turn,
                message: "u2".into(),
                target: None
            }),
            None
        );
        let end = second_answer(&view, words);
        assert_eq!(end.row().turn, 2);
        assert_eq!(turns(&rig), format!("hang\n{words}\n"));
    }
}

#[test]
fn a_lost_receipt_and_a_waiting_file_are_recovered_once_after_restart_and_stop() {
    let (mut rig, mut view) = pending(true);
    view.send("u2", "shop", true);
    view.till("received", |s| {
        s.said("u2").is_some_and(|m| m.reached == Reached::Taken)
    });
    let file = rig.root.join("work/plan.md");
    std::fs::write(&file, "orders").unwrap();
    let files = vec![file.to_string_lossy().to_string()];
    assert_eq!(
        view.ask(Request::Send {
            chat: CHAT.into(),
            now: true,
            message: Message {
                id: "u3".into(),
                text: "lost".into(),
                files: files.clone(),
                now: true
            }
        }),
        None
    );
    view.till("awaiting receipt", |s| {
        s.said("u3").is_some_and(|m| m.reached == Reached::Sent)
    });
    view.send("u4", "later", false);
    view.send("u5", "also urgent", true);
    view.till("queued", |s| {
        s.head.queue.len() == 2 && s.head.queue[0].id == "u5" && s.head.queue[0].now
    });
    rig.crash();
    rig.again();
    view = rig.view();
    view.watch();
    view.till("back", |s| {
        s.said("u3").is_some_and(|m| m.reached == Reached::Sent)
    });
    view.stop();
    let s = view.till("cancelled", |s| s.row().ended == Ended::Stopped);
    assert!(s.said("u2").is_some() && s.said("u3").is_none());
    assert_eq!(
        s.head
            .queue
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["u3", "u5", "u4"]
    );
    assert_eq!(s.head.queue[0].files, files);
    assert!(s.head.queue.iter().all(|m| !m.now));
    rig.crash();
    rig.again();
    view = rig.view();
    view.watch();
    let after = view.till("held", |s| {
        s.row().status == Status::Idle && s.head.queue.len() == 3
    });
    assert_eq!(after.head.queue, s.head.queue);
    assert_eq!(turns(&rig), "hang\n");
    assert_eq!(steered(&rig).matches("lost").count(), 1);
}

#[test]
fn an_unknown_receipt_never_causes_an_automatic_second_delivery() {
    let (rig, mut view) = pending(true);
    view.send("u2", "bad", true);
    view.till("unknown delivery", |s| {
        s.said("u2").is_some_and(|m| m.reached == Reached::Unsure)
    });
    view.send("u3", "finish", true);
    let done = view.answered("together");
    assert_eq!(done.row().turn, 1);
    assert!(done.head.queue.is_empty());
    assert_eq!(steered(&rig), "bad\nfinish\n");
    assert_eq!(turns(&rig), "hang\n");
}

#[test]
#[ignore = "exercises the full twenty-second steering deadline"]
fn a_silent_receipt_expires_without_timing_out_the_active_prompt() {
    let (rig, mut view) = pending(true);
    let at = Instant::now();
    view.send("u2", "lost", true);
    view.till("in flight", |s| {
        s.said("u2").is_some_and(|s| s.reached == Reached::Sent)
    });
    let unconfirmed = view.within(30, "unconfirmed", |s| {
        s.said("u2").is_some_and(|m| m.reached == Reached::Unsure)
    });
    assert!(at.elapsed() >= Duration::from_secs(19));
    assert_eq!(unconfirmed.head.status, Status::Working);
    view.send("u3", "finish", true);
    let end = view.answered("together");
    assert_eq!(end.row().turn, 1);
    assert_eq!(steered(&rig), "lost\nfinish\n");
    assert_eq!(turns(&rig), "hang\n");
}

#[test]
fn the_steering_queue_stays_held_on_refusal_and_on_a_limit() {
    for words in ["fail main", "end limit"] {
        let (rig, mut view) = pending(true);
        view.send("u2", "later", false);
        view.send("u3", words, true);
        let failed = view.till("error held the queue", |s| {
            s.head.status == Status::Idle && s.problem().is_some() && s.row().ended == Ended::Broken
        });
        assert_eq!(failed.head.queue.len(), 1);
        assert_eq!(failed.head.queue[0].text, "later");
        assert_eq!(steered(&rig), format!("{words}\n"));
        assert_eq!(turns(&rig), "hang\n");
    }
}

#[test]
fn only_the_window_that_took_a_draft_can_recover_it_after_reconnect() {
    let (mut rig, mut first) = pending(true);
    first.send("u2", "edit this", false);
    first.till("waiting", |s| s.head.queue.len() == 1);
    let mut second = rig.view();
    second.watch();
    second.till("also waiting", |s| s.head.queue.len() == 1);
    let edit = |agent: &str, ticket: &str| Request::EditQueue {
        chat: CHAT.into(),
        message: "u2".into(),
        agent: agent.into(),
        ticket: ticket.into(),
    };
    assert_eq!(second.ask(edit("codex", "other")), Some(Refusal::Over));
    assert_eq!(first.ask(edit("kimi", "mine")), None);
    assert_eq!(second.ask(edit("kimi", "other")), Some(Refusal::Sent));
    assert_eq!(first.ask(edit("kimi", "mine")), None);
    rig.crash();
    rig.again();
    let mut again = rig.view();
    again.watch();
    again.till("no pending draft", |s| {
        s.head.queue.is_empty() && s.head.status == Status::Working
    });
    assert_eq!(again.ask(edit("kimi", "other")), Some(Refusal::Sent));
    assert_eq!(again.ask(edit("kimi", "mine")), None);
    again.stop();
    again.till("end", |s| s.row().ended == Ended::Stopped);
    assert_eq!(turns(&rig), "hang\n");
}
