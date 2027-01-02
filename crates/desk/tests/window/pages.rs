//! From one conversation to another, and what stands in the place of one.

use super::*;
use talk::wire::Refusal;

fn text(id: &str, over: bool) -> Item {
    Item {
        id: id.into(),
        at: 1,
        end: None,
        over,
        body: Body::Text {
            text: format!("Words of {id}."),
        },
    }
}

fn told(chat: &str, items: Vec<Item>, head: Head) -> Vec<Word> {
    vec![Word::News(News::Chat {
        chat: chat.into(),
        start: 0,
        items,
        head: Box::new(head),
    })]
}

impl Scene {
    /// The first of three threads on the screen, with an answer in it.
    pub(super) fn three(cx: &mut TestAppContext) -> Self {
        let rows = ["a", "b", "c"].map(|c| row(c, 1, Status::Idle));
        let mut scene = Self::new(cx, None, rows.into());
        scene.go(Page::Chat("a".into()));
        scene.hear(told("a", vec![text("a1", true)], Head::default()));
        scene.asked();
        scene
    }
}

#[gpui::test]
fn only_the_first_matching_return_marks_new_paragraphs(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let away = |s: &mut Scene| {
        s.press("row-b");
        s.tell("b", Head::default());
        s.press("row-a");
    };
    let item = |words: &str, at| Item {
        at,
        body: Body::Text { text: words.into() },
        ..text("a1", true)
    };
    let original = "Words of a1.";
    let more = "Words of a1.\n\nAnother paragraph.";
    let page = |s: &mut Scene, words: &str, at| {
        s.hear(told("a", vec![item(words, at)], Head::default()));
        s.frame(230);
    };
    away(&mut scene);
    page(&mut scene, original, 1);
    assert!(!scene.sees("new-messages"));
    page(&mut scene, more, 1);
    assert!(!scene.sees("new-messages"));
    away(&mut scene);
    let last = format!("{more}\n\nLast part.");
    page(&mut scene, &last, 1);
    assert!(scene.sees("new-messages"));
    let feed = scene.model(|m| m.here().unwrap().feed.clone());
    feed.read_with(&scene.cx, |f, _| assert!(f.list().is_following_tail()));
    away(&mut scene);
    page(&mut scene, &format!("{last}\n\nReplacement."), 2);
    assert!(!scene.sees("new-messages"));
    away(&mut scene);
    scene.write("send");
    scene.press("send");
    assert_eq!(scene.sent(), [("send".into(), false)]);
    scene.hear(told(
        "a",
        vec![
            item(&format!("{last}\n\nReplacement."), 2),
            text("a2", true),
        ],
        Head::default(),
    ));
    scene.frame(230);
    assert!(!scene.sees("new-messages"));
}

#[gpui::test]
fn the_sidebar_pencil_keeps_the_selected_project(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let mut other = row("d", 2, Status::Idle);
    other.folder = "/w/site/src".into();
    other.project = "/w/site".into();
    scene.rows(vec![other], &[]);
    for look in [Look::light(), Look::dark()] {
        scene.cx.update(|w, cx| {
            look.install(cx);
            w.refresh()
        });
        for (chat, project) in [("a", "/w/shop"), ("d", "/w/site")] {
            scene.go(Page::Chat(chat.into()));
            scene.press("new-thread");
            assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
            assert_eq!(scene.desk(|d| d.kept.folder.clone()), project);
        }
    }
}

#[gpui::test]
fn the_conversation_before_stays_until_the_next_one_is_ready(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.press("row-b");
    let watch = scene.watch.get();
    assert!(scene.sees("last"));
    // A newer press wins.
    scene.press("row-c");
    assert!(
        scene
            .asked()
            .contains(&Request::Unwatch { chat: "b".into() })
    );
    scene.hear(told("b", vec![text("b1", true)], Head::default()));
    scene.hear(vec![Word::News(News::Reply {
        to: watch,
        error: Some(Refusal::NoChat),
    })]);
    assert!(scene.model(|m| m.notice().is_none()));
    assert!(scene.sees("last"));
    scene.pass(210);
    scene.hear(told("c", vec![text("c1", true)], Head::default()));
    assert!(!scene.sees("last") && !scene.sees("comes-in"));
    let open = |scene: &Scene| scene.model(|m| m.here().map(|o| o.chat.clone()));
    assert_eq!(open(&scene).as_deref(), Some("c"));
    assert_eq!(
        scene.model(|m| m.notice().and_then(|n| n.title.clone())),
        None
    );
    // One that takes long is waited for on an empty page, and does not pop up.
    scene.rows(vec![row("d", 1, Status::Idle)], &[]);
    scene.frame(500);
    scene.press("row-d");
    scene.pass(230);
    assert!(!scene.sees("last"));
    scene.hear(told("d", vec![text("d1", true)], Head::default()));
    assert!(scene.sees("comes-in"));
    // It has the keyboard all along.
    scene.write("hi");
    assert_eq!(scene.field(), "hi");
    scene.press("row-b");
    assert!(scene.asked().contains(&Request::Watch { chat: "b".into() }));
    assert!(scene.sees("last"));
}

#[gpui::test]
fn an_empty_page_says_why(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.press("row-b");
    scene.cx.update(|_, cx| {
        scene.shell.read(cx).model.clone().update(cx, |m, cx| {
            m.desk.engine = desk::Engine::Connecting;
            cx.notify();
        })
    });
    scene.frame(300);
    assert!(scene.sees("blank: Connecting…"));
    scene.hear(vec![Word::Here]);
    scene.hear(told("b", vec![], Head::default()));
    assert!(scene.sees("blank: Write the first message"));
    scene.hear(vec![Word::Away("no engine".into())]);
    scene.go(Page::Chat("c".into()));
    assert!(!scene.sees("blank: no engine"));
    assert!(scene.sees("chat-away"));
    let at = scene.cx.debug_bounds("chat-away").unwrap().center();
    scene.cx.simulate_mouse_move(at, None, Modifiers::default());
    scene.cx.run_until_parked();
    scene.keys("cmd-k");
    assert!(scene.sees("find-away"));
    scene.hear(vec![Word::Here]);
    assert!(!scene.sees("chat-away") && !scene.sees("find-away"));
}

#[gpui::test]
fn the_folder_is_read_before_the_panel_is_asked_for(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.go(Page::Chat("b".into()));
    scene.pass(200);
    let is_read = |r: &Request| matches!(r, Request::Changes { .. });
    assert!(!scene.asked().iter().any(is_read));
    // Only of the one the person stays with.
    scene.go(Page::Chat("c".into()));
    scene.pass(310);
    let read = Request::Changes {
        folder: "/w/shop".into(),
    };
    let asked = scene.asked();
    let asked: Vec<_> = asked.iter().filter(|r| is_read(r)).collect();
    assert_eq!(asked, [&read]);
}

