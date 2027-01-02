//! Ask the GPUI platform adapter for the tree that an assistive client sees.
use super::*;
use serde_json::Value;

mod zoom;

impl Scene {
    pub(super) fn adapter(&mut self, active: bool) {
        let handle = self.cx.update(|w, _| w.window_handle());
        assert!(self.cx.test_window(handle).simulate_accessibility(active));
        self.frame(20);
        assert_eq!(self.cx.update(|w, _| w.is_a11y_active()), active);
    }

    pub(super) fn tree(&mut self) -> Vec<Value> {
        self.cx.run_until_parked();
        let data = self.cx.update(|w, cx| {
            w.draw(cx).clear(cx);
            w.debug_a11y_tree_json().expect("activated tree")
        });
        let tree: Value = serde_json::from_str(&data).unwrap();
        tree["nodes"]
            .as_object()
            .unwrap()
            .values()
            .cloned()
            .collect()
    }

    pub(super) fn control(&mut self, label: &str) -> Value {
        self.tree()
            .into_iter()
            .find(|n| n["aria"]["label"] == label)
            .unwrap_or_else(|| panic!("no control called {label}"))
    }

    pub(super) fn spoken_click(&mut self, label: &str) {
        let node = self.control(label);
        let actions = node["aria"]["on_action"].as_array().expect("actions");
        assert!(actions.iter().any(|a| a == "Click"), "{node}");
        let id = node["accesskit_id"].as_str().unwrap().parse().unwrap();
        let handle = self.cx.update(|w, _| w.window_handle());
        self.cx.test_window(handle).simulate_accessible_click(id);
        self.frame(30);
    }

    fn focused_control(&mut self) -> Value {
        self.frame(30);
        let data = self.cx.update(|w, cx| {
            w.draw(cx).clear(cx);
            w.debug_a11y_tree_json().expect("activated tree")
        });
        let tree: Value = serde_json::from_str(&data).unwrap();
        let id = tree["gpui_focus"].as_str().expect("a focused control");
        tree["nodes"][id]["aria"].clone()
    }

    pub(super) fn activate(&mut self, key: &'static str) {
        self.keys(key);
        self.cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
        });
        self.frame(30);
    }
}

#[gpui::test]
fn invoking_settings_keeps_the_pointer_and_the_open_search(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![]);
    scene.adapter(true);
    let pointer = scene.cx.update(|window, _| window.mouse_position());
    scene.spoken_click("Settings");
    assert_eq!(
        scene.cx.update(|window, _| window.mouse_position()),
        pointer
    );
    scene.press("search-settings");
    scene.write("zoom");
    // A client may still hold the original button under the dialog.
    scene.spoken_click("Settings");
    assert_eq!(scene.focused_control()["value"], "zoom");
}

#[gpui::test]
#[ignore = "the parent test gives the application a private language"]
fn a_reader_follows_the_draft_and_settings_search_across_languages(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![]);
    scene.adapter(true);
    scene.write("shop");
    scene.keys("shift-enter");
    scene.write("cart");
    let editor = scene.focused_control();
    assert_eq!(editor["role"], "MultilineTextInput");
    assert_eq!(editor["label"], "Message");
    assert_eq!(editor["value"], "shop\ncart");
    assert_eq!(
        editor["placeholder"],
        "Describe the task. @ for files, / for commands"
    );
    scene.spoken_click("Settings");
    scene.press("search-settings");
    scene.write("zoom");
    for (choice, title, field) in [
        (Language::Ru, "Поиск настроек", "Сообщение"),
        (Language::En, "Search settings", "Message"),
    ] {
        scene.hear(vec![Word::News(News::Language { choice })]);
        let query = scene.focused_control();
        assert_eq!(query["role"], "SearchInput");
        assert_eq!(query["label"], title);
        assert_eq!(query["value"], "zoom");
        assert_eq!(scene.control(field)["aria"]["value"], "shop\ncart");
    }
    scene.keys("escape");
    assert_eq!(scene.focused_control()["label"], "Message");
    assert_eq!(scene.field(), "shop\ncart");
    scene.adapter(false);
    scene.write("!");
    assert_eq!(scene.field(), "shop\ncart!");
}

