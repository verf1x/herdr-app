//! A program that goes through the `client` crate, as the window does.

use crate::rig::*;
use client::{Client, Word};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use talk::wire::*;
use talk::*;

#[test]
fn help_and_version_never_start_an_engine_or_create_a_home() {
    let root = std::env::temp_dir().join(format!("hn-help-{}", std::process::id()));
    let call = |args: &[&str]| {
        let out = Rig::command(&root, USUAL).args(args).output().unwrap();
        assert!(out.status.success());
        assert!(!root.exists());
        String::from_utf8(out.stdout).unwrap()
    };
    let help = call(&[]);
    assert_eq!(help, call(&["--help"]));
    for part in [
        "engine",
        "kit",
        "lang",
        "terminal",
        "host",
        "HERDR_NATIVE_HOME",
    ] {
        assert!(help.contains(part));
    }
    assert_eq!(
        call(&["--version"]),
        format!(
            "herdr-native-engine {} (wire {VERSION})\n",
            env!("CARGO_PKG_VERSION")
        )
    );
}

#[test]
fn separate_homes_never_share_a_journal_or_a_socket() {
    let one = Rig::new("one-home", USUAL);
    let two = Rig::new("other-home", USUAL);
    assert_ne!(one.socket(), two.socket());
    assert_ne!(one.home().journal(), two.home().journal());
    let mut a = one.view();
    let mut b = two.view();
    a.begin(&one, "claude");
    b.begin(&two, "codex");
    assert!(one.home().journal().is_file() && two.home().journal().is_file());
    assert!(!one.root.join("home/.local/state/herdr-native").exists());
    assert!(!two.root.join("home/.local/state/herdr-native").exists());
}

type Heard = Arc<(Mutex<Vec<Word>>, Condvar)>;

fn client(rig: &Rig, starts: bool) -> (Client, Heard) {
    let launch = rig.starter();
    starting(rig, move || {
        anyhow::ensure!(starts, "no engine here");
        launch()
    })
}

fn starting(rig: &Rig, start: impl Fn() -> anyhow::Result<()> + Send + 'static) -> (Client, Heard) {
    let heard = Heard::default();
    let to = heard.clone();
    let client = Client::new(rig.home(), start, move |word| {
        to.0.lock().unwrap().push(word);
        to.1.notify_all();
    });
    (client, heard)
}

/// The first word that fits, whenever it comes.
fn hears<T>(heard: &Heard, what: &str, is: impl Fn(&Word) -> Option<T>) -> T {
    let till = Instant::now() + Duration::from_secs(12);
    let mut words = heard.0.lock().unwrap();
    loop {
        if let Some(found) = words.iter().find_map(&is) {
            return found;
        }
        let left = till.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "never heard {what}: {words:#?}");
        words = heard.1.wait_timeout(words, left).unwrap().0;
    }
}

fn reply(heard: &Heard, id: u64) -> Option<Refusal> {
    hears(heard, "a reply", |w| match w {
        Word::News(News::Reply { to, error }) if *to == id => Some(*error),
        _ => None,
    })
}

fn send(id: &str, text: &str) -> Request {
    let message = Message {
        id: id.into(),
        text: text.into(),
        ..Message::default()
    };
    Request::Send {
        chat: CHAT.into(),
        message,
        now: false,
    }
}