#[gpui::test]
fn a_conversation_open_elsewhere_goes_on_in_a_copy(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    assert!(!scene.sees("away"));
    let mut other = row("a", 1, Status::Idle);
    other.live = Some(Live {
        app: "cli".into(),
        ..Live::default()
    });
    for (app, message) in [
        (
            "orca",
            "away: The conversation is open in Orca. Close it there to continue here",
        ),
        (
            "claude-desktop",
            "away: The conversation is open in Claude. Close it there to continue here",
        ),
        (
            "claude-vscode",
            "away: The conversation is open in VS Code. Close it there to continue here",
        ),
        (
            "unknown",
            "away: The conversation is open in another program. Close it there to continue here",
        ),
        (
            "cli",
            "away: The conversation is open in the terminal. Close it there to continue here",
        ),
    ] {
        other.live.as_mut().unwrap().app = app.into();
        scene.rows(vec![other.clone()], &[]);
        scene.frame(200);
        assert!(scene.sees("away") && scene.sees(message));
    }
    scene.press("away-copy");
    let asked = scene.asked();
    let copy = |r: &Request| matches!(r, Request::Copy { of, before: None, .. } if of == "a");
    assert!(asked.iter().any(copy), "{asked:?}");
}

#[gpui::test]
fn changing_agent_from_an_error_card_sends_the_request_or_continues(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let item = |id: &str, body| Item {
        id: id.into(),
        at: 1,
        end: None,
        over: false,
        body,
    };
    for worked in [false, true] {
        let mut items = vec![item(
            "u",
            Body::User(Said {
                transition: None,
                text: "inspect".into(),
                files: vec!["/w/shop/plan.md".into()],
                mid: false,
                reached: Reached::Taken,
                turn: Some("t".into()),
            }),
        )];
        if worked {
            items.push(text("draft", false));
        }
        items.push(item(
            "x",
            Body::Error(Problem {
                why: Why::Other,
                text: "stopped".into(),
            }),
        ));
        scene.hear(told("a", items, Head::default()));
        let retry = if worked {
            "again: Continue"
        } else {
            "again: Try again"
        };
        let swap = scene.cx.debug_bounds("continue-with-codex").unwrap();
        let other = scene.cx.debug_bounds(retry).unwrap();
        assert_eq!(swap.center().y, other.center().y);
        assert!(swap.right() <= other.left());
        scene.press("continue-with-codex");
        let asked = scene.asked();
        let Some(Request::Pass { next, message, .. }) =
            asked.iter().find(|r| matches!(r, Request::Pass { .. }))
        else {
            panic!("{asked:?}")
        };
        assert_eq!(next.agent, "codex");
        assert_eq!(
            message.text,
            if worked {
                "Go on from where you stopped"
            } else {
                "inspect"
            }
        );
        assert_eq!(message.files.is_empty(), worked);
    }
    let mut absent = agent("codex");
    absent.installed = false;
    scene.hear(vec![Word::News(News::Agent(absent))]);
    assert!(!scene.sees("continue-with-codex"));
}

#[gpui::test]
fn the_actions_of_a_narrow_error_card_stay_inside_it(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene
        .cx
        .simulate_resize(gpui::size(gpui::px(630.), gpui::px(760.)));
    let item = Item {
        id: "x".into(),
        at: 1,
        over: true,
        end: None,
        body: Body::Error(Problem {
            why: Why::Other,
            text: "The agent is busy".into(),
        }),
    };
    scene.hear(told("a", vec![item], Head::default()));
    let bounds = scene
        .cx
        .debug_bounds("fault: claude: the turn ended with an error. Hover to see the details")
        .unwrap();
    let swap = scene.cx.debug_bounds("continue-with-codex").unwrap();
    let again = scene.cx.debug_bounds("again: Continue").unwrap();
    assert!(
        bounds.contains(&swap.origin) && bounds.contains(&again.bottom_right()),
        "{bounds:?} {swap:?} {again:?}"
    );
    assert!(swap.right() <= again.left() || swap.bottom() <= again.top());
    scene.press("again: Continue");
    assert!(scene.asked().iter().any(
        |r| matches!(r, Request::Send {message,..} if message.text=="Go on from where you stopped")
    ));
}

#[gpui::test]
fn an_interrupted_reply_offers_to_continue_after_the_restart(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let mut interrupted = text("failure", false);
    interrupted.body = Body::Error(Problem {
        why: Why::Restarted,
        text: String::new(),
    });
    scene.hear(told(
        "a",
        vec![text("first", false), interrupted],
        Head::default(),
    ));
    assert!(scene.sees("fault: Interrupted: the engine restarted"));
    scene.press("again: Continue");
    assert_eq!(
        scene.sent(),
        [("Go on from where you stopped".into(), false)]
    );
}

#[gpui::test]
fn a_message_nothing_came_of_is_sent_again_in_its_place(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let said = Said {
        transition: None,
        text: "go".into(),
        files: vec!["/w/shop/plan.md".into()],
        mid: false,
        reached: Reached::Taken,
        turn: Some("t".into()),
    };
    let item = |id: &str, body| Item {
        id: id.into(),
        at: 1,
        end: None,
        over: false,
        body,
    };
    let problem = Problem {
        why: Why::Other,
        text: "it broke".into(),
    };
    let items = vec![
        text("a1", true),
        item("u", Body::User(said)),
        item("x", Body::Error(problem)),
    ];
    scene.hear(told("a", items, Head::default()));
    assert!(scene.sees("fault: claude: the turn ended with an error. Hover to see the details"));
    scene.press("again: Try again");
    let asked = scene.asked();
    let [
        Request::Rewrite {
            instead, message, ..
        },
    ] = &asked[..]
    else {
        panic!("{asked:?}");
    };
    let is = (instead.as_str(), message.text.as_str(), &message.files[..]);
    assert_eq!(is, ("u", "go", &["/w/shop/plan.md".to_owned()][..]));
    // The agent has it no longer: the words are in the field.
    let error = Some(Refusal::NoReturn);
    scene.hear(vec![Word::News(News::Reply {
        to: scene.last.get(),
        error,
    })]);
    assert_eq!(scene.field(), "go");
}

pub(super) fn record_launches(scene: &mut Scene) -> Rc<RefCell<Vec<desk::Launch>>> {
    use desk::{Guest, Happened};
    let commands = Rc::new(RefCell::new(Vec::new()));
    let record = commands.clone();
    scene.cx.update(|_, cx| {
        let model = scene.shell.read(cx).model.clone();
        cx.subscribe(&model, move |_, event: &Happened, _| {
            if let Happened::Terminal(command) = event {
                record.borrow_mut().push(command.clone());
            }
        })
        .detach();
        scene.shell.update(cx, |shell, cx| {
            shell.install_guests(
                vec![Guest {
                    id: "terminal".into(),
                    name: "terminal".into(),
                    title: "Terminal".into(),
                    icon: None,
                    width: 400.,
                    props: serde_json::Value::Null,
                }],
                Box::new(|_, _, _| Err("no shell in tests".into())),
                cx,
            )
        });
    });
    commands
}