#[gpui::test]
fn keyboard_and_spoken_actions_reach_the_last_setting_and_return_to_the_draft(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::three(cx);
    scene
        .cx
        .simulate_resize(gpui::size(gpui::px(740.), gpui::px(320.)));
    scene.adapter(true);
    scene.write("draft");
    scene.press("preferences");
    for (name, checked) in [
        ("Changed files as a tree", "False"),
        ("Show all diffs", "False"),
        ("Markdown preview", "True"),
    ] {
        let control = scene.control(name);
        assert_eq!(control["aria"]["role"], "CheckBox");
        assert_eq!(control["aria"]["toggled"], checked);
    }
    let editors = ["Default", "VS Code", "Cursor", "Zed", "Sublime Text"];
    for name in editors.into_iter().rev() {
        scene.keys("shift-tab");
        let control = scene.focused_control();
        assert_eq!(control["label"], format!("External editor · {name}"));
        assert_eq!(control["role"], "RadioButton");
        assert_eq!(
            control["toggled"],
            if name == "Default" { "True" } else { "False" }
        );
    }
    scene.keys("shift-tab");
    assert_eq!(scene.focused_control()["label"], "Markdown preview");
    let end = scene.cx.debug_bounds("settings-preview").unwrap().bottom();
    assert!(end < scene.cx.debug_bounds("app-settings").unwrap().bottom());
    scene.activate("space");
    assert_eq!(scene.focused_control()["toggled"], "False");
    assert!(scene.desk(|d| d.kept.panel.source));
    for name in editors {
        scene.keys("tab");
        assert_eq!(
            scene.focused_control()["label"],
            format!("External editor · {name}")
        );
    }
    scene.keys("tab");
    assert_eq!(scene.focused_control()["label"], "Close");
    for name in editors.into_iter().rev() {
        scene.keys("shift-tab");
        assert_eq!(
            scene.focused_control()["label"],
            format!("External editor · {name}")
        );
    }
    scene.keys("shift-tab");
    assert_eq!(scene.focused_control()["label"], "Markdown preview");
    scene.keys("shift-tab");
    assert_eq!(scene.focused_control()["label"], "Show all diffs");
    scene.activate("enter");
    assert!(scene.desk(|d| d.kept.panel.row));
    scene.spoken_click("Changed files as a tree");
    assert!(scene.desk(|d| d.kept.panel.tree));
    scene.keys("escape");
    scene.write("!");
    assert_eq!(scene.field(), "draft!");
    scene.press("limits-line");
    scene.keys("tab");
    assert_eq!(scene.focused_control()["label"], "Resets");
    assert!(scene.cx.opened_url().is_none());
    scene.keys("tab");
    let again = "At 0%, refresh when the limit resets";
    assert_eq!(scene.focused_control()["label"], again);
    assert_eq!(scene.focused_control()["role"], "Switch");
    scene.activate("enter");
    assert_eq!(scene.control(again)["aria"]["toggled"], "True");
    scene.spoken_click(again);
    assert!(!scene.desk(|d| d.kept.limits_again));
}

#[gpui::test]
fn list_controls_expose_their_current_choice_and_keyboard_reaches_reset(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.adapter(true);
    scene.press("look-of-list");
    assert_eq!(scene.control("List")["aria"]["selected"], true);
    assert_eq!(scene.control("T3 Code")["aria"]["toggled"], "True");
    scene.spoken_click("Orca");
    assert_eq!(scene.control("Orca")["aria"]["toggled"], "True");
    scene.spoken_click("All settings");
    assert_eq!(scene.control("Fewer settings")["aria"]["expanded"], true);
    let high = "Height: High";
    scene.spoken_click(high);
    assert_eq!(scene.control(high)["aria"]["toggled"], "True");
    scene.keys("escape");
    scene.press("look-of-list");
    scene.keys("shift-tab");
    assert_eq!(scene.focused_control()["label"], "Reset");
    scene.activate("enter");
    assert_eq!(scene.control("T3 Code")["aria"]["toggled"], "True");
    scene.spoken_click("Language");
    assert_eq!(scene.control("Language")["aria"]["selected"], true);
    assert_eq!(scene.control("English")["aria"]["role"], "RadioButton");
    assert_eq!(scene.control("Русский")["aria"]["toggled"], "False");
}