#[test]
fn what_was_asked_with_no_engine_there_is_done_once_by_the_next_one() {
    let mut rig = Rig::new("client", USUAL);
    let (resume, paused) = std::sync::mpsc::channel();
    let launch = rig.starter();
    let (client, heard) = starting(&rig, move || {
        paused.recv_timeout(Duration::from_secs(12))?;
        launch()
    });
    let new = Request::New {
        chat: CHAT.into(),
        agent: "claude".into(),
        folder: rig.root.join("work").to_string_lossy().into(),
        settings: Settings::default(),
    };
    let first = client.ask(new.clone());
    client.ask(Request::Watch { chat: CHAT.into() });
    assert_eq!(reply(&heard, first), None);
    // The creation receipt can arrive before the first watch snapshot.
    // Check the whole stream in case the snapshot arrived first.
    hears(&heard, "the first watch snapshot", |word| match word {
        Word::News(News::Chat { chat, .. }) if chat == CHAT => Some(()),
        _ => None,
    });
    rig.crash();
    // The dead socket must be gone from the keeper, and its replacement
    // cannot start until this request is queued. A write to the old socket
    // would instead require a receipt and must never be replayed.
    hears(&heard, "disconnected", |word| {
        matches!(word, Word::Away(_)).then_some(())
    });
    let sent = client.ask(send("u1", "hello"));
    resume.send(()).unwrap();
    assert_eq!(reply(&heard, sent), None);
    // The same message under another number: the answer to the first was lost.
    assert_eq!(reply(&heard, client.ask(send("u1", "hello"))), None);
    hears(&heard, "the answer", |w| match w {
        Word::News(News::Rows { rows, .. }) => {
            rows.iter().find(|r| r.line == "Done: hello").map(|_| ())
        }
        _ => None,
    });
    // It was watched all along, also over the crash.
    let view = rig.view();
    let mut view = { view };
    view.watch();
    assert_eq!(view.now().texts(), ["Done: hello"]);
    let told = heard.0.lock().unwrap().clone();
    let here = told.iter().filter(|w| **w == Word::Here).count();
    assert_eq!(here, 2);
    let whole = |w: &&Word| matches!(w, Word::News(News::Chat { .. }));
    assert_eq!(told.iter().filter(whole).count(), 2, "{told:#?}");
    assert!(
        told.iter()
            .any(|w| matches!(w, Word::News(News::Update { .. })))
    );
}

fn desktop(rig: &Rig) -> (Client, Heard) {
    let heard = Heard::default();
    let to = heard.clone();
    let client = Client::window(
        rig.home(),
        || Ok(()),
        move |word| {
            to.0.lock().unwrap().push(word);
            to.1.notify_all();
        },
    );
    (client, heard)
}

#[test]
fn another_clients_close_is_not_a_receipt_for_the_window() {
    let rig = Rig::new("other-close", USUAL);
    let mut peer = rig.view();
    peer.begin(&rig, "claude");
    peer.send("1", "shop", true);
    peer.answered("shop");
    assert_eq!(peer.copy("cart", None), None);
    let (client, heard) = desktop(&rig);
    let close = hears(&heard, "unstarted copy", |word| match word {
        Word::News(News::Rows { rows, revision, .. }) => rows
            .iter()
            .find(|r| r.chat == "cart" && r.copy)
            .map(|r| r.close_request(revision[0], None, CloseMode::Close)),
        _ => None,
    });
    assert_eq!(peer.ask(close.clone()), None);
    assert_eq!(reply(&heard, client.ask(close)), Some(Refusal::NoChat));
}

#[test]
fn a_refused_close_keeps_the_visible_feed_live_across_connections() {
    let mut rig = Rig::new("close-watch", USUAL);
    let mut peer = rig.view();
    peer.begin(&rig, "claude");
    let (client, heard) = desktop(&rig);
    let watch = client.ask(Request::Watch { chat: CHAT.into() });
    let snapshot = || {
        hears(&heard, "same watch", |word| match word {
            Word::News(News::Chat { chat, head, .. })
                if chat == CHAT && head.watch == Some(watch) =>
            {
                Some(())
            }
            _ => None,
        })
    };
    snapshot();
    let before = peer.now();
    let close = before
        .row()
        .close_request(before.revision[0], None, CloseMode::Close);
    peer.send("1", "hold stream", true);
    peer.till("busy", |s| s.texts() == ["Working"]);
    assert_eq!(
        reply(&heard, client.ask(close)),
        Some(Refusal::StillWorking)
    );
    let check = |peer: &mut View, prompt: &str| {
        peer.answered(prompt);
        assert_eq!(
            reply(&heard, client.ask(Request::Seen { chat: CHAT.into() })),
            None
        );
        let words = heard.0.lock().unwrap();
        assert!(words.iter().any(|w| matches!(w, Word::News(News::Update { chat, update })
            if chat == CHAT && update.items.iter().any(|(_, item)| matches!(&item.body, Body::Text { text } if *text == format!("Done: {prompt}"))))),
            "missing update for {prompt}");
    };
    std::fs::write(rig.root.join("agent/retry-go"), "go").unwrap();
    check(&mut peer, "hold stream");
    peer.send("2", "shop", true);
    check(&mut peer, "shop");
    heard.0.lock().unwrap().clear();
    rig.crash();
    rig.again();
    snapshot();
    let mut peer = rig.view();
    peer.watch();
    peer.send("3", "mango", true);
    check(&mut peer, "mango");
}

