//! Use the same buttons a person uses across the actual host, journal,
//! queue and model catalogue. Only the programs behind the pipes are fake.
use super::*;

#[gpui::test]
fn the_next_agent_waits_for_a_permission_and_returns_to_the_same_chat(cx: &mut TestAppContext) {
    let rig = Rig::new("window-handover", USUAL);
    std::fs::write(rig.root.join("agent/working-window"), "").unwrap();
    let mut observer = rig.view();
    observer.begin(&rig, "claude");
    assert_eq!(
        observer.ask(Request::Pin {
            chat: CHAT.into(),
            on: true
        }),
        None
    );
    assert_eq!(
        observer.ask(Request::Rename {
            chat: CHAT.into(),
            name: "Delivery".into()
        }),
        None
    );
    observer.send("u1", "shop", false);
    observer.answered_by("shop", "claude");
    let mut r = open(cx, &rig);
    r.till("reported working context", |m, _| {
        m.here()
            .is_some_and(|o| o.head.context == Some((51000, 400000)))
    });
    r.scene.press("context");
    assert!(r.scene.sees("menu: Context: 51K of 400K, 13%"));
    r.scene.keys("escape");
    let first = r.current();
    assert!(first.pinned > 0 && first.session.is_some());
    r.post("ask");
    r.till("permission", |m, _| {
        m.desk
            .open()
            .is_some_and(|row| row.status == Status::Blocked)
            && m.here().is_some_and(|o| !o.head.asks.is_empty())
    });
    r.scene.frame(240);
    r.choose("line-1");
    assert!(
        r.scene
            .sees("learn: when Claude gets an answer and finishes")
    );
    r.post("site");
    r.till("pending handover", |m, _| {
        m.here()
            .is_some_and(|o| o.head.queue.iter().any(|q| q.text == "site"))
    });
    assert_eq!(r.current().agent, "claude");
    assert!(r.scene.sees("next-agent") && r.scene.sees("allow"));
    look_at_the_card();
    r.scene.press("allow");
    r.done("codex", "site");
    let retelling = rig.root.join("agent/retelling");
    let context = std::fs::read_to_string(&retelling).unwrap();
    assert!(
        context.contains("Done: shop") && context.contains("Done: ask"),
        "Codex did not receive the earlier Claude turns"
    );
    std::fs::remove_file(&retelling).unwrap();
    let second = r.current();
    assert_eq!(second.chat, first.chat);
    assert_eq!(second.folder, first.folder);
    assert_eq!(second.pinned, first.pinned);
    assert_eq!(second.title, first.title);
    assert!(r.scene.sees("agent-transition") && !r.scene.sees("next-agent"));
    assert_eq!(second.others["claude"].model, None);
    r.choose("line-0");
    assert!(r.scene.sees("learn: will learn what happened without it"));
    assert!(!r.scene.sees("context"));
    r.post("again");
    r.done("claude", "again");
    let context = std::fs::read_to_string(&retelling).unwrap();
    assert!(
        context.contains("Done: site")
            && !context.contains("Done: shop")
            && !context.contains("Done: ask"),
        "Claude did not receive only the turns it missed"
    );
    let returned = r.current();
    assert_eq!(returned.settings.model, None);
    assert_eq!(returned.session, first.session);
    assert_eq!(
        r.texts(),
        [
            "Done: shop",
            "Answer: yes",
            "Done: ask",
            "Done: site",
            "Done: again"
        ]
    );
    assert_eq!(r.scene.desk(|d| d.rows().len()), 1);
}