#[gpui::test]
fn a_thread_menu_has_the_current_actions_and_copies_the_actual_folder(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let _launches = super::pages::record_launches(&mut scene);
    let folder = if cfg!(windows) {
        "C:/w/shop/src"
    } else {
        "/w/shop/src"
    };
    let current = Row {
        folder: folder.into(),
        session: Some("basket".into()),
        ..row("b", 2, Status::Idle)
    };
    scene.rows(vec![current.clone()], &[]);
    scene.adapter(true);
    scene.frame(240);
    scene.press_right("row-b");
    for label in [
        "Pin",
        "Rename",
        "Mark as unread",
        "Continue in a copy",
        "Continue in a terminal",
        "Copy session ID",
        "Copy thread ID",
        "Hand off or assign a task…",
        "Terminal in this folder",
        "Copy the path",
        "Close",
    ] {
        assert!(
            scene
                .tree()
                .iter()
                .any(|n| n["aria"]["role"] == "MenuItem" && n["aria"]["label"] == label),
            "{label}"
        );
    }
    scene.spoken_click("Copy the path");
    assert_eq!(
        scene
            .cx
            .read_from_clipboard()
            .and_then(|i| i.text())
            .as_deref(),
        Some(folder)
    );
    scene.rows(
        vec![Row {
            status: Status::Working,
            ..current
        }],
        &[],
    );
    scene.press_right("row-b");
    for label in ["Mark as unread", "Continue in a terminal", "Close"] {
        assert!(
            !scene
                .tree()
                .iter()
                .any(|n| n["aria"]["role"] == "MenuItem" && n["aria"]["label"] == label),
            "{label}"
        );
    }
    scene.keys("escape");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
}

#[gpui::test]
fn changing_the_filter_keeps_the_pinned_and_selected_projects_in_reach(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.hear(vec![Word::News(News::Projects(Projects {
        pinned: vec!["/w/home".into()],
        used: (0..9).map(|i| (format!("/w/p{i}"), feed::now())).collect(),
        ..Default::default()
    }))]);
    scene.press("look-of-list");
    scene.press("list-2");
    scene.keys("escape");
    scene.frame(240);
    assert!(scene.sees("project-/w/home") && scene.sees("project-/w/p3"));
    assert!(!scene.sees("project-/w/p4"));
    scene.press("project-/w/p3");
    scene.frame(240);
    assert!(!scene.sees("row-a"));
    scene.hear(vec![Word::News(News::Projects(Projects {
        pinned: vec!["/w/home".into(), "/w/other".into()],
        used: (0..9).map(|i| (format!("/w/p{i}"), feed::now())).collect(),
        ..Default::default()
    }))]);
    scene.frame(240);
    assert!(scene.sees("project-/w/p3"));
    scene.press("project-/w/p3");
    scene.frame(240);
    assert!(scene.sees("row-a") && !scene.sees("project-/w/p3"));
    scene.press("more");
    scene.frame(240);
    assert!(scene.sees("project-/w/p8"));
}

#[gpui::test]
fn a_finished_child_stays_folded_with_its_parent_after_restarting(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("window.json");
    let rows = |status| {
        vec![
            row("a", 1, Status::Idle),
            Row {
                parent: Some("a".into()),
                ..row("child", 2, status)
            },
        ]
    };
    let mut scene = Scene::new(cx, Some(file.clone()), rows(Status::Working));
    assert!(scene.sees("row-child"));
    scene.press("children-a");
    scene.rows(rows(Status::Idle), &[]);
    scene.frame(500);
    assert!(!scene.sees("row-child"));
    drop(scene);
    let mut scene = Scene::new(cx, Some(file), rows(Status::Idle));
    assert!(scene.sees("row-a") && !scene.sees("row-child"));
    scene.press("children-a");
    scene.frame(240);
    scene.press("row-child");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("child".into()));
}

