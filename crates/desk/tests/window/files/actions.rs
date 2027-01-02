//! Menu actions in private test windows. No test launches an app or writes to
//! the system clipboard or the person's Downloads folder.
use super::*;
use gpui::ClipboardEntry;
use std::path::Path;

fn text(files: &Files) -> String {
    files
        .cx
        .read_from_clipboard()
        .and_then(|i| i.text())
        .unwrap()
}

fn path(files: &Files) -> PathBuf {
    let board = files.cx.read_from_clipboard().unwrap();
    let [ClipboardEntry::ExternalPaths(paths)] = board.entries() else {
        panic!("expected a file")
    };
    assert_eq!(paths.paths().len(), 1);
    paths.paths()[0].clone()
}

#[gpui::test]
fn a_saved_edit_moves_without_overwriting_then_leaves_an_empty_folder(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_owned();
    let out = root.join("out");
    fs::create_dir(&out).unwrap();
    fs::write(root.join("a.txt"), "first").unwrap();
    fs::write(root.join("b.txt"), "keep").unwrap();
    let mut files = Files::on(cx, dir, None);
    files.keys("cmd-shift-e");
    files.press("leaf-1");
    files.press("paper-body");
    files.keys("cmd-up");
    files.write("edited ");
    files.keys("cmd-s");
    files.press("paper-back");
    assert_eq!(files.on_disk("a.txt"), "edited first");

    // The destination folder expands after the move. Its child is now row 1.
    files.press("manage-entry-1");
    files.keys("cmd-a");
    files.write("out/saved.txt");
    files.press("move-entry");
    assert!(!files.sees("move-entry"));
    assert!(!root.join("a.txt").try_exists().unwrap());
    assert_eq!(files.on_disk("out/saved.txt"), "edited first");
    assert_eq!(files.on_disk("b.txt"), "keep");

    files.press("manage-entry-1");
    files.keys("cmd-a");
    files.write("b.txt");
    files.press("move-entry");
    assert!(files.sees("move-entry"));
    assert_eq!(files.on_disk("out/saved.txt"), "edited first");
    assert_eq!(files.on_disk("b.txt"), "keep");
    files.press("cancel-entry");

    files.press("manage-entry-1");
    files.press("delete-entry");
    assert_eq!(files.on_disk("out/saved.txt"), "edited first");
    files.press("confirm-delete-entry");
    assert!(fs::read_dir(&out).unwrap().next().is_none());
    assert_eq!(files.on_disk("b.txt"), "keep");

    files.press("manage-entry-0");
    files.press("delete-entry");
    assert!(out.is_dir());
    files.press("confirm-delete-entry");
    assert!(!out.try_exists().unwrap());
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    assert_eq!(files.on_disk("b.txt"), "keep");
    assert!(files.sees("leaf-0") && !files.sees("leaf-1"));
}

#[gpui::test]
fn the_tree_copies_a_folder_a_file_or_just_the_name(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.press_right("leaf-0");
    assert!(
        !files.sees("asset-download") && !files.sees("asset-save") && !files.sees("asset-with")
    );
    files.press("asset-file");
    assert_eq!(path(&files), Path::new(&files.root).join("src"));
    files.press_right("leaf-1");
    assert!(!files.sees("asset-text"));
    files.press("asset-file");
    assert_eq!(path(&files), Path::new(&files.root).join("notes.md"));
    files.press_right("leaf-1");
    files.press("asset-relative");
    assert_eq!(text(&files), "notes.md");
    files.press_right("leaf-1");
    files.press("asset-here");
    assert!(files.sees("part-1"));
    files.press("paper-more");
    assert!(!files.sees("asset-here"));
    files.press("asset-text");
    assert_eq!(text(&files), files.on_disk("notes.md"));
}

#[gpui::test]
fn copying_the_contents_takes_unsaved_edits_but_not_partial_files(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.cart();
    files.press("paper-body");
    files.keys("cmd-up");
    files.write("// shop\n");
    files.press_right("paper-name");
    files.press("asset-text");
    assert_eq!(text(&files), format!("// shop\n{CART}"));
    assert_eq!(files.on_disk("src/cart.rs"), CART);
    files.write_out("sale.txt", &"cart\n".repeat(450_000));
    files.link("sale.txt");
    assert!(files.sees("paper-bar"));
    files.press("paper-more");
    assert!(files.sees("asset-file") && !files.sees("asset-text"));
}