#[test]
fn the_optimistic_copy_can_only_be_reclaimed_by_its_own_creation_ticket() {
    let rig = Rig::new("creating-copy", USUAL);
    let mut peer = rig.view();
    peer.begin(&rig, "claude");
    peer.send("1", "shop", true);
    peer.answered("shop");
    let (client, heard) = desktop(&rig);
    let generation = hears(&heard, "initial list", |word| match word {
        Word::News(News::Rows { revision, .. }) => Some(revision[0]),
        _ => None,
    });
    let row = Row {
        chat: "cart".into(),
        copy: true,
        ..Row::default()
    };
    let ticket = client.ask(Request::Copy {
        chat: row.chat.clone(),
        of: CHAT.into(),
        before: None,
    });
    assert_eq!(reply(&heard, ticket), None);
    let sweep = |ticket| row.close_request(generation, Some(ticket), CloseMode::Sweep);
    assert_eq!(peer.ask(sweep(ticket)), Some(Refusal::InUse));
    assert_eq!(
        reply(&heard, client.ask(sweep(ticket + 1))),
        Some(Refusal::InUse)
    );
    assert_eq!(reply(&heard, client.ask(sweep(ticket))), None);
    assert_eq!(
        peer.ask(Request::Close { chat: row.chat }),
        Some(Refusal::NoChat)
    );
}

#[test]
fn a_delayed_close_cannot_delete_a_different_copy_with_the_same_id() {
    let rig = Rig::new("new-copy", USUAL);
    let mut peer = rig.view();
    peer.begin(&rig, "claude");
    peer.send("1", "shop", true);
    peer.answered("shop");
    assert_eq!(peer.copy("cart", None), None);
    let (client, heard) = desktop(&rig);
    let close = hears(&heard, "unstarted copy", |word| match word {
        Word::News(News::Rows { rows, revision, .. }) => rows
            .iter()
            .find(|r| r.chat == "cart" && r.copy)
            .map(|r| r.close_request(revision[0], None, CloseMode::Close)),
        _ => None,
    });
    assert_eq!(
        peer.ask(Request::Close {
            chat: "cart".into()
        }),
        None
    );
    assert_eq!(peer.copy("cart", None), None);
    assert_eq!(reply(&heard, client.ask(close)), Some(Refusal::InUse));
    peer.turn_to("cart");
    assert!(peer.now().row().copy);
}

#[test]
fn a_confirmed_stop_cannot_follow_a_chat_through_undo() {
    let rig = Rig::new("undo-close", USUAL);
    let mut peer = rig.view();
    peer.begin(&rig, "claude");
    peer.send("1", "shop", true);
    let before = peer.answered("shop");
    let stop =
        before
            .row()
            .close_request(before.revision[0], None, CloseMode::Stop(before.row().turn));
    assert_eq!(peer.ask(Request::Close { chat: CHAT.into() }), None);
    assert_eq!(peer.ask(Request::Reopen { chat: CHAT.into() }), None);
    assert_eq!(peer.ask(stop), Some(Refusal::InUse));
    peer.watch();
    assert_eq!(peer.now().texts(), ["Done: shop"]);
}

#[test]
fn automatic_cleanup_leaves_a_copy_watched_by_another_window() {
    let rig = Rig::new("watch-copy", USUAL);
    let mut peer = rig.view();
    peer.begin(&rig, "claude");
    peer.send("1", "shop", true);
    peer.answered("shop");
    assert_eq!(peer.copy("cart", None), None);
    peer.turn_to("cart");
    let mut main = rig.view();
    let before = peer.now();
    let sweep = before
        .row()
        .close_request(before.revision[0], None, CloseMode::Sweep);
    assert_eq!(main.ask(sweep.clone()), Some(Refusal::InUse));
    assert_eq!(
        peer.ask(Request::Unwatch {
            chat: "cart".into()
        }),
        None
    );
    assert_eq!(main.ask(sweep), None);
    assert_eq!(
        main.ask(Request::Reopen {
            chat: "cart".into()
        }),
        Some(Refusal::NoChat)
    );
}