#[gpui::test]
fn a_folded_project_keeps_its_choice_and_announces_each_state_in_order(cx: &mut TestAppContext) {
    let rows = || {
        vec![
            row("ask", 8, Status::Blocked),
            row("run", 7, Status::Working),
            row("more", 6, Status::Working),
            Row {
                unread: true,
                ended: Ended::Broken,
                ..row("error", 5, Status::Idle)
            },
            Row {
                unread: true,
                ..row("done", 4, Status::Idle)
            },
            Row {
                going: Some("review".into()),
                ..row("wait", 3, Status::Idle)
            },
        ]
    };
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("window.json");
    let mut scene = Scene::new(cx, Some(file.clone()), rows());
    scene.adapter(true);
    scene.press("look-of-list");
    scene.press("look-tree");
    scene.keys("escape");
    scene.frame(240);
    assert_eq!(scene.control("shop")["aria"]["expanded"], true);
    assert_eq!(scene.control("shop")["aria"]["description"], "/w/shop");
    scene.press("project-/w/shop");
    scene.frame(500);
    let summary = "/w/shop, Needs you 1, Error 1, Done 1, Working 2, At work in the background 1";
    assert_eq!(scene.control("shop")["aria"]["description"], summary);
    drop(scene);
    let mut scene = Scene::new(cx, Some(file), rows());
    scene.adapter(true);
    assert_eq!(scene.control("shop")["aria"]["expanded"], false);
    assert_eq!(scene.control("shop")["aria"]["description"], summary);
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), "/w/shop");
    scene.spoken_click("shop");
    scene.frame(240);
    assert!(scene.sees("row-ask"));
    assert_eq!(scene.control("shop")["aria"]["description"], "/w/shop");
}

#[gpui::test]
fn the_list_distinguishes_no_projects_no_threads_nothing_active_and_no_connection(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::new(cx, None, vec![]);
    scene.adapter(true);
    let empty = "Nothing here yet. Start a new thread";
    assert_eq!(scene.control(empty)["aria"]["role"], "Status");
    scene.hear(vec![Word::Away("reader stopped".into())]);
    let why = "Couldn't connect to the engine. Hover for details";
    assert_eq!(scene.control(why)["aria"]["description"], "reader stopped");
    assert!(!scene.tree().iter().any(|n| n["aria"]["label"] == empty));
    scene.hear(vec![
        Word::Here,
        Word::News(News::Projects(Projects {
            added: vec!["/w/site".into()],
            ..Default::default()
        })),
    ]);
    scene.rows(vec![], &[]);
    scene.press("look-of-list");
    scene.press("look-desk");
    scene.keys("escape");
    scene.frame(240);
    assert_eq!(
        scene.control("Nothing is running now")["aria"]["role"],
        "Status"
    );
    scene.press("project-/w/site");
    scene.frame(240);
    assert_eq!(scene.control("No threads yet")["aria"]["role"], "Status");
}

