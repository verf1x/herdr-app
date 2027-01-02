//! Conversations that were begun elsewhere, and the projects they were in.

use crate::rig::*;
use crate::*;
use serde_json::Value;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;

/// Everything is looked at anew each time it is asked for.
const EAGER: &str = "300,600000,600000,0,0,600";

struct Disk<'a>(&'a Rig);

impl Disk<'_> {
    fn folder(&self, project: &str) -> String {
        let folder = self.0.root.join("work").join(project);
        std::fs::create_dir_all(&folder).unwrap();
        folder.to_string_lossy().into_owned()
    }

    fn file(&self, session: &str) -> PathBuf {
        let folder = self.0.root.join("home/.claude/projects/-w");
        std::fs::create_dir_all(&folder).unwrap();
        folder.join(format!("{session}.jsonl"))
    }

    /// What Claude Code writes of a conversation in a terminal.
    fn claude(&self, session: &str, project: &str, said: &[(&str, &str)], app: &str) {
        let folder = self.folder(project);
        let mut file = File::options()
            .create(true)
            .append(true)
            .open(self.file(session))
            .unwrap();
        let mut write = |line: Value| writeln!(file, "{line}").unwrap();
        for (n, (asked, answered)) in said.iter().enumerate() {
            let id = format!("{session}-{asked}");
            let at = format!("2026-01-01T00:00:0{n}Z");
            write(
                json!({"type": "user", "uuid": id, "parentUuid": format!("before {id}"), "timestamp": at, "cwd": folder, "entrypoint": app, "gitBranch": "main", "message": {"content": asked}}),
            );
            write(
                json!({"type": "assistant", "uuid": format!("a{id}"), "timestamp": at, "message": {"id": format!("m{id}"), "stop_reason": "end_turn", "content": [{"type": "text", "text": answered}]}}),
            );
        }
    }

    fn codex(&self, threads: &[(&str, &str, &str)]) {
        let thread = |(id, project, said): &(&str, &str, &str)| {
            let content = json!([{"type": "text", "text": said}]);
            json!({"id": id, "cwd": self.folder(project), "preview": said, "createdAt": millis() / 1000, "updatedAt": millis() / 1000, "turns": [
                {"id": "t1", "status": "completed", "items": [
                    {"type": "userMessage", "id": "u1", "content": content},
                    {"type": "agentMessage", "id": "w1", "text": format!("Done: {said}")},
                ]},
            ]})
        };
        let all: Vec<Value> = threads.iter().map(thread).collect();
        let file = self.0.root.join("agent/threads.json");
        std::fs::write(file, json!(all).to_string()).unwrap();
    }

    /// The agents take it up where it was.
    fn known(&self, session: &str) {
        std::fs::write(self.0.root.join("agent").join(session), "").unwrap();
    }
}

fn titles(seen: &Seen) -> Vec<&str> {
    seen.past.iter().map(|p| p.title.as_str()).collect()
}

fn find(view: &mut View, words: &str) -> Seen {
    let words = words.to_owned();
    assert_eq!(
        view.ask(Request::Past {
            words: words.clone()
        }),
        None
    );
    view.till("what was found", |s| {
        s.sought == Some((words.clone(), false))
    })
}

fn open(view: &mut View, chat: &str, past: &Past) {
    let open = Request::Open {
        terminal_opened: None,
        chat: chat.into(),
        agent: past.agent.clone(),
        session: past.session.clone(),
        folder: past.folder.clone(),
        title: past.title.clone(),
    };
    assert_eq!(view.ask(open), None);
}

#[test]
fn a_fresh_trial_starts_history_helpers_only_on_search() {
    let mut rig = Rig::new("defer", EAGER);
    rig.crash();
    Disk(&rig).codex(&[("a", "shop", "Check cart")]);
    rig.engine = Rig::command(&rig.root, EAGER)
        .env("HERDR_NATIVE_DEFER_PROBES", "1")
        .arg("engine")
        .spawn()
        .unwrap();
    until("fresh engine", || {
        std::os::unix::net::UnixStream::connect(rig.socket()).is_ok()
    });
    let mut view = rig.view();
    assert_eq!(view.ask(Request::Agents), None);
    std::thread::sleep(Duration::from_millis(350));
    assert!(!rig.home().past().exists());
    assert_eq!(titles(&find(&mut view, "cart")), ["Check cart"]);
    assert!(rig.home().past().exists());
}

#[test]
fn opening_search_keeps_closed_chats_and_defers_acp_until_a_query() {
    let rig = Rig::new("defer-acp", USUAL);
    rig.install_acp(".local/bin", "cursor-agent");
    std::fs::write(rig.root.join("agent/past-shop"), "").unwrap();
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "Blue house", false);
    view.answered("Blue house");
    assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), None);
    for words in ["", "b"] {
        let past = find(&mut view, words).past;
        assert!(past.iter().any(|p| p.chat.as_deref() == Some(CHAT)));
        assert!(!past.iter().any(|p| p.agent == "cursor"), "{past:?}");
    }
    // CLI lookups have no window or typing delay. Their results then
    // belong to the same cache as those of an interactive query.
    let listed = super::kit::run(&rig, "", &["find", "blue"]).unwrap();
    assert!(listed.contains("cursor:shop"), "{listed}");
    let cached = find(&mut view, "").past;
    assert!(
        cached
            .iter()
            .any(|p| p.agent == "cursor" && p.session == "shop")
    );
}

#[test]
fn the_private_command_finds_forty_external_threads_and_lists_only_recent_projects() {
    let rig = Rig::new("kit-find", EAGER);
    let disk = Disk(&rig);
    let kit = |args: &[&str]| crate::kit::run(&rig, "", args).unwrap();
    disk.folder("added");
    for n in 0..42 {
        disk.claude(
            &format!("shop-{n}"),
            "shop",
            &[("Check totals", "OK")],
            "cli",
        );
    }
    disk.codex(&[
        ("site-1", "site", "Check tax"),
        ("archive-1", "archive", "Count tax"),
    ]);
    let path = rig.root.join("agent/threads.json");
    let mut list: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for (n, ago) in [13, 15].into_iter().enumerate() {
        let then = millis() / 1000 - ago * 86_400;
        list[n]["createdAt"] = json!(then);
        list[n]["updatedAt"] = json!(then);
    }
    std::fs::write(path, list.to_string()).unwrap();
    let found = kit(&["find", "SHOP", "totals"]);
    assert_eq!(found.lines().count(), 40, "{found}");
    assert!(
        found
            .lines()
            .all(|l| l.starts_with("claude:shop-") && l.contains("Check totals"))
    );
    let key = found.split_whitespace().next().unwrap();
    assert_eq!(kit(&["read", key, "--answer"]), "OK");
    assert!(kit(&["find", "archive"]).starts_with("codex:archive-1"));
    assert_eq!(
        kit(&["read", "codex:site-1", "--answer"]),
        "Done: Check tax"
    );
    assert!(kit(&["threads"]).is_empty());
    kit(&["project", "add", "added"]);
    let projects = kit(&["projects"]);
    let names = projects
        .lines()
        .map(|l| l.split_once("  ").unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        names.iter().map(|p| p.0).collect::<Vec<_>>(),
        ["added", "shop", "site"]
    );
    for (name, path) in names {
        assert_eq!(
            PathBuf::from(path).canonicalize().unwrap(),
            PathBuf::from(disk.folder(name)).canonicalize().unwrap(),
        );
    }
}