#[gpui::test]
fn a_terminal_can_start_elsewhere_without_moving_the_chat_or_its_draft(cx: &mut TestAppContext) {
    use desk::Launch;
    let mut scene = Scene::with(cx, Head::default());
    let commands = record_launches(&mut scene);
    let root = tempfile::tempdir().unwrap();
    let shop = root.path().join("shop");
    let site = |i| root.path().join(format!("site{i}"));
    let folder = client::place::wire(&shop);
    let mut pinned = vec![folder.clone(), "relative".to_owned()];
    pinned.extend((1..=10).map(|i| client::place::wire(&site(i))));
    scene.hear(vec![Word::News(News::Projects(Projects {
        pinned,
        ..Projects::default()
    }))]);
    let mut chat = row("a", 1, Status::Idle);
    chat.folder = folder.clone();
    chat.project = folder.clone();
    chat.session = Some("session-shop".into());
    chat.settings.effort = Some("high".into());
    scene.rows(vec![chat.clone()], &[]);
    scene.write("in progress");
    for look in [Look::light(), Look::dark()] {
        scene.cx.update(|window, cx| {
            look.install(cx);
            window.refresh();
        });
        scene.cx.run_until_parked();
        for (line, path) in [
            ("line-0", shop.clone()),
            ("line-1", site(1)),
            ("line-7", site(7)),
            ("line-9", std::env::home_dir().unwrap()),
        ] {
            scene.press("terminal-folders");
            scene.press(line);
            assert_eq!(commands.take(), [Launch::In(path)]);
        }
        for choice in [None, Some(shop.join("sub dir"))] {
            scene.press("terminal-folders");
            scene.press("line-10");
            scene.cx.simulate_path_prompt_response(|options| {
                assert!(options.directories && !options.files && !options.multiple);
                choice.clone().map(|p| vec![p])
            });
            scene.cx.run_until_parked();
            assert_eq!(
                commands.take(),
                choice.into_iter().map(Launch::In).collect::<Vec<_>>()
            );
        }
        for (line, resume) in [
            ("line-12", None),
            ("line-13", Some(("a".into(), "session-shop".into()))),
        ] {
            scene.press("terminal-folders");
            scene.press(line);
            assert_eq!(
                commands.take(),
                [Launch::Agent(Box::new(desk::AgentTerminal {
                    agent: "claude".into(),
                    folder: folder.clone(),
                    settings: chat.settings.clone(),
                    tree: None,
                    resume
                }))]
            );
        }
        assert_eq!(scene.field(), "in progress");
        assert_eq!(scene.model(Model::on_screen)["cwd"], folder);
        assert!(scene.sent().is_empty());
    }
}

#[gpui::test]
fn a_hidden_terminal_does_not_redirect_the_next_shell(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let commands = record_launches(&mut scene);
    let root = tempfile::tempdir().unwrap();
    let shop = root.path().join("shop");
    let site = root.path().join("site");
    let mut chat = row("a", 1, Status::Idle);
    chat.folder = client::place::wire(&shop);
    chat.project = chat.folder.clone();
    scene.rows(vec![chat], &[]);
    let model = scene
        .shell
        .read_with(&scene.cx, |shell, _| shell.model.clone());
    for (tab, folder) in [(Some(desk::Tab::Guest), &site), (None, &shop)] {
        scene.cx.update(|_, cx| {
            model.update(cx, |m, _| {
                m.terminal_directory = Some(site.clone());
                m.desk.kept.panel.tab = tab;
            })
        });
        scene.keys("cmd-t");
        assert_eq!(commands.take(), [desk::Launch::In(folder.to_path_buf())]);
        scene.press("terminal-folders");
        scene.press("line-0");
        assert_eq!(commands.take(), [desk::Launch::In(folder.to_path_buf())]);
    }
}

#[gpui::test]
fn login_uses_the_installed_command_even_after_a_switch(cx: &mut TestAppContext) {
    use desk::Launch;
    let mut scene = Scene::three(cx);
    let commands = record_launches(&mut scene);
    let item = Item {
        id: "err".into(),
        at: 1,
        over: true,
        end: None,
        body: Body::Error(Problem {
            why: Why::SignIn {
                agent: "codex".into(),
                name: "Codex".into(),
                command: "untrusted command".into(),
                interactive: false,
            },
            text: String::new(),
        }),
    };
    for look in [Look::light(), Look::dark()] {
        scene.cx.update(|window, cx| {
            look.install(cx);
            window.refresh();
        });
        scene.hear(told("a", vec![item.clone()], Head::default()));
        assert!(scene.sees("fault: Codex has logged out. Open a terminal and run codex login"));
        assert!(!scene.sees("again: Continue"));
        scene.press("agent-login");
        assert_eq!(
            commands.borrow_mut().pop(),
            Some(Launch::Login(vec!["codex".into(), "login".into()]))
        );
        assert_eq!(scene.desk(|d| d.open().unwrap().agent.clone()), "claude");
    }
    scene.hear(told("a", vec![item, text("later", true)], Head::default()));
    assert!(!scene.sees("agent-login"));
}

#[gpui::test]
fn terminal_buttons_follow_the_current_session(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let commands = record_launches(&mut scene);
    let returned = Rc::new(RefCell::new(Vec::new()));
    let record = returned.clone();
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene.cx.update(|_, cx| {
        cx.subscribe(&model, move |_, event: &desk::Happened, _| {
            if let desk::Happened::ReturnTerminal(lease) = event {
                record.borrow_mut().push(lease.clone());
            }
        })
        .detach();
    });
    let stale = |scene: &mut Scene| {
        scene.cx.update(|window, cx| {
            model.update(cx, |m, cx| {
                m.run(desk::menu::Do::ResumeTerminal("a".into()), window, cx)
            })
        });
    };
    for look in [Look::light(), Look::dark()] {
        scene.cx.update(|w, cx| {
            look.install(cx);
            w.refresh();
        });
        let mut r = row("a", 1, Status::Idle);
        scene.rows(vec![r.clone()], &[]);
        scene.press("agent-terminal");
        assert!(commands.take().is_empty());
        assert!(scene.model(|m| m.notice().is_some()));
        r.turn = 0;
        r.title = Title::None;
        scene.rows(vec![r.clone()], &[]);
        scene.press("agent-terminal");
        assert!(
            matches!(commands.take().as_slice(),[desk::Launch::Agent(a)] if a.resume.is_none())
        );
        r.title = Title::Words("shop".into());
        r.session = Some("shop".into());
        scene.rows(vec![r.clone()], &[]);
        scene.press("agent-terminal");
        assert!(
            matches!(commands.take().as_slice(),[desk::Launch::Agent(a)] if a.resume==Some(("a".into(),"shop".into())))
        );
        r.status = Status::Working;
        scene.rows(vec![r.clone()], &[]);
        assert!(!scene.sees("agent-terminal") && scene.sees("transfer"));
        stale(&mut scene);
        assert!(commands.take().is_empty());
        assert!(scene.model(|m| m.notice().is_some()));
        r.status = Status::Idle;
        r.live = Some(Live {
            app: "cli".into(),
            busy: false,
        });
        scene.rows(vec![r.clone()], &[]);
        assert!(!scene.sees("return-chat"));
        r.terminal = Some("shop-1".into());
        scene.rows(vec![r], &[]);
        scene.press("return-chat");
        assert_eq!(returned.take(), ["shop-1"]);
        assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    }
}