#[gpui::test]
fn a_zoomed_list_scrolls_the_keyboard_choice_into_mouse_reach(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.write("draft");
    scene
        .cx
        .simulate_resize(gpui::size(gpui::px(840.), gpui::px(510.)));
    let zoom = 1.5;
    scene.cx.update(|window, cx| {
        cx.set_reduce_motion(true);
        window.set_content_zoom(zoom, cx);
    });
    scene.adapter(true);
    let button = scene.cx.debug_bounds("look-of-list").unwrap();
    scene
        .cx
        .simulate_click(button.center().map(|p| p * zoom), Modifiers::default());
    scene.frame(30);
    scene.spoken_click("Orca");
    scene.spoken_click("All settings");
    let menu = scene.cx.debug_bounds("tune").unwrap();
    let size = scene.cx.update(|window, _| window.viewport_size());
    assert!(
        menu.top() >= button.bottom() && menu.bottom() <= size.height,
        "{menu:?} {button:?} {size:?}"
    );
    assert!(scene.cx.debug_bounds("look-reset").unwrap().bottom() > menu.bottom());
    scene.keys("escape");
    scene
        .cx
        .simulate_click(button.center().map(|p| p * zoom), Modifiers::default());
    scene.frame(30);
    scene.keys("shift-tab");
    assert_eq!(scene.focused_control()["label"], "Reset");
    let reset = scene.cx.debug_bounds("look-reset").unwrap();
    assert!(
        reset.top() > menu.top() && reset.bottom() < menu.bottom(),
        "{reset:?} {menu:?}"
    );
    scene
        .cx
        .simulate_click(reset.center().map(|p| p * zoom), Modifiers::default());
    scene.frame(30);
    assert_eq!(scene.control("T3 Code")["aria"]["toggled"], "True");
    scene.keys("escape");
    scene.write("!");
    assert_eq!(scene.field(), "draft!");
}

#[gpui::test]
fn the_folder_picker_uses_the_repository_and_only_five_removed_projects_are_offered(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::three(cx);
    scene.hear(vec![Word::News(News::Projects(Projects {
        hidden: (0..7).map(|i| format!("/w/gone{i}")).collect(),
        ..Default::default()
    }))]);
    scene.go(Page::New);
    scene.write("draft");
    scene.press("look-of-list");
    scene.press("look-tree");
    scene.keys("escape");
    scene.frame(240);
    let folder = tempfile::tempdir().unwrap();
    let sub = folder.path().join("src");
    std::fs::create_dir(&sub).unwrap();
    std::fs::create_dir(folder.path().join(".git")).unwrap();
    scene.press("add-project");
    scene.cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files && !options.multiple);
        Some(vec![sub])
    });
    scene.cx.run_until_parked();
    let project = client::place::wire(folder.path());
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), project);
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Project { path, turn: Turn::Add } if path == &project))
    );
    scene.adapter(true);
    scene.press("folder");
    scene.write("GONE");
    assert_eq!(scene.control("gone4")["aria"]["description"], "removed");
    assert_eq!(
        scene
            .tree()
            .iter()
            .filter(|n| n["aria"]["description"] == "removed")
            .count(),
        5
    );
    scene.write("z");
    assert!(scene.sees("menu: There is no such project"));
    assert_eq!(
        scene.control("There is no such project")["aria"]["role"],
        "Status"
    );
    scene.keys("backspace");
    scene.press("line-4");
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), "/w/gone4");
    assert_eq!(scene.field(), "draft");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Project { path, turn: Turn::Add } if path == "/w/gone4"))
    );
}

