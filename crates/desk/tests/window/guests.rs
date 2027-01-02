use super::*;
use desk::Tab;
use serde_json::{Value, json};

fn request(scene: &mut Scene, last: &mut u64, msg: Value) {
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene
        .cx
        .update(|_, cx| model.update(cx, |m, cx| m.from_guest(msg, last, cx)));
    scene.cx.run_until_parked();
}

#[test]
fn another_start_keeps_installed_tabs_once_with_their_own_settings() {
    let root = tempfile::tempdir().unwrap();
    desk::prepare_profile(root.path(), None).unwrap();
    let layout = root.path().join("layouts/kit.json");
    let mut profile: Value = serde_json::from_slice(&std::fs::read(&layout).unwrap()).unwrap();
    let panel = json!({"id":"orders","type":"block","content":{"mod":"orders","props":{
        "limit": 10, "tab":{"title":"Orders","icon":"mods/orders/book.svg","width":625}
    }}});
    profile["children"][0]["children"] = json!([
        panel, panel,
        {"id":"unknown","type":"block","content":{"mod":"orphan"}},
        {"id":"other","type":"block","content":{"mod":"../other","props":{"tab":{}}}}
    ]);
    std::fs::write(&layout, serde_json::to_vec(&profile).unwrap()).unwrap();
    desk::prepare_profile(root.path(), None).unwrap();
    let again: Value = serde_json::from_slice(&std::fs::read(&layout).unwrap()).unwrap();
    let tabs = desk::guests(&again);
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].label(), "Orders");
    assert_eq!(tabs[0].icon.as_deref(), Some("mods/orders/book.svg"));
    assert_eq!(tabs[0].width, 625.);
    assert_eq!(tabs[0].props["limit"], 10);
    assert_eq!(again, profile);
}

#[gpui::test]
fn replacing_a_menu_with_a_dialog_restores_the_original_keyboard(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.write("draft");
    scene.press("model");
    assert!(scene.model(|m| m.menu.is_some()));
    scene.keys("cmd-k");
    assert_eq!(over(&scene), Some("find"));
    assert!(scene.model(|m| m.menu.is_none()));
    request(
        &mut scene,
        &mut 0,
        json!({"at":feed::now(),"what":"agent","row":{"ask":1}}),
    );
    assert!(scene.model(|m| m.menu.is_some()));
    assert_eq!(over(&scene), None);
    scene.keys("escape");
    scene.write("1");
    assert_eq!(scene.field(), "draft1");
    scene.press("access");
    scene.cx.simulate_click(
        gpui::point(gpui::px(4.), gpui::px(360.)),
        Modifiers::default(),
    );
    scene.cx.run_until_parked();
    assert!(scene.model(|m| m.menu.is_none() && m.over.is_none()));
    scene.write("2");
    assert_eq!(scene.field(), "draft12");
    scene.press("model");
    scene.keys("cmd-k");
    scene.keys("cmd-w");
    assert!(scene.model(|m| m.menu.is_none() && m.over.is_none()));
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
}

#[gpui::test]
fn delayed_panel_requests_cannot_change_a_newer_draft_or_open_an_old_file(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let mut last = 0;
    let now = feed::now();
    scene.write("newer");
    request(
        &mut scene,
        &mut last,
        json!({"at":now - 6_000, "what":"file", "row":{"path":"src/cart.rs"}}),
    );
    assert_eq!(scene.desk(|d| d.kept.panel.tab), None);
    let add = |at| json!({"at":at,"what":"words","row":{"text":"add"}});
    for stamp in [now - 3_100, u64::MAX] {
        request(&mut scene, &mut last, add(stamp));
    }
    assert_eq!(last, now - 3_100);
    assert_eq!(scene.field(), "newer");
    for stamp in [now, now - 1, now] {
        request(&mut scene, &mut last, add(stamp));
    }
    assert_eq!(
        scene.field(),
        "newer

add"
    );
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn a_guest_can_prepare_words_but_never_send_them(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let mut last = 0;
    let now = feed::now();
    let here = scene.model(Model::on_screen);
    assert_eq!(
        here,
        json!({"chat":true,"agent":"claude","cwd":"/w/shop","pane":null})
    );
    assert_eq!(here["cwd"], "/w/shop");
    scene.write("old");
    let add = json!({"at":now,"what":"words","row":{"text":"then"}});
    request(&mut scene, &mut last, add.clone());
    request(&mut scene, &mut last, add);
    request(
        &mut scene,
        &mut last,
        json!({"at":now + 1,"what":"words","row":{"first":true,"text":"/read"}}),
    );
    assert_eq!(scene.field(), "/read\n\nold\n\nthen");
    assert!(scene.sent().is_empty());
    scene.go(Page::New);
    let next = scene.model(Model::on_screen);
    assert_eq!(next["chat"], true);
    assert!(next["pane"].is_null());
    assert_eq!(next["cwd"], "/w/shop");
    assert_eq!(next["agent"], "claude");
}

#[gpui::test]
fn words_for_a_shell_are_copied_and_never_typed_or_sent(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let launches = super::pages::record_launches(&mut scene);
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene.write("old draft");
    scene.cx.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.attach_console(
                desk::Console::new("one".into(), "/w/site".into(), feed::now()),
                Some("a".into()),
                true,
                cx,
            )
        })
    });
    scene.cx.run_until_parked();
    assert_eq!(
        scene.model(Model::on_screen),
        json!({"cwd":"/w/site","agent":null,"chat":false,"pane":null})
    );
    request(
        &mut scene,
        &mut 0,
        json!({"at":feed::now(),"what":"words","row":{"text":"review\nshop"}}),
    );
    assert_eq!(
        scene
            .cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("review\nshop")
    );
    assert!(scene.sent().is_empty() && launches.borrow().is_empty());
    assert_eq!(
        scene.model(|m| m.notice().unwrap().body.clone()),
        "No agent ready for paste. Text copied."
    );
    scene.go(Page::Chat("a".into()));
    assert_eq!(scene.field(), "old draft");
}

