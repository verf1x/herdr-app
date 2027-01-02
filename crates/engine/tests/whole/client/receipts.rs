//! Interrupt the desktop connection independently of the real engine.
//! Another window can then act between a write and its missing reply.
use super::*;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};

struct Window {
    client: Client,
    heard: Heard,
    socket: BufReader<UnixStream>,
}

impl Window {
    fn open(rig: &Rig) -> Self {
        let mut connection = Self::waiting(rig);
        connection.reply(0, None);
        hears(&connection.heard, "connected", |w| {
            (*w == Word::Here).then_some(())
        });
        connection
    }

    fn waiting(rig: &Rig) -> Self {
        let path = rig.socket();
        let held = path.with_extension("held");
        std::fs::rename(&path, &held).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let (client, heard) = client(rig, false);
        let (link, _) = listener.accept().unwrap();
        // New connections go straight to the real engine.
        drop(listener);
        std::fs::rename(&held, &path).unwrap();
        link.set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut connection = Self {
            client,
            heard,
            socket: BufReader::new(link),
        };
        let mut opening = String::new();
        connection.socket.read_line(&mut opening).unwrap();
        let hello = connection.read();
        let call: Call = serde_json::from_value(hello).unwrap();
        assert_eq!(call.request, Request::Hello { version: VERSION });
        assert_eq!(call.id, 0);
        connection
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        self.socket.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn submit(&mut self, request: Request) -> (u64, Value) {
        self.submit_at(request, None)
    }

    fn submit_at(&mut self, request: Request, target: Option<Opening>) -> (u64, Value) {
        let id = self.client.ask_at(request.clone(), target);
        let line = self.read();
        let packet: WindowCall = serde_json::from_value(line.clone()).unwrap();
        assert_eq!(packet.target_opening, target);
        let call: Call = serde_json::from_value(line.clone()).unwrap();
        assert_eq!(call.id, id);
        assert_eq!(call.request, request);
        (id, line)
    }

    fn reply(&mut self, to: u64, error: Option<Refusal>) {
        let data = serde_json::to_string(&News::Reply { to, error }).unwrap();
        writeln!(self.socket.get_mut(), "{data}").unwrap();
    }

    fn disconnect(self, to: u64) -> Option<Refusal> {
        drop(self.socket);
        let answer = reply(&self.heard, to);
        // Flush any later packets on the same connection.
        assert_eq!(
            reply(
                &self.heard,
                self.client.ask(Request::Viewing { chat: None })
            ),
            None
        );
        let heard = self.heard.0.lock().unwrap();
        assert_eq!(
            heard
                .iter()
                .filter(|w| matches!(w, Word::News(News::Reply { to: id, .. }) if *id == to))
                .count(),
            1
        );
        answer
    }
}

fn asking(rig: &Rig) -> View {
    let mut view = rig.view();
    view.begin(rig, "claude");
    view.send("1", "ask", false);
    view.till("question", |s| !s.head.asks.is_empty());
    view
}

#[test]
fn a_refused_creation_cannot_deliver_either_message_to_the_winning_window() {
    let rig = Rig::new("occupied", USUAL);
    let mut origin = rig.view();
    let mut peer = rig.view();
    let mut window = Window::open(&rig);
    let (creating, new) = window.submit(Request::New {
        chat: CHAT.into(),
        folder: rig.root.join("work").to_string_lossy().into(),
        agent: "claude".into(),
        settings: Settings::default(),
    });
    assert_eq!(
        origin.ask(Request::Ahead {
            chat: CHAT.into(),
            folder: rig.root.join("work").to_string_lossy().into(),
            agent: "claude".into(),
            settings: Settings::default(),
        }),
        None
    );
    peer.begin(&rig, "claude");
    let generation = peer.now().revision[0];
    let target = Some(Opening {
        generation,
        opening: 0,
        creating: Some(7001),
    });
    let mut messages = [
        window.submit_at(send("1", "cart"), target),
        window.submit_at(send("2", "shipping"), target),
    ];
    let mut new = new;
    new["id"] = 7001.into();
    origin.raw(new);
    assert_eq!(origin.reply(7001), Some(Refusal::Exists));
    for (to, line) in &mut messages {
        line["id"] = (7000 + *to).into();
        origin.raw(line.clone());
    }
    for (to, _) in messages {
        assert_eq!(origin.reply(7000 + to), Some(Refusal::Over));
    }
    assert_eq!(window.disconnect(creating), Some(Refusal::Exists));
    peer.watch();
    assert!(peer.now().items.is_empty());
}

#[test]
fn desktop_submissions_require_the_current_opening_or_this_connections_creation() {
    let rig = Rig::new("guards", USUAL);
    let mut peer = rig.view();
    let (client, heard) = desktop(&rig);
    let new = Request::New {
        chat: CHAT.into(),
        folder: rig.root.join("work").to_string_lossy().into(),
        agent: "claude".into(),
        settings: Settings::default(),
    };
    let creating = client.ask(new.clone());
    assert_eq!(reply(&heard, creating), None);
    let opened = hears(&heard, "creation proof", |word| match word {
        Word::News(News::Created { to, opening, .. }) if *to == creating => Some(*opening),
        _ => None,
    });
    let preview = Opening {
        opening: 0,
        creating: Some(creating),
        ..opened
    };
    let (other, seen) = desktop(&rig);
    assert_eq!(reply(&seen, other.ask(new)), Some(Refusal::Exists));
    assert_eq!(
        reply(&seen, other.ask_at(send("foreign", "wrong"), Some(preview))),
        Some(Refusal::Over)
    );
    let ask = |request, target| reply(&heard, client.ask_at(request, Some(target)));
    peer.watch();
    assert_eq!(ask(send("1", "shop"), preview), None);
    peer.answered("shop");
    let row = peer.now().row().clone();
    let attempts = || {
        let message = || Message {
            id: "x".into(),
            text: "late".into(),
            ..Default::default()
        };
        [
            send("late", "late"),
            Request::Pass {
                chat: CHAT.into(),
                message: message(),
                next: NextAgent::default(),
            },
            Request::Rewrite {
                chat: CHAT.into(),
                instead: "1".into(),
                message: message(),
            },
            Request::Rename {
                chat: CHAT.into(),
                name: "late question".into(),
            },
            Request::Schedule {
                chat: CHAT.into(),
                message: message(),
                to: Box::new(dispatch::Destination::from(&row)),
                when: dispatch::When::At(0),
            },
            Request::Copy {
                chat: "side".into(),
                of: CHAT.into(),
                before: None,
            },
        ]
    };
    assert_eq!(peer.ask(Request::Close { chat: CHAT.into() }), None);
    for action in attempts() {
        assert_eq!(ask(action, opened), Some(Refusal::NoChat));
    }
    assert!(peer.now().rows.iter().all(|r| r.chat != CHAT));
    assert_eq!(peer.ask(Request::Reopen { chat: CHAT.into() }), None);
    let current = peer.till("reopened", |s| {
        s.rows
            .iter()
            .any(|r| r.chat == CHAT && r.opening != opened.opening)
    });
    let fresh = Opening {
        opening: current.row().opening,
        ..opened
    };
    for stale in [
        preview,
        opened,
        Opening {
            generation: fresh.generation + 1,
            ..fresh
        },
    ] {
        for action in attempts() {
            assert_eq!(ask(action, stale), Some(Refusal::Over));
        }
    }
    let copy = client.ask_at(
        Request::Copy {
            chat: "side".into(),
            of: CHAT.into(),
            before: None,
        },
        Some(fresh),
    );
    assert_eq!(reply(&heard, copy), None);
    let side = hears(&heard, "copy proof", |word| match word {
        Word::News(News::Created { to, opening, .. }) if *to == copy => Some(*opening),
        _ => None,
    });
    assert_ne!(side, fresh);
    let Request::Send { message, now, .. } = send("2", "side") else {
        unreachable!()
    };
    assert_eq!(
        ask(
            Request::Send {
                chat: "side".into(),
                message,
                now
            },
            Opening {
                creating: Some(copy),
                ..preview
            }
        ),
        None
    );
}

#[test]
fn a_confirmed_side_question_cannot_name_or_reach_a_replacement_copy() {
    let rig = Rig::new("side-copy", USUAL);
    let mut peer = rig.view();
    peer.begin(&rig, "claude");
    peer.send("1", "shop", true);
    let row = peer.answered("shop");
    let source = Opening {
        generation: row.revision[0],
        opening: row.row().opening,
        creating: None,
    };
    let (client, heard) = desktop(&rig);
    let creating = client.ask_at(
        Request::Copy {
            chat: "cart".into(),
            of: CHAT.into(),
            before: None,
        },
        Some(source),
    );
    assert_eq!(reply(&heard, creating), None);
    let verified = hears(&heard, "side question", |word| match word {
        Word::News(News::Created { to, opening, .. }) if *to == creating => Some(*opening),
        _ => None,
    });
    // Let the other window replace the copy after the successful Reply,
    // while both actions from the source window are still in transit.
    assert_eq!(
        peer.ask(Request::Close {
            chat: "cart".into()
        }),
        None
    );
    assert_eq!(peer.copy("cart", None), None);
    for target in [
        verified,
        Opening {
            opening: 0,
            creating: Some(creating),
            ..verified
        },
    ] {
        for action in [
            Request::Rename {
                chat: "cart".into(),
                name: "Which file?".into(),
            },
            Request::Send {
                chat: "cart".into(),
                now: false,
                message: Message {
                    id: "2".into(),
                    text: "Which file?".into(),
                    ..Default::default()
                },
            },
        ] {
            assert_eq!(
                reply(&heard, client.ask_at(action, Some(target))),
                Some(Refusal::Over)
            );
        }
    }
    peer.turn_to("cart");
    assert!(peer.now().row().copy);
    assert_ne!(peer.now().row().title, Title::Words("Which file?".into()));
}

#[test]
fn only_the_creator_receives_the_opening_even_when_the_reply_was_lost() {
    let rig = Rig::new("created", USUAL);
    let mut origin = rig.view();
    let (other, seen) = desktop(&rig);
    // Connected late, it would take the socket meant for the window below.
    hears(&seen, "connected", |w| (*w == Word::Here).then_some(()));
    let mut window = Window::open(&rig);
    let heard = window.heard.clone();
    let (to, line) = window.submit(Request::New {
        chat: CHAT.into(),
        folder: rig.root.join("work").to_string_lossy().into(),
        agent: "claude".into(),
        settings: Settings::default(),
    });
    accepted(&mut origin, line);
    let created = origin.till("created", |s| s.rows.iter().any(|r| r.chat == CHAT));
    assert_eq!(window.disconnect(to), None);
    assert_eq!(
        reply(&seen, other.ask(Request::Viewing { chat: None })),
        None
    );
    let proofs = |messages: &Heard| {
        messages
            .0
            .lock()
            .unwrap()
            .iter()
            .filter_map(|word| {
                let Word::News(news) = word else { return None };
                let data = serde_json::to_value(news).unwrap();
                (data["is"] == "created").then_some(data)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        proofs(&heard),
        [serde_json::json!({
            "is": "created", "to": to, "original": created.row().first_opened(),
            "opening": {"generation": created.revision[0], "opening": created.row().opening}
        })]
    );
    assert!(proofs(&seen).is_empty());
}

#[test]
fn a_lost_close_can_only_query_its_own_result() {
    for stop in [false, true] {
        let rig = Rig::new(
            if stop {
                "lost-stop-close"
            } else {
                "lost-close"
            },
            USUAL,
        );
        let mut other = rig.view();
        other.begin(&rig, "claude");
        let mut window = Window::open(&rig);
        let chat = CHAT.to_owned();
        let close = if stop {
            Request::StopAndClose { chat, turn: 0 }
        } else {
            Request::Close { chat }
        };
        let (to, _) = window.submit(close);
        assert_eq!(other.ask(Request::Close { chat: CHAT.into() }), None);
        other.begin(&rig, "codex");
        assert_eq!(window.disconnect(to), Some(Refusal::NotReceived));
        other.watch();
        assert_eq!(other.now().row().agent, "codex");
    }
}

#[test]
fn a_negative_receipt_prevents_a_delayed_conditional_close() {
    let rig = Rig::new("close-reserved", USUAL);
    let mut peer = rig.view();
    peer.begin(&rig, "claude");
    peer.send("1", "shop", true);
    let before = peer.answered("shop");
    let mut window = Window::open(&rig);
    let (to, mut line) = window.submit(before.row().close_request(
        before.revision[0],
        None,
        CloseMode::Close,
    ));
    assert_eq!(window.disconnect(to), Some(Refusal::NotReceived));
    line["id"] = 7001.into();
    peer.raw(line);
    assert_eq!(peer.reply(7001), Some(Refusal::NotReceived));
    peer.watch();
    assert_eq!(peer.now().texts(), ["Done: shop"]);
}

#[test]
fn a_refused_conditional_close_cannot_become_successful_after_disconnect() {
    let mut rig = Rig::new("close-refused", USUAL);
    let mut peer = rig.view();
    peer.begin(&rig, "claude");
    peer.send("1", "shop", true);
    let before = peer.answered("shop");
    let mut window = Window::open(&rig);
    let (to, mut line) = window.submit(before.row().close_request(
        before.revision[0],
        None,
        CloseMode::Close,
    ));
    assert_eq!(peer.ask(Request::Close { chat: CHAT.into() }), None);
    line["id"] = 7001.into();
    peer.raw(line.clone());
    assert_eq!(peer.reply(7001), Some(Refusal::NoChat));
    assert_eq!(peer.ask(Request::Reopen { chat: CHAT.into() }), None);
    rig.crash();
    rig.again();
    assert_eq!(window.disconnect(to), Some(Refusal::NoChat));
    let mut again = rig.view();
    again.raw(line);
    assert_eq!(again.reply(7001), Some(Refusal::NoChat));
    again.watch();
    assert_eq!(again.now().texts(), ["Done: shop"]);
}

#[test]
fn a_close_receipt_can_only_retire_the_watch_it_closed() {
    let rig = Rig::new("close-ticket", USUAL);
    let mut window = Window::open(&rig);
    let watch = || Request::Watch { chat: CHAT.into() };
    let close = || Request::Close { chat: CHAT.into() };
    let flush = |window: &mut Window| {
        let (end, _) = window.submit(Request::Seen { chat: CHAT.into() });
        window.reply(end, None);
        assert_eq!(reply(&window.heard, end), None);
    };
    let send_page = |window: &mut Window, ticket, start| {
        let news = News::Chat {
            chat: CHAT.into(),
            start,
            items: vec![],
            head: Box::new(Head {
                watch: Some(ticket),
                ..Head::default()
            }),
        };
        writeln!(
            window.socket.get_mut(),
            "{}",
            serde_json::to_string(&news).unwrap()
        )
        .unwrap();
    };
    let (a, _) = window.submit(watch());
    window.reply(a, None);
    let (first, _) = window.submit(close());
    send_page(&mut window, a, 11);
    window.reply(first, None);
    send_page(&mut window, a, 12);
    flush(&mut window);
    let (b, _) = window.submit(watch());
    window.reply(b, None);
    let (second, _) = window.submit(close());
    let (c, _) = window.submit(watch());
    window.reply(c, None);
    window.reply(second, None);
    send_page(&mut window, c, 23);
    flush(&mut window);
    let (third, _) = window.submit(close());
    let (stop, _) = window.submit(Request::Unwatch { chat: CHAT.into() });
    window.reply(stop, None);
    window.reply(third, Some(Refusal::StillWorking));
    send_page(&mut window, c, 24);
    flush(&mut window);
    let words = window.heard.0.lock().unwrap();
    let pages: Vec<_> = words
        .iter()
        .filter_map(|word| match word {
            Word::News(News::Chat { start, .. }) => Some(*start),
            _ => None,
        })
        .collect();
    assert_eq!(pages, [11, 23]);
}

#[test]
fn an_accepted_close_does_not_repeat_after_an_undo_and_a_restart() {
    let mut rig = Rig::new("closed-once", USUAL);
    let mut other = rig.view();
    other.begin(&rig, "claude");
    other.send("1", "shop", true);
    other.answered("shop");
    let mut window = Window::open(&rig);
    let (to, line) = window.submit(Request::Close { chat: CHAT.into() });
    accepted(&mut other, line);
    assert_eq!(other.ask(Request::Reopen { chat: CHAT.into() }), None);
    rig.crash();
    rig.again();
    assert_eq!(window.disconnect(to), None);
    let mut reopened = rig.view();
    reopened.watch();
    assert_eq!(reopened.now().texts(), ["Done: shop"]);
}

#[test]
fn a_send_lost_before_it_reached_the_engine_stays_unsent() {
    let rig = Rig::new("not-written", USUAL);
    let mut other = asking(&rig);
    let mut window = Window::open(&rig);
    let (to, _) = window.submit(send("next", "cart"));
    assert_eq!(
        window.disconnect(to),
        Some(Refusal::NotReceived),
        "reconnecting should check, never submit"
    );
    other.watch();
    assert!(other.now().head.queue.is_empty());
    other.answer(Answer::Allow);
    other.answered("ask");
}

fn accepted(view: &mut View, mut request: Value) {
    // Reply numbers are local to the socket.
    request["id"] = 7001.into();
    view.raw(request);
    assert_eq!(view.reply(7001), None);
}

#[test]
fn a_lost_reply_cannot_revive_a_message_removed_in_another_window() {
    let mut rig = Rig::new("gone-send", USUAL);
    let mut other = asking(&rig);
    let mut window = Window::open(&rig);
    let (to, line) = window.submit(send("next", "cart"));
    accepted(&mut other, line);
    other.till("waiting for the question", |s| s.head.queue.len() == 1);
    assert_eq!(
        other.ask(Request::Unqueue {
            chat: CHAT.into(),
            message: "next".into()
        }),
        None
    );
    other.till("taken out", |s| s.head.queue.is_empty());
    rig.crash();
    rig.again();
    assert_eq!(window.disconnect(to), None);
    let mut checked = rig.view();
    checked.watch();
    assert!(
        checked.now().head.queue.is_empty(),
        "a second send revived the message"
    );
    checked.answer(Answer::Allow);
    checked.answered("ask");
}

#[test]
fn the_answer_from_a_second_window_is_not_a_receipt_for_the_first() {
    let rig = Rig::new("gone-answer", USUAL);
    let mut other = asking(&rig);
    let ask = other.now().head.asks[0].id.clone();
    let mut window = Window::open(&rig);
    let (to, _) = window.submit(Request::Answer {
        chat: CHAT.into(),
        ask,
        answer: Answer::Deny("wait for the tests".into()),
    });
    // The engine got only the second window's action.
    other.answer(Answer::Allow);
    other.answered("ask");
    assert_eq!(
        window.disconnect(to),
        Some(Refusal::NotReceived),
        "the wrong answer was acknowledged"
    );
    assert!(other.now().head.queue.is_empty());
}

#[test]
fn a_delayed_allow_cannot_approve_an_identical_question_on_the_next_turn() {
    let rig = Rig::new("late-allow", USUAL);
    let mut other = rig.view();
    other.begin(&rig, "claude");
    other.send("1", "ask shared-rpc", false);
    let first = other.till("question", |s| s.head.asks.len() == 1);
    let mut window = Window::open(&rig);
    let (to, mut line) = window.submit(Request::Answer {
        chat: CHAT.into(),
        ask: first.head.asks[0].id.clone(),
        answer: Answer::Allow,
    });
    other.answer(Answer::Deny("keep this file".into()));
    other.answered("ask shared-rpc");
    other.send("2", "ask shared-rpc", false);
    let second = other.till("identical permission", |s| s.head.asks.len() == 1);
    assert_eq!(first.head.asks[0].what, second.head.asks[0].what);
    // This is the original unprocessed packet, not a query about a past result.
    line["id"] = 7001.into();
    other.raw(line);
    assert_eq!(other.reply(7001), Some(Refusal::Answered));
    assert_eq!(window.disconnect(to), Some(Refusal::Answered));
    assert_ne!(first.head.asks[0].id, second.head.asks[0].id);
    other.answer(Answer::Deny("leave it alone".into()));
    let done = other.answered("ask shared-rpc");
    assert!(!done.texts().contains(&"Answer: yes"));
}

#[test]
fn a_negative_receipt_prevents_a_delayed_write_even_after_restart() {
    let mut rig = Rig::new("late", USUAL);
    let _first = asking(&rig);
    let mut window = Window::open(&rig);
    let (to, mut line) = window.submit(send("next", "cart"));
    assert_eq!(window.disconnect(to), Some(Refusal::NotReceived));
    rig.crash();
    rig.again();
    let mut other = rig.view();
    other.watch();
    line["id"] = 7001.into();
    other.raw(line);
    assert_eq!(other.reply(7001), Some(Refusal::NotReceived));
    other.watch();
    assert!(other.now().head.queue.is_empty());
    other.answer(Answer::Allow);
    other.answered("ask");
}

#[test]
fn each_composer_action_keeps_its_own_result_across_disconnect() {
    let rig = Rig::new("compose", USUAL);
    let mut origin = rig.view();
    let mut window = Window::open(&rig);
    let chat = || CHAT.to_owned();
    let message = || Message {
        id: "msg".into(),
        text: "/compact".into(),
        ..Default::default()
    };
    let to = || Box::new(dispatch::Destination::from(&Row::default()));
    let mut checks = vec![];
    let mut marks = std::collections::BTreeSet::new();
    for request in [
        Request::New {
            chat: chat(),
            agent: "claude".into(),
            folder: rig.root.join("work").to_string_lossy().into(),
            settings: Settings::default(),
        },
        Request::Rename {
            chat: chat(),
            name: "shop".into(),
        },
        Request::Copy {
            chat: "side".into(),
            of: chat(),
            before: None,
        },
        Request::Send {
            chat: chat(),
            message: message(),
            now: true,
        },
        Request::Rewrite {
            chat: chat(),
            instead: "missing".into(),
            message: message(),
        },
        Request::Pass {
            chat: "absent".into(),
            message: message(),
            next: NextAgent::default(),
        },
        Request::Schedule {
            chat: chat(),
            message: message(),
            to: to(),
            when: dispatch::When::At(0),
        },
        Request::SendEarly {
            chat: chat(),
            message: "missing".into(),
        },
        Request::JoinQueue {
            chat: chat(),
            turn: 0,
            expected: vec![],
            ticket: "q".into(),
            to: to(),
        },
        Request::EditQueue {
            chat: chat(),
            agent: "claude".into(),
            message: "missing".into(),
            ticket: "edit".into(),
        },
        Request::Unqueue {
            chat: chat(),
            message: "missing".into(),
        },
        Request::Reorder {
            chat: chat(),
            message: "missing".into(),
            place: 0,
        },
        Request::Deliver {
            chat: chat(),
            message: "missing".into(),
            turn: 0,
            target: None,
        },
        Request::Clear {
            chat: chat(),
            turn: 77,
            session: None,
            ticket: "clear".into(),
        },
    ] {
        let (id, mut line) = window.submit(request);
        let sent: WindowCall = serde_json::from_value(line.clone()).unwrap();
        assert!(marks.insert(sent.mark.expect("each submission must have a mark")));
        let packet = 8000 + id;
        line["id"] = packet.into();
        origin.raw(line);
        checks.push((id, origin.reply(packet)));
    }
    drop(window.socket);
    for (id, expected) in checks {
        assert_eq!(reply(&window.heard, id), expected, "submission {id}");
    }
}

#[test]
fn a_silent_peer_is_asked_again_and_a_late_refusal_still_wins() {
    let rig = Rig::new("probe", USUAL);
    let mut window = Window::open(&rig);
    let (to, original) = window.submit(send("next", "private words"));
    let mark: Operation = serde_json::from_value(original["mark"].clone()).unwrap();
    let mut probe = || {
        let line = window.read();
        assert_eq!(line.as_object().unwrap().len(), 3);
        let call: Call = serde_json::from_value(line).unwrap();
        assert_ne!(call.id, to);
        assert_eq!(call.request, Request::Receipt { of: mark });
        call.id
    };
    let lost = probe();
    let next = probe();
    assert_ne!(lost, next);
    window.reply(to, Some(Refusal::PendingWork));
    window.reply(next, Some(Refusal::NotReceived));
    window.reply(lost, None);
    assert_eq!(reply(&window.heard, to), Some(Refusal::PendingWork));
    let (flush, _) = window.submit(Request::Viewing { chat: None });
    window.reply(flush, None);
    assert_eq!(reply(&window.heard, flush), None);
    assert_eq!(
        window
            .heard
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|w| matches!(w,Word::News(News::Reply { to:id,.. }) if *id != flush))
            .count(),
        1
    );
}

#[test]
fn a_second_probe_does_not_invalidate_the_first_probes_refusal() {
    let rig = Rig::new("late-probe", USUAL);
    let mut window = Window::open(&rig);
    let (to, _) = window.submit(send("next", "cart"));
    let first: Call = serde_json::from_value(window.read()).unwrap();
    let second: Call = serde_json::from_value(window.read()).unwrap();
    assert_eq!(first.request, second.request);
    assert_ne!(first.id, second.id);
    window.reply(first.id, Some(Refusal::InUse));
    window.reply(second.id, None);
    assert_eq!(reply(&window.heard, to), Some(Refusal::InUse));
}

#[test]
fn a_watch_waiting_for_hello_keeps_its_number_when_automatically_resumed() {
    let rig = Rig::new("waiting-watch", USUAL);
    let mut other = rig.view();
    other.begin(&rig, "claude");
    let mut window = Window::waiting(&rig);
    let request = Request::Watch { chat: CHAT.into() };
    let id = window.client.ask(request.clone());
    window.reply(0, None);
    let watch: Call = serde_json::from_value(window.read()).unwrap();
    assert_eq!(watch.request, request);
    assert_eq!(watch.id, id);
    // Drop the link before the page. A different socket must echo the
    // same watch even though the window never saw an acknowledgement.
    drop(window.socket);
    let actual = hears(&window.heard, "resumed page", |w| match w {
        Word::News(News::Chat { chat, head, .. }) if chat == CHAT => Some(head.watch),
        _ => None,
    });
    assert_eq!(actual, Some(id));
    window.heard.0.lock().unwrap().clear();
    for chat in [None, Some(CHAT.into())] {
        assert_eq!(
            reply(&window.heard, window.client.ask(Request::Viewing { chat })),
            None
        );
    }
    let active = hears(&window.heard, "return to cached page", |w| match w {
        Word::News(News::Chat { chat, head, .. }) if chat == CHAT => Some(head.watch),
        _ => None,
    });
    assert_eq!(active, Some(id));
}

#[test]
fn an_unwritten_send_waits_for_a_compatible_greeting() {
    let rig = Rig::new("early", USUAL);
    let mut other = asking(&rig);
    let mut window = Window::waiting(&rig);
    let to = window.client.ask(send("next", "cart"));
    window
        .socket
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(250)))
        .unwrap();
    // An incompatible engine must not even see the words.
    let mut line = String::new();
    let result = window.socket.read_line(&mut line);
    assert!(
        matches!(result, Err(ref e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)),
        "{line}"
    );
    window.reply(0, Some(Refusal::Version));
    let leave: Call = serde_json::from_value(window.read()).unwrap();
    assert_eq!(leave.request, Request::Leave);
    assert_eq!(window.disconnect(to), None);
    other.till("once", |s| {
        s.head.queue.len() == 1 && s.head.queue[0].text == "cart"
    });
    other.answer(Answer::Allow);
    other.answered("cart");
}

