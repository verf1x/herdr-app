//! The files of the checkout beside the conversation, on a real folder.

mod actions;
pub(super) mod links;
mod markdown;
mod merge;

use super::*;
use desk::{Note, Tab};
use gpui::{ScrollDelta, ScrollEvent, px};
use std::fs;
use tempfile::TempDir;

const CART: &str = "fn total() {\n    one();\n    two();\n}\n";

/// A window with a thread that works in a folder of its own.
pub(super) struct Files {
    pub(super) scene: Scene,
    pub(super) root: String,
    _shop: TempDir,
}

impl std::ops::Deref for Files {
    type Target = Scene;
    fn deref(&self) -> &Scene {
        &self.scene
    }
}

impl std::ops::DerefMut for Files {
    fn deref_mut(&mut self) -> &mut Scene {
        &mut self.scene
    }
}

fn shop() -> TempDir {
    let shop = TempDir::new().unwrap();
    let put = |path: &str, text: &str| {
        let path = shop.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    put("src/cart.rs", CART);
    put("src/deep/end.txt", "the end\n");
    put(
        "notes.md",
        "# Notes\n\nSee [the cart](src/cart.rs:3) and *words*.\n\nLast.\n",
    );
    put("z.bin", "a\0b");
    shop
}

impl Files {
    fn on(cx: &mut TestAppContext, shop: TempDir, file: Option<PathBuf>) -> Self {
        let root = shop.path().to_string_lossy().into_owned();
        let mut row = row("a", 1, Status::Idle);
        (row.folder, row.checkout) = (root.clone(), root.clone());
        let mut scene = Scene::new(cx, file, vec![row]);
        scene.go(Page::Chat("a".into()));
        scene.tell("a", Head::default());
        scene.asked();
        Self {
            scene,
            root,
            _shop: shop,
        }
    }

    /// The panel with the tree in it: `notes.md`, `src`, `z.bin`, folders first.
    pub(super) fn open(cx: &mut TestAppContext) -> Self {
        let mut files = Self::on(cx, shop(), None);
        files.keys("cmd-shift-e");
        assert!(files.sees("leaf-2") && !files.sees("leaf-3"));
        files
    }

    pub(super) fn write_out(&mut self, path: &str, text: &str) {
        fs::write(format!("{}/{path}", self.root), text).unwrap();
        self.moved();
    }

    pub(super) fn moved(&mut self) {
        let folder = self.root.clone();
        self.hear(vec![Word::News(News::Moved { folder })]);
    }

    // System actions use native separators, links and comments use Git paths.
    fn native(&self, path: &str) -> String {
        let mut full = PathBuf::from(&self.root);
        full.extend(path.split('/'));
        full.to_str().unwrap().to_owned()
    }

    fn link_path(&self, path: &str) -> String {
        format!("{}/{path}", client::place::wire(self._shop.path()))
    }

    fn on_disk(&self, path: &str) -> String {
        fs::read_to_string(format!("{}/{path}", self.root)).unwrap()
    }

    /// `src/cart.rs` from the tree.
    fn cart(&mut self) {
        self.press("leaf-0");
        self.press("leaf-2");
        assert!(self.sees("paper-body"));
    }

    fn work(&mut self, files: &[(&str, How)]) {
        let work = files.iter().map(|(path, how)| Changed {
            path: path.to_string(),
            how: *how,
            added: 1,
            removed: 0,
            version: "1".into(),
        });
        let changes = Changes {
            work: work.collect(),
            ..Changes::default()
        };
        let folder = self.root.clone();
        self.hear(vec![Word::News(News::Changes {
            folder,
            changes: Ok(Box::new(changes)),
        })]);
    }

    pub(super) fn wide(&mut self) {
        self.cx
            .simulate_resize(gpui::size(gpui::px(1700.), gpui::px(900.)));
        self.press("pull-panel");
        let model = self.shell.read_with(&self.scene.cx, |s, _| s.model.clone());
        self.scene.cx.update(|_, cx| {
            model.update(cx, |m, cx| m.fit_panel(|p| p.code = 900., cx));
        });
        self.scene.cx.run_until_parked();
    }

    /// Threads in these folders, called `f0`, `f1` and so on.
    fn threads(&mut self, folders: &[&TempDir]) {
        let rows = folders.iter().enumerate().map(|(n, folder)| {
            let folder = folder.path().to_string_lossy().into_owned();
            Row {
                checkout: folder.clone(),
                folder,
                ..row(&format!("f{n}"), 2, Status::Idle)
            }
        });
        self.rows(rows.collect(), &[]);
    }

    fn scroll_to_the_end(&mut self) {
        let position = self.cx.debug_bounds("paper-body").unwrap().center();
        let delta = ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-2000.)));
        // What is far ahead is measured on the way.
        for _ in 0..4 {
            self.cx.simulate_event(ScrollEvent {
                position,
                delta,
                ..Default::default()
            });
            self.cx.run_until_parked();
        }
    }

    /// Goes on step by step until everything is done, and looks at each frame.
    fn step_by_step(&mut self, mut sees: impl FnMut(&mut Self)) {
        while self.cx.executor().tick() {
            sees(self);
        }
    }

    /// Lines a comment would be about, by the key.
    fn about(&mut self) -> (u32, u32) {
        self.keys("cmd-shift-m");
        self.write("here");
        self.keys("enter");
        let last = self.begun().pop().unwrap();
        (last.from, last.to)
    }

    fn begun(&self) -> Vec<Note> {
        self.desk(|d| d.kept.notes.all.clone())
    }
}

#[gpui::test]
fn the_tree_opens_folders_and_files_and_closes_one_thing_at_a_time(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.work(&[("src/cart.rs", How::Changed), ("notes.md", How::New)]);
    // What changed inside of a folder is told before it is opened.
    assert!(files.sees("dot-0") && files.sees("mark-1-A") && !files.sees("mark-2-M"));
    let narrow = files.cx.debug_bounds("files").unwrap().size.width;
    // The tree leaves the keyboard to the message.
    files.press("leaf-0");
    files.write("hi");
    assert_eq!(files.field(), "hi");
    assert!(files.sees("mark-2-M") && files.sees("leaf-4"));
    files.press("leaf-2");
    assert!(files.sees("paper-body") && !files.sees("leaf-0"));
    assert!(files.cx.debug_bounds("files").unwrap().size.width > narrow);
    // A stray letter goes nowhere.
    files.write("x");
    assert_eq!(files.field(), "hi");
    assert!(!files.sees("paper-save"));
    files.press("paper-back");
    assert!(files.sees("leaf-4") && !files.sees("paper-body"));
    files.press("leaf-2");
    files.keys("cmd-w");
    assert!(files.sees("leaf-4") && !files.sees("paper-body"));
    assert_eq!(files.desk(|d| d.page.clone()), Page::Chat("a".into()));
    files.keys("cmd-shift-e");
    assert!(!files.sees("files"));
    // It comes back as it was left.
    files.keys("cmd-shift-e");
    assert!(files.sees("leaf-4"));
}

#[gpui::test]
fn the_tree_carries_git_marks_and_nested_changes_up_to_the_root(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.work(&[
        ("src/deep/end.txt", How::Conflict),
        ("src/cart.rs", How::Changed),
        ("notes.md", How::TypeChanged),
        ("z.bin", How::Added),
    ]);
    assert!(files.sees("dot-0") && files.sees("mark-1-T") && files.sees("mark-2-A"));
    files.press("leaf-0");
    assert!(files.sees("dot-1") && files.sees("mark-2-M"));
    files.press("leaf-1");
    assert!(files.sees("mark-2-U") && files.sees("mark-3-M"));
    files.work(&[("src/cart.rs", How::Deleted), ("z.bin", How::New)]);
    assert!(files.sees("dot-0") && !files.sees("dot-1"));
    assert!(files.sees("mark-3-D") && files.sees("mark-5-A"));
    assert!(!files.sees("mark-2-U") && !files.sees("mark-4-T"));
    files.work(&[]);
    assert!(!files.sees("dot-0") && !files.sees("mark-3-D"));
}

