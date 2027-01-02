//! The engine, the hosts and stand-ins of the agents as the programs they are.
//! Every test that is about an agent runs with each of them.

mod acp;
mod client;
mod endpoint;
mod maintenance;
mod past;
mod peer;
mod pooled;
mod ports;
mod pressure;
mod profiles;
mod protocol;
mod real;
mod resets;
mod reviews;
mod rig;
mod tools;
mod weight;
mod work;
mod workspace;
mod wsl;

use rig::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use talk::wire::*;
use talk::*;

/// A test for each agent, run beside each other.
macro_rules! with_each {
    ($($name:ident($rig:ident, $view:ident, $limits:expr) $body:block)*) => {$(
        mod $name {
            use super::*;
            fn with(agent: &str) {
                #[allow(unused_mut)]
                let mut $rig = Rig::new(&format!("{}-{agent}", stringify!($name)), $limits);
                #[allow(unused_mut)]
                let mut $view = $rig.view();
                $view.begin(&$rig, agent);
                $body
            }
            #[test]
            fn claude() { with("claude") }
            #[test]
            fn codex() { with("codex") }
        }
    )*};
}

// After the macro, which it uses.
mod answer_files;
mod back;
mod changes;
mod goals;
mod kit;
mod later;
mod lifecycle;
mod titles;

fn assert_noisy_turn(rig: &Rig, view: &mut View) {
    view.send("1", "non-json", true);
    let first = view.answered("non-json");
    assert_eq!(first.texts(), ["Done: non-json"]);
    assert!(first.problem().is_none());
    let pid = rig.agent();
    view.send("2", "site", true);
    let last = view.answered("site");
    assert_eq!(last.texts(), ["Done: non-json", "Done: site"]);
    assert!(last.problem().is_none());
    assert_eq!(rig.agent(), pid);
}

#[test]
fn a_replaced_scratch_folder_cannot_receive_another_request() {
    use ::client::place::worktree::space::Area;
    use std::{fs, os::unix::fs::symlink};
    let rig = Rig::new("private-folder", USUAL);
    let mut view = rig.view();
    let path = Area::Scratch
        .create(rig.home().path(), "0123456789abcdef")
        .unwrap();
    let new = |id: &str| Request::New {
        chat: id.into(),
        agent: "codex".into(),
        folder: path.clone(),
        settings: Settings::default(),
    };
    assert_eq!(view.ask(new(CHAT)), None);
    view.watch();
    view.send("1", "shop", true);
    let answered = view.answered("shop");
    assert_eq!(answered.row().folder, path);
    fs::rename(&path, rig.root.join("retained")).unwrap();
    symlink(rig.root.join("work"), &path).unwrap();
    let message = Message {
        id: "2".into(),
        text: "stop".into(),
        ..Message::default()
    };
    assert_eq!(
        view.ask(Request::Send {
            chat: CHAT.into(),
            message,
            now: true
        }),
        Some(Refusal::FolderUnavailable)
    );
    assert_eq!(view.ask(new("other")), Some(Refusal::FolderUnavailable));
    assert_eq!(view.now().texts(), ["Done: shop"]);
}

#[test]
fn a_view_identifier_cannot_create_a_live_chat() {
    let rig = Rig::new("private-view", USUAL);
    let mut view = rig.view();
    let chat = format!("{}{:032x}", snapshot::PREFIX, 1);
    let folder = rig.root.join("work").to_string_lossy().into_owned();
    for request in [
        Request::New {
            chat: chat.clone(),
            agent: "codex".into(),
            folder: folder.clone(),
            settings: Default::default(),
        },
        Request::Ahead {
            chat: chat.clone(),
            agent: "codex".into(),
            folder: folder.clone(),
            settings: Default::default(),
        },
        Request::Open {
            chat: chat.clone(),
            agent: "codex".into(),
            session: "shop".into(),
            folder,
            title: "Shop".into(),
            terminal_opened: None,
        },
        Request::Copy {
            chat: chat.clone(),
            of: "other".into(),
            before: None,
        },
    ] {
        assert_eq!(view.ask(request), Some(Refusal::Exists));
    }
    assert!(view.now().rows.iter().all(|r| r.chat != chat));
}

with_each! {
    a_retry_is_reported_then_the_same_agent_finishes_once(rig, view, USUAL) {
        view.send("1", "retry when ready", true);
        let busy = view.till("reason for waiting", |s| matches!(&s.head.hold,
            Some(Hold::Retry { why: RetryWhy::Overloaded, detail: Some(why), .. }) if why == "busy"
        ));
        assert_eq!(busy.head.status, Status::Working);
        assert!(busy.problem().is_none());
        let pid = rig.agent();
        std::fs::write(rig.root.join("agent/retry-go"), "").unwrap();
        let done = view.answered("retry when ready");
        assert_eq!(done.head.hold, None);
        assert_eq!(done.texts(), ["Done: retry when ready"]);
        assert_eq!(rig.agent(), pid);
        assert!(done.problem().is_none());
    }
    arbitrary_bytes_and_broken_json_do_not_interrupt_a_turn(rig, view, USUAL) {
        assert_noisy_turn(&rig,&mut view);
    }
}

#[test]
fn two_watchers_keep_their_own_chat_through_a_late_answer_and_a_restart() {
    let mut rig = Rig::new("two-watches", USUAL);
    let mut one = rig.view();
    one.begin(&rig, "claude");
    one.send("1", "ask", false);
    let waiting = one.till("question", |s| !s.head.asks.is_empty());
    let mut other = rig.view();
    other.watch();
    assert_eq!(other.now().head.asks, waiting.head.asks);
    assert_eq!(
        other.ask(Request::New {
            chat: "site".into(),
            agent: "codex".into(),
            folder: waiting.row().folder.clone(),
            settings: Settings::default(),
        }),
        None
    );
    other.turn_to("site");
    other.send("1", "site", false);
    let saved = other.answered("site");
    // Both clients are watching the first chat, only one is showing it.
    one.answer(Answer::Allow);
    one.answered("ask");
    let after = other.till("the other row is done", |s| {
        s.rows
            .iter()
            .any(|r| r.chat == CHAT && r.ended == Ended::Done)
    });
    assert_eq!(after.items, saved.items);
    assert_eq!(after.head, saved.head);
    rig.crash();
    rig.again();
    let mut left = rig.view();
    let mut right = rig.view();
    left.watch();
    right.turn_to("site");
    assert_eq!(left.now().texts(), one.now().texts());
    assert_eq!(right.now().items, saved.items);
    assert!(left.now().head.asks.is_empty());
}

