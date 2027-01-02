//! The actual subscriptions of a window with foreground and background conversations.
use super::*;
fn create(observer: &mut rig::View, rig: &Rig, chat: &str) {
    assert_eq!(
        observer.ask(Request::New {
            chat: chat.into(),
            agent: "codex".into(),
            folder: rig.root.join("work").to_string_lossy().into(),
            settings: Settings::default(),
        }),
        None
    );
}

// Wait for everything through a harmless command on the same connection,
// including packets not painted by the window.
fn batch(r: &mut Real) -> Vec<Word> {
    let id = r._client.ask(Request::Seen {
        chat: "site".into(),
    });
    let mut batch = Vec::new();

    loop {
        let word = r.words.recv_timeout(Duration::from_secs(40)).unwrap();
        let finished = matches!(&word, Word::News(News::Reply { to, error: None }) if *to == id);
        batch.push(word);
        if finished {
            return batch;
        }
    }
}

fn received(r: &mut Real) -> Vec<String> {
    let words = batch(r);
    let chats = words
        .iter()
        .filter_map(|word| match word {
            Word::News(News::Chat { chat, .. } | News::Update { chat, .. }) => Some(chat.clone()),
            _ => None,
        })
        .collect();
    r.scene.hear(words);
    chats
}

#[gpui::test]
fn the_first_answer_while_away_is_marked_on_the_resumed_page(cx: &mut TestAppContext) {
    background_answer(cx, "return-marker", "row-c1");
}

#[gpui::test]
fn returning_by_tab_marks_the_background_answer_without_moving_the_draft(cx: &mut TestAppContext) {
    background_answer(cx, "return-tab", "thread-tab-0");
}

fn background_answer(cx: &mut TestAppContext, name: &'static str, via: &'static str) {
    let rig = Rig::new(name, USUAL);
    let mut observer = rig.view();
    observer.begin(&rig, "claude");
    create(&mut observer, &rig, "site");
    let mut r = open(cx, &rig);
    r.post("hold stream");
    r.till("waiting for agent", |_, text| text == "Working");
    assert!(!r.scene.sees("new-messages"));
    r.scene.press("row-site");
    r.till("second chat", |m, _| {
        m.here().is_some_and(|o| o.chat == "site")
    });
    r.scene.frame(240);
    r.scene.write("site draft");
    assert_eq!(r.scene.field(), "site draft");
    assert!(r.scene.sees("thread-tab-1"));
    std::fs::write(rig.root.join("agent/retry-go"), "go").unwrap();
    observer.answered("hold stream");
    assert!(!received(&mut r).iter().any(|id| id == CHAT));
    r.till("background answer finished", |m, _| {
        m.desk.row(CHAT).is_some_and(|row| row.status == Status::Idle)
    });
    assert_eq!(r.current().chat, "site");
    assert_eq!(r.scene.field(), "site draft");
    assert!(r.texts().is_empty());

    r.scene.press(via);
    r.done("claude", "hold stream");
    assert_eq!(r.current().chat, CHAT);
    assert_eq!(r.texts(), ["Working", "Done: hold stream"]);
    assert_eq!(r.scene.field(), "");
    assert!(r.scene.sees("new-messages"));

    r.scene.press("thread-tab-1");
    r.till("back to the draft", |m, _| {
        m.here().is_some_and(|o| o.chat == "site")
    });
    r.scene.frame(240);
    assert_eq!(r.scene.field(), "site draft");
    assert!(r.texts().is_empty());
}