#[gpui::test]
fn new_terminal_uses_the_chosen_branch_and_close_returns_to_origin(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let commands = record_launches(&mut scene);
    scene.go(Page::Chat("b".into()));
    scene.go(Page::New);
    let folder = scene.desk(|d| d.kept.folder.clone());
    let trees = vec![Tree {
        path: folder.clone(),
        branch: Some("main".into()),
    }];
    scene.hear(vec![Word::News(News::Branches {
        folder: folder.clone(),
        trees,
        branches: vec!["next".into(), "main".into()],
    })]);
    scene.press("branch");
    scene.press("line-1");
    scene.write("draft");
    scene.press("agent-terminal");
    assert!(
        matches!(commands.take().as_slice(),[desk::Launch::Agent(a)] if a.tree==Some(Some("next".into())) && a.folder==folder && a.resume.is_none())
    );
    scene.press("agent-terminal");
    assert!(matches!(commands.take().as_slice(),[desk::Launch::Agent(a)] if a.tree.is_none()));
    scene.press("branch");
    scene.press("line-1");
    scene.keys("cmd-t");
    assert_eq!(
        commands.take(),
        [desk::Launch::Worktree {
            folder: folder.clone().into(),
            base: Some("next".into())
        }]
    );
    scene.keys("cmd-t");
    assert_eq!(commands.take(), [desk::Launch::In(folder.into())]);
    assert_eq!(scene.field(), "draft");
    scene.keys("cmd-w");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
    scene.go(Page::New);
    assert_eq!(scene.field(), "draft");
}

#[gpui::test]
fn refusal_keeps_the_pin_the_typed_name_and_the_current_page(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let mut pinned = row("a", 1, Status::Idle);
    pinned.pinned = 99;
    scene.rows(vec![pinned], &[]);
    scene.keys("cmd-w");
    let close = scene.last.get();
    scene.go(Page::Chat("c".into()));
    scene.hear(vec![Word::News(News::Reply {
        to: close,
        error: Some(Refusal::InUse),
    })]);
    assert_eq!(scene.desk(|d| d.row("a").unwrap().pinned), 99);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("c".into()));
    assert!(
        scene
            .model(|m| m.notice().and_then(|n| n.title.clone()))
            .unwrap()
            .contains("close")
    );
    assert!(scene.desk(|d| d.kept.closed.is_empty()));
    scene.keys("f2");
    scene.write("new");
    scene.keys("enter enter");
    let rename = scene.last.get();
    assert_eq!(
        scene
            .asked()
            .iter()
            .filter(|r| matches!(r, Request::Rename { .. }))
            .count(),
        1
    );
    scene.hear(vec![Word::News(News::Reply {
        to: rename,
        error: Some(Refusal::InUse),
    })]);
    assert!(scene.sees("rename"));
    assert!(
        scene
            .model(|m| m.notice().and_then(|n| n.title.clone()))
            .unwrap()
            .contains("rename")
    );
    scene.press("notice: Couldn't rename it");
    assert!(scene.sees("rename"));
    scene.write(" name");
    scene.keys("enter");
    assert_eq!(
        scene.asked(),
        [Request::Rename {
            chat: "c".into(),
            name: "new name".into()
        }]
    );
    scene.hear(vec![Word::News(News::Reply {
        to: scene.last.get(),
        error: None,
    })]);
    assert!(!scene.sees("rename"));
}

#[gpui::test]
fn a_parent_link_opens_the_parent_and_close_skips_its_children(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let mut child = row("b", 2, Status::Idle);
    child.parent = Some("a".into());
    scene.rows(vec![child, row("a", 3, Status::Idle)], &[]);
    scene.go(Page::Chat("b".into()));
    scene.press("parent-thread");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    scene.keys("cmd-w");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("c".into()));
    scene.go(Page::New);
    scene.rows(vec![], &["a", "b"]);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
    scene.asked();
    scene.keys("cmd-shift-t");
    assert_eq!(scene.asked(), [Request::Reopen { chat: "a".into() }]);
}

#[gpui::test]
fn the_model_picker_selects_an_agent_or_offers_an_installer(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let commands = record_launches(&mut scene);
    scene.write("draft");
    scene.press("model");
    scene.press("choice: codex");
    assert_eq!(
        scene.desk(|d| d.agent_here().unwrap().agent.clone()),
        "codex"
    );
    assert!(scene.sent().is_empty());
    assert_eq!(scene.field(), "draft");
    let mut third = agent("cursor");
    scene.hear(vec![Word::News(News::Agent(third.clone()))]);
    scene.press("model");
    // All three installed agents are offered, below the models.
    scene.press("line-6");
    assert_eq!(
        scene.desk(|d| d.agent_here().unwrap().agent.clone()),
        "cursor"
    );
    assert_eq!(scene.field(), "draft");
    scene.go(Page::New);
    third.acp = Some(Box::new(AcpInfo {
        modes: vec![Access::Ask],
        install: "install shop".into(),
        minimum: "1.0".into(),
        site: String::new(),
        login: vec![],
        resume: vec![],
    }));
    scene.hear(
        [agent("claude"), agent("codex"), third]
            .into_iter()
            .map(|mut a| {
                a.installed = false;
                Word::News(News::Agent(a))
            })
            .collect(),
    );
    assert!(scene.desk(|d| d.agent_here().is_none()));
    assert!(scene.sees("model label: Install an agent"));
    let (claude, codex) = if cfg!(windows) {
        (
            "winget install Anthropic.ClaudeCode",
            "npm install -g @openai/codex",
        )
    } else {
        (
            "curl -fsSL https://claude.ai/install.sh | bash",
            "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
        )
    };
    for (line, cmd) in [("line-1", claude), ("line-2", codex), ("line-3", "install shop")] {
        scene.press("model");
        scene.press(line);
        assert_eq!(commands.take(), [desk::Launch::Install(cmd.into())]);
    }
    assert!(scene.asked().contains(&Request::Agents));
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn close_only_reaches_the_visible_chat_and_never_its_hidden_console(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    let ended = Rc::new(RefCell::new(Vec::new()));
    let record = ended.clone();
    scene.cx.update(|_, cx| {
        cx.subscribe(&model, move |_, event: &desk::Happened, _| {
            if let desk::Happened::EndConsole(key) = event {
                record.borrow_mut().push(key.clone());
            }
        })
        .detach();
        let console = desk::Console::new("one".into(), "/w/shop".into(), feed::now());
        model.update(cx, |m, cx| {
            m.attach_console(console, Some("a".into()), true, cx)
        });
    });
    scene.cx.run_until_parked();
    scene.go(Page::Chat("a".into()));
    scene.asked();
    scene.keys("cmd-w");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::CloseIf { chat,mode: CloseMode::Close,..} if chat=="a"))
    );
    assert!(ended.borrow().is_empty());
    assert!(scene.desk(|d| d.kept.consoles.contains_key("one")));
}

