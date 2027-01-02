use super::*;

mod profiles;

#[test]
fn broken_bytes_before_an_acp_reply_are_ignored() {
    let (rig, mut view) = setup("opencode");
    assert_noisy_turn(&rig, &mut view);
}

#[test]
fn an_unsubmitted_draft_never_creates_a_codex_or_acp_session() {
    for agent in ["cursor", "codex"] {
        let rig = Rig::new("draft", USUAL);
        if agent == "cursor" {
            let row = agents::Agent::find(agent).unwrap().acp().unwrap();
            rig.install_acp(
                row.dirs.iter().find_map(|s| s.strip_prefix("~/")).unwrap(),
                row.bin,
            );
        }
        let mut view = rig.view();
        let folder = rig.root.join("work").to_string_lossy().into_owned();
        let file = |name| rig.root.join("agent").join(name);
        let ask = |view: &mut View, chat: &str| {
            assert_eq!(
                view.ask(Request::Ahead {
                    chat: chat.into(),
                    agent: agent.into(),
                    folder: folder.clone(),
                    settings: Settings::default(),
                }),
                None
            );
        };
        for chat in ["unused", "used"] {
            ask(&mut view, chat);
            let name = if agent == "cursor" {
                "greetings"
            } else {
                "pid"
            };
            until("the CLI greeted the draft", || {
                std::fs::read_to_string(file(name)).is_ok_and(|s| !s.trim().is_empty())
            });
            std::thread::sleep(Duration::from_millis(150));
            std::fs::remove_file(file(name)).unwrap();
            assert!(!file("chat-opens").exists());
        }
        assert_eq!(
            view.ask(Request::New {
                chat: "used".into(),
                agent: agent.into(),
                folder,
                settings: Settings::default(),
            }),
            None
        );
        view.turn_to("used");
        view.send("1", "ready", true);
        view.answered("ready");
        assert_eq!(
            std::fs::read_to_string(file("chat-opens"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }
}

#[test]
fn an_acp_crash_keeps_the_last_diagnostic_and_resumes_the_same_session() {
    let (rig, mut view) = setup("cursor");
    view.send("1", "exit with log", true);
    let broken = view.till("crash", |s| {
        s.problem().is_some() && s.row().session.is_some()
    });
    let p = broken.problem().unwrap();
    assert_eq!(p.why, Why::Gone);
    assert_eq!(p.text, format!("Failure {}…", "я".repeat(291)));
    assert_eq!(broken.head.status, Status::Idle);
    let session = broken.row().session.clone();
    assert!(session.is_some());
    view.send("2", "continue", true);
    view.answered("continue");
    assert_eq!(view.now().row().session, session);
    let opened = std::fs::read_to_string(rig.root.join("agent/chat-opens")).unwrap();
    assert_eq!(
        opened.lines().collect::<Vec<_>>(),
        ["session/new", "session/load"]
    );
}

#[test]
fn odd_acp_session_ids_survive_restart_as_private_values_without_filename_collisions() {
    use std::os::unix::fs::MetadataExt;
    let (mut rig, mut view) = setup("cursor");
    let ids = [("c1", "../site/shop"), ("c2", ".._site_shop")];
    for (chat, session) in ids {
        if chat != CHAT {
            assert_eq!(
                view.ask(Request::New {
                    chat: chat.into(),
                    folder: rig.root.join("work").to_string_lossy().into(),
                    agent: "cursor".into(),
                    settings: Settings::default(),
                }),
                None
            );
            view.turn_to(chat);
        }
        std::fs::write(rig.root.join("agent/session-id"), session).unwrap();
        view.send("1", chat, true);
        view.answered(chat);
        view.till("session name", |s| {
            s.row().session.as_deref() == Some(session)
        });
        assert_eq!(
            view.ask(Request::Remember {
                past: Box::new(talk::Past {
                    agent: "cursor".into(),
                    session: session.into(),
                    folder: rig.root.join("work").to_string_lossy().into(),
                    ..Default::default()
                }),
                change: talk::wire::Bookmark::Pin
            }),
            None
        );
    }
    rig.crash();
    assert!(!rig.root.join("site").exists());
    for name in ["journal.db", "journal.db-wal", "journal.db-shm"] {
        assert_eq!(
            std::fs::metadata(rig.home().path().join(name))
                .unwrap()
                .mode()
                & 0o077,
            0
        );
    }
    rig.again();
    let mut view = rig.view();
    for (chat, session) in ids {
        view.turn_to(chat);
        let seen = view.answered(chat);
        assert_eq!(seen.row().session.as_deref(), Some(session));
        assert!(seen.row().pinned > 0);
        assert_eq!(seen.texts(), [format!("Done: {chat}")]);
    }
}

fn setup(agent: &str) -> (Rig, View) {
    with_limits(agent, USUAL)
}

fn with_limits(agent: &str, limits: &'static str) -> (Rig, View) {
    let rig = Rig::new(
        &format!("{agent}-{:?}", std::thread::current().id()),
        limits,
    );
    with_agent(rig, agent)
}

fn with_agent(rig: Rig, agent: &str) -> (Rig, View) {
    let row = agents::Agent::find(agent).unwrap().acp().unwrap();
    rig.install_acp(
        row.dirs.iter().find_map(|s| s.strip_prefix("~/")).unwrap(),
        row.bin,
    );
    let mut view = rig.view();
    view.begin(&rig, agent);
    (rig, view)
}

#[test]
fn unanswered_acp_setup_preserves_the_queue_and_never_times_a_running_prompt() {
    for method in ["initialize", "session/new"] {
        let (rig, mut view) = with_limits(
            "cursor",
            "300,600000,600000,15000,5000,3000,60000,300000,600",
        );
        let flag = rig.root.join("agent/block-setup");
        std::fs::write(&flag, method).unwrap();
        view.send("1", "shop", true);
        let pid = rig.pid("blocked-pid");
        let last = view.till("startup error", |s| {
            s.items.iter().any(|i| {
                matches!(
                    &i.body, Body::Error(p) if p.text == "The agent didn't answer"
                )
            })
        });
        assert_eq!(last.head.queue[0].id, "1");
        assert!(!last.head.queue[0].now);
        until("hung process exits", || !alive(pid) && rig.hosts() == 0);
        std::fs::remove_file(flag).unwrap();
        view.send("2", "site", true);
        view.answered("site");
        view.answered("shop");
        view.send("3", "ask", false);
        view.till("question", |s| !s.head.asks.is_empty());
        std::thread::sleep(Duration::from_millis(750));
        view.answer(Answer::Deny(String::new()));
        view.answered("no");
    }
}

#[test]
fn all_fourteen_acp_programs_open_and_answer() {
    assert_eq!(agents::ACP.len(), 14);
    for row in agents::ACP {
        eprintln!("{}", row.id);
        let (rig, mut view) = setup(row.id);
        let info = view.agents(row.id);
        assert!(info.installed);
        assert_eq!(info.acp.unwrap().modes, row.allowed());
        view.send("u1", "hello", false);
        view.answered("hello");
        // The transcript and the sidebar are separate notifications.
        let seen = view.till("session in the sidebar", |s| s.row().session.is_some());
        assert_eq!(seen.row().session.as_deref(), Some("shop"));
        assert_eq!(view.agents(row.id).models.len(), 2);
        if !row.compact.is_empty() {
            view.send("u2", talk::COMPACT, false);
            view.answered(row.compact);
        }
        assert_eq!(
            std::fs::read_to_string(rig.root.join("agent/opens")).unwrap(),
            "session/new\n"
        );
    }
}

#[test]
fn every_agent_takes_over_one_interrupted_turn_after_a_crash() {
    let mut rig = Rig::new("switch-all", USUAL);
    for row in agents::ACP {
        let dir = row.dirs.iter().find_map(|s| s.strip_prefix("~/")).unwrap();
        rig.install_acp(dir, row.bin);
    }
    let folder = rig.root.join("work").to_string_lossy().into_owned();
    let agents = agents::Agent::ALL;
    let mut control = rig.view();
    let mut turns = vec![];
    for (n, agent) in agents.iter().enumerate() {
        let chat = format!("thread-{n}");
        let next = agents[(n + 1) % agents.len()];
        assert_eq!(
            control.ask(Request::New {
                chat: chat.clone(),
                agent: agent.id().into(),
                folder: folder.clone(),
                settings: Settings::default()
            }),
            None
        );
        assert_eq!(
            control.ask(Request::Send {
                chat: chat.clone(),
                message: Message {
                    id: "first".into(),
                    text: "ask".into(),
                    ..Default::default()
                },
                now: false
            }),
            None
        );
        turns.push((chat, next));
    }
    let blocked = control.within(30, "all asking", |s| {
        s.rows.len() == agents.len() && s.rows.iter().all(|r| r.status == Status::Blocked)
    });
    for (chat, next) in &turns {
        // A destination without Ask must use a narrower mode.
        let access = match next.acp() {
            Some(row) if row.access(Some(Access::Ask)).is_none() => Access::Plan,
            _ => Access::Ask,
        };
        assert_eq!(
            control.ask(Request::Pass {
                chat: chat.clone(),
                message: Message {
                    id: "second".into(),
                    text: format!("continue {chat}"),
                    ..Default::default()
                },
                next: NextAgent {
                    agent: next.id().into(),
                    settings: Settings {
                        access: Some(access),
                        ..Default::default()
                    }
                }
            }),
            None
        );
    }
    for (chat, next) in &turns {
        let row = blocked.rows.iter().find(|r| r.chat == *chat).unwrap();
        assert_eq!(
            control.ask(Request::Deliver {
                chat: chat.clone(),
                message: "second".into(),
                turn: row.turn,
                target: Some(next.id().into())
            }),
            None
        );
    }
    rig.crash();
    rig.again();
    for (chat, next) in turns {
        let mut view = rig.view();
        view.turn_to(&chat);
        let done = view.answered_by(&format!("continue {chat}"), next.id());
        assert_eq!(done.items.iter().filter(|i| i.id == "second").count(), 1);
        assert_eq!(done.texts(), [format!("Done: continue {chat}")]);
        assert!(done.head.asks.is_empty() && done.head.queue.is_empty());
        assert_eq!(view.ask(Request::Close { chat }), None);
    }
}

#[test]
fn permission_outlives_engine_and_cancel_frees_queue() {
    let (mut rig, mut view) = setup("grok");
    view.send("u1", "ask", false);
    view.till("permission", |s| !s.head.asks.is_empty());
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    view.till("permission again", |s| !s.head.asks.is_empty());
    assert_eq!(view.agents("grok").models.len(), 2);
    let id = view.now().head.asks[0].id.clone();
    view.answer(Answer::Deny(String::new()));
    view.answered("no");
    assert_eq!(
        view.ask(Request::Answer {
            chat: CHAT.into(),
            ask: id,
            answer: Answer::Allow
        }),
        Some(Refusal::NotWaiting)
    );
    assert_eq!(
        view.ask(Request::StopJob {
            chat: CHAT.into(),
            job: "old".into()
        }),
        Some(Refusal::WholeAgent)
    );
    view.send("u2", "hang", false);
    view.till("running", |s| {
        s.head.status == Status::Working
            && s.said("u2").is_some()
            && s.row().turn == 2
            && s.row().status == Status::Working
    });
    view.stop();
    view.till("stopped", |s| s.head.status == Status::Idle);
    view.send("u3", "next", false);
    view.answered("next");
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/words")).unwrap(),
        "ask\nhang\nnext\n"
    );
}

#[test]
fn chat_guides_follow_commands_once_and_stay_out_of_the_feed() {
    let (rig, mut view) = setup("cursor");
    let path = rig.root.join("agent/guides");
    view.send("u1", "/review", false);
    view.answered("/review");
    assert!(!path.exists());
    for (id, words) in [("u2", "shop"), ("u3", "site")] {
        view.send(id, words, false);
        let seen = view.answered(words);
        assert_eq!(seen.said(id).unwrap().text, words);
        let note = std::fs::read_to_string(&path).unwrap();
        assert_eq!(note.lines().count(), 1);
        for name in ["show", "threads", "visual"] {
            assert!(note.contains(&format!("/{name}/SKILL.md")))
        }
    }
}

#[test]
fn acp_changed_sandbox_loads_the_same_session() {
    let (rig, mut view) = setup("dsh");
    view.send("u1", "hello", false);
    view.answered("hello");
    view.set(Settings {
        access: Some(Access::Plan),
        model: Some("big".into()),
        ..Settings::default()
    });
    view.send("u2", "again", false);
    view.answered("again");
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/guides"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/opens")).unwrap(),
        "session/new\nsession/load\n"
    );
    assert!(
        std::fs::read_to_string(rig.root.join("agent/settings"))
            .unwrap()
            .contains("big")
    );
}

