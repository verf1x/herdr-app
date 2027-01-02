use super::*;
use desk::{Console, TerminalAgent};

fn change(scene: &mut Scene, f: impl FnOnce(&mut Model, &mut gpui::Context<Model>)) {
    let m = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene.cx.update(|_, cx| m.update(cx, f));
    scene.cx.run_until_parked();
}
fn agent(pid: u32, status: Status) -> TerminalAgent {
    TerminalAgent {
        probe: TerminalProbe {
            key: "one".into(),
            agent: "codex".into(),
            pids: vec![pid],
            folder: "/w/shop".into(),
            ..Default::default()
        },
        title: "cart".into(),
        status,
        changed: 100,
        ..Default::default()
    }
}
fn identify(scene: &mut Scene, agent: TerminalAgent) -> u64 {
    change(scene, |m, cx| m.console_agent("one", Some(agent), cx));
    scene
        .asked()
        .iter()
        .find_map(|r| match r {
            Request::TerminalSessions { generation, .. } => Some(*generation),
            _ => None,
        })
        .unwrap()
}
fn reply(scene: &mut Scene, generation: u64, session: &str) {
    let past = Past {
        agent: "codex".into(),
        session: session.into(),
        folder: "/w/shop".into(),
        project: "/w/shop".into(),
        title: "the cart".into(),
        ..Default::default()
    };
    scene.hear(vec![Word::News(News::TerminalSessions {
        generation,
        sessions: vec![("one".into(), past)],
    })]);
    scene.frame(240);
}

#[gpui::test]
fn a_project_starts_its_own_shell_or_any_installed_agent_and_keeps_the_draft(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::three(cx);
    let launches = super::pages::record_launches(&mut scene);
    let site = "/w/site";
    scene.hear(vec![
        Word::News(News::Agent(AgentRow {
            installed: false,
            ..super::agent("away")
        })),
        Word::News(News::Projects(Projects {
            pinned: vec![site.into()],
            ..Projects::default()
        })),
    ]);
    scene.write("draft");
    scene.press("look-of-list");
    scene.press("look-tree");
    scene.keys("escape");
    scene.frame(240);
    scene.adapter(true);
    scene.press_right("project-/w/site");
    scene.control("claude in a new terminal");
    scene.control("codex in a new terminal");
    assert!(
        !scene
            .tree()
            .iter()
            .any(|n| n["aria"]["label"] == "away in a new terminal")
    );
    scene.press("line-1");
    assert_eq!(
        launches.borrow().as_slice(),
        [desk::Launch::In(site.into())]
    );
    for (n, agent) in [("line-3", "claude"), ("line-4", "codex")] {
        scene.press_right("project-/w/site");
        scene.press(n);
        assert!(
            matches!(launches.borrow().last(), Some(desk::Launch::Agent(a))
            if a.folder == site && a.agent == agent && a.resume.is_none() && a.tree.is_none())
        );
    }
    scene.press_right("project-/w/site");
    scene.press("line-7");
    assert_eq!(
        scene
            .cx
            .read_from_clipboard()
            .and_then(|i| i.text())
            .as_deref(),
        Some(site)
    );
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert_eq!(scene.field(), "draft");
    // The installation changed while the menu was open.
    scene.press_right("project-/w/site");
    scene.hear(vec![Word::News(News::Agent(AgentRow {
        installed: false,
        ..super::agent("codex")
    }))]);
    scene.press("line-4");
    assert_eq!(launches.borrow().len(), 3);
    let at = scene.cx.debug_bounds("project-/w/site").unwrap().center();
    scene.cx.simulate_mouse_move(at, None, Modifiers::default());
    scene.press("new-in-/w/site");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), site);
    scene.frame(240);
    scene.cx.simulate_mouse_move(at, None, Modifiers::default());
    scene.press("pin-/w/site");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Project { path, turn: Turn::Unpin } if path == site))
    );
}

