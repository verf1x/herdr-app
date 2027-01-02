//! Two first messages submitted from a second window, before the engine
//! acknowledges either. A fresh client can never receive the old replies.
use super::*;
use talk::wire::{AgentRow, Refusal};

fn empty_thread() -> Vec<Word> {
    let mut batch = replies("a");
    for word in &mut batch {
        if let Word::News(News::Rows { rows, .. }) = word {
            rows[0].session = None;
            rows[0].temporary = true;
        }
    }
    for agent in ["claude", "codex"] {
        batch.push(Word::News(News::Agent(AgentRow {
            agent: agent.into(),
            name: agent.into(),
            installed: true,
            acp: None,
            can: Default::default(),
            models: vec![],
            usual: Default::default(),
        })));
    }
    batch
}

fn reply(peer: &Peer, to: u64, error: Option<Refusal>, cx: &mut TestAppContext) {
    peer.tx
        .try_send(Word::News(News::Reply { to, error }))
        .unwrap();
    cx.run_until_parked();
}

fn child(
    model: &Entity<Model>,
    peers: &RefCell<Vec<Peer>>,
    top: &mut VisualTestContext,
    cx: &mut TestAppContext,
) -> (Peer, VisualTestContext) {
    child_with(model, peers, top, cx, empty_thread())
}

fn child_with(
    model: &Entity<Model>,
    peers: &RefCell<Vec<Peer>>,
    top: &mut VisualTestContext,
    cx: &mut TestAppContext,
    batch: Vec<Word>,
) -> (Peer, VisualTestContext) {
    show(top, "row-a");
    let handle = window(model, "a", cx);
    let peer = peers.borrow().last().unwrap().clone();
    for word in batch {
        peer.tx.try_send(word).unwrap();
    }
    activate(handle, cx);
    let view = VisualTestContext::from_window(handle.into(), cx);
    view.simulate_resize(size(px(1350.), px(900.)));
    cx.run_until_parked();
    (peer, view)
}

fn send(peer: &Peer, view: &mut VisualTestContext, text: &str) -> u64 {
    write(view, text);
    click(view, "attach", MouseButton::Left);
    view.simulate_path_prompt_response(|_| Some(vec![format!("/work/shop/{text}.md").into()]));
    view.run_until_parked();
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    peer.commands
        .borrow()
        .iter()
        .position(|r| {
            matches!(r, Request::Send {message,..}
        if message.text == text && message.files.len() == 1)
        })
        .expect("sent with its attachment") as u64
        + 1
}

#[derive(Clone, Copy)]
enum Outcome {
    Pending(usize),
    BothRefused,
    Accepted(usize),
    TimedOut,
}

fn recover(after: Outcome, cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("window.json");
    let peers = Rc::new(RefCell::new(Vec::new()));
    let model = main_model(theme(), path.clone(), peers.clone(), cx);
    let main = cx.add_window(|w, cx| Shell::new(model.clone(), w, cx));
    let mut top = VisualTestContext::from_window(main.into(), cx);
    model.update(cx, |m, cx| m.hear(empty_thread(), cx));
    activate(main, cx);
    write(&mut top, "independent draft");
    let (peer, mut other) = child(&model, &peers, &mut top, cx);
    let tickets = [
        send(&peer, &mut other, "cart"),
        send(&peer, &mut other, "shipping"),
    ];
    write(&mut other, "later");
    let refused = Some(Refusal::NotReceived);
    let expected = match after {
        Outcome::Pending(i) => {
            reply(&peer, tickets[1 - i], refused, cx);
            "cart\n\nshipping\n\nlater"
        }
        Outcome::BothRefused | Outcome::TimedOut => {
            reply(&peer, tickets[1], refused, cx);
            let error = if matches!(after, Outcome::TimedOut) {
                Some(Refusal::Unconfirmed)
            } else {
                refused
            };
            reply(&peer, tickets[0], error, cx);
            "cart\n\nshipping\n\nlater"
        }
        Outcome::Accepted(i) => {
            reply(&peer, tickets[i], None, cx);
            if i == 0 {
                "shipping\n\nlater"
            } else {
                "cart\n\nlater"
            }
        }
    };
    other.simulate_keystrokes(KEYS.close_window);
    cx.run_until_parked();
    assert!(peer.tx.is_closed());
    model.update(cx, |m, _| m.save_now());
    let saved = std::fs::read_to_string(&path).unwrap();
    for text in ["cart", "shipping", "later"] {
        let quoted = format!("\"{text}\"");
        assert_eq!(saved.contains(text), expected.contains(text), "{text}");
        assert!(saved.matches(&quoted).count() <= 1);
    }
    assert_eq!(field(main, cx), "independent draft");
    activate(main, cx);
    let (next, mut again) = child(&model, &peers, &mut top, cx);
    let handle = window(&model, "a", cx);
    assert_eq!(field(handle, cx), expected);
    let files = handle
        .update(cx, |s, _, cx| s.composer.read(cx).draft(cx).files)
        .unwrap();
    let names = ["cart", "shipping"]
        .into_iter()
        .filter(|name| expected.contains(name))
        .map(|name| format!("/work/shop/{name}.md"))
        .collect::<Vec<_>>();
    assert_eq!(files, names);
    click(&mut again, "agent", MouseButton::Left);
    click(&mut again, "line-1", MouseButton::Left);
    assert_eq!(field(handle, cx), "");
    assert!(again.debug_bounds("park-draft").is_none());
    again.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!next.commands.borrow().iter().any(|r| matches!(
        r,
        Request::Send { .. } | Request::Pass { .. } | Request::New { .. }
    )));
    click(&mut again, "agent", MouseButton::Left);
    click(&mut again, "line-0", MouseButton::Left);
    click(&mut again, "park-draft", MouseButton::Left);
    assert_eq!(field(handle, cx), expected);
    assert_eq!(field(main, cx), "independent draft");
    main.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    assert!(next.tx.is_closed());
}