#[test]
fn conversations_of_all_programs_are_found_by_any_words() {
    let mut rig = Rig::new("past", EAGER);
    let disk = Disk(&rig);
    disk.claude("s1", "shop", &[("Fix the login", "ok")], "cli");
    disk.claude("s2", "site", &[("Paint it blue", "ok")], "orca");
    disk.claude("s3", "shop", &[("of a script", "ok")], "sdk-cli");
    std::fs::write(disk.file("s4"), "{\"type\":\"mode\"}\n").unwrap();
    disk.codex(&[("t1", "site", "Count the login"), ("t2", "shop", "Sort")]);
    let mut view = rig.view();
    let mut all = titles(&find(&mut view, "")).join(", ");
    assert_eq!(all.matches(", ").count(), 3, "{all}");
    // By the name of the project as well, in any order and case.
    let mut of = |words: &str| {
        let seen = find(&mut view, words);
        let mut titles = titles(&seen)
            .iter()
            .map(|t| (*t).to_owned())
            .collect::<Vec<_>>();
        titles.sort();
        titles
    };
    assert_eq!(of("LOGIN"), ["Count the login", "Fix the login"]);
    assert_eq!(of("site login"), ["Count the login"]);
    assert_eq!(of("script"), Vec::<String>::new());
    let one = find(&mut view, "paint").past.remove(0);
    assert_eq!(
        (&one.agent[..], one.branch.as_deref()),
        ("claude", Some("main"))
    );
    assert!(one.project.ends_with("/work/site") && one.chat.is_none());
    // The projects are those somebody has worked in, whatever the program.
    let used = view
        .till("the projects", |s| s.projects.used.len() == 2)
        .projects
        .used;
    assert!(used.iter().all(|u| u.0.contains("/work/s")));
    // The next engine knows them before it has looked, also when an agent hangs.
    std::fs::write(rig.root.join("agent/deaf-codex"), "").unwrap();
    rig.crash();
    rig.again();
    let mut view = rig.view();
    let words = "login".to_owned();
    assert_eq!(view.ask(Request::Past { words }), None);
    let seen = view.till("both", |s| s.past.len() == 2);
    assert_eq!(seen.sought, Some(("login".into(), true)));
    Disk(&rig).claude("s5", "shop", &[("A new login", "ok")], "cli");
    let words = "new".to_owned();
    until("the new one", || {
        view.ask(Request::Past {
            words: words.clone(),
        });
        !view.now().past.is_empty()
    });
    all = titles(&view.now()).join(", ");
    assert_eq!(all, "A new login");
}

#[test]
fn new_claude_results_do_not_wait_for_a_stalled_codex_with_normal_limits() {
    let rig = Rig::new("past-stall", "");
    let disk = Disk(&rig);
    disk.claude("s1", "shop", &[("First login", "ok")], "cli");
    std::fs::write(rig.root.join("agent/deaf-codex"), "").unwrap();
    let mut view = rig.view();
    let search = || Request::Past {
        words: "login".into(),
    };
    assert_eq!(view.ask(search()), None);
    view.till("first result", |s| titles(s) == ["First login"]);
    disk.claude("s2", "shop", &[("Next login", "ok")], "cli");
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert_eq!(view.ask(search()), None);
    let updated = view.within(5, "new result while Codex is blocked", |s| {
        titles(s).contains(&"Next login")
    });
    assert_eq!(updated.sought, Some(("login".into(), true)));
}

fn readers(probes: &std::path::Path) -> Vec<i32> {
    std::fs::read_dir(probes)
        .unwrap()
        .flatten()
        .map(|f| f.file_name().to_str().unwrap().parse::<i32>().unwrap())
        .collect()
}

fn requests(probes: &std::path::Path) -> Vec<String> {
    let mut calls = vec![];
    for pid in readers(probes) {
        let log = std::fs::read_to_string(probes.join(pid.to_string())).unwrap();
        calls.extend(log.lines().map(str::to_owned));
    }
    calls.sort();
    calls
}

fn read_saved(view: &mut View, disk: &Disk<'_>) {
    let saved = Past {
        agent: "codex".into(),
        session: "s1".into(),
        title: "Fix it".into(),
        folder: disk.folder("shop"),
        ..Default::default()
    };
    open(view, CHAT, &saved);
    view.watch();
}

#[test]
fn a_history_read_cannot_persist_a_change_without_its_receipt() {
    let mut rig = Rig::new("read-receipt", USUAL);
    let disk = Disk(&rig);
    disk.codex(&[("s1", "shop", "Fix it")]);
    let gate = rig.root.join("agent/hold-read");
    std::fs::write(&gate, "").unwrap();
    let mut view = rig.view();
    read_saved(&mut view, &disk);
    let reader = rig.pid("reading-pid");
    assert!(alive(reader));
    // Fail only when the history is actually written with a receipt
    // visible. Missing the batch must not pass as a successful rollback:
    // a separate save of the receipt would survive the interruption.
    let db = rusqlite::Connection::open(rig.home().journal()).unwrap();
    db.execute_batch(
        "CREATE TRIGGER interrupt_receipt BEFORE INSERT ON items
        WHEN EXISTS (SELECT 1 FROM facts WHERE name = 'desktop receipts')
        BEGIN SELECT RAISE(FAIL, 'interrupted'); END;
        BEGIN IMMEDIATE;",
    )
    .unwrap();
    // Pause the engine at a write, then deliver the marked action and
    // the reader result to its inbox in that order. Rename needs no
    // extra folder lookup, unlike Send, and uses the same transaction.
    view.raw(
        serde_json::to_value(Call {
            id: 7000,
            request: Request::Language {
                version: VERSION,
                choice: Some(Language::En),
                initial: false,
            },
        })
        .unwrap(),
    );
    let mark = Operation {
        issued: millis(),
        nonce: [8; 16],
    };
    view.raw(
        serde_json::to_value(WindowCall {
            id: 7001,
            mark: Some(mark),
            target_opening: None,
            request: Request::Rename {
                chat: CHAT.into(),
                name: "uncommitted".into(),
            },
        })
        .unwrap(),
    );
    std::fs::remove_file(gate).unwrap();
    // The short-lived reader exits once it has handed back the result.
    until("history reader finished", || !alive(reader));
    db.execute_batch("COMMIT").unwrap();
    until("failed commit", || {
        assert!(
            !view.replied(7001),
            "rename committed separately from the history read"
        );
        rig.engine.try_wait().unwrap().is_some()
    });
    db.execute_batch("DROP TRIGGER interrupt_receipt").unwrap();
    drop(db);
    rig.again();
    let mut view = rig.view();
    view.watch();
    assert_eq!(
        view.ask(Request::Receipt { of: mark }),
        Some(Refusal::NotReceived)
    );
    assert_ne!(view.now().row().title.words(), Some("uncommitted"));
}

#[test]
fn codex_history_read_and_limits_share_one_short_lived_process() {
    let rig = Rig::new("codex-readers", USUAL);
    let disk = Disk(&rig);
    disk.codex(&[("s1", "shop", "Fix it"), ("s2", "site", "Check it")]);
    let probes = rig.root.join("agent/read-probes");
    std::fs::create_dir(&probes).unwrap();
    let started = Instant::now();
    let mut view = rig.view();
    assert_eq!(view.ask(Request::Plans), None);
    read_saved(&mut view, &disk);
    let mut peak = 0;
    until("answers from the read service", || {
        let alive = readers(&probes)
            .into_iter()
            .filter(|&pid| unsafe { libc::kill(pid, 0) == 0 })
            .count();
        peak = peak.max(alive);
        let seen = view.now();
        seen.plans.len() == 2 && !seen.asks_plans
    });
    let plans = view.till("limits", |s| s.plans.len() == 2 && !s.asks_plans);
    assert_eq!(plans.plans[1].1.left(), Some(93));
    let limits = started.elapsed();
    assert_eq!(titles(&find(&mut view, "check")), ["Check it"]);
    view.till("the other session", |s| s.texts() == ["Done: Fix it"]);
    let all = started.elapsed();
    let pids = readers(&probes);
    let calls = requests(&probes);
    eprintln!(
        "codex readers={} peak={peak} limits={limits:?} total={all:?} {calls:?}",
        pids.len()
    );
    until("no helper when idle", || {
        pids.iter().all(|&pid| !alive(pid))
    });
    assert_eq!(pids.len(), 1);
    assert_eq!(
        calls,
        [
            "account/rateLimits/read",
            "initialize",
            "thread/list",
            "thread/list",
            "thread/read"
        ]
    );
}