#[gpui::test]
fn a_panel_can_open_a_file_and_return_to_a_closed_thread(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let paths = Rc::new(RefCell::new(Vec::new()));
    let record = paths.clone();
    scene.cx.update(|_, cx| {
        let model = scene.shell.read(cx).model.clone();
        cx.subscribe(&model, move |_, event: &desk::Happened, _| {
            if let desk::Happened::File(ask) = event {
                record.borrow_mut().push(ask.place.path.clone());
            }
        })
        .detach();
    });
    let mut last = 0;
    let now = feed::now();
    request(
        &mut scene,
        &mut last,
        json!({"at":now,"what":"file","row":{"path":"src/cart.rs"}}),
    );
    assert_eq!(scene.desk(|d| d.kept.panel.tab), Some(Tab::Files));
    assert_eq!(paths.take(), ["src/cart.rs"]);
    scene.go(Page::New);
    request(
        &mut scene,
        &mut last,
        json!({"at":now + 1,"what":"thread","row":{"id":"a"}}),
    );
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    request(
        &mut scene,
        &mut last,
        json!({"at":now + 2,"what":"thread","row":{"id":"b"}}),
    );
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r,Request::Reopen{chat} if chat=="b"))
    );
    scene.rows(vec![row("b", 2, Status::Idle)], &[]);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
}

#[gpui::test]
fn a_late_panel_visit_cannot_cancel_a_newer_visit_or_replace_the_chosen_thread(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::three(cx);
    scene.write("draft");
    let mut last = 0;
    let now = feed::now();
    let mut visit = |scene: &mut Scene, chat: &str, n: u64| {
        request(
            scene,
            &mut last,
            json!({"at": now + n, "what":"thread", "row":{"id":chat}}),
        );
        assert!(
            scene
                .asked()
                .iter()
                .any(|r| matches!(r, Request::Reopen { chat: id } if id == chat))
        );
        scene.last.get()
    };
    let gone = |to| {
        Word::News(News::Reply {
            to,
            error: Some(Refusal::NoChat),
        })
    };
    let earlier = visit(&mut scene, "old", 1);
    visit(&mut scene, "new", 2);
    scene.hear(vec![gone(earlier)]);
    assert!(scene.model(|m| m.notice().is_none()));
    scene.rows(vec![row("new", 9, Status::Idle)], &[]);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("new".into()));
    scene.frame(240);
    visit(&mut scene, "late", 3);
    scene.press("row-a");
    scene.rows(vec![row("late", 10, Status::Idle)], &[]);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    let missing = visit(&mut scene, "missing", 4);
    scene.hear(vec![gone(missing)]);
    assert_eq!(
        scene.model(|m| m.notice().unwrap().body.clone()),
        "The thread is gone"
    );
    scene.write("!");
    assert_eq!(scene.field(), "draft!");
}