#[gpui::test]
fn a_separate_window_cannot_copy_the_latest_opening_seen_only_by_the_main_window(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let peers = Rc::new(RefCell::new(Vec::new()));
    let calls = Rc::default();
    let model = recording_model(
        theme(),
        temp.path().join("window.json"),
        peers.clone(),
        Rc::clone(&calls),
        cx,
    );
    let main = cx.add_window(|w, cx| Shell::new(model.clone(), w, cx));
    let mut top = VisualTestContext::from_window(main.into(), cx);
    let snapshot = |opening| {
        let mut batch = replies("a");
        for word in &mut batch {
            if let Word::News(News::Rows { revision, rows, .. }) = word {
                *revision = [4, 1];
                rows[0].opening = opening;
            }
        }
        batch
    };
    model.update(cx, |m, cx| m.hear(snapshot(32), cx));
    cx.run_until_parked();
    let (_peer, _other) = child_with(&model, &peers, &mut top, cx, snapshot(31));
    let separate = window(&model, "a", cx);
    separate
        .update(cx, |s, _, cx| {
            s.model.update(cx, |m, cx| {
                m.copy_with_question("a", None, Some("Which file?".into()), cx)
            });
        })
        .unwrap();
    cx.run_until_parked();
    assert!(
        !calls
            .borrow()
            .iter()
            .any(|r| matches!(r, Request::Copy { .. }))
    );
    assert_eq!(field(separate, cx), "/side Which file?");
    main.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
fn closing_between_two_first_receipts_keeps_both_messages_in_order(cx: &mut TestAppContext) {
    for pending in [0, 1] {
        recover(Outcome::Pending(pending), cx);
    }
}

#[gpui::test]
fn reopening_after_first_refusals_preserves_the_intended_agent(cx: &mut TestAppContext) {
    recover(Outcome::BothRefused, cx);
    recover(Outcome::TimedOut, cx);
}

#[gpui::test]
fn only_an_unconfirmed_first_message_returns_after_window_close(cx: &mut TestAppContext) {
    for accepted in [0, 1] {
        recover(Outcome::Accepted(accepted), cx);
    }
}

#[gpui::test]
fn an_empty_thread_lost_on_restart_offers_its_first_messages_only_in_new(cx: &mut TestAppContext) {
    lost(LostCase::PeerClose, cx);
}

enum LostCase {
    PeerClose,
    ChangedAgent,
    PreviousProfile,
    Copy(Option<Result<(), Refusal>>),
}

#[gpui::test]
fn closing_after_switching_agent_keeps_the_first_refusals_for_the_original_agent(
    cx: &mut TestAppContext,
) {
    lost(LostCase::ChangedAgent, cx);
}

#[gpui::test]
fn closing_a_copy_before_its_first_receipt_recovers_only_unconfirmed_messages(
    cx: &mut TestAppContext,
) {
    for outcome in [None, Some(Err(Refusal::NoChat)), Some(Ok(()))] {
        lost(LostCase::Copy(outcome), cx);
    }
}

#[gpui::test]
fn a_previous_window_profile_keeps_unconfirmed_copy_messages_separate_from_queue_edits(
    cx: &mut TestAppContext,
) {
    lost(LostCase::PreviousProfile, cx);
}

fn lost(case: LostCase, cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("window.json");
    let peers = Rc::new(RefCell::new(Vec::new()));
    let model = main_model(theme(), path.clone(), peers.clone(), cx);
    let main = cx.add_window(|w, cx| Shell::new(model.clone(), w, cx));
    let mut top = VisualTestContext::from_window(main.into(), cx);
    let rows = || {
        let mut batch = empty_thread();
        if matches!(case, LostCase::Copy(_) | LostCase::PreviousProfile) {
            for word in &mut batch {
                if let Word::News(News::Rows { rows, .. }) = word {
                    rows[0].copy = true;
                    rows[0].temporary = false;
                }
            }
        }
        batch
    };
    model.update(cx, |m, cx| m.hear(rows(), cx));
    activate(main, cx);
    let (peer, mut other) = child_with(&model, &peers, &mut top, cx, rows());
    let first = send(&peer, &mut other, "cart");
    let expected = match case {
        LostCase::PeerClose => {
            send(&peer, &mut other, "shipping");
            reply(&peer, first, Some(Refusal::NotReceived), cx);
            write(&mut other, "today");
            "cart\n\nshipping\n\ntoday"
        }
        LostCase::ChangedAgent => {
            let second = send(&peer, &mut other, "shipping");
            reply(&peer, first, Some(Refusal::NotReceived), cx);
            reply(&peer, second, Some(Refusal::NotReceived), cx);
            click(&mut other, "agent", MouseButton::Left);
            click(&mut other, "line-1", MouseButton::Left);
            other.simulate_keystrokes(KEYS.close_window);
            cx.run_until_parked();
            "cart\n\nshipping"
        }
        LostCase::Copy(result) => {
            if let Some(result) = result {
                reply(&peer, first, result.err(), cx);
            }
            other.simulate_keystrokes(KEYS.close_window);
            cx.run_until_parked();
            if result == Some(Ok(())) { "" } else { "cart" }
        }
        LostCase::PreviousProfile => {
            other.simulate_keystrokes(KEYS.close_window);
            cx.run_until_parked();
            "cart"
        }
    };
    let gone = || {
        Word::News(News::Rows {
            revision: [0; 2],
            rows: vec![],
            gone: vec!["a".into()],
        })
    };
    if matches!(case, LostCase::PeerClose) {
        peer.tx.try_send(gone()).unwrap();
    }
    model.update(cx, |m, cx| m.hear([gone()], cx));
    cx.run_until_parked();
    assert!(peer.tx.is_closed());
    model.update(cx, |m, _| m.save_now());
    main.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    drop(model);

    if matches!(case, LostCase::PreviousProfile) {
        let mut old: Kept = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let slot = old.window_drafts.values_mut().next().unwrap();
        let to = NextAgent {
            agent: "claude".into(),
            ..Default::default()
        };
        slot.first_drafts = None;
        slot.unconfirmed.push_back((
            to.clone(),
            Draft {
                text: "cart".into(),
                files: vec!["/work/shop/cart.md".into()],
            },
        ));
        slot.recovered = Some((
            to,
            Draft {
                text: "queue".into(),
                ..Default::default()
            },
        ));
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    }

    let calls = Rc::new(RefCell::new(Vec::new()));
    let model = recording_model(theme(), path, peers, calls.clone(), cx);
    let main = cx.add_window(|w, cx| Shell::new(model.clone(), w, cx));
    let mut top = VisualTestContext::from_window(main.into(), cx);
    let mut batch = empty_thread();
    for word in &mut batch {
        if let Word::News(News::Rows { rows, .. }) = word {
            rows[0].original = Some(2);
        }
    }
    model.update(cx, |m, cx| {
        m.hear(batch, cx);
        m.go(Page::Chat("a".into()), cx);
    });
    activate(main, cx);
    assert_eq!(field(main, cx), "");
    assert!(top.debug_bounds("park-draft").is_none());
    model.update(cx, |m, cx| {
        m.desk.kept.agent = "claude".into();
        m.go(Page::New, cx);
    });
    cx.run_until_parked();
    assert_eq!(field(main, cx), "");
    if expected.is_empty() {
        assert!(top.debug_bounds("park-draft").is_none());
    } else {
        click(&mut top, "park-draft", MouseButton::Left);
    }
    assert_eq!(field(main, cx), expected);
    assert_eq!(
        top.debug_bounds("file: cart.md").is_some(),
        expected.contains("cart")
    );
    assert_eq!(
        top.debug_bounds("file: shipping.md").is_some(),
        expected.contains("shipping")
    );
    if matches!(case, LostCase::PreviousProfile) {
        click(&mut top, "park-draft", MouseButton::Left);
        assert!(field(main, cx).is_empty() && top.debug_bounds("file: cart.md").is_none());
        click(&mut top, "park-draft", MouseButton::Left);
        assert_eq!(field(main, cx), "cart");
    }
    click(&mut top, "agent", MouseButton::Left);
    click(&mut top, "line-1", MouseButton::Left);
    assert_eq!(field(main, cx), "");
    assert!(top.debug_bounds("park-draft").is_none());
    assert!(!calls.borrow().iter().any(|r| matches!(
        r,
        Request::New { .. } | Request::Send { .. } | Request::Pass { .. }
    )));
    main.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

/// What a separate window hears after Edit, before it is gone.
#[derive(Clone, Copy, PartialEq)]
enum Heard {
    Reply,
    GoneAndReply,
    GoneAndUnconfirmed,
    Gone,
    ClosedByHand,
}

#[gpui::test]
fn a_queue_edit_survives_the_end_of_its_window_before_the_reply(cx: &mut TestAppContext) {
    for heard in [
        Heard::Reply,
        Heard::GoneAndReply,
        Heard::GoneAndUnconfirmed,
        Heard::Gone,
        Heard::ClosedByHand,
    ] {
        queue_edit(heard, cx);
    }
}

fn queue_edit(heard: Heard, cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("window.json");
    let peers = Rc::new(RefCell::new(Vec::new()));
    let model = main_model(theme(), path.clone(), peers.clone(), cx);
    let main = cx.add_window(|w, cx| Shell::new(model.clone(), w, cx));
    let mut top = VisualTestContext::from_window(main.into(), cx);
    model.update(cx, |m, cx| m.hear(replies("a"), cx));
    cx.run_until_parked();
    let (peer, mut view) = child_with(&model, &peers, &mut top, cx, replies("a"));
    let message = talk::Message {
        id: "q".into(),
        text: "review this".into(),
        files: vec!["/work/shop/tea.md".into()],
        ..Default::default()
    };
    window(&model, "a", cx)
        .update(cx, |s, _, cx| {
            s.model.update(cx, |m, cx| m.unqueue(&message, true, cx))
        })
        .unwrap();
    let to = peer
        .commands
        .borrow()
        .iter()
        .position(|r| matches!(r, Request::EditQueue { .. }))
        .unwrap() as u64
        + 1;
    let gone = || {
        Word::News(News::Rows {
            revision: [0; 2],
            rows: vec![],
            gone: vec!["a".into()],
        })
    };
    let answer = |error| Word::News(News::Reply { to, error });
    // One batch: the list overtakes the reply before the window goes.
    let words = match heard {
        Heard::Reply => vec![answer(None)],
        Heard::GoneAndReply => vec![gone(), answer(None)],
        Heard::GoneAndUnconfirmed => vec![gone(), answer(Some(Refusal::Unconfirmed))],
        Heard::Gone => vec![gone()],
        Heard::ClosedByHand => vec![],
    };
    for word in words {
        peer.tx.try_send(word).unwrap();
    }
    cx.run_until_parked();
    if matches!(heard, Heard::Reply | Heard::ClosedByHand) {
        if heard == Heard::Reply {
            assert_eq!(field(window(&model, "a", cx), cx), "review this");
        }
        view.simulate_keystrokes(KEYS.close_window);
        cx.run_until_parked();
    }
    assert!(peer.tx.is_closed());
    model.update(cx, |m, cx| m.hear([gone()], cx));
    model.update(cx, |m, _| m.save_now());
    let saved = std::fs::read_to_string(&path).unwrap();
    assert_eq!(saved.matches("review this").count(), 1);
    model.update(cx, |m, cx| m.hear(replies("a"), cx));
    activate(main, cx);
    let (_peer, _view) = child_with(&model, &peers, &mut top, cx, replies("a"));
    let handle = window(&model, "a", cx);
    if heard != Heard::Reply {
        // The engine may have refused, so the owner decides about it.
        handle
            .update(cx, |s, _, cx| {
                s.model.update(cx, |m, cx| m.recover_queue_edit(true, cx))
            })
            .unwrap();
        cx.run_until_parked();
    }
    assert_eq!(field(handle, cx), "review this");
    handle
        .update(cx, |s, _, cx| {
            let files = &s.model.read(cx).desk.draft_for("a").unwrap().files;
            assert_eq!(files, &["/work/shop/tea.md"]);
        })
        .unwrap();
    main.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}