#[gpui::test]
fn the_tree_goes_along_with_the_disk(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.write_out("a.txt", "new");
    assert!(files.sees("leaf-3"));
    fs::remove_file(format!("{}/a.txt", files.root)).unwrap();
    files.moved();
    assert!(!files.sees("leaf-3"));
}

#[gpui::test]
fn an_edit_is_saved_by_the_key_and_told_of_until_then(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.cart();
    files.keys("cmd-s");
    files.press("paper-body");
    files.keys("cmd-up");
    files.write("// a\n");
    assert!(files.sees("paper-save"));
    assert_eq!(files.on_disk("src/cart.rs"), CART);
    files.press("paper-back");
    assert!(files.sees("unsaved-2"));
    // The edit waits for the file to be opened again.
    files.press("leaf-2");
    assert!(files.sees("paper-save"));
    files.keys("cmd-s");
    assert_eq!(files.on_disk("src/cart.rs"), format!("// a\n{CART}"));
    assert!(!files.sees("paper-save"));
    files.press("paper-back");
    assert!(!files.sees("unsaved-2"));
}

#[gpui::test]
fn a_replacement_with_the_same_length_and_date_still_protects_my_edits(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.cart();
    let path = PathBuf::from(&files.root).join("src/cart.rs");
    let time = fs::metadata(&path).unwrap().modified().unwrap();
    let replace = |text: &str| {
        assert_eq!(text.len(), CART.len());
        fs::write(&path, text).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(time)
            .unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), time);
    };
    files.press("paper-body");
    files.keys("cmd-up");
    files.write("// mine ");
    replace(&CART.replace("one", "two"));
    files.moved();
    assert!(files.sees("take-theirs"));
    files.moved();
    assert!(files.sees("take-theirs"));
    replace(CART);
    files.moved();
    assert!(!files.sees("take-theirs"));
    assert!(files.sees("paper-save"));
    replace(&CART.replace("one", "six"));
    files.moved();
    files.press("take-theirs");
    assert!(!files.sees("paper-save"));
    files.press("paper-body");
    files.keys("cmd-up");
    files.write("// new ");
    files.keys("cmd-s");
    assert_eq!(
        files.on_disk("src/cart.rs"),
        format!("// new {}", CART.replace("one", "six"))
    );
}

#[gpui::test]
fn a_file_changed_under_the_edits_asks_which_one_stays(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.cart();
    // Without edits it is just shown as it is now.
    files.write_out("src/cart.rs", "one\n");
    assert!(!files.sees("paper-bar"));
    files.press("paper-body");
    files.keys("cmd-up");
    files.write("mine ");
    files.write_out("src/cart.rs", "theirs\n");
    assert!(files.sees("take-theirs"));
    files.press("keep-mine");
    assert_eq!(files.on_disk("src/cart.rs"), "mine one\n");
    assert!(!files.sees("paper-bar") && !files.sees("paper-save"));
    files.press("paper-body");
    files.keys("cmd-up");
    files.write("more ");
    files.write_out("src/cart.rs", "theirs\n");
    files.press("take-theirs");
    assert!(!files.sees("paper-bar") && !files.sees("paper-save"));
    assert_eq!(files.on_disk("src/cart.rs"), "theirs\n");
    // One that is gone can be put back.
    fs::remove_file(format!("{}/src/cart.rs", files.root)).unwrap();
    files.moved();
    files.press("make-again");
    assert_eq!(files.on_disk("src/cart.rs"), "theirs\n");
    assert!(!files.sees("paper-bar"));
}

#[gpui::test]
fn my_text_survives_a_binary_replacement_a_folder_and_a_failed_save(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.cart();
    files.press("paper-body");
    files.keys("cmd-up");
    files.write("// mine ");
    let path = PathBuf::from(&files.root).join("src/cart.rs");
    fs::write(&path, b"x\0y").unwrap();
    files.moved();
    assert!(files.sees("paper-body") && !files.sees("paper-save") && files.sees("paper-bar"));
    files.press("copy-edits");
    let copied = files.cx.update(|_, cx| cx.read_from_clipboard());
    assert_eq!(copied.unwrap().text(), Some(format!("// mine {CART}")));
    files.keys("cmd-s");
    assert_eq!(fs::read(&path).unwrap(), b"x\0y");
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    files.moved();
    assert!(files.sees("paper-body") && !files.sees("paper-save") && files.sees("paper-bar"));
    files.keys("cmd-s");
    assert!(path.is_dir());
    fs::remove_dir(&path).unwrap();
    files.moved();
    assert!(files.sees("make-again") && files.sees("give-up"));
    fs::write(&path, "shop").unwrap();
    files.press("make-again");
    assert!(files.sees("take-theirs"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "shop");
    files.press("keep-mine");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("// mine {CART}")
    );
    assert!(!files.sees("paper-bar"));
}

#[gpui::test]
fn a_failed_recreation_offers_the_edits_and_retries_after_the_parent_returns(
    cx: &mut TestAppContext,
) {
    let mut files = Files::open(cx);
    files.cart();
    files.press("paper-body");
    files.keys("cmd-up");
    files.write("// shop ");
    let parent = PathBuf::from(&files.root).join("src");
    let away = parent.with_file_name("archive");
    fs::rename(&parent, &away).unwrap();
    files.moved();
    fs::write(&parent, "site").unwrap();
    files.press("make-again");
    assert_eq!(fs::read_to_string(&parent).unwrap(), "site");
    assert!(files.sees("make-again") && files.sees("paper-body"));
    files.press("copy-edits");
    let copied = files.cx.update(|_, cx| cx.read_from_clipboard());
    assert_eq!(copied.unwrap().text(), Some(format!("// shop {CART}")));
    fs::remove_file(parent).unwrap();
    files.press("make-again");
    assert_eq!(files.on_disk("src/cart.rs"), format!("// shop {CART}"));
    assert_eq!(files.on_disk("archive/cart.rs"), CART);
    assert!(!files.sees("paper-bar") && !files.sees("copy-edits"));
}

#[gpui::test]
fn closing_the_window_flushes_the_last_key_before_the_timer(cx: &mut TestAppContext) {
    let home = TempDir::new().unwrap();
    let kept = Some(home.path().join("window.json"));
    let mut files = Files::on(cx, shop(), kept.clone());
    files.keys("cmd-shift-e");
    files.cart();
    files.press("paper-body");
    files.keys("cmd-up");
    files.write("// shop");
    files.pass(699);
    let edits = home.path().join("edits");
    assert!(!edits.exists());
    files.write(" and site ");
    files.cx.update(|window, _| window.remove_window());
    let Files {
        scene, _shop: shop, ..
    } = files;
    drop(scene);
    cx.run_until_parked();
    assert!(
        edits.is_dir(),
        "the last keystrokes disappeared with the view"
    );
    assert_eq!(fs::read_dir(edits).unwrap().count(), 1);
    let mut files = Files::on(cx, shop, kept);
    if !files.sees("files") {
        files.keys("cmd-shift-e");
    }
    files.cart();
    files.press("paper-save");
    assert_eq!(
        files.on_disk("src/cart.rs"),
        format!("// shop and site {CART}")
    );
}

