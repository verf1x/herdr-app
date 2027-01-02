//! These tests never invoke a system screenshot tool or a real clipboard.
use super::*;
use gpui::{MouseButton, point};

fn setup(cx: &mut TestAppContext) -> (Scene, tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shop.png");
    image::RgbaImage::from_pixel(320, 200, image::Rgba([36, 58, 136, 255]))
        .save(&path)
        .unwrap();
    let mut scene = Scene::new(
        cx,
        Some(dir.path().join("window.json")),
        vec![row("a", 1, Status::Idle), row("b", 2, Status::Idle)],
    );
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.write("Here ");
    scene.press("attach");
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec![dir.path().join("notes.md"), path.clone()]));
    scene.cx.run_until_parked();
    assert!(scene.sees("mark-picture-1"));
    (scene, dir, path)
}

fn drag(scene: &mut Scene, from: (f32, f32), to: (f32, f32)) {
    let area = scene.cx.debug_bounds("picture-paper").unwrap();
    let at = |(x, y)| area.origin + point(area.size.width * x, area.size.height * y);
    let button = MouseButton::Left;
    let mods = Modifiers::default();
    scene.cx.simulate_mouse_down(at(from), button, mods);
    scene.cx.simulate_mouse_move(at(to), button, mods);
    scene.cx.simulate_mouse_up(at(to), button, mods);
    scene.cx.run_until_parked();
}

fn attached(scene: &Scene) -> Vec<String> {
    scene
        .shell
        .read_with(&scene.cx, |s, cx| s.composer.read(cx).draft(cx).files)
}

#[gpui::test]
fn the_marked_copy_replaces_just_one_file_and_its_inline_link_on_explicit_send(
    cx: &mut TestAppContext,
) {
    let (mut scene, dir, path) = setup(cx);
    let source = std::fs::read(&path).unwrap();
    let files = attached(&scene);
    scene.press("insert-reference");
    scene.write("shop.png");
    scene.press("found-0");
    // Lay out the compact chip before targeting the pencil above the field.
    // The full temporary path can wrap before the chip is measured.
    scene.frame(20);
    assert_eq!(over(&scene), None);
    assert_eq!(scene.field(), format!("Here @{} ", files[1]));
    assert!(scene.sees("inline: shop.png"));
    scene.press("mark-picture-1");
    assert_eq!(over(&scene), Some("picture-editor"));
    assert!(scene.sees("picture-count-0"));
    drag(&mut scene, (0.2, 0.5), (0.85, 0.5));
    assert!(scene.sees("picture-count-1"));
    scene.press("picture-box");
    drag(&mut scene, (0.8, 0.8), (0.1, 0.1));
    assert!(scene.sees("picture-count-2"));
    scene.press("picture-undo");
    assert!(scene.sees("picture-count-1"));
    assert_eq!(files, attached(&scene));
    assert!(!dir.path().join("pasted").exists());
    scene.press("picture-accept");
    assert!(!scene.sees("picture-editor"));
    assert!(scene.sent().is_empty());
    let current = attached(&scene);
    assert_eq!(current.len(), 2);
    assert_eq!(current[0], files[0]);
    assert!(PathBuf::from(&current[1]).starts_with(dir.path().join("pasted")));
    assert_eq!(std::fs::read(path).unwrap(), source);
    let marked = image::open(&current[1]).unwrap().into_rgba8();
    assert_eq!(marked.dimensions(), (320, 200));
    assert_eq!(marked[(90, 100)].0, [232, 35, 70, 255]);
    assert_eq!(marked[(32, 40)].0, [36, 58, 136, 255]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&current[1]).unwrap().permissions().mode() & 0o077,
            0
        );
    }
    let text = scene.field();
    assert_eq!(text, format!("Here @{} ", current[1]));
    scene.keys("enter");
    let requests = scene.asked();
    let sent = requests
        .iter()
        .find_map(|r| {
            if let Request::Send { message, .. } = r {
                Some(message)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(sent.text, text.trim_end());
    assert_eq!(sent.files, current);
}

#[gpui::test]
fn escape_switches_and_dismissal_keep_the_original_and_no_other_draft_gets_a_picture(
    cx: &mut TestAppContext,
) {
    let (mut scene, dir, path) = setup(cx);
    let original = attached(&scene);
    assert!(scene.sees("pick-window"));
    // The test platform refuses a real picker and does not read the clipboard.
    scene
        .cx
        .write_to_clipboard(gpui::ClipboardItem::new_string("elsewhere".into()));
    scene.press("pick-window");
    assert_eq!(attached(&scene), original);
    assert_eq!(scene.field(), "Here ");
    for closing in ["escape", "picture-cancel"] {
        scene.press("mark-picture-1");
        scene.press("picture-box");
        drag(&mut scene, (0.15, 0.15), (0.83, 0.84));
        assert!(scene.sees("picture-count-1"));
        if closing == "escape" {
            scene.keys("escape")
        } else {
            scene.press(closing)
        }
        assert!(!scene.sees("picture-editor"));
        assert_eq!(attached(&scene), original);
    }
    scene.press("mark-picture-1");
    drag(&mut scene, (0.2, 0.1), (0.71, 0.9));
    scene.go(Page::Chat("b".into()));
    scene.tell("b", Head::default());
    if scene.sees("picture-accept") {
        scene.press("picture-accept")
    }
    assert!(attached(&scene).is_empty());
    assert!(scene.sent().is_empty());
    scene.go(Page::Chat("a".into()));
    scene.frame(200);
    assert_eq!(attached(&scene), original);
    assert!(!dir.path().join("pasted").exists());
    std::fs::write(path, b"broken").unwrap();
    scene.press("mark-picture-1");
    assert!(!scene.sees("picture-editor"));
    assert_eq!(attached(&scene), original);
}