#[test]
fn every_install_and_login_is_known_in_order_before_any_agent_is_started() {
    let rig = Rig::new("agent-catalogue", USUAL);
    for name in ["claude", "codex"] {
        std::fs::remove_file(rig.root.join("home/.local/bin").join(name)).unwrap();
    }
    let view = rig.view();
    let rows = view.now().agents;
    assert_eq!(rows.len(), 16);
    for (row, agent) in rows.iter().zip(agents::Agent::ALL) {
        assert_eq!(row.agent, agent.id());
        assert!(!row.installed);
        let Some(profile) = agent.acp() else {
            assert!(row.acp.is_none());
            continue;
        };
        let details = row.acp.as_ref().unwrap();
        assert_eq!(details.install, profile.install);
        assert_eq!(details.site, profile.site);
        assert_eq!(details.minimum, profile.from);
        assert_eq!(details.modes, profile.allowed());
        assert_eq!(details.login[0], profile.bin);
        assert_eq!(details.login[1..], *profile.login);
        if profile.again.is_empty() {
            assert!(details.resume.is_empty());
        } else {
            assert_eq!(details.resume[0], profile.bin);
            assert_eq!(details.resume[1..], *profile.again);
        }
    }
    assert!(
        std::fs::read_dir(rig.root.join("agent"))
            .unwrap()
            .next()
            .is_none()
    );
}