#[gpui::test]
fn a_quiet_terminal_is_still_on_the_active_list_when_its_project_is_folded(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::with(cx, Head::default());
    scene.write("draft");
    scene.press("look-of-list");
    scene.press("look-desk");
    scene.keys("escape");
    change(&mut scene, |m, cx| {
        m.attach_console(
            Console::new("one".into(), "/w/shop".into(), 10),
            Some("a".into()),
            false,
            cx,
        )
    });
    scene.frame(240);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert!(scene.sees("console-row"));
    scene.press("console-row");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Terminal("one".into()));
    scene.press("project-/w/shop");
    scene.frame(240);
    scene.press("row-a");
    assert_eq!(scene.field(), "draft");
}

#[gpui::test]
fn a_project_seen_only_in_a_terminal_has_its_own_letters(cx: &mut TestAppContext) {
    let mut scene = Scene::new(
        cx,
        None,
        vec![Row {
            folder: "/w/show".into(),
            project: "/w/show".into(),
            ..row("a", 9, Status::Idle)
        }],
    );
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    assert!(scene.sees("badge-SH"));
    change(&mut scene, |m, cx| {
        m.attach_console(
            Console::new("one".into(), "/w/shop".into(), 10),
            Some("a".into()),
            false,
            cx,
        )
    });
    let ticket = identify(&mut scene, agent(11, Status::Working));
    reply(&mut scene, ticket, "shop-session");
    assert!(scene.sees("badge-SP") && scene.sees("badge-SW"));
    scene.press("console-row");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Terminal("one".into()));
    scene.press("search");
    scene.write("cart");
    scene.pass(220);
    scene.hear(found("cart", vec![], false));
    scene.press("found-0");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Terminal("one".into()));
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Open { .. }))
    );
    change(&mut scene, |m, cx| m.console_ended("one", cx));
    scene.frame(240);
    assert!(scene.sees("badge-SH") && !scene.sees("badge-SP"));
}

#[gpui::test]
fn the_terminal_owns_the_agent_row_until_it_exits(cx: &mut TestAppContext) {
    let own = Row {
        agent: "codex".into(),
        session: Some("shop-session".into()),
        unread: true,
        ..row("a", 12, Status::Idle)
    };
    let mut scene = Scene::new(cx, None, vec![own, row("b", 15, Status::Idle)]);
    scene.go(Page::Chat("b".into()));
    scene.tell("b", Head::default());
    change(&mut scene, |m, cx| {
        m.attach_console(
            Console::new("one".into(), "/w/shop".into(), 90),
            Some("b".into()),
            false,
            cx,
        )
    });
    let ticket = identify(&mut scene, agent(11, Status::Blocked));
    reply(&mut scene, ticket, "shop-session");
    assert_eq!(scene.desk(|d| d.order().len()), 2);
    assert!(!scene.sees("row-a"));
    assert!(scene.sees("console-row") && scene.sees("console-mark-Asks"));
    scene.keys(if cfg!(target_os = "macos") {
        "cmd-shift-u"
    } else {
        "ctrl-shift-a"
    });
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Terminal("one".into()));
    scene.press("row-b");
    scene.frame(220);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
    let label = |s: &Scene| s.desk(|d| d.console_title(d.console().unwrap()));
    change(&mut scene, |m, cx| {
        m.console_agent("one", Some(agent(11, Status::Working)), cx)
    });
    scene.frame(220);
    assert!(scene.sees("console-mark-Works"));
    assert!(!scene.sees("console-mark-Done"));
    change(&mut scene, |m, cx| {
        let finished = TerminalAgent {
            changed: 101,
            ..agent(11, Status::Idle)
        };
        m.console_agent("one", Some(finished), cx)
    });
    scene.frame(220);
    assert!(scene.sees("console-mark-Done"));
    scene.press("console-row");
    scene.frame(220);
    assert_eq!(label(&scene), "thread a");
    assert_eq!(scene.desk(|d| d.console().unwrap().opened), 12);
    assert!(!scene.sees("console-mark-Done"));
    assert!(
        scene
            .asked()
            .iter()
            .all(|r| !matches!(r, Request::Watch { .. } | Request::Open { .. }))
    );
    change(&mut scene, |m, _| m.desk.kept.list_hidden = true);
    assert_eq!(scene.desk(|d| d.order().len()), 2);
    change(&mut scene, |m, cx| {
        m.desk.kept.list_hidden = false;
        m.console_ended("one", cx)
    });
    scene.frame(240);
    assert!(scene.sees("row-a") && !scene.sees("console-row"));
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
    assert!(scene.desk(|d| d.kept.closed.is_empty()));
}