#[gpui::test]
fn edits_outlive_the_window(cx: &mut TestAppContext) {
    let home = TempDir::new().unwrap();
    let kept = Some(home.path().join("window.json"));
    let mut files = Files::on(cx, shop(), kept.clone());
    files.keys("cmd-shift-e");
    files.cart();
    files.press("paper-body");
    files.keys("cmd-up");
    files.write("// a\n");
    files.pass(699);
    assert!(!home.path().join("edits").exists());
    files.pass(1);
    assert_eq!(fs::read_dir(home.path().join("edits")).unwrap().count(), 1);
    let shop = files._shop;
    let mut files = Files::on(cx, shop, kept);
    if !files.sees("files") {
        files.keys("cmd-shift-e");
    }
    files.press("leaf-0");
    assert!(files.sees("unsaved-2"));
    files.press("leaf-2");
    files.press("paper-save");
    assert_eq!(files.on_disk("src/cart.rs"), format!("// a\n{CART}"));
    assert_eq!(fs::read_dir(home.path().join("edits")).unwrap().count(), 0);
}

#[gpui::test]
fn the_search_finds_names_at_once_and_text_a_little_later(cx: &mut TestAppContext) {
    let mut files = Files::on(cx, shop(), None);
    files.keys("cmd-p");
    files.asked();
    files.write("tw");
    let root = files.root.clone();
    let find = |words: &str| Request::Find {
        folder: root.clone(),
        words: words.into(),
    };
    files.pass(1_000);
    assert_eq!(files.asked(), [find("t"), find("tw")]);
    files.write("o");
    assert_eq!(files.asked(), [find("two")]);
    files.pass(149);
    assert!(files.asked().is_empty());
    files.pass(1);
    let grep = Request::Grep {
        folder: root.clone(),
        words: "two".into(),
    };
    assert_eq!(files.asked(), [grep]);
    // The tree stays until there is something to say.
    assert!(files.sees("leaf-0"));
    let found = |words: &str, files: &[&str]| {
        let files = files.iter().map(|f| f.to_string()).collect();
        Word::News(News::Found {
            folder: root.clone(),
            words: words.into(),
            files,
        })
    };
    let lines = |lines: Vec<Hit>, more| {
        Word::News(News::Lines {
            folder: root.clone(),
            words: "two".into(),
            lines,
            more,
        })
    };
    let hit = Hit {
        path: "src/cart.rs".into(),
        line: 3,
        text: "    two();".into(),
    };
    files.hear(vec![found("tw", &["old"])]);
    // Each answer comes when it is ready: an older one may be the last.
    files.hear(vec![
        found("two", &["two.rs"]),
        lines(vec![hit], true),
        found("t", &["t", "two.rs"]),
        Word::News(News::Lines {
            folder: format!("{root}/other"),
            words: "two".into(),
            lines: vec![],
            more: false,
        }),
        Word::News(News::Lines {
            folder: root.clone(),
            words: "older".into(),
            lines: vec![],
            more: false,
        }),
    ]);
    assert!(files.sees("leaf-2") && !files.sees("leaf-3"));
    // Both directions wrap, skipping the notice that there are more matches.
    files.keys("up down up enter");
    assert!(files.sees("paper-body") && !files.sees("leaf-0"));
    // It is open at its line.
    files.keys("cmd-shift-m");
    files.write("why?");
    files.keys("enter");
    let notes = files.begun();
    assert_eq!((notes[0].from, notes[0].to), (3, 3));
    assert_eq!(notes[0].quote, "    two();");
    // The key begins it anew.
    files.keys("cmd-p");
    assert!(!files.sees("paper-body"));
    files.write("none");
    files.pass(200);
    files.hear(vec![
        found("none", &[]),
        Word::News(News::Lines {
            folder: root.clone(),
            words: "none".into(),
            lines: vec![],
            more: false,
        }),
    ]);
    assert!(files.sees("why") && !files.sees("leaf-0"));
    files.keys("escape");
    assert!(files.sees("leaf-0"));
    files.write("to the agent");
    assert_eq!(files.field(), "to the agent");
}

#[gpui::test]
fn finding_a_file_keeps_edits_limits_names_and_cancels_the_pending_text_search(
    cx: &mut TestAppContext,
) {
    let mut files = Files::open(cx);
    files.cart();
    files.press("paper-body");
    files.keys("cmd-up");
    files.write("// keep\n");
    assert!(files.sees("paper-save"));
    files.keys("cmd-p");
    assert!(files.sees("files-search") && !files.sees("paper-body"));
    files.asked();
    files.write("src");
    let folder = files.root.clone();
    assert_eq!(files.asked().len(), 3);
    let mut names: Vec<_> = (0..41).map(|i| format!("src/file{i}.rs")).collect();
    names[39] = "src/cart.rs".into();
    files.hear(vec![Word::News(News::Found {
        folder,
        words: "src".into(),
        files: names,
    })]);
    files.keys("up");
    assert!(files.sees("leaf-39") && !files.sees("leaf-40"));
    files.press("leaf-39");
    assert!(files.sees("paper-save"));
    files.keys("cmd-p");
    files.write("cart");
    files.keys("escape");
    files.pass(250);
    assert!(
        !files
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Grep { .. }))
    );
    files.write("draft");
    assert_eq!(files.field(), "draft");
    assert_eq!(files.on_disk("src/cart.rs"), CART);
}

#[gpui::test]
fn a_page_is_read_and_its_links_lead_there_and_back(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.press("leaf-1");
    assert!(files.sees("paper-drawn") && files.sees("part-1"));
    // A comment on a part of it stands under that part.
    files.press("plus-5");
    files.write("more here");
    files.keys("enter");
    let notes = files.begun();
    assert_eq!((notes[0].from, &notes[0].quote[..]), (5, "Last."));
    assert!(files.sees("note-0"));
    // The link in it leads to a line of the source, and “back” to the page.
    let words = files.cx.debug_bounds("part-3").unwrap();
    for x in (40..400).step_by(12) {
        let at = words.origin + gpui::point(gpui::px(x as f32), gpui::px(14.));
        files.cx.simulate_click(at, Modifiers::default());
        files.cx.run_until_parked();
        if !files.sees("part-1") {
            break;
        }
    }
    assert!(files.sees("paper-body") && !files.sees("part-1"));
    files.keys("cmd-shift-m");
    files.write("here");
    files.keys("enter");
    let notes = files.begun();
    assert_eq!((&notes[1].path[..], notes[1].from), ("src/cart.rs", 3));
    files.press("paper-back");
    assert!(files.sees("part-1"));
    // The choice of the text is for all pages.
    files.press("paper-text");
    assert!(files.sees("paper-cards") && !files.sees("part-1"));
    assert!(files.desk(|d| d.kept.panel.source));
    files.press("paper-drawn");
    assert!(files.sees("part-1"));
}

#[gpui::test]
fn the_close_key_stays_with_a_file_when_the_editor_leaves(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.press("leaf-1");
    files.press("paper-text");
    files.press("paper-body");
    files.press("paper-drawn");
    assert!(files.sees("part-1"));
    files.press("paper-text");
    files.press("field: dim");
    assert!(files.sees("field: lit"));
    files.press("paper-drawn");
    assert!(files.sees("part-1") && files.sees("field: dim"));
    files.keys("cmd-w");
    assert!(files.sees("leaf-1") && !files.sees("paper-body"));
    assert_eq!(files.desk(|d| d.page.clone()), Page::Chat("a".into()));
}

#[gpui::test]
fn an_edit_and_a_comment_at_the_end_of_a_large_file(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let source = format!(
        "{}// total",
        "// the price of an item in the cart\n".repeat(9000)
    );
    files.write_out("src/cart.rs", &source);
    files.cart();
    files.press("paper-body");
    files.keys(if cfg!(target_os = "macos") {
        "cmd-down"
    } else {
        "ctrl-end"
    });
    files.write(" after tax");
    assert!(files.sees("paper-save"));
    files.keys("cmd-s");
    assert_eq!(files.on_disk("src/cart.rs"), format!("{source} after tax"));
    assert_eq!(files.about(), (9001, 9001));
    assert_eq!(files.begun()[0].quote, "// total after tax");
}

