//! A second Codex thread continues while the first one leaves or the
//! windows ask about the two accounts. All programs here are stand-ins.
use super::*;
use std::fs;

#[test]
fn the_first_cli_installed_after_startup_can_answer_without_a_restart() {
    let name = format!("hn-{}-first-cli", uuid::Uuid::new_v4().simple());
    let rig = Rig::with_setup(std::env::temp_dir().join(name), USUAL, |root| {
        // Keep both stand-ins outside the isolated home until after Hello.
        fs::rename(root.join("home/.local/bin"), root.join("offline")).unwrap();
        fs::create_dir(root.join("home/.local/bin")).unwrap();
    });
    let mut view = rig.view();
    assert!(!view.agents("codex").installed);
    assert!(view.now().agents.iter().all(|a| !a.installed));

    fs::rename(
        rig.root.join("offline/codex"),
        rig.root.join("home/.local/bin/codex"),
    )
    .unwrap();
    // Opening the agent picker refreshes the catalogue on the same connection.
    assert_eq!(view.ask(Request::Agents), None);
    assert!(view.agents("codex").installed);
    assert!(!view.agents("claude").installed);
    assert!(!rig.root.join("agent/pid").exists());

    view.begin(&rig, "codex");
    view.send("1", "shop", true);
    assert_eq!(view.answered_by("shop", "codex").texts(), ["Done: shop"]);
}

fn streaming(rig: &Rig) -> View {
    let mut site = rig.view();
    assert_eq!(
        site.ask(Request::New {
            chat: "site".into(),
            agent: "codex".into(),
            folder: rig.root.join("work").to_string_lossy().into_owned(),
            settings: Settings::default(),
        }),
        None
    );
    site.turn_to("site");
    site.send("1", "hold stream", false);
    site.till("first paragraph", |s| {
        s.texts() == ["Working"] && s.head.status == Status::Working
    });
    site
}