#[gpui::test]
fn late_matches_do_not_replace_a_new_agent_and_undo_reads_the_right_session(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::with(cx, Head::default());
    change(&mut scene, |m, cx| {
        m.attach_console(
            Console::new("one".into(), "/w/shop".into(), 10),
            Some("a".into()),
            true,
            cx,
        )
    });
    let old = identify(&mut scene, agent(1, Status::Working));
    let live = identify(&mut scene, agent(2, Status::Idle));
    reply(&mut scene, live, "new-session");
    reply(&mut scene, old, "old-session");
    assert_eq!(
        scene
            .desk(|d| d.console().unwrap().session.clone())
            .as_deref(),
        Some("new-session")
    );
    assert_eq!(
        scene.desk(|d| d.console_title(d.console().unwrap())),
        "the cart"
    );
    let at = scene.cx.debug_bounds("console-row").unwrap().center();
    scene.cx.simulate_mouse_move(at, None, Modifiers::default());
    scene.cx.run_until_parked();
    scene.press("close-console");
    change(&mut scene, |m, cx| m.console_ended("one", cx));
    reply(&mut scene, live, "not-here");
    assert_eq!(scene.desk(|d| d.kept.past_terminals.len()), 1);
    scene.asked();
    scene.keys("cmd-shift-t");
    let requests = scene.asked();
    assert!(requests.iter().any(|r|matches!(r,Request::Open{agent,session,folder,..} if agent=="codex" && session=="new-session" && folder=="/w/shop")));
    assert!(scene.desk(|d| d.kept.past_terminals.is_empty()));
}

#[gpui::test]
fn the_search_can_pin_and_rename_a_session_without_opening_it(cx: &mut TestAppContext) {
    use talk::wire::Bookmark;
    let mut scene = Scene::with(cx, Head::default());
    let saved = past("session-shop", "Cart", None);
    let menu = |s: &mut Scene| {
        s.keys("cmd-k");
        s.write("cart");
        s.hear(found("cart", vec![saved.clone()], false));
        s.press_right("found-0");
        s.asked();
    };
    menu(&mut scene);
    scene.press("line-0");
    assert_eq!(
        scene.asked(),
        [Request::Remember {
            past: Box::new(saved.clone()),
            change: Bookmark::Pin
        }]
    );
    menu(&mut scene);
    scene.press("line-1");
    assert!(scene.sees("rename"));
    scene.write("Basket");
    scene.keys("enter");
    assert_eq!(
        scene.asked(),
        [Request::Remember {
            past: Box::new(saved.clone()),
            change: Bookmark::Name("Basket".into())
        }]
    );
    scene.hear(vec![Word::News(News::Reply {
        to: scene.last.get(),
        error: Some(talk::wire::Refusal::Unknown),
    })]);
    assert!(scene.sees("rename") && scene.model(|m| m.notice().is_some()));
    scene.keys("enter");
    assert!(
        matches!(scene.asked().as_slice(),[Request::Remember{change:Bookmark::Name(name),..}] if name=="Basket")
    );
    scene.hear(vec![Word::News(News::Reply {
        to: scene.last.get(),
        error: None,
    })]);
    assert!(!scene.sees("rename"));
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
}