#[gpui::test]
fn from_the_changes_and_back(cx: &mut TestAppContext) {
    let mut files = Files::on(cx, shop(), None);
    files.keys("cmd-shift-g");
    files.work(&[("src/cart.rs", How::Changed)]);
    let model = files
        .shell
        .read_with(&files.scene.cx, |s, _| s.model.clone());
    let open = |files: &mut Files, path: &str, lines| {
        let path = path.to_owned();
        let model = model.clone();
        files.scene.cx.update(|_, cx| {
            model.update(cx, |m, cx| {
                m.open_file(&path, lines, Some(Tab::Changes), cx)
            });
        });
        files.scene.cx.run_until_parked();
    };
    open(&mut files, "src/cart.rs", Some((2, 3)));
    assert!(files.sees("files") && files.sees("paper-body"));
    files.press("paper-back");
    assert!(files.sees("changes") && !files.sees("files"));
    open(&mut files, "src/cart.rs", None);
    files.press("paper-diff");
    assert!(files.sees("changes"));
    // A folder is unfolded in the tree, wherever the link stood.
    let root = files.root.clone();
    open(&mut files, &format!("{root}/src/deep"), None);
    assert!(files.sees("files") && !files.sees("paper-body"));
    assert!(files.sees("leaf-4") && files.sees("leaf-2"));
}

#[gpui::test]
fn what_is_no_text_says_so_and_a_wide_panel_has_both(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.press("leaf-2");
    assert!(files.sees("why") && files.sees("paper-open"));
    files.wide();
    assert!(files.sees("leaf-0") && files.sees("paper-body"));
    assert!(!files.sees("paper-back"));
    files.press("leaf-1");
    assert!(files.sees("part-1") && files.sees("leaf-2"));
}

#[gpui::test]
fn the_folder_and_open_file_alternate_at_the_panel_width_boundary(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.link("src/deep");
    assert!(files.sees("leaf-on") && files.sees("leaf-5"));
    let selected = files.cx.debug_bounds("leaf-on").unwrap().center();
    assert!(files.cx.debug_bounds("leaf-1").unwrap().contains(&selected));
    files.press("leaf-3");
    assert!(files.sees("paper-body") && !files.sees("leaf-1"));
    files.wide();
    let model = files
        .shell
        .read_with(&files.scene.cx, |s, _| s.model.clone());
    let resize = |files: &mut Files, width: f32| {
        files.scene.cx.update(|_, cx| {
            model.update(cx, |m, cx| m.fit_panel(|p| p.code = width, cx));
        });
        files.scene.cx.run_until_parked();
    };
    resize(&mut files, 759.);
    assert!(files.sees("paper-back") && !files.sees("leaf-1"));
    resize(&mut files, 760.);
    let tree = files.cx.debug_bounds("leaves-ready").unwrap();
    let body = files.cx.debug_bounds("paper-body").unwrap();
    assert!(body.right() <= tree.left());
    assert!(
        tree.size.width <= px(270.) && tree.size.width >= px(250.),
        "{tree:?}"
    );
    let selected = files.cx.debug_bounds("leaf-on").unwrap().center();
    assert!(files.cx.debug_bounds("leaf-3").unwrap().contains(&selected));
    assert!(!files.sees("paper-back"));
    files.press("leaf-0");
    assert!(!files.sees("leaf-3") && files.sees("paper-body"));
    files.press("leaf-0");
    assert!(files.sees("leaf-on") && files.sees("leaf-5"));
}

#[gpui::test]
fn an_outside_file_keeps_its_own_path_and_selected_lines_for_a_comment(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let site = TempDir::new().unwrap();
    let path = site.path().join("notes.md");
    let file = path.to_str().unwrap();
    fs::write(file, "# Items\n\nOne\nTwo\n\n*Three*\n").unwrap();
    files.link(file);
    assert!(files.sees("part-1"));
    let model = files
        .shell
        .read_with(&files.scene.cx, |s, _| s.model.clone());
    files.scene.cx.update(|_, cx| {
        model.update(cx, |m, cx| m.open_file(file, Some((3, 4)), None, cx));
    });
    files.cx.run_until_parked();
    assert!(files.sees("paper-body") && !files.sees("part-1"));
    files.keys("cmd-shift-m");
    assert!(files.sees("note-field"));
    files.write("Check quantity");
    files.keys("enter");
    let notes = files.begun();
    let note = &notes[0];
    assert_eq!((note.from, note.to), (3, 4));
    assert_eq!(note.path, client::place::wire(&path));
    assert_eq!(note.quote, "One\nTwo");
    files.press("paper-cards");
    assert!(files.sees("note-0"));
    files.press("note-0");
    assert!(!files.sees("paper-notes"));
}

#[gpui::test]
fn a_comment_on_lines_of_the_text(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.cart();
    let body = files.cx.debug_bounds("paper-body").unwrap();
    let at = body.origin + gpui::point(gpui::px(120.), gpui::px(19. * 1.5 + 4.));
    files.cx.simulate_mouse_move(at, None, Modifiers::default());
    files.cx.run_until_parked();
    assert!(files.sees("paper-plus"));
    files.press("paper-plus");
    files.write("why?");
    // Its words outlive the file on the screen.
    files.keys("cmd-w");
    files.press("leaf-2");
    assert!(files.sees("note-field"));
    files.press("note-field");
    files.keys("enter");
    let notes = files.begun();
    assert_eq!((notes.len(), &notes[0].text[..]), (1, "why?"));
    assert_eq!(notes[0].from, 2);
    assert!(files.sees("send-notes"));
    files.press("paper-cards");
    assert!(files.sees("paper-notes"));
}

impl Files {
    /// As a link of the conversation does.
    pub(super) fn link(&mut self, path: &str) {
        let model = self.shell.read_with(&self.scene.cx, |s, _| s.model.clone());
        self.scene.cx.update(|_, cx| {
            model.update(cx, |m, cx| m.open_file(path, None, None, cx));
        });
        self.scene.cx.run_until_parked();
    }
}

#[gpui::test]
fn what_is_outside_of_the_project_opens_too(cx: &mut TestAppContext) {
    let mut files = Files::on(cx, shop(), None);
    let site = TempDir::new().unwrap();
    let path = |name: &str| site.path().join(name).to_string_lossy().into_owned();
    fs::create_dir(path("in")).unwrap();
    fs::write(path("in/a.txt"), "one\n").unwrap();
    // A folder is a list of what is in it.
    files.link(&path("in"));
    assert!(files.sees("entry-0") && !files.sees("entry-1") && !files.sees("leaf-0"));
    files.press("entry-0");
    files.press("paper-body");
    files.keys("cmd-up");
    files.write("mine ");
    files.keys("cmd-s");
    assert_eq!(fs::read_to_string(path("in/a.txt")).unwrap(), "mine one\n");
    files.press("paper-back");
    assert!(files.sees("entry-0"));
    // One that is not there yet comes by itself.
    files.link(&path("b.txt"));
    assert!(files.sees("why"));
    fs::write(path("b.txt"), "two\n").unwrap();
    files.moved();
    assert!(!files.sees("why") && files.sees("paper-comment"));
}

#[gpui::test]
fn a_row_of_the_tree_has_a_menu_and_can_be_dragged_out(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.press_right("leaf-1");
    files.press("asset-path");
    let copied = files.cx.update(|_, cx| cx.read_from_clipboard());
    let path = format!("{}/notes.md", files.root);
    assert_eq!(copied.unwrap().text(), Some(path));
    files.drag("leaf-1", "send");
    let draft = files
        .shell
        .read_with(&files.scene.cx, |s, cx| s.composer.read(cx).draft(cx));
    assert_eq!(draft.files.len(), 1);
    assert!(!files.sees("paper-body"));
}