#[gpui::test]
fn the_original_pixels_are_separate_from_a_file_and_its_path(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let name = Path::new(&files.root).join("shop's price #1%.png");
    image::RgbaImage::from_pixel(1203, 282, image::Rgba([144, 32, 12, 105]))
        .save(&name)
        .unwrap();
    files.link(name.to_str().unwrap());
    files.press_right("paper-picture");
    files.press("asset-image");
    let board = files.cx.read_from_clipboard().unwrap();
    let [ClipboardEntry::Image(img)] = board.entries() else {
        panic!("expected pixels")
    };
    assert_eq!(img.bytes, fs::read(&name).unwrap());
    let rgba = image::load_from_memory(&img.bytes).unwrap().to_rgba8();
    assert_eq!(rgba.dimensions(), (1203, 282));
    assert_eq!(rgba.get_pixel(1121, 111).0, [144, 32, 12, 105]);
    files.press("paper-more");
    files.press("asset-file");
    assert_eq!(path(&files), name);
    files.press("paper-more");
    files.press("asset-path");
    assert_eq!(text(&files), name.to_str().unwrap());
    files.press("paper-more");
    files.press("asset-browser");
    assert_eq!(
        files.cx.opened_url(),
        Some(crate::host_url(name.to_str().unwrap(), ""))
    );
}

#[gpui::test]
fn a_saved_copy_and_its_notice_keep_the_file_chosen_before_switching(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let target = TempDir::new().unwrap();
    let other = shop();
    files.cart();
    let original = target.path().join("fruit.rs");
    fs::write(&original, "first").unwrap();
    let copied = target.path().join("fruit (1).rs");
    files.press("paper-more");
    files.press("asset-save");
    assert!(files.cx.did_prompt_for_new_path());
    files.threads(&[&other]);
    files.go(Page::Chat("f0".into()));
    files
        .cx
        .simulate_new_path_selection(|_| Some(original.clone()));
    files.cx.run_until_parked();
    assert_eq!(fs::read_to_string(original).unwrap(), "first");
    assert_eq!(fs::read_to_string(&copied).unwrap(), CART);
    let saved = files
        .model(|m| {
            m.notice()
                .map(|n| (n.title.clone().unwrap(), n.body.clone()))
        })
        .unwrap();
    assert_eq!(saved.1, copied.display().to_string());
    let button = if cfg!(target_os = "macos") {
        "notice: Copy saved · Show in Finder"
    } else if cfg!(windows) || std::env::var_os("WSL_INTEROP").is_some() {
        "notice: Copy saved · Show in Explorer"
    } else {
        "notice: Copy saved · Show in the file manager"
    };
    files.press(button);
    assert_eq!(
        files.cx.opened_url(),
        Some(format!("reveal {}", copied.display()))
    );
}

#[gpui::test]
fn cancelled_save_and_disappearing_file_leave_the_panel_alone(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let copy = TempDir::new().unwrap();
    files.press_right("leaf-1");
    files.press("asset-save");
    files.cx.simulate_new_path_selection(|_| None);
    files.cx.run_until_parked();
    assert!(files.model(|m| m.notice().is_none()));
    files.press_right("leaf-1");
    files.press("asset-save");
    fs::remove_file(format!("{}/notes.md", files.root)).unwrap();
    let next = copy.path().join("notes.md");
    files.cx.simulate_new_path_selection(|_| Some(next.clone()));
    files.cx.run_until_parked();
    assert!(!next.exists() && files.model(|m| m.notice().is_some()));
    assert!(files.sees("files") && !files.sees("paper-body"));
}

#[gpui::test]
fn quick_download_keeps_the_existing_copy(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.wide();
    files.cart();
    let downloads = Path::new(&files.root).join("src/Downloads");
    fs::create_dir(&downloads).unwrap();
    fs::write(downloads.join("cart.rs"), "first").unwrap();
    files.press("paper-download");
    assert_eq!(
        fs::read_to_string(downloads.join("cart.rs")).unwrap(),
        "first"
    );
    assert_eq!(
        fs::read_to_string(downloads.join("cart (1).rs")).unwrap(),
        CART
    );
}

