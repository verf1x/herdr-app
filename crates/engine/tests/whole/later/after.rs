use super::*;
use std::fs;
use talk::dispatch::After;

const SOURCE: &str = "source";

fn running(rig: &Rig, view: &mut View, prompt: &str) -> (Seen, View, After) {
    let target = ready(view);
    let mut source = rig.view();
    let row = target.row();
    assert_eq!(
        source.ask(Request::New {
            chat: SOURCE.into(),
            folder: row.folder.clone(),
            agent: row.agent.clone(),
            settings: Settings::default(),
        }),
        None
    );
    source.turn_to(SOURCE);
    fs::write(rig.root.join("agent/hold-step"), "").unwrap();
    source.send("first", prompt, false);
    let active = source.till("a receipt for this turn", |s| s.row().completion.is_some());
    let after = After::new(active.row(), Some(row))
        .unwrap_or_else(|| panic!("advertised an unusable turn {:?} for {row:?}", active.row()));
    (target, source, after)
}

fn finish(rig: &Rig) {
    fs::remove_file(rig.root.join("agent/hold-step")).unwrap();
}

fn take(agent: &str) -> Request {
    Request::EditQueue {
        chat: CHAT.into(),
        message: "later".into(),
        agent: agent.into(),
        ticket: "return".into(),
    }
}

fn held(view: &View) {
    let held = view.till("waiting without a timer", |s| s.head.later.is_some());
    let draft = held.head.later.unwrap();
    assert_eq!(draft.after.unwrap().chat, SOURCE);
    assert_eq!(draft.at, 0);
    assert!(draft.paused.is_none());
}

fn interrupted(view: &mut View) {
    let seen = view.till("manual recovery", |s| paused(s, Paused::Interrupted));
    assert_eq!(seen.texts(), ["Done: shop"]);
    assert_eq!(view.ask(early()), Some(Refusal::PendingWork));
    assert_eq!(view.ask(take(&seen.row().agent)), None);
    assert!(view.now().head.later.is_none());
}