#[gpui::test]
fn an_empty_folder_says_so(cx: &mut TestAppContext) {
    let mut files = Files::on(cx, TempDir::new().unwrap(), None);
    files.keys("cmd-shift-e");
    assert!(files.sees("why"));
    files.write_out("a.txt", "a");
    assert!(!files.sees("why") && files.sees("leaf-0"));
    let site = TempDir::new().unwrap();
    files.link(site.path().to_str().unwrap());
    assert!(files.sees("empty-folder"));
}

#[gpui::test]
fn a_picture_is_seen_and_one_of_lines_has_its_text(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let logo = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/icons/herdr-ui-icon-clean.png"
    );
    fs::copy(logo, format!("{}/logo.png", files.root)).unwrap();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10"/></svg>"#;
    files.write_out("mark.svg", svg);
    files.link("logo.png");
    let fits = files.cx.debug_bounds("paper-picture").expect("a picture");
    files.press("paper-picture");
    let whole = files.cx.debug_bounds("paper-picture").unwrap();
    assert!(whole.size.width > fits.size.width);
    assert!(!files.sees("paper-text"));
    // The row of what is open is the chosen one.
    files.press("paper-back");
    assert!(!files.sees("leaf-on"));
    files.wide();
    files.link("mark.svg");
    assert!(files.sees("leaf-on") && files.sees("paper-picture"));
    files.press("paper-text");
    assert!(files.sees("paper-comment") && !files.sees("paper-picture"));
}

/// Sixty paragraphs with a link in the last of them.
fn long(files: &mut Files) {
    let mut text: String = (1..60).map(|n| format!("Part {n}.\n\n")).collect();
    text += "[This is a very long link to the cart of the shop](other.md)\n";
    files.write_out("long.md", &text);
    files.write_out("other.md", &text.replace("Part", "Other"));
}

#[gpui::test]
fn a_new_page_begins_at_its_top_and_the_one_before_stays_where_it_was(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    long(&mut files);
    files.link("long.md");
    assert!(files.sees("part-1") && !files.sees("part-119"));
    files.scroll_to_the_end();
    assert!(!files.sees("part-1"));
    let link = files.cx.debug_bounds("part-119").unwrap();
    let at = link.origin + gpui::point(gpui::px(90.), gpui::px(14.));
    files.cx.simulate_click(at, Modifiers::default());
    files.cx.run_until_parked();
    assert!(files.sees("part-1") && !files.sees("part-119"));
    files.scroll_to_the_end();
    files.press("paper-back");
    assert_eq!(files.cx.debug_bounds("part-119").unwrap(), link);
    assert!(!files.sees("part-1"));
    // It was closed since: it begins at the top as well.
    files.link("notes.md");
    files.link("other.md");
    assert!(files.sees("part-1") && !files.sees("part-119"));
}

#[gpui::test]
fn no_frame_is_empty_while_a_file_comes(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.link("notes.md");
    let model = files
        .shell
        .read_with(&files.scene.cx, |s, _| s.model.clone());
    let open = |files: &mut Files, path: &'static str| {
        files.scene.cx.update(|_, cx| {
            model.update(cx, |m, cx| m.open_file(path, None, None, cx));
        });
    };
    let mut frames = [0; 2];
    open(&mut files, "src/cart.rs");
    files.step_by_step(|files| {
        let (old, new) = (files.sees("part-1"), files.sees("paper-comment"));
        assert!(old != new, "the page {old}, the text {new}");
        frames[usize::from(new)] += 1;
    });
    assert!(frames[0] > 0 && files.sees("paper-comment"));
    // A table stands until the next one is made.
    fs::write(format!("{}/a.csv", files.root), "a,b\n1,2\n").unwrap();
    files.link("a.csv");
    assert!(files.sees("grid"));
    fs::write(format!("{}/a.csv", files.root), "a,b\n1,2\n3,4\n").unwrap();
    let folder = files.root.clone();
    let news = vec![Word::News(News::Moved { folder })];
    files.scene.cx.update(|_, cx| {
        model.update(cx, |m, cx| m.hear(news, cx));
    });
    files.step_by_step(|files| assert!(files.sees("grid") && !files.sees("paper-opens")));
}

#[gpui::test]
fn tab_follows_the_indentation_when_the_disk_changes(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.cart();
    for (n, indent) in ["    ", "\t", "  "].into_iter().enumerate() {
        let text = format!("fn total_{n}() {{\n{indent}one();\n}}\n");
        files.write_out("src/cart.rs", &text);
        files.press("paper-body");
        files.keys("cmd-up");
        files.keys("tab");
        files.keys("cmd-s");
        assert_eq!(files.on_disk("src/cart.rs"), format!("{indent}{text}"));
    }
}