#[test]
fn a_stalled_listing_only_moves_unsent_codex_reads_to_another_server() {
    let rig = Rig::new("codex-hold-list", USUAL);
    let disk = Disk(&rig);
    disk.codex(&[("s1", "shop", "Fix it")]);
    let probes = rig.root.join("agent/read-probes");
    let hold = rig.root.join("agent/hold-history");
    std::fs::create_dir(&probes).unwrap();
    std::fs::write(&hold, "").unwrap();
    let mut view = rig.view();
    until("the list was sent", || {
        requests(&probes) == ["initialize", "thread/list"]
    });
    let first = readers(&probes)[0];
    assert_eq!(view.ask(Request::Plans), None);
    read_saved(&mut view, &disk);
    let seen = view.within(5, "answers before the list returns", |s| {
        s.plans.len() == 2 && !s.asks_plans && s.texts() == ["Done: Fix it"]
    });
    assert_eq!(seen.plans[1].1.left(), Some(93));
    assert!(alive(first));
    std::fs::remove_file(hold).unwrap();
    assert_eq!(titles(&find(&mut view, "fix")), ["Fix it"]);
    assert_eq!(
        requests(&probes),
        [
            "account/rateLimits/read",
            "initialize",
            "initialize",
            "thread/list",
            "thread/read"
        ]
    );
    let pids = readers(&probes);
    until("both helpers gone", || pids.iter().all(|&pid| !alive(pid)));
}

#[test]
fn a_lost_limits_reply_preserves_the_last_plan_without_sending_the_request_twice() {
    let rig = Rig::new("codex-lost-limits", "300,600000,600000,0");
    let probes = rig.root.join("agent/read-probes");
    let lose = rig.root.join("agent/lose-limit-reply");
    std::fs::create_dir(&probes).unwrap();
    let mut view = rig.view();
    let plan = |s: &Seen| s.plans.len() == 2 && !s.asks_plans;
    assert_eq!(view.ask(Request::Plans), None);
    let before = view.till("limits", plan).plans.remove(1).1;
    assert_eq!(before.left(), Some(93));
    std::fs::write(&lose, "").unwrap();
    assert_eq!(view.ask(Request::Plans), None);
    let failure = view.within(5, "lost read", |s| plan(s) && s.plans[1].1.error.is_some());
    let after = &failure.plans[1].1;
    assert_eq!((after.left(), after.at), (before.left(), before.at));
    std::fs::remove_file(lose).unwrap();
    assert_eq!(view.ask(Request::Plans), None);
    let recovered = view.till("fresh limits", |s| plan(s) && s.plans[1].1.error.is_none());
    assert_eq!(recovered.plans[1].1.left(), Some(93));
    assert_eq!(
        requests(&probes)
            .iter()
            .filter(|m| *m == "account/rateLimits/read")
            .count(),
        3
    );
}

#[test]
fn a_found_conversation_goes_on_as_a_thread() {
    for agent in ["claude", "codex"] {
        let rig = Rig::new(&format!("past-open-{agent}"), EAGER);
        let disk = Disk(&rig);
        match agent {
            "claude" => disk.claude("s1", "shop", &[("Fix it", "Done: Fix it")], "cli"),
            _ => disk.codex(&[("s1", "shop", "Fix it")]),
        }
        disk.known("s1");
        let mut view = rig.view();
        let past = find(&mut view, "fix").past.remove(0);
        open(&mut view, CHAT, &past);
        // A message given while it is being read waits for that.
        view.send("m1", "more", false);
        view.watch();
        let seen = view.till("the answer", |s| {
            s.texts() == ["Done: Fix it", "Done: more"] && s.row().status == Status::Idle
        });
        assert_eq!(seen.said("m1").unwrap().reached, Reached::Taken);
        assert_eq!(seen.row().title, Title::Words("Fix it".into()));
        assert!(seen.row().project.ends_with("/work/shop"));
        // The agent was told which conversation it goes on with.
        let told = std::fs::read_to_string(rig.root.join("agent/s1")).unwrap();
        assert_eq!(told, "more\n");
        // Found again it is this thread, open or closed.
        let past = find(&mut view, "fix").past.remove(0);
        assert_eq!(past.chat.as_deref(), Some(CHAT));
        open(&mut view, "c2", &past);
        let is = ("c2".to_owned(), CHAT.to_owned());
        view.till("the same one", |s| s.is == [is.clone()]);
        let chat = || CHAT.to_owned();
        let name = "Door".to_owned();
        assert_eq!(view.ask(Request::Rename { chat: chat(), name }), None);
        assert_eq!(view.ask(Request::Close { chat: chat() }), None);
        for words in ["door", "fix"] {
            let seen = find(&mut view, words);
            assert_eq!(titles(&seen), ["Door"], "by {words}");
        }
        open(&mut view, "c3", &past);
        view.till("it is back", |s| s.is.len() == 2 && s.rows.len() == 1);
    }
}

