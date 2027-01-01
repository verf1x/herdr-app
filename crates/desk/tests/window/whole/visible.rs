//! The actual subscriptions of a window with two conversations.
use super::*;
use gpui::{px, size};

fn has(feed: &Entity<feed::Feed>, scene: &Scene, text: &str) -> bool {
    feed.read_with(&scene.cx, |f, _| {
        let rows = f.rows();
        (rows.start()..rows.end()).any(|p| rows.words(p).is_some_and(|w| w.all() == text))
    })
}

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

fn two_columns(cx: &mut TestAppContext, rig: &Rig) -> (Real, rig::View, Entity<feed::Feed>) {
    let mut observer = rig.view();
    observer.begin(rig, "claude");
    create(&mut observer, rig, "site");
    let mut r = open(cx, rig);
    r.scene.cx.simulate_resize(size(px(1350.), px(830.)));
    r.post("hold stream");
    r.till("stream in the first chat", |_, text| text == "Working");
    let left = r.scene.model(|m| m.here().unwrap().feed.clone());
    r.scene.write("first draft");
    r.scene.press_right("row-site");
    r.scene.frame(230);
    r.scene.press("open-beside");
    r.till("second chat", |m, _| {
        m.here().is_some_and(|o| o.chat == "site")
    });
    r.scene.frame(230);
    assert!(r.scene.sees("pane-c1") && r.scene.sees("pane-site"));
    std::fs::write(rig.root.join("agent/retry-go"), "go").unwrap();
    observer.answered("hold stream");
    r.post("shop");
    r.done("codex", "shop");
    r.scene.write("second draft");
    (r, observer, left)
}

#[gpui::test]
fn both_columns_receive_the_answer_without_moving_the_field(cx: &mut TestAppContext) {
    let rig = Rig::new("both-columns", USUAL);
    let (mut r, _observer, left) = two_columns(cx, &rig);
    assert!(has(&left, &r.scene, "Done: hold stream"));
    r.scene.keys("f6");
    assert_eq!(r.scene.field(), "first draft");
    r.scene.keys("f6");
    assert_eq!(r.scene.field(), "second draft");
}

#[gpui::test]
fn a_hidden_column_receives_one_snapshot_when_it_returns(cx: &mut TestAppContext) {
    let rig = Rig::new("hidden-column", USUAL);
    let (mut r, mut observer, left) = two_columns(cx, &rig);
    r.scene.cx.simulate_resize(size(px(560.), px(420.)));
    r.scene.frame(230);
    assert!(!r.scene.sees("other-thread"));
    received(&mut r);
    observer.send("next", "hidden", true);
    observer.answered("hidden");
    assert!(!received(&mut r).iter().any(|id| id == CHAT));
    assert!(!has(&left, &r.scene, "Done: hidden"));
    r.scene.cx.simulate_resize(size(px(1350.), px(830.)));
    r.scene.frame(230);
    assert_eq!(received(&mut r), [CHAT]);
    assert!(has(&left, &r.scene, "Done: hidden"));
    assert_eq!(r.scene.field(), "second draft");
}

#[gpui::test]
fn reconnecting_restores_both_columns_without_replacing_the_active_draft(cx: &mut TestAppContext) {
    let mut rig = Rig::new("reconnect-columns", USUAL);
    let (mut r, _observer, left) = two_columns(cx, &rig);
    r.scene.cx.simulate_resize(size(px(560.), px(420.)));
    r.scene.frame(230);
    received(&mut r);
    r.scene.cx.simulate_resize(size(px(1350.), px(830.)));
    r.scene.frame(230);
    received(&mut r);
    rig.crash();
    r.till("disconnected", |m, _| {
        matches!(m.desk.engine, desk::Engine::Away(_))
    });
    rig.again();
    r.till("connected", |m, _| m.desk.engine == desk::Engine::Here);
    received(&mut r);
    let mut other = rig.view();
    other.watch();
    other.send("after", "restart", true);
    other.answered("restart");
    received(&mut r);
    assert!(has(&left, &r.scene, "Done: restart"));
    assert_eq!(r.scene.field(), "second draft");
}

#[gpui::test]
fn the_first_answer_while_away_is_marked_on_the_resumed_page(cx: &mut TestAppContext) {
    let rig = Rig::new("return-marker", USUAL);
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
    std::fs::write(rig.root.join("agent/retry-go"), "go").unwrap();
    observer.answered("hold stream");
    assert!(!received(&mut r).iter().any(|id| id == CHAT));
    r.scene.press("row-c1");
    r.done("claude", "hold stream");
    assert!(r.scene.sees("new-messages"));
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