fn finish(rig: &Rig, site: &View) {
    fs::write(rig.root.join("agent/retry-go"), "").unwrap();
    let done = site.answered("hold stream");
    assert_eq!(done.texts(), ["Working", "Done: hold stream"]);
    let session = done.row().session.as_deref().unwrap();
    assert_eq!(
        fs::read_to_string(rig.root.join("agent").join(session))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

const WORK: &str = "shell reviewer back";

fn working(rig: &Rig) -> View {
    let mut view = rig.view();
    view.begin(rig, "codex");
    view.send("1", WORK, false);
    view.answered(WORK);
    let live = view.till("both jobs", |s| {
        s.row().going.is_some() && s.head.jobs.len() == 2
    });
    assert!(live.head.jobs.iter().all(|j| j.back));
    assert_eq!(live.head.jobs.iter().filter(|j| j.agent).count(), 1);
    view
}

fn released(rig: &Rig, pid: i32, other: i32, state: &Seen) {
    let calls = |id| rig.root.join(format!("agent/leave-{id}"));
    assert!(!calls(other).exists());
    let lines = fs::read_to_string(calls(pid)).unwrap();
    let replies: Vec<serde_json::Value> = lines
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let methods: Vec<_> = replies
        .iter()
        .map(|r| r["method"].as_str().unwrap())
        .collect();
    assert_eq!(
        methods,
        [
            "turn/interrupt",
            "thread/backgroundTerminals/clean",
            "thread/unsubscribe"
        ]
    );
    let kid = state.head.jobs.iter().find(|job| job.agent).unwrap();
    assert_eq!(
        replies[0]["params"],
        json!({"threadId": kid.id, "turnId": "review"})
    );
    for r in &replies[1..] {
        assert_eq!(r["params"], json!({"threadId": state.row().session}));
    }
}

#[test]
fn the_agent_has_lower_scheduling_priority_than_its_window() {
    // SAFETY: both this window stand-in and the child query only themselves.
    let here = || unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
    let inherited = here();
    let rig = Rig::new("priority", USUAL);
    fs::write(rig.root.join("agent/report-priority"), "").unwrap();
    let mut shop = rig.view();
    shop.begin(&rig, "codex");
    shop.send("one", "cart", false);
    shop.answered("cart");
    let child: i32 = fs::read_to_string(rig.root.join("agent/own-priority"))
        .unwrap()
        .parse()
        .unwrap();
    assert!(child >= 5 && child >= inherited);
    if inherited < 19 {
        assert!(child > inherited);
    }
    assert_eq!(here(), inherited);
}

#[test]
fn closing_codex_ends_only_its_command_and_subagent_while_another_streams() {
    let mut rig = Rig::new("codex-leave", USUAL);
    fs::write(rig.root.join("agent/observe-leave"), "").unwrap();
    let mut first = working(&rig);
    let (own, shell) = (rig.agent(), rig.pid("shell"));
    let site = streaming(&rig);
    let other = rig.agent();
    assert_ne!(other, own);
    assert_eq!(
        first.ask(Request::Close { chat: CHAT.into() }),
        Some(Refusal::StillWorking)
    );
    let state = first.now();
    let turn = state.row().turn;
    assert_eq!(
        first.ask(Request::StopAndClose {
            chat: CHAT.into(),
            turn
        }),
        None
    );
    until("only the other agent remains", || {
        !alive(own) && !alive(shell) && rig.hosts() == 1
    });
    assert!(alive(other));
    released(&rig, own, other, &state);
    assert_eq!(site.now().head.status, Status::Working);
    rig.crash();
    rig.again();
    let mut resumed = rig.view();
    resumed.turn_to("site");
    assert_eq!(resumed.now().texts(), ["Working"]);
    finish(&rig, &resumed);
    assert!(alive(other));
    let mut closed = rig.view();
    assert_eq!(closed.ask(Request::Reopen { chat: CHAT.into() }), None);
    closed.watch();
    let saved = closed.now();
    assert!(saved.head.jobs.is_empty() && saved.row().going.is_none());
    assert_eq!(saved.texts(), [format!("Done: {WORK}")]);
    assert_eq!(rig.hosts(), 1);
}

#[test]
fn a_terminal_waits_for_both_codex_jobs_without_interrupting_a_second_chat() {
    let rig = Rig::new("codex-lease", USUAL);
    fs::write(rig.root.join("agent/observe-leave"), "").unwrap();
    let mut first = working(&rig);
    let (own, shell) = (rig.agent(), rig.pid("shell"));
    let site = streaming(&rig);
    let other = rig.agent();
    let state = first.now();
    let session = state.row().session.as_deref().unwrap();
    let lease = uuid::Uuid::new_v4().to_string();
    let mut cli = Rig::command(&rig.root, USUAL)
        .current_dir(rig.root.join("work"))
        .arg("terminal")
        .arg(rig.home().path())
        .args(["codex", "{}", "resume", CHAT, session, &lease])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    until("the CLI wants this session", || {
        rig.home().path().join(format!("terminal-{lease}")).exists()
    });
    let opened = rig.root.join("agent/cli-open");
    for agent in [true, false] {
        let job = state
            .head
            .jobs
            .iter()
            .find(|j| j.agent == agent)
            .unwrap()
            .id
            .clone();
        let stop = || Request::StopJob {
            chat: CHAT.into(),
            job: job.clone(),
        };
        assert_eq!(
            first.ask(Request::Terminal {
                version: VERSION,
                chat: CHAT.into(),
                agent: "codex".into(),
                session: session.into(),
                lease: lease.clone()
            }),
            Some(Refusal::InUse)
        );
        assert!(!opened.exists() && alive(own) && alive(shell));
        if !agent {
            // The final job can take longer than the old five-second lease
            // timeout. While it runs the terminal waits without a second writer.
            std::thread::sleep(Duration::from_millis(5100));
            assert!(cli.try_wait().unwrap().is_none());
            assert!(!opened.exists() && alive(own) && alive(shell) && alive(other));
        }
        assert_eq!(first.ask(stop()), None);
        first.till("job stopped", |s| !s.head.jobs.iter().any(|j| j.id == job));
        if agent {
            assert_eq!(first.ask(stop()), Some(Refusal::Over));
        }
    }
    until("the terminal has the session", || {
        fs::read_to_string(&opened).is_ok_and(|v| v == session)
    });
    assert!(!alive(own) && !alive(shell) && alive(other));
    released(&rig, own, other, &state);
    finish(&rig, &site);
    drop(cli.stdin.take());
    assert!(cli.wait().unwrap().success());
    first.till("terminal returned", |s| s.row().live.is_none());
    first.send("2", "continue", false);
    let continued = first.answered("continue");
    assert_eq!(continued.row().session.as_deref(), Some(session));
    assert!(continued.head.jobs.is_empty());
}

#[test]
fn a_silent_codex_command_stop_survives_restart_without_stopping_the_reviewer() {
    let mut rig = Rig::new("codex-silent-stop", USUAL);
    let agent = rig.root.join("agent");
    fs::write(agent.join("silent-stop"), "").unwrap();
    let mut view = working(&rig);
    let state = view.now();
    let job = |is_agent| {
        state
            .head
            .jobs
            .iter()
            .find(|job| job.agent == is_agent)
            .unwrap()
    };
    let command = job(false);
    let reviewer = job(true);
    let stop = || Request::StopJob {
        chat: CHAT.into(),
        job: command.id.clone(),
    };
    let started = Instant::now();
    assert_eq!(view.ask(stop()), None);
    let sent = agent.join("stopped-commands");
    until("the termination was acknowledged", || sent.exists());
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    let left = view.within(5, "only the reviewer is left", |s| s.head.jobs.len() == 1);
    assert!(started.elapsed() >= Duration::from_secs(2));
    assert_eq!(left.head.jobs[0].id, reviewer.id);
    assert_eq!(view.ask(stop()), Some(Refusal::Over));
    assert_eq!(
        fs::read_to_string(sent).unwrap(),
        format!("{}\n", command.id)
    );
}

#[test]
fn concurrent_plan_requests_use_one_probe_per_account_and_keep_streaming() {
    const LIMITS: &str = "300,600000,600000,0";
    let mut rig = Rig::new("plan-accounts", LIMITS);
    rig.crash();
    let area = rig.root.join("agent");
    let account = |agent: &str| area.join(format!("{agent} account"));
    let credentials = |agent: &str| account(agent).join("identity");
    let probes = |agent: &str| {
        fs::read_to_string(area.join(format!("{agent}-plans")))
            .unwrap_or_default()
            .lines()
            .count()
    };
    for agent in ["claude", "codex"] {
        fs::create_dir(account(agent)).unwrap();
        fs::write(credentials(agent), agent).unwrap();
    }
    let gate = area.join("hold-plans");
    fs::write(&gate, "").unwrap();
    fs::write(area.join("check-accounts"), "").unwrap();
    rig.engine = Rig::command(&rig.root, LIMITS)
        .env("CODEX_HOME", account("codex"))
        .env("CLAUDE_CONFIG_DIR", account("claude"))
        .env("CLAUDECODE", "unrelated")
        .env("CODEX_THREAD_ID", "unrelated")
        .arg("engine")
        .spawn()
        .unwrap();
    until("profile engine", || ::client::connect(rig.socket()).is_ok());
    let site = streaming(&rig);
    let agent = rig.agent();
    let mut windows: Vec<_> = (0..8).map(|_| rig.view()).collect();
    assert_eq!((probes("claude"), probes("codex")), (0, 0));
    let start = Instant::now();
    std::thread::scope(|scope| {
        for window in &mut windows {
            scope.spawn(move || assert_eq!(window.ask(Request::Plans), None));
        }
    });
    until("both helpers started", || {
        probes("claude") > 0 && probes("codex") > 0
    });
    let startup = start.elapsed();
    assert!(windows.iter().all(|w| w.now().asks_plans));
    fs::remove_file(gate).unwrap();
    let plans = |s: &Seen| s.plans.len() == 2 && !s.asks_plans;
    let got = windows[0].till("fresh limits", plans).plans;
    for window in &windows {
        assert_eq!(window.till("same limits", plans).plans, got);
    }
    assert_eq!((probes("claude"), probes("codex")), (1, 1));
    assert_eq!((got[0].1.left(), got[1].1.left()), (Some(9), Some(93)));
    eprintln!(
        "8 concurrent windows – both probes reached in {startup:?}, all received in {:?}",
        start.elapsed()
    );
    assert!(alive(agent));
    finish(&rig, &site);
    // A user signing out of one account cannot erase either balance.
    for (index, user) in ["claude", "codex"].into_iter().enumerate() {
        fs::remove_file(credentials(user)).unwrap();
        let now = Instant::now();
        assert_eq!(windows[0].ask(Request::Plans), None);
        let stale = windows[0]
            .till("signed out", |s| {
                plans(s) && s.plans[index].1.error.is_some()
            })
            .plans;
        eprintln!("{user} signed out – fresh reply in {:?}", now.elapsed());
        assert_eq!(stale[index].1.error.as_deref(), Some("not logged in"));
        assert_eq!(stale[index].1.limits, got[index].1.limits);
        assert!(stale[1 - index].1.error.is_none());
        assert_eq!(stale[1 - index].1.limits, got[1 - index].1.limits);
        fs::write(credentials(user), user).unwrap();
    }
    assert_eq!((probes("claude"), probes("codex")), (3, 3));
    let last = windows[0].now().plans;
    rig.crash();
    rig.again();
    assert_eq!(rig.view().till("saved limits", plans).plans, last);
    assert_eq!((probes("claude"), probes("codex")), (3, 3));
}

fn resume_interrupted(expected: Interrupted, russian: bool) -> Request {
    Request::ResumeInterrupted {
        chat: CHAT.into(),
        expected: Box::new(expected),
        ticket: "resume-ticket".into(),
        russian,
    }
}

with_each! {
    resume_interrupted_checks_the_seen_turn_session_and_permissions(rig, view, USUAL) {
        view.send("1", "count 10 crash", true);
        let broken = view.till("interrupted session", |s| s.row().ended == Ended::Broken);
        let seen = broken.row().interruption().unwrap();
        for change in 0..5 {
            let mut stale = seen.clone();
            match change {
                0 => stale.turn += 1,
                1 => stale.updated += 1,
                2 => stale.agent = "another".into(),
                3 => stale.session.push_str("-other"),
                _ => stale.settings.model = Some("other".into()),
            }
            assert_eq!(view.ask(resume_interrupted(stale, false)), Some(Refusal::Over));
        }
        let russian = broken.row().agent == "codex";
        let request = resume_interrupted(seen, russian);
        let go = phrases::lang::using(russian, || phrases::lang::book::GO_ON_FROM_WHERE_YOU_STOPPED.get());
        assert_eq!(view.ask(request.clone()), None);
        let done = view.answered(go);
        assert_eq!(done.said("resume-ticket").unwrap().text, go);
        assert_eq!(view.ask(request), Some(Refusal::Over));
        assert_eq!(view.now().items.iter().filter(|i| matches!(i.body, Body::User(_))).count(), 2);
    }

    resume_interrupted_skips_a_held_queue(rig, view, USUAL) {
        view.send("1", "count 10 crash", true);
        view.send("2", "check before shipping", false);
        let broken = view.till("interrupted queue", |s| s.row().ended == Ended::Broken && s.head.queue_paused);
        let seen = broken.row().interruption().unwrap();
        assert_eq!(view.ask(resume_interrupted(seen, false)), Some(Refusal::PendingWork));
        let after = view.now();
        assert_eq!(after.head.queue, broken.head.queue);
        assert!(after.said("resume-ticket").is_none());
    }
}

#[test]
fn resume_interrupted_never_reopens_a_thread_or_skips_the_directory_check() {
    let rig = Rig::new("resume-closed", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "count 10 crash", true);
    let broken = view.till("interrupted", |s| s.row().ended == Ended::Broken);
    let request = resume_interrupted(broken.row().interruption().unwrap(), false);
    let folder = rig.root.join("work");
    let other = rig.root.join("other");
    fs::rename(&folder, &other).unwrap();
    assert_eq!(view.ask(request.clone()), Some(Refusal::MissingFolder));
    fs::rename(other, folder).unwrap();
    assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), None);
    assert_eq!(view.ask(request), Some(Refusal::NoChat));
    let rows = rig.view().now().rows;
    assert!(!rows.iter().any(|r| r.chat == CHAT));
}