#[test]
fn a_long_session_starts_with_its_tail_and_expands_only_on_demand() {
    for case in [
        "older", "find", "copy", "send", "replaced", "read", "closed", "outline", "history",
    ] {
        let mut rig = Rig::new(&format!("past-tail-{case}"), EAGER);
        let disk = Disk(&rig);
        disk.claude("s1", "shop", &[("first", "Early answer")], "cli");
        // A sparse, ignored record. The first read begins inside this row.
        let mut f = File::options().append(true).open(disk.file("s1")).unwrap();
        f.set_len(f.metadata().unwrap().len() + 25 * 1024 * 1024)
            .unwrap();
        writeln!(f).unwrap();
        drop(f);
        disk.claude("s1", "shop", &[("last", "Recent answer")], "cli");
        disk.known("s1");
        let mut view = rig.view();
        let past = find(&mut view, "first").past.remove(0);
        open(&mut view, CHAT, &past);
        view.watch();
        let seen = view.till("the end", |s| s.texts().contains(&"Recent answer"));
        assert_eq!(seen.texts(), ["Recent answer"]);
        assert_eq!(seen.items.len(), 2);
        // Keep the flag through a crash. A plain watch needs no earlier items.
        rig.crash();
        rig.again();
        let mut view = rig.view();
        view.watch();
        assert_eq!(view.now().texts(), ["Recent answer"]);
        assert!(view.now().head.earlier);
        match case {
            "history" => {
                use talk::history::{Anchor, Cursor};
                let edge = Anchor::here(0, &seen.items[0]);
                let known = view.history(Cursor::After(edge.clone()), 1).unwrap();
                assert_eq!(known.items, seen.items[1..]);
                assert!(view.now().head.earlier);
                let before = view.history(Cursor::Before(edge.clone()), 200).unwrap();
                assert_eq!((before.start, before.items.len(), before.newer), (0, 2, 2));
                assert_eq!(before.items[0].id, "s1-first");
                assert!(!view.now().head.earlier);
                assert_eq!(view.now().start, 2);
                assert_eq!(view.now().items, seen.items);
                // Old hint, same id. Reading again does not prepend twice.
                assert_eq!(view.history(Cursor::Before(edge), 200).unwrap(), before);
                assert_eq!(view.now().start, 2);
            }
            "outline" => {
                assert_eq!(
                    view.ask(Request::Outline {
                        chat: CHAT.into(),
                        before: 0
                    }),
                    None
                );
                let Some((before, list)) = &view.now().outline else {
                    panic!("no outline")
                };
                assert_eq!((*before, list.len()), (2, 1));
                assert_eq!(list[0].place, 0);
                assert_eq!(
                    (list[0].id.as_str(), list[0].reply.as_str()),
                    ("s1-first", "Early answer")
                );
                assert_eq!(view.now().texts(), ["Recent answer"]);
                assert_eq!(view.now().start, 2);
                continue;
            }
            "closed" | "read" => {
                if case == "closed" {
                    assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), None);
                }
                let text = super::kit::run(&rig, "", &["read", "claude:s1", "--all"]).unwrap();
                assert!(
                    text.contains("Early answer") && text.contains("Recent answer"),
                    "{text}"
                );
                if case == "closed" {
                    assert!(view.now().rows.is_empty());
                    assert!(text.contains("closed"));
                    assert_eq!(view.ask(Request::Reopen { chat: CHAT.into() }), None);
                    view.watch();
                    assert_eq!(view.now().texts(), ["Recent answer"]);
                    continue;
                }
            }
            "replaced" => {
                // A new file at the old name must never become part of this thread.
                let path = Disk(&rig).file("s1");
                std::fs::rename(&path, path.with_extension("old")).unwrap();
                Disk(&rig).claude("s1", "shop", &[("other", "Wrong answer")], "cli");
                for request in [
                    Request::Older {
                        chat: CHAT.into(),
                        before: 0,
                        count: 200,
                    },
                    Request::Look {
                        chat: CHAT.into(),
                        words: "other".into(),
                    },
                ] {
                    assert_eq!(view.ask(request), Some(Refusal::NoReturn));
                }
                assert_eq!(view.now().looked, Some(("other".into(), vec![])));
                assert!(view.now().head.earlier);
                assert_eq!(view.now().texts(), ["Recent answer"]);
                assert_eq!(view.copy("branch", None), Some(Refusal::NoReturn));
                continue;
            }
            "send" => {
                view.send("m1", "more", false);
                let next = view.answered("more");
                assert!(next.head.earlier);
                assert_eq!(next.texts(), ["Recent answer", "Done: more"]);
                assert_eq!(
                    view.ask(Request::Look {
                        chat: CHAT.into(),
                        words: "early".into()
                    }),
                    None
                );
                assert_eq!(view.now().looked, Some(("early".into(), vec![1])));
                assert_eq!(view.now().start, 2);
                assert!(!view.now().head.earlier);
                view.send("m2", "again", false);
                let seen = view.answered("again");
                assert_eq!(seen.texts(), ["Recent answer", "Done: more", "Done: again"]);
                let mut other = rig.view();
                other.watch();
                assert_eq!(
                    other.now().texts(),
                    ["Early answer", "Recent answer", "Done: more", "Done: again"]
                );
                continue;
            }
            "find" => {
                assert_eq!(
                    view.ask(Request::Look {
                        chat: CHAT.into(),
                        words: "EARLY".into()
                    }),
                    None
                );
                assert_eq!(view.now().looked, Some(("EARLY".into(), vec![1])));
                assert_eq!(view.now().start, 2);
            }
            "copy" => {
                assert_eq!(view.copy("branch", None), None);
                let mut copy = rig.view();
                copy.turn_to("branch");
                assert_eq!(copy.now().texts(), ["Early answer", "Recent answer"]);
            }
            _ => {
                assert_eq!(
                    view.ask(Request::Older {
                        chat: CHAT.into(),
                        before: 0,
                        count: 200
                    }),
                    None
                );
                let page = view.now();
                assert_eq!(page.start, 2);
                assert_eq!(page.older.len(), 2);
                assert_eq!(page.older[0].id, "s1-first");
                assert_eq!(page.items, seen.items);
            }
        }
        let mut other = rig.view();
        other.watch();
        assert_eq!(other.now().texts(), ["Early answer", "Recent answer"]);
        assert_eq!(other.now().items.len(), 4);
        rig.crash();
        rig.again();
        let mut view = rig.view();
        view.watch();
        assert_eq!(view.now().texts(), ["Early answer", "Recent answer"]);
        assert_eq!(view.now().items.len(), 4);
    }
}

#[test]
fn a_closed_terminal_session_stays_readable_without_its_old_directory() {
    let rig = Rig::new("past-without-project", EAGER);
    Disk(&rig).claude("s1", "shop", &[("question", "previous answer")], "cli");
    let mut view = rig.view();
    let past = find(&mut view, "question").past.remove(0);
    std::fs::remove_dir(&past.folder).unwrap();
    open(&mut view, CHAT, &past);
    view.watch();
    let before = view.till("saved answer", |s| s.texts() == ["previous answer"]);
    assert_eq!(before.row().folder, past.folder);
    assert!(!before.row().unread);
    let message = Message {
        id: "again".into(),
        text: "more".into(),
        ..Default::default()
    };
    assert_eq!(
        view.ask(Request::Send {
            chat: CHAT.into(),
            message,
            now: false
        }),
        Some(Refusal::MissingFolder),
    );
    let after = view.now();
    assert_eq!(after.items, before.items);
    assert!(after.head.queue.is_empty());
    assert!(!rig.root.join("agent/words").exists());
}

#[test]
fn what_a_terminal_added_is_there_when_the_thread_is_looked_at() {
    let mut rig = Rig::new("past-grown", EAGER);
    let said = [("one", "1")];
    Disk(&rig).claude("s1", "shop", &said, "cli");
    let mut view = rig.view();
    let past = find(&mut view, "one").past.remove(0);
    open(&mut view, CHAT, &past);
    view.watch();
    view.till("the conversation", |s| s.texts() == ["1"]);
    Disk(&rig).claude("s1", "shop", &[("two", "2")], "cli");
    view.watch();
    let seen = view.till("the rest", |s| s.texts() == ["1", "2"]);
    assert_eq!((seen.items.len(), seen.row().unread), (4, false));
    // All of it is in the journal, and nothing twice.
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    assert_eq!(
        view.till("the same", |s| s.items.len() == 4).texts(),
        ["1", "2"]
    );
}

#[test]
fn a_closed_thread_stays_closed_after_an_external_write_and_restart() {
    let mut rig = Rig::new("closed-file", EAGER);
    Disk(&rig).claude("s1", "shop", &[("one", "first")], "cli");
    let mut view = rig.view();
    let past = find(&mut view, "one").past.remove(0);
    open(&mut view, CHAT, &past);
    view.watch();
    let initial = view.till("read", |s| s.texts() == ["first"] && !s.row().reading);
    assert!(!initial.row().unread);
    assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), None);
    assert!(Disk(&rig).file("s1").exists());
    Disk(&rig).claude("s1", "shop", &[("two", "second")], "cli");
    rig.crash();
    rig.again();
    let mut view = rig.view();
    assert!(view.now().rows.is_empty());
    let past = find(&mut view, "one").past.remove(0);
    assert_eq!(past.chat.as_deref(), Some(CHAT));
    assert!(view.now().rows.is_empty());
    assert_eq!(view.ask(Request::Reopen { chat: CHAT.into() }), None);
    view.watch();
    view.till("the other program", |s| s.texts() == ["first", "second"]);
}

#[test]
fn a_terminal_turn_replaces_the_one_saved_error_after_restart() {
    let mut rig = Rig::new("past-error", EAGER);
    let disk = Disk(&rig);
    disk.claude("s1", "shop", &[("one", "first")], "cli");
    disk.known("s1");
    let mut view = rig.view();
    let past = find(&mut view, "one").past.remove(0);
    open(&mut view, CHAT, &past);
    view.watch();
    view.till("first", |s| s.texts() == ["first"]);
    view.send("u2", "count 10 crash", true);
    view.till("the crash", |s| {
        s.problem().is_some() && s.row().ended == Ended::Broken
    });
    assert_eq!(view.ask(Request::Seen { chat: CHAT.into() }), None);
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    let failed = view.till("the saved error", |s| s.problem().is_some());
    assert!(matches!(failed.items.last().unwrap().body, Body::Error(_)));
    assert_eq!(
        failed
            .items
            .iter()
            .filter(|i| matches!(i.body, Body::Error(_)))
            .count(),
        1
    );
    Disk(&rig).claude("s1", "shop", &[("two", "second")], "cli");
    view.watch();
    // The stand-in wrote the intermediate turn to the SDK log before
    // crashing. Keep it when the terminal supplies the next turn.
    let fixed = view.till("continued in a terminal", |s| {
        s.texts() == ["first", "Done: count 10 crash", "second"]
    });
    assert!(fixed.problem().is_none());
}