#[gpui::test]
fn main_shells_group_by_project_and_return_to_their_own_chat(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    let start = |scene: &mut Scene, key: &str, path: &str| {
        let shell = desk::Console::new(key.into(), path.into(), feed::now());
        scene.cx.update(|_, cx| {
            model.update(cx, |m, cx| {
                let from = m.desk.page.chat().map(str::to_owned);
                m.attach_console(shell, from, true, cx);
            })
        });
        scene.cx.run_until_parked();
    };
    let end = |scene: &mut Scene, key: &str| {
        scene
            .cx
            .update(|_, cx| model.update(cx, |m, cx| m.console_ended(key, cx)));
        scene.cx.run_until_parked();
    };
    for look in [Look::light(), Look::dark()] {
        scene.cx.update(|w, cx| {
            look.install(cx);
            w.refresh()
        });
        scene.go(Page::Chat("b".into()));
        scene.hear(told("b", vec![text("b1", true)], Head::default()));
        scene.write("draft");
        let draft = scene.desk(|d| d.draft());
        assert!(!draft.text.is_empty());
        start(&mut scene, "one", "/w/shop");
        scene.frame(200);
        assert!(scene.sees("console-row"));
        scene.cx.update(|_, cx| {
            model.update(cx, |m, cx| {
                m.console_activity(
                    "one",
                    Some("cargo".into()),
                    Some(std::path::Path::new("/w/shop/src")),
                    cx,
                )
            })
        });
        scene.cx.run_until_parked();
        let label = |scene: &Scene| scene.desk(|d| d.console_title(d.console().unwrap()));
        assert_eq!(label(&scene), "cargo");
        assert_eq!(scene.desk(|d| desk::mark(d.console().unwrap())), None);
        scene.go(Page::Chat("b".into()));
        scene.press_right("console-row");
        scene.press("line-0");
        scene.write("build");
        scene.keys("enter");
        assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
        scene.press("console-row");
        assert_eq!(label(&scene), "build");
        scene
            .cx
            .update(|_, cx| model.update(cx, |m, cx| m.console_activity("one", None, None, cx)));
        scene.cx.run_until_parked();
        assert_eq!(label(&scene), "build");
        assert_eq!(scene.desk(|d| d.list().projects[0].threads), 4);
        scene.go(Page::Chat("a".into()));
        scene.press("console-row");
        assert_eq!(scene.desk(|d| d.page.clone()), Page::Terminal("one".into()));
        start(&mut scene, "two", "/w/site");
        assert_eq!(scene.desk(|d| d.list().projects.len()), 2);
        assert!(scene.desk(|d| d.kept.consoles["two"].is_none()));
        assert!(scene.desk(|d| d.open().is_none()));
        end(&mut scene, "two");
        assert_eq!(scene.desk(|d| d.page.clone()), Page::Terminal("one".into()));
        end(&mut scene, "one");
        assert!(scene.desk(|d| d.kept.console_names.is_empty()));
        assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
        assert_eq!(scene.desk(|d| d.draft()), draft);
        assert!(scene.desk(|d| d.kept.closed.is_empty()));
        start(&mut scene, "other", "/w/shop");
        scene.go(Page::Chat("a".into()));
        end(&mut scene, "other");
        assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    }
    start(&mut scene, "last", "/w/site");
    scene.rows(vec![], &["a"]);
    end(&mut scene, "last");
    assert_ne!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert_eq!(scene.desk(|d| d.kept.closed.clone()), ["a"]);
}

#[gpui::test]
fn window_buttons_only_belong_to_an_undecorated_window(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let handle = scene.cx.update(|window, _| window.window_handle());
    let controls = |scene: &mut Scene, shown: bool| {
        scene.cx.update(|window, _| window.refresh());
        scene.cx.run_until_parked();
        for name in ["window-close", "window-minimize", "window-maximize"] {
            assert_eq!(scene.sees(name), shown, "{name}");
        }
    };
    scene.press("hide-list");
    scene
        .cx
        .simulate_resize(gpui::size(gpui::px(800.), gpui::px(640.)));
    controls(&mut scene, cfg!(windows));
    scene.cx.update(|window, _| window.toggle_fullscreen());
    controls(&mut scene, false);
    let files = scene.cx.debug_bounds("files-tab").unwrap().size.width;
    scene.cx.simulate_window_decorations_change(
        handle,
        gpui::Decorations::Client {
            tiling: Default::default(),
        },
    );
    controls(&mut scene, false);
    scene.cx.update(|window, _| window.toggle_fullscreen());
    controls(&mut scene, true);
    assert_eq!(
        scene.cx.debug_bounds("files-tab").unwrap().size.width,
        files
    );
    scene.press("files-tab");
    scene.cx.update(|window, _| window.toggle_fullscreen());
    controls(&mut scene, false);
    scene.cx.update(|window, _| window.toggle_fullscreen());
    controls(&mut scene, true);
    scene
        .cx
        .simulate_window_decorations_change(handle, gpui::Decorations::Server);
    controls(&mut scene, cfg!(windows));
    scene.cx.simulate_window_decorations_change(
        handle,
        gpui::Decorations::Client {
            tiling: Default::default(),
        },
    );
    controls(&mut scene, true);
    scene.press("window-close");
    assert!(cx.update(|cx| cx.windows().is_empty()));
}

#[gpui::test]
fn caption_buttons_and_the_three_panel_labels_change_at_the_same_bar_width(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::three(cx);
    let handle = scene.cx.update(|window, cx| {
        scene.shell.update(cx, |shell, cx| {
            shell.install_guests(
                vec![desk::Guest {
                    id: "terminal".into(),
                    name: String::new(),
                    title: "Terminal".into(),
                    icon: Some("terminal.svg".into()),
                    width: 580.,
                    props: serde_json::Value::Null,
                }],
                Box::new(|_, _, _| panic!("hover must not start a terminal")),
                cx,
            );
        });
        window.window_handle()
    });
    scene.press("hide-list");
    scene.cx.simulate_window_decorations_change(
        handle,
        gpui::Decorations::Client {
            tiling: Default::default(),
        },
    );
    let tabs = ["files-tab", "changes-tab", "guest-terminal"];
    let resize = |scene: &mut Scene, width, button| {
        scene
            .cx
            .simulate_resize(gpui::size(gpui::px(width), gpui::px(640.)));
        scene.frame(200);
        for id in ["window-minimize", "window-maximize", "window-close"] {
            assert_eq!(
                scene.cx.debug_bounds(id).unwrap().size.width,
                gpui::px(button)
            );
        }
        tabs.map(|id| scene.cx.debug_bounds(id).unwrap().size.width)
    };
    let full = resize(&mut scene, 730., 36.);
    let compact = resize(&mut scene, 729., 28.);
    for (long, short) in full.into_iter().zip(compact) {
        assert!(short < long);
    }
    let tips = if cfg!(target_os = "macos") {
        ["tip: Files  ⇧⌘E", "tip: Changes  ⇧⌘G", "tip: Terminal"]
    } else {
        [
            "tip: Files  Ctrl+Shift+E",
            "tip: Changes  Ctrl+Shift+G",
            "tip: Terminal",
        ]
    };
    for (id, tip) in tabs.into_iter().zip(tips) {
        let at = scene.cx.debug_bounds(id).unwrap().center();
        scene.cx.simulate_mouse_move(at, None, Modifiers::default());
        scene.frame(850);
        assert!(scene.sees(tip), "{tip}");
    }
    let close = scene.cx.debug_bounds("window-close").unwrap();
    let red = |scene: &mut Scene| {
        scene.cx.update(|w, _| {
            let at = close.center().scale(w.scale_factor());
            w.painted_quads()
                .iter()
                .any(|q| q.bounds.contains(&at) && q.background == gpui::rgb(0xc42b1c).into())
        })
    };
    assert!(!red(&mut scene));
    scene
        .cx
        .simulate_mouse_move(close.center(), None, Modifiers::default());
    scene.frame(30);
    assert!(red(&mut scene));
    let other = scene.cx.debug_bounds("window-maximize").unwrap().center();
    scene
        .cx
        .simulate_mouse_move(other, None, Modifiers::default());
    scene.frame(850);
    assert!(!red(&mut scene));
    assert!(scene.sees("tip: Maximize"));
    assert_eq!(resize(&mut scene, 730., 36.), full);
}