#[gpui::test]
fn a_real_child_opens_from_its_question_and_report_and_returns_to_its_parent(
    cx: &mut TestAppContext,
) {
    let rig = Rig::new("window-child-report", USUAL);
    let mut observer = rig.view();
    observer.begin(&rig, "claude");
    observer.send("first", "parent work", false);
    observer.answered("parent work");
    let mut r = open(cx, &rig);
    let created = std::process::Command::new(rig.home().path().join("bin/kit"))
        .env_clear()
        .env("HOME", rig.root.join("home"))
        .env("HERDR_NATIVE_HOME", rig.home().path())
        .env("HERDR_NATIVE_CHAT", CHAT)
        .current_dir(rig.root.join("work"))
        .args(["new", "--report", "--title", "Review", "ask"])
        .output()
        .unwrap();
    assert!(created.status.success(), "kit could not start the child");
    let output = String::from_utf8(created.stdout).unwrap();
    let child = output.split_whitespace().next().unwrap();

    r.till("child waiting for approval", |m, _| {
        m.desk.row(child).is_some_and(|row| {
            row.parent.as_deref() == Some(CHAT)
                && row.status == Status::Blocked
                && !row.child_asks.is_empty()
        })
    });
    r.scene.frame(240);
    assert_eq!(r.current().chat, CHAT);
    assert!(r.scene.sees("child-title") && r.scene.sees("allow"));
    r.scene.press("child-title");
    r.till("child page", |m, _| {
        m.here()
            .is_some_and(|open| open.chat == child && !open.head.asks.is_empty())
    });
    r.scene.frame(240);
    look_at_the_card();
    r.scene.press("allow");
    r.done("claude", "ask");
    assert_eq!(r.current().chat, child);
    r.scene.press("parent-thread");
    r.till("parent receiving the report", |m, _| {
        m.here()
            .is_some_and(|open| open.chat == CHAT && !open.head.asks.is_empty())
    });
    // The stand-in also reacts to “ask” in the report's text.
    r.scene.frame(240);
    look_at_the_card();
    r.scene.press("allow");
    r.till("parent handled the report", |m, _| {
        m.here().is_some_and(|open| {
            open.chat == CHAT && open.head.status == Status::Idle && open.head.asks.is_empty()
        })
    });
    r.scene.frame(240);
    let report = r.scene.shell.read_with(&r.scene.cx, |shell, cx| {
        let feed = shell.model.read(cx).here().unwrap().feed.read(cx);
        let rows = feed.rows();
        let mut reports = (rows.start()..rows.end())
            .filter_map(|place| rows.item(place))
            .filter_map(|item| match &item.body {
                Body::User(said) => talk::kit::Letter::parse(&said.text)
                    .filter(|letter| matches!(letter.kind, "report" | "reports"))
                    .map(|letter| (&item.id, letter)),
                _ => None,
            });
        let (id, letter) = reports.next().expect("the parent has no report");
        assert!(reports.next().is_none(), "the parent received another report");
        assert_eq!(letter.chat, child);
        assert!(!letter.broken && letter.text.contains("Done: ask"));
        id.clone()
    });
    r.scene.press(format!("letter-to-{report}").leak());
    r.till("child from the journal", |m, _| {
        m.here().is_some_and(|open| open.chat == child)
    });
    r.scene.frame(240);
    r.scene.press("parent-thread");
    r.till("parent from the child", |m, _| {
        m.here().is_some_and(|open| open.chat == CHAT)
    });
}

#[gpui::test]
fn copy_and_rewrite_across_agents_use_the_selected_boundary(cx: &mut TestAppContext) {
    let rig = Rig::new("window-two-agents", USUAL);
    let mut v = rig.view();
    v.begin(&rig, "claude");
    for (id, text) in [("u1", "shop"), ("u2", "later")] {
        v.send(id, text, false);
        v.answered_by(text, "claude");
    }
    let mut r = open(cx, &rig);
    r.choose("line-1");
    r.post("site");
    r.done("codex", "site");
    let original = r.current();
    assert_eq!(r.texts(), ["Done: shop", "Done: later", "Done: site"]);
    r.scene.press("copy-u2");
    r.till("copy", |m, last| {
        m.desk
            .open()
            .is_some_and(|row| row.chat != CHAT && row.agent == "claude")
            && last == "Done: later"
    });
    r.scene.frame(250);
    assert_eq!(r.texts(), ["Done: shop", "Done: later"]);
    r.post("inspect");
    r.done("claude", "inspect");
    assert_eq!(r.texts(), ["Done: shop", "Done: later", "Done: inspect"]);
    r.scene.press("row-c1");
    r.done("codex", "site");
    r.scene.rewrite("said-u2", "rewrite-u2");
    assert_eq!(r.scene.field(), "later");
    r.scene.keys("cmd-a");
    r.scene.write("different");
    r.scene.press("send");
    r.done("codex", "different");
    assert_eq!(r.texts(), ["Done: shop", "Done: different"]);
    assert_ne!(r.current().session, original.session);
    let briefing = std::fs::read_to_string(rig.root.join("agent/retelling")).unwrap();
    assert!(briefing.contains("shop") && !briefing.contains("site") && !briefing.contains("later"));
}