#[gpui::test]
fn choosing_an_application_can_be_cancelled_before_opening(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.press_right("leaf-1");
    files.press("asset-with");
    assert!(files.sees("asset-launch") && files.cx.opened_url().is_none());
    files.keys("escape");
    assert!(!files.sees("asset-launch") && files.cx.opened_url().is_none());
    files.press_right("leaf-1");
    files.press("asset-with");
    files.press("asset-launch");
    assert_eq!(
        files.cx.opened_url(),
        Some(format!(
            "open {}",
            crate::host_path(&format!("{}/notes.md", files.root))
        ))
    );
}

#[gpui::test]
fn the_copy_shortcut_uses_the_picture_but_leaves_text_to_the_editor(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="71" height="43"><rect width="20" height="5" fill="red"/></svg>"#;
    files.write_out("mark.svg", svg);
    files.link("mark.svg");
    files.press("paper-picture");
    files.keys("cmd-c");
    let board = files.cx.read_from_clipboard().unwrap();
    let [ClipboardEntry::Image(img)] = board.entries() else {
        panic!("expected pixels")
    };
    let rgba = image::load_from_memory(&img.bytes).unwrap().to_rgba8();
    assert_eq!(rgba.dimensions(), (71, 43));
    assert_eq!(rgba.get_pixel(69, 41).0, [0, 0, 0, 0]);
    files.press("paper-text");
    files.press("paper-body");
    files.keys("cmd-a cmd-c");
    assert_eq!(text(&files), svg);
}

#[gpui::test]
fn the_title_can_go_to_the_draft_and_open_again_without_sending(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.press("leaf-1");
    assert!(files.sees("part-1"));
    // Let the draft finish sliding into the narrower column before the drop.
    files.frame(190);
    files.drag("paper-name", "send");
    files.press("paper-back");
    files.press_right("file: notes.md");
    files.press("asset-relative");
    assert_eq!(text(&files), "notes.md");
    assert!(!files.sees("part-1"));
    files.press("file: notes.md");
    assert!(files.sees("part-1"));
    files.press("paper-back");
    files.press("off-0");
    assert!(!files.sees("file: notes.md") && !files.sees("part-1"));
}

#[gpui::test]
fn a_picture_on_the_draft_has_a_separate_remove_button(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let name = Path::new(&files.root).join("cover.png");
    image::RgbaImage::from_pixel(100, 50, image::Rgba([8, 17, 26, 187]))
        .save(&name)
        .unwrap();
    files.press("attach");
    files
        .cx
        .simulate_path_prompt_response(|_| Some(vec![name.clone()]));
    files.cx.run_until_parked();
    let bounds = files.cx.debug_bounds("picture: cover.png").unwrap();
    assert_eq!(bounds.size, gpui::size(px(56.), px(56.)));
    assert_eq!(files.cx.debug_bounds("off-0").unwrap().size.width, px(16.));
    files.press_right("picture: cover.png");
    files.press("asset-file");
    assert_eq!(path(&files), name);
    files.press("picture: cover.png");
    assert!(files.sees("paper-picture"));
    files.press("paper-back");
    files.press("off-0");
    assert!(!files.sees("paper-picture") && !files.sees("picture: cover.png"));
}

#[gpui::test]
fn a_folder_beyond_the_tree_keeps_its_entries_and_menu(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let other = TempDir::new().unwrap();
    let file = other.path().join("shop.txt");
    fs::write(&file, "shop").unwrap();
    files.link(other.path().to_str().unwrap());
    files.press_right("entry-0");
    assert!(!files.sees("asset-relative"));
    files.press("asset-file");
    assert_eq!(path(&files), file);
    files.press_right("entry-0");
    files.press("asset-here");
    assert!(files.sees("paper-body"));
    files.press("paper-back");
    assert!(files.sees("entry-0"));
}

#[gpui::test]
fn an_application_picker_checks_the_file_again_before_opening(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.press_right("leaf-1");
    files.press("asset-with");
    fs::remove_file(format!("{}/notes.md", files.root)).unwrap();
    files.press("asset-launch");
    assert!(files.cx.opened_url().is_none());
    assert!(files.sees("leaf-0"));
}

#[gpui::test]
fn the_shortcut_in_a_sound_player_copies_the_actual_file(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.write_out("price.mp3", "\0sound");
    files.link("price.mp3");
    files.wait("play");
    files.keys("cmd-c");
    assert_eq!(path(&files), Path::new(&files.root).join("price.mp3"));
    assert!(files.sees("play"));
}