#[gpui::test]
fn the_panel_picker_commits_only_the_confirmed_agent_and_leaves_the_chat_alone(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::with(cx, Head::default());
    let mut codex = agent("codex");
    codex.models[0].speeds.push(("fast".into(), "Rapid".into()));
    scene.hear(vec![Word::News(News::Agent(codex))]);
    let answers = Rc::new(RefCell::new(Vec::new()));
    let record = answers.clone();
    scene.cx.update(|_, cx| {
        let model = scene.shell.read(cx).model.clone();
        cx.subscribe(&model, move |_, event: &desk::Happened, _| {
            if let desk::Happened::Given(answer) = event {
                record.borrow_mut().push(answer.clone());
            }
        })
        .detach();
    });
    let mut last = 0;
    let now = feed::now();
    let ask = |at: u64| json!({"what":"agent","row":{"ask":"shop","tree":true},"at":now + at});
    let before = scene.desk(|d| (d.kept.agent.clone(), d.kept.choices.clone()));
    scene.write("old");
    let at = gpui::point(gpui::px(80.), gpui::px(60.));
    scene.cx.simulate_mouse_move(at, None, Modifiers::default());
    request(&mut scene, &mut last, ask(1));
    assert_eq!(scene.cx.debug_bounds("popup: give").unwrap().origin, at);
    scene.press("line-1");
    scene.press("line-3");
    assert!(!scene.sees("choice: Rapid"));
    scene.press("choice: High");
    scene.press("line-9");
    scene.keys("escape");
    assert!(answers.borrow().is_empty());
    assert_eq!(
        scene.desk(|d| (d.kept.agent.clone(), d.kept.choices.clone())),
        before
    );
    request(&mut scene, &mut last, ask(1));
    assert!(scene.model(|m| m.menu.is_none()));
    request(&mut scene, &mut last, ask(2));
    scene.press("line-1");
    scene.press("line-3");
    scene.press("choice: High");
    scene.press("line-0");
    scene.press("line-4");
    scene.press("line-1");
    scene.press("line-9");
    scene.keys("enter");
    assert_eq!(
        answers.take(),
        [json!({"ask":"shop","agent":"codex","model":"big","effort":"high","worktree":true})]
    );
    assert!(scene.model(|m| m.menu.is_none()));
    scene.desk(|d| {
        assert_eq!(d.kept.agent, "codex");
        assert_eq!(d.kept.choices["codex"].model.as_deref(), Some("big"));
        assert_eq!(d.kept.choices["codex"].effort.as_deref(), Some("high"));
        assert_eq!(d.kept.choices.get("claude"), before.1.get("claude"));
        assert_eq!(d.page, Page::Chat("a".into()));
        assert_eq!(d.settings(), Settings::default());
    });
    assert_eq!(scene.field(), "old");
    assert!(!scene.asked().iter().any(|r| matches!(
        r,
        Request::New { .. } | Request::Set { .. } | Request::Send { .. }
    )));
}

#[gpui::test]
fn a_panel_needs_an_installed_agent_and_a_request_id(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let launched = super::pages::record_launches(&mut scene);
    scene.adapter(true);
    let mut last = 0;
    let now = feed::now();
    request(
        &mut scene,
        &mut last,
        json!({"what":"agent","row":{},"at":now}),
    );
    assert!(scene.model(|m| m.menu.is_none()));
    for id in ["codex", "claude"] {
        let mut a = agent(id);
        a.installed = false;
        scene.hear(vec![Word::News(News::Agent(a))]);
    }
    let mut helper = agent("helper");
    helper.installed = false;
    helper.acp = Some(Box::new(AcpInfo {
        modes: vec![Access::Ask],
        install: "install shop".into(),
        minimum: "1.0".into(),
        site: String::new(),
        login: vec![],
        resume: vec![],
    }));
    scene.hear(vec![Word::News(News::Agent(helper))]);
    request(
        &mut scene,
        &mut last,
        json!({"what":"agent","row":{"ask":5},"at":now + 1}),
    );
    scene.keys("enter");
    assert!(scene.model(|m| m.menu.as_ref().unwrap().lines.foot.is_empty()));
    assert_eq!(
        scene.control("No agent is installed")["aria"]["role"],
        "Status"
    );
    scene.spoken_click("helper");
    assert_eq!(
        launched.take(),
        [desk::Launch::Install("install shop".into())]
    );
    request(
        &mut scene,
        &mut last,
        json!({"what":"agent","row":{"ask":6},"at":now + 2}),
    );
    scene.hear(vec![Word::News(News::Agent(agent("codex")))]);
    assert!(scene.model(|m| m.menu.as_ref().unwrap().lines.foot.len() == 2));
    scene.keys("enter");
    assert_eq!(scene.desk(|d| d.kept.agent.clone()), "codex");
}