#[gpui::test]
fn one_fresh_watch_after_eviction_and_a_missing_return_page(cx: &mut TestAppContext) {
    let rig = Rig::new("evict-watch", USUAL);
    let mut observer = rig.view();
    observer.begin(&rig, "claude");
    let others = [
        "site", "shop", "cart", "tax", "cash", "order", "books", "checkout",
    ];
    for chat in others {
        create(&mut observer, &rig, chat);
    }
    let mut r = open(cx, &rig);
    r.post("first");
    r.done("claude", "first");
    r.scene.write("keep this");
    let first = r.scene.model(|m| m.here().unwrap().feed.downgrade());
    r.scene.go(Page::Chat("site".into()));
    assert_eq!(received(&mut r), ["site"]);
    r.scene.go(Page::Chat(CHAT.into()));
    // Hold back only the return page, as if its reply were lost in transit.
    let mut words = batch(&mut r);
    let at = words
        .iter()
        .position(|w| matches!(w,Word::News(News::Chat{chat,..}) if chat==CHAT))
        .unwrap();
    let late = words.remove(at);
    r.scene.hear(words);
    r.scene.frame(10_020);
    assert_eq!(r.scene.field(), "keep this");
    assert_eq!(r.texts(), ["Done: first"]);
    observer.send("next", "another", true);
    observer.answered("another");
    r.scene.press("history-read");
    let fresh = batch(&mut r);
    r.scene.hear(fresh);
    r.scene.hear(vec![late]);
    r.done("claude", "another");
    assert_eq!(r.scene.field(), "keep this");

    assert!(first.upgrade().is_some());
    for name in others {
        r.scene.go(Page::Chat(name.into()));
        assert_eq!(received(&mut r), [name]);
    }
    assert!(first.upgrade().is_none());
    observer.send("last", "hidden", true);
    observer.answered("hidden");
    assert!(received(&mut r).is_empty());
    r.scene.go(Page::Chat(CHAT.into()));
    assert_eq!(received(&mut r), [CHAT]);
    r.done("claude", "hidden");
    assert_eq!(r.scene.field(), "keep this");
}

#[gpui::test]
fn a_closed_busy_tab_can_be_found_after_restoring_the_window(cx: &mut TestAppContext) {
    let rig = Rig::new("busy-tab", USUAL);
    let mut observer = rig.view();
    observer.begin(&rig, "codex");
    create(&mut observer, &rig, "site");
    let mut first = open(cx, &rig);
    drop(observer);
    first.post("shop");
    first.done("codex", "shop");
    let session = first.current().session.unwrap();
    first.scene.press("row-site");
    first.till("second chat", |m, _| {
        m.here().is_some_and(|o| o.chat == "site")
    });
    first.scene.frame(240);
    first.scene.press("row-c1");
    first.done("codex", "shop");
    let agent = rig.root.join("agent");
    let hold = agent.join("block-setup");
    std::fs::write(&hold, "turn/start").unwrap();
    first.post("hold stream");
    let pid = rig.pid("blocked-pid");
    first.till("busy before closing", |m, _| {
        m.desk.open().is_some_and(|row| row.status == Status::Working)
    });
    let turn = first.current().turn;
    first.scene.press("close-thread-tab-0");
    first.till("remaining tab", |m, _| {
        m.here().is_some_and(|o| o.chat == "site")
    });
    first.scene.frame(240);
    assert!(first.scene.sees("row-c1"));
    assert!(!first.scene.sees("thread-tab-1"));
    let model = first.scene.shell.read_with(&first.scene.cx, |s, _| s.model.clone());
    first.scene.cx.update(|_, cx| model.update(cx, |m, _| m.save_now()));
    drop(model);
    first.scene.cx.update(|window, _| window.remove_window());
    drop(first);
    cx.run_until_parked();
    assert!(cx.update(|cx| cx.windows().is_empty()));

    // Let the same agent receive this turn while no window is connected.
    let log = agent.join(&session);
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().collect::<Vec<_>>(), ["shop"]);
    std::fs::remove_file(hold).unwrap();
    rig::until("message received without a window", || {
        std::fs::read_to_string(&log).is_ok_and(|s| s.lines().any(|line| line == "hold stream"))
    });

    let mut r = Real::new(cx, &rig, || Ok(()));
    r.scene
        .cx
        .simulate_resize(gpui::size(gpui::px(1180.), gpui::px(780.)));
    r.till("restored tab and busy chat", |m, _| {
        m.here().is_some_and(|o| o.chat == "site")
            && m.desk.row(CHAT).is_some_and(|row| row.status == Status::Working)
    });
    r.scene.frame(240);
    assert!(!r.scene.sees("thread-tab-1"));
    r.scene.press("search");
    r.scene.write(&session);
    r.scene.frame(240);
    r.scene.press("found-0");
    r.till("same turn", |m, text| {
        text == "Working"
            && m.here().is_some_and(|o| o.chat == CHAT && o.head.status == Status::Working)
    });
    r.scene.frame(240);
    assert!(r.scene.sees("thread-tab-1"));
    assert_eq!(rig.agent(), pid);
    assert_eq!(r.current().turn, turn);
    assert_eq!(r.current().session.as_ref(), Some(&session));

    r.scene.press("send");
    r.till("stopped", |m, _| {
        m.here().is_some_and(|o| o.head.status == Status::Idle)
            && m.desk.open().is_some_and(|row| row.status == Status::Idle)
    });
    r.scene.frame(240);
    assert!(r.texts().iter().any(|text| text == "Done: shop"));
    assert!(!r.texts().iter().any(|text| text == "Done: hold stream"));
    r.scene.write("/cl");
    r.scene.press("hint-0");
    assert_eq!(r.scene.field(), "/clear ");
    r.scene.press("send");
    r.till("cleared", |m, last| {
        last.is_empty()
            && m.desk.open().is_some_and(|row| row.session.is_none())
            && m.here().is_some_and(|o| o.head.status == Status::Idle)
    });
    assert!(r.texts().is_empty());
    assert_eq!(r.current().chat, CHAT);
}