#[gpui::test]
fn zoom_does_not_move_the_list_toggle_under_the_traffic_lights(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.cx.update(|_, cx| cx.set_reduce_motion(true));
    for zoom in [0.8, 1., 1.5] {
        scene
            .cx
            .update(|window, cx| window.set_content_zoom(zoom, cx));
        scene.cx.run_until_parked();
        for name in ["hide-list", "show-list"] {
            let x = f32::from(scene.cx.debug_bounds(name).unwrap().left());
            if cfg!(target_os = "macos") {
                assert!((x * zoom - 78.).abs() < 1., "{x} at {zoom}");
            }
            let point = scene
                .cx
                .debug_bounds(name)
                .unwrap()
                .center()
                .map(|p| p * zoom);
            scene.cx.simulate_click(point, Modifiers::default());
            scene.cx.run_until_parked();
        }
    }
    scene.cx.update(|window, _| window.toggle_fullscreen());
    scene.cx.run_until_parked();
    assert!(f32::from(scene.cx.debug_bounds("hide-list").unwrap().left()) < 12.);
}

#[gpui::test]
fn typing_and_clicking_a_visible_button_work_while_the_column_moves(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.cx.update(|_, cx| cx.set_reduce_motion(false));
    scene.write("a");
    scene.press("changes-tab");
    let splitter = scene.cx.debug_bounds("pull-panel").unwrap().left();
    assert!(scene.cx.debug_bounds("send").unwrap().center().x > splitter);
    scene.write("b");
    scene.frame(170);
    let button = scene.cx.debug_bounds("send").unwrap();
    assert!(button.center().x < splitter, "{button:?} vs {splitter:?}");
    scene.press("send");
    let sent = scene.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "ab");
}

#[gpui::test]
fn the_conversation_tracks_both_edges_but_never_lags_a_drag(cx: &mut TestAppContext) {
    let centre = |scene: &mut Scene| {
        let b = scene
            .cx
            .debug_bounds("field: lit")
            .or_else(|| scene.cx.debug_bounds("field: dim"))
            .unwrap();
        f32::from(b.center().x)
    };
    let near = |x: f32, y: f32| assert!((x - y).abs() <= 1., "{x} vs {y}");
    for still in [false, true] {
        let mut scene = Scene::three(cx);
        scene.cx.update(|_, cx| cx.set_reduce_motion(still));
        scene
            .cx
            .simulate_resize(gpui::size(gpui::px(1400.), gpui::px(900.)));
        scene.frame(200);
        scene.write("draft");
        let initial = centre(&mut scene);
        scene.press("files-tab");
        let files = initial - 150.;
        near(centre(&mut scene), if still { files } else { initial });
        scene.frame(190);
        near(centre(&mut scene), files);
        scene.press("changes-tab");
        let changes = initial - 280.;
        near(centre(&mut scene), if still { changes } else { files });
        scene.frame(80);
        let middle = centre(&mut scene);
        if !still {
            assert!(middle > changes && middle < files, "{middle}");
        }
        scene.frame(110);
        near(centre(&mut scene), changes);
        let from = scene.cx.debug_bounds("pull-panel").unwrap().center();
        let to = from + gpui::point(gpui::px(64.), gpui::px(0.));
        let (left, none) = (gpui::MouseButton::Left, Modifiers::default());
        scene.cx.simulate_mouse_down(from, left, none);
        for at in [from + (to - from) / 2., to, to] {
            scene.cx.simulate_mouse_move(at, left, none);
        }
        scene.cx.simulate_mouse_up(to, left, none);
        scene.cx.run_until_parked();
        let pulled = centre(&mut scene);
        near(pulled, changes + 32.);
        scene.frame(200);
        near(centre(&mut scene), pulled);
        scene.press("hide-list");
        near(
            centre(&mut scene),
            if still { pulled - 134. } else { pulled },
        );
        scene.frame(190);
        near(centre(&mut scene), pulled - 134.);
        scene.press("show-list");
        scene.frame(190);
        near(centre(&mut scene), pulled);
        assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
        assert_eq!(scene.field(), "draft");
    }
}

#[gpui::test]
fn the_two_edges_arrive_once_unless_motion_is_reduced(cx: &mut TestAppContext) {
    for still in [false, true] {
        let mut scene = Scene::three(cx);
        scene.cx.update(|_, cx| cx.set_reduce_motion(still));
        let x = |scene: &mut Scene, name| f32::from(scene.cx.debug_bounds(name).unwrap().left());
        let shown = x(&mut scene, "hide-list");
        scene.press("hide-list");
        assert!(scene.sees("show-list"));
        scene.pass(200);
        scene.cx.update(|window, _| window.refresh());
        scene.cx.run_until_parked();
        scene.press("show-list");
        let starts = x(&mut scene, "hide-list");
        assert_eq!(shown - starts, if still { 0. } else { 18. });
        scene.pass(200);
        scene.cx.update(|window, _| window.refresh());
        scene.cx.run_until_parked();
        assert_eq!(x(&mut scene, "hide-list"), shown);
        scene.keys("cmd-shift-g");
        let splitter = x(&mut scene, "pull-panel");
        let panel = x(&mut scene, "panel-content");
        scene.pass(200);
        scene.cx.update(|window, _| window.refresh());
        scene.cx.run_until_parked();
        assert_eq!(splitter, x(&mut scene, "pull-panel"));
        assert_eq!(
            panel - x(&mut scene, "panel-content"),
            if still { 0. } else { 18. }
        );
        scene.go(Page::Chat("b".into()));
        scene.pass(230);
        scene.hear(told("b", vec![text("b1", true)], Head::default()));
        assert_eq!(scene.sees("comes-in"), !still);
        scene.go(Page::New);
        scene.write("new");
        scene.keys("enter");
        assert_eq!(scene.sees("glides"), !still);
    }
}