#[test]
fn closing_the_agent_that_started_an_engine_spares_that_engine_but_stops_its_shell() {
    struct Inner(::client::Home);
    impl Drop for Inner {
        fn drop(&mut self) {
            let _ = engine::engine::stop(&self.0);
        }
    }

    let rig = Rig::new("starts-engine", USUAL);
    let state = tempfile::Builder::new()
        .prefix("hn-inner-")
        .tempdir_in("/tmp")
        .unwrap();
    let inner = Inner(::client::Home::at(state.path().to_owned()).unwrap());
    let socket = inner.0.engine().unwrap();
    let config = serde_json::to_vec(&(program(), inner.0.path())).unwrap();
    fs::write(rig.root.join("agent/nested.json"), config).unwrap();
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("1", "shell nested-engine", true);
    view.answered("shell nested-engine");
    let (own, shell) = (rig.agent(), rig.pid("shell"));
    until("the separate engine", || ::client::connect(&socket).is_ok());
    let mut nested = View::new(&socket);
    assert!(nested.now().rows.is_empty());
    assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), None);
    until("the original agent and command stopped", || {
        !alive(own) && !alive(shell)
    });
    // Keep using the original connection so a restart could not hide the loss.
    assert_eq!(nested.ask(Request::Agents), None);
    assert!(nested.agents("codex").installed);
    engine::engine::stop(&inner.0).unwrap();
    until("the separate engine released the home", || {
        inner.0.open_lock().unwrap().try_lock().is_ok()
    });
}