#[test]
fn a_conversation_open_elsewhere_is_left_alone() {
    let rig = Rig::new("past-live", USUAL);
    let disk = Disk(&rig);
    disk.claude("s1", "shop", &[("Fix it", "ok")], "cli");
    disk.known("s1");
    let open_there = rig.root.join("home/.claude/sessions/1.json");
    std::fs::create_dir_all(open_there.parent().unwrap()).unwrap();
    let live = json!({"sessionId": "s1", "pid": std::process::id(), "entrypoint": "cli", "status": "busy", "name": "The login", "nameSource": "auto"});
    std::fs::write(&open_there, live.to_string()).unwrap();
    let mut view = rig.view();
    let past = find(&mut view, "login").past.remove(0);
    let live = Some(Live {
        app: "cli".into(),
        busy: true,
    });
    assert_eq!(
        (&past.title[..], past.live.clone()),
        ("The login", live.clone())
    );
    open(&mut view, CHAT, &past);
    view.watch();
    assert_eq!(
        view.till("the row", |s| s.row().live.is_some()).row().live,
        live
    );
    let session = view.till("loaded", |s| s.texts() == ["ok"] && !s.row().reading);
    assert_eq!(
        view.ask(clear_request(session.row(), "elsewhere")),
        Some(Refusal::InUse)
    );
    assert_eq!(view.now().texts(), ["ok"]);
    let started = Instant::now();
    view.send("m1", "more", false);
    let why = |s: &Seen| match s.items.last().map(|i| &i.body) {
        Some(Body::Error(p)) => Some(p.why.clone()),
        _ => None,
    };
    let seen = view.till("the refusal", |s| why(s).is_some());
    let waited = started.elapsed();
    assert!(
        (Duration::from_secs(3)..Duration::from_secs(6)).contains(&waited),
        "{waited:?}"
    );
    assert!(!rig.root.join("agent/pid").exists());
    assert_eq!(
        (why(&seen), seen.head.queue.len()),
        (Some(Why::InTerminal), 1)
    );
    // Closed there, it goes on here.
    std::fs::remove_file(&open_there).unwrap();
    view.send("m2", "now", true);
    let seen = view.till("the answers", |s| s.texts().last() == Some(&"Done: more"));
    assert!(seen.texts().contains(&"Done: now") && seen.row().live.is_none());
}

fn open_in_terminal(rig: &Rig) -> (View, PathBuf) {
    let disk = Disk(rig);
    disk.claude("s1", "shop", &[("Checkout page", "initial")], "cli");
    disk.known("s1");
    let file = rig.root.join("home/.claude/sessions/1.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let live =
        json!({"sessionId":"s1", "pid":std::process::id(), "entrypoint":"cli", "status":"busy"});
    std::fs::write(&file, live.to_string()).unwrap();
    let mut view = rig.view();
    let past = find(&mut view, "checkout").past.remove(0);
    open(&mut view, CHAT, &past);
    view.watch();
    view.till("loaded in both programs", |s| {
        s.texts() == ["initial"] && s.row().live.is_some()
    });
    (view, file)
}

#[test]
fn a_terminal_closing_during_the_wait_keeps_the_last_answer_ahead_of_queued_sends() {
    let rig = Rig::new("past-release", USUAL);
    let (mut view, live) = open_in_terminal(&rig);
    view.send("1", "first", false);
    view.send("2", "second", false);
    view.till("waiting for the other program", |s| s.head.queue.len() == 2);
    assert!(!rig.root.join("agent/pid").exists());
    Disk(&rig).claude("s1", "shop", &[("final", "last")], "cli");
    std::fs::remove_file(live).unwrap();
    let done = view.answered("second");
    assert_eq!(
        done.texts(),
        ["initial", "last", "Done: first", "Done: second"]
    );
    assert!(done.row().live.is_none());
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/s1")).unwrap(),
        "first\nsecond\n"
    );
}

#[test]
fn a_refused_send_stays_held_when_the_terminal_writes_its_last_answer() {
    let mut rig = Rig::new("past-release-late", EAGER);
    let (mut view, live) = open_in_terminal(&rig);
    view.send("1", "first", false);
    view.till("the send was refused", |s| {
        s.problem().is_some_and(|p| p.why == Why::InTerminal)
    });
    Disk(&rig).claude("s1", "shop", &[("final", "last")], "cli");
    std::fs::remove_file(live).unwrap();
    view.watch();
    let updated =
        |s: &Seen| s.texts().contains(&"last") && s.row().live.is_none() && !s.row().reading;
    let refreshed = view.till("the terminal's last write", updated);
    assert_eq!(refreshed.head.queue.len(), 1);
    assert!(!refreshed.head.queue[0].now);
    assert!(refreshed.head.queue_paused);
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    let restored = view.till("the held send", updated);
    assert_eq!(restored.head.queue, refreshed.head.queue);
    assert!(restored.head.queue_paused);
    assert!(!rig.root.join("agent/pid").exists());
    // A replayed Send cannot authorize it either. Only the explicit
    // Deliver for the turn and destination seen by the person can do so.
    view.send("1", "first", true);
    assert_eq!(
        view.ask(Request::Deliver {
            chat: CHAT.into(),
            message: "1".into(),
            turn: restored.row().turn,
            target: None,
        }),
        None
    );
    let sent = view.answered("first");
    assert_eq!(sent.texts(), ["initial", "last", "Done: first"]);
    assert!(!sent.head.queue_paused);
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/s1")).unwrap(),
        "first\n"
    );
}

#[test]
fn claude_live_names_have_a_source_and_refresh_while_a_terminal_is_open() {
    let rig = Rig::new("claude-live-names", USUAL);
    let disk = Disk(&rig);
    disk.claude("s1", "shop", &[("Checkout page", "ok")], "cli");
    let file = rig.root.join("home/.claude/sessions/1.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let write = |source: &str, name: &str, status: &str| {
        std::fs::write(
            &file,
            json!({
                "sessionId": "s1", "pid": std::process::id(), "entrypoint":"editor",
                "status":status, "name":name, "nameSource":source,
            })
            .to_string(),
        )
        .unwrap();
    };
    write("generated", "Quiet river", "busy");
    let mut view = rig.view();
    let original = find(&mut view, "checkout").past.remove(0);
    assert_eq!(original.title, "Checkout page");
    assert_eq!(
        original.live,
        Some(Live {
            app: "editor".into(),
            busy: true
        })
    );
    assert!(find(&mut view, "quiet").past.is_empty());
    write("user", "Delivery page", "idle");
    let renamed = find(&mut view, "delivery").past.remove(0);
    assert_eq!(renamed.title, "Delivery page");
    assert_eq!(
        renamed.live,
        Some(Live {
            app: "editor".into(),
            busy: false
        })
    );
    write("auto", "Billing page", "busy");
    let updated = find(&mut view, "billing").past.remove(0);
    assert_eq!(updated.title, "Billing page");
    assert_eq!(updated.live, original.live);
    std::fs::remove_file(file).unwrap();
    let gone = find(&mut view, "checkout").past.remove(0);
    assert!(gone.live.is_none());
    assert_eq!(gone.title, original.title);
}

