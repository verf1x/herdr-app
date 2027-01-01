//! The actual subscriptions of a window with two conversations.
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