#[test]
fn a_returned_draft_cannot_reclaim_a_live_turn_after_many_other_edits() {
    let rig = Rig::new("returned-claim", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    let (target, source, after) = running(&rig, &mut view, "hold-step");
    let first = schedule(&target, When::After(after), vec![]);
    assert_eq!(view.ask(first.clone()), None);
    held(&view);
    assert_eq!(view.ask(take(&target.row().agent)), None);
    for n in 0..35 {
        assert_eq!(
            take_timer(&mut view, &target, wall() + 60_000, &format!("note-{n}")),
            None
        );
    }
    let mut other = rig.view();
    other.watch();
    assert_eq!(other.ask(first), None);
    assert!(other.now().head.later.is_none());
    finish(&rig);
    source.answered("hold-step");
    assert_eq!(view.ask(early()), Some(Refusal::Sent));
}

with_each! {
    the_selected_turn_triggers_once_without_a_window_or_a_chain(rig, view, USUAL) {
        let (target, mut source, after) = running(&rig, &mut view, "hold-step private-source");
        let later = |receipt| schedule(&target, When::After(receipt), vec![]);
        let mut unknown = View::connection(&rig.socket());
        assert_eq!(unknown.ask(later(after.clone())), Some(Refusal::Unknown));
        let mut stale = after.clone();
        stale.turn += 1;
        assert_eq!(view.ask(later(stale)), Some(Refusal::Over));
        let mut stale = after.clone();
        stale.target_turn += 1;
        assert_eq!(view.ask(later(stale)), Some(Refusal::Over));
        let mut stale = after.clone();
        stale.token[0] ^= 1;
        assert_eq!(view.ask(later(stale)), Some(Refusal::Over));
        let mut stale = after.clone();
        stale.chat = CHAT.into();
        assert_eq!(view.ask(later(stale)), Some(Refusal::Over));

        let mut request = later(after.clone());
        let prompt = "hold stream";
        if let Request::Schedule { message, .. } = &mut request {
            message.text = prompt.into();
        }
        assert_eq!(view.ask(request.clone()), None);
        assert_eq!(view.ask(request.clone()), None);
        held(&view);
        source.till("the receipt is claimed", |s| s.row().completion.is_none());
        let mut third = rig.view();
        assert!(third.now().rows.iter().any(|r| r.chat == SOURCE && r.completion.is_none()));
        assert_eq!(third.ask(Request::New {
            chat: "third".into(),
            folder: target.row().folder.clone(),
            agent: target.row().agent.clone(),
            settings: Settings::default(),
        }), None);
        let mut duplicate = later(After { target_turn: 0, ..after.clone() });
        if let Request::Schedule { chat, to, .. } = &mut duplicate {
            *chat = "third".into();
            to.session = None;
        }
        assert_eq!(third.ask(duplicate), Some(Refusal::Over));
        source.send("again", "another source turn", false);
        drop(third);
        drop(view);
        drop(source);
        finish(&rig);

        let mut reopened = rig.view();
        reopened.watch();
        let working = reopened.till("automatic turn accepted", |s| {
            s.said("later").is_some_and(|m| m.reached == Reached::Taken)
                && s.row().status == Status::Working
        });
        assert!(working.row().completion.is_none());
        assert_eq!(working.said("later").unwrap().text, prompt);
        assert!(working.head.later.is_none());
        fs::write(rig.root.join("agent/retry-go"), "").unwrap();
        let sent = reopened.answered(prompt);
        assert_eq!(sent.row().turn, target.row().turn + 1);
        assert!(!sent.texts().join(" ").contains("private-source"));
        assert_eq!(reopened.ask(request), None);
        let mut late = later(after);
        if let Request::Schedule { message, .. } = &mut late {
            message.id = "different".into();
        }
        assert_eq!(reopened.ask(late), Some(Refusal::Over));
        assert!(reopened.now().head.queue.is_empty());
    }

    a_failed_turn_does_not_arm_its_successor(rig, view, USUAL) {
        let (target, mut source, after) = running(&rig, &mut view, "hold-step limit");
        assert_eq!(view.ask(schedule(&target, When::After(after), vec![])), None);
        held(&view);
        finish(&rig);
        source.till("source error", |s| s.row().ended == Ended::Broken);
        source.send("second", "successful", true);
        source.answered("successful");
        interrupted(&mut view);
    }

    closing_the_source_intercepts_its_completion(rig, view, USUAL) {
        let (target, mut source, after) = running(&rig, &mut view, "hold-step");
        let turn = after.turn;
        assert_eq!(view.ask(schedule(&target, When::After(after), vec![])), None);
        held(&view);
        assert_eq!(source.ask(Request::StopAndClose { chat: SOURCE.into(), turn }), None);
        finish(&rig);
        interrupted(&mut view);
    }

    an_unconfirmed_receipt_is_not_replayed_when_the_engine_returns(rig, view, USUAL) {
        let (target, _source, after) = running(&rig, &mut view, "hold-step");
        let request = schedule(&target, When::After(after), vec![]);
        assert_eq!(view.ask(request.clone()), None);
        held(&view);
        rig.crash();
        finish(&rig);
        rig.again();
        view = rig.view();
        view.watch();
        assert_eq!(view.ask(request), None);
        interrupted(&mut view);
    }
}

with_each! {
    returning_or_sending_now_releases_the_claim_before_the_source_finishes(rig, view, USUAL) {
        let (target, source, after) = running(&rig, &mut view, "hold-step");
        let later = |receipt| schedule(&target, When::After(receipt), vec![]);
        assert_eq!(view.ask(later(after.clone())), None);
        held(&view);
        assert_eq!(view.ask(take(&target.row().agent)), None);
        let active = source.till("source available again", |s| s.row().completion.is_some());
        assert_eq!(active.row().completion, Some(after.token));
        let mut next = later(after);
        if let Request::Schedule { message, .. } = &mut next {
            message.id = "second".into();
        }
        assert_eq!(view.ask(next), None);
        held(&view);
        assert_eq!(view.ask(Request::SendEarly { chat: CHAT.into(), message: "second".into() }), None);
        let delivered = view.answered("compare site");
        assert!(delivered.said("later").is_none());
        assert!(delivered.said("second").is_some());
        assert!(delivered.head.later.is_none());
        finish(&rig);
        source.answered("hold-step");
        assert!(view.now().head.queue.is_empty());
    }

    a_waiting_question_must_be_answered_before_the_event(rig, view, USUAL) {
        let prompt = "hold-step stale-finish ask";
        let (target, mut source, after) = running(&rig, &mut view, prompt);
        let mut other = rig.view();
        other.watch();
        let request = schedule(&target, When::After(after.clone()), vec![]);
        assert_eq!(view.ask(request.clone()), None);
        assert_eq!(other.ask(request), None);
        let mut different = schedule(&target, When::After(after), vec![]);
        if let Request::Schedule { message, .. } = &mut different {
            message.id = "other".into();
        }
        assert_eq!(other.ask(different), Some(Refusal::Over));
        held(&other);
        source.send("next", "after permission", false);
        finish(&rig);
        let question = source.till("source question", |s| !s.head.asks.is_empty());
        assert_eq!(question.head.queue.len(), 1);
        assert_eq!(question.head.queue[0].id, "next");
        held(&view);
        assert_eq!(view.now().texts(), ["Done: shop"]);
        source.answer(Answer::Allow);
        source.answered("after permission");
        let done = view.answered("compare site");
        let also = other.answered("compare site");
        assert_eq!(done.row().turn, target.row().turn + 1);
        assert_eq!(done.texts(), also.texts());
    }

    the_same_turn_cannot_authorize_a_replaced_attachment(rig, view, USUAL) {
        let (target, source, after) = running(&rig, &mut view, "hold-step");
        let path = rig.root.join("work/cart.txt");
        fs::write(&path, "shop").unwrap();
        let names = vec![path.to_string_lossy().to_string()];
        assert_eq!(view.ask(schedule(&target, When::After(after), names)), None);
        held(&view);
        fs::rename(&path, rig.root.join("original")).unwrap();
        fs::write(&path, "shop").unwrap();
        finish(&rig);
        source.answered("hold-step");
        let saved = view.till("replaced file", |s| paused(s, Paused::Changed));
        assert_eq!(saved.texts(), ["Done: shop"]);
        assert_eq!(saved.head.later.as_ref().unwrap().message.files.len(), 1);
    }

    changing_the_target_invalidates_the_trigger_before_delivery(rig, view, USUAL) {
        let (target, source, after) = running(&rig, &mut view, "hold-step");
        assert_eq!(view.ask(schedule(&target, When::After(after), vec![])), None);
        held(&view);
        view.set(Settings { model: Some("changed".into()), ..target.row().settings.clone() });
        finish(&rig);
        source.answered("hold-step");
        let saved = view.till("changed target", |s| paused(s, Paused::Changed));
        assert_eq!(saved.texts(), ["Done: shop"]);
        assert!(saved.head.later.unwrap().after.is_some());
    }
}

fn confirmed(rig: &mut Rig, view: &mut View, attachment: bool) {
    let (target, source, after) = running(rig, view, "hold-step");
    let before = view.now().work.settings;
    let cap = WorkSettings {
        turn_limit: Some(TurnLimit::Fixed(0)),
        ..before
    };
    assert_eq!(view.ask(Request::WorkSettings { before, after: cap }), None);
    let mut files = vec![];
    if attachment {
        let path = rig.root.join("work/cart.txt");
        fs::write(&path, "shop").unwrap();
        files.push(path.display().to_string());
    }
    let request = schedule(&target, When::After(after), files.clone());
    assert_eq!(view.ask(request.clone()), None);
    held(view);
    finish(rig);
    source.answered("hold-step");
    let saved = |s: &Seen| {
        if attachment {
            // The file check must wait for a slot. The event is already durable.
            s.head
                .later
                .as_ref()
                .is_some_and(|p| p.after.is_none() && p.paused.is_none() && p.at > 0)
        } else {
            // Without files it can already be in the ordinary queue.
            s.head.waiting_slot == Some(0)
                && s.head.queue.len() == 1
                && s.head.queued_schedule.as_deref() == Some("later")
        }
    };
    view.till("committed success", saved);
    rig.crash();
    rig.again();
    *view = rig.view();
    view.watch();
    view.till("still paused by capacity", saved);
    // Reconnect may retry the request whose acknowledgement was lost.
    assert_eq!(view.ask(request.clone()), None);
    assert_eq!(
        view.ask(Request::WorkSettings {
            before: cap,
            after: before
        }),
        None
    );
    let sent = view.till("one automatic turn", |s| {
        s.row().status == Status::Idle
            && s.said("later").is_some_and(|m| m.reached == Reached::Taken)
    });
    let message = sent.said("later").unwrap();
    assert_eq!(message.text, "compare site");
    assert_eq!(message.files, files);
    assert_eq!(sent.row().turn, target.row().turn + 1);
    assert!(
        sent.head.later.is_none()
            && sent.head.queue.is_empty()
            && sent.head.queued_schedule.is_none()
    );
    assert_eq!(view.ask(request), None);
    assert!(view.now().head.later.is_none());
}

enum DuringSetup {
    ChangeModel,
    ReplaceFile,
    Restart,
}

fn first_handshake(action: DuringSetup) {
    let mut rig = Rig::new("new-target", USUAL);
    let mut origin = rig.view();
    origin.begin(&rig, "codex");
    let target = origin.now();
    let mut source = rig.view();
    assert_eq!(
        source.ask(Request::New {
            chat: SOURCE.into(),
            agent: "claude".into(),
            folder: target.row().folder.clone(),
            settings: Settings::default(),
        }),
        None
    );
    source.turn_to(SOURCE);
    fs::write(rig.root.join("agent/hold-step"), "").unwrap();
    source.send("first", "hold-step", false);
    let active = source.till("source ready", |s| s.row().completion.is_some());
    let after = After::new(active.row(), Some(target.row())).unwrap();
    let path = rig.root.join("work/cart.txt");
    let mut files = vec![];
    if !matches!(action, DuringSetup::ChangeModel) {
        fs::write(&path, "shop").unwrap();
        files.push(path.display().to_string());
    }
    let request = schedule(&target, When::After(after), files.clone());
    let block = rig.root.join("agent/block-setup");
    fs::write(&block, "thread/start").unwrap();
    assert_eq!(origin.ask(request.clone()), None);
    held(&origin);
    finish(&rig);
    source.answered("hold-step");
    rig.pid("blocked-pid");
    match action {
        DuringSetup::ReplaceFile => {
            fs::rename(&path, rig.root.join("original")).unwrap();
            fs::write(&path, "shop").unwrap();
        }
        DuringSetup::ChangeModel => {
            let mut other = rig.view();
            other.watch();
            other.set(Settings {
                model: Some("changed".into()),
                ..target.row().settings.clone()
            });
        }
        DuringSetup::Restart => {
            rig.crash();
            rig.again();
            origin = rig.view();
            origin.watch();
            let kept = origin.till("guard survives replay", |s| {
                s.head.queued_schedule.as_deref() == Some("later")
            });
            assert_eq!(kept.head.queue[0].files, files);
            assert_eq!(origin.ask(request.clone()), None);
            fs::remove_file(block).unwrap();
            let sent = origin.till("one reply with the attachment", |s| {
                s.head.status == Status::Idle && s.said("later").is_some() && !s.texts().is_empty()
            });
            assert_eq!(sent.said("later").unwrap().files, files);
            assert_eq!(sent.said("later").unwrap().reached, Reached::Taken);
            assert!(sent.head.queued_schedule.is_none());
            assert_eq!(origin.ask(request), None);
            assert_eq!(sent.texts().len(), 1);
            assert!(sent.texts()[0].starts_with("Done: compare site"));
            assert!(origin.now().head.queue.is_empty());
            return;
        }
    }
    fs::remove_file(block).unwrap();
    let seen = origin.till("blocked before first prompt", |s| {
        paused(s, Paused::Changed) && s.row().turn == 0 || s.said("later").is_some()
    });
    assert!(paused(&seen, Paused::Changed), "the changed draft was sent");
    assert_eq!(origin.ask(request), None);
    assert_eq!(seen.head.later.as_ref().unwrap().message.files, files);
    assert!(seen.head.queue.is_empty() && seen.said("later").is_none());
    assert_eq!(seen.row().turn, 0);
}

#[test]
fn a_new_target_cannot_change_model_during_the_first_handshake() {
    first_handshake(DuringSetup::ChangeModel);
}

#[test]
fn an_attachment_cannot_be_substituted_during_the_first_handshake() {
    first_handshake(DuringSetup::ReplaceFile);
}

#[test]
fn an_unchanged_attachment_crosses_a_restart_during_setup_once() {
    first_handshake(DuringSetup::Restart);
}

with_each! {
    a_confirmed_turn_cannot_inherit_new_permissions_while_waiting_for_capacity(rig, view, USUAL) {
        let (target, source, after) = running(&rig, &mut view, "hold-step");
        let before = view.now().work.settings;
        let cap = WorkSettings { turn_limit: Some(TurnLimit::Fixed(0)), ..before };
        assert_eq!(view.ask(Request::WorkSettings { before, after: cap }), None);
        let request = schedule(&target, When::After(after), vec![]);
        assert_eq!(view.ask(request.clone()), None);
        held(&view);
        finish(&rig);
        source.answered("hold-step");
        let waiting = |s: &Seen| s.head.waiting_slot == Some(0) && s.head.queue.len() == 1;
        view.till("saved in order", waiting);
        rig.crash();
        rig.again();
        view = rig.view();
        view.watch();
        view.till("same place after restart", waiting);
        let mut other = rig.view();
        other.watch();
        other.set(Settings { access: Some(Access::Full), ..target.row().settings.clone() });
        assert_eq!(view.ask(Request::WorkSettings { before: cap, after: before }), None);
        let seen = view.till("a decision about this draft", |s| {
            paused(s, Paused::Changed) && s.row().turn == target.row().turn || s.said("later").is_some()
        });
        assert!(paused(&seen, Paused::Changed), "the agent received a draft under a new access level");
        assert!(seen.head.queue.is_empty() && seen.said("later").is_none());
        assert_eq!(seen.row().turn, target.row().turn);
        let draft = seen.head.later.as_ref().unwrap();
        assert_eq!(draft.to.settings, target.row().settings);
        assert_eq!(view.ask(request), None);
        assert_eq!(view.ask(take(&target.row().agent)), None);
        assert!(view.now().head.later.is_none());
    }

    promoting_a_handoff_does_not_redirect_the_automatic_reply_to_the_next_agent(rig, view, USUAL) {
        let (target, source, after) = running(&rig, &mut view, "hold-step");
        let before = view.now().work.settings;
        let cap = WorkSettings { turn_limit: Some(TurnLimit::Fixed(0)), ..before };
        assert_eq!(view.ask(Request::WorkSettings { before, after: cap }), None);
        assert_eq!(view.ask(schedule(&target, When::After(after), vec![])), None);
        held(&view);
        finish(&rig);
        source.answered("hold-step");
        view.till("saved in order", |s| s.head.waiting_slot == Some(0) && s.head.queue.len() == 1);
        let next = if target.row().agent == "claude" { "codex" } else { "claude" };
        let mut other = rig.view();
        other.watch();
        assert_eq!(other.ask(Request::Pass {
            chat: CHAT.into(),
            message: Message { id: "handoff".into(), text: "site".into(), ..Default::default() },
            next: NextAgent { agent: next.into(), ..Default::default() },
        }), None);
        let queue = other.till("two waiting", |s| s.head.queue.len() == 2);
        assert_eq!(queue.head.queue[0].id, "later");
        assert_eq!(other.ask(Request::Deliver {
            chat: CHAT.into(),
            turn: queue.row().turn,
            message: "handoff".into(),
            target: Some(next.into()),
        }), None);
        other.till("deliberate change of order", |s| s.head.queue.first().is_some_and(|q| q.id == "handoff"));
        assert_eq!(view.ask(Request::WorkSettings { before: cap, after: before }), None);
        view.answered_by("site", next);
        let seen = view.till("held original", |s| paused(s, Paused::Changed) || s.said("later").is_some());
        assert!(seen.said("later").is_none() && seen.head.queue.is_empty());
        assert_eq!(seen.head.later.as_ref().unwrap().to.agent, target.row().agent);
        assert_eq!(view.ask(early()), Some(Refusal::Over));
        assert_eq!(view.ask(take(&target.row().agent)), None);
        view.send("subsequent", "manual", false);
        let sent = view.answered_by("manual", next);
        assert!(sent.said("later").is_none());
    }

    the_confirmed_trigger_survives_restart_before_its_file_check(rig, view, USUAL) {
        confirmed(&mut rig, &mut view, true);
    }
    a_committed_turn_waiting_for_a_slot_survives_without_another_event(rig, view, USUAL) {
        confirmed(&mut rig, &mut view, false);
    }
}

fn previous_journal(rig: &Rig, delivered: bool) {
    // An older version moved the message to the queue and retained only
    // its automatic ID. Exercise both an outstanding write and an ID for
    // which the conversation already holds an acknowledged prompt.
    let db = rusqlite::Connection::open(rig.home().journal()).unwrap();
    let data: String = db
        .query_row("SELECT data FROM chats WHERE id=?1", [CHAT], |row| {
            row.get(0)
        })
        .unwrap();
    let mut kept: serde_json::Value = serde_json::from_str(&data).unwrap();
    assert_eq!(kept["after_message"], "later");
    assert_eq!(kept["talk"]["queue"][0]["id"], "later");
    assert!(
        kept.as_object_mut()
            .unwrap()
            .remove("appointment")
            .is_some()
    );
    if delivered {
        kept["after_message"] = json!("first");
        kept["talk"]["queue"][0]["id"] = json!("first");
        kept["talk"]["queue"][0]["text"] = json!("shop");
    }
    db.execute(
        "UPDATE chats SET data=?1 WHERE id=?2",
        [kept.to_string(), CHAT.into()],
    )
    .unwrap();
}

fn old_trigger(rig: &mut Rig, view: &mut View, delivered: bool) {
    let (target, source, after) = running(rig, view, "hold-step");
    let before = view.now().work.settings;
    let cap = WorkSettings {
        turn_limit: Some(TurnLimit::Fixed(0)),
        ..before
    };
    assert_eq!(view.ask(Request::WorkSettings { before, after: cap }), None);
    let request = schedule(&target, When::After(after), vec![]);
    assert_eq!(view.ask(request.clone()), None);
    held(view);
    finish(rig);
    source.answered("hold-step");
    view.till("saved trigger", |s| {
        s.head.queued_schedule.as_deref() == Some("later")
    });
    rig.crash();
    previous_journal(rig, delivered);
    rig.again();
    *view = rig.view();
    view.watch();
    assert_eq!(
        view.ask(Request::WorkSettings {
            before: cap,
            after: before
        }),
        None
    );
    if delivered {
        let saved = view.till("already delivered", |s| {
            s.head.queue.is_empty() && s.head.queued_schedule.is_none() && s.said("first").is_some()
        });
        assert_eq!(saved.said("first").unwrap().reached, Reached::Taken);
    } else {
        let waiting = view.till("manual review of old trigger", |s| {
            s.head.queue_paused
                && s.head.waiting_slot.is_none()
                && s.head.queued_schedule.as_deref() == Some("later")
        });
        assert_eq!(view.ask(request.clone()), None);
        assert_eq!(
            view.ask(Request::Deliver {
                chat: CHAT.into(),
                turn: waiting.row().turn,
                message: "later".into(),
                target: None,
            }),
            Some(Refusal::Over)
        );
        assert_eq!(view.ask(take(&target.row().agent)), None);
        assert_eq!(view.ask(request), None);
    }
    view.send("subsequent", "manual", true);
    let seen = view.answered("manual");
    assert_eq!(seen.texts(), ["Done: shop", "Done: manual"]);
    assert!(seen.head.queue.is_empty() && seen.head.queued_schedule.is_none());
}

with_each! {
    the_old_trigger_without_its_destination_requires_manual_review(rig, view, USUAL) {
        old_trigger(&mut rig, &mut view, false);
    }
    an_old_trigger_with_an_existing_receipt_cannot_repeat_the_turn(rig, view, USUAL) {
        old_trigger(&mut rig, &mut view, true);
    }
}