fn check_orphans(crash: bool) {
    struct Gate(std::path::PathBuf);
    impl Drop for Gate {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let rig = Rig::new(
        if crash {
            "orphans-crash"
        } else {
            "orphans-close"
        },
        USUAL,
    );
    let gate = Gate(rig.root.join("agent/orphan-gate"));
    fs::write(&gate.0, "").unwrap();
    if crash {
        fs::write(rig.root.join("agent/orphan-resist"), "").unwrap();
    }
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send(
        "1",
        if crash {
            "orphan-fixture vanish"
        } else {
            "orphan-fixture"
        },
        false,
    );
    if crash {
        view.till("failed launcher", |s| {
            s.rows
                .iter()
                .any(|r| r.chat == CHAT && r.ended == Ended::Broken)
        });
    } else {
        view.answered_by("orphan-fixture", "claude");
        assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), None);
    }
    let ordinary = rig.pid("orphan-command");
    let attached = rig.pid("orphan-attached");
    let detached = rig.pid("orphan-detached");
    let branch = rig.pid("orphan-branch");
    until("the host retired", || rig.hosts() == 0);
    until("commands ended", || !alive(ordinary) && !alive(attached));
    let kept = (
        alive(ordinary),
        alive(attached),
        alive(detached),
        alive(branch),
    );
    drop(gate);
    until("all stand-ins exited", || {
        !alive(ordinary) && !alive(attached) && !alive(detached) && !alive(branch)
    });
    assert_eq!(
        kept,
        (false, false, true, true),
        "(ordinary command, attached nohup, detached nohup, worker)"
    );
}