impl Real {
    fn wait_for_handover(&mut self, text: &str) {
        self.till("waiting with a recipient", |m, _| {
            m.here().is_some_and(|o| {
                o.head.queue.iter().any(|q| {
                    q.text == text
                        && !q.now
                        && m.desk
                            .open()
                            .is_some_and(|row| row.recipients.contains_key(&q.id))
                })
            })
        });
        self.scene.frame(230);
    }
}

#[gpui::test]
fn stopping_by_hand_leaves_the_other_agent_waiting_for_a_click(cx: &mut TestAppContext) {
    let rig = Rig::new("window-pass-stop", USUAL);
    let mut observer = rig.view();
    observer.begin(&rig, "claude");
    observer.send("u1", "count 5000 every 10", true);
    observer.till("first words", |s| !s.texts().is_empty() && s.row().turn > 0);
    let mut r = open(cx, &rig);
    r.choose("line-1");
    r.post("site");
    r.wait_for_handover("site");
    r.scene.keys("cmd-enter");
    r.scene.press("send");
    r.till("stopped by hand", |m, _| {
        m.here()
            .is_some_and(|o| o.head.status == Status::Idle && o.head.queue.len() == 1)
            && m.desk
                .open()
                .is_some_and(|row| row.agent == "claude" && row.status == Status::Idle)
    });
    r.scene.frame(230);
    let stopped = observer.till("stop", |s| {
        s.items
            .iter()
            .any(|i| matches!(i.body, Body::Note(Note::Stopped)))
    });
    assert_eq!(stopped.head.queue[0].text, "site");
    r.scene.press("now-0");
    r.done("codex", "site");
}

#[gpui::test]
fn a_limit_releases_a_waiting_handover_and_the_warning_can_interrupt_a_question(
    cx: &mut TestAppContext,
) {
    let rig = Rig::new("window-pass-limit", USUAL);
    let mut observer = rig.view();
    observer.begin(&rig, "claude");
    observer.send("u1", "ask limit", true);
    observer.till("permission", |s| s.head.status == Status::Blocked);
    let mut r = open(cx, &rig);
    r.choose("line-1");
    r.post("site");
    r.wait_for_handover("site");
    look_at_the_card();
    r.scene.press("allow");
    r.done("codex", "site");
    assert!(
        observer
            .answered_by("site", "codex")
            .items
            .iter()
            .any(|i| matches!(
                i.body,
                Body::Error(Problem {
                    why: Why::Limit { .. },
                    ..
                })
            ))
    );
    r.post("ask");
    r.till("another permission", |m, _| {
        m.here().is_some_and(|o| !o.head.asks.is_empty())
    });
    r.scene.frame(230);
    r.choose("line-0");
    r.post("return");
    r.wait_for_handover("return");
    assert!(r.scene.sees("allow"));
    r.scene.press("now-0");
    r.done("claude", "return");
    assert!(!r.scene.sees("allow"));
    let end = observer.answered_by("return", "claude");
    assert!(
        end.items
            .iter()
            .any(|i| matches!(i.body, Body::Note(Note::Stopped)))
    );
    assert!(end.head.asks.is_empty());
}

#[gpui::test]
fn a_rejected_handover_can_be_edited_and_retried_after_a_crash(cx: &mut TestAppContext) {
    let mut rig = Rig::new("window-pass-retry", USUAL);
    let mut observer = rig.view();
    observer.begin(&rig, "claude");
    observer.send("u1", "shop", true);
    observer.answered_by("shop", "claude");
    let mut r = open(cx, &rig);
    r.done("claude", "shop");
    let original = r.current();
    std::fs::write(rig.root.join("agent/refuse-once"), "").unwrap();
    r.choose("line-1");
    r.post("site");
    observer.till("rejected", |s| {
        s.items
            .iter()
            .any(|i| matches!(&i.body, Body::Error(p) if p.text.contains("refused before")))
    });
    r.till("roll back", |m, _| {
        m.here().is_some_and(|o| {
            o.head.status == Status::Idle && o.head.queue.first().is_some_and(|q| !q.now)
        }) && m
            .desk
            .open()
            .is_some_and(|row| row.agent == "claude" && row.status == Status::Idle)
    });
    assert_eq!(r.current().session, original.session);
    assert_eq!(r.current().settings, original.settings);
    assert_eq!(r.texts(), ["Done: shop"]);
    drop((r, observer));
    rig.crash();
    rig.again();
    let mut r = open(cx, &rig);
    assert_eq!(r.current().session, original.session);
    r.scene.press("edit-0");
    r.till("unqueued", |m, _| {
        m.here().is_some_and(|o| o.head.queue.is_empty()) && m.desk.draft().text == "site"
    });
    assert_eq!(r.scene.field(), "site");
    assert!(
        r.scene
            .desk(|d| d.next_agent().is_some_and(|n| n.agent == "codex"))
    );
    r.scene.press("send");
    r.done("codex", "site");
    assert_eq!(r.texts(), ["Done: shop", "Done: site"]);
    drop(r);
    rig.crash();
    rig.again();
    let mut r = open(cx, &rig);
    r.done("codex", "site");
    assert_eq!(r.texts(), ["Done: shop", "Done: site"]);
    assert!(r.scene.sees("agent-transition"));
    assert_eq!(r.scene.desk(|d| d.rows().len()), 1);
}