#[gpui::test]
fn a_fade_a_panel_and_a_new_draft_take_130_190_and_340_ms(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.cx.update(|_, cx| cx.set_reduce_motion(false));
    scene.frame(240);
    // Sample one fifth into each transition. The final frames of an
    // ease-out are too close to the destination to tell the timings apart.
    let fifth = gpui::ease_out_quint()(0.2);
    let moved = |start: f32, middle: f32, end: f32, progress: f32| {
        assert!((end - start).abs() >= 10.);
        assert!(
            (middle - (start + (end - start) * progress)).abs() < 1.,
            "{start} {middle} {end}"
        );
    };
    scene.go(Page::Chat("b".into()));
    scene.pass(230);
    let question = Item {
        body: Body::User(Said {
            transition: None,
            text: "tea".into(),
            files: vec![],
            mid: false,
            reached: Reached::Taken,
            turn: Some("t".into()),
        }),
        ..text("u", true)
    };
    scene.hear(told("b", vec![question, text("b1", true)], Head::default()));
    assert!(scene.sees("comes-in"));
    scene.frame(26);
    let early = scene.cx.update(|w, _| w.painted_quads());
    scene.frame(104);
    let end = scene.cx.update(|w, _| w.painted_quads());
    assert!(
        early.iter().any(|a| end.iter().any(|b| {
            let Some((before, after)) = a.background.as_solid().zip(b.background.as_solid()) else {
                return false;
            };
            a.bounds == b.bounds && after.a > 0.1 && (before.a / after.a - fifth).abs() < 0.01
        })),
        "the user bubble should fade in over 130 ms"
    );
    scene.press("changes-tab");
    let panel = |s: &mut Scene| f32::from(s.cx.debug_bounds("panel-content").unwrap().left());
    let start = panel(&mut scene);
    scene.frame(38);
    let middle = panel(&mut scene);
    scene.frame(152);
    moved(start, middle, panel(&mut scene), 1. - 0.8f32.powi(3));
    scene.press("changes-tab");
    scene.frame(190);
    scene.go(Page::New);
    scene.write("new");
    scene.keys("enter");
    let field = |s: &mut Scene| f32::from(s.cx.debug_bounds("glides").unwrap().top());
    let start = field(&mut scene);
    scene.frame(68);
    let middle = field(&mut scene);
    scene.frame(272);
    moved(start, middle, field(&mut scene), fifth);
}

#[gpui::test]
fn closing_moves_the_next_row_without_waiting_for_the_engine(cx: &mut TestAppContext) {
    for still in [false, true] {
        let mut scene = Scene::three(cx);
        scene.cx.update(|w, cx| {
            cx.set_reduce_motion(still);
            w.refresh()
        });
        scene.cx.run_until_parked();
        let top = |s: &mut Scene, name| f32::from(s.cx.debug_bounds(name).unwrap().top());
        let a = top(&mut scene, "row-a");
        let b = top(&mut scene, "row-b");
        assert!(a < b);
        scene.keys("cmd-w");
        assert!(
            scene.asked().iter().any(
                |r| matches!(r, Request::CloseIf { chat,mode: CloseMode::Close,..} if chat=="a")
            )
        );
        assert!(!scene.sees("row-a"));
        assert_eq!(scene.sees("folding-out"), !still);
        assert_eq!(top(&mut scene, "row-b"), if still { a } else { b });
        if !still {
            let at = scene.cx.debug_bounds("folding-out").unwrap().center();
            scene.cx.simulate_click(at, Modifiers::default());
            scene.cx.run_until_parked();
            assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
            assert!(
                !scene
                    .asked()
                    .iter()
                    .any(|r| matches!(r, Request::Watch{chat,..} if chat=="a"))
            );
            scene.frame(45);
            let midway = top(&mut scene, "row-b");
            assert!(a < midway && midway < b, "{a} {midway} {b}");
        }
        scene.frame(200);
        assert_eq!(top(&mut scene, "row-b"), a);
        assert!(!scene.sees("folding-out"));
        scene.press("row-c");
        assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("c".into()));
    }
}

#[gpui::test]
fn project_fold_reverses_at_the_current_height_and_a_new_look_resets_it(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.cx.update(|_, cx| cx.set_reduce_motion(false));
    scene.press("look-of-list");
    scene.press("look-tree");
    scene.press("look-of-list");
    assert!(scene.sees("row-a"));
    scene.press("project-/w/shop");
    assert!(scene.sees("folding-out"));
    scene.frame(30);
    assert!(!scene.sees("row-a"));
    scene.press("project-/w/shop");
    assert!(!scene.sees("folding-out"));
    assert!(scene.sees("row-a"));
    scene.frame(200);
    assert!(scene.sees("row-c"));
    scene.press("project-/w/shop");
    assert!(scene.sees("folding-out"));
    scene.press("look-of-list");
    scene.press("look-dense");
    assert!(!scene.sees("folding-out"));
    assert!(scene.sees("row-c"));
}

#[gpui::test]
fn closing_from_a_menu_or_a_held_cross_belongs_to_the_opening_at_press(cx: &mut TestAppContext) {
    for menu in [true, false] {
        for (generation, opening) in [(7, 42), (7, 43), (8, 42)] {
            let mut scene = Scene::three(cx);
            let listed = |generation, opening, n| {
                Word::News(News::Rows {
                    rows: vec![Row {
                        opening,
                        ..row("b", 1, Status::Idle)
                    }],
                    gone: vec![],
                    revision: [generation, n],
                })
            };
            scene.hear(vec![listed(7, 42, 1)]);
            scene.hover("row-b");
            let cross = scene.cx.debug_bounds("close-b").unwrap().center();
            let left = gpui::MouseButton::Left;
            if menu {
                scene.press_right("row-b");
            } else {
                scene
                    .cx
                    .simulate_mouse_down(cross, left, Modifiers::default());
                scene.cx.run_until_parked();
            }
            scene.hear(vec![listed(generation, opening, 2)]);
            scene.asked();
            if menu {
                scene.keys("up enter");
            } else {
                scene
                    .cx
                    .simulate_mouse_up(cross, left, Modifiers::default());
                scene.cx.run_until_parked();
            }
            let same = (generation, opening) == (7, 42);
            let calls = scene.asked();
            assert_eq!(
                calls.iter().any(|r| r.closing() == Some("b")),
                same,
                "{menu} {generation} {opening} {calls:?}"
            );
            assert_eq!(scene.desk(|d| d.row("b").is_none()), same);
            assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
        }
    }
}

#[gpui::test]
fn a_second_close_applies_to_the_same_opening_after_a_working_warning(cx: &mut TestAppContext) {
    for status in [Status::Working, Status::Idle] {
        let mut scene = Scene::three(cx);
        let mut current = Row {
            opening: 1,
            turn: 8,
            ..row("a", 1, Status::Working)
        };
        scene.rows(vec![current.clone()], &[]);
        scene.keys("cmd-w");
        assert!(scene.asked().iter().all(|r| r.closing().is_none()));
        current.status = status;
        scene.rows(vec![current.clone()], &[]);
        scene.pass(260);
        scene.keys("cmd-w");
        let mode = if status == Status::Working {
            CloseMode::Stop(8)
        } else {
            CloseMode::Close
        };
        assert!(
            scene
                .asked()
                .contains(&current.close_request(0, None, mode))
        );
    }
}