#[test]
fn an_agent_dying_before_the_first_scan_spares_only_its_detached_nohup() {
    check_orphans(true);
}

#[test]
fn closing_the_agent_spares_only_its_detached_nohup() {
    check_orphans(false);
}

#[test]
fn stopping_on_crash_preserves_the_partial_answer_and_holds_pending_messages() {
    use talk::dispatch::{Destination, Paused, When};
    let mut rig = Rig::new("recover-stop", USUAL);
    let mut first = rig.view();
    first.begin(&rig, "codex");
    first.send("1", "shell", false);
    let ready = first.answered("shell");
    let (idle, shell) = (rig.agent(), rig.pid("shell"));
    let later = Request::Schedule {
        chat: CHAT.into(),
        to: Box::new(Destination::from(ready.row())),
        message: Message {
            id: "later".into(),
            text: "check the site".into(),
            files: vec![],
            now: false,
        },
        when: When::At(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as Time
                + 120_000,
        ),
    };
    assert_eq!(first.ask(later), None);
    let mut site = streaming(&rig);
    let busy = rig.agent();
    site.send("waiting", "next", false);
    site.till("saved queue", |s| s.head.queue.len() == 1);
    let neighbor = Rig::new("recover-neighbor", USUAL);
    let other = streaming(&neighbor);
    let independent = neighbor.agent();
    rig.crash();
    drop((first, site));
    assert!(alive(idle) && alive(shell) && alive(busy));
    fs::write(rig.root.join("agent/retire-after-crash"), "").unwrap();
    rig.again();
    let mut site = rig.view();
    site.turn_to("site");
    let past = site.till("stopped with the existing queue", |s| {
        s.head.status == Status::Idle && s.head.queue.len() == 1 && s.head.queue_paused
    });
    assert_eq!(past.texts(), ["Working"]);
    assert_eq!(past.head.queue[0].text, "next");
    assert!(
        past.items
            .iter()
            .any(|i| matches!(i.body, Body::Note(Note::Stopped)))
    );
    let mut first = rig.view();
    first.watch();
    first.till("review the scheduled draft", |s| {
        s.head
            .later
            .as_ref()
            .is_some_and(|d| d.paused == Some(Paused::Interrupted))
    });
    until("only the other home can still be working", || {
        !alive(idle) && !alive(shell) && !alive(busy) && rig.hosts() == 0
    });
    assert!(alive(independent));
    finish(&neighbor, &other);
}