#[test]
fn automatic_cleanup_cannot_close_a_copy_after_its_first_message() {
    let rig = Rig::new("sent-copy", USUAL);
    let mut peer = rig.view();
    peer.begin(&rig, "claude");
    peer.send("1", "shop", true);
    peer.answered("shop");
    assert_eq!(peer.copy("cart", None), None);
    peer.turn_to("cart");
    let before = peer.now();
    let sweep = before
        .row()
        .close_request(before.revision[0], None, CloseMode::Sweep);
    peer.send("2", "site", true);
    peer.answered("site");
    assert_eq!(peer.ask(sweep), Some(Refusal::InUse));
    peer.watch();
    assert_eq!(peer.now().texts(), ["Done: shop", "Done: site"]);
}

#[test]
fn a_repeated_creation_is_harmless_but_closing_twice_is_not_confirmation() {
    let rig = Rig::new("client-twice", USUAL);
    let (client, heard) = client(&rig, true);
    let new = || Request::New {
        chat: CHAT.into(),
        agent: "claude".into(),
        folder: "/".into(),
        settings: Settings::default(),
    };
    let close = || Request::Close { chat: CHAT.into() };
    for request in [new(), new(), close()] {
        assert_eq!(reply(&heard, client.ask(request)), None);
    }
    assert_eq!(reply(&heard, client.ask(close())), Some(Refusal::NoChat));
    let gone = client.ask(send("u1", "hello"));
    assert_eq!(reply(&heard, gone), Some(Refusal::NoChat));
}

#[test]
fn an_engine_that_cannot_start_is_told_of_once_and_looked_for_on() {
    let mut rig = Rig::new("client-none", USUAL);
    rig.crash();
    let (client, heard) = client(&rig, false);
    let why = hears(&heard, "why", |w| match w {
        Word::Away(why) => Some(why.clone()),
        _ => None,
    });
    assert_eq!(why, "no engine here");
    let asked = client.ask(Request::Viewing { chat: None });
    rig.again();
    assert_eq!(reply(&heard, asked), None);
    let words = heard.0.lock().unwrap();
    let away = |w: &&Word| matches!(w, Word::Away(_));
    assert_eq!(words.iter().filter(away).count(), 1);
}

#[test]
fn a_silent_start_names_the_log_and_recovers() {
    let mut rig = Rig::new("client-silent", USUAL);
    rig.crash();
    let heard = Heard::default();
    let to = heard.clone();
    let began = Instant::now();
    let client = Client::new(
        rig.home(),
        || Ok(()),
        move |word| {
            to.0.lock().unwrap().push(word);
            to.1.notify_all();
        },
    );
    let why = hears(&heard, "log", |w| match w {
        Word::Away(why) => Some(why.clone()),
        _ => None,
    });
    assert!(began.elapsed() >= Duration::from_secs(3));
    assert!(
        why.ends_with(&*rig.home().path().join("engine.log").to_string_lossy()),
        "{why}"
    );
    rig.again();
    assert_eq!(
        reply(&heard, client.ask(Request::Viewing { chat: None })),
        None
    );
    assert!(heard.0.lock().unwrap().contains(&Word::Here));
}

#[test]
fn a_socket_is_not_an_answer() {
    use std::os::unix::net::UnixListener;
    let mut rig = Rig::new("client-not-ready", USUAL);
    rig.crash();
    let socket = rig.socket();
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(socket).unwrap();
    let (client, heard) = client(&rig, false);
    let (connection, _) = listener.accept().unwrap();
    hears(&heard, "a timeout", |w| match w {
        Word::Away(why) if why.ends_with("engine.log") => Some(()),
        _ => None,
    });
    drop(connection);
    drop(listener);
    rig.again();
    assert_eq!(
        reply(&heard, client.ask(Request::Viewing { chat: None })),
        None
    );
    assert!(heard.0.lock().unwrap().contains(&Word::Here));
}

