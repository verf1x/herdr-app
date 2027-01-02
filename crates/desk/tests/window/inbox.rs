use super::*;
use desk::{Console, TerminalAgent};

fn pending(id: &str) -> Head {
    Head {
        status: Status::Blocked,
        asks: vec![leave(id)],
        ..Head::default()
    }
}

fn order(scene: &Scene) -> Vec<String> {
    scene.desk(|d| {
        d.order()
            .into_iter()
            .map(|at| {
                d.rows()
                    .get(at)
                    .or_else(|| d.console_at(at))
                    .unwrap()
                    .chat
                    .clone()
            })
            .collect()
    })
}

fn change(scene: &mut Scene, f: impl FnOnce(&mut Model, &mut gpui::Context<Model>)) {
    let m = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene.cx.update(|_, cx| m.update(cx, f));
    scene.frame(240);
}

#[gpui::test]
fn a_folded_child_can_be_answered_from_the_inbox_without_losing_the_layout_or_draft(
    cx: &mut TestAppContext,
) {
    let mut child = row("b", 9, Status::Blocked);
    child.parent = Some("a".into());
    child.line = "Allow the checkout?".into();
    let mut failed = row("c", 30, Status::Idle);
    failed.parent = Some("a".into());
    failed.ended = Ended::Broken;
    failed.unread = true;
    failed.line = "Checkout failed".into();
    let mut reply = row("d", 50, Status::Idle);
    reply.ended = Ended::Done;
    reply.unread = true;
    reply.line = "Cart ready".into();
    let mut scene = Scene::new(
        cx,
        None,
        vec![
            row("a", 1, Status::Idle),
            child,
            failed.clone(),
            reply,
            row("e", 100, Status::Working),
        ],
    );
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.write("a private draft");
    scene.adapter(true);
    change(&mut scene, |model, cx| {
        model.change_list(
            |desk| {
                let list = &mut desk.kept.list;
                list.shape = ready()
                    .into_iter()
                    .find(|r| r.id == "tree")
                    .unwrap()
                    .of(list.shape);
                list.shape.words = false;
                list.unfold("/w/shop", false, false);
            },
            cx,
        )
    });
    let saved = scene.desk(|d| d.kept.list.clone());
    assert!(!scene.sees("row-b"));
    scene.press("inbox");
    scene.frame(240);
    assert_eq!(order(&scene), ["b", "c", "d"]);
    assert_eq!(
        scene.control("thread b, /w/shop, Needs you")["aria"]["description"],
        "Allow the checkout?"
    );
    assert_eq!(
        scene.control("thread c, /w/shop, Error")["aria"]["description"],
        "Checkout failed"
    );
    assert_eq!(
        scene.control("thread d, /w/shop, Done")["aria"]["description"],
        "Cart ready"
    );
    scene.press("row-b");
    scene.tell("b", pending("grant"));
    scene.frame(240);
    assert_eq!(scene.field(), "");
    look_at_the_card();
    scene.press("allow");
    assert!(scene.asked().iter().any(|r| matches!(r, Request::Answer {
        chat, ask, answer: Answer::Allow
    } if chat == "b" && ask == "grant")));
    scene.tell("b", Head::default());
    failed.unread = false;
    scene.rows(vec![row("b", 9, Status::Idle), failed], &[]);
    scene.frame(240);
    assert_eq!(order(&scene), ["d"]);
    assert!(!scene.sees("row-c"));
    scene.press("row-d");
    scene.tell("d", Head::default());
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("d".into()));
    scene.press("inbox");
    scene.frame(240);
    assert!(!scene.sees("row-d"));
    assert_eq!(scene.desk(|d| d.kept.list.clone()), saved);
    scene.go(Page::Chat("a".into()));
    assert_eq!(scene.field(), "a private draft");
}

#[gpui::test]
fn keys_reach_waiting_cards_and_leave_a_previously_hidden_sidebar_hidden(cx: &mut TestAppContext) {
    let mut scene = Scene::new(
        cx,
        None,
        vec![
            row("a", 1, Status::Idle),
            row("b", 3, Status::Blocked),
            row("c", 2, Status::Blocked),
        ],
    );
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.keys("cmd-b");
    scene.frame(240);
    assert!(!scene.sees("inbox"));
    scene.keys("cmd-shift-l");
    scene.frame(240);
    assert_eq!(order(&scene), ["b", "c"]);
    let next = if cfg!(target_os = "macos") {
        "cmd-shift-u"
    } else {
        "ctrl-shift-a"
    };
    scene.keys(next);
    scene.tell("b", pending("same-id"));
    assert!(scene.sees("allow"));
    scene.keys(next);
    scene.tell("c", pending("same-id"));
    scene.write("not that server");
    scene.keys("enter");
    assert!(scene.asked().iter().any(|r| matches!(r, Request::Answer {
        chat, ask, answer: Answer::Deny(words)
    } if chat == "c" && ask == "same-id" && words == "not that server")));
    scene.keys("cmd-shift-l");
    scene.frame(240);
    assert!(!scene.sees("inbox"));
    assert!(scene.desk(|d| d.kept.list_hidden));
}