#[gpui::test]
fn the_beginning_and_old_encodings_can_be_copied_but_not_edited(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let root = PathBuf::from(&files.root);
    let line = "one two three four\n";
    let log = line.repeat(120_000);
    let mark = line.repeat((1 << 20) / line.len());
    for (name, bytes, expected) in [
        ("other.txt", b"\xe4\xe0".as_slice(), "да"),
        ("wide.txt", b"\xff\xfeS\0i\0t\0e\0".as_slice(), "Site"),
        ("shop.log", log.as_bytes(), mark.as_str()),
    ] {
        let path = root.join(name);
        fs::write(&path, bytes).unwrap();
        files.link(name);
        assert!(
            files.sees("paper-body") && files.sees("paper-bar"),
            "{name}"
        );
        files.press("paper-body");
        files.keys("cmd-a");
        files.write("mine");
        files.keys("cmd-a");
        files.keys("cmd-c");
        let text = files
            .cx
            .update(|_, cx| cx.read_from_clipboard().and_then(|i| i.text()))
            .unwrap();
        assert_eq!(text.len(), expected.len(), "{name}");
        assert_eq!(text, expected);
        files.keys("cmd-s");
        assert!(!files.sees("paper-save"));
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
}

#[gpui::test]
fn a_binary_file_offers_its_app_without_an_editor(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.link("z.bin");
    assert!(files.sees("why") && !files.sees("paper-editor"));
    files.press("paper-open");
    assert_eq!(
        files.cx.opened_url().unwrap(),
        format!("open {}", files.native("z.bin"))
    );
}

#[gpui::test]
fn a_long_line_wraps_only_in_the_markdown_editor(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let source = format!("{}\nlast\n", "order ".repeat(120));
    for (name, row) in [("order.js", 2), ("order.md", 1)] {
        files.write_out(name, &source);
        files.link(name);
        if name.ends_with("md") {
            files.press("paper-text");
        }
        files.press("paper-editor");
        files.keys("cmd-up");
        files.keys("down");
        assert_eq!(files.about(), (row, row), "{name}");
    }
}

#[gpui::test]
fn a_refresh_preserves_the_selection_and_clips_it_when_the_file_shrinks(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.cx.update(|window, _| window.activate_window());
    files.cart();
    files.press("paper-editor");
    files.keys("cmd-up");
    files.keys("shift-down");
    let copy = |files: &mut Files| {
        files.keys("cmd-c");
        files
            .cx
            .update(|_, cx| cx.read_from_clipboard().and_then(|i| i.text()))
            .unwrap()
    };
    let before = copy(&mut files);
    assert!(before.starts_with("fn total"));
    let path = PathBuf::from(&files.root).join("src/cart.rs");
    fs::write(&path, "fn order() {\n    one();\n    two();\n}\n").unwrap();
    files.pass(1500);
    assert_eq!(copy(&mut files), before.replace("total", "order"));
    fs::write(&path, "茶").unwrap();
    files.pass(1500);
    assert_eq!(copy(&mut files), "茶");
}

#[gpui::test]
fn the_open_file_is_read_again_by_itself(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.scene.cx.update(|window, _| window.activate_window());
    files.cart();
    files.press("paper-body");
    files.keys("cmd-a");
    assert_eq!(files.about(), (1, 4));
    // Nobody tells of a folder that git ignores.
    fs::write(format!("{}/src/cart.rs", files.root), "one\ntwo\n").unwrap();
    files.pass(1400);
    files.keys("cmd-a");
    files.pass(200);
    let (from, to) = files.about();
    assert!(from == 1 && to < 4, "{from}–{to}");
}

#[gpui::test]
fn the_last_four_checkouts_have_their_files_open(cx: &mut TestAppContext) {
    let shops: Vec<TempDir> = (0..6).map(|_| shop()).collect();
    let mut files = Files::open(cx);
    files.threads(&shops.iter().collect::<Vec<_>>());
    let go = |files: &mut Files, n: usize| files.go(Page::Chat(format!("f{n}")));
    for n in 0..6 {
        go(&mut files, n);
        assert!(files.sees("leaf-0") && !files.sees("paper-body"));
        files.cart();
        if n == 0 {
            files.press("paper-body");
            files.write("mine ");
        }
    }
    // The first has edits, the second was left too long ago.
    go(&mut files, 0);
    assert!(files.sees("paper-save"));
    go(&mut files, 1);
    assert!(files.sees("leaf-0") && !files.sees("paper-body"));
    for n in 2..6 {
        go(&mut files, n);
        assert!(files.sees("paper-body"), "{n}");
    }
}

#[gpui::test]
fn the_panel_waits_for_the_folder_of_the_next_thread(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let row = |checkout: &str| Row {
        folder: checkout.into(),
        checkout: checkout.into(),
        ..row("b", 2, Status::Idle)
    };
    files.go(Page::Chat("b".into()));
    assert!(files.sees("leaf-2"));
    let site = TempDir::new().unwrap();
    fs::write(site.path().join("a.txt"), "one\n").unwrap();
    files.rows(vec![row(&site.path().to_string_lossy())], &[]);
    assert!(files.sees("leaf-0") && !files.sees("leaf-1"));
    files.go(Page::New);
    let model = files
        .shell
        .read_with(&files.scene.cx, |s, _| s.model.clone());
    let root = files.root.clone();
    files.scene.cx.update(|_, cx| {
        model.update(cx, |m, cx| m.choose_project(root, cx));
    });
    files.cx.run_until_parked();
    assert!(files.sees("leaf-2"));
    files.go(Page::Chat("b".into()));
    assert!(!files.sees("leaf-1"));
}

#[gpui::test]
fn a_file_is_opened_in_the_program_of_the_system(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.cart();
    files.press("paper-out");
    let told = |files: &Files| files.scene.cx.opened_url().unwrap();
    assert_eq!(
        told(&files),
        format!("open {}", crate::host_path(&files.native("src/cart.rs")))
    );
    let site = TempDir::new().unwrap();
    let site = site.path().to_string_lossy().into_owned();
    files.link(&site);
    files.press("paper-out");
    assert_eq!(told(&files), format!("reveal {site}"));
}

#[gpui::test]
fn a_changed_file_under_an_answer_opens_its_diff_or_the_outside_file(cx: &mut TestAppContext) {
    let mut files = Files::on(cx, shop(), None);
    files
        .cx
        .simulate_resize(gpui::size(gpui::px(1700.), gpui::px(900.)));
    let site = TempDir::new().unwrap();
    let outside = site.path().join("site.rs");
    fs::write(&outside, "new").unwrap();
    let inside = "src/cart.rs";
    let mut change = Step::new(Act::Edit {
        path: inside.into(),
    });
    change.state = StepState::Done;
    change.edits = vec![
        Edit::of(inside, "old", "new"),
        Edit::of(outside.to_str().unwrap(), "", "new"),
    ];
    let item = |id: &str, body| Item {
        id: id.into(),
        at: 1,
        end: Some(2),
        over: matches!(body, Body::Text { .. }),
        body,
    };
    files.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        head: Box::default(),
        items: vec![
            item(
                "u",
                Body::User(Said {
                    transition: None,
                    text: "Check the price".into(),
                    files: vec![],
                    mid: false,
                    reached: Reached::Taken,
                    turn: Some("turn".into()),
                }),
            ),
            item("step", Body::Step(change)),
            item(
                "answer",
                Body::Text {
                    text: "Done".into(),
                },
            ),
        ],
    })]);
    files.press("changed: src/cart.rs +1 −1");
    files.work(&[(inside, How::Changed)]);
    assert!(files.sees("file-0"));
    files.press(format!("changed: {} +1 −0", outside.display()).leak());
    assert!(files.sees("paper-body"));
}

#[gpui::test]
fn a_changed_file_opens_at_its_first_new_line(cx: &mut TestAppContext) {
    let mut files = Files::on(cx, shop(), None);
    files.keys("cmd-shift-g");
    files.work(&[("src/cart.rs", How::Changed)]);
    let diff = Diff::from_patch("@@ -1,3 +1,4 @@\n fn total() {\n     one();\n+    two();\n }\n");
    let folder = files.root.clone();
    files.hear(vec![Word::News(News::Diffs {
        folder,
        scope: Scope::Work,
        diffs: vec![("src/cart.rs".into(), "1".into(), diff)],
    })]);
    let over = files.cx.debug_bounds("file-0").unwrap().center();
    files
        .cx
        .simulate_mouse_move(over, None, Modifiers::default());
    files.press("open-0");
    assert_eq!(files.about(), (3, 3));
}

#[gpui::test]
fn a_file_shown_by_the_current_agent_preserves_typing(cx: &mut TestAppContext) {
    let mut files = Files::on(cx, shop(), None);
    let path = format!("{}/src/cart.rs", files.root);
    let show = |chat: &str| {
        Word::News(News::Show {
            chat: chat.into(),
            path: path.clone(),
            line: Some(3),
        })
    };
    files.write("first");
    files.hear(vec![show("b")]);
    assert!(!files.sees("paper-body"));
    files.hear(vec![show("a")]);
    assert!(files.sees("paper-body"));
    files.write(" second");
    assert_eq!(files.field(), "first second");
}

#[gpui::test]
fn an_unwatched_missing_folder_recovers_on_the_next_visit(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let place = PathBuf::from(&files.root).join("site");
    let mut b = row("b", 2, Status::Idle);
    b.folder = place.to_string_lossy().to_string();
    b.checkout = b.folder.clone();
    files.rows(vec![b], &[]);
    files.go(Page::Chat("b".into()));
    assert!(files.sees("folder-error"));
    assert!(!files.sees("leaf-0"));
    files.go(Page::Chat("a".into()));
    assert!(files.sees("leaf-2"));
    assert!(!files.sees("folder-error"));
    fs::create_dir(&place).unwrap();
    fs::write(place.join("notes.md"), "notes").unwrap();
    files.go(Page::Chat("b".into()));
    assert!(!files.sees("folder-error"));
    assert!(files.sees("leaf-0"));
    assert!(!files.sees("leaf-1"));
    fs::remove_file(place.join("notes.md")).unwrap();
    fs::remove_dir(&place).unwrap();
    files.keys("cmd-shift-e");
    files.keys("cmd-shift-e");
    assert!(files.sees("folder-error"));
    assert!(!files.sees("leaf-0"));
}