#[test]
fn a_window_keeps_the_place_of_an_unseen_chat_but_receives_only_its_row() {
    let mut rig = Rig::new("hidden", USUAL);
    let mut other = rig.view();
    other.begin(&rig, "claude");
    let (client, heard) = client(&rig, false);
    let ask = |request| assert_eq!(reply(&heard, client.ask(request)), None);
    let view = |chat: Option<&str>| {
        ask(Request::Viewing {
            chat: chat.map(str::to_owned),
        })
    };
    let watch = |chat: &str| ask(Request::Watch { chat: chat.into() });
    let clear = || heard.0.lock().unwrap().clear();
    let no_answer = || {
        let words = heard.0.lock().unwrap();
        assert!(
            !words.iter().any(|w| matches!(
                w,
                Word::News(News::Chat {chat, ..} | News::Update {chat, ..}) if chat==CHAT
            )),
            "{words:?}"
        );
    };
    let finished = |expected: &str| {
        hears(&heard, "only the row", |word| match word {
            Word::News(News::Rows { rows, .. }) => rows
                .iter()
                .any(|r| r.chat == CHAT && r.line == expected)
                .then_some(()),
            _ => None,
        })
    };
    view(Some(CHAT));
    watch(CHAT);
    ask(Request::New {
        chat: "b".into(),
        agent: "codex".into(),
        folder: rig.root.join("work").to_string_lossy().into(),
        settings: Settings::default(),
    });
    view(Some("b"));
    watch("b");
    clear();
    other.send("u1", "shop", false);
    other.till("the other window receives the words", |s| {
        s.texts() == ["Done: shop"]
    });
    finished("Done: shop");
    no_answer();
    clear();
    rig.crash();
    rig.again();
    hears(
        &heard,
        "the current chat after reconnect",
        |word| match word {
            Word::News(News::Chat { chat, .. }) if chat == "b" => Some(()),
            _ => None,
        },
    );
    view(None);
    ask(send("u2", "site"));
    finished("Done: site");
    no_answer();
    view(Some(CHAT));
    view(Some(CHAT));
    let words = heard.0.lock().unwrap();
    let chats: Vec<_> = words
        .iter()
        .filter_map(|word| match word {
            Word::News(News::Chat { chat, items, .. }) if chat == CHAT => Some(items),
            _ => None,
        })
        .collect();
    assert_eq!(chats.len(), 1);
    let texts = chats[0].iter().filter_map(|item| match &item.body {
        Body::Text { text } => Some(text.as_str()),
        _ => None,
    });
    assert_eq!(texts.collect::<Vec<_>>(), ["Done: shop", "Done: site"]);
    drop(words);
    view(Some("b"));
    ask(Request::Unwatch { chat: CHAT.into() });
    clear();
    view(Some(CHAT));
    no_answer();
}

#[test]
fn the_window_hears_of_a_broken_connection_before_a_successful_restart() {
    let mut rig = Rig::new("client-loss", USUAL);
    let (client, heard) = client(&rig, true);
    let ask = || reply(&heard, client.ask(Request::Viewing { chat: None }));
    assert_eq!(ask(), None);
    rig.crash();
    assert_eq!(ask(), None);
    let words = heard.0.lock().unwrap();
    let states: Vec<_> = words
        .iter()
        .filter_map(|word| match word {
            Word::Here => Some(true),
            Word::Away(_) => Some(false),
            Word::News(_) => None,
        })
        .collect();
    assert_eq!(states, [true, false, true]);
}