#[test]
fn codex_reroute_changes_the_displayed_model_but_leaves_a_later_choice() {
    let mut rig = Rig::new("codex-reroute", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    let choice = |model: &str| Settings {
        model: Some(model.into()),
        effort: Some("high".into()),
        ..Settings::default()
    };
    view.set(choice("big"));
    view.send("1", "reroute", false);
    let first = view.answered("reroute");
    assert_eq!(first.head.model.as_deref(), Some("small"));
    let next = view.till("the new model in the row", |s| {
        s.row().settings.model.as_deref() == Some("small")
    });
    assert_eq!(next.row().settings.effort, None);
    rig.crash();
    rig.again();
    let mut resumed = rig.view();
    resumed.watch();
    assert_eq!(resumed.now().row().settings.model.as_deref(), Some("small"));
    resumed.set(choice("big"));
    resumed.send("2", "ask reroute", false);
    resumed.till("approval", |s| !s.head.asks.is_empty());
    resumed.set(choice("other"));
    resumed.answer(Answer::Allow);
    let done = resumed.answered("ask reroute");
    assert_eq!(done.head.model.as_deref(), Some("small"));
    assert_eq!(done.row().settings, choice("other"));
    assert_eq!(
        done.items
            .iter()
            .filter(|i| matches!(&i.body, Body::Note(Note::Model { .. })))
            .count(),
        2
    );
}

#[test]
fn one_codex_exiting_does_not_interrupt_another_and_resumes_afterward() {
    let rig = Rig::new("codex-fall", USUAL);
    let mut live = rig.view();
    live.begin(&rig, "codex");
    live.send("1", "ask", true);
    live.till("a question", |s| s.head.status == Status::Blocked);
    let first = rig.agent();
    let mut other = rig.view();
    assert_eq!(
        other.ask(Request::New {
            chat: "site".into(),
            agent: "codex".into(),
            folder: rig.root.join("work").to_string_lossy().into(),
            settings: Settings::default(),
        }),
        None
    );
    other.turn_to("site");
    other.send("1", "count 10 crash", true);
    let broken = other.till("Codex exited", |s| {
        s.problem().is_some() && s.row().session.is_some()
    });
    assert_eq!(broken.problem().unwrap().why, Why::Gone);
    assert_eq!(broken.head.status, Status::Idle);
    assert!(alive(first));
    assert_eq!(live.now().head.status, Status::Blocked);
    live.answer(Answer::Allow);
    live.answered("ask");
    other.send("2", "continue", true);
    other.answered("continue");
    assert!(broken.row().session.is_some());
    assert_eq!(other.now().row().session, broken.row().session);
    assert!(alive(first));
}

#[test]
fn stalled_codex_setup_is_bounded_and_only_a_failed_greeting_blocks_new_starts() {
    for method in ["initialize", "thread/start"] {
        let rig = Rig::new(
            "stall",
            "300,600000,600000,15000,5000,3000,60000,300000,600",
        );
        let flag = rig.root.join("agent/block-setup");
        std::fs::write(&flag, method).unwrap();
        let mut view = rig.view();
        view.begin(&rig, "codex");
        view.send("1", "shop", true);
        let pid = rig.pid("blocked-pid");
        let other = |chat: &str, agent: &str| {
            let mut other = rig.view();
            let request = Request::New {
                chat: chat.into(),
                agent: agent.into(),
                folder: rig.root.join("work").to_string_lossy().into_owned(),
                settings: Settings::default(),
            };
            assert_eq!(other.ask(request), None);
            other.turn_to(chat);
            other
        };
        let mut live = other("second", "claude");
        live.send("2", "site", true);
        live.answered("site");
        let failed = |s: &Seen| {
            s.items
                .iter()
                .any(|i| matches!(&i.body, Body::Error(p) if p.text == "Codex didn't answer"))
        };
        let seen = view.till("setup error", failed);
        assert_eq!(seen.head.queue.len(), 1);
        assert_eq!(seen.head.queue[0].id, "1");
        assert!(!seen.head.queue[0].now);
        until("the hung process is gone", || !alive(pid));
        std::fs::remove_file(flag).unwrap();
        let mut retry = other("third", "codex");
        retry.send("3", "cart", true);
        if method == "initialize" {
            retry.till("cooldown", failed);
            assert_eq!(
                std::fs::read_to_string(rig.root.join("agent/setup-attempts"))
                    .unwrap()
                    .lines()
                    .count(),
                1
            );
        } else {
            retry.answered("cart");
        }
        live.send("4", "next", true);
        live.answered("next");
    }
}

#[test]
fn a_host_that_accepts_but_never_replays_cannot_strand_an_unwritten_message() {
    use std::io::Read;
    use std::os::unix::net::UnixListener;

    let mut rig = Rig::new(
        "replay",
        "300,600000,600000,15000,5000,3000,60000,300000,800",
    );
    let mut view = rig.view();
    view.begin(&rig, "claude");
    rig.crash();
    let socket = rig.home().host("abcd1234").unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    let (_, bridge) = agents::Agent::Claude.begin(
        &agents::Begin::New("first".into()),
        &Settings::default(),
        "/w/shop",
        vec![],
    );
    let db = rusqlite::Connection::open(rig.home().journal()).unwrap();
    let mut kept: serde_json::Value = db
        .query_row("SELECT data FROM chats WHERE id='c1'", [], |r| {
            r.get::<_, String>(0)
        })
        .map(|data| serde_json::from_str(&data).unwrap())
        .unwrap();
    kept["run"] = json!({"host":"abcd1234", "starting":true, "seen":0});
    kept["bridge"] = bridge.save();
    kept["talk"]["queue"] = json!([{"id":"m1", "text":"site", "now":true}]);
    db.execute("UPDATE chats SET data=?1 WHERE id='c1'", [kept.to_string()])
        .unwrap();
    drop(db);
    rig.again();
    let mut view = rig.view();
    view.watch();
    listener.set_nonblocking(true).unwrap();
    let mut link = None;
    until("the previous host was found", || {
        link = listener.accept().ok();
        link.is_some()
    });
    let (mut link, _) = link.unwrap();
    link.set_nonblocking(false).unwrap();
    link.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
    let answer = view.within(5, "a new host", |s| s.texts().contains(&"Done: site"));
    assert_eq!(answer.texts(), ["Done: site"]);
    assert!(answer.head.queue.is_empty());
    let mut commands = String::new();
    link.read_to_string(&mut commands).unwrap();
    assert!(commands.starts_with("after 0\n"));
    assert!(commands.contains("end "));
    assert!(!commands.contains("write "));
    std::fs::remove_file(socket).unwrap();
}

#[test]
fn old_threads_keep_their_opening_times_and_an_empty_one_waits_for_its_message() {
    let mut rig = Rig::new("old-list", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "first", true);
    view.answered("first");
    for id in ["c2", "c3"] {
        assert_eq!(
            view.ask(Request::New {
                chat: id.into(),
                agent: "codex".into(),
                folder: rig.root.join("work").to_string_lossy().into(),
                settings: Settings::default(),
            }),
            None
        );
    }
    view.turn_to("c2");
    view.send("2", "second", true);
    let second = view.answered_by("second", "codex").row().opened;
    let before = view.now().revision;
    rig.crash();
    // Simulate a thread left in the list for six months.
    let first = second - 180 * 86_400_000;
    rusqlite::Connection::open(rig.home().journal())
        .unwrap()
        .execute(
            "UPDATE chats SET data=json_set(data,'$.created',?1,'$.updated',?1) WHERE id='c1'",
            [i64::try_from(first).unwrap()],
        )
        .unwrap();
    rig.again();
    let mut view = rig.view();
    let rows = view.now();
    assert_eq!(rows.rows.len(), 2);
    assert!(rows.revision > before);
    assert_eq!(rows.row().opened, first);
    assert!(
        rows.rows
            .iter()
            .any(|r| r.chat == "c2" && r.opened == second)
    );
    view.watch();
    view.send("3", "again", true);
    let answer = view.answered_by("again", "claude");
    assert_eq!(answer.row().opened, first);
    assert_eq!(answer.changed_rows, [CHAT]);
    assert!(answer.revision > rows.revision);
    // The client had its acknowledgement for New before the engine went away.
    view.turn_to("c3");
    view.send("4", "late", true);
    view.answered("late");
    view.till("one more", |s| s.rows.len() == 3 && s.row().chat == "c3");
}

#[test]
fn broken_records_are_reserved_and_leave_the_other_threads_and_a_private_copy() {
    use rusqlite::Connection;
    use std::os::unix::fs::PermissionsExt;
    let mut rig = Rig::new("recover-db", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "shop", false);
    view.answered("shop");
    assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), None);
    rig.crash();
    let file = rig.home().journal();
    let copy = file.with_extension("broken.db");
    let db = Connection::open(&file).unwrap();
    db.execute_batch("
        UPDATE chats SET closed = NULL;
        INSERT INTO chats VALUES ('invalid', '{', NULL);
        INSERT INTO chats VALUES ('closed', '[]', 1);
        INSERT INTO chats SELECT 'other', json_set(data, '$.id', 'other', '$.agent', 'unknown'), NULL FROM chats WHERE id='c1';
        INSERT INTO chats SELECT 'wrong', data, NULL FROM chats WHERE id='c1';
        INSERT INTO chats SELECT 'partial', json_set(data, '$.id', 'partial'), NULL FROM chats WHERE id='c1';
        INSERT INTO items VALUES ('partial', 0, 'bad');
        INSERT INTO chats SELECT 'gap', json_set(data, '$.id', 'gap'), NULL FROM chats WHERE id='c1';
        INSERT INTO items SELECT 'gap', place + 1, data FROM items WHERE chat='c1';
    ").unwrap();
    rig.again();
    let mut view = rig.view();
    for chat in ["partial", "gap", "invalid", "closed", "wrong", "other"] {
        assert_eq!(
            view.ask(Request::Watch { chat: chat.into() }),
            Some(Refusal::NoChat),
            "{chat}"
        );
        assert_eq!(
            view.ask(Request::Reopen { chat: chat.into() }),
            Some(Refusal::NoChat),
            "{chat}"
        );
        assert_eq!(
            view.ask(Request::New {
                chat: chat.into(),
                agent: "claude".into(),
                folder: "shop".into(),
                settings: Settings::default(),
            }),
            Some(Refusal::Exists),
            "{chat}"
        );
    }
    view.watch();
    assert_eq!(view.answered("shop").rows.len(), 1);
    view.send("2", "site", false);
    view.answered("site");
    let saved = std::fs::read(&copy).unwrap();
    assert_eq!(
        std::fs::metadata(&copy).unwrap().permissions().mode() & 0o077,
        0
    );
    let snapshot = Connection::open(&copy).unwrap();
    let count = |db: &Connection| {
        db.query_row("SELECT count(*) FROM chats", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(count(&db), 7);
    assert_eq!(count(&snapshot), 7);
    for conn in [&db, &snapshot] {
        assert_eq!(
            conn.query_row("SELECT data FROM items WHERE chat='partial'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
            "bad"
        );
        assert_eq!(
            conn.query_row("SELECT closed FROM chats WHERE id='closed'", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    view.answered("site");
    assert_eq!(std::fs::read(copy).unwrap(), saved);
}

#[test]
fn language_follows_the_command_across_windows_and_restarts() {
    let mut rig = Rig::new("language", USUAL);
    let mut first = rig.view();
    let second = rig.view();
    let command = |rig: &Rig, args: &[&str]| {
        let out = Rig::command(&rig.root, USUAL)
            .arg("lang")
            .args(args)
            .output()
            .unwrap();
        if out.status.success() {
            Ok(String::from_utf8(out.stdout).unwrap().trim().to_owned())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    };
    let read = |rig: &Rig| command(rig, &[]).unwrap();
    let request = |lang, initial| Request::Language {
        version: VERSION,
        choice: Some(lang),
        initial,
    };
    assert_eq!(read(&rig), "auto");
    assert_eq!(first.ask(request(Language::Ru, true)), None);
    second.till("import", |s| s.language == Some(Language::Ru));
    assert_eq!(read(&rig), "ru");
    assert_eq!(command(&rig, &["en"]).unwrap(), "en");
    for view in [&first, &second] {
        view.till("English", |s| s.language == Some(Language::En));
    }
    assert!(command(&rig, &["other"]).is_err());
    assert!(command(&rig, &["auto", "en"]).is_err());
    assert_eq!(read(&rig), "en");
    rig.crash();
    assert_eq!(read(&rig), "en");
    assert_eq!(command(&rig, &["auto"]).unwrap(), "auto");
    rig.again();
    let mut reopened = rig.view();
    assert_eq!(reopened.ask(request(Language::Ru, true)), None);
    assert_eq!(reopened.now().language, Some(Language::Auto));
    assert_eq!(reopened.ask(request(Language::Ru, false)), None);
    assert_eq!(read(&rig), "ru");
}

#[test]
fn claude_receives_each_answer_under_the_full_question_it_asked() {
    let rig = Rig::new("questions", USUAL);
    std::fs::write(rig.root.join("agent/extra-questions"), "").unwrap();
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "question", false);
    let seen = view.till("three questions", |s| s.head.status == Status::Blocked);
    let AskWhat::Questions { questions } = &seen.head.asks[0].what else {
        panic!("expected questions")
    };
    let answers = questions
        .iter()
        .map(|question| {
            let choices = match question.text.as_str() {
                "Which colour?" => vec!["blue".into()],
                "Which days?" => vec!["Monday".into(), "Tuesday".into()],
                "Which city?" => vec!["Oslo".into()],
                other => panic!("unexpected question {other}"),
            };
            (question.id.clone(), choices)
        })
        .collect();
    view.answer(Answer::Chosen(answers));
    assert_eq!(
        view.answered("question").texts(),
        [
            "Colour: blue\nDays: Monday, Tuesday\nCity: Oslo",
            "Done: question"
        ]
    );
}

#[test]
fn claudes_working_context_and_automatic_model_survive_a_return() {
    let mut rig = Rig::new("working-window", USUAL);
    std::fs::write(rig.root.join("agent/working-window"), "").unwrap();
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "shop", false);
    view.answered("shop");
    let usage = |s: &Seen| s.head.context == Some((51000, 400000));
    let first = view.till("next working context", usage);
    assert_eq!(first.head.model.as_deref(), Some("big[1m]"));
    assert_eq!(first.row().settings.model, None);
    assert_eq!(view.ask(Request::Seen { chat: CHAT.into() }), None);
    rig.crash();
    rig.again();
    let mut restored = rig.view();
    restored.watch();
    assert_eq!(restored.now().head.context, first.head.context);
    let pass = |agent: &str, id: &str, text: &str, settings: Settings| Request::Pass {
        chat: CHAT.into(),
        message: Message {
            id: id.into(),
            text: text.into(),
            ..Default::default()
        },
        next: NextAgent {
            agent: agent.into(),
            settings,
        },
    };
    assert_eq!(
        restored.ask(pass("codex", "2", "site", Settings::default())),
        None
    );
    let second = restored.answered_by("site", "codex");
    let previous = second.row().others["claude"].clone();
    assert_eq!(previous.model, None);
    assert_ne!(second.head.context, first.head.context);
    assert_eq!(restored.ask(pass("claude", "3", "again", previous)), None);
    restored.answered_by("again", "claude");
    let returned = restored.till("working context after resume", usage);
    assert_eq!(returned.row().settings.model, None);
    assert_eq!(returned.row().session, first.row().session);
    assert_eq!(returned.head.model, first.head.model);
}

#[test]
fn changing_agent_rolls_back_a_rejected_turn_and_retries_after_restart() {
    let mut rig = Rig::new("pass-rejected", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("u1", "shop", true);
    view.answered("shop");
    let original = view
        .till("original session", |s| {
            s.row().session.is_some() && s.row().status == Status::Idle
        })
        .row()
        .session
        .clone();
    let request = || Request::Pass {
        chat: CHAT.into(),
        message: Message {
            id: "u2".into(),
            text: "site".into(),
            ..Default::default()
        },
        next: NextAgent {
            agent: "codex".into(),
            ..Default::default()
        },
    };
    std::fs::write(rig.root.join("agent/refuse-once"), "").unwrap();
    assert_eq!(view.ask(request()), None);
    let failed = view.till("rejected turn", |s| {
        s.items
            .iter()
            .any(|i| matches!(&i.body,Body::Error(p) if p.text.contains("refused before")))
    });
    assert_eq!(failed.row().agent, "claude");
    assert_eq!(failed.row().session, original);
    assert_eq!(failed.texts(), ["Done: shop"]);
    assert!(failed.said("u2").is_none());
    assert_eq!(failed.head.queue.len(), 1);
    assert!(!failed.head.queue[0].now);
    rig.crash();
    rig.again();
    view = rig.view();
    view.watch();
    assert_eq!(view.now().row().session, original);
    assert_eq!(
        view.ask(Request::Unqueue {
            chat: CHAT.into(),
            message: "u2".into()
        }),
        None
    );
    assert_eq!(view.ask(request()), None);
    let accepted = view.answered_by("site", "codex");
    assert_eq!(accepted.texts(), ["Done: shop", "Done: site"]);
    assert_eq!(accepted.row().agent, "codex");
    assert_eq!(
        accepted.said("u2").unwrap().transition.as_deref(),
        Some(&("claude".into(), "codex".into()))
    );
}

fn unavailable_session(first: &str, missing: bool) {
    let second = if first == "claude" { "codex" } else { "claude" };
    let mut rig = Rig::new(&format!("record-{first}-{missing}"), USUAL);
    let mut view = rig.view();
    view.begin(&rig, first);
    view.send("u1", "shop", true);
    view.answered("shop");
    let original = view
        .till("original session", |s| {
            s.row().session.is_some() && s.row().status == Status::Idle
        })
        .row()
        .session
        .clone()
        .unwrap();
    let pass = |agent: &str, id: &str, text: &str| Request::Pass {
        chat: CHAT.into(),
        message: Message {
            id: id.into(),
            text: text.into(),
            ..Default::default()
        },
        next: NextAgent {
            agent: agent.into(),
            ..Default::default()
        },
    };
    assert_eq!(view.ask(pass(second, "u2", "site")), None);
    view.answered_by("site", second);
    rig.crash();
    let home = rig.root.join("agent");
    if missing {
        std::fs::remove_file(home.join(&original)).unwrap();
    } else {
        std::fs::write(home.join("unreadable"), "").unwrap();
    }
    rig.again();
    view = rig.view();
    view.watch();
    assert_eq!(view.ask(pass(first, "u3", "again")), None);
    let failed = view.till("session notice", |s| {
        s.items.iter().any(
            |i| matches!(&i.body,Body::Note(Note::SessionUnavailable{missing:m,..}) if *m==missing),
        ) && s.head.queue.first().is_some_and(|m| !m.now)
    });
    assert_eq!(failed.texts(), ["Done: shop", "Done: site"]);
    assert_eq!(failed.row().agent, second);
    if !missing {
        std::fs::remove_file(home.join("unreadable")).unwrap();
    }
    assert_eq!(
        view.ask(Request::Unqueue {
            chat: CHAT.into(),
            message: "u3".into()
        }),
        None
    );
    assert_eq!(view.ask(pass(first, "u3", "again")), None);
    let final_state = view.answered_by("again", first);
    assert_eq!(
        final_state.texts(),
        ["Done: shop", "Done: site", "Done: again"]
    );
    assert_eq!(
        final_state.row().session.as_deref().unwrap() != original,
        missing
    );
    let summary = std::fs::read_to_string(home.join("retelling")).unwrap();
    assert_eq!(summary.contains("Done: shop"), missing);
    assert!(summary.contains("Done: site"));
}

#[test]
fn changing_agent_after_claude_loses_the_session() {
    unavailable_session("claude", true)
}
#[test]
fn changing_agent_after_codex_loses_the_session() {
    unavailable_session("codex", true)
}
#[test]
fn changing_agent_after_a_read_error_keeps_the_session() {
    unavailable_session("codex", false)
}

fn millis() -> Time {
    let now = std::time::SystemTime::now();
    let since = now.duration_since(std::time::UNIX_EPOCH).unwrap();
    since.as_millis() as Time
}

fn counted(to: usize) -> String {
    let words: Vec<String> = (1..=to).map(|n| n.to_string()).collect();
    words.join(" ")
}

with_each! {
    a_message_is_answered_word_by_word(rig, view, USUAL) {
        view.send("u1", "count 100 steps", true);
        let working = view.till("words", |s| s.texts().first().is_some_and(|t| t.len() > 20));
        assert_eq!(working.row().status, Status::Working);
        let seen = view.answered("count 100 steps");
        assert_eq!(seen.texts(), [&counted(100), "Done: count 100 steps"]);
        let steps = seen.steps();
        assert_eq!((steps.len(), steps[2].out.as_str(), steps[2].state), (3, "file2", StepState::Done));
        assert_eq!(seen.said("u1").unwrap().reached, Reached::Taken);
        // It grew before the eyes, and not with an update for every word.
        assert!((5..90).contains(&seen.updates), "{} updates", seen.updates);
        let row = view.till("the row", |s| s.row().status == Status::Idle).row().clone();
        assert_eq!((row.title.words(), row.line.as_str()), (Some("count 100 steps"), "Done: count 100 steps"));
        // Another window has the same.
        let mut other = rig.view();
        other.watch();
        let other = other.now();
        assert_eq!((other.items, other.head), (seen.items, seen.head));
        assert_eq!(other.agents.len(),16);
        assert!(other.agents[..2].iter().all(|a|a.installed));
        assert!(other.agents[2..].iter().all(|a|a.acp.is_some()));
    }

    a_row_says_how_it_ended_and_who_has_not_seen_it(rig, view, USUAL) {
        let row = view.now().row().clone();
        assert_eq!((row.ended, row.unread, row.going.is_some()),
            (Ended::No, false, false));
        assert!(row.opened > 0);
        view.send("u1", "question", true);
        view.till("what it asks", |s| s.row().line == "Which colour?" && !s.row().unread);
        view.answer(Answer::Chosen(BTreeMap::from([("0".into(), vec!["blue".into()])])));
        view.till("unread", |s| s.row().unread && s.row().ended == Ended::Done);
        assert_eq!(view.ask(Request::Seen { chat: CHAT.into() }), None);
        let read = view.till("read", |s| !s.row().unread);
        // The row is restored before the conversation is opened, even after a crash.
        let restart = |rig: &mut Rig, before: &Row| {
            rig.crash();
            rig.again();
            let mut view = rig.view();
            let saved = view.till("rows", |s| !s.rows.is_empty());
            assert!(saved.items.is_empty());
            let row = saved.row();
            assert_eq!((row.ended, row.unread, &row.line), (before.ended, before.unread, &before.line));
            view.watch();
            view
        };
        view = restart(&mut rig, read.row());
        // What the person stopped needs nobody's eyes; what broke off does.
        view.send("u2", "count 500", true);
        // The row names the turn to stop, and it comes apart from the conversation.
        view.till("words", |s| s.row().status == Status::Working && s.row().turn == 2);
        view.stop();
        let stopped = view.till("stopped", |s| s.row().ended == Ended::Stopped && !s.row().unread);
        view = restart(&mut rig, stopped.row());
        view.send("u3", "limit", true);
        let broken = view.till("broken", |s| s.row().ended == Ended::Broken && s.row().unread);
        view = restart(&mut rig, broken.row());
        view.send("u4", "back", true);
        view.till("in the background", |s| s.row().going.is_some() && s.row().status == Status::Idle);
    }

    it_asks_and_goes_on_with_the_answer(rig, view, USUAL) {
        view.send("u1", "ask", true);
        view.till("a question", |s| s.head.status == Status::Blocked && s.row().status == Status::Blocked);
        view.answer(Answer::Allow);
        assert_eq!(view.answered("ask").texts()[0], "Answer: yes");
        view.send("u2", "question", true);
        view.till("a question", |s| s.head.status == Status::Blocked);
        view.answer(Answer::Chosen(BTreeMap::from([("0".into(), vec!["blue".into()])])));
        view.till("the answer", |s| s.texts().contains(&"Colour: blue"));
        // Words of a refusal reach the agent, as a message if there is no other way.
        view.send("u3", "ask again", false);
        view.till("a question", |s| s.head.status == Status::Blocked);
        view.answer(Answer::Deny("papaya".into()));
        view.answered("ask again");
        view.send("u4", "recall", true);
        let seen = view.answered("recall");
        assert!(seen.texts().iter().any(|t| t.contains("papaya")), "{:?}", seen.texts());
    }

    a_turn_is_stopped_and_the_queue_waits_for_the_person(rig, view, USUAL) {
        view.send("u1", "count 5000 every 10", true);
        view.send("u2", "after", false);
        view.till("words", |s| !s.texts().is_empty());
        view.stop();
        let seen = view.till("the end", |s| s.head.status == Status::Idle);
        assert!(matches!(seen.items.last().unwrap().body, Body::Note(Note::Stopped)));
        assert!(seen.texts()[0].len() < 1000);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(view.now().head.queue.len(), 1);
        // The same agent goes on.
        let agent = rig.agent();
        view.send("u3", "more", true);
        view.answered("more");
        view.answered("after");
        assert_eq!(rig.agent(), agent);
        assert_eq!(view.now().head.queue.len(), 0);
    }

    the_queue_goes_one_by_one_and_can_be_changed(rig, view, USUAL) {
        view.send("u1", "count 60 every 5", true);
        for id in ["a", "b", "c", "d"] {
            view.send(id, id, false);
        }
        // A client that lost its engine sends once more.
        view.send("d", "d", false);
        let chat = || CHAT.to_owned();
        view.ask(Request::Unqueue { chat: chat(), message: "b".into() });
        view.ask(Request::Reorder { chat: chat(), message: "d".into(), place: 0 });
        let seen = view.answered("c");
        assert_eq!(seen.texts()[1..], ["Done: count 60 every 5", "Done: d", "Done: a", "Done: c"]);
        assert!(!seen.said("a").unwrap().mid);
    }

    a_message_joins_the_turn(rig, view, USUAL) {
        view.send("u1", "count 60 every 5", true);
        view.till("words", |s| !s.texts().is_empty());
        view.send("u2", "and this", true);
        let seen = view.answered("count 60 every 5");
        let said = seen.said("u2").unwrap();
        assert_eq!((said.mid, said.reached), (true, Reached::Taken));
        assert_eq!(seen.texts().len(), 2, "one turn");
    }

    an_answer_goes_on_over_crashes_of_the_engine(rig, view, USUAL) {
        view.send("u1", "count 400 every 5", true);
        view.send("u2", "after", false);
        let agent = rig.agent();
        for n in 1..5 {
            let words = view.till("words", |s| s.texts().first().is_some_and(|t| t.len() > n * 200));
            rig.crash();
            // It speaks on while there is no engine.
            std::thread::sleep(Duration::from_millis(100));
            rig.again();
            view = rig.view();
            view.watch();
            let after = view.till("what was said", |s| {
                s.texts().first().is_some_and(|t| t.len() > words.texts()[0].len())
            });
            assert!(counted(400).starts_with(after.texts()[0]), "{}", after.texts()[0]);
        }
        let seen = view.answered("after");
        assert_eq!(seen.texts(), [&counted(400), "Done: count 400 every 5", "Done: after"]);
        assert_eq!((seen.items.len(), rig.agent()), (5, agent));
        assert!(seen.problem().is_none());
    }

    a_question_outlives_the_engine(rig, view, USUAL) {
        let db=rusqlite::Connection::open(rig.home().journal()).unwrap();
        view.send("u1", "ask", true);
        let asked=view.till("a question", |s| s.head.status == Status::Blocked);
        // Before the window can act, even an independent reader must see
        // the question in the last committed version. No host replay needed.
        let saved:String=db.query_row("SELECT data FROM chats WHERE id=?1",[CHAT],|row|row.get(0)).unwrap();
        let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
        let mut questions=saved["talk"]["asks"].clone();
        // The journal keeps the provider id and its public identity together.
        let rpc=questions[0]["id"].as_str().unwrap();
        questions[0]["id"]=saved["run"]["questions"][rpc].clone();
        assert_eq!(questions,json!(asked.head.asks));
        drop(db);
        rig.crash();
        rig.again();
        view = rig.view();
        view.watch();
        assert_eq!(view.now().head.asks, asked.head.asks);
        view.answer(Answer::Allow);
        assert_eq!(view.answered("ask").texts(), ["Answer: yes", "Done: ask"]);
    }

    a_receipt_for_settings_or_a_queued_message_already_survives_a_crash(rig, view, USUAL) {
        view.send("1", "ask", true);
        let asked = view.till("question", |s| s.head.status == Status::Blocked);
        let process = rig.agent();
        view.send("2", "check cart", false);
        rig.crash();
        rig.again();
        view = rig.view();
        view.watch();
        let same = view.till("still blocked", |s| s.head.status == Status::Blocked);
        assert_eq!(same.head.asks, asked.head.asks);
        assert_eq!(same.head.queue.len(), 1);
        assert_eq!(same.head.queue[0].text, "check cart");
        assert!(!same.head.queue[0].now);
        assert_eq!(rig.agent(), process);
        let settings = Settings {effort: Some("high".into()), ..Default::default()};
        assert_eq!(view.ask(Request::Set { chat: CHAT.into(), settings:settings.clone() }),None);
        rig.crash();
        rig.again();
        view = rig.view();
        view.watch();
        let saved = view.till("after settings", |s| s.head.status == Status::Blocked);
        assert_eq!(saved.row().settings.effort, settings.effort);
        assert_eq!(saved.head.asks, asked.head.asks);
        assert_eq!(saved.head.queue, same.head.queue);
        view.answer(Answer::Allow);
        let done = view.answered("check cart");
        rig.crash();
        rig.again();
        view = rig.view();
        view.watch();
        let final_view = view.answered("check cart");
        assert_eq!(final_view.items, done.items);
        assert!(final_view.head.queue.is_empty());
        assert_eq!(final_view.texts(), ["Answer: yes", "Done: ask", "Done: check cart"]);
    }

    what_was_said_is_there_when_all_has_crashed(rig, view, USUAL) {
        view.send("u1", "count 3000 every 5", true);
        view.send("u2", "after", false);
        view.till("words", |s| s.texts().first().is_some_and(|t| t.len() > 100));
        // A growing answer is saved every second, later on a busy machine.
        let db = rusqlite::Connection::open(rig.home().journal()).unwrap();
        until("the growing answer is saved", || {
            let find = "SELECT EXISTS(SELECT 1 FROM items WHERE chat=?1 AND instr(data, ?2)>0)";
            db.query_row(find, [CHAT, counted(100).as_str()], |r| r.get(0)).unwrap()
        });
        drop(db);
        rig.crash();
        // The host too: as after a crash of the computer.
        unsafe { libc::kill(parent(rig.agent()), libc::SIGKILL) };
        rig.again();
        view = rig.view();
        view.watch();
        let seen = view.till("the end", |s| s.head.status == Status::Idle);
        assert_eq!(seen.problem().unwrap().why, Why::Restarted);
        assert!(seen.texts()[0].len() > 100 && counted(3000).starts_with(seen.texts()[0]));
        assert_eq!(seen.head.queue.len(), 1);
        // The same conversation, with another agent process.
        view.send("u3", "recall", true);
        let seen = view.answered("recall");
        assert!(seen.texts().iter().any(|t| t.starts_with("count 3000 every 5")), "{:?}", seen.texts());
    }

    an_agent_that_crashed_tells_why_and_is_started_again(rig, view, USUAL) {
        view.send("u1", "count 10 crash", true);
        view.send("u2", "after", false);
        let seen = view.till("the end", |s| s.problem().is_some());
        assert_eq!(seen.problem().unwrap(), &Problem { why: Why::Gone, text: "out of luck".into() });
        assert_eq!(seen.head.queue.len(), 1);
        view.send("u3", "recall", true);
        let seen = view.answered("recall");
        assert!(seen.texts().contains(&"count 10 crash"), "{:?}", seen.texts());
    }

    an_agent_lost_with_its_output_still_open_is_noticed_and_its_shell_ends(rig, view, USUAL) {
        view.send("u1", "shell deaf", true);
        view.till("words", |s| !s.texts().is_empty());
        let (agent,shell) = (rig.agent(),rig.pid("shell"));
        assert!(alive(agent) && alive(shell));
        // The child's own process group and inherited pipes outlive the agent.
        // Leave it visible for one scan before simulating an external kill.
        std::thread::sleep(Duration::from_millis(1600));
        let at = Instant::now();
        assert!(alive(agent));
        assert_eq!(unsafe {libc::kill(agent, libc::SIGKILL)}, 0);
        let seen = view.till("the crash", |s| s.problem().is_some());
        assert_eq!(seen.problem().unwrap().why, Why::Gone);
        until("the child ends", || !alive(shell));
        assert!(at.elapsed()<Duration::from_secs(8));
        view.send("u2", "more", true);
        view.answered("more");
    }

    one_that_does_not_hear_a_stop_is_ended_with_all_it_started(rig, view, USUAL) {
        view.send("u1", "shell deaf", true);
        view.till("words", |s| !s.texts().is_empty());
        let (agent, shell) = (rig.agent(), rig.pid("shell"));
        assert!(alive(agent) && alive(shell));
        view.stop();
        let seen = view.till("the end", |s| s.head.status == Status::Idle);
        assert!(!alive(agent));
        until("the shell ends", || !alive(shell));
        assert!(seen.items.iter().any(|i| matches!(i.body, Body::Note(Note::Stopped))));
        assert!(seen.problem().is_none());
        view.send("u2", "more", true);
        view.answered("more");
    }

    an_unwatched_chat_reads_the_journal_again_after_the_idle_host_ends(rig, view, "300,250,600000") {
        view.send("1", "shop", true);
        view.answered("shop");
        let agent=rig.agent();
        drop(view);
        until("the idle host has left",|| !alive(agent) && rig.hosts()==0);
        // Change just the saved answer to distinguish a reload from a cache hit.
        let db=rusqlite::Connection::open(rig.home().journal()).unwrap();
        assert_eq!(db.execute("UPDATE items SET data=replace(data,'Done: shop','Done: site') WHERE chat='c1' AND instr(data,'Done: shop')>0",[]).unwrap(),1);
        let mut again=rig.view();
        again.watch();
        assert_eq!(again.answered("site").texts(),["Done: site"]);
        assert_eq!(rig.hosts(),0);
    }

    only_four_idle_agents_stay_ready_alongside_live_work(rig, view, USUAL) {
        view.send("u1","back",true);
        let agent = view.answered("back").row().agent.clone();
        let working = rig.agent();
        let mut idle = vec![];
        for n in 2..=6 {
            let chat = format!("c{n}");
            let request = Request::New {chat:chat.clone(),agent:agent.clone(),folder:rig.root.join("work").to_string_lossy().into_owned(), settings:Settings::default()};
            assert_eq!(view.ask(request),None);
            view.turn_to(&chat);
            let text = format!("item {n}");
            view.send(&format!("u{n}"),&text,true);
            view.answered(&text);
            idle.push(rig.agent());
        }
        until("only the oldest has left",|| !alive(idle[0]));
        assert!(alive(working) && idle[1..].iter().all(|&pid| alive(pid)));
        view.turn_to("c2");
        view.send("again","recall",true);
        assert!(view.answered("recall").texts().contains(&"item 2"));
        until("another one makes room",|| !alive(idle[1]));
        assert!(alive(working));
        view.turn_to(CHAT);
        let job=view.till("background job",|s|!s.head.jobs.is_empty()).head.jobs[0].id.clone();
        assert_eq!(view.ask(Request::StopJob {chat:CHAT.into(),job}),None);
        view.till("job done",|s|s.head.jobs.is_empty());
    }

    one_with_nothing_to_do_is_ended_and_goes_on_later(rig, view, "300,200,600000") {
        view.send("u1", "hello", true);
        view.answered("hello");
        let agent = rig.agent();
        until("it ends", || !alive(agent) && rig.hosts() == 0);
        assert!(view.now().problem().is_none());
        view.send("u2", "recall", true);
        assert!(view.answered("recall").texts().contains(&"hello"));
        // A command in the background is something to do.
        view.send("u3", "back", true);
        view.answered("back");
        let agent = rig.agent();
        std::thread::sleep(Duration::from_millis(500));
        assert!(alive(agent));
        let job = view.now().head.jobs[0].id.clone();
        view.ask(Request::StopJob { chat: CHAT.into(), job });
        let seen = view.till("the job ends", |s| s.head.jobs.is_empty());
        assert_eq!(seen.steps()[0].state, StepState::Stopped);
        until("it ends", || !alive(agent));
    }

    an_empty_chat_has_nothing_to_compact(rig, view, USUAL) {
        let message = Message { id: "c".into(), text: COMPACT.into(), ..Message::default() };
        let request = Request::Send { chat: CHAT.into(), message, now: true };
        assert_eq!(view.ask(request), Some(Refusal::NothingToCompact));
        assert!(view.now().head.queue.is_empty());
        view.send("u", "hello", true);
        view.answered("hello");
    }

    changing_agent_in_one_chat_and_returning_after_restart(rig,view,USUAL){
        let first=view.now().row().agent.clone();
        let other=if first=="codex"{"claude"}else{"codex"};
        let pass=|agent:&str,id:&str,text:&str| Request::Pass{
            chat:CHAT.into(),message:Message{id:id.into(),text:text.into(),..Default::default()},
            next:NextAgent{agent:agent.into(),settings:Settings{access:Some(Access::Full),..Default::default()}},
        };
        view.send("u1","shop",true);
        view.answered("shop");
        let row=view.till("original session",|s|s.row().session.is_some() && s.row().status==Status::Idle).row().clone();
        assert_eq!(view.ask(pass("absent","bad","bad")),Some(Refusal::NoAgent));
        assert_eq!(view.ask(pass(other,"u2","site")),None);
        view.answered("site");
        let two=view.till("destination agent",|s|s.row().agent==other && s.row().session.is_some());
        assert_eq!(two.row().agent,other);
        assert_eq!(two.row().settings.access,Some(Access::Ask));
        assert_eq!(two.row().title,row.title);
        assert_eq!(two.row().opened,row.opened);
        assert_eq!(two.said("u2").unwrap().text,"site");
        assert_eq!(two.said("u2").unwrap().transition.as_deref(),Some(&(first.clone(),other.into())));
        assert!(two.said("u1").unwrap().transition.is_none());
        let context=||std::fs::read_to_string(rig.root.join("agent/retelling")).unwrap();
        assert!(context().contains("Done: shop"));
        assert_eq!(view.ask(pass(other,"u2","site")),None);
        rig.crash();
        rig.again();
        view=rig.view();
        view.watch();
        assert_eq!(view.ask(pass(&first,"u3","again")),None);
        view.answered("again");
        let three=view.till("returning agent",|s|s.row().agent==first && s.row().session.is_some());
        assert_eq!(three.texts(),["Done: shop","Done: site","Done: again"]);
        assert_eq!(three.row().session,row.session);
        assert_eq!(three.row().agent,first);
        let text=std::fs::read_to_string(rig.root.join("agent/retelling")).unwrap();
        assert!(text.contains("Done: site")&&!text.contains("Done: shop"),"{text}");
    }

    changing_agent_copies_or_rewrites_only_the_kept_parts(rig,view,USUAL){
        let first=view.now().row().agent.clone();
        let other=if first=="codex"{"claude"}else{"codex"};
        view.send("u1","shop",true);
        view.answered("shop");
        view.send("u2","later",true);
        view.answered("later");
        assert_eq!(view.ask(Request::Pass{
            chat:CHAT.into(),message:Message{id:"u3".into(),text:"site".into(),..Default::default()},
            next:NextAgent{agent:other.into(),..Default::default()},
        }),None);
        view.answered("site");
        assert_eq!(view.copy("branch",Some("u3")),None);
        view.turn_to("branch");
        view.send("copy","inspect",true);
        let copy=view.answered("inspect");
        assert_eq!(copy.row().agent,first);
        assert_eq!(copy.texts(),["Done: shop","Done: later","Done: inspect"]);
        view.turn_to(CHAT);
        assert_eq!(view.rewrite("u2","u4","different"),None);
        view.answered("different");
        // Updates reach the feed just before the corresponding list packet.
        let revised=view.till("revised row", |s| s.row().line=="Done: different" && s.row().session.is_some());
        assert_eq!(revised.row().agent,other);
        assert_eq!(revised.texts(),["Done: shop","Done: different"]);
        assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), None);
        rig.crash();
        rig.again();
        let mut restored = rig.view();
        assert_eq!(restored.ask(Request::Reopen { chat: CHAT.into() }), None);
        restored.watch();
        let reopened = restored.answered("different");
        assert_eq!(reopened.items, revised.items);
        assert_eq!(reopened.row().session, revised.row().session);
        assert_eq!(reopened.row().agent, revised.row().agent);
        let text=std::fs::read_to_string(rig.root.join("agent/retelling")).unwrap();
        assert!(text.contains("Done: shop")&&!text.contains("Done: later")&&!text.contains("Done: site"),"{text}");
    }

    send_now_interrupts_only_for_the_queued_recipient(rig,view,USUAL){
        let first=view.now().row().agent.clone();
        let other=if first=="codex"{"claude"}else{"codex"};
        view.send("u1","count 5000 every 10",true);
        let turn=view.till("busy",|s|!s.texts().is_empty() && s.row().turn>0).row().turn;
        assert_eq!(view.ask(Request::Pass{chat:CHAT.into(),message:Message{id:"u2".into(),text:"site".into(),..Default::default()},next:NextAgent{agent:other.into(),..Default::default()}}),None);
        view.till("the other agent",|s|s.row().recipients.get("u2").is_some_and(|r|r.agent==other));
        let send=|turn,target| Request::Deliver{chat:CHAT.into(),message:"u2".into(),turn,target};
        assert_eq!(view.ask(send(turn,None)),Some(Refusal::Over));
        assert_eq!(view.ask(send(turn+1,Some(other.into()))),Some(Refusal::Over));
        assert_eq!(view.now().head.queue.len(),1);
        assert_eq!(view.ask(send(turn,Some(other.into()))),None);
        let done=view.answered_by("site",other);
        assert!(done.items.iter().any(|i|matches!(i.body,Body::Note(Note::Stopped))));
        assert_eq!(done.items.iter().filter(|i|i.id=="u2").count(),1);
        assert!(done.head.queue.is_empty());
        assert!(view.ask(send(turn,Some(other.into()))).is_some());
    }

    changing_agent_after_a_limit_but_not_after_a_manual_stop(rig,view,USUAL){
        let first=view.now().row().agent.clone();
        let other=if first=="codex"{"claude"}else{"codex"};
        let next=|id:&str|Request::Pass{
            chat:CHAT.into(),message:Message{id:id.into(),text:"site".into(),..Default::default()},
            next:NextAgent{agent:other.into(),..Default::default()},
        };
        view.send("u1","count 5000 every 10",true);
        view.till("busy",|s|!s.texts().is_empty() && s.row().turn>0);
        assert_eq!(view.ask(next("u2")),None);
        view.stop();
        let stopped=view.till("stopped",|s|s.head.status==Status::Idle && matches!(s.items.last().map(|i|&i.body),Some(Body::Note(Note::Stopped))));
        assert_eq!(stopped.head.queue.len(),1);
        assert!(!stopped.head.queue[0].now);
        assert_eq!(stopped.row().agent,first);
        assert_eq!(view.ask(Request::Unqueue{chat:CHAT.into(),message:"u2".into()}),None);
        view.send("u3","count 60 every 5 limit",true);
        view.till("going",|s|s.head.status==Status::Working);
        assert_eq!(view.ask(next("u4")),None);
        let done=view.answered_by("site",other);
        assert!(done.items.iter().any(|i| matches!(i.body,Body::Error(Problem{why:Why::Limit{..},..}))));
        assert_eq!(done.row().agent,other);
    }

    changing_agent_before_any_turn_needs_no_summary_or_mark(rig,view,USUAL){
        let agent=if view.now().row().agent=="codex"{"claude"}else{"codex"};
        let message=Message{id:"first".into(),text:"shop".into(),..Default::default()};
        let next=NextAgent{agent:agent.into(),..Default::default()};
        assert_eq!(view.ask(Request::Pass{chat:CHAT.into(),message,next}),None);
        let first=view.answered_by("shop",agent);
        assert_eq!(first.row().agent,agent);
        assert!(first.said("first").unwrap().transition.is_none());
        assert!(!rig.root.join("agent/retelling").exists());
    }

    changing_agent_waits_for_the_turn(rig,view,USUAL){
        let first=view.now().row().agent.clone();
        let other=if first=="codex"{"claude"}else{"codex"};
        view.send("u1","count 60 every 5",true);
        view.till("words",|s|!s.texts().is_empty());
        assert_eq!(view.ask(Request::Pass{
            chat:CHAT.into(),message:Message{id:"u2".into(),text:"site".into(),now:true,..Default::default()},
            next:NextAgent{agent:other.into(),..Default::default()},
        }),None);
        let seen=view.answered_by("site",other);
        assert_eq!(seen.row().agent,other);
        assert!(!seen.said("u2").unwrap().mid);
        assert_eq!(seen.texts()[1..],["Done: count 60 every 5","Done: site"]);
    }

    failed_start_is_private_to_the_window_that_asked_and_does_not_create_a_row(rig, view, USUAL) {
        let mut other = rig.view();
        let agent = view.now().row().agent.clone();
        let folder = rig.root.join("removed").to_string_lossy().into_owned();
        assert_eq!(view.ask(Request::Ahead {
            chat: "draft".into(), folder: folder.clone(), agent: agent.clone(), settings: Settings::default(),
        }), None);
        let seen = view.till("startup error", |s| !s.failed_starts.is_empty());
        assert_eq!(seen.failed_starts, [("draft".into(), Problem { why: Why::NoFolder, text: folder.clone() })]);
        assert_eq!(seen.rows.len(), 1);
        other.watch();
        assert!(other.now().failed_starts.is_empty());
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(view.ask(Request::New {
            chat: "draft".into(), folder, agent, settings: Settings::default(),
        }), None);
        view.turn_to("draft");
        view.send("1", "ready", true);
        let seen = view.answered("ready");
        assert!(seen.problem().is_none());
    }

    an_agent_starts_before_the_first_message(rig, view, USUAL) {
        let agent = view.now().row().agent.clone();
        let folder = rig.root.join("work").to_string_lossy().into_owned();
        let ahead = |chat: &str| Request::Ahead {
            chat: chat.into(),
            agent: agent.clone(),
            folder: folder.clone(),
            settings: Settings::default(),
        };
        let gone = |pid: i32| until("it ends", || !alive(pid));
        assert_eq!(view.ask(ahead("n1")), None);
        let first = rig.agent();
        // The last one that was asked for is the only one, and no list has it.
        std::fs::remove_file(rig.root.join("agent/pid")).unwrap();
        assert_eq!(view.ask(ahead("n2")), None);
        // Promotion must keep the same process, even on a busy runner.
        let second = rig.agent();
        assert_ne!(first, second);
        assert_eq!(view.now().rows.len(), 1);
        let new = Request::New {
            chat: "n2".into(),
            agent: agent.clone(),
            folder: folder.clone(),
            settings: Settings::default(),
        };
        assert_eq!(view.ask(new), None);
        view.turn_to("n2");
        view.send("u1", "hello", true);
        view.answered("hello");
        assert_eq!((rig.agent(), view.now().rows.len()), (second, 2));
        gone(first);
    }

    // Only the expiry test needs a short lease. Its clock starts when the
    // request arrives, before the host and agent have had any CPU time.
    an_unused_ahead_agent_expires(rig, view, "300,600000,600000,15000,5000,3000,60000,2500") {
        view.send("u1", "hello", true);
        view.answered("hello");
        let active = rig.agent();
        std::fs::remove_file(rig.root.join("agent/pid")).unwrap();
        let ahead = Request::Ahead {
            chat: "n3".into(),
            agent: view.now().row().agent.clone(),
            folder: rig.root.join("work").to_string_lossy().into_owned(),
            settings: Settings::default(),
        };
        assert_eq!(view.ask(ahead), None);
        let unused = rig.agent();
        assert_ne!(unused, active);
        assert!(alive(unused));
        until("the unused agent expires", || !alive(unused));
        assert!(alive(active));
        assert_eq!(view.now().rows.len(), 1);
        assert_eq!(view.ask(Request::Watch { chat: "n3".into() }), Some(Refusal::NoChat));
    }

    one_that_says_nothing_after_a_message_is_told_of(rig, view, "300,600000,600000,15000,5000,3000,400") {
        view.send("u1", "hello", true);
        view.answered("hello");
        view.send("u2", "mute", true);
        let silent = |s: &Seen| s.head.hold == Some(Hold::Silent) && s.head.status == Status::Working;
        view.till("the silence", silent);
        // It is not said again by itself: the person stops and decides.
        view.stop();
        let seen = view.till("the end", |s| s.head.status == Status::Idle);
        assert_eq!(seen.head.hold, None);
        view.send("u3", "recall", true);
        let seen = view.answered("recall");
        assert!(!seen.texts().iter().any(|t| t.contains("mute")), "{:?}", seen.texts());
    }

    a_late_word_is_answered_with_what_happened(rig, view, USUAL) {
        view.send("u1", "back", true);
        let seen = view.till("the job", |s| !s.head.jobs.is_empty() && s.head.status == Status::Idle);
        let chat = || CHAT.to_owned();
        let job = seen.head.jobs[0].id.clone();
        assert_eq!(view.ask(Request::Job { chat: chat(), job: job.clone() }), None);
        let printed = view.till("what it printed", |s| !s.printed.is_empty()).printed;
        // Codex tells it only at the end.
        let claude = view.now().row().agent == "claude";
        assert_eq!(printed, [claude.then(|| "listens\n".to_owned())]);
        assert_eq!(view.ask(Request::StopJob { chat: chat(), job: job.clone() }), None);
        view.till("its end", |s| s.head.jobs.is_empty());
        assert_eq!(view.ask(Request::StopJob { chat: chat(), job }), Some(Refusal::Over));
        let gone = Request::Unqueue { chat: chat(), message: "u1".into() };
        assert_eq!(view.ask(gone), Some(Refusal::Sent));
        let late = Request::Answer { chat: chat(), ask: "x".into(), answer: Answer::Allow };
        assert_eq!(view.ask(late), Some(Refusal::Answered));
    }

    new_settings_leave_background_work_alone(rig, view, USUAL) {
        view.send("u1", "back", true);
        view.till("the job", |s| !s.head.jobs.is_empty() && s.head.status == Status::Idle);
        let agent = rig.agent();
        let set = |effort: &str| Request::Set {
            chat: CHAT.into(),
            settings: Settings { effort: Some(effort.into()), ..Settings::default() },
        };
        assert_eq!(view.ask(set("high")), None);
        view.send("u2", "more", true);
        let seen = view.answered("more");
        assert_eq!((rig.agent(), seen.head.jobs.len()), (agent, 1));
        // Refused, they wait for the end of that work, and a new agent has them.
        std::fs::write(rig.root.join("agent/stubborn"), "").unwrap();
        assert_eq!(view.ask(set("low")), None);
        view.send("u3", "and more", true);
        let seen = view.answered("and more");
        assert_eq!((rig.agent(), seen.head.jobs.len()), (agent, 1));
        let job = seen.head.jobs[0].id.clone();
        assert_eq!(view.ask(Request::StopJob { chat: CHAT.into(), job }), None);
        // Codex hears of settings with each turn, so nothing waits there.
        if seen.row().agent == "claude" {
            until("it ends", || !alive(agent));
        }
        view.send("u4", "recall", true);
        let seen = view.answered("recall");
        assert!(seen.texts().contains(&"back|more|and more"), "{:?}", seen.texts());
    }

    one_that_cannot_start_says_why_once(rig, view, USUAL) {
        std::fs::write(rig.root.join("agent/broken"), "").unwrap();
        view.send("u1", "hello", true);
        let seen = view.till("the reason", |s| s.problem().is_some());
        assert_eq!(seen.problem().unwrap().text, "can't start");
        std::thread::sleep(Duration::from_millis(300));
        let seen = view.now();
        assert_eq!((seen.items.len(), seen.head.queue.len(), seen.row().status), (1, 1, Status::Idle));
        std::fs::remove_file(rig.root.join("agent/broken")).unwrap();
        view.send("u2", "more", true);
        view.answered("hello");
        view.answered("more");
    }

    two_windows_sending_to_an_empty_chat_use_one_agent_and_one_turn_per_message(rig, view, USUAL) {
        let mut other = rig.view();
        other.watch();
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                other.send("a", "shop", false);
            });
            start.wait();
            view.send("b", "site", false);
        });
        let both = |s: &Seen| s.head.status == Status::Idle && s.head.queue.is_empty() && s.texts().len() == 2 && s.row().session.is_some();
        let a = view.till("both replies", both);
        let b = other.till("both replies in the second window", both);
        assert_eq!(a.items, b.items);
        let mut words = a.texts();
        words.sort_unstable();
        assert_eq!(words, ["Done: shop", "Done: site"]);
        assert_eq!(a.row().session, b.row().session);
        assert_eq!(rig.hosts(), 1);
    }

    a_second_window_cannot_close_a_new_turn_by_accident(rig, view, USUAL) {
        view.send("1", "first", true);
        let turn = view.answered("first").row().turn;
        let mut other = rig.view();
        view.send("1b","already finished",true);
        view.answered("already finished");
        let close = |turn| Request::StopAndClose { chat: CHAT.into(), turn };
        assert_eq!(other.ask(close(turn)), Some(Refusal::StillWorking));
        let turn=view.now().row().turn;
        view.send("2", "count 5000 every 10", true);
        view.till("next turn", |s| s.row().turn > turn && s.texts().len() > 2);
        assert_eq!(other.ask(Request::Close { chat: CHAT.into() }), Some(Refusal::StillWorking));
        assert_eq!(other.ask(close(turn)), Some(Refusal::StillWorking));
        let busy = view.now().row().clone();
        assert_eq!(busy.status, Status::Working);
        assert_eq!(other.ask(close(busy.turn)), None);
        view.till("gone in both windows", |s| s.rows.is_empty());
    }

    a_chat_that_is_closed_takes_its_agent_along(rig, view, USUAL) {
        view.send("u1", "shell count 5000 every 10", true);
        view.till("words", |s| !s.texts().is_empty());
        let (agent, shell) = (rig.agent(), rig.pid("shell"));
        // The tree of the agent is looked at once a second.
        assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), Some(Refusal::StillWorking));
        let turn = view.now().row().turn;
        let insist = |turn| Request::StopAndClose { chat: CHAT.into(), turn };
        assert_eq!(view.ask(insist(turn.wrapping_sub(1))), Some(Refusal::StillWorking));
        assert!(alive(agent) && alive(shell));
        assert_eq!(view.ask(insist(turn)), None);
        until("all ends", || !alive(agent) && !alive(shell) && rig.hosts() == 0);
        assert!(view.now().rows.is_empty());
        assert!(rig.view().now().rows.is_empty());
        let send = Request::Unwatch { chat: CHAT.into() };
        assert_eq!(view.ask(send), Some(Refusal::NoChat));
    }

    a_confirmed_close_does_not_wait_for_a_stubborn_process(rig,view,USUAL) {
        view.send("1","shell deaf",true);
        let turn=view.till("words",|s|!s.texts().is_empty()).row().turn;
        let (agent,shell)=(rig.agent(),rig.pid("shell"));
        let mut other=rig.view();
        assert_eq!(view.ask(Request::StopAndClose {chat:CHAT.into(),turn}),None);
        other.till("already closed", |s| s.rows.is_empty());
        assert_eq!(other.ask(Request::New {
            chat: "shop".into(),
            agent:"claude".into(),
            folder:rig.root.join("work").to_string_lossy().to_string(),
            settings:Settings::default()
        }),None);
        assert!(alive(agent));
        until("the host finishes the whole tree",||!alive(agent)&&!alive(shell)&&rig.hosts()==0);
    }

    an_immediate_reopen_keeps_the_same_idle_agent(rig, view, USUAL) {
        view.send("1","shop",true);
        view.answered("shop");
        let process=rig.agent();
        let mut other=rig.view();
        assert_eq!(view.ask(Request::Close{chat:CHAT.into()}),None);
        assert_eq!(other.ask(Request::Reopen{chat:CHAT.into()}),None);
        other.watch();
        other.send("2","second",true);
        assert_eq!(other.answered("second").texts(),["Done: shop","Done: second"]);
        assert_eq!(rig.agent(),process);
        assert!(alive(process));
        assert_eq!(other.ask(Request::Close{chat:CHAT.into()}),None);
        until("the idle agent ends",||!alive(process)&&rig.hosts()==0);
        assert_eq!(view.ask(Request::Reopen{chat:CHAT.into()}),None);
        view.watch();
        view.send("3","third",true);
        assert_eq!(view.answered("third").texts().len(),3);
        assert_ne!(rig.agent(),process);
    }

    a_crash_after_closing_an_idle_chat_does_not_strand_its_agent(rig, view, USUAL) {
        view.send("1","shop",true);
        view.answered("shop");
        let process=rig.agent();
        assert_eq!(view.ask(Request::Close{chat:CHAT.into()}),None);
        rig.crash();
        rig.again();
        let mut other=rig.view();
        assert!(other.now().rows.is_empty());
        until("the closed agent has left",||!alive(process)&&rig.hosts()==0);
        assert_eq!(other.ask(Request::Reopen{chat:CHAT.into()}),None);
        other.watch();
        other.send("2","back",true);
        assert_eq!(other.answered("back").texts().len(),2);
    }

    a_closed_chat_comes_back_on_top_with_all_that_was_said(rig, view, USUAL) {
        let new = Request::New {
            chat: "c2".into(),
            agent: "claude".into(),
            folder: "/".into(),
            settings: Settings::default(),
        };
        assert_eq!(view.ask(new), None);
        view.send("u1", "hello", true);
        view.answered("hello");
        view.send("u2", "count 5000 every 10", true);
        view.send("u3", "after", false);
        view.till("words", |s| s.texts().len() == 2);
        let chat = || CHAT.to_owned();
        assert_eq!(view.ask(Request::Pin { chat: chat(), on: true }), None);
        view.till("pinned", |s| s.row().pinned > 0);
        let turn = view.now().row().turn;
        assert_eq!(view.ask(Request::StopAndClose { chat: chat(), turn }), None);
        assert_eq!(view.now().rows.len(), 1);
        // One in which nothing was said leaves nothing behind.
        assert_eq!(view.ask(Request::Close { chat: "c2".into() }), None);
        rig.crash();
        rig.again();
        view = rig.view();
        assert!(view.now().rows.is_empty());
        assert_eq!(view.ask(Request::Reopen { chat: "c2".into() }), Some(Refusal::NoChat));
        assert_eq!(view.ask(Request::Watch { chat: chat() }), Some(Refusal::NoChat));
        let before = millis();
        assert_eq!(view.ask(Request::Reopen { chat: chat() }), None);
        view.watch();
        let seen = view.till("its row", |s| !s.rows.is_empty());
        let row = seen.row();
        assert_eq!((row.pinned, row.status, row.ended, row.unread), (0, Status::Idle, Ended::Stopped, false));
        assert!(row.opened >= before);
        assert_eq!((seen.texts()[0], seen.head.queue.len()), ("Done: hello", 1));
        // A message opens it by itself.
        assert_eq!(view.ask(Request::Close { chat: chat() }), None);
        view.send("u4", "recall", true);
        view.watch();
        let seen = view.till("the memory", |s| s.texts().contains(&"Done: after"));
        assert!(seen.texts().iter().any(|t| t.starts_with("hello|")), "{:?}", seen.texts());
    }

    what_the_person_says_of_a_chat_is_kept(rig, view, USUAL) {
        view.send("u1", "hello", true);
        view.answered("hello");
        let chat = || CHAT.to_owned();
        assert_eq!(view.ask(Request::Seen { chat: chat() }), None);
        view.till("read", |s| !s.row().unread);
        assert_eq!(view.ask(Request::Unread { chat: chat() }), None);
        for name in ["  The login\n page ", " "] {
            assert_eq!(view.ask(Request::Rename { chat: chat(), name: name.into() }), None);
        }
        assert_eq!(view.ask(Request::Pin { chat: chat(), on: true }), None);
        let is = |s: &Seen| !s.rows.is_empty() && s.row().unread && s.row().title.words() == Some("The login page") && s.row().pinned > 0;
        view.till("all of it", is);
        rig.crash();
        rig.again();
        view = rig.view();
        view.till("all of it once more", is);
        view.watch();
        // At work again there is nothing to read, and its own title does not win.
        view.send("u2", "count 100 every 5", true);
        view.till("at work", |s| s.row().status == Status::Working && !s.row().unread);
        view.answered("count 100 every 5");
        assert_eq!(view.now().row().title.words(), Some("The login page"));
        assert_eq!(view.ask(Request::Pin { chat: chat(), on: false }), None);
        view.till("not pinned", |s| s.row().pinned == 0);
        let other = if view.now().row().agent == "claude" { "codex" } else { "claude" };
        assert_eq!(view.ask(Request::Pass {
            chat: chat(),
            message: Message { id: "u3".into(), text: "site".into(), ..Default::default() },
            next: NextAgent { agent: other.into(), ..Default::default() },
        }), None);
        let switched = view.answered_by("site", other);
        assert_eq!(switched.row().title.words(), Some("The login page"));
    }

    an_agent_gives_its_conversation_a_title(rig, view, USUAL) {
        let called = |s: &Seen, name: &str| s.rows.first().is_some_and(|r| r.title.words() == Some(name));
        view.send("u1", "[Image #1] https://www.shop.test/ named", true);
        view.till("its first words", |s| called(s, "shop.test/ named"));
        // It thinks of one when the turn is over already.
        view.till("the title", |s| called(s, "The door"));
        rig.crash();
        rig.again();
        view = rig.view();
        view.till("the title once more", |s| called(s, "The door"));
        // The person's own name stays, whatever the agent thinks of next.
        assert_eq!(view.ask(Request::Rename { chat: CHAT.into(), name: "Entry".into() }), None);
        view.watch();
        view.send("u2", "named again", true);
        view.answered("named again");
        std::thread::sleep(Duration::from_millis(500));
        assert!(called(&view.now(), "Entry"));
    }

    commands_are_told_for_a_folder_without_a_conversation(rig, view, USUAL) {
        let agent = view.till("its row", |s| !s.rows.is_empty()).row().agent.clone();
        let asks = |view: &mut View, folder: &str| {
            let request = Request::Commands { model:None, agent: agent.clone(), folder: folder.into() };
            assert_eq!(view.ask(request), None);
        };
        let names = |told: &Option<Vec<Command>>| -> Vec<String> {
            told.iter().flatten().filter(|c| !c.first).map(|c| c.name.clone()).collect()
        };
        let folder = rig.root.join("work").to_string_lossy().into_owned();
        let mut other = rig.view();
        let initial = other.now().catalogues[&agent];
        asks(&mut view, &folder);
        let seen = view.till("the commands", |s| !s.commands.is_empty());
        assert_eq!(names(&seen.commands[0].1), ["review", "for-work"]);
        // Its models came along, and nothing was begun.
        view.till("the models", |s| s.agents.iter().any(|a| a.agent == agent && !a.models.is_empty()));
        let catalogue = other.till("models in another window", |s| s.agents.iter().any(|a| a.agent == agent && !a.models.is_empty()));
        assert!(catalogue.catalogues[&agent] > initial);
        assert!(seen.items.is_empty() && rig.hosts() == 0);
        until("its end", || unsafe { libc::kill(rig.agent(), 0) } != 0);
        // Known ones are told at once, without a program.
        let pid = rig.agent();
        asks(&mut view, &folder);
        view.till("the same", |s| s.commands.len() == 2);
        assert_eq!(rig.agent(), pid);
        // Without a project: those it has everywhere.
        asks(&mut view, "");
        let seen = view.till("the common ones", |s| s.commands.len() == 3);
        assert_eq!(names(&seen.commands[2].1), ["review", "for-home"]);
        // A round trip in each window after independent discovery in a
        // different directory. The identical catalogue must not be sent again.
        other.watch();
        view.watch();
        assert_eq!(other.now().catalogues[&agent], catalogue.catalogues[&agent]);
        assert_eq!(view.now().catalogues[&agent], catalogue.catalogues[&agent]);
        std::fs::write(rig.root.join("agent/broken"), "").unwrap();
        asks(&mut view, "/usr");
        let seen = view.till("the refusal", |s| s.commands.len() == 4);
        assert_eq!(seen.commands[3], ("/usr".into(), None));
    }

    files_are_found_by_their_letters(rig, view, USUAL) {
        let work = rig.root.join("work");
        std::fs::create_dir_all(work.join("src")).unwrap();
        for file in ["src/app.rs", "notes.md"] {
            std::fs::write(work.join(file), "").unwrap();
        }
        let folder = work.to_string_lossy().into_owned();
        for words in ["ap", "zz"] {
            let request = Request::Find { folder: folder.clone(), words: words.into() };
            assert_eq!(view.ask(request), None);
        }
        let mut found = view.till("both", |s| s.found.len() == 2).found;
        found.sort();
        assert_eq!(found, [("ap".into(), vec!["src/app.rs".to_owned()]), ("zz".into(), vec![])]);
        std::fs::write(work.join("notes.md"), "one\nTwo words\n").unwrap();
        // The second search ends the first one, unless that was sooner.
        for words in ["one", "two w"] {
            let request = Request::Grep { folder: folder.clone(), words: words.into() };
            assert_eq!(view.ask(request), None);
        }
        let lines = view.till("the last one", |s| s.lines.iter().any(|l| l.0 == "two w")).lines;
        let hit = Hit { path: "notes.md".into(), line: 2, text: "Two words".into() };
        assert_eq!(lines.last().unwrap().1, [hit]);
    }

    a_used_up_limit_is_told(rig, view, USUAL) {
        view.send("u1", "limit", true);
        view.send("u2", "after", false);
        let seen = view.till("the reason", |s| s.problem().is_some());
        assert!(matches!(seen.problem().unwrap().why, Why::Limit { .. }));
        assert_eq!((seen.head.status, seen.head.queue.len()), (Status::Idle, 1));
    }

    an_engine_nobody_needs_ends_and_takes_idle_agents_along(rig, view, "300,600000,200") {
        view.send("u1", "count 100 every 5", true);
        view.till("words", |s| !s.texts().is_empty());
        let agent = rig.agent();
        drop(view);
        std::thread::sleep(Duration::from_millis(300));
        assert!(rig.engine.try_wait().unwrap().is_none(), "it works");
        until("the engine ends", || rig.engine.try_wait().unwrap().is_some());
        until("the agent ends", || !alive(agent) && rig.hosts() == 0);
        rig.again();
        let mut view = rig.view();
        view.watch();
        assert_eq!(view.now().texts(), [&counted(100), "Done: count 100 every 5"]);
    }

    an_engine_waits_for_what_a_crash_left_of_the_last_one(rig, view, USUAL) {
        view.send("u1", "hello", true);
        view.answered("hello");
        rig.crash();
        let lock = rig.lock();
        lock.lock().unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(lock);
        });
        rig.again();
        view = rig.view();
        view.watch();
        assert_eq!(view.answered("hello").texts(), ["Done: hello"]);
    }

    another_engine_takes_over(rig, view, USUAL) {
        view.send("u1", "count 200 every 5", true);
        view.till("words", |s| !s.texts().is_empty());
        assert_eq!(view.ask(Request::Leave), None);
        until("the engine ends", || rig.engine.try_wait().unwrap().is_some());
        rig.again();
        view = rig.view();
        view.watch();
        let seen = view.answered("count 200 every 5");
        assert_eq!(seen.texts()[0], counted(200));
    }
}