#[gpui::test]
fn each_raster_format_has_pixels_and_a_fit_control(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    for ext in ["png", "jpg", "gif", "webp", "bmp", "ico", "tiff"] {
        let name = format!("cart.{ext}");
        let path = format!("{}/{}", files.root, name);
        image::RgbImage::from_pixel(100, 54, image::Rgb([54, 91, 128]))
            .save(&path)
            .unwrap();
        files.link(&name);
        let b = files
            .cx
            .debug_bounds("paper-picture")
            .unwrap_or_else(|| panic!("no picture for {ext}"));
        assert_eq!(b.size, gpui::size(gpui::px(100.), gpui::px(54.)), "{ext}");
        assert!(files.sees("picture: 100%"));
        files.press("picture-plus");
        assert!(files.sees("picture: 125%"));
        files.press("picture-fit");
        assert!(files.sees("picture: 100%"));
    }
}

#[gpui::test]
fn moving_a_large_picture_never_triggers_a_fit_click(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let path = PathBuf::from(&files.root).join("wide.png");
    image::RgbaImage::from_pixel(1300, 1400, image::Rgba([36, 98, 152, 255]))
        .save(path)
        .unwrap();
    files.link("wide.png");
    let bounds = |files: &mut Files| files.cx.debug_bounds("paper-picture").unwrap();
    let fit = bounds(&mut files);
    files.press("picture-actual");
    let actual = bounds(&mut files);
    assert_eq!(actual.size.width, px(1300.));
    assert!(files.sees("picture: 100%"));
    let button = gpui::MouseButton::Left;
    let (a, b) = (
        actual.center(),
        actual.center() + gpui::point(px(65.), px(-35.)),
    );
    files
        .cx
        .simulate_mouse_down(a, button, Modifiers::default());
    files
        .cx
        .simulate_mouse_move(b, button, Modifiers::default());
    files.cx.simulate_mouse_up(b, button, Modifiers::default());
    files.cx.run_until_parked();
    let dragged = bounds(&mut files);
    assert_eq!(dragged.size, actual.size);
    assert_eq!(dragged.origin - actual.origin, b - a);
    files.press("picture-minus");
    assert!(files.sees("picture: 80%"));
    files.press("picture-plus");
    files.press("picture-fit");
    assert_eq!(bounds(&mut files), fit);
    files.press("paper-picture");
    assert_eq!(bounds(&mut files).size, actual.size);
    files.press("paper-picture");
    assert_eq!(bounds(&mut files), fit);
}

#[gpui::test]
fn a_background_window_keeps_the_edits_and_rereads_on_return(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.cart();
    files.press("paper-body");
    files.keys("cmd-up");
    files.write("// shop ");
    files.front(false);
    files.write_out("src/cart.rs", "// another editor\n");
    files.pass(2200);
    assert!(!files.sees("take-theirs"));
    files.front(true);
    assert!(files.sees("take-theirs"));
    files.press("take-theirs");
    assert_eq!(files.on_disk("src/cart.rs"), "// another editor\n");
}

#[gpui::test]
fn hiding_a_search_before_the_delay_skips_the_disk_until_it_is_visible(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.keys("cmd-p");
    files.write("shop");
    files.front(false);
    files.asked();
    files.pass(500);
    assert_eq!(files.asked(), []);
    files.front(true);
    files.pass(500);
    let list = files.asked();
    assert!(
        list.iter()
            .any(|q| matches!(q,Request::Grep{words,..} if words=="shop"))
    );
    files.write("s");
    files.press("changes-tab");
    files.asked();
    files.pass(500);
    assert_eq!(files.asked(), []);
}

#[gpui::test]
fn a_long_tree_draws_only_the_nearby_rows_and_restores_hover_when_still(cx: &mut TestAppContext) {
    let shop = shop();
    for n in 0..300 {
        fs::write(shop.path().join(format!("item-{n:03}")), "total\n").unwrap();
    }
    let mut files = Files::on(cx, shop, None);
    files.press("files-tab");
    assert!(files.sees("leaf-4") && !files.sees("leaf-300"));
    assert!(files.sees("leaves-ready"));
    files.wheel_over("leaf-4", -25.);
    files.pass(119);
    assert!(!files.sees("leaves-ready"));
    files.wheel_over("leaf-4", -9999.);
    files.pass(119);
    assert!(!files.sees("leaves-ready"));
    assert!(files.sees("leaf-300") && !files.sees("leaf-4"));
    files.pass(1);
    assert!(files.sees("leaves-ready"));
    files.press("leaf-300");
    assert!(files.sees("paper-body"));
}

fn hold_preview(slots: &papers::Slots) -> impl Drop + '_ {
    let task = slots.preparing();
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let std::task::Poll::Ready(slot) = std::pin::pin!(task).poll(&mut cx) else {
        panic!("three previews must fit");
    };
    slot
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn a_new_picture_supersedes_the_old_only_when_it_is_ready(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let path = PathBuf::from(&files.root).join("cart.png");
    let draw = |width| {
        image::RgbImage::from_pixel(width, 54, image::Rgb([54, 91, 128]))
            .save(&path)
            .unwrap();
        let done = std::process::Command::new("sips")
            .args(["-s", "format", "heic"])
            .arg(&path)
            .arg("--out")
            .arg(path.with_extension("heic"))
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
    };
    let width = |files: &mut Files| files.cx.debug_bounds("paper-picture").unwrap().size.width;
    draw(100);
    files.link("cart.heic");
    assert_eq!(width(&mut files), px(100.));
    let slots = files.cx.update(|_, cx| desk::preview_slots(cx));
    let (a, _b, _c) = (
        hold_preview(&slots),
        hold_preview(&slots),
        hold_preview(&slots),
    );
    draw(140);
    files.moved();
    files.pass(500);
    assert_eq!(width(&mut files), px(100.));
    assert!(!files.sees("paper-opens"));
    drop(a);
    files.cx.run_until_parked();
    assert_eq!(width(&mut files), px(140.));
}

#[gpui::test]
fn the_fourth_preview_waits_without_holding_up_the_window(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.write_out("shop.csv", "Name,Count\nTea,2\n");
    let slots = files.cx.update(|_, cx| desk::preview_slots(cx));
    let reserve = || hold_preview(&slots);
    let (a, b, _c) = (reserve(), reserve(), reserve());
    files.link("shop.csv");
    files.pass(349);
    assert!(!files.sees("grid") && !files.sees("paper-opens"));
    files.pass(1);
    assert!(files.sees("paper-opens"));
    drop(a);
    files.cx.run_until_parked();
    assert!(files.sees("grid") && !files.sees("paper-opens"));

    let _next = reserve();
    files.write_out("shop.csv", "Name,Count\nMilk,7\n");
    files.pass(500);
    assert!(files.sees("grid") && !files.sees("paper-opens"));
    files.press("paper-back");
    files.press("leaf-0");
    assert!(files.sees("leaf-4"));
    drop(b);
    files.cx.run_until_parked();
    assert!(!files.sees("grid"));
    files.link("shop.csv");
    assert!(files.sees("grid"));
}