#[test]
fn newly_installed_agent_appears_without_a_restart() {
    let rig = Rig::new("new-agent", USUAL);
    let mut view = rig.view();
    assert!(!view.agents("kilo").installed);
    rig.install_acp(".kilo/bin", "kilo");
    assert_eq!(view.ask(Request::Agents), None);
    assert!(view.agents("kilo").installed);
    assert!(!rig.root.join("agent/pid").exists());
    assert_eq!(
        view.now()
            .agents
            .iter()
            .map(|a| a.agent.as_str())
            .collect::<Vec<_>>(),
        agents::Agent::ALL.map(|a| a.id())
    );
}

#[test]
fn changing_agent_to_acp_keeps_a_command_separate_and_rewrites_by_retelling() {
    let rig = Rig::new("pass-to-acp", USUAL);
    let agent = agents::Agent::find("kimi").unwrap().acp().unwrap();
    rig.install_acp(
        agent
            .dirs
            .iter()
            .find_map(|s| s.strip_prefix("~/"))
            .unwrap(),
        agent.bin,
    );
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("u1", "shop", true);
    view.answered("shop");
    let next = NextAgent {
        agent: "kimi".into(),
        ..Default::default()
    };
    let message = Message {
        id: "u2".into(),
        text: "/review".into(),
        ..Default::default()
    };
    assert_eq!(
        view.ask(Request::Pass {
            chat: CHAT.into(),
            message,
            next
        }),
        None
    );
    let two = view.answered("/review");
    assert_eq!(two.said("u2").unwrap().text, "/review");
    let before = || std::fs::read_to_string(rig.root.join("agent/retelling")).unwrap();
    assert!(before().contains("Done: shop"));
    assert_eq!(view.rewrite("u2", "u3", "review"), None);
    let three = view.answered("review");
    assert_eq!(three.texts(), ["Done: shop", "Done: review"]);
    assert!(!before().contains("/review"));
}

#[test]
fn login_after_a_failed_switch_names_the_agent_that_refused() {
    let rig = Rig::new("pass-login", USUAL);
    let target = agents::Agent::find("kimi").unwrap().acp().unwrap();
    rig.install_acp(
        target
            .dirs
            .iter()
            .find_map(|s| s.strip_prefix("~/"))
            .unwrap(),
        target.bin,
    );
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("u1", "shop", true);
    view.answered("shop");
    std::fs::write(rig.root.join("agent/needs-login"), "").unwrap();
    assert_eq!(
        view.ask(Request::Pass {
            chat: CHAT.into(),
            next: NextAgent {
                agent: "kimi".into(),
                ..Default::default()
            },
            message: Message {
                id: "u2".into(),
                text: "inspect".into(),
                ..Default::default()
            },
        }),
        None
    );
    let seen = view.till("return to previous agent", |s| {
        s.problem().is_some() && s.row().agent == "codex"
    });
    assert!(matches!(&seen.problem().unwrap().why,
        Why::SignIn {agent,command,interactive:false,..} if agent=="kimi" && command=="kimi login"));
    assert_eq!(seen.head.queue.len(), 1);
    assert!(!seen.head.queue[0].now);
}

#[test]
fn unsupported_plan_falls_back_to_ask_in_the_chat_and_sidebar() {
    for id in ["grok", "goose", "droid", "auggie", "cline"] {
        let (rig, mut view) = setup(id);
        view.set(Settings {
            access: Some(Access::Plan),
            ..Settings::default()
        });
        view.send("u1", "shop", true);
        view.answered("shop");
        let seen = view.till("reduced access", |s| {
            s.row().settings.access == Some(Access::Ask)
        });
        assert!(seen.problem().is_none(), "{id}");
        assert_eq!(
            std::fs::read_to_string(rig.root.join("agent/words")).unwrap(),
            "shop\n"
        );
    }
}

#[test]
fn an_agent_without_ask_cannot_start_in_ask_mode() {
    for id in ["dsh", "omp"] {
        let (rig, mut view) = setup(id);
        view.set(Settings {
            access: Some(Access::Ask),
            ..Settings::default()
        });
        view.send("u1", "shop", true);
        let seen = view.till("incompatible agent", |s| s.problem().is_some());
        assert!(
            seen.problem()
                .unwrap()
                .text
                .contains("Choose another access mode")
        );
        assert!(!rig.root.join("agent/opens").exists());
        assert!(!rig.root.join("agent/words").exists());
    }
}

#[test]
fn edits_check_paths_including_links_and_show_the_file_before_denial() {
    let (rig, mut view) = setup("cursor");
    let site = rig.root.join("site");
    std::fs::create_dir(&site).unwrap();
    std::fs::write(site.join("shop.rs"), "blue").unwrap();
    std::os::unix::fs::symlink(&site, rig.root.join("work/link")).unwrap();
    view.set(Settings {
        access: Some(Access::Edits),
        ..Default::default()
    });
    view.send("u1", "edit", false);
    view.answered("yes");
    for (id, word) in [("u2", "linked"), ("u3", "escape")] {
        view.send(id, word, false);
        let seen = view.till("diff", |s| !s.head.asks.is_empty());
        assert!(
            matches!(&seen.head.asks[0].what,AskWhat::Leave{edits,..} if edits.len()==1 && edits[0].added==1 && edits[0].removed==1)
        );
        view.answer(Answer::Deny(String::new()));
        view.till("refused", |s| {
            s.head.asks.is_empty() && s.head.status == Status::Idle
        });
        view.answered("no");
    }
    assert_eq!(
        std::fs::read_to_string(site.join("shop.rs")).unwrap(),
        "blue"
    );
}

#[test]
fn reverse_question_survives_restart_and_a_choice_is_sent_once() {
    let (mut rig, mut view) = setup("cursor");
    view.set(Settings {
        access: Some(Access::Full),
        ..Default::default()
    });
    view.send("u1", "question", false);
    view.till("question", |s| !s.head.asks.is_empty());
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    let s = view.till("restored", |s| !s.head.asks.is_empty());
    assert!(
        matches!(&s.head.asks[0].what,AskWhat::Questions{questions} if questions[0].options[1].label=="Green")
    );
    view.answer(Answer::Chosen(
        [("color".into(), vec!["Green".into()])].into(),
    ));
    view.answered("green");
    view.send("u2", "again", false);
    view.answered("again");
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/chosen")).unwrap(),
        "g\n"
    );
}