#[gpui::test]
fn list_choices_follow_the_layout_but_keep_the_persons_scale_height_and_projects(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::three(cx);
    scene
        .cx
        .simulate_resize(gpui::size(gpui::px(1120.), gpui::px(1120.)));
    scene.adapter(true);
    scene.press("look-of-list");
    scene.press("look-desk");
    assert!(scene.sees("list-3") && scene.sees("high-2"));
    assert!(!scene.sees("row-0") && !scene.sees("mine-0"));
    scene.press("look-all");
    for (id, label) in [
        ("high-2", "Height: High"),
        ("row-2", "Row: Card"),
        ("group-1", "Groups: Status"),
        ("group-2", "Groups: Time"),
        ("calm-1", "Idle: One line"),
        ("which-threads-1", "Which: All"),
        ("sign-1", "Icon: Folder"),
        ("words-1", "Answer: Hidden"),
        ("branch-1", "Branch: Hidden"),
        ("mine-0", "Which: My list"),
        ("first-0", "On top: Projects"),
        ("mark-1", "Mark: Letters"),
        ("count-0", "Count: Shown"),
        ("one-0", "Unfold: One"),
        ("nest-1", "Thread: Two lines"),
        ("few-2", "Threads: 10"),
        ("under-1", "Inside: Worktree"),
    ] {
        scene.press(id);
        assert_eq!(scene.control(label)["aria"]["toggled"], "True", "{label}");
    }
    assert!(
        scene.control("Idle: One line")["aria"]["description"]
            .as_str()
            .unwrap()
            .contains("Threads")
    );
    assert!(!scene.sees("few-2") && !scene.sees("one-0"));
    assert_eq!(scene.control("Your own")["aria"]["toggled"], "True");
    scene.spoken_click("Inside: Nothing");
    assert!(!scene.sees("nest-1"));
    scene.press("list-1");
    assert!(scene.sees("sign-1") && !scene.sees("sign-2"));
    assert!(!scene.sees("group-2") && !scene.sees("under-2"));
    scene.press("list-2");
    assert!(scene.sees("group-2") && !scene.sees("under-0"));
    scene.press("list-0");
    assert!(!scene.sees("mine-0"));
    for expected in [95, 90, 85, 85] {
        scene.press("smaller");
        assert_eq!(scene.desk(|d| d.kept.list.shape.scale), expected);
    }
    for expected in (90..=130).step_by(5).chain([130]) {
        scene.press("larger");
        assert_eq!(scene.desk(|d| d.kept.list.shape.scale), expected);
    }
    assert_eq!(scene.control("Larger")["aria"]["value"], "130%");
    for preset in ready() {
        scene.spoken_click(preset.name);
        let shape = scene.desk(|d| d.kept.list.shape);
        assert!(preset.is(&shape), "{}", preset.id);
        assert_eq!((shape.mine, shape.high, shape.scale), (true, 120, 130));
    }
}

#[gpui::test]
fn the_adapter_exposes_the_search_button_and_routes_its_action(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.adapter(true);
    let search = "Find a thread or project";
    assert!(
        scene
            .tree()
            .iter()
            .any(|n| n["aria"]["role"] == "Button" && n["aria"]["label"] == search)
    );
    // A second draw without a model update takes the cached view path.
    scene.spoken_click(search);
    assert_eq!(over(&scene), Some("find"));
    scene.keys("escape");
    scene.adapter(false);
    scene.press("search");
    assert_eq!(over(&scene), Some("find"));
}

#[gpui::test]
fn the_selected_thread_and_its_status_follow_the_spoken_action(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.adapter(true);
    scene.rows(
        vec![row("b", 2, Status::Blocked), row("c", 1, Status::Working)],
        &[],
    );
    let active = "thread a, shop";
    let needs = "Needs you";
    let working = "Working";
    let next = format!("thread b, shop, {needs}");
    for label in [needs, working] {
        assert_eq!(scene.control(label)["aria"]["role"], "Image");
    }
    assert_eq!(scene.control(active)["aria"]["selected"], true);
    assert_eq!(scene.control(&next)["aria"]["selected"], false);
    scene.spoken_click(&next);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
    assert_eq!(scene.control(&next)["aria"]["selected"], true);
    assert_eq!(scene.control(active)["aria"]["selected"], false);
    scene.press("row-a");
    assert_eq!(scene.control(active)["aria"]["selected"], true);
}

#[test]
fn menus_and_icon_tabs_expose_names_states_and_actions_in_both_languages() {
    // All windows in an application share the language. Keep the switch
    // out of other concurrently running tests and their engine requests.
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "access::spoken_languages",
            "access::a_reader_follows_the_draft_and_settings_search_across_languages",
            "--ignored",
            "--test-threads=1",
        ])
        .status()
        .unwrap();
    assert!(status.success());
}