#[gpui::test]
fn the_splitter_remembers_the_tree_code_terminal_and_each_installed_tab(cx: &mut TestAppContext) {
    use gpui::{MouseButton, point, px, size};
    let mut scene = Scene::with(cx, Head::default());
    scene.cx.update(|_, cx| {
        cx.set_reduce_motion(true);
        scene.shell.update(cx, |shell, cx| {
            let tab = |id: &str, width| desk::Guest {
                id: id.into(),
                name: id.into(),
                title: id.into(),
                icon: None,
                width,
                props: Value::Null,
            };
            shell.install_guests(
                vec![
                    tab("terminal", 580.),
                    tab("orders", 820.),
                    tab("stock", 400.),
                    tab("shipments", 625.),
                ],
                Box::new(|tab, _, cx| {
                    if tab.id == "shipments" {
                        return Err("Cannot load shipments".into());
                    }
                    Ok(cx.new(|_| gpui::Empty).into())
                }),
                cx,
            );
        });
    });
    scene.cx.run_until_parked();
    scene.press("hide-list");
    scene.cx.simulate_resize(size(px(900.), px(760.)));
    scene.frame(200);
    let at = |s: &mut Scene| s.cx.debug_bounds("pull-panel").unwrap().center();
    let width = |s: &mut Scene, wanted: f32| {
        let w = 900. - f32::from(at(s).x);
        assert!((wanted - w).abs() < 2., "expected {wanted}, got {w}");
    };
    let choose = |s: &mut Scene, pixels: f32| {
        let (left, none) = (MouseButton::Left, Modifiers::default());
        let from = at(s);
        let to = point(px(900. - pixels), from.y);
        s.cx.simulate_mouse_down(from, left, none);
        for p in [from + (to - from) / 2., to, to] {
            s.cx.simulate_mouse_move(p, left, none);
        }
        s.cx.simulate_mouse_up(to, left, none);
        s.cx.run_until_parked();
        width(s, pixels);
    };
    for (name, initial, chosen) in [
        ("guest-terminal", 495., 525.),
        ("guest-orders", 495., 385.),
        ("guest-stock", 400., 450.),
        ("guest-shipments", 495., 470.),
        ("files-tab", 300., 360.),
        ("changes-tab", 495., 560.),
    ] {
        scene.press(name);
        assert_eq!(scene.sees("panel-fails"), name == "guest-shipments");
        width(&mut scene, initial);
        choose(&mut scene, chosen);
        scene.press(name);
        assert!(!scene.sees("pull-panel"));
    }
    for (name, wanted) in [
        ("files-tab", 360.),
        ("changes-tab", 560.),
        ("guest-orders", 385.),
        ("guest-shipments", 470.),
        ("guest-stock", 450.),
        ("guest-terminal", 525.),
    ] {
        scene.press(name);
        width(&mut scene, wanted);
    }
    scene.press("guest-terminal");
    assert_eq!(scene.desk(|d| d.kept.panel.tab), None);
}

#[gpui::test]
fn disabling_panel_file_requests_does_not_launch_an_external_program(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let mut last = 0;
    let message = |at| json!({"at":at, "what":"file", "row":{"path":"src/cart.rs"}});
    super::reading::option(&mut scene, "panel file", "settings-panel-files");
    let now = feed::now();
    request(&mut scene, &mut last, message(now));
    assert_eq!(scene.desk(|d| d.kept.panel.tab), None);
    assert!(scene.cx.opened_url().is_none());
    super::reading::option(&mut scene, "panel file", "settings-panel-files");
    request(&mut scene, &mut last, message(now));
    assert_eq!(scene.desk(|d| d.kept.panel.tab), None);
    request(&mut scene, &mut last, message(now + 1));
    assert_eq!(scene.desk(|d| d.kept.panel.tab), Some(Tab::Files));
}

#[gpui::test]
fn search_opens_an_installed_panel_by_its_title(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.cx.update(|_, cx| {
        scene.shell.update(cx, |shell, cx| {
            shell.install_guests(
                vec![desk::Guest {
                    id: "orders".into(),
                    name: "orders".into(),
                    title: "Customer Orders".into(),
                    icon: None,
                    width: 400.,
                    props: Value::Null,
                }],
                Box::new(|_, _, cx| Ok(cx.new(|_| gpui::Empty).into())),
                cx,
            );
        });
    });
    scene.frame(240);
    for _ in 0..2 {
        scene.press("search");
        scene.write("customer orders");
        scene.frame(240);
        scene.press("found-0");
        assert!(scene.shell.read_with(&scene.cx, |shell, cx| {
            shell.guest_visible("orders", cx)
        }));
    }
}