#[test]
fn serving_cached_commands_does_not_keep_the_acp_helper_alive() {
    let (rig, mut view) = with_limits("cursor", "1000,600,600000");
    let ask = |view: &mut View, n| {
        let folder = rig.root.join("work").to_string_lossy().into_owned();
        assert_eq!(
            view.ask(Request::Commands {
                agent: "cursor".into(),
                folder,
                model: None
            }),
            None
        );
        let answers = view.till("cacheable commands", |s| s.commands.len() > n);
        assert!(answers.commands[n].1.is_some());
    };
    ask(&mut view, 0);
    let helper = rig.pid("probe-pid");
    for n in 1..=24 {
        std::thread::sleep(Duration::from_millis(100));
        ask(&mut view, n);
        if !alive(helper) {
            break;
        }
    }
    assert!(!alive(helper), "cached answers prolonged the helper");
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/probes")).unwrap(),
        "cursor\n"
    );
    assert_eq!(rig.hosts(), 0);
}

#[test]
fn one_helper_learns_efforts_per_model_and_keeps_the_initial_default() {
    let (mut rig, mut view) = setup("cursor");
    for (n, model) in [None, Some("big"), Some("small"), Some("big")]
        .into_iter()
        .enumerate()
    {
        let folder = rig.root.join("work").to_string_lossy().into_owned();
        assert_eq!(
            view.ask(Request::Commands {
                agent: "cursor".into(),
                folder,
                model: model.map(String::from)
            }),
            None
        );
        let s = view.till("commands", |s| s.commands.len() > n);
        let commands = s.commands[n].1.as_ref().unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "check");
        let row = view.agents("cursor");
        assert_eq!(row.usual.model.as_deref(), Some("small"));
        assert_eq!(row.usual.effort.as_deref(), Some("low"));
        assert_eq!(row.models[0].efforts, ["low", "medium"]);
        if n > 0 {
            assert_eq!(row.models[1].efforts, ["high"]);
        }
        assert!(s.items.is_empty() && rig.hosts() == 0);
    }
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/probes")).unwrap(),
        "cursor\n"
    );
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/settings"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert!(!rig.root.join("agent/words").exists());
    assert!(!rig.root.join("agent/opens").exists());

    // The next process knows both models without starting the agent again.
    let known = view.agents("cursor").models;
    rig.crash();
    rig.again();
    let next = rig.view();
    assert_eq!(next.agents("cursor").models, known);
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/probes")).unwrap(),
        "cursor\n"
    );
}

#[test]
fn unknown_model_is_refused_and_a_missing_effort_does_not_block_the_prompt() {
    let (rig, mut view) = setup("cursor");
    view.set(Settings {
        model: Some("missing".into()),
        ..Default::default()
    });
    view.send("u1", "hello", false);
    view.till("model error", |s| {
        s.items.iter().any(|i|matches!(&i.body,Body::Error(p) if p.text.contains("doesn't know the model missing")))
    });
    assert!(!rig.root.join("agent/words").exists());
    assert_eq!(
        view.ask(Request::Unqueue {
            chat: CHAT.into(),
            message: "u1".into()
        }),
        None
    );
    view.set(Settings {
        model: Some("big".into()),
        effort: Some("unknown".into()),
        ..Default::default()
    });
    view.send("u2", "valid", false);
    view.answered("valid");
    view.set(Settings::default());
    view.send("u3", "usual", false);
    view.answered("usual");
    let settings = std::fs::read_to_string(rig.root.join("agent/settings")).unwrap();
    assert!(
        settings.contains("big") && settings.contains("small") && !settings.contains("unknown"),
        "{settings}"
    );
}

#[test]
fn a_new_acp_title_reaches_both_lists_without_overriding_the_persons_name() {
    let (mut rig, mut first) = setup("cursor");
    let other = rig.view();
    first.send("1", "name the cart", false);
    first.answered("name the cart");
    let titled = |s: &Seen| !s.rows.is_empty() && s.row().title.words() == Some("Shopping cart");
    first.till("suggestion", titled);
    other.till("same suggestion", titled);
    assert_eq!(
        first.ask(Request::Rename {
            chat: CHAT.into(),
            name: "Delivery".into()
        }),
        None
    );
    let renamed = |s: &Seen| !s.rows.is_empty() && s.row().title.words() == Some("Delivery");
    other.till("personal title", renamed);
    first.send("2", "rename the cart", false);
    first.answered("rename the cart");
    first.till("name still present", renamed);
    rig.crash();
    rig.again();
    rig.view().till("personal title after restart", renamed);
}

#[test]
fn late_acp_output_reaches_the_idle_window_and_the_journal() {
    let (mut rig, mut view) = setup("cursor");
    view.send("1", "postscript", false);
    view.answered("postscript");
    let late=view.till("postscript and its step",|s| s.texts()==["Done: postscript","Added later"] && s.items.iter().any(|i|matches!(&i.body,Body::Step(step) if step.state==StepState::Done && step.out.contains("cart passed"))));
    assert_eq!(late.head.status, Status::Idle);
    assert!(late.items.iter().any(|i|i.end.is_some() && matches!(&i.body,Body::Step(s) if matches!(&s.act,talk::Act::Run{command,..} if command=="check cart") && s.out=="cart passed")));
    // Do not trigger a write with another request. Observe the normal flush.
    let db = rusqlite::Connection::open_with_flags(
        rig.home().journal(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        let saved: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM items WHERE chat=?1 AND instr(data, 'cart passed')>0)",
                [CHAT],
                |r| r.get(0),
            )
            .unwrap();
        if saved {
            break;
        }
        assert!(Instant::now() < until, "late update was not saved");
        std::thread::sleep(Duration::from_millis(40));
    }
    drop(db);
    rig.crash();
    rig.again();
    let mut restored = rig.view();
    restored.watch();
    assert_eq!(restored.now().items, late.items);
    restored.send("2", "next", false);
    assert_eq!(
        restored.answered("next").texts(),
        ["Done: postscript", "Added later", "Done: next"]
    );
}

#[test]
fn context_usage_survives_restart_for_codex_and_acp() {
    for name in ["codex", "cursor"] {
        let (mut rig, mut view) = if name == "codex" {
            let rig = Rig::new("context-codex", USUAL);
            let mut view = rig.view();
            view.begin(&rig, name);
            (rig, view)
        } else {
            setup(name)
        };
        view.send("1", "measure context", false);
        let done = view.answered_by("measure context", name);
        assert_eq!(done.head.context, Some((120_000, 200_000)));
        assert_eq!(view.ask(Request::Seen { chat: CHAT.into() }), None);
        rig.crash();
        rig.again();
        let mut restored = rig.view();
        restored.watch();
        assert_eq!(restored.now().head.context, done.head.context);
    }
}