#[test]
fn first_window_hands_projects_over_only_once() {
    let root = std::env::temp_dir().join(format!("hn-{}-adopt", uuid::Uuid::new_v4().simple()));
    let mut rig = Rig::with_setup(root, EAGER, |root| {
        let home = ::client::Home::at(root.join("state")).unwrap();
        std::fs::write(home.first_projects(),r#"{"pinned":["/w/shop"],"added":["/w/shop"],"hidden":["/w/site"],"used":[["/w/other",99]]}"#).unwrap();
    });
    let mut view = rig.view();
    let first = |s: &Seen| {
        s.projects.pinned == ["/w/shop"]
            && s.projects.added == ["/w/shop"]
            && s.projects.hidden == ["/w/site"]
            && s.projects.used.is_empty()
    };
    view.till("the old list in the first window", first);
    rig.view().till("the same list in the other window", first);
    assert_eq!(
        view.ask(Request::Project {
            path: "/w/shop".into(),
            turn: Turn::Hide
        }),
        None
    );
    rig.crash();
    std::fs::write(rig.home().first_projects(), b"invalid stale data").unwrap();
    rig.again();
    rig.view().till("a removed project stays out", |s| {
        s.projects.added.is_empty()
            && s.projects.pinned.is_empty()
            && s.projects.hidden == ["/w/site", "/w/shop"]
    });
}

#[test]
fn the_list_of_projects_is_the_persons() {
    let mut rig = Rig::new("projects", EAGER);
    let (mut view, other) = (rig.view(), rig.view());
    for (path, turn) in [("/w/shop", Turn::Add), ("/w/site", Turn::Hide)] {
        let path = path.to_owned();
        assert_eq!(view.ask(Request::Project { path, turn }), None);
    }
    let both = |s: &Seen| s.projects.added == ["/w/shop"] && s.projects.hidden == ["/w/site"];
    other.till("the same in every window", both);
    rig.crash();
    rig.again();
    rig.view().till("the same after a restart", both);
}

#[test]
fn cleared_thread_keeps_its_pin_and_never_resumes_a_previous_speaker() {
    let mut rig = Rig::new("fresh-switch", EAGER);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("1", "shop", false);
    view.answered("shop");
    assert_eq!(
        view.ask(Request::Pin {
            chat: CHAT.into(),
            on: true
        }),
        None
    );
    let first = view.till("pin", |s| s.row().pinned > 0 && s.row().session.is_some());
    let prev = first.row().session.clone().unwrap();
    let pass = |v: &mut View, agent: &str, id: &str, text: &str| {
        assert_eq!(
            v.ask(Request::Pass {
                chat: CHAT.into(),
                message: Message {
                    id: id.into(),
                    text: text.into(),
                    ..Default::default()
                },
                next: NextAgent {
                    agent: agent.into(),
                    ..Default::default()
                }
            }),
            None
        );
        v.answered_by(text, agent);
        v.till("session", |s| s.row().session.is_some())
    };
    let second = pass(&mut view, "claude", "2", "site");
    let old = second.row().session.clone().unwrap();
    assert_eq!(second.rows.len(), 1);
    assert_eq!(second.row().pinned, first.row().pinned);
    assert_eq!(second.row().opened, first.row().opened);
    let found = find(&mut view, &prev);
    assert_eq!(found.past.len(), 1);
    assert_eq!(found.past[0].chat.as_deref(), Some(CHAT));
    view.send("3", "/clear", false);
    view.answered("/clear");
    let clear = view.till("fresh history", |s| {
        s.row().session.as_ref().is_some_and(|k| k != &old)
    });
    assert_eq!(clear.rows.len(), 1);
    assert_eq!(clear.row().pinned, first.row().pinned);
    assert!(
        clear
            .items
            .iter()
            .any(|i| matches!(i.body, Body::Note(Note::Cleared)))
    );
    assert!(!clear.texts().contains(&"Done: shop"));
    assert!(!clear.texts().contains(&"Done: site"));
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    view.till("saved clear", |s| {
        s.items
            .iter()
            .any(|i| matches!(i.body, Body::Note(Note::Cleared)))
    });
    let saved = find(&mut view, &old);
    assert_eq!(saved.past.len(), 1, "{:?}", saved.past);
    assert_eq!(saved.past[0].session, old);
    assert_eq!(saved.past[0].chat, None);
    let back = pass(&mut view, "codex", "4", "recall");
    assert_ne!(back.row().session.as_deref(), Some(prev.as_str()));
    assert!(
        !back
            .texts()
            .iter()
            .any(|s| s.contains("shop") || s.contains("Done: site"))
    );
    assert_eq!(back.row().pinned, first.row().pinned);
}

#[test]
fn terminal_lookups_match_start_times_and_live_processes_without_opening_chats() {
    let rig = Rig::new("terminals", EAGER);
    let disk = Disk(&rig);
    let when = millis();
    disk.codex(&[
        ("new-session", "shop", "cart"),
        ("other-session", "site", "home"),
    ]);
    disk.claude("shop-session", "shop", &[("check", "checked")], "cli");
    let active = rig.root.join("home/.claude/sessions/1.json");
    std::fs::create_dir_all(active.parent().unwrap()).unwrap();
    std::fs::write(active,json!({"sessionId":"shop-session","pid":std::process::id(),"entrypoint":"cli","status":"busy"}).to_string()).unwrap();
    let mut view = rig.view();
    let local = |key: &str, agent: &str| TerminalProbe {
        key: key.into(),
        agent: agent.into(),
        folder: disk.folder("shop"),
        ..Default::default()
    };
    let probes = vec![
        TerminalProbe {
            since: Some(when),
            ..local("t1", "codex")
        },
        TerminalProbe {
            pids: vec![std::process::id()],
            ..local("t2", "claude")
        },
    ];
    assert_eq!(
        view.ask(Request::TerminalSessions {
            generation: 7,
            probes
        }),
        None
    );
    let seen = view.till(
        "terminal matches",
        |s| matches!(&s.terminals,Some((7,list)) if list.len()==2),
    );
    assert!(seen.rows.is_empty() && seen.sought.is_none());
    let found = seen.terminals.unwrap().1;
    assert_eq!(found[0].1.title, "cart");
    assert_eq!(found[1].1.title, "check");
    assert_eq!(
        view.ask(Request::Past {
            words: "site".into()
        }),
        None
    );
    let seen = view.till("independent search", |s| {
        s.sought == Some(("site".into(), false))
    });
    assert!(seen.past.iter().any(|p| p.session == "other-session"));
}

#[test]
fn naming_or_pinning_an_unopened_terminal_session_does_not_read_or_resume_it() {
    use talk::wire::Bookmark;
    let mut rig = Rig::new("bookmark", EAGER);
    Disk(&rig).claude("session-one", "shop", &[("Basket", "ready")], "cli");
    let mut view = rig.view();
    let past = find(&mut view, "basket").past.remove(0);
    let change = |change| Request::Remember {
        past: Box::new(past.clone()),
        change,
    };
    assert_eq!(
        view.ask(change(Bookmark::Name("  Shop   cart ".into()))),
        None
    );
    let result = find(&mut view, "cart");
    assert_eq!(titles(&result), ["Shop cart"]);
    assert!(result.rows.is_empty());
    let id = result.past[0].chat.clone().unwrap();
    rig.crash();
    rig.again();
    let mut view = rig.view();
    let by_old = find(&mut view, "basket");
    assert_eq!(titles(&by_old), ["Shop cart"]);
    assert!(by_old.rows.is_empty());
    assert_eq!(view.ask(change(Bookmark::Pin)), None);
    let pinned = view.till("a pinned row", |s| {
        s.rows.iter().any(|r| r.chat == id && r.pinned > 0)
    });
    assert!(!pinned.rows[0].reading && pinned.items.is_empty());
    assert!(!rig.root.join("agent/session-one").exists());
    rig.crash();
    rig.again();
    let mut view = rig.view();
    let pinned = view.till("the same pin", |s| {
        s.rows.iter().any(|r| r.chat == id && r.pinned > 0)
    });
    assert!(!pinned.rows[0].reading && pinned.items.is_empty());
    view.turn_to(&id);
    let read = view.till("the saved exchange", |s| s.texts() == ["ready"]);
    assert_eq!(read.rows[0].title, Title::Words("Shop cart".into()));
    assert_eq!(view.ask(Request::Close { chat: id }), None);
    assert_eq!(view.ask(change(Bookmark::Name("Paid".into()))), None);
    let closed = find(&mut view, "paid");
    assert!(closed.rows.is_empty());
    assert_eq!(titles(&closed), ["Paid"]);
}

#[test]
fn returning_from_a_terminal_preserves_position_through_the_journal() {
    let mut rig = Rig::new("order", EAGER);
    Disk(&rig).claude("session-one", "shop", &[("Basket", "ready")], "cli");
    let mut view = rig.view();
    let past = find(&mut view, "basket").past.remove(0);
    let switch = |chat: &str, at| Request::Open {
        chat: chat.into(),
        agent: past.agent.clone(),
        session: past.session.clone(),
        folder: past.folder.clone(),
        title: past.title.clone(),
        terminal_opened: Some(at),
    };
    assert_eq!(view.ask(switch(CHAT, 10)), None);
    view.till("where the terminal was", |s| {
        s.rows
            .iter()
            .any(|r| r.chat == CHAT && r.opened == 10 && !r.reading)
    });
    let named = |s: &Seen| {
        s.rows
            .first()
            .is_some_and(|r| r.title.words() == Some("My basket"))
    };
    assert_eq!(
        view.ask(Request::Rename {
            chat: CHAT.into(),
            name: "My basket".into()
        }),
        None
    );
    view.till("the person's title", named);
    assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), None);
    assert_eq!(view.ask(switch("c2", 30)), None);
    view.till("the previous chat at the position of its terminal", |s| {
        s.rows.len() == 1 && s.row().opened == 30 && s.row().chat == CHAT && named(s)
    });
    assert_eq!(view.ask(switch("c3", 50)), None);
    view.till("the already open copy keeps its position", |s| {
        s.is.len() == 2 && s.row().opened == 30
    });
    rig.crash();
    rig.again();
    let again = rig.view();
    again.till("the same place after restart", |s| {
        s.rows.len() == 1 && s.row().opened == 30 && s.row().chat == CHAT && named(s)
    });
}

