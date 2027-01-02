use super::*;
use std::fs;
use std::time::{Duration, SystemTime};

#[gpui::test]
fn old_preview_cleanup_needs_an_explicit_confirmation_and_keeps_turns_and_the_draft(
    cx: &mut TestAppContext,
) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let cache = root.join("view/0123456789abcdef");
    fs::create_dir_all(&cache).unwrap();
    let image = cache.join("film.png");
    fs::write(&image, b"still").unwrap();
    for path in [&image, &cache] {
        let mut options = fs::File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.access_mode(0x100).custom_flags(0x02000000);
        }
        options
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(2 * 86_400))
            .unwrap();
    }
    fs::create_dir(root.join("turns")).unwrap();
    let snapshot = root.join("turns/shop.sqlite");
    fs::write(&snapshot, b"undo").unwrap();
    let mut scene = Scene::new(
        cx,
        Some(root.join("window.json")),
        vec![row("a", 1, Status::Idle)],
    );
    scene.write("draft");
    scene.adapter(true);
    scene.press("preferences");
    scene.press("settings-storage");
    assert_eq!(over(&scene), Some("storage"));
    assert_eq!(
        scene.control("Turn snapshots · 4 B")["aria"]["role"],
        "Label"
    );
    assert!(scene.sees("storage-old") && scene.sees("storage-attachments"));
    assert!(!scene.sees("storage-clear-update"));
    scene.press("storage-clear-previews");
    assert!(scene.sees("storage-cancel") && image.is_file());
    scene.keys("escape");
    assert!(image.is_file() && over(&scene).is_none());
    scene.press("preferences");
    scene.spoken_click("Storage");
    assert!(!scene.sees("storage-confirm"));
    scene.spoken_click("Clear old previews");
    scene.press("storage-cancel");
    assert!(image.is_file());
    scene.press("storage-clear-previews");
    scene.press("storage-confirm");
    assert!(!image.exists() && !scene.sees("storage-clear-previews"));
    assert_eq!(fs::read(snapshot).unwrap(), b"undo");
    scene.press("storage-reload");
    scene.press("storage-close");
    assert_eq!(scene.field(), "draft");
}