#[test]
fn acp_search_counts_five_hundred_distinct_sessions_and_skips_its_own_helper() {
    let rig = Rig::new("cursor-catalogue", USUAL);
    let agent = rig.root.join("agent");
    std::fs::write(agent.join("long-list"), "").unwrap();
    let mut view = rig.view();
    let mut find = |words: &str| {
        assert_eq!(
            view.ask(Request::Past {
                words: words.into()
            }),
            None
        );
        view.till("finished search", |s| {
            s.sought == Some((words.to_owned(), false))
        })
        .past
    };
    // Skipping an absent agent must not cache an empty provider reply.
    assert!(find("not installed").is_empty());
    assert!(!agent.join("list-pages").exists());
    rig.install_acp(".local/bin", "cursor-agent");
    assert!(find("").is_empty());
    assert!(find("c").is_empty());
    assert!(!agent.join("list-pages").exists());
    let last = find("catalogue-0499");
    assert_eq!(last.len(), 1);
    assert_eq!(last[0].session, "shop-0499");
    assert!(find("catalogue-0500").is_empty());
    assert!(find("catalogue-private").is_empty());
    assert!(find("catalogue-alias").is_empty());
    assert_eq!(find("catalogue-0249").len(), 1);
    assert_eq!(
        std::fs::read_to_string(agent.join("list-pages")).unwrap(),
        "first\nsecond\n"
    );
}

#[test]
fn slow_acp_search_keeps_local_threads_and_the_late_result_for_the_next_letter() {
    let (rig, mut view) = setup("cursor");
    view.send("1", "Blue house", false);
    view.answered("Blue house");
    let agent = rig.root.join("agent");
    let hold = agent.join("hold-list");
    std::fs::write(&hold, "").unwrap();
    std::fs::write(agent.join("past-shop"), "").unwrap();
    let began = Instant::now();
    assert_eq!(
        view.ask(Request::Past {
            words: "blue".into()
        }),
        None
    );
    let first = view.till("return without waiting for the server", |s| {
        s.sought == Some(("blue".into(), false))
    });
    let elapsed = began.elapsed();
    assert!(
        elapsed >= Duration::from_millis(2500) && elapsed < Duration::from_secs(4),
        "{elapsed:?}"
    );
    assert_eq!(first.past.len(), 1);
    assert_eq!(first.past[0].chat.as_deref(), Some(CHAT));
    assert_eq!(first.past[0].agent, "cursor");
    std::fs::remove_file(&hold).unwrap();
    until("the result arrives", || {
        view.ask(Request::Past {
            words: "button".into(),
        });
        view.now()
            .past
            .iter()
            .any(|p| p.chat.as_deref() == Some(CHAT))
    });
    // With no new scan the response still exists after the provider forgets it.
    std::fs::remove_file(agent.join("past-shop")).unwrap();
    assert_eq!(
        view.ask(Request::Past {
            words: "buttons".into()
        }),
        None
    );
    let cached = view.till("cached answer", |s| {
        s.sought == Some(("buttons".into(), false))
    });
    // The local name wins, the agent's other name remains searchable.
    assert_eq!(cached.past.len(), 1);
    assert_eq!(cached.past[0].title, "Blue house");
    assert_eq!(
        std::fs::read_to_string(agent.join("list-attempts")).unwrap(),
        "asked\n"
    );
    assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), None);
    assert_eq!(
        view.ask(Request::Past {
            words: "house".into()
        }),
        None
    );
    let closed = view.till("closed ACP thread", |s| {
        s.sought == Some(("house".into(), false))
    });
    assert_eq!(closed.past[0].chat.as_deref(), Some(CHAT));
}

#[test]
fn search_import_and_resume_an_external_session_without_duplicating_its_history() {
    let rig = Rig::new("cursor-past", USUAL);
    rig.install_acp(".local/bin", "cursor-agent");
    std::fs::write(rig.root.join("agent/past-shop"), "").unwrap();
    let mut view = rig.view();
    assert_eq!(
        view.ask(Request::Past {
            words: "blue".into()
        }),
        None
    );
    let s = view.till("sessions", |s| s.sought == Some(("blue".into(), false)));
    assert_eq!(s.past.len(), 1, "{:?}", s.past);
    let past = &s.past[0];
    assert_eq!(past.title, "Blue buttons");
    assert_eq!(past.agent, "cursor");
    assert_eq!(
        view.ask(Request::Open {
            terminal_opened: None,
            chat: CHAT.into(),
            agent: past.agent.clone(),
            folder: past.folder.clone(),
            session: past.session.clone(),
            title: past.title.clone()
        }),
        None
    );
    view.turn_to(CHAT);
    let seen = view.till("loaded", |s| s.texts() == ["Blue"]);
    assert!(
        seen.items
            .iter()
            .any(|i| matches!(&i.body,Body::User(u) if u.text=="Paint it"))
    );
    view.send("u2", "again", false);
    let seen = view.answered("again");
    assert_eq!(seen.texts(), ["Blue", "Done: again"]);
    assert_eq!(seen.row().session.as_deref(), Some("shop"));
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/opens")).unwrap(),
        "session/load\n"
    );
}