#[gpui::test]
fn the_menu_applies_only_to_the_idle_session_it_was_opened_for(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let _launches = super::pages::record_launches(&mut scene);
    let returned = Rc::new(RefCell::new(Vec::new()));
    let record = returned.clone();
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene.cx.update(|_, cx| {
        cx.subscribe(&model, move |_, event: &desk::Happened, _| {
            if let desk::Happened::ReturnConsole(choice) = event {
                record.borrow_mut().push(choice.clone())
            }
        })
        .detach()
    });
    change(&mut scene, |m, cx| {
        m.attach_console(
            Console::new("one".into(), "/w/shop".into(), 123),
            None,
            true,
            cx,
        )
    });
    let generation = identify(&mut scene, agent(23, Status::Idle));
    reply(&mut scene, generation, "shop-session");
    assert!(scene.sees("return-chat"));
    scene.press_right("console-row");
    change(&mut scene, |m, cx| {
        m.console_agent("one", Some(agent(23, Status::Working)), cx)
    });
    scene.press("line-2");
    assert!(returned.borrow().is_empty());
    assert!(!scene.sees("return-chat"));
    change(&mut scene, |m, cx| {
        m.console_agent("one", Some(agent(23, Status::Idle)), cx)
    });
    scene.press_right("console-row");
    scene.press("line-0");
    assert!(scene.asked().iter().any(|r|matches!(r,Request::Remember{past,change:talk::wire::Bookmark::Pin} if past.session=="shop-session")));
    scene.press_right("console-row");
    scene.press("line-1");
    assert!(scene.sees("rename"));
    scene.write("Gift cart");
    scene.keys("enter");
    assert!(scene.asked().iter().any(|r|matches!(r,Request::Remember{past,change:talk::wire::Bookmark::Name(name)} if past.session=="shop-session" && name=="Gift cart")));
    scene.hear(vec![Word::News(News::Reply {
        to: scene.last.get(),
        error: None,
    })]);
    scene.press("return-chat");
    let choice = returned.take().pop().unwrap();
    change(&mut scene, |m, cx| {
        let open = m.take_return(&choice).unwrap();
        m.console_ended("one", cx);
        open(m, cx);
    });
    assert!(scene.asked().iter().any(
        |r| matches!(r,Request::Open{agent,session,terminal_opened:Some(123),..} if agent=="codex"&&session=="shop-session")
    ));
    assert_eq!(scene.desk(|d| d.open().unwrap().opened), 123);
    assert!(scene.desk(|d| d.kept.closed.is_empty()));
}

#[gpui::test]
fn a_new_child_or_unread_thread_cannot_be_marked_unread(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let menu = |s: &mut Scene| {
        s.press_right("row-a");
        let n = s.model(|m| m.menu.as_ref().unwrap().lines.all.len());
        s.keys("escape");
        n
    };
    let no_session = menu(&mut scene);
    let item = Row {
        session: Some("cart".into()),
        ..row("a", 1, Status::Idle)
    };
    scene.rows(vec![item.clone()], &[]);
    let idle = menu(&mut scene);
    // Pin, mark, copy session ID.
    assert_eq!(no_session + 3, idle);
    scene.go(Page::Chat("b".into()));
    scene.rows(
        vec![Row {
            unread: true,
            ..item.clone()
        }],
        &[],
    );
    assert_eq!(menu(&mut scene) + 1, idle);
    scene.rows(
        vec![Row {
            parent: Some("b".into()),
            ..item
        }],
        &[],
    );
    scene.frame(200);
    if !scene.sees("row-a") {
        scene.press("children-b");
        scene.frame(200);
    }
    // A child also moves with its parent instead of being sorted separately.
    scene.press_right("row-a");
    assert!(!scene.sees("arrange-thread"));
    scene.keys("escape");
    assert_eq!(menu(&mut scene) + 2, idle);
}