#[gpui::test]
#[ignore = "the parent test gives the application a private language"]
fn spoken_languages(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let panel = serde_json::json!({"id":"panel-body","children":[{
        "id":"orders","type":"block","content":{"mod":"orders","props":{
            "tab":{"title":{"en":"Orders", "ru":"Заказы"}}
        }}
    }]});
    scene.cx.update(|_, cx| {
        scene.shell.update(cx, |shell, cx| {
            shell.install_guests(
                desk::guests(&panel),
                Box::new(|_, _, cx| Ok(cx.new(|_| gpui::Empty).into())),
                cx,
            );
        });
    });
    scene.adapter(true);
    for (choice, files, look, limits, model, send) in [
        (
            Language::En,
            "Files",
            "Look of the list",
            "Limits",
            "Model",
            "Send",
        ),
        (
            Language::Ru,
            "Файлы",
            "Вид списка",
            "Лимиты",
            "Модель",
            "Отправить",
        ),
    ] {
        scene.hear(vec![Word::News(News::Language { choice })]);
        scene.frame(30);
        let label = if choice == Language::Ru {
            "Заказы"
        } else {
            "Orders"
        };
        assert_eq!(scene.control(label)["aria"]["role"], "Tab");
        scene.spoken_click(label);
        assert_eq!(scene.control(label)["aria"]["selected"], true);
        scene.press("guest-orders");
        assert_eq!(scene.control(label)["aria"]["selected"], false);
        assert_eq!(scene.control(files)["aria"]["role"], "Tab");
        scene.spoken_click(files);
        assert_eq!(scene.control(files)["aria"]["selected"], true);
        scene.press("files-tab");
        assert_eq!(scene.control(files)["aria"]["selected"], false);

        for (label, of) in [(look, "look"), (limits, "limits")] {
            assert_eq!(scene.control(label)["aria"]["expanded"], false);
            scene.spoken_click(label);
            assert_eq!(over(&scene), Some(of));
            assert_eq!(scene.control(label)["aria"]["expanded"], true);
            scene.keys("escape");
            assert!(over(&scene).is_none());
        }
        scene.spoken_click(model);
        assert!(scene.model(|m| m.menu.is_some()));
        assert_eq!(scene.control(model)["aria"]["expanded"], true);
        scene.keys("escape");
        assert_eq!(scene.control(send)["aria"]["on_action"], Value::Null);
        scene.write("draft");
        assert!(
            scene.control(send)["aria"]["on_action"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a == "Click")
        );
        scene.keys("cmd-a backspace");
    }

    // A second window can switch languages while a search is in progress.
    scene.keys("cmd-shift-p");
    scene.write("найти проект");
    assert!(scene.sees("found-0"));
    assert!(!scene.sees("found-1"));
    for (choice, label) in [
        (Language::Ru, "Найти тред или проект"),
        (Language::En, "Find a thread or project"),
    ] {
        scene.hear(vec![Word::News(News::Language { choice })]);
        scene.frame(30);
        assert!(scene.sees("found-0"));
        assert!(!scene.sees("found-1"));
        assert!(
            scene.tree().iter().any(|n| n["aria"]["role"] == "ListItem"
                && n["aria"]["selected"] == true
                && n["aria"]["label"] == label),
            "selected row: {label}"
        );
    }
    scene.press("found-0");
    assert_eq!(over(&scene), Some("find"));
}

#[gpui::test]
fn search_shows_five_projects_before_a_busy_external_thread(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![]);
    scene.hear(vec![Word::News(News::Projects(Projects {
        added: (1..=6).map(|n| format!("/w/shop{n}")).collect(),
        ..Projects::default()
    }))]);
    scene.adapter(true);
    scene.press("search");
    scene.write("shop");
    scene.pass(220);
    let mut thread = past("s1", "shop totals\nextra", None);
    thread.live = Some(Live {
        app: "orca".into(),
        busy: true,
    });
    thread.updated = feed::now();
    scene.hear(found("shop", vec![thread.clone()], false));
    assert!(scene.sees("found-5") && !scene.sees("found-6"));
    let first = scene.control("shop1");
    assert_eq!(first["aria"]["selected"], true);
    assert_eq!(first["aria"]["description"], "new thread in the project");
    let thread_row = scene.control("shop totals …");
    assert_eq!(
        thread_row["aria"]["description"],
        "codex · in Orca · site · now"
    );
    assert_eq!(scene.control("Working")["aria"]["role"], "Image");
    thread.live.as_mut().unwrap().busy = false;
    scene.hear(found("shop", vec![thread], false));
    assert!(!scene.tree().iter().any(|n| n["aria"]["label"] == "Working"));
    scene.press("found-4");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), "/w/shop5");
}