#[test]
fn terminal_resume_survives_restart_and_merges_only_new_turns() {
    let root = std::env::temp_dir().join(format!(
        "hn-{}-cursor-ownership",
        &uuid::Uuid::new_v4().simple().to_string()[..10]
    ));
    let rig = Rig::with_setup(root, USUAL, |root| {
        std::fs::File::create(root.join("agent/cursor-owner.lock")).unwrap();
    });
    let (mut rig, mut view) = with_agent(rig, "cursor");
    let root = rig.root.clone();
    let command = |session: &str| {
        let mut cmd = Rig::command(&root, USUAL);
        cmd.current_dir(root.join("work"))
            .arg("terminal")
            .arg(root.join("state"))
            .args([
                "cursor",
                "{}",
                "resume",
                CHAT,
                session,
                &uuid::Uuid::new_v4().to_string(),
            ])
            .stdin(std::process::Stdio::piped());
        cmd
    };
    assert!(!command("shop").output().unwrap().status.success());
    view.send("history-2", "first", false);
    view.answered("first");
    let agent = rig.root.join("agent");
    let greetings = || {
        std::fs::read_to_string(agent.join("greetings"))
            .unwrap()
            .lines()
            .map(|line| line.parse::<i32>().unwrap())
            .collect::<Vec<_>>()
    };
    let initial = greetings();
    let [previous] = initial.as_slice() else {
        panic!("expected exactly one initial Cursor greeting");
    };
    let previous = *previous;
    assert!(!command("other").output().unwrap().status.success());
    let mut cli = command("shop").spawn().unwrap();
    view.till("terminal owns chat", |s| {
        s.row().live.as_ref().is_some_and(|l| l.app == "cli")
    });
    let terminal = rig.pid("cli-pid");
    assert_ne!(terminal, cli.id() as i32);
    let deny = |view: &mut View| {
        assert_eq!(
            view.ask(Request::Send {
                chat: CHAT.into(),
                message: Message {
                    id: "second".into(),
                    text: "no".into(),
                    ..Default::default()
                },
                now: false
            }),
            Some(Refusal::InTerminal)
        );
        assert_eq!(
            view.rewrite("history-2", "third", "no"),
            Some(Refusal::InTerminal)
        );
    };
    deny(&mut view);
    assert!(!command("shop").output().unwrap().status.success());
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    deny(&mut view);
    assert_eq!(greetings(), [previous]);
    drop(cli.stdin.take());
    assert!(cli.wait().unwrap().success());
    let seen = view.till("only new turns", |s| {
        s.row().live.is_none() && s.texts().contains(&"Terminal reply")
    });
    assert_eq!(seen.texts(), ["Done: first", "Terminal reply"]);
    assert_eq!(seen.said("history-2").unwrap().text, "first");
    assert_eq!(
        seen.items
            .iter()
            .filter(|i| matches!(i.body, Body::User(_)))
            .count(),
        2
    );
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    let seen = view.till("terminal reply in journal", |s| {
        s.texts().contains(&"Terminal reply")
    });
    assert_eq!(seen.texts(), ["Done: first", "Terminal reply"]);
    view.send("final", "continue", false);
    let done = view.answered("continue");
    let after = greetings();
    let [before, current] = after.as_slice() else {
        panic!("expected exactly two Cursor greetings");
    };
    assert_eq!(*before, previous);
    assert_eq!(
        std::fs::read_to_string(agent.join("cursor-owners")).unwrap(),
        format!("chat {previous}\nterminal {terminal}\nchat {current}\n")
    );
    assert_eq!(
        done.texts(),
        ["Done: first", "Terminal reply", "Done: continue"]
    );
    assert_eq!(done.row().session.as_deref(), Some("shop"));
    let mut other = rig.view();
    other.watch();
    let reopened = other.answered("continue");
    assert_eq!(reopened.items, done.items);
    assert!(reopened.row().live.is_none());
}

#[test]
fn a_missing_acp_agent_names_its_own_installer() {
    let rig = Rig::new("absent-acp", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "cursor");
    let agent = view.agents("cursor");
    assert!(!agent.installed);
    let command = agent.installer().unwrap();
    view.send("1", "shop", false);
    let row = view.till("install instructions", |s| s.problem().is_some());
    let problem = row.problem().unwrap();
    assert_eq!(problem.why, Why::NotInstalled);
    assert!(problem.text.ends_with(command));
}

#[test]
fn a_missing_session_is_retold_once_and_the_thread_stays() {
    let (mut rig, mut view) = setup("dsh");
    view.send("u1", "hello", false);
    view.answered("hello");
    let agent = rig.root.join("agent");
    std::fs::write(agent.join("missing-session"), "").unwrap();
    view.set(Settings {
        access: Some(Access::Plan),
        ..Settings::default()
    });
    view.send("u2", "again", false);
    assert_eq!(
        view.answered("again").texts(),
        ["Done: hello", "Done: again"]
    );
    view.till("replacement session", |s| {
        s.rows.len() == 1 && s.row().session.as_deref() == Some("site")
    });
    let history = std::fs::read_to_string(agent.join("retelling")).unwrap();
    assert!(
        history.contains("User: hello")
            && history.contains("Agent: Done: hello")
            && !history.contains("again"),
        "{history}"
    );
    std::fs::remove_file(agent.join("retelling")).unwrap();
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    view.send("u3", "third", false);
    assert_eq!(
        view.answered("third").texts(),
        ["Done: hello", "Done: again", "Done: third"]
    );
    assert!(!agent.join("retelling").exists());
    assert_eq!(
        std::fs::read_to_string(agent.join("opens")).unwrap(),
        "session/new\nsession/load\nsession/new\n"
    );
    assert_eq!(
        std::fs::read_to_string(agent.join("words")).unwrap(),
        "hello\nagain\nthird\n"
    );
}

#[test]
fn cancel_is_repeated_only_until_the_active_turn_stops() {
    let (rig, mut view) = with_limits("grok", "5000,600000,600000");
    let agent = rig.root.join("agent");
    std::fs::write(agent.join("miss-stops"), "1").unwrap();
    view.send("u1", "hang", false);
    view.till("busy", |s| {
        s.row().status == Status::Working && s.said("u1").is_some()
    });
    let pid = rig.agent();
    view.stop();
    view.till("stopped", |s| s.row().ended == Ended::Stopped);
    view.send("u2", "hang", false);
    view.till("second turn", |s| {
        s.row().turn == 2 && s.row().status == Status::Working
    });
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(view.now().head.status, Status::Working);
    assert_eq!(
        std::fs::read_to_string(agent.join("cancels")).unwrap(),
        "shop\nshop\n"
    );
    view.stop();
    view.till("second stop", |s| s.row().ended == Ended::Stopped);
    assert_eq!(pid, rig.agent());
}

#[test]
fn a_deaf_acp_agent_is_ended_then_its_session_is_resumed() {
    let (rig, mut view) = with_limits("grok", "5000,600000,600000");
    let agent = rig.root.join("agent");
    std::fs::write(agent.join("miss-stops"), "99").unwrap();
    view.send("u1", "hang", false);
    view.till("busy", |s| {
        s.row().status == Status::Working && s.said("u1").is_some()
    });
    let pid = rig.agent();
    let began = Instant::now();
    view.stop();
    view.within(12, "a hard stop", |s| s.row().ended == Ended::Stopped);
    assert!(began.elapsed() >= Duration::from_secs(5));
    assert_eq!(
        std::fs::read_to_string(agent.join("cancels")).unwrap(),
        "shop\n".repeat(5)
    );
    view.send("u2", "continue", true);
    view.answered("continue");
    assert_ne!(rig.agent(), pid);
    assert_eq!(
        std::fs::read_to_string(agent.join("opens")).unwrap(),
        "session/new\nsession/load\n"
    );
}