#[test]
fn two_windows_start_at_once_and_keep_using_the_same_engine() {
    use std::sync::mpsc::channel;
    let mut rig = Rig::new("client-race", USUAL);
    rig.crash();
    let (starting, starts) = channel();
    let window = || {
        let signal = starting.clone();
        let launch = rig.starter();
        let heard = Heard::default();
        let to = heard.clone();
        let client = Client::new(
            rig.home(),
            move || {
                let (go, wait) = channel();
                signal.send(go).unwrap();
                wait.recv_timeout(Duration::from_secs(8))?;
                launch()
            },
            move |word| {
                to.0.lock().unwrap().push(word);
                to.1.notify_all();
            },
        );
        (client, heard)
    };
    let (one, first) = window();
    let (two, second) = window();
    let ready = || starts.recv_timeout(Duration::from_secs(6)).unwrap();
    for go in [ready(), ready()] {
        go.send(()).unwrap();
    }
    let initial = |heard: &Heard| {
        hears(heard, "snapshot", |w| match w {
            Word::News(News::Rows { revision, .. }) => Some(revision[0]),
            _ => None,
        })
    };
    let generation = initial(&first);
    assert_eq!(generation, initial(&second));
    assert_ne!(generation, 0);
    let new = Request::New {
        chat: CHAT.into(),
        agent: "claude".into(),
        folder: rig.root.join("work").to_string_lossy().into(),
        settings: Settings::default(),
    };
    assert_eq!(reply(&first, one.ask(new)), None);
    assert_eq!(reply(&second, two.ask(send("shop", "check"))), None);
    let (_three, later) = client(&rig, false);
    assert_eq!(initial(&later), generation);
    for stream in [&first, &second, &later] {
        hears(stream, "same reply", |w| match w {
            Word::News(News::Rows { rows, .. })
                if rows
                    .iter()
                    .any(|r| r.chat == CHAT && r.line == "Done: check") =>
            {
                Some(())
            }
            _ => None,
        });
        assert_eq!(
            stream
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|w| **w == Word::Here)
                .count(),
            1
        );
    }
    assert!(starts.try_recv().is_err());
    let mut view = rig.view();
    view.watch();
    assert_eq!(view.now().texts(), ["Done: check"]);
}

#[test]
fn a_delayed_probe_cannot_recreate_a_retired_test_home() {
    let area = tempfile::tempdir().unwrap();
    let gone = area.path().join("retired");
    let codex = area.path().join("codex");
    let stand_in = program().with_file_name("examples").join("stand-in");
    std::os::unix::fs::symlink(stand_in, &codex).unwrap();
    let status = std::process::Command::new(codex)
        .arg("--no-daemon")
        .current_dir(area.path())
        .env_clear()
        .env("STAND_IN_HOME", gone.join("agent"))
        .status()
        .unwrap();
    assert!(status.success());
    assert!(!gone.exists());
}

#[test]
fn an_unanswered_kit_command_and_a_new_one_while_offline_are_not_replayed() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    let mut rig = Rig::new("lost-kit", USUAL);
    rig.crash();
    let socket = rig.socket();
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let (client, heard) = client(&rig, false);
    let (mut link, _) = listener.accept().unwrap();
    link.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut lines = BufReader::new(link.try_clone().unwrap()).lines();
    let _opening = lines.next().unwrap().unwrap();
    let hello = serde_json::from_str::<Call>(&lines.next().unwrap().unwrap()).unwrap();
    let greet = News::Reply {
        to: hello.id,
        error: None,
    };
    writeln!(link, "{}", serde_json::to_string(&greet).unwrap()).unwrap();
    hears(&heard, "connected", |w| (*w == Word::Here).then_some(()));
    let command = || Request::Kit {
        version: VERSION,
        caller: None,
        folder: rig.root.join("work").to_string_lossy().into(),
        command: kit::Kit::Threads,
    };
    let written = client.ask(command());
    let call: Call = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(call.id, written);
    // A greeted engine can stay quiet for longer than the startup deadline.
    let (quiet, _) = heard
        .1
        .wait_timeout_while(
            heard.0.lock().unwrap(),
            Duration::from_millis(3100),
            |words| words.len() == 1,
        )
        .unwrap();
    assert_eq!(quiet.as_slice(), [Word::Here]);
    drop(quiet);
    let resume = || Request::ResumeInterrupted {
        chat: CHAT.into(),
        expected: Box::new(Interrupted {
            agent: "claude".into(),
            session: "session".into(),
            turn: 1,
            updated: 1,
            settings: Settings::default(),
        }),
        ticket: "resume".into(),
        russian: false,
    };
    let resumed = client.ask(resume());
    let call: Call = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(call.id, resumed);
    // The connection breaks inside the output of `kit threads`.
    let output = serde_json::to_vec(&News::Printed {
        result: Ok("shop\nsite\n".into()),
    })
    .unwrap();
    link.write_all(&output[..output.len() / 2]).unwrap();
    drop((listener, lines, link));
    hears(&heard, "connection lost", |w| {
        matches!(w, Word::Away(_)).then_some(())
    });
    let offline = client.ask(command());
    let late = client.ask(resume());
    assert_eq!(reply(&heard, offline), Some(Refusal::Restarting));
    assert_eq!(reply(&heard, written), Some(Refusal::Restarting));
    assert_eq!(reply(&heard, late), Some(Refusal::Restarting));
    assert_eq!(reply(&heard, resumed), Some(Refusal::Restarting));
    rig.again();
    assert_eq!(
        reply(&heard, client.ask(Request::Viewing { chat: None })),
        None
    );
    let words = heard.0.lock().unwrap();
    // The new engine sends the catalogue first. Even its very first line
    // must arrive intact, without the unfinished output of the old one.
    let first = words.iter().find_map(|word| match word {
        Word::News(News::Agent(row)) => Some(row.agent.as_str()),
        _ => None,
    });
    assert_eq!(first, Some(agents::Agent::ALL[0].id()));
    assert_eq!(words.iter().filter(|w| **w == Word::Here).count(), 2);
    assert!(
        !words
            .iter()
            .any(|w| matches!(w, Word::News(News::Printed { .. })))
    );
    for id in [written, offline, resumed, late] {
        assert_eq!(
            words
                .iter()
                .filter(|w| matches!(w,Word::News(News::Reply{to,..}) if *to==id))
                .count(),
            1
        );
    }
}