fn clear_request(row: &Row, key: &str) -> Request {
    Request::Clear {
        chat: CHAT.into(),
        turn: row.turn,
        session: row.session.clone(),
        ticket: key.into(),
    }
}

#[test]
fn starting_over_keeps_the_row_on_restart_and_does_not_clear_a_later_turn() {
    for agent in ["claude", "codex", "kimi"] {
        let mut rig = Rig::new("start-over", USUAL);
        if agent == "kimi" {
            rig.install_acp(".kimi-code/bin", "kimi");
        }
        let mut v = rig.view();
        v.begin(&rig, agent);
        let empty = v.till("empty", |s| s.rows.iter().any(|r| r.chat == CHAT));
        assert_eq!(
            v.ask(clear_request(empty.row(), "empty")),
            Some(Refusal::EmptyConversation)
        );
        v.send("one", "shop", false);
        v.answered("shop");
        assert_eq!(
            v.ask(Request::Pin {
                chat: CHAT.into(),
                on: true
            }),
            None
        );
        let old = v.till("pinned", |s| {
            s.row().session.is_some() && s.row().pinned > 0
        });
        let clear = clear_request(old.row(), "first");
        assert_eq!(v.ask(clear.clone()), None);
        let fresh = |s: &Seen| {
            s.row().session.is_none()
                && s.items.len() == 1
                && matches!(s.items[0].body, Body::Note(Note::Cleared))
        };
        let check = |s: Seen| {
            assert_eq!(s.row().pinned, old.row().pinned);
            assert_eq!(s.row().opened, old.row().opened);
            assert_eq!(s.row().title, old.row().title);
            assert_eq!(s.head.context, None);
            assert_eq!(s.head.model, None);
            assert!(s.head.queue.is_empty() && s.head.tasks.is_empty());
        };
        check(v.till("fresh", fresh));
        rig.crash();
        if agent == "kimi" {
            std::fs::write(rig.root.join("agent/session-id"), "site").unwrap();
        }
        rig.again();
        v = rig.view();
        v.watch();
        check(v.till("still fresh", fresh));
        assert_eq!(v.ask(clear.clone()), None);
        v.send("two", "site", false);
        let current = v.answered("site");
        assert!(!current.texts().contains(&"Done: shop"));
        assert_ne!(current.row().session, old.row().session);
        assert_eq!(v.ask(clear), None);
        assert_eq!(
            v.ask(clear_request(old.row(), "stale")),
            Some(Refusal::Over)
        );
        v.send("three", "next", false);
        let last = v.answered("next");
        assert!(last.texts().contains(&"Done: site"));
    }
}

#[test]
fn starting_over_waits_for_the_turn_background_jobs_and_the_held_queue() {
    let rig = Rig::new("clear-busy", USUAL);
    let mut v = rig.view();
    v.begin(&rig, "claude");
    v.send("one", "ask", false);
    let question = v.till("question", |s| !s.head.asks.is_empty());
    assert_eq!(
        v.ask(clear_request(question.row(), "one")),
        Some(Refusal::PendingWork)
    );
    v.send("two", "site", false);
    v.stop();
    let stopped = v.till("stopped", |s| {
        s.row().ended == Ended::Stopped && s.head.queue.len() == 1
    });
    assert_eq!(
        v.ask(clear_request(stopped.row(), "two")),
        Some(Refusal::PendingWork)
    );
    assert_eq!(
        v.ask(Request::Unqueue {
            chat: CHAT.into(),
            message: "two".into()
        }),
        None
    );
    v.send("three", "reviewer back", false);
    let back = v.answered("reviewer back");
    assert!(!back.head.jobs.is_empty());
    assert_eq!(
        v.ask(clear_request(back.row(), "three")),
        Some(Refusal::PendingWork)
    );
    assert_eq!(
        v.ask(Request::StopJob {
            chat: CHAT.into(),
            job: back.head.jobs[0].id.clone()
        }),
        None
    );
}

#[test]
fn codex_compaction_waits_for_the_answer_and_survives_replay_without_a_prompt() {
    let mut rig = Rig::new("compact", USUAL);
    let mut v = rig.view();
    v.begin(&rig, "codex");
    v.send("one", "ask", true);
    // The question and the session in the sidebar arrive on separate streams.
    let asking = v.till("question and session", |s| {
        !s.head.asks.is_empty() && s.row().session.is_some()
    });
    let session = asking.row().session.as_deref().unwrap();
    v.send("c", COMPACT, true);
    let waiting = v.till("queued", |s| s.head.queue.len() == 1);
    assert!(!waiting.head.queue[0].now);
    v.answer(Answer::Allow);
    let ready = |s: &Seen| {
        s.head.status == Status::Idle
            && s.items.last().is_some_and(|i| {
                i.id == "c" && matches!(i.body, Body::Note(Note::Compacted { .. }))
            })
    };
    let compact = v.till("compacted", ready);
    assert_eq!(compact.row().session.as_deref(), Some(session));
    assert_eq!(compact.head.context.map(|c| c.0), Some(3000));
    assert_eq!(
        compact
            .items
            .iter()
            .filter(|i| matches!(i.body, Body::User(_)))
            .count(),
        1
    );
    rig.crash();
    rig.again();
    v = rig.view();
    v.watch();
    v.till("still compacted", ready);
    v.send("c", COMPACT, true);
    v.send("two", "site", true);
    let last = v.answered("site");
    assert_eq!(
        last.items
            .iter()
            .filter(|i| matches!(i.body, Body::Note(Note::Compacted { .. })))
            .count(),
        1
    );
    let calls = std::fs::read_to_string(rig.root.join("agent/compacted")).unwrap();
    assert_eq!(calls.lines().collect::<Vec<_>>(), [session]);
}