/// Replace just one connection to a surviving host and hold back its
/// output. The real host is ready again for the following recovery.
fn delayed_host(rig: &mut Rig) -> (BufReader<UnixStream>, u64) {
    use std::os::unix::fs::FileTypeExt;
    rig.crash();
    let folder = rig.home().host("abcd1234").unwrap();
    let path = std::fs::read_dir(folder.parent().unwrap())
        .unwrap()
        .flatten()
        .find(|f| f.file_type().unwrap().is_socket() && f.file_name() != "engine")
        .expect("surviving host")
        .path();
    let held = path.with_extension("held");
    std::fs::rename(&path, &held).unwrap();
    let listener = UnixListener::bind(&path).unwrap();
    rig.again();
    listener.set_nonblocking(true).unwrap();
    let mut link = None;
    until("host reconnect", || {
        link = listener.accept().ok();
        link.is_some()
    });
    let (link, _) = link.unwrap();
    drop(listener);
    std::fs::rename(&held, &path).unwrap();
    link.set_nonblocking(false).unwrap();
    link.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut socket = BufReader::new(link);
    let mut after = String::new();
    socket.read_line(&mut after).unwrap();
    let seen = after
        .trim()
        .strip_prefix("after ")
        .unwrap()
        .parse()
        .unwrap();
    (socket, seen)
}

