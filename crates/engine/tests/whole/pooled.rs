//! A single Codex process is optional. Its chats still have independent
//! receipts, approvals and recovery. No provider or real home is involved.
use super::*;
use std::fs;

fn setup() -> Rig {
    let root = std::env::temp_dir().join(format!(
        "hn-{}-pool",
        &uuid::Uuid::new_v4().simple().to_string()[..10]
    ));
    Rig::with_setup(root, "3000,600000,600000", |root| {
        fs::write(root.join("agent/pooled"), "").unwrap();
        // A launcher, or a home under /tmp on macOS, can be a symlink.
        std::os::unix::fs::symlink(rig::program(), root.join("agent/launcher")).unwrap();
    })
}

fn question(view: &View) {
    let seen = view.till("one local approval", |s| {
        s.head.status == Status::Blocked && s.head.asks.len() == 1
    });
    assert_ne!(seen.head.asks[0].id, "same");
    assert!(seen.texts().is_empty());
}

fn site(rig: &Rig) -> View {
    named(rig, "site")
}

fn named(rig: &Rig, chat: &str) -> View {
    let mut site = rig.view();
    assert_eq!(
        site.ask(Request::New {
            chat: chat.into(),
            agent: "codex".into(),
            folder: rig.root.join("work").to_string_lossy().into_owned(),
            settings: Settings::default()
        }),
        None
    );
    site.turn_to(chat);
    site
}

fn answer(view: &mut View, yes: bool, expected: &str) {
    view.answer(if yes {
        Answer::Allow
    } else {
        Answer::Deny(String::new())
    });
    view.till("answer for this thread only", |s| {
        s.head.status == Status::Idle && s.texts() == [expected]
    });
}

fn shutdown(rig: &mut Rig) {
    let pid = rig.agent();
    engine::engine::stop(&rig.home()).unwrap();
    until("the engine and the shared server stop", || {
        rig.engine.try_wait().unwrap().is_some() && !alive(pid)
    });
    assert!(!rig.home().host("codex-watch").unwrap().exists());
    assert!(!rig.home().host("codex-unix").unwrap().exists());
}