#[gpui::test]
fn search_announces_only_the_current_wait_empty_result_or_error(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![]);
    scene.adapter(true);
    scene.press("search");
    scene.write("missing");
    let states = |scene: &mut Scene| {
        scene
            .tree()
            .into_iter()
            .filter(|n| n["aria"]["role"] == "Status")
            .filter_map(|n| n["aria"]["label"].as_str().map(str::to_owned))
            .filter(|label| {
                matches!(
                    label.as_str(),
                    "Searching old threads too"
                        | "Nothing found"
                        | "Couldn't connect to the engine. Hover for details"
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(states(&mut scene), ["Searching old threads too"]);
    scene.pass(220);
    scene.hear(found("missing", vec![], false));
    assert_eq!(states(&mut scene), ["Nothing found"]);
    scene.write("!");
    assert_eq!(states(&mut scene), ["Searching old threads too"]);
    scene.hear(vec![Word::Away("engine stopped".into())]);
    let away = "Couldn't connect to the engine. Hover for details";
    assert_eq!(states(&mut scene), [away]);
    assert_eq!(scene.control(away)["aria"]["description"], "engine stopped");
    scene.keys("escape");
    scene.frame(240);
    assert!(!scene.sees("find-away"));
    assert!(scene.sees("list-away"));
    assert_eq!(states(&mut scene), [away]);
}

#[gpui::test]
fn each_thread_speaks_its_visible_question_branch_or_current_background_work(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::three(cx);
    scene.adapter(true);
    let mut thread = Row {
        title: Title::Words("Shop\ncheckout".into()),
        line: "Trust?\r\nChoose".into(),
        branch: Some("main".into()),
        ..row("b", 2, Status::Blocked)
    };
    let mut check = |thread: &Row, state: &str, detail: &str| {
        scene.rows(vec![thread.clone()], &[]);
        let label = format!("Shop …, shop{state}");
        let current = scene.control(&label);
        assert_eq!(current["aria"]["description"], detail, "{label}");
    };
    check(&thread, ", Needs you", "Trust? …");
    thread.status = Status::Working;
    check(&thread, ", Working", "main");
    thread.status = Status::Idle;
    thread.unread = true;
    thread.ended = Ended::Broken;
    thread.line = "Could not read".into();
    check(&thread, ", Error", "Could not read");
    thread.ended = Ended::Done;
    thread.line = "Ready\nnext".into();
    check(&thread, ", Done", "Ready …");
    thread.live = Some(Live {
        app: "orca".into(),
        busy: true,
    });
    check(&thread, ", Working", "main · Orca");
    thread.live = None;
    thread.unread = false;
    thread.going = Some("Build\nmore".into());
    check(&thread, ", At work in the background", "Build …");
    thread.background = Some((1, 2));
    check(
        &thread,
        ", At work in the background",
        "1 subagent · 2 commands",
    );
    thread.going = None;
    thread.background = None;
    check(&thread, "", "main");
    thread.copy = true;
    check(&thread, "", "A copy, no messages yet");
}

#[gpui::test]
fn the_unread_and_background_icons_are_named_until_the_state_changes(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.adapter(true);
    let mut b = row("b", 2, Status::Idle);
    let mut c = row("c", 1, Status::Idle);
    b.ended = Ended::Broken;
    b.unread = true;
    c.unread = true;
    c.ended = Ended::Done;
    scene.rows(vec![b.clone(), c.clone()], &[]);
    for label in ["Error", "Done"] {
        assert_eq!(scene.control(label)["aria"]["role"], "Image");
    }
    b.unread = false;
    c.unread = false;
    c.going = Some("build".into());
    scene.rows(vec![b, c], &[]);
    assert_eq!(
        scene.control("At work in the background")["aria"]["role"],
        "Image"
    );
    let nodes = scene.tree();
    assert!(
        !nodes
            .iter()
            .any(|n| n["aria"]["label"] == "Error" || n["aria"]["label"] == "Done")
    );
}