#[test]
fn plans_ask_even_with_full_access_and_return_to_the_previous_mode() {
    for old in [Access::Full, Access::Edits, Access::Ask] {
        let (_rig, mut view) = setup("cursor");
        view.set(Settings {
            access: Some(old),
            ..Settings::default()
        });
        if old != Access::Full {
            view.set(Settings {
                access: Some(Access::Plan),
                ..Settings::default()
            });
        }
        view.send("u1", "review plan", false);
        let asked = view.till("plan approval", |s| !s.head.asks.is_empty());
        assert!(matches!(&asked.head.asks[0].what,AskWhat::Plan{text} if text=="Check shop"));
        view.answer(Answer::Deny(String::new()));
        view.answered("no");
        let before = if old == Access::Full {
            old
        } else {
            Access::Plan
        };
        assert_eq!(view.now().row().settings.access, Some(before));
        view.send("u2", "review plan", false);
        view.till("second plan", |s| !s.head.asks.is_empty());
        view.answer(Answer::Allow);
        view.answered("yes");
        view.till("back to the previous access", |s| {
            s.row().settings.access == Some(old)
        });
    }
}

/// A persisted ACP chat can be viewed without a helper process. A
/// malformed item outside the window must still block a destructive write.
#[test]
fn an_acp_chat_reads_only_the_requested_pages_until_a_write_needs_the_rest() {
    let (mut rig, mut view) = setup("cursor");
    view.send("u", "start", false);
    let mut reply = view.answered("start").items[1].clone();
    assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), None);
    drop(view);
    rig.crash();
    // Recover the close before seeding the journal. Otherwise both test
    // records would name the same live host kept for a quick undo.
    rig.again();
    // The listener can bind before load() commits the recovered header.
    // Wait for a complete Hello round trip, not just for the socket.
    assert!(rig.view().now().rows.is_empty());
    rig.crash();
    let file = rig.home().journal();
    let mut db = rusqlite::Connection::open(&file).unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(
        tx.execute(
            "UPDATE chats SET closed=NULL WHERE id=?1 AND json_extract(data, '$.run') IS NULL",
            [CHAT]
        )
        .unwrap(),
        1
    );
    let mut insert = tx.prepare("INSERT INTO items VALUES (?1,?2,?3)").unwrap();
    for i in 2..1702 {
        reply.id = format!("r{i}");
        reply.body = Body::Text {
            text: format!("Order {i}."),
        };
        insert
            .execute(rusqlite::params![
                CHAT,
                i,
                serde_json::to_string(&reply).unwrap()
            ])
            .unwrap();
    }
    drop(insert);
    tx.execute(
        "INSERT INTO chats SELECT 'bad',json_set(data,'$.id','bad','$.talk.session','other'),NULL FROM chats WHERE id=?1",
        [CHAT],
    )
    .unwrap();
    tx.execute("INSERT INTO items SELECT 'bad',place,CASE WHEN place=3 THEN '{' ELSE data END FROM items WHERE chat=?1",[CHAT]).unwrap();
    tx.commit().unwrap();
    drop(db);
    let before = std::fs::read_to_string(rig.root.join("agent/chat-opens")).unwrap();
    rig.again();
    let mut view = rig.view();
    view.watch();
    let tail = view.now();
    assert_eq!((tail.start, tail.items.len()), (1502, 200));
    assert_eq!(tail.items[0].id, "r1502");
    {
        use talk::history::{Anchor, Cursor};
        let first = view.history(Cursor::First, usize::MAX).unwrap();
        assert_eq!(
            (first.start, first.items.len(), first.newer),
            (0, 200, 1502)
        );
        let mark = Anchor {
            id: "r500".into(),
            at: None,
            hint: None,
        };
        let around = view.history(Cursor::Around(mark.clone()), 120).unwrap();
        assert_eq!(
            (around.start, around.items.len(), around.newer),
            (470, 120, 1112)
        );
        let after = view.history(Cursor::After(mark), 120).unwrap();
        assert_eq!(
            (after.start, after.items.len(), after.newer),
            (501, 120, 1081)
        );
        assert_eq!(after.items[0].id, "r501");
        let mut edge = Anchor::here(199, &first.items[199]);
        assert_eq!(
            view.history(Cursor::Before(edge.clone()), 200)
                .unwrap()
                .items,
            first.items[..199]
        );
        edge.at = Some(first.items[199].at + 1);
        assert!(view.history(Cursor::Before(edge), 200).is_none());
        assert_eq!(view.now().items, tail.items);
    }
    assert_eq!(view.ask(Request::Seen { chat: CHAT.into() }), None);
    assert_eq!(
        view.ask(Request::Older {
            chat: CHAT.into(),
            before: 202,
            count: 200
        }),
        None
    );
    let older = view.now().older;
    assert_eq!(older.len(), 200);
    assert_eq!(older[0].id, "r2");
    assert_eq!(older[199].id, "r201");
    assert_eq!(
        view.ask(Request::Outline {
            chat: CHAT.into(),
            before: 202
        }),
        None
    );
    let Some((edge, prompts)) = view.now().outline else {
        panic!("no outline")
    };
    assert_eq!(edge, 202);
    assert_eq!(prompts.len(), 1);
    assert_eq!(
        (
            prompts[0].place,
            prompts[0].text.as_str(),
            prompts[0].reply.as_str()
        ),
        (0, "start", "Order 201.")
    );
    assert_eq!(view.now().start, 1502);
    assert_eq!(
        view.ask(Request::Look {
            chat: CHAT.into(),
            words: "order 4.".into()
        }),
        None
    );
    assert_eq!(view.now().looked, Some(("order 4.".into(), vec![4])));
    assert_eq!(view.ask(Request::Unwatch { chat: CHAT.into() }), None);
    assert_eq!(
        view.ask(Request::WatchFrom {
            chat: CHAT.into(),
            start: 2
        }),
        None
    );
    assert_eq!(view.now().start, 1502);
    // Cold reads skip the corrupt prefix. A copy needs every item
    // and keeps the original available on disk.
    assert_eq!(view.copy("whole", None), None);
    let mut copied = rig.view();
    copied.turn_to("whole");
    assert_eq!(copied.now().start, 1502);
    assert_eq!(
        copied.ask(Request::Older {
            chat: "whole".into(),
            before: 2,
            count: 2
        }),
        None
    );
    assert_eq!(copied.now().older[0].id, "u");
    let mut bad = rig.view();
    bad.turn_to("bad");
    assert_eq!(bad.now().start, 1502);
    let far = talk::history::Anchor {
        id: "r1200".into(),
        at: None,
        hint: Some(1200),
    };
    let valid = bad
        .history(talk::history::Cursor::Before(far), 200)
        .unwrap();
    assert_eq!((valid.start, valid.items.len()), (1000, 200));
    assert_eq!(bad.ask(Request::Seen { chat: "bad".into() }), None);
    let copy = file.with_extension("broken.db");
    assert!(!copy.exists());
    assert_eq!(bad.copy("branch", None), Some(Refusal::NoChat));
    assert!(copy.is_file());
    let db = rusqlite::Connection::open(file).unwrap();
    let count: i64 = db
        .query_row("SELECT COUNT(*) FROM items WHERE chat='bad'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(count, 1702);
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/chat-opens")).unwrap(),
        before
    );
}