#[test]
fn stopping_on_crash_never_stops_a_deliberate_engine_handoff() {
    let mut rig = Rig::new("recover-handoff", USUAL);
    let mut site = streaming(&rig);
    let pid = rig.agent();
    fs::write(rig.root.join("agent/retire-after-crash"), "").unwrap();
    assert_eq!(site.ask(Request::Leave), None);
    until("clean exit", || {
        rig.engine.try_wait().unwrap().is_some_and(|s| s.success())
    });
    drop(site);
    rig.again();
    let mut site = rig.view();
    site.turn_to("site");
    site.till("old host", |s| s.head.status == Status::Working);
    assert!(alive(pid));
    finish(&rig, &site);
    assert_eq!(pid, rig.agent());
}

#[test]
fn an_engine_crash_reaps_a_closed_chat_with_its_shell_and_reattaches_the_open_one() {
    let mut rig = Rig::new("recover-closed", USUAL);
    let mut first = rig.view();
    first.begin(&rig, "codex");
    first.send("1", "shell", false);
    first.answered("shell");
    let (closing, shell) = (rig.agent(), rig.pid("shell"));
    let site = streaming(&rig);
    let open = rig.agent();
    assert_ne!(open, closing);
    // The closed record has been written but the undo period has not ended.
    assert_eq!(first.ask(Request::Close { chat: CHAT.into() }), None);
    rig.crash();
    assert!(alive(closing) && alive(shell) && alive(open));
    drop((first, site));
    rig.again();

    let mut site = rig.view();
    site.turn_to("site");
    site.till("the live turn", |s| s.head.status == Status::Working);
    until("only the open host", || {
        !alive(closing) && !alive(shell) && rig.hosts() == 1
    });
    assert!(alive(open));
    assert_eq!(site.now().rows.len(), 1);
    finish(&rig, &site);
    assert_eq!(rig.agent(), open);
}

/// A local stand-in measures protocol and process setup, without model
/// inference, provider login, network latency or command execution.
#[test]
#[ignore = "a measurement of the release build"]
fn cost_of_resuming_codex_after_the_idle_host_retires() {
    use crate::weight::weight;

    const N: usize = 11;
    let median = |mut samples: [f64; N]| {
        samples.sort_by(f64::total_cmp);
        samples[N / 2]
    };
    let rig = Rig::new("resume-cost", "300,600,600000");
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("seed", "shop", false);
    let session = view.answered("shop").row().session.clone().unwrap();
    let mut warm = [0.; N];
    let mut cold = [0.; N];
    let mut hosts = [0.; N];
    let mut agents = [0.; N];
    for i in 0..N {
        let agent = rig.agent();
        let host = parent(agent);
        assert_eq!(parent(host), rig.engine.id() as i32);
        hosts[i] = weight(host);
        agents[i] = weight(agent);
        let next = |view: &mut View, name: String| {
            let at = Instant::now();
            view.send(&name, &name, false);
            let done = view.answered(&name);
            let ms = at.elapsed().as_secs_f64() * 1_000.;
            assert_eq!(done.row().session.as_deref(), Some(session.as_str()));
            ms
        };
        warm[i] = next(&mut view, format!("warm-{i}"));
        assert_eq!(rig.agent(), agent);
        until("the idle host retired", || rig.hosts() == 0);
        assert!(!alive(agent));
        cold[i] = next(&mut view, format!("cold-{i}"));
        assert_ne!(rig.agent(), agent);
    }
    eprintln!(
        "Codex stand-in, {N} pairs, medians: ready {:.2} ms, resumed {:.2} ms, idle host {:.2} MB, idle stand-in {:.2} MB",
        median(warm),
        median(cold),
        median(hosts),
        median(agents)
    );
    drop((view, rig));

    let rig = Rig::new("four-ready", USUAL);
    let mut view = rig.view();
    let mut ids = Vec::new();
    for i in 0..4 {
        let chat = format!("shop-{i}");
        assert_eq!(
            view.ask(Request::New {
                chat: chat.clone(),
                agent: "codex".into(),
                folder: rig.root.join("work").to_string_lossy().into_owned(),
                settings: Settings::default(),
            }),
            None
        );
        view.turn_to(&chat);
        view.send("1", &chat, false);
        view.answered(&chat);
        let agent = rig.agent();
        let host = parent(agent);
        assert_eq!(parent(host), rig.engine.id() as i32);
        assert!(!ids.contains(&(host, agent)));
        ids.push((host, agent));
    }
    assert_eq!(rig.hosts(), 4);
    let hosts: f64 = ids.iter().map(|&(host, _)| weight(host)).sum();
    let agents: f64 = ids.iter().map(|&(_, agent)| weight(agent)).sum();
    eprintln!("4 idle hosts {hosts:.2} MB, 4 idle stand-ins {agents:.2} MB");
    for i in 0..4 {
        assert_eq!(
            view.ask(Request::Close {
                chat: format!("shop-{i}")
            }),
            None
        );
    }
    until("all four hosts retired", || rig.hosts() == 0);
}