#[test]
fn surviving_questions_from_an_old_journal_receive_a_durable_id() {
    let mut rig = Rig::new("old-approval", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "ask shared-rpc", false);
    let first = view.till("question", |s| s.head.asks.len() == 1);
    rig.reopen_without(&["run"], "questions");
    let mut view = rig.view();
    view.watch();
    let ask = view.now().head.asks[0].clone();
    assert_eq!(ask.what, first.head.asks[0].what);
    assert_ne!(ask.id, first.head.asks[0].id);
    assert_eq!(
        view.ask(Request::Answer {
            chat: CHAT.into(),
            ask: "approval".into(),
            answer: Answer::Allow,
        }),
        Some(Refusal::Answered)
    );
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    assert_eq!(view.now().head.asks, [ask]);
    view.answer(Answer::Deny(String::new()));
    assert!(
        !view
            .answered("ask shared-rpc")
            .texts()
            .contains(&"Answer: yes")
    );
}

#[test]
fn revoking_and_issuing_an_identical_permission_in_one_turn_invalidates_a_delayed_click() {
    let mut rig = Rig::new("revoked-allow", USUAL);
    let mut first = rig.view();
    first.begin(&rig, "claude");
    first.send("1", "ask shared-rpc", false);
    let seen = first.till("question", |s| s.head.asks.len() == 1);
    let old = &seen.head.asks[0];
    let (mut socket, after) = delayed_host(&mut rig);
    let mut window = Window::open(&rig);
    let (to, mut line) = window.submit(Request::Answer {
        chat: CHAT.into(),
        ask: old.id.clone(),
        answer: Answer::Allow,
    });
    let cancel = serde_json::json!({"type":"control_cancel_request","request_id":"approval"});
    let next = serde_json::json!({"type":"control_request","request_id":"approval",
        "request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"rm x"}}});
    writeln!(
        socket.get_mut(),
        "{} 1 < {cancel}\n{} 2 < {next}\nnow",
        after + 1,
        after + 2
    )
    .unwrap();
    let mut other = rig.view();
    other.watch();
    let reissued = other.till("reissued permission", |s| {
        s.head.asks.len() == 1 && s.head.asks[0].id != old.id
    });
    assert_eq!(old.what, reissued.head.asks[0].what);
    line["id"] = 7001.into();
    other.raw(line);
    assert_eq!(other.reply(7001), Some(Refusal::Answered));
    assert_eq!(window.disconnect(to), Some(Refusal::Answered));
    other.answer(Answer::Deny(String::new()));
}

#[test]
fn withdrawing_and_reissuing_the_same_form_in_a_turn_rejects_delayed_file_answers() {
    use std::collections::BTreeMap;
    use talk::answer_files::{Target, WithFiles};
    let mut rig = Rig::new("late-file", USUAL);
    let path = rig.root.join("tea.txt");
    std::fs::write(&path, "selected").unwrap();
    let mut first = rig.view();
    first.begin(&rig, "claude");
    first.send("1", "question shared-rpc", false);
    let seen = first.till("question", |s| {
        s.head.asks.len() == 1 && s.row().status == Status::Blocked
    });
    let form = &seen.head.asks[0];
    let reply = WithFiles {
        expected: Target::new(seen.row(), form).unwrap(),
        answers: BTreeMap::from([("0".into(), vec![])]),
        files: BTreeMap::from([("0".into(), vec![::client::place::wire(&path)])]),
    };
    let (mut socket, after) = delayed_host(&mut rig);
    let mut window = Window::open(&rig);
    let (to, mut line) = window.submit(Request::AnswerFiles {
        chat: CHAT.into(),
        reply: Box::new(reply),
    });
    let cancel = serde_json::json!({"type":"control_cancel_request","request_id":"approval"});
    let next = serde_json::json!({"type":"control_request","request_id":"approval",
        "request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[
            {"question":"Which colour?", "header":"Colour", "options":[
                {"label":"red","description":""},{"label":"blue","description":""}]}]}}});
    let sibling = serde_json::json!({"type":"control_request","request_id":"sibling",
        "request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"}}});
    writeln!(socket.get_mut(), "{} 1 < {sibling}\nnow", after + 1).unwrap();
    let mut current = rig.view();
    current.watch();
    let both = current.till("two questions", |s| s.head.asks.len() == 2);
    assert_eq!(&both.head.asks[0], form);
    let sibling = &both.head.asks[1];
    writeln!(
        socket.get_mut(),
        "{} 2 < {cancel}\n{} 3 < {next}",
        after + 2,
        after + 3
    )
    .unwrap();
    let reissued = current.till("identical form and sibling", |s| {
        s.head.asks.len() == 2 && s.head.asks.first() == Some(sibling)
    });
    assert_eq!(form.what, reissued.head.asks[1].what);
    assert_ne!(form.id, reissued.head.asks[1].id);
    line["id"] = 7001.into();
    current.raw(line);
    assert_eq!(current.reply(7001), Some(Refusal::Answered));
    assert_eq!(window.disconnect(to), Some(Refusal::Answered));
    assert_eq!(
        current.ask(Request::Answer {
            chat: CHAT.into(),
            ask: form.id.clone(),
            answer: Answer::Chosen(BTreeMap::default()),
        }),
        Some(Refusal::Answered)
    );
    assert_eq!(
        current.ask(Request::Answer {
            chat: CHAT.into(),
            ask: sibling.id.clone(),
            answer: Answer::Deny(String::new()),
        }),
        None
    );
    assert_eq!(
        current.ask(Request::Answer {
            chat: CHAT.into(),
            ask: reissued.head.asks[1].id.clone(),
            answer: Answer::Chosen(BTreeMap::from([("0".into(), vec!["green".into()])])),
        }),
        None
    );
}