#[test]
fn an_old_session_opens_apart_and_the_current_thread_keeps_its_access() {
    for agent in ["claude", "codex"] {
        let mut rig = Rig::new("retired", EAGER);
        let mut v = rig.view();
        v.begin(&rig, agent);
        assert_eq!(
            v.ask(Request::Set {
                chat: CHAT.into(),
                settings: Settings {
                    access: Some(Access::Edits),
                    ..Default::default()
                }
            }),
            None
        );
        v.send("one", "shop", false);
        v.answered("shop");
        let old = v.till("saved session", |s| {
            s.row().session.is_some() && s.row().settings.access == Some(Access::Edits)
        });
        let id = old.row().session.clone().unwrap();
        if agent == "codex" {
            Disk(&rig).codex(&[(&id, "", "shop")]);
        }
        assert_eq!(v.ask(clear_request(old.row(), "start-over")), None);
        v.till("cleared", |s| {
            s.row().session.is_none() && s.items.len() == 1
        });
        v.send("two", "site", false);
        let next = v.answered_by("site", agent);
        assert_eq!(next.row().settings.access, Some(Access::Edits));
        assert_ne!(next.row().session.as_deref(), Some(id.as_str()));
        rig.crash();
        rig.again();
        let mut original = rig.view();
        original.watch();
        original.answered_by("site", agent);
        let mut history = rig.view();
        let retired = find(&mut history, &id);
        let entry = retired
            .past
            .iter()
            .find(|p| p.session == id)
            .unwrap_or_else(|| panic!("{agent} {:?}", retired.past));
        assert!(entry.chat.is_none());
        open(&mut history, "reopened", entry);
        history.turn_to("reopened");
        history.watch();
        let saved = history.till("original prompt", |s| {
            s.items
                .iter()
                .any(|i| matches!(&i.body,Body::User(u) if u.text=="shop"))
        });
        assert!(!saved.texts().contains(&"Done: site"));
        assert_eq!(original.now().row().session, next.row().session);
        assert_eq!(original.now().texts(), ["Done: site"]);
    }
}

#[test]
fn claude_compaction_with_instructions_never_interrupts_the_current_turn() {
    let rig = Rig::new("context", USUAL);
    let mut v = rig.view();
    v.begin(&rig, "claude");
    v.send("one", "ask", true);
    v.till("question", |s| !s.head.asks.is_empty());
    let words = "/compact keep dates";
    v.send("two", words, true);
    let s = v.till("compact later", |s| s.head.queue.len() == 1);
    assert!(!s.head.queue[0].now);
    assert_eq!(s.head.queue[0].text, words);
    v.answer(Answer::Allow);
    v.answered(words);
}

#[test]
#[ignore = "a measurement of the release build"]
fn weight_of_a_quarter_gigabyte_session() {
    use crate::weight::weight;
    use std::sync::atomic::{AtomicBool, Ordering};
    use talk::history::{Anchor, Cursor};

    let rig = Rig::new("past-size", EAGER);
    let disk = Disk(&rig);
    disk.claude("s1", "shop", &[("first", "Early answer")], "cli");
    // A sparse unparseable line is the worst case for a simple read_until.
    // The test home only occupies the few blocks containing actual records.
    let mut f = File::options().append(true).open(disk.file("s1")).unwrap();
    f.set_len(f.metadata().unwrap().len() + (256 << 20))
        .unwrap();
    writeln!(f).unwrap();
    drop(f);
    disk.claude("s1", "shop", &[("last", "Recent answer")], "cli");
    disk.known("s1");

    let mut view = rig.view();
    let past = find(&mut view, "first").past.remove(0);
    let pid = rig.engine.id() as i32;
    let base = weight(pid);
    let done = AtomicBool::new(false);
    let peak = std::thread::scope(|scope| {
        let sample = scope.spawn(|| {
            let mut peak = base;
            while !done.load(Ordering::Acquire) {
                peak = peak.max(weight(pid));
                std::thread::sleep(Duration::from_millis(2));
            }
            peak
        });
        struct Stop<'a>(&'a AtomicBool);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let stop = Stop(&done);
        open(&mut view, CHAT, &past);
        view.watch();
        let latest = view.till("the end", |s| s.texts() == ["Recent answer"]);
        assert!(latest.head.earlier);
        let edge = Anchor::here(0, &latest.items[0]);
        let before = view.history(Cursor::Before(edge), 200).unwrap();
        assert_eq!((before.start, before.items.len(), before.newer), (0, 2, 2));
        assert_eq!(before.items[0].id, "s1-first");
        assert_eq!(view.now().items, latest.items);
        drop(stop);
        sample.join().unwrap()
    });
    eprintln!("256 MiB record, engine before {base:.2} MB, peak {peak:.2} MB");
    assert!(peak - base < 32., "grew by {:.2} MB", peak - base);
}

#[test]
fn two_windows_find_one_replacement_and_neither_can_restore_an_explicit_close() {
    let mut rig = Rig::new("recover-list", EAGER);
    let disk = Disk(&rig);
    disk.claude("once", "shop", &[("tea", "yes")], "cli");
    let past = Past {
        chat: Some("lost".into()),
        session: "once".into(),
        agent: "claude".into(),
        folder: disk.folder("shop"),
        title: "Shopping cart".into(),
        created: 59,
        updated: 67,
        ..Past::default()
    };
    let request = || Request::Recover {
        past: Box::new(past.clone()),
    };
    let mut first = rig.view();
    let mut second = rig.view();
    assert_eq!(first.ask(request()), None);
    let next = first.till("recovered", |s| !s.is.is_empty()).is[0]
        .1
        .clone();
    assert_ne!(next, "lost");
    assert_eq!(second.ask(request()), None);
    assert_eq!(
        second.till("same", |s| !s.is.is_empty()).is[0],
        ("lost".into(), next.clone())
    );
    first.turn_to(&next);
    let ready = first.till("original words", |s| s.texts() == ["yes"]);
    assert_eq!(ready.row().opened, 59);
    assert_eq!(ready.row().title.words(), Some("Shopping cart"));
    assert_eq!(ready.row().session.as_deref(), Some("once"));
    assert_eq!(ready.rows.len(), 1);
    assert_eq!(rig.hosts(), 0);
    assert_eq!(first.ask(Request::Close { chat: next.clone() }), None);
    rig.crash();
    rig.again();
    let mut view = rig.view();
    assert_eq!(view.ask(request()), Some(Refusal::NoChat));
    assert_eq!(
        view.ask(Request::Recover {
            past: Box::new(Past {
                chat: Some(next),
                ..past
            })
        }),
        Some(Refusal::NoChat)
    );
    assert!(view.now().rows.is_empty());
    assert_eq!(rig.hosts(), 0);
}

#[test]
fn recalling_a_prompt_uses_the_local_journal_without_reopening_a_closed_chat() {
    use talk::recall::{Answer, Query};
    let rig = Rig::new("prompt-search", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "Blue house", false);
    view.answered("Blue house");
    assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), None);
    assert_eq!(
        view.ask(Request::Recall {
            ticket: 5,
            query: Query::Search("HOUSE blue".into()),
        }),
        None
    );
    let result = view.till("saved prompts", |s| matches!(s.recall, Some((5, _))));
    let Some((_, Answer::Hits(hits))) = result.recall else {
        panic!("no matches")
    };
    assert_eq!(hits.len(), 1);
    let hit = &hits[0];
    assert_eq!(hit.key.chat, CHAT);
    assert_eq!(hit.preview, "Blue house");
    assert_eq!(
        view.ask(Request::Recall {
            ticket: 6,
            query: Query::Read(hit.key.clone()),
        }),
        None
    );
    let result = view.till("the original words", |s| matches!(s.recall, Some((6, _))));
    assert_eq!(result.recall, Some((6, Answer::Text("Blue house".into()))));
    assert!(result.rows.is_empty());
    assert!(rig.view().now().rows.is_empty());
}
