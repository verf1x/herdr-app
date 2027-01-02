//! The smallest supported window at the largest content scale.
use super::*;
use gpui::{px, size};

fn shrink(scene: &mut Scene) {
    scene.cx.simulate_resize(size(px(560.), px(420.)));
    scene.cx.update(|window, cx| {
        cx.set_reduce_motion(true);
        window.set_content_zoom(3., cx);
    });
    scene.frame(30);
}

fn at(scene: &mut Scene, control: &'static str) -> gpui::Bounds<gpui::Pixels> {
    let b = scene
        .cx
        .debug_bounds(control)
        .unwrap_or_else(|| panic!("missing {control}"));
    let room = scene.cx.update(|w, _| w.viewport_size());
    assert!(
        b.top() >= px(0.)
            && b.left() >= px(0.)
            && b.bottom() <= room.height
            && b.right() <= room.width
            && b.size.height > px(0.),
        "{control} {b:?} in {room:?}"
    );
    b
}

fn click(scene: &mut Scene, control: &'static str) {
    let b = at(scene, control);
    let zoom = scene.cx.update(|w, _| w.content_zoom());
    scene
        .cx
        .simulate_click(b.center().map(|p| p * zoom), Modifiers::default());
    scene.frame(30);
}

#[gpui::test]
fn search_keeps_the_keyboard_choice_clickable_during_zoom(cx: &mut TestAppContext) {
    for while_open in [false, true] {
        let rows = (1..=60)
            .map(|i| row(&format!("shop{i}"), i, Status::Idle))
            .collect();
        let mut scene = Scene::new(cx, None, rows);
        if !while_open {
            shrink(&mut scene);
        }
        scene.keys("cmd-k up");
        if while_open {
            shrink(&mut scene);
        }
        scene.frame(30);
        let title = scene.cx.debug_bounds("found-title-59").unwrap();
        assert!(title.size.width > px(28.), "{title:?}");
        click(&mut scene, "found-59");
        assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("shop1".into()));
    }
}

#[gpui::test]
fn a_zoomed_rename_stays_in_reach_and_returns_the_draft(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.press("row-a");
    scene.write("draft");
    shrink(&mut scene);
    scene.keys("f2");
    click(&mut scene, "rename-field");
    scene.keys("escape");
    scene.write("!");
    assert_eq!(scene.field(), "draft!");
}

#[gpui::test]
fn a_zoomed_settings_form_keeps_its_last_tab_stop_visible(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    shrink(&mut scene);
    scene.adapter(true);
    scene.keys("cmd-, shift-tab");
    scene.frame(30);
    assert_eq!(
        scene.focused_control()["label"],
        "External editor · Sublime Text"
    );
    click(&mut scene, "editor-sublime");
    assert_eq!(
        scene.control("External editor · Sublime Text")["aria"]["toggled"],
        "True"
    );
}

#[gpui::test]
fn the_zoomed_shortcut_sheet_switches_both_ways(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.press("row-a");
    scene.write("draft");
    scene.adapter(true);
    shrink(&mut scene);
    shortcuts::help(&mut scene);
    click(&mut scene, "sheet-all");
    scene.control("Back");
    click(&mut scene, "sheet-all");
    scene.control("All keys of Herdr");
    scene.keys("escape");
    scene.write("!");
    assert_eq!(scene.field(), "draft!");
}

#[gpui::test]
fn remapping_a_shortcut_in_a_zoomed_window_preserves_the_draft(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("keys.json");
    client::create_private(&file, b"{}").unwrap();
    let mut scene = shortcuts::editor(cx, &file);
    shrink(&mut scene);
    scene.write("new thread");
    click(&mut scene, "shortcut-new");
    click(&mut scene, "shortcut-add");
    scene.keys("f9");
    scene.keys("tab shift-tab");
    click(&mut scene, "shortcut-save");
    scene.keys("escape");
    scene.write("!");
    assert_eq!(scene.field(), "private draft!");
    let read: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(read["f9"], "new");
}