#[test]
fn shared_server_keeps_simultaneous_approvals_private_across_engine_restart() {
    let mut rig = setup();
    let mut shop = rig.view();
    shop.begin(&rig, "codex");
    let mut site = site(&rig);
    shop.send("one", "shop", false);
    site.send("one", "site", false);
    question(&shop);
    question(&site);
    for view in [&shop, &site] {
        let row = view.till("thread identity", |s| s.row().session.is_some());
        let output = std::process::Command::new(rig.home().path().join("bin/kit"))
            .env_clear()
            .env("HERDR_NATIVE_HOME", rig.home().path())
            .env("HOME", rig.root.join("home"))
            .env("CODEX_THREAD_ID", row.row().session.as_deref().unwrap())
            .current_dir(rig.root.join("work"))
            .arg("threads")
            .output()
            .unwrap();
        assert!(output.status.success());
        let listed = String::from_utf8(output.stdout).unwrap();
        let marked: Vec<_> = listed
            .lines()
            .filter(|l| l.contains("(this thread)"))
            .collect();
        assert_eq!(marked.len(), 1);
        assert_eq!(
            marked[0].split_whitespace().next(),
            Some(row.row().chat.as_str())
        );
    }
    let pid = rig.agent();
    assert_eq!(shop.ask(Request::Plans), None);
    shop.till("account reads", |s| s.plans.len() == 2 && !s.asks_plans);
    let requests = fs::read_to_string(rig.root.join("agent/requests")).unwrap();
    assert!(requests.lines().all(|l| l.starts_with(&pid.to_string())));
    assert!(requests.contains("account/rateLimits/read"));
    rig.crash();
    drop((site, shop));
    rig.again();
    let mut shop = rig.view();
    shop.watch();
    let mut site = rig.view();
    site.turn_to("site");
    question(&site);
    question(&shop);
    answer(&mut site, false, "no: site");
    question(&shop);
    assert_eq!(
        site.ask(Request::Close {
            chat: "site".into()
        }),
        None
    );
    answer(&mut shop, true, "yes: shop");
    assert_eq!(rig.agent(), pid);
    assert_eq!(
        fs::read_to_string(rig.root.join("agent/servers"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    shutdown(&mut rig);
    let all = fs::read_to_string(rig.root.join("agent/requests")).unwrap();
    assert_eq!(all.matches("turn/start").count(), 2);
    assert_eq!(all.matches("decision").count(), 2);
    assert_eq!(all.matches("thread/unsubscribe").count(), 2);
}

#[test]
fn read_only_connection_can_start_the_server_and_stopping_one_chat_keeps_the_other() {
    let mut rig = setup();
    let mut shop = rig.view();
    assert_eq!(shop.ask(Request::Plans), None);
    shop.till("first probe", |s| s.plans.len() == 2 && !s.asks_plans);
    let pid = rig.agent();
    shop.begin(&rig, "codex");
    shop.send("one", "shop", false);
    let mut site = site(&rig);
    site.send("one", "site", false);
    question(&shop);
    question(&site);
    shop.stop();
    shop.till("only the first stopped", |s| {
        s.head.status == Status::Idle && s.head.asks.is_empty()
    });
    assert_eq!(rig.agent(), pid);
    answer(&mut site, true, "yes: site");
    shutdown(&mut rig);
}

#[test]
fn closing_a_busy_chat_interrupts_its_turn_without_stopping_the_other() {
    let mut rig = setup();
    let mut shop = rig.view();
    shop.begin(&rig, "codex");
    let mut site = site(&rig);
    shop.send("one", "shop", false);
    site.send("one", "site", false);
    question(&shop);
    question(&site);
    let running = rig.agent();
    let turn = site.now().row().turn;
    assert_eq!(
        site.ask(Request::StopAndClose {
            chat: "site".into(),
            turn
        }),
        None
    );
    until("only the closed chat unsubscribes", || {
        rig.root.join("agent/unsubscribed").exists()
    });
    let calls = fs::read_to_string(rig.root.join("agent/requests")).unwrap();
    assert_eq!(calls.matches("turn/interrupt").count(), 1);
    assert_eq!(calls.matches("thread/unsubscribe").count(), 1);
    assert_eq!(rig.agent(), running);
    question(&shop);
    answer(&mut shop, true, "yes: shop");
    shutdown(&mut rig);
}

#[test]
fn stopping_on_crash_retires_the_supervisor_and_leaves_the_next_chat_usable() {
    let mut rig = setup();
    let mut shop = rig.view();
    shop.begin(&rig, "codex");
    shop.send("one", "shop", false);
    question(&shop);
    let first = rig.agent();
    rig.crash();
    drop(shop);
    fs::write(rig.root.join("agent/retire-after-crash"), "").unwrap();
    rig.again();
    let mut shop = rig.view();
    shop.watch();
    shop.till("question retired", |s| {
        s.head.status == Status::Idle
            && s.head.asks.is_empty()
            && s.items
                .iter()
                .any(|i| matches!(i.body, Body::Note(Note::Stopped)))
    });
    until("the old shared server retires", || !alive(first));
    let mut other = site(&rig);
    other.send("two", "site", false);
    question(&other);
    answer(&mut other, true, "yes: site");
    shutdown(&mut rig);
    let calls = fs::read_to_string(rig.root.join("agent/requests")).unwrap();
    assert_eq!(calls.matches("turn/start").count(), 2);
}

#[test]
fn a_new_request_after_a_server_crash_does_not_repeat_the_interrupted_turn() {
    let mut rig = setup();
    let mut shop = rig.view();
    shop.begin(&rig, "codex");
    shop.send("one", "exit-for-test", false);
    let first = rig.agent();
    shop.till("broken turn", |s| s.row().ended == Ended::Broken);
    until("even an idle supervisor receipts a crash", || {
        !rig.home().host("codex-watch").unwrap().exists()
    });
    let mut site = site(&rig);
    site.send("one", "site", false);
    question(&site);
    assert_ne!(rig.agent(), first);
    answer(&mut site, true, "yes: site");
    shutdown(&mut rig);
    let calls = fs::read_to_string(rig.root.join("agent/requests")).unwrap();
    assert_eq!(calls.matches("turn/start").count(), 2);
}

#[test]
fn a_shared_crash_breaks_both_active_chats_but_preserves_the_idle_one_and_the_queue() {
    let mut rig = setup();
    let mut shop = rig.view();
    shop.begin(&rig, "codex");
    let mut site = site(&rig);
    let mut idle = named(&rig, "cart");
    idle.send("one", "cart", false);
    question(&idle);
    answer(&mut idle, true, "yes: cart");
    let saved = idle.till("completed cart", |s| s.row().ended == Ended::Done);
    shop.send("one", "shop", false);
    site.send("one", "exit-on-answer", false);
    question(&shop);
    question(&site);
    let session = shop.now().row().session.clone().unwrap();
    shop.send("two", "more", false);
    shop.till("next request waits", |s| s.head.queue.len() == 1);
    let first = rig.agent();

    // The test server exits while both windows have an approval named "same".
    site.answer(Answer::Deny(String::new()));
    for view in [&shop, &site] {
        let broken = view.till("only active turns break", |s| {
            s.row().ended == Ended::Broken
                && s.head.status == Status::Idle
                && s.head.asks.is_empty()
        });
        assert_eq!(broken.problem().unwrap().why, Why::Gone);
    }
    until("the crashed server retires", || {
        !rig.home().host("codex-watch").unwrap().exists()
    });
    let held = shop.now();
    assert!(held.head.queue_paused);
    assert_eq!(held.head.queue[0].id, "two");
    assert_eq!(
        shop.ask(Request::Deliver {
            chat: CHAT.into(),
            message: "two".into(),
            turn: held.row().turn,
            target: None,
        }),
        None
    );
    question(&shop);
    assert_ne!(rig.agent(), first);
    assert_eq!(shop.now().row().session.as_deref(), Some(session.as_str()));
    answer(&mut shop, true, "yes: more");
    assert!(shop.now().head.queue.is_empty());
    assert_eq!(site.now().row().ended, Ended::Broken);
    let unchanged = idle.now();
    assert_eq!(unchanged.row().ended, Ended::Done);
    assert_eq!(unchanged.row().session, saved.row().session);
    assert_eq!(unchanged.items, saved.items);

    shutdown(&mut rig);
    let calls = fs::read_to_string(rig.root.join("agent/requests")).unwrap();
    assert_eq!(calls.matches("turn/start").count(), 4);
    assert_eq!(calls.matches("thread/resume").count(), 1);
    assert_eq!(calls.matches("decision").count(), 3);
}
