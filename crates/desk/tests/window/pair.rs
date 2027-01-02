use super::*;

fn chat(scene: &mut Scene, id: &str, status: Status) -> gpui::ListState {
    let items = (0..100)
        .map(|n| Item {
            id: format!("row{n}"),
            at: n + 1,
            end: None,
            over: true,
            body: Body::Text {
                text: format!("Order {id} – {n}"),
            },
        })
        .collect();
    let mut head = Head {
        status,
        ..Head::default()
    };
    if status == Status::Blocked {
        head.asks.push(leave("same"));
    }
    scene.hear(vec![Word::News(News::Chat {
        chat: id.into(),
        start: 0,
        items,
        head: Box::new(head),
    })]);
    scene.frame(240);
    let feed = scene.model(|m| m.here().unwrap().feed.clone());
    feed.read_with(&scene.cx, |f, _| f.list().clone())
}

#[gpui::test]
fn one_chat_per_window_even_when_wide(cx: &mut TestAppContext) {
    let mut scene = Scene::new(
        cx,
        None,
        vec![row("a", 3, Status::Idle), row("b", 2, Status::Idle)],
    );
    scene
        .cx
        .simulate_resize(gpui::size(gpui::px(1350.), gpui::px(830.)));
    scene.go(Page::Chat("a".into()));
    chat(&mut scene, "a", Status::Idle);
    scene.write("draft a");
    scene.press_right("row-b");
    scene.frame(240);
    assert!(!scene.sees("open-beside"));
    scene.keys("escape");
    scene.press("row-b");
    scene.frame(240);
    assert_eq!(scene.field(), "");
    chat(&mut scene, "b", Status::Idle);
    scene.write("draft b");
    scene.press("row-a");
    scene.frame(240);
    assert_eq!(scene.field(), "draft a");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert!(!scene.sees("pane-b"));
}

#[gpui::test]
fn restores_open_tabs_per_checkout(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("window.json");
    let rows = || {
        vec![
            row("a", 3, Status::Idle),
            row("b", 2, Status::Idle),
            Row {
                checkout: "/w/feature".into(),
                ..row("c", 1, Status::Idle)
            },
        ]
    };
    let mut scene = Scene::new(cx, Some(file.clone()), rows());
    for id in ["a", "b", "c"] {
        scene.go(Page::Chat(id.into()));
        scene.frame(240);
    }
    assert!(scene.sees("thread-tab-0"));
    assert!(!scene.sees("thread-tab-1"));
    scene.go(Page::Chat("b".into()));
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene
        .cx
        .update(|_, cx| model.update(cx, |m, _| m.save_now()));
    drop(scene);
    let mut next = Scene::new(cx, Some(file), rows());
    next.frame(240);
    assert!(next.sees("thread-tab-1"));
    assert!(next.sees("thread-tab-0"));
    assert!(!next.sees("thread-tab-2"));
    next.press("close-thread-tab-1");
    next.frame(240);
    assert_eq!(next.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert!(!next.sees("thread-tab-1"));
    assert!(next.sees("row-b"));
}

#[gpui::test]
fn moving_an_open_chat_updates_both_tab_groups(cx: &mut TestAppContext) {
    let mut scene = Scene::new(
        cx,
        None,
        vec![row("a", 3, Status::Idle), row("b", 2, Status::Idle)],
    );
    scene.go(Page::Chat("a".into()));
    scene.go(Page::Chat("b".into()));
    scene.rows(
        vec![Row {
            checkout: "/w/feature".into(),
            ..row("b", 2, Status::Idle)
        }],
        &[],
    );
    scene.frame(240);
    assert!(scene.sees("thread-tab-0"));
    scene.go(Page::Chat("a".into()));
    scene.frame(240);
    assert!(!scene.sees("thread-tab-1"));
}

#[gpui::test]
fn dragging_tabs_in_an_ordinary_folder_survives_restart(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("plain");
    std::fs::create_dir(&folder).unwrap();
    let file = dir.path().join("window.json");
    let rows = || {
        ["a", "b", "c"]
            .into_iter()
            .map(|id| Row {
                folder: client::place::wire(&folder),
                project: String::new(),
                checkout: String::new(),
                ..row(id, 1, Status::Idle)
            })
            .collect()
    };
    let mut scene = Scene::new(cx, Some(file.clone()), rows());
    for id in ["a", "b", "c"] {
        scene.go(Page::Chat(id.into()));
        scene.frame(240);
    }
    scene.drag("thread-tab-2", "thread-tab-0");
    scene.frame(240);
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene
        .cx
        .update(|_, cx| model.update(cx, |m, _| m.save_now()));
    drop(scene);
    let mut next = Scene::new(cx, Some(file), rows());
    next.frame(240);
    for (selector, id) in [
        ("thread-tab-1", "a"),
        ("thread-tab-0", "c"),
        ("thread-tab-2", "b"),
    ] {
        next.press(selector);
        next.frame(240);
        assert_eq!(next.desk(|d| d.page.clone()), Page::Chat(id.into()));
    }
    assert!(!folder.join(".git").exists());
}

#[gpui::test]
fn moving_a_background_tab_keeps_it_open_in_the_destination(cx: &mut TestAppContext) {
    let feature = |id, opened| Row {
        checkout: "/w/feature".into(),
        ..row(id, opened, Status::Idle)
    };
    let mut scene = Scene::new(
        cx,
        None,
        vec![
            row("a", 3, Status::Idle),
            row("b", 2, Status::Idle),
            feature("c", 1),
        ],
    );
    for id in ["c", "b", "a"] {
        scene.go(Page::Chat(id.into()));
    }
    scene.rows(vec![feature("b", 2)], &[]);
    scene.frame(240);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert!(!scene.sees("thread-tab-1"));

    scene.press("row-c");
    scene.frame(240);
    assert!(scene.sees("thread-tab-1"));
    scene.press("thread-tab-1");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
}

#[gpui::test]
fn restarting_keeps_the_order_of_an_inactive_checkout(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("window.json");
    let rows = || {
        vec![
            row("a", 3, Status::Idle),
            Row {
                checkout: "/w/feature".into(),
                ..row("b", 2, Status::Idle)
            },
            Row {
                checkout: "/w/feature".into(),
                ..row("c", 1, Status::Idle)
            },
        ]
    };
    let mut scene = Scene::new(cx, Some(file.clone()), rows());
    for id in ["b", "c"] {
        scene.go(Page::Chat(id.into()));
        scene.frame(240);
    }
    scene.drag("thread-tab-1", "thread-tab-0");
    scene.frame(240);

    scene.go(Page::Chat("a".into()));
    scene.frame(240);
    let model = scene.shell.read_with(&scene.cx, |shell, _| shell.model.clone());
    scene
        .cx
        .update(|_, cx| model.update(cx, |model, _| model.save_now()));
    drop(scene);

    let mut reopened = Scene::new(cx, Some(file), rows());
    reopened.frame(240);
    assert_eq!(
        reopened.desk(|desk| desk.page.clone()),
        Page::Chat("a".into())
    );
    assert!(!reopened.sees("thread-tab-1"));
    reopened.go(Page::Chat("b".into()));
    reopened.frame(240);
    assert!(reopened.sees("thread-tab-1"));
    reopened.press("thread-tab-0");
    reopened.frame(240);
    assert_eq!(
        reopened.desk(|desk| desk.page.clone()),
        Page::Chat("c".into())
    );
}