#[gpui::test]
fn spoken_list_actions_open_settings_in_a_narrow_window_without_the_pointer(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::new(cx, None, vec![]);
    scene.write("draft");
    scene.adapter(true);
    scene.control("Settings");
    shrink(&mut scene);
    assert!(
        !scene
            .tree()
            .iter()
            .any(|n| n["aria"]["label"] == "Settings")
    );
    let pointer = scene.cx.update(|window, _| window.mouse_position());
    scene.spoken_click("Show the list");
    scene.spoken_click("Settings");
    assert_eq!(
        scene.control("Search settings")["aria"]["role"],
        "SearchInput"
    );
    scene.keys("tab tab");
    assert_eq!(scene.focused_control()["label"], "Search settings");
    // The drawer remains underneath the modal. Its button is now stale.
    scene.spoken_click("Hide the list");
    assert_eq!(scene.focused_control()["label"], "Search settings");
    scene.keys("escape");
    scene.spoken_click("Hide the list");
    scene.control("Show the list");
    assert_eq!(
        scene.cx.update(|window, _| window.mouse_position()),
        pointer
    );
    scene.write("!");
    assert_eq!(scene.field(), "draft!");
}

#[gpui::test]
fn the_thread_list_covers_a_narrow_window_only_on_request(cx: &mut TestAppContext) {
    for saved_hidden in [false, true] {
        let mut scene = Scene::three(cx);
        if saved_hidden {
            scene.keys("cmd-b");
        }
        scene.write("draft");
        shrink(&mut scene);
        assert!(scene.sees("show-list"));
        click(&mut scene, "show-list");
        assert!(scene.sees("search"));
        scene.keys("x enter escape");
        assert!(scene.sees("show-list"));
        assert!(
            scene
                .asked()
                .iter()
                .all(|r| !matches!(r, Request::Send { .. } | Request::Stop { .. }))
        );
        scene.write("!");
        assert_eq!(scene.field(), "draft!");
        scene.keys("cmd-b cmd-w cmd-w");
        assert!(scene.sees("show-list"));
        assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
        assert!(scene.asked().iter().all(|r| r.closing().is_none()));
        scene.keys("cmd-b");
        click(&mut scene, "hide-list");
        assert!(scene.sees("show-list"));
        scene.write("?");
        assert_eq!(scene.field(), "draft!?");
        scene.keys("cmd-b");
        scene.cx.simulate_resize(size(px(840.), px(630.)));
        scene.frame(30);
        scene.cx.simulate_event(gpui::ScrollEvent {
            position: gpui::point(px(300.), px(360.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-2_000.))),
            ..Default::default()
        });
        scene.frame(30);
        click(&mut scene, "row-c");
        assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("c".into()));
        assert!(scene.sees("show-list"));
        scene.keys("cmd-b");
        scene
            .cx
            .update(|window, cx| window.set_content_zoom(1., cx));
        scene.frame(30);
        assert_eq!(scene.desk(|d| d.kept.list_hidden), saved_hidden);
        assert_eq!(scene.sees("show-list"), saved_hidden);
        scene.go(Page::Chat("a".into()));
        assert_eq!(scene.field(), "draft!?");
    }
}

#[gpui::test]
fn the_send_button_always_stays_in_the_narrow_window(cx: &mut TestAppContext) {
    for zoom in [2., 2.5, 3.] {
        let mut scene = Scene::three(cx);
        scene.write("draft");
        shrink(&mut scene);
        scene
            .cx
            .update(|window, cx| window.set_content_zoom(zoom, cx));
        scene.frame(30);
        assert!(at(&mut scene, "field: lit").top() >= px(44.));
        click(&mut scene, "send");
        assert_eq!(
            scene
                .asked()
                .iter()
                .filter(|r| matches!(r, Request::Send { .. }))
                .count(),
            1
        );
    }
}

#[gpui::test]
fn the_zoomed_list_keeps_its_look_and_limits_forms_in_reach(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.hear(plans(20., false));
    shrink(&mut scene);
    scene.adapter(true);
    scene.keys("cmd-b");
    click(&mut scene, "look-of-list");
    scene.keys("shift-tab");
    assert_eq!(scene.focused_control()["label"], "Reset");
    click(&mut scene, "look-reset");
    scene.keys("escape");
    click(&mut scene, "limits-line");
    click(&mut scene, "limits-again");
    assert!(scene.desk(|d| d.kept.limits_again));
    scene.keys("escape escape");
    scene.write("draft");
    assert_eq!(scene.field(), "draft");
}

#[gpui::test]
fn the_last_project_in_the_zoomed_picker_opens_under_the_mouse(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.hear(vec![Word::News(News::Projects(Projects {
        used: (0..20)
            .map(|i| (format!("/w/site{i:02}"), feed::now()))
            .collect(),
        ..Projects::default()
    }))]);
    scene.go(Page::New);
    shrink(&mut scene);
    assert!(at(&mut scene, "field: lit").top() >= px(44.));
    click(&mut scene, "folder");
    scene.write("site");
    scene.keys("up up");
    scene.frame(30);
    click(&mut scene, "line-19");
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), "/w/site19");
}
