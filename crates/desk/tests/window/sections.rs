//! Manual sections use real sidebar clicks, keyboard activation and pointer
//! drags. A move must never watch or send to a different conversation.
use super::*;

fn arrange(scene: &mut Scene, id: &'static str) {
    scene.frame(240);
    scene.press_right(id);
    scene.press("arrange-thread");
    assert!(scene.sees("popup: row"));
}

fn order(scene: &Scene) -> Vec<String> {
    scene.desk(|d| {
        d.order()
            .into_iter()
            .map(|at| d.rows()[at].chat.clone())
            .collect()
    })
}

fn drag(scene: &mut Scene, from: &'static str, to: &'static str) {
    scene.frame(240);
    let at = scene.cx.debug_bounds(from).unwrap().center();
    let end = scene.cx.debug_bounds(to).unwrap().center();
    let left = gpui::MouseButton::Left;
    scene.cx.simulate_mouse_down(at, left, Modifiers::default());
    for x in [9., 14.] {
        scene.cx.simulate_mouse_move(
            gpui::point(at.x + gpui::px(x), at.y),
            Some(left),
            Modifiers::default(),
        );
        scene.cx.run_until_parked();
    }
    scene
        .cx
        .simulate_mouse_move(end, Some(left), Modifiers::default());
    scene.cx.run_until_parked();
    scene.cx.simulate_mouse_up(end, left, Modifiers::default());
    scene.frame(240);
}

#[gpui::test]
fn dragged_threads_and_sections_keep_the_original_field_and_selection(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.adapter(true);
    scene.write("in the original thread");
    arrange(&mut scene, "row-b");
    scene.write("Shop");
    scene.press("line-0");
    scene.frame(240);
    assert_eq!(order(&scene), ["b", "a", "c"]);
    assert!(scene.sees("head-Section(1)"));
    drag(&mut scene, "row-c", "head-Section(1)");
    assert_eq!(order(&scene), ["b", "c", "a"]);
    drag(&mut scene, "row-b", "row-c");
    assert_eq!(order(&scene), ["c", "b", "a"]);
    scene.press("head-Section(1)");
    scene.frame(240);
    assert_eq!(order(&scene), ["a"]);
    scene.press("head-Section(1)");
    scene.frame(240);
    arrange(&mut scene, "row-a");
    scene.write("Site");
    scene.keys("enter");
    scene.frame(240);
    drag(&mut scene, "head-Section(2)", "head-Section(1)");
    assert_eq!(order(&scene), ["a", "c", "b"]);
    scene.press("section-actions-1");
    scene.write("Receipts");
    scene.keys("enter");
    scene.frame(240);
    assert!(scene.model(|m| m.menu.is_none()));
    assert_eq!(scene.control("Receipts")["aria"]["expanded"], true);
    assert_eq!(scene.field(), "in the original thread");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert!(!scene.asked().iter().any(|r| matches!(
        r,
        Request::Watch { .. }
            | Request::WatchFrom { .. }
            | Request::CloseIf { .. }
            | Request::Close { .. }
            | Request::Pin { .. }
            | Request::Send { .. }
    )));
    drag(&mut scene, "row-c", "head-Threads");
    assert_eq!(order(&scene), ["a", "b", "c"]);
    scene.press("row-b");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
}

#[gpui::test]
fn a_previous_grouping_and_manually_arranged_rows_survive_a_restart(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("window.json");
    let rows = || ["a", "b", "c"].map(|id| row(id, 1, Status::Idle)).to_vec();
    let mut scene = Scene::new(cx, Some(file.clone()), rows());
    scene
        .cx
        .simulate_resize(gpui::size(gpui::px(1120.), gpui::px(1120.)));
    scene.adapter(true);
    scene.press("look-of-list");
    scene.press("look-all");
    scene.press("group-1");
    scene.keys("escape");
    scene.frame(240);
    assert!(scene.sees("head-Recent"));
    arrange(&mut scene, "row-a");
    scene.press("line-0");
    arrange(&mut scene, "row-b");
    scene.spoken_click("Move up");
    assert_eq!(order(&scene), ["b", "a", "c"]);
    arrange(&mut scene, "row-c");
    scene.write("Shop");
    scene.keys("enter");
    scene.frame(600);
    assert_eq!(order(&scene), ["c", "b", "a"]);
    arrange(&mut scene, "row-b");
    scene.spoken_click("Restore grouping");
    scene.frame(600);
    assert!(scene.sees("head-Recent"));
    assert_eq!(order(&scene), ["a", "b", "c"]);
    let mut again = Scene::new(cx, Some(file), rows());
    again.adapter(true);
    assert_eq!(order(&again), ["a", "b", "c"]);
    arrange(&mut again, "row-a");
    again.spoken_click("Use manual order");
    again.frame(240);
    assert_eq!(order(&again), ["c", "b", "a"]);
    again.press_right("head-Section(1)");
    again.spoken_click("Ungroup threads");
    again.frame(240);
    assert!(!again.sees("head-Section(1)"));
    assert_eq!(order(&again), ["c", "b", "a"]);
}