#[test]
fn twelve_streaming_chats_send_only_changed_rows_to_another_window() {
    use std::collections::{BTreeMap, BTreeSet};

    let rig = Rig::new("sidebar-streams", USUAL);
    let mut origin = rig.view();
    origin.begin(&rig, "claude");
    origin.send("old", "shop", false);
    origin.answered_by("shop", "claude");
    let (sidebar, heard) = client(&rig, false);
    let (first, mut quiet) = hears(&heard, "one idle conversation", |word| match word {
        Word::News(News::Rows { revision, rows, .. })
            if rows.len() == 1 && rows[0].chat == CHAT && rows[0].ended == Ended::Done =>
        {
            Some((*revision, rows[0].clone()))
        }
        _ => None,
    });
    let count = 12;
    let piece_count = 64;
    let ids = (0..count)
        .map(|n| format!("work-{n}"))
        .collect::<BTreeSet<_>>();
    for chat in &ids {
        assert_eq!(
            origin.ask(Request::New {
                chat: chat.clone(),
                agent: "claude".into(),
                folder: rig.root.join("work").to_string_lossy().into(),
                settings: Settings::default(),
            }),
            None
        );
    }
    for chat in &ids {
        assert_eq!(
            origin.ask(Request::Send {
                chat: chat.clone(),
                message: Message {
                    id: format!("start-{chat}"),
                    text: format!("count {piece_count} every 1"),
                    ..Message::default()
                },
                now: false,
            }),
            None
        );
    }
    origin.till("all streamed answers", |seen| {
        seen.rows
            .iter()
            .filter(|r| ids.contains(&r.chat) && r.ended == Ended::Done)
            .count()
            == count
    });
    // The reply follows every earlier update on the observing connection.
    assert_eq!(
        reply(&heard, sidebar.ask(Request::Viewing { chat: None })),
        None
    );
    let mut last = BTreeMap::new();
    let mut revision = first;
    let (mut batches, mut changes) = (0, 0);
    for word in &*heard.0.lock().unwrap() {
        let Word::News(News::Rows {
            revision: next,
            rows,
            gone,
        }) = word
        else {
            continue;
        };
        if *next <= first {
            continue;
        }
        assert!(*next > revision && gone.is_empty());
        revision = *next;
        let mut batch = BTreeSet::new();
        for row in rows {
            if row.chat == CHAT {
                // Starting more agents can evict an idle process from the
                // ready set. Only its port availability may change, once.
                assert!(quiet.idle_host && !row.idle_host);
                quiet.idle_host = false;
                assert_eq!(row, &quiet);
                continue;
            }
            assert!(
                ids.contains(&row.chat),
                "an unrelated row was sent: {}",
                row.chat
            );
            assert!(batch.insert(&row.chat));
            assert_ne!(
                last.insert(row.chat.clone(), row.clone()).as_ref(),
                Some(row)
            );
        }
        batches += 1;
        changes += rows.len();
    }
    assert_eq!(last.len(), count);
    assert!(last.values().all(|r| r.ended == Ended::Done));
    eprintln!("{count} chats × {piece_count} fragments: {batches} batches, {changes} changed rows");
    assert!(changes < count * piece_count);
}

mod receipts;