fn parent(pid: i32) -> i32 {
    let ps = std::process::Command::new("ps")
        .args(["-o", "ppid=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&ps.stdout).trim().parse().unwrap()
}

#[test]
fn a_program_or_a_folder_that_is_not_there_is_told() {
    let rig = Rig::new("missing", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    std::fs::remove_file(rig.root.join("home/.local/bin/codex")).unwrap();
    // This directory is on PATH but outside the stand-in's HOME.
    let outside = rig.root.join("commands");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(
        rig.root.join("home/.local/bin/claude"),
        outside.join("codex"),
    )
    .unwrap();
    view.send("u1", "hello", true);
    let seen = view.till("the reason", |s| s.problem().is_some());
    assert_eq!(seen.problem().unwrap().why, Why::NotInstalled);
    assert!(!rig.root.join("agent/pid").exists());
    assert_eq!(
        seen.problem().unwrap().text,
        "Codex isn't installed. To install: curl -fsSL https://chatgpt.com/codex/install.sh | sh"
    );
    std::fs::remove_dir(rig.root.join("work")).unwrap();
    let refused = view.ask(Request::Send {
        chat: CHAT.into(),
        message: Message {
            id: "u2".into(),
            text: "hello".into(),
            ..Default::default()
        },
        now: true,
    });
    assert_eq!(refused, Some(Refusal::MissingFolder));
}

#[test]
fn removing_the_folder_refuses_creation_and_a_live_turn_without_losing_the_thread() {
    let rig = Rig::new("gone-folder", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("u1", "first", false);
    view.answered("first");
    let work = rig.root.join("work");
    let other = rig.root.join("moved");
    std::fs::rename(&work, &other).unwrap();
    let new = Request::New {
        chat: "missing".into(),
        agent: "claude".into(),
        folder: work.to_string_lossy().into_owned(),
        settings: Settings::default(),
    };
    assert_eq!(view.ask(new.clone()), Some(Refusal::MissingFolder));
    let mut duplicate = new.clone();
    if let Request::New { chat, .. } = &mut duplicate {
        *chat = CHAT.into();
    }
    assert_eq!(view.ask(duplicate), Some(Refusal::Exists));
    let message = Message {
        id: "u2".into(),
        text: "next".into(),
        ..Default::default()
    };
    let send = Request::Send {
        chat: CHAT.into(),
        message: message.clone(),
        now: false,
    };
    let pass = Request::Pass {
        chat: CHAT.into(),
        message,
        next: NextAgent {
            agent: "claude".into(),
            ..Default::default()
        },
    };
    for request in [send.clone(), pass] {
        assert_eq!(view.ask(request), Some(Refusal::MissingFolder));
    }
    let mut other_view = rig.view();
    other_view.watch();
    let seen = other_view.now();
    assert_eq!(seen.rows.len(), 1);
    assert_eq!(seen.row().agent, "codex");
    assert_eq!(seen.texts(), ["Done: first"]);
    assert!(seen.head.queue.is_empty());
    // Retry with the same identifiers – a refusal reserved neither one.
    std::fs::rename(other, work).unwrap();
    assert_eq!(view.ask(send), None);
    view.answered("next");
    assert_eq!(view.ask(new), None);
}

#[test]
fn a_picture_in_a_result_becomes_a_file() {
    let rig = Rig::new("picture", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("u1", "picture", true);
    let seen = view.answered("picture");
    let picture = &seen.steps()[0].pictures[0];
    assert_eq!(std::fs::read(picture).unwrap(), b"\x89PNG\r\n\x1a\n");
}

#[test]
fn only_one_engine_runs_and_strangers_are_refused() {
    let rig = Rig::new("one", USUAL);
    let mut second = Rig::command(&rig.root, USUAL)
        .arg("engine")
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    assert!(!second.wait().unwrap().success());
    let mut view = rig.view();
    assert_eq!(
        view.ask(Request::Hello { version: 999 }),
        Some(Refusal::Version)
    );
    view.raw(json!({"id": 77, "do": "dance"}));
    assert_eq!(view.reply(77), Some(Refusal::Unknown));
    view.begin(&rig, "claude");
    let new = |chat: &str, agent: &str| Request::New {
        chat: chat.into(),
        agent: agent.into(),
        folder: "/".into(),
        settings: Settings::default(),
    };
    assert_eq!(view.ask(new(CHAT, "claude")), Some(Refusal::Exists));
    assert_eq!(view.ask(new("c2", "nobody")), Some(Refusal::NoAgent));
}

#[test]
fn a_long_chat_is_given_from_its_end() {
    let rig = Rig::new("long", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    let began = Instant::now();
    for n in 0..150 {
        view.send(&format!("u{n}"), "x", false);
    }
    view.till("all of it", |s| {
        s.items.len() == 300 && s.head.status == Status::Idle
    });
    println!("150 turns in {:?}", began.elapsed());
    let mut other = rig.view();
    other.watch();
    let seen = other.now();
    assert_eq!((seen.start, seen.items.len()), (100, 200));
    assert_eq!(
        other.ask(Request::Outline {
            chat: CHAT.into(),
            before: seen.start
        }),
        None
    );
    let Some((before, list)) = other.now().outline else {
        panic!("no outline")
    };
    assert_eq!((before, list.len()), (100, 50));
    assert_eq!((list[0].id.as_str(), list[49].id.as_str()), ("u0", "u49"));
    assert_eq!(
        (list[0].text.as_str(), list[0].reply.as_str()),
        ("x", "Done: x")
    );
    assert_eq!(other.now().start, 100);
    other.ask(Request::Older {
        chat: CHAT.into(),
        before: seen.start,
        count: 80,
    });
    let older = other.till("older ones", |s| !s.older.is_empty()).older;
    assert_eq!((older.len(), older[0].id.as_str()), (80, "u10"));
    let mut again = rig.view();
    assert_eq!(
        again.ask(Request::WatchFrom {
            chat: CHAT.into(),
            start: 20
        }),
        None
    );
    let restored = again.now();
    assert_eq!((restored.start, restored.items.len()), (20, 280));
    assert_eq!(restored.items[0].id, older[0].id);
    assert!(restored.head.paged);
    use talk::history::{Anchor, Cursor};
    let mark = Anchor::here(seen.start, &seen.items[0]);
    let first = other.history(Cursor::Before(mark.clone()), 200).unwrap();
    assert_eq!((first.start, first.items.len(), first.newer), (0, 100, 200));
    let around = other.history(Cursor::Around(mark.clone()), 40).unwrap();
    assert_eq!(around.start, 90);
    assert_eq!(around.items[10], seen.items[0]);
    view.send("last", "more", false);
    other.till("still live", |s| {
        s.items.len() == 202 && s.head.status == Status::Idle
    });
    let same = other.history(Cursor::Before(mark), 200).unwrap();
    assert_eq!(same.items, first.items);
    assert_eq!(same.newer, 202);
    let missing = Anchor {
        id: "gone".into(),
        at: None,
        hint: Some(3),
    };
    assert!(other.history(Cursor::After(missing), 200).is_none());
    let last = other.history(Cursor::At(300), 20).unwrap();
    assert_eq!(
        last.items.last().unwrap().id,
        other.now().items.last().unwrap().id
    );
    assert_eq!(other.now().start, 100);
}

#[test]
fn words_are_looked_for_in_the_whole_chat() {
    let rig = Rig::new("look", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    for (n, text) in ["Say One", "no", "say one more"].iter().enumerate() {
        view.send(&format!("u{n}"), text, false);
    }
    view.till("all of it", |s| {
        s.items.len() == 6 && s.head.status == Status::Idle
    });
    let mut look = |words: &str| {
        view.ask(Request::Look {
            chat: CHAT.into(),
            words: words.into(),
        });
        let seen = view.till("the places", |s| {
            s.looked.as_ref().is_some_and(|l| l.0 == words)
        });
        seen.looked.unwrap().1
    };
    // The stand-in says every message back.
    assert_eq!(look("SAY ONE"), [0, 1, 4, 5]);
    assert_eq!(look("nowhere"), [0usize; 0]);
}

#[test]
fn what_is_left_of_the_plans_is_asked_once_and_kept() {
    // The agents may be asked again at once.
    let mut rig = Rig::new("plans", "300,600000,600000,0");
    let mut view = rig.view();
    assert_eq!(view.now().plans, []);
    assert_eq!(view.ask(Request::Plans), None);
    let told = |s: &Seen| s.plans.len() == 2 && !s.asks_plans;
    let plans = view.till("the plans", told).plans;
    let left = |n: usize| plans[n].1.left();
    assert_eq!((left(0), left(1)), (Some(9), Some(93)));
    assert!(plans.iter().all(|p| p.1.at > 0 && p.1.error.is_none()));
    // One of them fails: its numbers stay, and the other's are new.
    std::fs::write(rig.root.join("agent/logged-out"), "").unwrap();
    assert_eq!(view.ask(Request::Plans), None);
    let failed = |s: &Seen| told(s) && s.plans[1].1.error.is_some();
    let after = view.till("the refusal", failed).plans;
    assert_eq!(after[1].1.error.as_deref(), Some("not logged in"));
    assert_eq!(
        (after[1].1.left(), after[1].1.at),
        (Some(93), plans[1].1.at)
    );
    assert!(after[0].1.at >= plans[0].1.at && after[0].1.error.is_none());
    // The next engine tells them at once.
    rig.crash();
    rig.again();
    assert_eq!(rig.view().till("the old ones", told).plans, after);
}

#[test]
fn the_plans_are_not_asked_too_often() {
    let rig = Rig::new("plans-rest", USUAL);
    let (mut view, mut other) = (rig.view(), rig.view());
    assert_eq!(view.ask(Request::Plans), None);
    assert_eq!(other.ask(Request::Plans), None);
    let told = |s: &Seen| s.plans.len() == 2 && !s.asks_plans;
    let plans = view.till("the plans", told).plans;
    assert_eq!(other.till("the same", told).plans, plans);
    assert_eq!(view.ask(Request::Plans), None);
    assert_eq!(view.ask(Request::Plans), None);
    assert_eq!((view.now().plans, view.now().asks_plans), (plans, false));
}

#[test]
fn tokens_are_counted_from_what_the_agents_write_down() {
    let rig = Rig::new("tokens", USUAL);
    let folder = rig.root.join("home/.claude/projects/-w-shop");
    std::fs::create_dir_all(&folder).unwrap();
    let line = json!({"type": "assistant", "timestamp": "2026-01-02T00:00:00Z", "costUSD":0.0017, "message": {"id":"m","model":"small","usage":{"output_tokens":5}}});
    std::fs::write(folder.join("a.jsonl"), format!("{line}\n{line}\n")).unwrap();
    let mut view = rig.view();
    let day = |n: u64| 1_767_225_600_000 + n * 86_400_000;
    let days = vec![day(0), day(1), day(2)];
    assert_eq!(view.ask(Request::Tokens { days }), None);
    let first = view.till("the count", |s| !s.tokens.is_empty());
    assert_eq!(first.model_usage.len(), 1);
    let initial = &first.model_usage[0];
    assert_eq!(initial.model, "small");
    assert_eq!(initial.days[1].usd_nanos, Some(1_700_000));
    assert_eq!(initial.days[1].covered, 5);
    let used = first.tokens;
    let expected = [("claude", vec![0, 5]), ("codex", vec![0, 0])];
    assert_eq!(used, expected.map(|(a, n)| (a.to_owned(), n)));

    let mut second = rig.view();
    assert_eq!(
        second.ask(Request::Tokens {
            days: vec![day(1), day(0)]
        }),
        Some(Refusal::Unknown)
    );
    let extra = json!({"type": "assistant", "timestamp": "2026-01-02T00:10:00Z", "message": {"id":"n","model":"large","usage":{"output_tokens":9}}});
    std::fs::write(folder.join("b.jsonl"), format!("{extra}\n")).unwrap();
    let same_week = || Request::Tokens {
        days: vec![day(0), day(1), day(2)],
    };
    assert_eq!(second.ask(same_week()), None);
    let recent = second.till("shared snapshot", |s| !s.tokens.is_empty());
    assert_eq!(recent.tokens, used);
    assert_eq!(recent.model_usage, first.model_usage);
    let mut next = rig.view();
    assert_eq!(
        next.ask(Request::Tokens {
            days: vec![day(1), day(2), day(3)]
        }),
        None
    );
    let changed = next.till("the next day", |s| !s.tokens.is_empty());
    assert_eq!(changed.tokens[0].1, [14, 0]);
    assert_eq!(changed.model_usage.len(), 2);
    assert_eq!(changed.model_usage[0].model, "large");
    assert_eq!(changed.model_usage[0].days[0].unpriced.output, 9);

    // A real turn in the same week also invalidates the recent count.
    let later = json!({"type": "assistant", "timestamp": "2026-01-02T00:11:00Z", "message": {"id": "o", "usage": {"output_tokens": 7}}});
    std::fs::write(folder.join("c.jsonl"), format!("{later}\n")).unwrap();
    view.begin(&rig, "claude");
    view.send("1", "shop", true);
    view.answered("shop");
    view.till("idle", |s| {
        s.row().status == Status::Idle && s.row().ended == Ended::Done
    });
    assert_eq!(
        next.ask(Request::Tokens {
            days: vec![day(1), day(2), day(3)]
        }),
        None
    );
    let fresh = next.till("fresh after work", |s| s.tokens[0].1 == [21, 0]);
    assert_eq!(fresh.model_usage.len(), 3);
    assert!(
        fresh
            .model_usage
            .iter()
            .any(|r| r.model.is_empty() && r.days[0].tokens == 7)
    );
}

with_each! {
    a_terminal_cannot_take_a_question_or_wait_beyond_five_seconds(rig,view,USUAL) {
        view.send("1","ask",true);
        let state=view.till("a question with a session",|s|s.head.status==Status::Blocked && s.row().session.is_some());
        let row=state.row();
        let id=uuid::Uuid::new_v4().to_string();
        let before=Instant::now();
        let result=Rig::command(&rig.root,USUAL)
            .current_dir(rig.root.join("work")).arg("terminal").arg(rig.root.join("state"))
            .args([row.agent.as_str(),"{}","resume",CHAT,row.session.as_deref().unwrap(),&id])
            .stdin(std::process::Stdio::null()).output().unwrap();
        let time=before.elapsed();
        assert!(!result.status.success());
        assert!((Duration::from_secs(5)..Duration::from_millis(6500)).contains(&time),"{time:?} {}",String::from_utf8_lossy(&result.stderr));
        assert!(!rig.root.join("agent/cli-open").exists());
        view.answer(Answer::Allow);
        view.answered("ask");
    }

    terminal_waits_for_the_host(rig,view,USUAL) {
        view.send("1","first",false);
        view.answered("first");
        let row = view.till("has session", |s| s.row().session.is_some()).row().clone();
        let session = row.session.unwrap();
        let old = rig.agent();
        let mut cli = Rig::command(&rig.root, USUAL)
            .current_dir(rig.root.join("work")).arg("terminal").arg(rig.root.join("state"))
            .args([row.agent.as_str(),"{}","resume",CHAT,&session,&uuid::Uuid::new_v4().to_string()])
            .env("CODEX_THREAD_ID","unrelated")
            .env("HERDR_KIT_CHAT","other")
            .stdin(std::process::Stdio::piped())
            .spawn().unwrap();
        until("terminal opened", || std::fs::read_to_string(rig.root.join("agent/cli-open")).is_ok_and(|s| s==session));
        assert!(!alive(old));
        assert_eq!(view.ask(Request::Send{chat:CHAT.into(),message:Message{id:"second".into(),text:"no".into(),..Default::default()},now:false}), Some(Refusal::InTerminal));
        let terminal = view.till("terminal",|s| s.row().live.is_some());
        drop(cli.stdin.take());
        assert!(cli.wait().unwrap().success());
        let seen = view.till("returned",|s|s.row().live.is_none());
        // The socket reader can have read several frames before waking us.
        // Check the state at the first returned row, not just at wakeup.
        assert_eq!(seen.pages_at_return, Some(terminal.pages + 1));
        assert_eq!(seen.pages, terminal.pages + 1);
        if row.agent=="codex" {
            // The stand-in cannot replay this thread.
            assert!(seen.items.iter().any(|i|matches!(&i.body,Body::Note(Note::TerminalHistory{agent}) if agent=="Codex")));
            assert_eq!(seen.texts(),["Done: first"]);
        } else {
            assert_eq!(seen.texts(),["Done: first","Done: second"]);
        }
        view.send("3","third",false);
        view.answered("third");
    }
}

#[test]
fn desktop_does_not_offer_phone_configuration() {
    let rig = Rig::new("desktop-only", USUAL);
    let output = Rig::command(&rig.root, USUAL).arg("phone").arg("status").output().unwrap();
    assert!(!output.status.success());
}

with_each! {
    phone_actions_recheck_the_live_thread(rig,view,USUAL) {
        let row=view.now().row().clone();
        let mobile=|action|Request::PhoneDo{chat:CHAT.into(),agent:row.agent.clone(),expected:row.settings.clone(),watch:None,action};
        let new=mobile(PhoneAction::New("site".into()));
        let mut stale=new.clone();
        if let Request::PhoneDo{expected,..}=&mut stale{expected.model=Some("other".into());}
        assert_eq!(view.ask(stale),Some(Refusal::Over));
        assert_eq!(view.ask(new),None);
        let seen=view.till("a second thread",|s|s.rows.iter().any(|r|r.chat=="site"));
        let next=seen.rows.iter().find(|r|r.chat=="site").unwrap();
        assert_eq!((&next.agent,&next.folder,&next.settings.model),(&row.agent,&row.folder,&row.settings.model));
        view.send("1","ask",true);
        let ask=view.till("an open question",|s|!s.head.asks.is_empty());
        let message=Message{id:"2".into(),text:"shop".into(),now:false,files:vec![]};
        assert_eq!(view.ask(mobile(PhoneAction::Send(message))),None);
        view.till("mobile queue",|s|s.head.queue.iter().any(|q|q.id=="2"&&!q.now));
        assert_eq!(view.ask(mobile(PhoneAction::Answer{ask:ask.head.asks[0].id.clone(),answer:Answer::Allow})),None);
        view.answered("shop");
        assert_eq!(view.ask(Request::Close{chat:CHAT.into()}),None);
        assert_eq!(view.ask(mobile(PhoneAction::New("other".into()))),Some(Refusal::NoChat));
    }
}

#[test]
fn a_missing_codex_receipt_preserves_the_request_without_sending_it_twice() {
    for compact in [false, true] {
        let rig = Rig::new(
            "receipt",
            "300,600000,600000,15000,5000,3000,60000,300000,800",
        );
        let block = rig.root.join("agent/block-setup");
        let mut view = rig.view();
        view.begin(&rig, "codex");
        let (method, words) = if compact {
            view.send("seed", "shop", true);
            view.answered("shop");
            ("thread/compact/start", COMPACT)
        } else {
            ("turn/start", "tea")
        };
        std::fs::write(&block, method).unwrap();
        view.send("1", words, true);
        let pid = rig.pid("blocked-pid");
        view.send("2", "later", false);
        let broken = view.till("Codex receipt timeout", |s| s.problem().is_some());
        assert_eq!(
            broken.problem().map(|p| p.text.as_str()),
            Some("Codex didn't answer")
        );
        assert_eq!(broken.head.status, Status::Idle);
        if compact {
            assert!(
                broken
                    .items
                    .iter()
                    .any(|i| i.id == "1" && matches!(i.body, Body::Error(_)))
            );
        } else {
            assert_eq!(broken.said("1").unwrap().reached, Reached::Unsure);
        }
        assert_eq!(broken.head.queue.len(), 1);
        assert_eq!(broken.head.queue[0].id, "2");
        assert!(!broken.head.queue[0].now);
        until("the stalled agent exits", || !alive(pid));
        std::fs::remove_file(block).unwrap();
        assert_eq!(
            view.ask(Request::Unqueue {
                chat: CHAT.into(),
                message: "2".into()
            }),
            None
        );
        view.send("3", "ask", true);
        let active = view.till("question", |s| s.head.status == Status::Blocked);
        assert_eq!(active.said("3").unwrap().reached, Reached::Taken);
        std::thread::sleep(Duration::from_millis(1000));
        view.answer(Answer::Allow);
        let seen = view.answered("ask");
        assert_eq!(
            seen.items
                .iter()
                .filter(|i| matches!(i.body, Body::Error(_)))
                .count(),
            1
        );
        assert!(!seen.texts().contains(&"Done: tea"));
        assert!(seen.said("2").is_none());
    }
}

#[test]
fn an_unheard_first_codex_message_does_not_resume_a_nonexistent_rollout() {
    let mut rig = Rig::new("unheard", USUAL);
    let agent = rig.root.join("agent");
    let block = agent.join("block-setup");
    std::fs::write(&block, "turn/start").unwrap();
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("1", "tea", true);
    let pid = rig.pid("blocked-pid");
    let seen = view.till("thread before first receipt", |s| {
        s.row().session.is_some() && s.said("1").is_some()
    });
    let first = seen.row().session.clone().unwrap();
    assert!(!agent.join(&first).exists());
    rig.crash();
    // Only the stand-in for this test. The host can replay its last frame.
    assert_eq!(rig.agent(), pid);
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    until("stand-in ends", || !alive(pid));
    std::fs::remove_file(block).unwrap();
    rig.again();
    let mut view = rig.view();
    view.watch();
    let broken = view.till("lost receipt", |s| s.problem().is_some());
    assert_eq!(broken.said("1").unwrap().reached, Reached::Unsure);
    view.send("2", "continue", true);
    view.answered("continue");
    // The row comes in a packet of its own, up to 60 ms after the answer.
    let resumed = view.till("a thread of its own", |s| {
        s.row().session.as_ref().is_some_and(|now| now != &first)
    });
    assert_eq!(resumed.said("2").unwrap().reached, Reached::Taken);
    let calls = std::fs::read_to_string(agent.join("chat-opens")).unwrap();
    assert_eq!(
        calls.lines().collect::<Vec<_>>(),
        ["thread/start", "thread/start"]
    );
    assert!(!agent.join(first).exists());
}

#[test]
#[ignore = "the real 60 second Codex RPC deadline"]
fn a_silent_codex_steer_expires_during_a_live_answer_across_restart() {
    let mut rig = Rig::new("deaf-steer", USUAL);
    let agent = rig.root.join("agent");
    let flag = agent.join("silent-steer");
    std::fs::write(&flag, b"").unwrap();
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("1", "count 400 every 220", true);
    view.till("words", |s| !s.texts().is_empty());
    let pid = rig.agent();
    let before = Instant::now();
    view.send("2", "shop", true);
    view.till("steer", |s| {
        s.said("2").is_some_and(|m| m.reached == Reached::Sent)
    });
    until("stand-in heard the steer", || agent.join("steers").exists());
    rig.crash();
    rig.again();
    view = rig.view();
    view.watch();
    let live = view.within(68, "uncertain delivery", |s| {
        s.said("2").is_some_and(|m| m.reached == Reached::Unsure)
    });
    assert!(before.elapsed() >= Duration::from_secs(59));
    assert_eq!(rig.agent(), pid);
    assert_eq!(live.head.status, Status::Working);
    assert!(live.head.queue.is_empty());
    std::fs::remove_file(flag).unwrap();
    view.send("3", "site", true);
    view.till("another steer", |s| {
        s.said("3").is_some_and(|m| m.reached == Reached::Taken)
    });
    view.stop();
    let stopped = view.till("stopped", |s| s.row().ended == Ended::Stopped);
    assert_eq!(stopped.said("2").unwrap().reached, Reached::Unsure);
    assert!(stopped.head.queue.is_empty());
    assert_eq!(
        std::fs::read_to_string(agent.join("steers")).unwrap(),
        "2\n"
    );
}

fn closed_pinned_thread(rig: &Rig) -> (View, Time) {
    let mut view = rig.view();
    view.begin(rig, "codex");
    assert_eq!(
        view.ask(Request::Pin {
            chat: CHAT.into(),
            on: true
        }),
        None
    );
    let pinned = view.till("pinned", |s| s.rows.iter().any(|r| r.pinned > 0));
    assert!(pinned.row().temporary);
    let opened = pinned.row().opened;
    assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), None);
    (view, opened)
}

#[test]
fn pinning_an_empty_thread_does_not_make_it_reopenable() {
    let rig = Rig::new("empty-thread", USUAL);
    let (mut view, _) = closed_pinned_thread(&rig);
    assert_eq!(
        view.ask(Request::Reopen { chat: CHAT.into() }),
        Some(Refusal::NoChat)
    );
}

#[test]
fn reusing_a_pinned_threads_name_and_date_gives_the_terminal_a_distinct_origin() {
    let rig = Rig::new("terminal-origin", USUAL);
    let (mut view, opened) = closed_pinned_thread(&rig);
    assert_eq!(
        view.ask(Request::Open {
            chat: CHAT.into(),
            agent: "claude".into(),
            folder: rig.root.join("work").to_string_lossy().into_owned(),
            session: "session-two".into(),
            title: "shop".into(),
            terminal_opened: Some(opened),
        }),
        None
    );
    let claimed = view.till("terminal", |s| s.rows.iter().any(|r| r.agent == "claude"));
    assert_eq!(claimed.row().opened, opened);
    assert_ne!(claimed.row().first_opened(), opened);
}

#[test]
fn the_draft_origin_outlives_reopening_from_another_client_and_a_restart() {
    let mut rig = Rig::new("thread-origin", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "shop", true);
    let original = view.answered("shop").row().opened;
    assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), None);
    let mut other = rig.view();
    let before = millis();
    assert_eq!(other.ask(Request::Reopen { chat: CHAT.into() }), None);
    other.watch();
    let restored = other.now();
    assert!(restored.row().opened >= before);
    assert_eq!(restored.row().first_opened(), original);
    assert_eq!(
        view.till("reopened", |s| !s.rows.is_empty())
            .row()
            .first_opened(),
        original
    );
    assert_eq!(other.ask(Request::Close { chat: CHAT.into() }), None);
    rig.crash();
    rig.again();
    let mut last = rig.view();
    assert_eq!(last.ask(Request::Reopen { chat: CHAT.into() }), None);
    last.watch();
    assert_eq!(last.now().row().first_opened(), original);
}