#[gpui::test]
fn a_remote_project_never_becomes_a_local_checkout(cx: &mut TestAppContext) {
    use desk::Launch;
    // The local entry needs an absolute host path. The remote still speaks Unix.
    let dir = tempfile::tempdir().unwrap();
    let mut chat = row("a", 1, Status::Idle);
    chat.folder = client::place::wire(dir.path());
    chat.project = chat.folder.clone();
    let mut scene = Scene::new(cx, None, vec![chat]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.asked.take();
    let launches = super::pages::record_launches(&mut scene);
    let local = scene.desk(|d| d.kept.folder.clone());
    scene.frame(240);
    scene.press("terminal-folders");
    change(&mut scene, |m, cx| {
        m.connected_machines(vec!["shop".into()], cx)
    });
    scene.press("line-1");
    assert_eq!(
        launches.take(),
        [Launch::Remote {
            machine: "shop".into(),
            folder: None
        }]
    );
    scene.asked();
    change(&mut scene, |m, cx| {
        let shape = &mut m.desk.kept.list.shape;
        *shape = desk::ready()[1].of(*shape);
        m.attach_console(
            Console::remote("shop/t1".into(), "/w/shop".into(), 34).unwrap(),
            None,
            true,
            cx,
        );
        m.console_activity("shop/t1", None, Some(std::path::Path::new("/w/site")), cx);
        m.console_agent("shop/t1", Some(agent(3, Status::Working)), cx);
        assert_eq!(m.on_screen(), serde_json::json!({"away":true}));
        assert_eq!(m.remote_machine(), Some("shop"));
        assert_eq!(m.panel_project(), "hc://shop");
        assert_eq!(m.root(), None);
        assert!(m.desk.projects().iter().all(|p| p.path != "hc://shop"));
    });
    scene.frame(240);
    assert!(scene.sees("project-hc://shop"));
    assert!(!scene.sees("checkout-hc://shop-hc://shop"));
    let at = scene.cx.debug_bounds("project-hc://shop").unwrap().center();
    scene
        .cx
        .simulate_mouse_down(at, gpui::MouseButton::Right, Default::default());
    scene
        .cx
        .simulate_mouse_up(at, gpui::MouseButton::Right, Default::default());
    scene.cx.run_until_parked();
    assert!(scene.model(|m| m.menu.is_none()));
    scene.press("project-hc://shop");
    scene.frame(240);
    scene.press("project-hc://shop");
    scene.frame(240);
    scene.press("files-tab");
    assert!(scene.sees("remote-files"));
    scene.press("changes-tab");
    assert!(scene.sees("remote-changes"));
    scene.press("changes-tab");
    assert!(
        scene
            .asked()
            .iter()
            .all(|r| !matches!(r, Request::TerminalSessions { .. } | Request::Watch { .. }))
    );
    for button in [true, false] {
        if button {
            scene.press("terminal-folders");
            scene.press("line-0");
        } else {
            scene.keys("cmd-t");
        }
        assert_eq!(
            launches.take(),
            [Launch::Remote {
                machine: "shop".into(),
                folder: Some("/w/site".into())
            }]
        );
    }
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), local);
    scene.go(Page::New);
    scene.press("files-tab");
    assert!(scene.sees("files") && !scene.sees("remote-files"));
    scene.keys("cmd-t");
    assert_eq!(launches.take(), [Launch::In(local.into())]);
}