#[test]
fn identical_codex_approval_ids_stay_separate_across_a_limit_read_and_engine_restart() {
    let mut rig = Rig::new("same-approval", USUAL);
    let mut shop = rig.view();
    shop.begin(&rig, "codex");
    let question = |view: &View| {
        let seen = view.till("one approval", |s| {
            s.head.asks.len() == 1 && s.head.status == Status::Blocked
        });
        seen.head.asks[0].id.clone()
    };
    let prompt = "ask shared-rpc";
    shop.send("1", prompt, false);
    let first = question(&shop);
    let a = rig.agent();
    let mut site = rig.view();
    assert_eq!(
        site.ask(Request::New {
            chat: "site".into(),
            agent: "codex".into(),
            folder: rig.root.join("work").to_string_lossy().into_owned(),
            settings: Settings::default(),
        }),
        None
    );
    site.turn_to("site");
    site.send("1", prompt, false);
    let second = question(&site);
    let b = rig.agent();
    assert_ne!(a, b);
    assert_ne!(parent(a), parent(b));
    assert_ne!(first, second);
    assert_eq!(
        site.ask(Request::Answer {
            chat: "site".into(),
            ask: first.clone(),
            answer: Answer::Allow,
        }),
        Some(Refusal::Answered)
    );

    // Probe only reads issued while both conversations are already open.
    let probes = rig.root.join("agent/read-probes");
    fs::create_dir(&probes).unwrap();
    assert_eq!(shop.ask(Request::Plans), None);
    shop.till("both plans", |s| s.plans.len() == 2 && !s.asks_plans);
    let reader = fs::read_dir(&probes)
        .unwrap()
        .flatten()
        .find(|f| {
            fs::read_to_string(f.path())
                .unwrap()
                .contains("account/rateLimits/read")
        })
        .unwrap();
    let helper = reader.file_name().to_str().unwrap().parse::<i32>().unwrap();
    assert!(helper != a && helper != b);
    fs::remove_dir_all(&probes).unwrap();
    rig.crash();
    drop((site, shop));
    rig.again();

    let mut shop = rig.view();
    shop.watch();
    let mut site = rig.view();
    site.turn_to("site");
    assert_eq!(question(&shop), first);
    assert_eq!(question(&site), second);
    site.answer(Answer::Deny(String::new()));
    assert!(site.answered(prompt).texts()[0].starts_with("Answer: no"));
    assert_eq!(shop.now().head.status, Status::Blocked);
    assert!(shop.now().texts().is_empty());
    shop.answer(Answer::Allow);
    assert_eq!(shop.answered(prompt).texts()[0], "Answer: yes");
    assert!(alive(a) && alive(b));
    assert_eq!(rig.hosts(), 2);
}