#[gpui::test]
fn closing_after_a_working_warning_cannot_close_a_new_idle_opening(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.rows(
        vec![Row {
            opening: 1,
            turn: 8,
            ..row("a", 1, Status::Working)
        }],
        &[],
    );
    scene.keys("cmd-w");
    assert!(scene.asked().iter().all(|r| r.closing().is_none()));
    scene.rows(
        vec![Row {
            opening: 2,
            turn: 8,
            ..row("a", 1, Status::Idle)
        }],
        &[],
    );
    scene.pass(250);
    scene.keys("cmd-w");
    assert!(scene.asked().iter().all(|r| r.closing().is_none()));
    assert!(scene.desk(|d| d.row("a").is_some()));
    scene.pass(250);
    scene.keys("cmd-w");
    assert!(scene.asked().iter().any(|r| r.closing() == Some("a")));
}

#[gpui::test]
fn a_shortcut_during_a_restart_cannot_close_a_thread_later(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.adapter(true);
    scene.write("new words");
    scene.hear(vec![Word::Away("no connection".into())]);
    scene.asked();
    scene.keys("cmd-w");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert_eq!(scene.field(), "new words");
    assert!(scene.sees("notice: It didn't work"));
    assert_eq!(
        scene.control("It didn't work")["aria"]["description"],
        "The engine is restarting, try again"
    );
    scene.keys("f2");
    scene.write("new name");
    scene.keys("enter");
    assert!(scene.sees("rename"));
    scene.hear(vec![Word::Here]);
    scene.pass(50);
    assert!(!scene.sees("notice: It didn't work"));
    assert!(!scene.asked().iter().any(|r| matches!(
        r,
        Request::CloseIf { .. }
            | Request::Close { .. }
            | Request::StopAndClose { .. }
            | Request::Rename { .. }
    )));
    scene.keys("enter");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Rename { name, .. } if name=="new name"))
    );
}

#[gpui::test]
fn notices_keep_the_reason_until_clicked_or_expired_and_the_keys_work(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.adapter(true);
    let fail = |to, error| {
        Word::News(News::Reply {
            to,
            error: Some(error),
        })
    };
    scene.keys("cmd-w");
    scene.hear(vec![fail(scene.last.get(), Refusal::InUse)]);
    assert!(scene.sees("notice: Couldn't close it"));
    assert_eq!(
        scene.control("Couldn't close it")["aria"]["description"],
        "This conversation is open in another program. Close it there first"
    );
    scene.pass(2500);
    scene.hear(vec![fail(95, Refusal::Sent), fail(96, Refusal::Sent)]);
    assert_eq!(
        scene
            .tree()
            .iter()
            .filter(|n| n["aria"]["label"] == "It didn't work")
            .count(),
        1
    );
    scene.press("notice: Couldn't close it");
    assert!(!scene.sees("notice: Couldn't close it"));
    assert!(scene.sees("notice: It didn't work"));
    scene.keys("cmd-k");
    assert_eq!(over(&scene), Some("find"));
    scene.pass(3000);
    assert!(scene.sees("notice: It didn't work"));
    scene.pass(2100);
    assert!(!scene.sees("notice: It didn't work"));
    scene.keys("escape cmd-n");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
}

#[gpui::test]
fn pinned_and_detached_children_stand_alone_and_only_other_projects_are_named(
    cx: &mut TestAppContext,
) {
    let parent = row("a", 1, Status::Idle);
    let mut same = row("b", 2, Status::Idle);
    same.parent = Some("a".into());
    let mut other = row("c", 3, Status::Idle);
    other.parent = Some("a".into());
    other.folder = "/w/site".into();
    other.project = other.folder.clone();
    let mut scene = Scene::new(cx, None, vec![parent, same.clone(), other]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.frame(500);
    assert!(scene.sees("child-b-project-") && scene.sees("child-c-project-site"));
    scene.press("children-a");
    scene.frame(500);
    assert!(!scene.sees("row-b") && !scene.sees("row-c"));
    same.pinned = 2;
    scene.rows(vec![same], &[]);
    scene.frame(500);
    assert!(scene.sees("row-b") && !scene.sees("child-b-project-"));
    scene.press("row-b");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
    scene.rows(vec![], &["a"]);
    scene.frame(500);
    assert!(scene.sees("row-c") && !scene.sees("child-c-project-site"));
    scene.press("row-c");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("c".into()));
}

#[gpui::test]
fn a_failed_transfer_from_the_list_keeps_the_open_thread_and_its_draft(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.write("private draft");
    scene.press_right("row-b");
    scene.press("transfer-from-thread");
    scene.press("give-agents");
    assert!(scene.sees("to-codex") && scene.sees("to-claude"));
    scene.press("to-codex");
    scene.press("give-back");
    scene.press("assign-go");
    assert!(scene.asked().iter().any(|r| matches!(r, Request::Kit { caller: Some(source), command: talk::kit::Kit::Transfer{agent,..},..} if source=="b" && agent=="codex")));
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    scene.hear(vec![Word::News(News::Printed {
        result: Err("Cannot start shop".into()),
    })]);
    assert!(scene.sees("notice: Cannot start shop"));
    assert_eq!(scene.field(), "private draft");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert_eq!(scene.desk(|d| d.rows().len()), 3);
}

#[gpui::test]
fn losing_a_handoff_never_starts_another_on_reconnect(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.write("private draft");
    scene.press_right("row-b");
    scene.press("transfer-from-thread");
    scene.press("assign-go");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Kit { .. }))
    );
    scene.hear(vec![Word::Away("offline".into())]);
    assert!(scene.sees("notice: Connection lost. Check the thread list before trying again."));
    scene.press_right("row-b");
    scene.press("transfer-from-thread");
    scene.press("assign-go");
    assert!(scene.sees("assign-go"));
    scene.hear(vec![Word::Here]);
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Kit { .. }))
    );
    scene.press("assign-go");
    assert_eq!(
        scene
            .asked()
            .iter()
            .filter(|r| matches!(r, Request::Kit { .. }))
            .count(),
        1
    );
    assert_eq!(scene.field(), "private draft");
}

#[gpui::test]
fn settings_can_disable_continuing_a_chat_in_a_terminal(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let commands = record_launches(&mut scene);
    scene.rows(
        vec![Row {
            session: Some("shop".into()),
            ..row("a", 1, Status::Idle)
        }],
        &[],
    );
    scene.press("agent-terminal");
    assert!(
        matches!(commands.take().as_slice(), [desk::Launch::Agent(a)] if a.resume.is_some())
    );

    super::reading::option(&mut scene, "continue chat", "settings-terminal-resume");
    assert!(!scene.sees("agent-terminal"));
    let model = scene.shell.read_with(&scene.cx, |shell, _| shell.model.clone());
    scene.cx.update(|window, cx| {
        model.update(cx, |m, cx| {
            m.run(desk::menu::Do::ResumeTerminal("a".into()), window, cx)
        })
    });
    assert!(commands.take().is_empty());

    super::reading::option(&mut scene, "continue chat", "settings-terminal-resume");
    scene.press("agent-terminal");
    assert!(
        matches!(commands.take().as_slice(), [desk::Launch::Agent(a)] if a.resume.is_some())
    );
}
