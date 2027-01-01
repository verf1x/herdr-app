//! Local settings use a full repository root. Tests exercise the controls
//! and the actual composer, diffs and Markdown toolbar that consume them.
use super::*;

fn settings(scene: &mut Scene) {
    scene.press("preferences");
    scene.press("settings-project");
    assert_eq!(over(scene), Some("project-settings"));
}

#[test]
fn settings_search_keeps_layout_and_default_choices_in_both_languages() {
    private_language_test("project_settings::search_after_language_switch");
}

#[gpui::test]
#[ignore = "the parent test gives the application a private language"]
fn search_after_language_switch(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.write("reply");
    scene.press("preferences");
    let find = |scene: &mut Scene, query: &str| {
        scene.press("search-settings");
        scene.keys("cmd-a");
        scene.write(query);
    };
    let mut missed = Vec::new();
    for (language, russian) in [("language-ru", true), ("language-en", false)] {
        find(&mut scene, "language");
        scene.press(language);
        assert_eq!(feed::lang::is_russian(), russian);
        for (query, selector) in [
            ("Projects with branches on top", "settings-list"),
            ("Проекты с ветками сверху", "settings-list"),
            ("Two lines", "settings-list"),
            ("Две строки", "settings-list"),
            ("Sidebar Две строки", "settings-list"),
            ("Боковая панель Size", "settings-list"),
            ("Sidebar крупнее", "settings-list"),
            ("External editor default", "editor-system"),
            ("Внешний редактор по умолчанию", "editor-system"),
            ("Language system", "language-auto"),
            ("Язык система", "language-auto"),
        ] {
            find(&mut scene, query);
            if !scene.sees(selector) || scene.sees("no-settings") {
                missed.push((language, query, selector));
            }
            assert_eq!(feed::lang::is_russian(), russian);
        }
        find(&mut scene, "no matching choice here");
        assert!(scene.sees("no-settings"));
    }
    assert!(missed.is_empty(), "{missed:?}");
    find(&mut scene, "Проекты с ветками сверху");
    scene.press("settings-list");
    assert!(scene.sees("look-orca"));
    scene.keys("escape");
    assert_eq!(scene.field(), "reply");
}

#[gpui::test]
fn settings_search_matches_both_languages_and_returns_to_the_draft(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.write("reply");
    scene.asked();
    scene.press("preferences");
    scene.press("search-settings");
    scene.write("уведомления");
    assert!(scene.sees("settings-notifications"));
    assert!(!scene.sees("settings-smaller") && !scene.sees("settings-project"));
    scene.press("settings-notifications");
    assert!(scene.model(Model::system_notifications));
    scene.press("search-settings");
    scene.keys("cmd-a");
    scene.write("markdown");
    assert!(scene.sees("settings-preview"));
    assert!(!scene.sees("settings-all") && !scene.sees("settings-notifications"));
    scene.keys("cmd-a");
    scene.write("no matching setting here");
    assert!(scene.sees("no-settings"));
    scene.keys("cmd-a");
    scene.write("orca");
    scene.press("settings-list");
    assert!(scene.sees("look-orca"));
    scene.keys("escape");
    assert_eq!(scene.field(), "reply");
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Past { .. }))
    );
}

#[gpui::test]
fn the_send_key_follows_the_project_across_worktrees_restarts_and_reset(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("window.json");
    let rows = || {
        vec![
            row("a", 1, Status::Idle),
            Row {
                project: "/other/shop".into(),
                folder: "/other/shop".into(),
                ..row("b", 2, Status::Idle)
            },
            Row {
                folder: "/w/tree-cart".into(),
                checkout: "/w/tree-cart".into(),
                ..row("c", 3, Status::Idle)
            },
        ]
    };
    let mut scene = Scene::new(cx, Some(file.clone()), rows());
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.keys("cmd-l");
    scene.write("one");
    settings(&mut scene);
    scene.press("project-send-yes");
    scene.keys("escape enter");
    assert!(scene.sent().is_empty());
    assert_eq!(scene.field(), "one\n");
    assert!(!scene.desk(|d| d.kept.send_with_modifier));
    scene.pass(600);
    drop(scene);

    let mut scene = Scene::new(cx, Some(file), rows());
    scene.go(Page::Chat("b".into()));
    scene.tell("b", Head::default());
    scene.keys("cmd-l");
    scene.write("other");
    scene.keys("enter");
    assert_eq!(scene.sent(), [("other".into(), false)]);
    scene.go(Page::Chat("c".into()));
    scene.tell("c", Head::default());
    scene.keys("cmd-l");
    scene.write("linked");
    scene.keys("enter");
    assert_eq!(scene.field(), "linked\n");
    assert!(scene.sent().is_empty());
    settings(&mut scene);
    scene.press("project-send-default");
    scene.press("project-back");
    assert_eq!(over(&scene), Some("app-settings"));
    scene.keys("escape enter");
    assert_eq!(scene.sent(), [("linked".into(), false)]);
}

#[gpui::test]
fn a_new_project_cannot_receive_an_open_settings_forms_changes(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    settings(&mut scene);
    scene.rows(
        vec![Row {
            project: "/other/shop".into(),
            folder: "/other/shop".into(),
            ..row("a", 1, Status::Idle)
        }],
        &[],
    );
    assert!(!scene.sees("project-send-yes"));
    scene.keys("escape");
    assert!(!scene.desk(|d| d.kept.send_with_modifier));
}

#[gpui::test]
fn changes_and_preview_toolbars_edit_the_open_project_without_changing_window_defaults(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::beside(cx, Head::default());
    settings(&mut scene);
    scene.press("project-diffs-yes");
    scene.keys("escape");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r,Request::Diffs{files,..} if files.iter().any(|f| f.path=="b.rs")))
    );
    assert!(!scene.desk(|d| d.kept.panel.row));
    scene.press("in-a-row");
    scene.press("in-a-row");
    assert!(!scene.desk(|d| d.kept.panel.row));
    drop(scene);

    let mut files = files::Files::open(cx);
    settings(&mut files);
    files.press("project-preview-no");
    files.keys("escape");
    files.link("notes.md");
    assert!(files.sees("paper-editor"));
    files.press("paper-drawn");
    assert!(files.sees("part-1"));
    files.press("paper-text");
    assert!(files.sees("paper-editor"));
    assert!(!files.desk(|d| d.kept.panel.source));
}
