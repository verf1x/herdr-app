//! The buttons for a delayed receipt and an agent that has stopped listening.
use super::*;

#[gpui::test]
fn the_silence_warning_leaves_codex_and_the_next_message_to_the_person(cx: &mut TestAppContext) {
    let rig = Rig::new("window-silent", "500,600000,600000,15000,5000,3000,350");
    let mut observer = rig.view();
    observer.begin(&rig, "codex");
    observer.send("u1", "shop", true);
    observer.answered_by("shop", "codex");
    let mut r = open(cx, &rig);
    let first = r.current().session;
    r.post("mute");
    r.till("silence", |m, _| {
        m.here().is_some_and(|o| o.head.hold == Some(Hold::Silent))
    });
    r.scene.frame(230);
    r.scene.adapter(true);
    let words = "The agent has been silent since your message. It may have it or not: wait, or stop and send it again";
    r.scene.control(words);
    assert_eq!(r.current().status, Status::Working);
    r.scene.press("send");
    r.till("stopped", |m, _| {
        m.desk.open().is_some_and(|r| r.status == Status::Idle)
            && m.here().is_some_and(|o| o.head.hold.is_none())
    });
    r.scene.frame(230);
    r.post("recall");
    r.done("codex", "recall");
    assert_eq!(r.current().session, first);
    assert!(!r.texts().iter().any(|text| text.contains("mute")));
}

#[gpui::test]
fn clicking_stop_before_codex_names_the_turn_stops_only_that_turn(cx: &mut TestAppContext) {
    let rig = Rig::new("window-early-stop", "5000,600000,600000");
    let mut observer = rig.view();
    observer.begin(&rig, "codex");
    let mut r = open(cx, &rig);
    let wait = rig.root.join("agent/block-setup");
    std::fs::write(&wait, "turn/start").unwrap();
    r.post("count 5000 every 10");
    r.till("receipt before the turn", |m, _| {
        m.here()
            .is_some_and(|o| o.head.status == Status::Working && o.head.queue.is_empty())
    });
    rig::until("unanswered turn/start", || {
        rig.root.join("agent/blocked-pid").is_file()
    });
    r.scene.frame(230);
    r.scene.press("send");
    r.scene.press("send");
    std::fs::remove_file(wait).unwrap();
    let seen = observer.till("stop", |s| s.row().ended == Ended::Stopped);
    assert_eq!(
        seen.items
            .iter()
            .filter(|i| matches!(i.body, Body::Note(Note::Stopped)))
            .count(),
        1
    );
    assert!(seen.items.iter().any(|i|matches!(&i.body,Body::User(s) if s.reached==Reached::Taken && s.text=="count 5000 every 10")));
    assert!(seen.head.queue.is_empty());
    r.till("stopped", |m, _| {
        m.desk.open().is_some_and(|row| row.ended == Ended::Stopped)
    });
    r.scene.frame(230);
    r.post("site");
    r.done("codex", "site");
}

#[gpui::test]
fn the_stop_button_retries_a_missed_acp_cancel_in_the_same_session(cx: &mut TestAppContext) {
    let rig = Rig::new("window-cancel", "5000,600000,600000");
    rig.install_acp(".kimi-code/bin", "kimi");
    std::fs::write(rig.root.join("agent/miss-stops"), "1").unwrap();
    let mut observer = rig.view();
    observer.begin(&rig, "kimi");
    observer.send("u1", "hang", true);
    observer.till("active", |s| {
        s.said("u1").is_some() && s.row().session.is_some()
    });
    let mut r = open(cx, &rig);
    let first = r.current().session;
    r.scene.press("send");
    r.till("end of turn", |m, _| {
        m.desk.open().is_some_and(|row| row.ended == Ended::Stopped)
    });
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/cancels")).unwrap(),
        "shop\nshop\n"
    );
    r.scene.frame(230);
    r.post("site");
    r.done("kimi", "site");
    assert_eq!(r.current().session, first);
}