#[gpui::test]
fn an_empty_thread_can_change_agent_and_then_choose_its_model(cx: &mut TestAppContext) {
    let rig = Rig::new("window-pass-empty", USUAL);
    std::fs::write(rig.root.join("agent/model-options"), "").unwrap();
    let mut observer = rig.view();
    observer.begin(&rig, "codex");
    let mut r = open(cx, &rig);
    r.choose("line-0");
    assert!(!r.scene.sees("next-agent"));
    r.post("shop");
    r.done("claude", "shop");
    assert!(!r.scene.sees("agent-transition"));
    assert!(!rig.root.join("agent/retelling").exists());
    let first = r.current();
    r.till("two models", |m, _| {
        m.desk
            .agent("claude")
            .is_some_and(|a| a.models.iter().any(|v| v.id == "small"))
    });
    r.scene.press("model");
    r.scene.press("pick-model-small");
    r.scene.keys("escape");
    assert!(!r.scene.sees("next-agent"));
    r.post("site");
    r.done("claude", "site");
    assert_eq!(r.current().session, first.session);
    assert_eq!(r.current().settings.model.as_deref(), Some("small"));
    r.choose("line-1");
    r.post("another");
    r.done("codex", "another");
    assert_eq!(r.current().others["claude"].model.as_deref(), Some("small"));
    r.choose("line-0");
    r.post("return");
    r.done("claude", "return");
    assert_eq!(r.current().session, first.session);
    assert_eq!(r.current().settings.model.as_deref(), Some("small"));
}

#[gpui::test]
fn a_codex_reroute_changes_the_model_button_and_explains_it_in_the_feed(cx: &mut TestAppContext) {
    let mut rig = Rig::new("window-reroute", USUAL);
    let mut observer = rig.view();
    observer.begin(&rig, "codex");
    observer.send("u1", "shop", false);
    observer.answered_by("shop", "codex");
    let mut r = open(cx, &rig);
    r.done("codex", "shop");
    r.till("Codex models", |m, _| {
        m.desk
            .agent("codex")
            .is_some_and(|a| a.models.iter().any(|v| v.id == "big"))
    });
    r.scene.press("model");
    r.scene.press("pick-model-big");
    r.scene.keys("escape");
    r.till("explicit model", |m, _| {
        m.desk
            .open()
            .is_some_and(|row| row.settings.model.as_deref() == Some("big"))
    });
    assert!(r.scene.sees("model label: Big"));
    r.post("reroute");
    r.done("codex", "reroute");
    let changed = |r: &mut Real| {
        assert_eq!(r.current().settings.model.as_deref(), Some("small"));
        assert!(r.scene.sees("model label: small"));
        assert!(r.scene.sees("note: The model has changed: big → small"));
    };
    changed(&mut r);
    drop((r, observer));
    rig.crash();
    rig.again();
    let mut r = open(cx, &rig);
    r.done("codex", "reroute");
    changed(&mut r);
}