#[gpui::test]
fn the_folder_title_can_be_dragged_but_a_missing_file_cannot(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let home = TempDir::new().unwrap();
    let folder = home.path().join("shop");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("orders.txt"), "cart").unwrap();
    files.link(folder.to_str().unwrap());
    assert!(files.sees("entry-0"));
    files.frame(190);
    files.drag("paper-name", "send");
    assert!(files.sees("file: shop"));
    files.press_right("file: shop");
    files.press("asset-file");
    assert_eq!(path(&files), folder);
    files.press("off-0");
    files.link("src/cart.rs");
    fs::remove_file(Path::new(&files.root).join("src/cart.rs")).unwrap();
    files.moved();
    files.drag("paper-name", "send");
    assert!(!files.sees("file: cart.rs"));
}
#[gpui::test]
fn a_failed_file_action_keeps_the_editor_and_the_keyboard(cx: &mut TestAppContext) {
    for verb in ["asset-file", "asset-save", "asset-with"] {
        let mut files = Files::open(cx);
        files.cart();
        files.press("paper-body");
        files.keys("cmd-end");
        files.write("shop");
        files.press("paper-more");
        if verb == "asset-save" {
            files.press(verb);
        } else if verb == "asset-with" {
            files.press(verb);
            assert!(files.sees("asset-launch"));
        }
        fs::remove_file(Path::new(&files.root).join("src/cart.rs")).unwrap();
        match verb {
            "asset-save" => {
                let target = Path::new(&files.root).join("copy.rs");
                files
                    .cx
                    .simulate_new_path_selection(|_| Some(target.clone()));
                files.cx.run_until_parked();
                assert!(!target.exists());
            }
            "asset-with" => files.press("asset-launch"),
            _ => files.press(verb),
        }
        assert!(files.model(|m| m.notice().is_some()), "{verb}");
        assert!(files.sees("paper-body") && !files.sees("asset-launch"));
        files.press("paper-body");
        files.keys("cmd-a");
        files.write("new order");
        files.keys("cmd-a cmd-c");
        assert_eq!(text(&files), "new order", "{verb}");
    }
}

fn select_editor(files: &mut Files, editor: &'static str) {
    files.press("preferences");
    files.press("search-settings");
    files.write("редактор");
    assert!(
        files.sees("editor-system") && files.sees("editor-cursor") && files.sees("editor-sublime")
    );
    files.press(editor);
    files.keys("escape");
    files.pass(550);
}

#[gpui::test]
fn the_editor_choice_survives_restart_and_only_a_file_press_launches_it(cx: &mut TestAppContext) {
    let temp = TempDir::new().unwrap();
    let profile = temp.path().join("window.json");
    let mut files = Files::on(cx, shop(), Some(profile.clone()));
    files.keys("cmd-shift-e");
    files.press_right("leaf-1");
    assert!(files.sees("asset-outside") && files.sees("asset-with"));
    assert!(!files.sees("asset-editor-zed"));
    files.keys("escape");
    crate::reading::option(&mut files, "panel file", "settings-panel-files");
    select_editor(&mut files, "editor-zed");
    assert!(files.cx.opened_url().is_none());
    drop(files);
    let mut files = Files::on(cx, shop(), Some(profile));
    if !files.sees("leaf-1") {
        files.keys("cmd-shift-e");
    }
    files.press_right("leaf-0");
    assert!(!files.sees("asset-editor-zed"));
    files.keys("escape");
    files.press_right("leaf-1");
    assert!(
        files.sees("asset-editor-zed") && files.sees("asset-outside") && files.sees("asset-with")
    );
    assert!(files.cx.opened_url().is_none());
    files.press("asset-editor-zed");
    assert_eq!(
        files.cx.opened_url(),
        Some(format!(
            "open {}",
            crate::host_path(&format!("{}/notes.md", files.root))
        ))
    );
    select_editor(&mut files, "editor-system");
    files.press_right("leaf-1");
    assert!(
        !files.sees("asset-editor-zed") && files.sees("asset-outside") && files.sees("asset-with")
    );
}

#[gpui::test]
fn a_file_removed_under_the_editor_menu_never_starts_an_app(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    select_editor(&mut files, "editor-code");
    files.press_right("leaf-1");
    fs::remove_file(Path::new(&files.root).join("notes.md")).unwrap();
    files.press("asset-editor-code");
    assert!(files.cx.opened_url().is_none());
    assert!(files.model(|m| m.notice().is_some()));
}