#[test]
fn the_first_choice_wins_even_before_the_host_echoes_it() {
    let mut rig = Rig::new("held-answer", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("1", "ask", false);
    let initial = view.till("question", |s| !s.head.asks.is_empty());
    let ask = initial.head.asks[0].id.clone();
    let (mut socket, _) = delayed_host(&mut rig);
    writeln!(socket.get_mut(), "now").unwrap();
    let mut first = rig.view();
    first.watch();
    let mut second = rig.view();
    second.watch();
    first.answer(Answer::Deny("wait for the tests".into()));
    for answer in [Answer::Allow, Answer::Deny("wait for the tests".into())] {
        assert_eq!(
            second.ask(Request::Answer {
                chat: CHAT.into(),
                ask: ask.clone(),
                answer
            }),
            Some(Refusal::Answered)
        );
    }
    second.watch();
    let seen = second.now();
    assert_eq!(seen.head.queue.len(), 1);
    assert_eq!(seen.head.queue[0].text, "wait for the tests");
}

#[test]
fn an_accepted_answer_reaches_just_the_surviving_host_after_a_crash() {
    let mut rig = Rig::new("recover-answer", USUAL);
    let mut first = rig.view();
    first.begin(&rig, "claude");
    first.send("1", "ask shared-rpc", false);
    let initial = first.till("question", |s| !s.head.asks.is_empty());
    let ask = initial.head.asks[0].id.clone();
    let (mut socket, _) = delayed_host(&mut rig);
    writeln!(socket.get_mut(), "now").unwrap();
    let mut window = Window::open(&rig);
    let (to, line) = window.submit(Request::Answer {
        chat: CHAT.into(),
        ask: ask.clone(),
        answer: Answer::Allow,
    });
    let mut other = rig.view();
    accepted(&mut other, line);
    // The engine committed its reply, but its write never crossed to the host.
    rig.crash();
    drop(socket);
    rig.again();
    assert_eq!(window.disconnect(to), None);
    let mut check = rig.view();
    check.watch();
    let answered = check.answered("ask shared-rpc");
    assert_eq!(
        answered
            .texts()
            .iter()
            .filter(|s| **s == "Answer: yes")
            .count(),
        1
    );
    check.send("2", "ask shared-rpc", false);
    check.till("another approval", |s| {
        s.head.asks.iter().any(|a| a.id != ask)
    });
    check.answer(Answer::Deny("wait for the tests".into()));
    check.till("different answer", |s| {
        s.head.status == Status::Idle && s.texts().iter().any(|t| t.contains("wait for the tests"))
    });
}

#[test]
fn the_same_rpc_number_on_a_new_question_does_not_inherit_the_choice() {
    let mut rig = Rig::new("new-question", USUAL);
    let mut first = rig.view();
    first.begin(&rig, "claude");
    first.send("1", "ask shared-rpc", false);
    let initial = first.till("question", |s| !s.head.asks.is_empty());
    let ask = initial.head.asks[0].clone();
    assert_ne!(ask.id, "approval");
    let (mut socket, _) = delayed_host(&mut rig);
    writeln!(socket.get_mut(), "now").unwrap();
    let mut other = rig.view();
    other.watch();
    other.answer(Answer::Allow);
    let (mut live, after) = delayed_host(&mut rig);
    let revoked = serde_json::json!({"type":"control_cancel_request","request_id":"approval"});
    let next = serde_json::json!({"type":"control_request","request_id":"approval",
        "request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"another task"}}});
    writeln!(
        live.get_mut(),
        "{} 1 < {revoked}\n{} 2 < {next}\nnow",
        after + 1,
        after + 2
    )
    .unwrap();
    let mut check = rig.view();
    check.watch();
    check.till("changed approval", |s| {
        s.head
            .asks
            .iter()
            .any(|a| a.id != ask.id && a.what != ask.what)
    });
    check.answer(Answer::Deny("wait for the tests".into()));
    let mut line = String::new();
    loop {
        line.clear();
        assert_ne!(live.read_line(&mut line).unwrap(), 0);
        if line.starts_with("write ") {
            assert!(line.contains("wait for the tests"), "{line}");
            break;
        }
    }
}

#[test]
fn only_a_compatible_desktop_can_commit_a_fresh_mark() {
    let rig = Rig::new("fresh-mark", USUAL);
    let mut other = asking(&rig);
    let mut window = Window::open(&rig);
    let (to, mut line) = window.submit(send("next", "cart"));
    let mut raw = View::connection(&rig.socket());
    line["id"] = 7001.into();
    raw.raw(line.clone());
    assert_eq!(raw.reply(7001), Some(Refusal::Unknown));
    assert_eq!(raw.ask(Request::Hello { version: VERSION }), None);
    let mut expired = line.clone();
    expired["mark"]["issued"] = 0.into();
    expired["id"] = 7002.into();
    raw.raw(expired);
    assert_eq!(raw.reply(7002), Some(Refusal::Unconfirmed));
    assert_eq!(
        raw.ask(Request::Hello {
            version: VERSION - 1
        }),
        Some(Refusal::Version)
    );
    line["id"] = 7003.into();
    raw.raw(line);
    assert_eq!(raw.reply(7003), Some(Refusal::Unknown));
    assert_eq!(window.disconnect(to), Some(Refusal::NotReceived));
    other.watch();
    assert!(other.now().head.queue.is_empty());
    other.answer(Answer::Allow);
    other.answered("ask");
}

#[test]
fn a_file_answer_acknowledged_by_the_host_survives_a_lost_reply() {
    use std::collections::BTreeMap;
    use talk::answer_files::{Target, WithFiles};
    let mut rig = Rig::new("written-file", USUAL);
    let path = rig.root.join("tea.txt");
    std::fs::write(&path, "selected").unwrap();
    let mut other = rig.view();
    other.begin(&rig, "claude");
    other.send("1", "question", true);
    let seen = other.till("question", |s| {
        s.head.status == Status::Blocked && s.row().status == Status::Blocked
    });
    let reply = WithFiles {
        expected: Target::new(seen.row(), &seen.head.asks[0]).unwrap(),
        answers: BTreeMap::from([("0".into(), vec![])]),
        files: BTreeMap::from([("0".into(), vec![::client::place::wire(&path)])]),
    };
    let mut window = Window::open(&rig);
    let (to, line) = window.submit(Request::AnswerFiles {
        chat: CHAT.into(),
        reply: Box::new(reply),
    });
    accepted(&mut other, line);
    rig.crash();
    rig.again();
    assert_eq!(window.disconnect(to), None);
    let mut check = rig.view();
    check.watch();
    let answer = check.answered("question");
    assert!(answer.texts().iter().any(|text| text.contains("tea.txt")));
}

#[test]
fn an_unconfirmed_file_answer_requires_a_new_selection_after_a_crash() {
    use std::collections::BTreeMap;
    use talk::answer_files::{Target, WithFiles};
    let mut rig = Rig::new("held-file", USUAL);
    let path = rig.root.join("tea.txt");
    std::fs::write(&path, "selected").unwrap();
    let mut first = rig.view();
    first.begin(&rig, "claude");
    first.send("1", "question", true);
    let seen = first.till("question", |s| {
        s.head.status == Status::Blocked && s.row().status == Status::Blocked
    });
    let reply = WithFiles {
        expected: Target::new(seen.row(), &seen.head.asks[0]).unwrap(),
        answers: BTreeMap::from([("0".into(), vec![])]),
        files: BTreeMap::from([("0".into(), vec![::client::place::wire(&path)])]),
    };
    let (mut socket, _) = delayed_host(&mut rig);
    writeln!(socket.get_mut(), "now").unwrap();
    let mut window = Window::open(&rig);
    let mut other = rig.view();
    other.watch();
    let (to, mut line) = window.submit(Request::AnswerFiles {
        chat: CHAT.into(),
        reply: Box::new(reply),
    });
    line["id"] = 7001.into();
    other.raw(line);
    let mut write = String::new();
    while !write.starts_with("write ") {
        write.clear();
        assert_ne!(socket.read_line(&mut write).unwrap(), 0);
    }
    // The host received the line but never numbered or echoed it.
    assert_eq!(other.ask(Request::Viewing { chat: None }), None);
    assert!(!other.replied(7001), "premature acknowledgement");
    rig.crash();
    drop(socket);
    std::fs::write(&path, "a different file").unwrap();
    rig.again();
    assert_eq!(window.disconnect(to), Some(Refusal::Unconfirmed));
    let mut check = rig.view();
    check.watch();
    check.till("still asking", |s| s.head.asks == seen.head.asks);
    check.answer(Answer::Chosen(BTreeMap::from([(
        "0".into(),
        vec!["green".into()],
    )])));
    let answer = check.answered("question");
    assert!(!answer.texts().iter().any(|text| text.contains("tea.txt")));
}

#[test]
fn old_pages_cannot_move_a_new_watch_or_return_after_unwatch() {
    fn page(window: &mut Window, watch: Option<u64>, start: usize) {
        let news = News::Chat {
            chat: CHAT.into(),
            start,
            items: vec![],
            head: Box::new(Head {
                watch,
                ..Head::default()
            }),
        };
        writeln!(
            window.socket.get_mut(),
            "{}",
            serde_json::to_string(&news).unwrap()
        )
        .unwrap();
    }
    let rig = Rig::new("retired-watch", USUAL);
    let mut window = Window::open(&rig);
    let (old, _) = window.submit(Request::Watch { chat: CHAT.into() });
    let (current, _) = window.submit(Request::WatchFrom {
        chat: CHAT.into(),
        start: 20,
    });
    assert_ne!(current, old);
    page(&mut window, Some(current), 18);
    // A replacement snapshot from tell_whole is valid while subscribed.
    page(&mut window, None, 16);
    page(&mut window, Some(old), 5);
    window.reply(current, None);
    assert_eq!(reply(&window.heard, current), None);

    for chat in [None, Some(CHAT.to_owned())] {
        let paused = chat.is_none();
        let id = window.client.ask(Request::Viewing { chat });
        let subscription: Call = serde_json::from_value(window.read()).unwrap();
        if paused {
            assert_eq!(subscription.request, Request::Unwatch { chat: CHAT.into() });
        } else {
            assert_eq!(subscription.id, current);
            assert_eq!(
                subscription.request,
                Request::WatchFrom {
                    chat: CHAT.into(),
                    start: 16
                }
            );
        }
        let viewing: Call = serde_json::from_value(window.read()).unwrap();
        assert_eq!(viewing.id, id);
        window.reply(id, None);
        assert_eq!(reply(&window.heard, id), None);
    }
    let (stop, _) = window.submit(Request::Unwatch { chat: CHAT.into() });
    page(&mut window, Some(current), 1);
    page(&mut window, None, 2);
    window.reply(stop, None);
    assert_eq!(reply(&window.heard, stop), None);
    let words = window.heard.0.lock().unwrap();
    let starts: Vec<_> = words
        .iter()
        .filter_map(|word| match word {
            Word::News(News::Chat { start, .. }) => Some(*start),
            _ => None,
        })
        .collect();
    assert_eq!(starts, [18, 16]);
}

#[test]
fn two_windows_share_the_queue_and_only_one_permission_answer() {
    let rig = Rig::new("shared-queue", USUAL);
    let trace = rig.root.join("agent/received-answers");
    std::fs::write(&trace, "").unwrap();
    let mut first = asking(&rig);
    let mut second = rig.view();
    second.watch();
    let ask = first.now().head.asks[0].id.clone();
    second.send("2", "follow up", false);
    for view in [&first, &second] {
        let waiting = view.till("shared queue", |s| s.head.queue.len() == 1);
        assert_eq!(waiting.head.queue[0].text, "follow up");
        assert_eq!(waiting.head.asks[0].id, ask);
    }
    let start = std::sync::Barrier::new(2);
    let (allow, deny) = std::thread::scope(|scope| {
        let allow = scope.spawn(|| {
            start.wait();
            first.ask(Request::Answer {
                chat: CHAT.into(),
                ask: ask.clone(),
                answer: Answer::Allow,
            })
        });
        start.wait();
        let deny = second.ask(Request::Answer {
            chat: CHAT.into(),
            ask: ask.clone(),
            answer: Answer::Deny("declined".into()),
        });
        (allow.join().unwrap(), deny)
    });
    let delivered = match (allow, deny) {
        (None, Some(Refusal::Answered)) => "yes",
        (Some(Refusal::Answered), None) => "no: declined",
        receipts => panic!("expected exactly one accepted answer, got {receipts:?}"),
    };
    let answer = format!("Answer: {delivered}");
    for view in [&first, &second] {
        let done = view.answered("follow up");
        assert!(done.head.asks.is_empty());
        assert!(done.head.queue.is_empty());
        assert_eq!(done.texts(), [answer.as_str(), "Done: ask", "Done: follow up"]);
    }
    let received = std::fs::read_to_string(trace).unwrap();
    assert_eq!(received.lines().collect::<Vec<_>>(), [delivered]);
}