#[gpui::test]
fn a_long_markdown_page_offers_three_hundred_more_and_keeps_its_place(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let text = (1..=641)
        .map(|i| format!("Order {i}.\n\n"))
        .collect::<String>();
    files.write_out("long.md", &text);
    files.link("long.md");
    let end = |files: &mut Files| {
        for _ in 0..6 {
            files.cx.update(|window, cx| window.simulate_next_frame(cx));
            files.frame(16);
        }
        files.wheel_over("paper-body", -100_000.);
    };
    assert!(files.sees("part-1") && !files.sees("part-599"));
    end(&mut files);
    assert!(files.sees("page-more") && files.sees("part-599"));
    assert!(!files.sees("part-601"));
    files.press("page-more");
    files.frame(16);
    assert!(files.sees("part-599"));
    end(&mut files);
    assert!(files.sees("page-more") && files.sees("part-1199"));
    assert!(!files.sees("part-1201"));
    files.press("page-more");
    end(&mut files);
    assert!(files.sees("part-1281") && !files.sees("page-more"));
    let add = files.cx.debug_bounds("plus-1281").unwrap().center();
    files
        .cx
        .simulate_mouse_move(add, None, Modifiers::default());
    files.frame(150);
    files.press("plus-1281");
    let field = files
        .cx
        .debug_bounds("note-field")
        .expect("comment on the last block");
    let bottom = files.cx.debug_bounds("paper-body").unwrap().bottom();
    assert!(field.bottom() <= bottom, "{field:?} below {bottom:?}");
    files.write("Which order?");
    files.keys("enter");
    let notes = files.begun();
    assert_eq!(
        (notes[0].from, notes[0].quote.as_str()),
        (1281, "Order 641.")
    );
}

#[gpui::test]
fn a_link_to_the_last_heading_opens_it_before_the_next_portion(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let mut text = String::from("[Go straight to the last order][last]\n\n");
    for i in 1..640 {
        text += &format!("Order {i}.\n\n");
    }
    text += "# Last Order\n\n[last]: #last-order\n";
    files.write_out("orders.md", &text);
    files.link("orders.md");
    let words = files.cx.debug_bounds("part-1").unwrap();
    let at = words.origin + gpui::point(px(90.), px(14.));
    files.cx.simulate_click(at, Modifiers::default());
    files.cx.run_until_parked();
    assert!(files.sees("part-1281") && !files.sees("part-1"));
    files.write_out("orders.md", "# Short\n");
    files.frame(250);
    assert!(files.sees("part-1") && !files.sees("page-more"));
    files.write_out("orders.md", &text);
    files.frame(250);
    assert!(files.sees("part-1"));
    files.wheel_over("paper-body", -100_000.);
    assert!(files.sees("part-1281"));
}

#[gpui::test]
fn the_whole_open_portion_is_present_only_while_selecting_on_the_page(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let text = (1..=370)
        .map(|i| format!("Order number {i}.\n\n"))
        .collect::<String>();
    files.write_out("orders.md", &text);
    files.link("orders.md");
    for _ in 0..5 {
        files.cx.update(|window, cx| window.simulate_next_frame(cx));
        files.frame(16);
    }
    // Finish the panel entrance before comparing absolute coordinates.
    files.frame(300);
    assert!(files.sees("part-1") && !files.sees("part-599"));
    let first = files.cx.debug_bounds("part-1").unwrap();
    let next = files.cx.debug_bounds("part-3").unwrap();
    let begin = first.origin + gpui::point(px(36.), px(15.));
    let end = next.origin + gpui::point(px(236.), px(15.));
    let left = gpui::MouseButton::Left;
    let none = Modifiers::default();
    files.cx.simulate_mouse_down(begin, left, none);
    files.cx.simulate_mouse_move(end, left, none);
    files.frame(16);
    let selected = files.cx.update(gpui_base::TextSelection::selected_text);
    assert!(
        selected.contains("number 1.") && selected.contains("number 2."),
        "{selected:?}"
    );
    for _ in 0..20 {
        files.cx.update(|window, cx| window.simulate_next_frame(cx));
        files.frame(16);
    }
    assert!(files.sees("part-599") && !files.sees("part-601"));
    assert_eq!(files.cx.debug_bounds("part-1"), Some(first));
    files.cx.simulate_mouse_up(end, left, none);
    files.frame(16);
    files.cx.update(gpui_base::TextSelection::clear);
    files.frame(16);
    assert!(files.sees("part-1") && !files.sees("part-599"));
    assert_eq!(files.cx.debug_bounds("part-1"), Some(first));
}

#[gpui::test]
fn dragging_past_the_margin_includes_the_paragraphs_crossed_in_one_stroke(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let text = (1..=370)
        .map(|i| format!("Order number {i}.\n\n"))
        .collect::<String>();
    files.write_out("orders.md", &text);
    files.link("orders.md");
    for _ in 0..5 {
        files.cx.update(|window, cx| window.simulate_next_frame(cx));
        files.frame(16);
    }
    files.frame(300);
    let first = files.cx.debug_bounds("part-1").unwrap();
    let next = files.cx.debug_bounds("part-3").unwrap();
    let begin = first.origin + gpui::point(px(36.), px(15.));
    let end = next.origin + gpui::point(px(236.), px(15.));
    let left = gpui::MouseButton::Left;
    let none = Modifiers::default();
    files.cx.simulate_mouse_down(begin, left, none);
    files.cx.simulate_mouse_move(end, left, none);
    files.frame(16);
    files.cx.simulate_event(ScrollEvent {
        position: end,
        delta: ScrollDelta::Pixels(gpui::point(px(0.), px(-100_000.))),
        ..Default::default()
    });
    files.frame(16);
    let last = files.cx.debug_bounds("part-599").unwrap();
    let to = last.origin + gpui::point(px(242.), px(15.));
    files.cx.simulate_mouse_move(to, left, none);
    files.cx.simulate_mouse_up(to, left, none);
    files.frame(16);
    let selected = files.cx.update(gpui_base::TextSelection::selected_text);
    let numbers: Vec<usize> = selected
        .split_whitespace()
        .filter_map(|s| s.strip_suffix('.')?.parse().ok())
        .collect();
    assert_eq!(numbers, (1..=300).collect::<Vec<_>>());
    assert!(!selected.contains("more") && !selected.contains("301."));
}

#[gpui::test]
fn the_comment_list_replaces_the_selection_offer_and_jumps_to_the_saved_line(
    cx: &mut TestAppContext,
) {
    let mut files = Files::open(cx);
    files.cart();
    files.press("paper-body");
    files.keys("cmd-up down");
    files.press("paper-comment");
    assert!(files.sees("note-field"));
    files.write("Which order?");
    files.keys("enter");
    assert_eq!(files.begun()[0].from, 2);
    let at = files.cx.debug_bounds("paper-body").unwrap().origin;
    let left = gpui::MouseButton::Left;
    let no = Modifiers::default();
    let from = at + gpui::point(px(48.), px(10.));
    let to = at + gpui::point(px(111.), px(10.));
    files.cx.simulate_mouse_down(from, left, no);
    files.cx.simulate_mouse_move(to, left, no);
    files.cx.simulate_mouse_up(to, left, no);
    files.frame(110);
    assert!(files.sees("paper-offer"));
    files.press("paper-cards");
    assert!(files.sees("paper-notes") && files.sees("note-0"));
    assert!(!files.sees("paper-offer"));
    files.press("note-0");
    assert!(!files.sees("paper-notes") && !files.sees("paper-offer"));
    files.keys("cmd-shift-m");
    assert!(files.sees("note-field"));
    files.write("Again");
    files.keys("enter");
    let notes = files.begun();
    assert_eq!(notes.len(), 2);
    assert!(
        notes
            .iter()
            .all(|n| n.from == 2 && n.to == 2 && n.quote.contains("one();"))
    );
}

#[gpui::test]
fn preview_switch_survives_reopening_the_window(cx: &mut TestAppContext) {
    let home = TempDir::new().unwrap();
    let kept = Some(home.path().join("window.json"));
    let mut files = Files::on(cx, shop(), kept.clone());
    super::reading::option(&mut files, "предпросмотр локальных", "settings-web-preview");
    files.pass(1000);
    let mut files = Files::on(cx, files._shop, kept);
    files.write_out("shop.html", "<title>Shop</title>");
    files.link("shop.html");
    assert!(files.sees("paper-body"));
    assert!(!files.sees("paper-drawn"));
}