#[gpui::test]
fn the_unread_command_names_a_turn_and_respects_a_lower_mark_from_a_phone(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let _launches = super::pages::record_launches(&mut scene);
    let lowers = Rc::new(RefCell::new(Vec::new()));
    let record = lowers.clone();
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene.cx.update(|_, cx| {
        cx.subscribe(&model, move |_, event: &desk::Happened, _| {
            if let desk::Happened::UnreadConsole(target, turn) = event {
                record.borrow_mut().push((target.session.clone(), *turn));
            }
        })
        .detach()
    });
    let report = |turn, seen| TerminalAgent {
        turn: Some(turn),
        seen: Some(seen),
        unread: turn > seen,
        ..agent(2, Status::Idle)
    };
    change(&mut scene, |m, cx| {
        m.attach_console(
            Console::new("one".into(), "/w/shop".into(), 124),
            None,
            true,
            cx,
        )
    });
    let live = identify(&mut scene, report(1, 1));
    reply(&mut scene, live, "shop-session");
    assert_eq!(
        scene.model(|m| m.console_in_front().map(str::to_owned)),
        Some("one".into())
    );
    scene.press_right("console-row");
    change(&mut scene, |m, cx| {
        m.console_agent("one", Some(report(2, 2)), cx)
    });
    scene.press("line-3");
    assert!(lowers.borrow().is_empty());
    scene.press_right("console-row");
    scene.press("line-3");
    assert_eq!(lowers.take(), [("shop-session".into(), 2)]);
    change(&mut scene, |m, cx| {
        m.console_agent("one", Some(report(2, 1)), cx)
    });
    scene.frame(220);
    assert!(scene.sees("console-mark-Done"));
    assert!(scene.model(|m| m.unread_target("one").is_none()));
    change(&mut scene, |m, cx| {
        m.in_front(false, cx);
        assert!(m.console_in_front().is_none());
        m.in_front(true, cx);
        m.console_agent("one", Some(report(2, 2)), cx);
    });
    scene.frame(220);
    assert!(!scene.sees("console-mark-Done"));
    change(&mut scene, |m, cx| {
        m.console_agent("one", Some(report(0, 0)), cx)
    });
    assert!(scene.model(|m| m.unread_target("one").is_none()));
}

#[gpui::test]
fn the_files_and_changes_follow_the_active_pane_but_not_a_background_terminal(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let at = |name: &str| client::place::wire(&path(name));
    for folder in ["shop", "site", "other"] {
        let root = path(folder);
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(
            root.join(".git/HEAD"),
            format!("ref: refs/heads/{folder}\n"),
        )
        .unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
    }
    std::fs::write(path("site/orders"), "two").unwrap();
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    change(&mut scene, |m, cx| {
        m.attach_console(Console::new("one".into(), at("shop"), 10), None, true, cx);
        m.attach_console(Console::new("two".into(), at("other"), 11), None, false, cx);
    });
    change(&mut scene, |m, cx| {
        assert_eq!(m.root(), Some(at("shop")));
        m.show_panel(desk::Tab::Files, cx);
    });
    assert!(scene.sees("leaf-0") && !scene.sees("leaf-1"));
    scene.asked();
    change(&mut scene, |m, cx| {
        m.console_activity("one", None, Some(&path("site/src")), cx);
    });
    let requests = scene.asked();
    assert!(
        requests
            .iter()
            .any(|r| matches!(r,Request::Follow { folder: Some(f) } if f==&at("site"))),
        "{requests:?}"
    );
    assert!(scene.sees("leaf-1"));
    let console = scene.desk(|d| d.console().unwrap().clone());
    assert_eq!(console.checkout, at("site"));
    assert_eq!(console.folder, at("shop"));
    assert_eq!(console.project, at("shop"));
    assert_eq!(console.branch.as_deref(), Some("site"));
    change(&mut scene, |m, cx| m.show_panel(desk::Tab::Changes, cx));
    scene.asked();
    change(&mut scene, |m, cx| {
        m.console_activity("two", None, Some(&path("shop")), cx);
    });
    assert!(
        scene
            .asked()
            .iter()
            .all(|r| !matches!(r, Request::Follow { .. }))
    );
    change(&mut scene, |m, cx| {
        m.console_activity("one", None, Some(&path("other/src")), cx);
        m.console_activity("one", None, Some(&path("shop/src")), cx);
    });
    let requests = scene.asked();
    assert!(
        requests
            .iter()
            .any(|r| matches!(r, Request::Follow{folder:Some(f)} if f==&at("shop")))
    );
    assert!(
        requests
            .iter()
            .all(|r| !matches!(r, Request::Follow{folder:Some(f)} if f==&at("other")))
    );
    change(&mut scene, |m, cx| {
        m.console_agent("one", Some(agent(15, Status::Idle)), cx);
        m.console_activity("one", None, Some(&path("site")), cx);
    });
    change(&mut scene, |m, cx| m.console_agent("one", None, cx));
    change(&mut scene, |m, _| assert_eq!(m.root(), Some(at("site"))));
}