#[gpui::test]
fn twelve_streaming_chats_keep_input_and_answers_in_their_own_tabs(cx: &mut TestAppContext) {
    let rig = Rig::new("window-streams", USUAL);
    let mut observer = rig.view();
    observer.begin(&rig, "claude");
    let mut r = open(cx, &rig);
    let others: Vec<_> = (1..12).map(|n| format!("work-{n}")).collect();
    let prompt = |chat: &str| format!("{chat} count 64 every 1");
    let gate = rig.root.join("agent/hold-after-first-count");
    std::fs::write(&gate, "").unwrap();
    for chat in &others {
        assert_eq!(
            observer.ask(Request::New {
                chat: chat.clone(),
                agent: "claude".into(),
                folder: rig.root.join("work").to_string_lossy().into(),
                settings: Settings::default(),
            }),
            None
        );
    }

    // One turn starts in the composer, the other eleven on a separate connection.
    r.post(&prompt(CHAT));
    for chat in &others {
        assert_eq!(
            observer.ask(Request::Send {
                chat: chat.clone(),
                message: Message {
                    id: format!("start-{chat}"),
                    text: prompt(chat),
                    ..Message::default()
                },
                now: false,
            }),
            None
        );
    }
    let all = |m: &Model, status, ended| {
        std::iter::once(CHAT)
            .chain(others.iter().map(String::as_str))
            .all(|id| {
                m.desk.row(id).is_some_and(|row| {
                    row.status == status && row.ended == ended && row.session.is_some()
                })
            })
    };
    r.till("twelve active sessions", |m, _| all(m, Status::Working, Ended::No));
    r.scene.frame(240);
    r.scene.write("first draft");
    assert_eq!(r.scene.field(), "first draft");
    let second = &others[0];
    r.scene.go(Page::Chat(second.clone()));
    r.till("second active tab", |m, _| {
        m.here().is_some_and(|o| o.chat == *second && o.head.status == Status::Working)
    });
    r.scene.frame(240);
    assert_eq!(r.scene.field(), "");
    r.scene.write("second");

    // Each CLI stops after its first number. The second edit therefore
    // cannot race the final reply even when the window drains a whole batch.
    r.till("second tab's first number", |m, last| {
        last.trim() == "1"
            && m.here().is_some_and(|o| o.chat == *second && o.head.status == Status::Working)
    });
    assert_eq!(r.scene.field(), "second");
    r.scene.write(" draft");
    assert_eq!(r.scene.field(), "second draft");
    assert!(r.scene.model(|m| all(m, Status::Working, Ended::No)));
    std::fs::remove_file(gate).unwrap();
    r.done("claude", &prompt(second));
    assert_eq!(r.scene.field(), "second draft");
    r.scene.press("thread-tab-0");
    r.done("claude", &prompt(CHAT));
    r.till("all background answers", |m, _| all(m, Status::Idle, Ended::Done));
    assert_eq!(r.current().chat, CHAT);
    assert_eq!(r.scene.field(), "first draft");
    assert!(!r.texts().contains(&format!("Done: {}", prompt(second))));
    r.scene.press("thread-tab-1");
    r.done("claude", &prompt(second));
    assert_eq!(r.scene.field(), "second draft");
    r.scene.write("!");
    assert_eq!(r.scene.field(), "second draft!");

    // An idle row alone cannot prove that the correct reply reached its chat.
    let numbers = (1..=64).map(|n| n.to_string()).collect::<Vec<_>>().join(" ");
    for chat in std::iter::once(CHAT).chain(others.iter().map(String::as_str)) {
        observer.turn_to(chat);
        let seen = observer.answered_by(&prompt(chat), "claude");
        let done = format!("Done: {}", prompt(chat));
        assert_eq!(seen.texts(), [numbers.as_str(), done.as_str()], "{chat}");
    }
}