#[gpui::test]
fn remote_inbox_items_name_the_host_even_in_identically_named_folders(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![]);
    scene.adapter(true);
    change(&mut scene, |model, cx| {
        for key in ["east/t1", "west/t1"] {
            let console = Console::remote(key.into(), "/work/shop".into(), 1).unwrap();
            model.attach_console(console, None, false, cx);
            model.console_agent(
                key,
                Some(TerminalAgent {
                    probe: TerminalProbe {
                        agent: "codex".into(),
                        folder: "/work/shop".into(),
                        ..Default::default()
                    },
                    title: "cart".into(),
                    status: Status::Blocked,
                    changed: 100,
                    ..Default::default()
                }),
                cx,
            );
        }
    });
    scene.press("inbox");
    scene.frame(240);
    scene.control("cart, east · /work/shop, Needs you");
    scene.spoken_click("cart, west · /work/shop, Needs you");
    assert_eq!(
        scene.desk(|d| d.page.clone()),
        Page::Terminal("west/t1".into())
    );
    assert_eq!(
        scene.model(|m| m.remote_machine().map(str::to_owned)),
        Some("west".into())
    );
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Answer { .. } | Request::Watch { .. }))
    );
}

fn broken(chat: &str) -> Row {
    Row {
        ended: Ended::Broken,
        session: Some(format!("session-{chat}")),
        ..row(chat, 2, Status::Idle)
    }
}

fn review(scene: &mut Scene) {
    scene.keys("cmd-shift-p");
    scene.write("resume interrupted");
    scene.press("found-0");
    scene.frame(240);
    assert_eq!(over(scene), Some("resume-interrupted"));
}

fn continuations(scene: &mut Scene) -> Vec<(String, Interrupted, String)> {
    scene
        .asked()
        .into_iter()
        .filter_map(|r| match r {
            Request::ResumeInterrupted {
                chat,
                expected,
                ticket,
                ..
            } => Some((chat, *expected, ticket)),
            Request::Send { .. } => panic!("a new message would skip the checks on the turn"),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn review_only_continues_selected_turns_and_never_touches_the_draft(cx: &mut TestAppContext) {
    let a = broken("a");
    let mut scene = Scene::new(
        cx,
        None,
        vec![
            a.clone(),
            broken("b"),
            broken("c"),
            Row {
                ended: Ended::Stopped,
                ..broken("stopped")
            },
            Row {
                status: Status::Working,
                ..broken("running")
            },
            Row {
                session: None,
                ..broken("unsent")
            },
            Row {
                agent: "absent".into(),
                ..broken("unknown")
            },
        ],
    );
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.write("private draft");
    scene.adapter(true);
    review(&mut scene);
    assert!(!scene.sees("resume-choice-stopped"));
    assert!(!scene.sees("resume-choice-running"));
    assert!(!scene.sees("resume-choice-unsent"));
    assert!(!scene.sees("resume-choice-unknown"));
    assert!(scene.sees("resume-choice-a"));
    scene.control("thread a, claude · /w/shop");
    scene.press("resume-cancel");
    assert!(continuations(&mut scene).is_empty());
    assert_eq!(scene.field(), "private draft");
    review(&mut scene);
    scene.press("resume-choice-b");
    // The list changed underneath the dialog. Never add, replace or
    // reorder the selected thread ids while the person is reading.
    scene.rows(
        vec![
            Row {
                session: Some("new-session".into()),
                ..broken("c")
            },
            broken("d"),
        ],
        &[],
    );
    assert!(!scene.sees("resume-choice-d"));
    assert!(continuations(&mut scene).is_empty());
    scene.press("resume-confirm");
    let requests = continuations(&mut scene);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, "a");
    assert_eq!(requests[0].1, a.interruption().unwrap());
    assert!(!requests[0].2.is_empty());
    scene.hear(vec![Word::News(News::Reply {
        to: scene.last.get(),
        error: None,
    })]);
    assert!(scene.model(|m| m.notice().is_some_and(|n| n.body.contains("thread c"))));
    assert_eq!(scene.field(), "private draft");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
}

#[gpui::test]
fn review_excludes_a_queue_and_reports_an_interrupted_batch_without_resending(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::new(cx, None, vec![broken("a"), broken("b"), broken("c")]);
    scene.go(Page::Chat("a".into()));
    scene.tell(
        "a",
        Head {
            queue: vec![Message {
                text: "waiting".into(),
                ..Message::default()
            }],
            queue_paused: true,
            ..Head::default()
        },
    );
    review(&mut scene);
    assert!(!scene.sees("resume-choice-a"));
    scene.keys("escape");
    assert!(continuations(&mut scene).is_empty());
    review(&mut scene);
    scene.press("resume-confirm");
    let requests = continuations(&mut scene);
    assert_eq!(requests.len(), 2);
    assert_ne!(requests[0].2, requests[1].2);
    let last = scene.last.get();
    scene.hear(vec![Word::News(News::Reply {
        to: last,
        error: None,
    })]);
    assert!(scene.model(|m| m.notice().is_none()));
    scene.hear(vec![
        Word::News(News::Reply {
            to: last - 1,
            error: Some(Refusal::Restarting),
        }),
        Word::Away("lost".into()),
        Word::Here,
    ]);
    assert!(scene.model(|m| {
        m.notice()
            .is_some_and(|n| n.body.contains("Check the thread list"))
    }));
    assert!(continuations(&mut scene).is_empty());
}