#[gpui::test]
fn search_opens_a_plain_terminal_by_its_name(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    change(&mut scene, |model, cx| {
        model.attach_console(
            Console::new("shell-id".into(), "/w/acceptance-folder".into(), 10),
            None,
            false,
            cx,
        );
        model
            .desk
            .kept
            .console_names
            .insert("shell-id".into(), "build watcher".into());
    });
    scene.press("search");
    scene.write("build watcher");
    scene.frame(240);
    scene.press("found-0");
    assert_eq!(
        scene.desk(|desk| desk.page.clone()),
        Page::Terminal("shell-id".into())
    );
}

#[gpui::test]
fn search_lists_a_named_agent_terminal_once_and_reveals_its_project(cx: &mut TestAppContext) {
    let own = Row {
        agent: "codex".into(),
        session: Some("shop-session".into()),
        ..row("a", 12, Status::Idle)
    };
    let mut scene = Scene::new(cx, None, vec![own]);
    change(&mut scene, |model, cx| {
        model.attach_console(
            Console::new("one".into(), "/w/shop".into(), 90),
            None,
            false,
            cx,
        );
        model
            .desk
            .kept
            .console_names
            .insert("one".into(), "build watcher".into());
        model.desk.kept.list.shape.one = true;
        model.desk.kept.list.one = Some("/w/other".into());
    });
    let ticket = identify(&mut scene, agent(11, Status::Idle));
    reply(&mut scene, ticket, "shop-session");

    scene.press("search");
    scene.write("build watcher");
    scene.pass(220);
    scene.hear(found(
        "build watcher",
        vec![Past {
            agent: "codex".into(),
            session: "shop-session".into(),
            folder: "/w/shop".into(),
            project: "/w/shop".into(),
            title: "build watcher".into(),
            ..Past::default()
        }],
        false,
    ));
    assert!(scene.sees("found-0"));
    assert!(!scene.sees("found-1"));
    scene.press("found-0");
    assert_eq!(
        scene.desk(|desk| desk.page.clone()),
        Page::Terminal("one".into())
    );
    assert_eq!(
        scene.desk(|desk| desk.kept.list.one.clone()).as_deref(),
        Some("/w/shop")
    );
}

// Local menu actions require absolute paths, including a drive on Windows.
const SPLIT_SITE: &str = if cfg!(windows) { "C:/w/site" } else { "/w/site" };

fn split_search_fixture(
    scene: &mut Scene,
) -> (Rc<std::cell::Cell<bool>>, Rc<RefCell<Vec<&'static str>>>) {
    change(scene, |model, cx| {
        model.attach_console(
            Console::new("shell-id".into(), "/w/shop".into(), 10),
            None,
            false,
            cx,
        );
    });
    let present = Rc::new(std::cell::Cell::new(true));
    let selected = Rc::new(RefCell::new(Vec::new()));
    scene.cx.update(|_, cx| {
        let first = cx.new(|_| gpui::Empty);
        let second = cx.new(|_| gpui::Empty);
        let present = present.clone();
        let selected = selected.clone();
        scene.shell.update(cx, |shell, _| {
            shell.split_search = Some(Box::new(move |_| {
                let pane = |view, name, folder: &str| {
                    let selected = selected.clone();
                    desk::SplitPane {
                        page: "shell-id".into(),
                        view,
                        title: format!("watcher {name}"),
                        folder: folder.into(),
                        select: Box::new(move |_| selected.borrow_mut().push(name)),
                    }
                };
                let mut panes = Vec::new();
                if present.get() {
                    panes.push(pane(first.entity_id(), "first", "/w/shop"));
                }
                panes.push(pane(second.entity_id(), "second", SPLIT_SITE));
                panes
            }));
        });
    });
    (present, selected)
}