#[test]
fn an_acp_copy_forks_only_the_unchanged_whole_session() {
    for case in ["whole", "unsupported", "continued", "shortened"] {
        let (mut rig, mut view) = setup("cursor");
        let agent = rig.root.join("agent");
        if case != "unsupported" {
            std::fs::write(agent.join("forks"), "").unwrap();
        }
        view.send("u1", "first", false);
        view.answered("first");
        view.send("u2", "second", false);
        view.answered("second");
        assert_eq!(view.copy("branch", None), None);
        let mut branch = rig.view();
        branch.turn_to("branch");
        let old = branch.till("copy", |s| s.rows.iter().any(|r| r.chat == "branch"));
        assert!(old.row().copy, "{case}");
        assert_eq!(old.texts(), ["Done: first", "Done: second"]);
        if case == "continued" {
            view.send("u3", "only here", false);
            view.answered("only here");
        }
        let shortened = case == "shortened";
        let target = if shortened {
            assert_eq!(branch.copy("short", Some("u2")), None);
            "short"
        } else {
            "branch"
        };
        rig.crash();
        rig.again();
        let mut copy = rig.view();
        copy.turn_to(target);
        let old = copy.till("restored copy", |s| s.rows.iter().any(|r| r.chat == target));
        assert!(old.row().copy, "{case}");
        assert_eq!(old.texts().len(), if shortened { 1 } else { 2 });
        let opens = || std::fs::read_to_string(agent.join("chat-opens")).unwrap();
        assert_eq!(opens().lines().collect::<Vec<_>>(), ["session/new"]);
        std::fs::write(agent.join("session-id"), "site").unwrap();
        copy.send("v", "new", false);
        let said = copy.answered("new");
        let forked = case == "whole";
        let how = if forked {
            "session/fork"
        } else {
            "session/new"
        };
        assert_eq!(
            opens().lines().collect::<Vec<_>>(),
            ["session/new", how],
            "{case}"
        );
        assert_eq!(said.texts().len(), if shortened { 2 } else { 3 });
        copy.till("separate conversation", |s| {
            !s.row().copy && s.row().session.as_deref() == Some("site")
        });
        let history = agent.join("retelling");
        assert_eq!(history.exists(), !forked, "{case}");
        if !forked {
            let words = std::fs::read_to_string(history).unwrap();
            assert!(words.contains("Agent: Done: first"), "{case}: {words}");
            assert_eq!(words.contains("Agent: Done: second"), !shortened, "{case}");
            assert!(!words.contains("only here"), "{case}");
        }
        let mut source = rig.view();
        source.watch();
        let original = source.till("original", |s| !s.rows.is_empty());
        assert_eq!(original.row().session.as_deref(), Some("shop"));
        let mut want = vec!["Done: first", "Done: second"];
        if case == "continued" {
            want.push("Done: only here");
        }
        assert_eq!(original.texts(), want, "{case}");
    }
}

mod steering;

#[test]
fn explicit_folder_commands_outlast_global_model_queries_and_can_be_cleared() {
    let (rig, mut view) = setup("cursor");
    let shop = rig.root.join("work").to_string_lossy().into_owned();
    let site = rig.root.join("site").to_string_lossy().into_owned();
    std::fs::create_dir(&site).unwrap();
    let check = |v: &mut View, folder: &str, expected: &[&str]| {
        let n = v.till("rows", |_| true).commands.len();
        assert_eq!(
            v.ask(Request::Commands {
                agent: "cursor".into(),
                folder: folder.into(),
                model: Some("big".into())
            }),
            None
        );
        let s = v.till("folder commands", |s| s.commands.len() > n);
        let (got, commands) = &s.commands[n];
        assert_eq!(got, folder);
        assert_eq!(
            commands
                .as_ref()
                .unwrap()
                .iter()
                .map(|x| x.name.as_str())
                .collect::<Vec<_>>(),
            expected
        );
    };
    check(&mut view, &shop, &["check"]);
    view.send("1", "shop commands", true);
    let s = view.answered("shop commands");
    assert_eq!(
        s.commands.last().unwrap().1.as_ref().unwrap()[0].name,
        "shop-review"
    );
    check(&mut view, &shop, &["shop-review"]);
    check(&mut view, &site, &["check"]);
    check(&mut view, &shop, &["shop-review"]);
    view.send("2", "forget commands", true);
    let s = view.answered("forget commands");
    assert!(s.commands.last().unwrap().1.as_ref().unwrap().is_empty());
    check(&mut view, &shop, &[]);
    check(&mut view, &site, &["check"]);
}

#[test]
fn a_completed_acp_plan_is_retired_at_reopen() {
    let (mut rig, mut view) = setup("kimi");
    view.send("1", "plan done", true);
    let before = view.till("complete plan", |s| {
        s.head.status == Status::Idle && !s.head.tasks.is_empty()
    });
    assert_eq!(before.head.tasks[0].state, TaskState::Done);
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    let after = view.till("same conversation", |s| !s.items.is_empty());
    assert_eq!(before.items, after.items);
    assert!(after.head.tasks.is_empty());
}

#[test]
fn a_torn_tail_does_not_replace_the_saved_acp_steps_and_plan() {
    use std::io::Write;
    let (mut rig, mut view) = setup("kimi");
    view.send("1", "half a plan", true);
    view.till("active tool", |s| {
        !s.head.tasks.is_empty()
            && s.items
                .iter()
                .any(|i| matches!(&i.body,Body::Step(step) if step.state==StepState::Runs))
    });
    // A reply to a change of settings flushes the pending items too.
    assert_eq!(
        view.ask(Request::Pin {
            chat: CHAT.into(),
            on: true,
        }),
        None
    );
    let host = parent(rig.agent());
    rig.crash();
    assert_eq!(unsafe { libc::kill(host, libc::SIGKILL) }, 0);
    let mut path = rig.home().journal().into_os_string();
    path.push("-wal");
    let mut wal = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    // A short final frame in SQLite's write-ahead log is not a transaction.
    wal.write_all(&[0x1f; 13]).unwrap();
    drop(wal);
    rig.again();
    let mut view = rig.view();
    view.watch();
    let after = view.till("the crash", |s| s.problem().is_some());
    assert_eq!(after.problem().unwrap().why, Why::Restarted);
    assert_eq!(after.texts(), ["Shop"]);
    assert_eq!(after.head.tasks.len(), 1);
    assert!(
        after
            .items
            .iter()
            .any(|i| matches!(&i.body, Body::Step(step) if step.state==StepState::Stopped))
    );
    view.send("2", "continue", true);
    view.answered("continue");
}