#[gpui::test]
fn the_arrow_injects_only_plain_messages_into_a_steerable_acp_session(cx: &mut TestAppContext) {
    let rig = Rig::new("window-steering", USUAL);
    rig.install_acp(".kimi-code/bin", "kimi");
    std::fs::write(rig.root.join("agent/steering"), "").unwrap();
    let mut observer = rig.view();
    observer.begin(&rig, "kimi");
    observer.send("u1", "hang", true);
    observer.till("busy", |s| s.said("u1").is_some() && s.head.steers);
    let mut r = open(cx, &rig);
    r.scene.write("shop");
    r.scene.press("at-once");
    observer.till("joined", |s| {
        s.items.iter().any(|i| {
            matches!(&i.body,Body::User(u)
        if u.text=="shop" && u.mid && u.reached==Reached::Taken)
        })
    });
    r.scene.write("/review");
    assert!(!r.scene.sees("at-once"));
    r.scene.keys("cmd-enter");
    r.till("command waits", |m, _| {
        m.here()
            .is_some_and(|o| o.head.queue.iter().any(|m| !m.now && m.text == "/review"))
    });
    r.scene.frame(230);
    assert!(r.scene.sees("queued-0"));
    r.scene.write("finish");
    r.scene.press("at-once");
    r.done("kimi", "/review");
    assert_eq!(r.texts(), ["Done: together", "Done: /review"]);
    assert_eq!(r.current().turn, 2);
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/steered")).unwrap(),
        "shop\nfinish\n"
    );
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/words")).unwrap(),
        "hang\n/review\n"
    );
}

#[gpui::test]
fn an_acp_agent_without_steering_keeps_the_queue_when_stopped(cx: &mut TestAppContext) {
    let rig = Rig::new("window-wait", USUAL);
    rig.install_acp(".kimi-code/bin", "kimi");
    let mut observer = rig.view();
    observer.begin(&rig, "kimi");
    observer.send("u1", "hang", true);
    observer.till("busy", |s| s.said("u1").is_some());
    let mut r = open(cx, &rig);
    r.scene.write("site");
    assert!(!r.scene.sees("at-once"));
    r.scene.keys("cmd-enter");
    r.till("waiting for turn", |m, _| {
        m.here()
            .is_some_and(|o| o.head.queue.iter().any(|m| !m.now && m.text == "site"))
    });
    r.scene.frame(230);
    assert!(r.scene.sees("queued-0"));
    r.scene.press("send");
    r.till("waiting for person", |m, _| {
        m.here()
            .is_some_and(|o| o.head.status == Status::Idle && o.head.queue.len() == 1)
            && m.desk.open().is_some_and(|r| r.ended == Ended::Stopped)
    });
    r.scene.frame(230);
    r.scene.press("now-0");
    r.done("kimi", "site");
    assert!(!rig.root.join("agent/steered").exists());
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/words")).unwrap(),
        "hang\nsite\n"
    );
}

#[gpui::test]
fn a_new_thread_releases_one_message_when_the_chosen_thread_succeeds(cx: &mut TestAppContext) {
    let rig = Rig::new("window-after-turn", USUAL);
    let mut observer = rig.view();
    observer.begin(&rig, "claude");
    observer.send("first", "first", true);
    observer.answered("first");
    let mut r = open(cx, &rig);
    r.done("claude", "first");
    r.post("hold stream");
    r.till("active turn", |m, _| {
        m.desk.open().is_some_and(|row| row.completion.is_some())
    });
    let source = r.current();
    let expected = talk::dispatch::After::new(&source, None).unwrap();
    r.scene.go(Page::New);
    r.scene.frame(230);
    r.scene.write("review cart");
    r.scene.press("send-later");
    r.scene.frame(230);
    r.scene.press("later-after");
    r.scene.frame(230);
    r.scene.press("after-source-0");
    assert_eq!(r.scene.field(), "review cart");
    r.scene.press("after-confirm");
    r.till("waiting for one turn", |m, _| {
        m.here().is_some_and(|o| {
            o.chat != CHAT
                && o.head.later.as_ref().is_some_and(|later| {
                    later.after.as_ref() == Some(&expected) && later.paused.is_none()
                })
        })
    });
    let target = r.current();
    assert!(r.texts().is_empty());
    assert_eq!(target.status, Status::Idle);
    std::fs::write(rig.root.join("agent/retry-go"), "go").unwrap();
    observer.answered("hold stream");
    r.done(&target.agent, "review cart");
    assert_eq!(r.current().chat, target.chat);
    assert_eq!(r.texts(), ["Done: review cart"]);
    assert!(!r.scene.sees("scheduled-draft"));
}