#[gpui::test]
fn enter_does_not_replace_a_disappeared_default_split(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let (present, selected) = split_search_fixture(&mut scene);
    scene.press("search");
    scene.write("watcher");
    scene.frame(240);
    assert!(scene.sees("found-0") && scene.sees("found-1"));

    // The first pane disappears between the last paint and Enter.
    present.set(false);
    scene.keys("enter");
    assert!(selected.borrow().is_empty());
    assert_eq!(scene.desk(|desk| desk.page.clone()), Page::Chat("a".into()));

    scene.frame(240);
    scene.keys("enter");
    assert_eq!(selected.take(), ["second"]);
    assert_eq!(
        scene.desk(|desk| desk.page.clone()),
        Page::Terminal("shell-id".into())
    );
}

#[gpui::test]
fn both_split_search_results_follow_the_shared_console_status(cx: &mut TestAppContext) {
    use feed::lang::book as tr;

    let mut scene = Scene::with(cx, Head::default());
    split_search_fixture(&mut scene);
    scene.adapter(true);
    scene.press("search");
    scene.write("watcher");
    scene.frame(240);
    assert!(scene.sees("found-0") && scene.sees("found-1") && !scene.sees("found-2"));

    let check = |scene: &mut Scene, expected: &[&str]| {
        scene.frame(30);
        let data = scene.cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.debug_a11y_tree_json().expect("activated tree")
        });
        let tree: serde_json::Value = serde_json::from_str(&data).unwrap();
        let nodes = tree["nodes"].as_object().unwrap();
        let status_labels = [tr::WORKING.get(), tr::NEEDS_YOU.get(), tr::DONE.get()];
        for title in ["watcher first", "watcher second"] {
            let result = nodes
                .values()
                .find(|node| node["aria"]["role"] == "ListItem" && node["aria"]["label"] == title)
                .unwrap_or_else(|| panic!("missing result {title}"));
            let statuses: Vec<&str> = result["children"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|child| nodes.get(child.as_str()?))
                .filter(|node| node["aria"]["role"] == "Image")
                .filter_map(|node| node["aria"]["label"].as_str())
                .filter(|label| status_labels.contains(label))
                .collect();
            assert_eq!(statuses, expected, "{title}");
        }
    };

    for (status, expected) in [
        (Status::Working, tr::WORKING),
        (Status::Blocked, tr::NEEDS_YOU),
        (Status::Idle, tr::DONE),
    ] {
        change(&mut scene, |model, cx| {
            let agent = TerminalAgent { unread: status == Status::Idle, ..agent(11, status) };
            model.console_agent("shell-id", Some(agent), cx);
        });
        check(&mut scene, &[expected.get()]);
    }
    change(&mut scene, |model, cx| model.console_agent("shell-id", None, cx));
    check(&mut scene, &[]);
}

#[gpui::test]
fn a_split_search_result_keeps_its_terminal_menu(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let (_, selected) = split_search_fixture(&mut scene);
    scene.press("search");
    scene.write("watcher first");
    scene.frame(240);
    scene.press_right("found-0");
    scene.press("line-0");
    assert!(scene.sees("rename-field"));
    assert!(selected.borrow().is_empty());
}

#[gpui::test]
fn a_split_search_menu_uses_the_selected_panes_folder_for_path_actions(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    split_search_fixture(&mut scene);
    scene.press("search");
    scene.write("watcher site");
    scene.frame(240);
    scene.press_right("found-0");
    // This fixture has only rename, terminal-in-folder and copy-path actions.
    scene.press("line-2");
    assert_eq!(
        scene.cx.read_from_clipboard().and_then(|item| item.text()).as_deref(),
        Some(SPLIT_SITE)
    );
}