#[gpui::test]
fn editing_an_acp_command_keeps_the_earlier_part_and_the_next_command_stays_a_command(
    cx: &mut TestAppContext,
) {
    let rig = Rig::new("window-pass-acp", USUAL);
    rig.install_acp(".kimi-code/bin", "kimi");
    let mut observer = rig.view();
    observer.begin(&rig, "codex");
    observer.send("u1", "shop", true);
    observer.answered_by("shop", "codex");
    assert_eq!(
        observer.ask(Request::Pass {
            chat: CHAT.into(),
            message: message("u2", "/review"),
            next: NextAgent {
                agent: "kimi".into(),
                ..Default::default()
            },
        }),
        None
    );
    observer.answered_by("/review", "kimi");
    let mut r = open(cx, &rig);
    r.done("kimi", "/review");
    let first = r.current().session;
    std::fs::write(rig.root.join("agent/session-id"), "second").unwrap();
    r.scene.rewrite("said-u2", "rewrite-u2");
    assert_eq!(r.scene.field(), "/review");
    r.scene.keys("cmd-a");
    r.scene.write("site");
    r.scene.press("send");
    r.done("kimi", "site");
    assert_ne!(r.current().session, first);
    assert_eq!(r.current().session.as_deref(), Some("second"));
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/chat-opens"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["thread/start", "session/new", "session/new"]
    );
    assert_eq!(r.texts(), ["Done: shop", "Done: site"]);
    let briefing = std::fs::read_to_string(rig.root.join("agent/retelling")).unwrap();
    assert!(briefing.contains("shop") && !briefing.contains("/review"));
    r.choose("to-claude");
    r.post("/review");
    r.done("claude", "/review");
    let final_turn = observer.answered_by("/review", "claude");
    let last = final_turn
        .items
        .iter()
        .rev()
        .find_map(|i| match &i.body {
            Body::User(s) => Some(s),
            _ => None,
        })
        .unwrap();
    assert_eq!(last.text, "/review");
    assert_eq!(
        last.transition.as_deref(),
        Some(&("kimi".into(), "claude".into()))
    );
}

#[gpui::test]
fn the_handover_waits_for_both_a_subagent_and_a_command(cx: &mut TestAppContext) {
    let rig = Rig::new("window-pass-work", USUAL);
    let mut observer = rig.view();
    observer.begin(&rig, "claude");
    observer.send("u1", "reviewer back", true);
    observer.till("background work", |s| {
        s.head.jobs.len() == 2 && s.head.status == Status::Idle
    });
    let mut r = open(cx, &rig);
    r.choose("line-1");
    assert!(
        r.scene
            .sees("learn: when the background work of Claude ends")
    );
    r.post("site");
    r.wait_for_handover("site");
    assert_eq!(r.current().agent, "claude");
    r.scene.press("1 subagent · 1 command");
    r.scene.frame(230);
    r.scene.press("stop: npm run dev");
    r.till("only reviewer", |m, _| {
        m.here()
            .is_some_and(|o| o.head.jobs.len() == 1 && o.head.jobs[0].agent)
    });
    assert_eq!(r.current().agent, "claude");
    r.scene.frame(230);
    r.scene.press("stop: reviewer");
    r.done("codex", "site");
    assert_eq!(r.texts(), ["Done: reviewer back", "Done: site"]);
}

#[gpui::test]
fn editing_a_waiting_handover_leaves_jobs_alone_but_send_now_ends_them(cx: &mut TestAppContext) {
    let rig = Rig::new("window-pass-now", USUAL);
    let mut observer = rig.view();
    observer.begin(&rig, "claude");
    observer.send("u1", "reviewer back", true);
    observer.till("background work", |s| {
        s.head.jobs.len() == 2 && s.head.status == Status::Idle
    });
    let mut r = open(cx, &rig);
    r.choose("line-1");
    r.post("site");
    r.wait_for_handover("site");
    let mut second = rig.view();
    second.watch();
    let queued = second.till("waiting for jobs", |s| {
        s.head
            .queue
            .first()
            .is_some_and(|m| !m.now && m.text == "site")
    });
    let send = |turn, target| Request::Deliver {
        chat: CHAT.into(),
        turn,
        target,
        message: queued.head.queue[0].id.clone(),
    };
    let turn = queued.row().turn;
    assert_eq!(second.ask(send(turn, None)), Some(Refusal::Over));
    assert_eq!(
        second.ask(send(turn + 1, Some("codex".into()))),
        Some(Refusal::Over)
    );
    r.scene.press("edit-0");
    r.till("edit", |m, _| {
        m.here()
            .is_some_and(|o| o.head.queue.is_empty() && o.head.jobs.len() == 2)
            && m.desk.draft().text == "site"
    });
    assert_eq!(r.scene.field(), "site");
    r.scene.frame(230);
    r.scene.write(" again");
    r.scene.press("send");
    r.wait_for_handover("site again");
    r.scene.adapter(true);
    r.scene.control("Send now: the current work stops");
    r.scene.press("now-0");
    r.done("codex", "site again");
    assert_eq!(r.texts(), ["Done: reviewer back", "Done: site again"]);
    assert!(
        observer
            .answered_by("site again", "codex")
            .head
            .jobs
            .is_empty()
    );
}
