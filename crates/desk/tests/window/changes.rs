//! What changed in the checkout, beside the conversation, and the comments on it.

mod guide;
mod turns;

use super::*;
use desk::{Note, Tab};

const SHOP: &str = "/w/shop";
const PATCH: &str = "@@ -1,4 +1,4 @@ fn total\n one\n-two\n-three\n+second\n+third\n four\n";

#[gpui::test]
fn a_raw_git_failure_is_visible_only_in_the_tooltip(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.adapter(true);
    scene.keys("cmd-shift-g");
    scene.hear(vec![Word::News(News::Changes {
        folder: SHOP.into(),
        changes: Err(talk::Trouble::Says("git could not read shop".into())),
    })]);
    let tree = serde_json::to_string(&scene.tree()).unwrap();
    assert!(
        tree.contains("It didn't work. Hover to see the details"),
        "{tree}"
    );
    assert!(!tree.contains("git could not read shop"));
    assert!(!scene.sees("tip: git could not read shop"));
    scene.hover("why");
    scene.frame(850);
    assert!(scene.sees("tip: git could not read shop"));
    scene.changes(state());
    scene.hover("row-a");
    assert!(!scene.sees("tip: git could not read shop"));
}

fn changed(path: &str, how: How, version: &str) -> Changed {
    Changed {
        path: path.into(),
        how,
        added: 2,
        removed: 2,
        version: version.into(),
    }
}

fn state() -> Changes {
    let tree = |path: &str, branch: &str| Tree {
        path: path.into(),
        branch: Some(branch.into()),
    };
    Changes {
        branch: Some("delivery".into()),
        base: Some("main".into()),
        trees: vec![tree(SHOP, "delivery"), tree("/w/shop-two", "two")],
        work: vec![
            changed("a.rs", How::Changed, "1"),
            changed("b.rs", How::New, "1"),
            changed("Cargo.lock", How::Changed, "1"),
        ],
        done: vec![],
        commits: vec![Commit {
            id: "c1".into(),
            at: 1,
            title: "The first".into(),
        }],
    }
}

fn wants(files: &[(&str, bool)]) -> Request {
    let files = files.iter().map(|(path, new)| Wanted {
        path: path.to_string(),
        new: *new,
        version: "1".into(),
    });
    Request::Diffs {
        folder: SHOP.into(),
        scope: Scope::Work,
        files: files.collect(),
    }
}

impl Scene {
    fn changes(&mut self, changes: Changes) {
        self.hear(vec![Word::News(News::Changes {
            folder: SHOP.into(),
            changes: Ok(Box::new(changes)),
        })]);
    }

    fn diff(&mut self, path: &str, version: &str) {
        let diff = Diff::from_patch(PATCH);
        self.hear(vec![Word::News(News::Diffs {
            folder: SHOP.into(),
            scope: Scope::Work,
            diffs: vec![(path.into(), version.into(), diff)],
        })]);
    }

    /// The panel with the diff of the first file in it.
    pub(super) fn beside(cx: &mut TestAppContext, head: Head) -> Self {
        let mut scene = Self::with(cx, head);
        scene.keys("cmd-shift-g");
        scene.changes(state());
        scene.diff("a.rs", "1");
        scene.asked();
        scene
    }

    fn at(&mut self, what: &'static str) -> gpui::Point<gpui::Pixels> {
        let bounds = self.cx.debug_bounds(what);
        bounds
            .unwrap_or_else(|| panic!("{what} is not on the screen"))
            .center()
    }

    pub fn drag(&mut self, from: &'static str, to: &'static str) {
        let (from, to) = (self.at(from), self.at(to));
        let (left, none) = (gpui::MouseButton::Left, Modifiers::default());
        self.cx.simulate_mouse_down(from, left, none);
        self.cx.simulate_mouse_move(to, left, none);
        self.cx.simulate_mouse_up(to, left, none);
        self.cx.run_until_parked();
    }

    fn notes(&self) -> Vec<Note> {
        self.desk(|d| d.kept.notes.all.clone())
    }

    pub(super) fn comment(&mut self, line: &'static str, words: &str) {
        self.press(line);
        self.write(words);
        self.keys("enter");
    }

    fn tab(&self) -> Option<Tab> {
        self.desk(|d| d.kept.panel.tab)
    }

    pub fn pass(&mut self, ms: u64) {
        self.cx.executor().advance_clock(Duration::from_millis(ms));
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn the_panel_opens_beside_the_thread_and_closes_by_the_same_key(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    assert!(!scene.sees("changes"));
    scene.keys("cmd-shift-g");
    assert!(scene.sees("changes"));
    let follow = |folder: Option<&str>| Request::Follow {
        folder: folder.map(str::to_owned),
    };
    let read = Request::Changes {
        folder: SHOP.into(),
    };
    assert_eq!(scene.asked(), [follow(Some(SHOP)), read.clone()]);
    // What moves meanwhile is read once the first answer is here.
    let moved = || {
        vec![Word::News(News::Moved {
            folder: SHOP.into(),
        })]
    };
    scene.hear(moved());
    assert_eq!(scene.asked(), []);
    scene.changes(state());
    assert_eq!(scene.asked(), [read, wants(&[("a.rs", false)])]);
    scene.press("changes-tab");
    assert_eq!((scene.tab(), scene.asked()), (None, vec![follow(None)]));
    // The key that closes takes the panel only from the person who is in it.
    scene.press("changes-tab");
    scene.changes(state());
    scene.press("file-1");
    scene.keys("cmd-w");
    assert_eq!(scene.tab(), None);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    // The keyboard is in the field again.
    scene.write("hi");
    assert_eq!(scene.field(), "hi");
}

#[gpui::test]
fn a_file_shows_its_diff_once_it_is_read(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    assert!(scene.sees("old-2") && scene.sees("new-3"));
    scene.press("file-1");
    assert_eq!(scene.asked(), [wants(&[("b.rs", true)])]);
    // The diff before stays, but not for long.
    assert!(scene.sees("new-3"));
    scene.pass(210);
    assert!(!scene.sees("new-3"));
    scene.diff("b.rs", "1");
    assert!(scene.sees("new-3"));
    // Only what moved on is read again, and the old diff stays until then.
    let mut state = state();
    state.work[1].version = "2".into();
    scene.changes(state);
    let asked = scene.asked();
    let [Request::Diffs { files, .. }] = &asked[..] else {
        panic!("{asked:?}");
    };
    assert_eq!(
        (files.len(), files[0].version.as_str()),
        (1, "2"),
        "{asked:?}"
    );
    assert!(scene.sees("new-3"));
}

#[gpui::test]
fn all_files_stand_in_a_row_with_the_dull_ones_folded(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.press("in-a-row");
    assert_eq!(scene.asked(), [wants(&[("b.rs", true)])]);
    scene.diff("b.rs", "1");
    // A head and six lines of the first file.
    assert!(scene.sees("head-0") && scene.sees("head-7"));
    scene.press("head-0");
    assert!(scene.sees("head-1"));
    // The lock file is unfolded by hand.
    scene.press("head-8");
    assert_eq!(scene.asked(), [wants(&[("Cargo.lock", false)])]);
    scene.press("as-a-tree");
    let panel = scene.desk(|d| d.kept.panel.clone());
    assert!(panel.row && panel.tree);
}

#[gpui::test]
fn the_menu_offers_the_last_twelve_commits_and_work_alone(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    let mut changes = state();
    changes.commits = (1..=15)
        .rev()
        .map(|n| Commit {
            id: format!("c{n}"),
            title: format!("Shop {n}"),
            at: n,
        })
        .collect();
    scene.changes(changes);
    scene.asked();
    scene.press("view");
    assert!(scene.sees("line-15") && !scene.sees("line-16"));
    scene.wheel_over("popup: view", -480.);
    scene.press("line-15");
    assert_eq!(
        scene.asked(),
        [Request::Commit {
            folder: SHOP.into(),
            commit: "c4".into()
        }]
    );
    scene.press("view");
    scene.wheel_over("popup: view", 480.);
    scene.press("line-1");
    assert!(scene.sees("file-0") && scene.sees("file-1"));
}

#[gpui::test]
fn a_commit_filter_does_not_hide_another_checkout_or_a_change_opened_from_files(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.press("view");
    scene.press("line-4");
    assert!(!scene.sees("file-0"));
    scene.press("tree");
    scene.press("line-1");
    let other = "/w/shop-two";
    scene.hear(vec![Word::News(News::Changes {
        folder: other.into(),
        changes: Ok(Box::new(state())),
    })]);
    assert!(scene.sees("file-0") && scene.sees("file-1"));
    scene.press("view");
    scene.press("line-4");
    assert!(!scene.sees("file-0"));
    scene.asked();
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene
        .cx
        .update(|_, cx| model.update(cx, |m, cx| m.show_change("b.rs".into(), cx)));
    scene.cx.run_until_parked();
    assert!(scene.sees("file-0") && scene.sees("file-1"));
    assert!(scene.asked().iter().any(|r| matches!(r, Request::Diffs {folder, files,scope: Scope::Work} if folder == other && files[0].path == "b.rs")));
}

#[gpui::test]
fn one_commit_is_looked_at_and_left_by_the_key_that_closes(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.write("stay");
    scene.press("view");
    // All, not committed, a rule, a head, the commit.
    scene.press("line-4");
    let read = Request::Commit {
        folder: SHOP.into(),
        commit: "c1".into(),
    };
    assert_eq!(scene.asked(), [read]);
    assert!(!scene.sees("file-0"));
    scene.hear(vec![Word::News(News::Commit {
        folder: SHOP.into(),
        commit: "c1".into(),
        files: Ok(vec![changed("z.rs", How::Added, "1")]),
    })]);
    assert!(scene.sees("file-0") && !scene.sees("file-1"));
    // Choosing the commit is itself a press in the panel. The close key
    // must not close the chat even if the person was writing there before.
    scene.keys("cmd-w");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert!(scene.sees("file-1"));
    scene.pass(300);
    scene.keys("cmd-w");
    assert_eq!(scene.tab(), None);
    assert_eq!(scene.field(), "stay");
}

#[gpui::test]
fn each_project_remembers_its_own_panel_checkout(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    let site = Row {
        project: "/w/site".into(),
        folder: "/w/site".into(),
        ..row("b", 2, Status::Idle)
    };
    scene.rows(vec![site], &[]);
    scene.press("tree");
    scene.press("line-1");
    assert_eq!(scene.model(Model::root).as_deref(), Some("/w/shop-two"));
    scene.hear(vec![Word::News(News::Changes {
        folder: "/w/shop-two".into(),
        changes: Ok(Box::new(state())),
    })]);
    scene.go(Page::Chat("b".into()));
    assert_eq!(scene.model(Model::root).as_deref(), Some("/w/site"));
    scene.go(Page::Chat("a".into()));
    assert_eq!(scene.model(Model::root).as_deref(), Some("/w/shop-two"));
    scene.press("tree");
    scene.press("line-0");
    assert_eq!(scene.model(Model::root).as_deref(), Some(SHOP));
}

#[gpui::test]
fn another_worktree_is_shown_until_it_is_gone(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.press("tree");
    scene.press("line-1");
    let two = "/w/shop-two".to_owned();
    let asked = [
        Request::Follow {
            folder: Some(two.clone()),
        },
        Request::Changes {
            folder: two.clone(),
        },
    ];
    assert_eq!(scene.asked(), asked);
    scene.hear(vec![Word::News(News::Changes {
        folder: two,
        changes: Err(Trouble::Gone),
    })]);
    let back = Request::Follow {
        folder: Some(SHOP.into()),
    };
    assert_eq!(scene.asked()[0], back);
    assert!(scene.sees("file-0"));
}

#[gpui::test]
fn a_comment_is_written_on_lines_and_stands_under_them(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.press("new-2");
    scene.write("why");
    scene.keys("shift-enter");
    scene.write("so?");
    // The words go along to other lines of the file.
    let before = scene.at("note-field").y;
    scene.drag("old-2", "new-3");
    assert!(scene.at("note-field").y > before);
    assert!(scene.cx.debug_bounds("note-field").unwrap().top() > scene.at("new-3").y);
    scene.keys("enter");
    let notes = scene.notes();
    let [note] = &notes[..] else {
        panic!("{notes:?}");
    };
    // Of deleted and new lines the new ones count.
    let is = (note.from, note.to, note.old, note.quote.as_str());
    assert_eq!(is, (2, 3, false, "second\nthird"));
    assert_eq!((note.text.as_str(), note.root.as_str()), ("why\nso?", SHOP));
    assert!(scene.sees("note-0") && !scene.sees("note-field"));
    scene.comment("old-3", "it was better");
    assert!(scene.notes()[1].old);
    // One that is dropped, and one without words, are none.
    scene.press("new-1");
    scene.write("no");
    scene.keys("escape");
    scene.press("new-1");
    scene.keys("enter");
    assert_eq!(scene.notes().len(), 2);
    assert!(!scene.sees("note-field"));
    // It is changed in its place.
    scene.press("edit-note-0");
    assert!(scene.sees("note-field") && !scene.sees("note-0"));
    scene.write("!");
    scene.keys("enter");
    assert_eq!(scene.notes()[0].text, "why\nso?!");
    scene.press("drop-note-0");
    assert_eq!(scene.notes().len(), 1);
}

#[gpui::test]
fn the_unfinished_comment_moves_at_once_even_when_its_height_stays_the_same(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.press("new-3");
    scene.write("first");
    let below = scene.at("note-field").y;
    scene.press("new-1");
    assert!(scene.at("note-field").y < below);
    assert!(scene.at("note-field").y < scene.at("old-2").y);
    assert!(scene.at("note-field").y > scene.at("new-1").y);
    scene.write("!");
    scene.keys("enter");
    let notes = scene.notes();
    assert_eq!(notes.len(), 1);
    assert_eq!(
        (notes[0].from, notes[0].to, notes[0].text.as_str()),
        (1, 1, "first!")
    );
}

#[gpui::test]
fn the_field_grows_to_eight_lines_and_keeps_the_rest(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.press("new-2");
    let mut sizes = vec![];
    for n in 1..=10 {
        if n > 1 {
            scene.keys("shift-enter");
        }
        scene.write("a");
        sizes.push(scene.cx.debug_bounds("note-field").unwrap().size.height);
    }
    assert!(sizes[..8].windows(2).all(|p| p[0] < p[1]), "{sizes:?}");
    assert!(sizes[7..].iter().all(|h| *h == sizes[7]), "{sizes:?}");
    scene.keys("enter");
    assert_eq!(scene.notes()[0].text, ["a"; 10].join("\n"));
}

#[gpui::test]
fn a_comment_that_was_begun_waits_with_its_file(cx: &mut TestAppContext) {
    let file = std::env::temp_dir().join(format!("hn-begun-{}.json", std::process::id()));
    let rows = || vec![row("a", 1, Status::Idle)];
    let mut scene = Scene::new(cx, Some(file.clone()), rows());
    scene.go(Page::Chat("a".into()));
    scene.keys("cmd-shift-g");
    scene.changes(state());
    scene.diff("a.rs", "1");
    scene.press("new-2");
    scene.write("half a tho");
    scene.press("file-1");
    scene.diff("b.rs", "1");
    assert!(!scene.sees("note-field"));
    scene.press("file-0");
    assert!(scene.sees("note-field"));
    scene.pass(500);
    // Also after a restart; the keyboard stays where it is.
    let mut scene = Scene::new(cx, Some(file.clone()), rows());
    scene.changes(state());
    scene.diff("a.rs", "1");
    assert!(scene.sees("note-field"));
    scene.write("mine");
    assert_eq!(scene.field(), "mine");
    scene.press("add-note");
    assert_eq!(scene.notes()[0].text, "half a tho");
    std::fs::remove_file(file).unwrap();
}

#[gpui::test]
fn a_terminal_receives_comments_and_guest_words_as_drafts_for_its_own_lease(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::beside(cx, Head::default());
    let launches = super::pages::record_launches(&mut scene);
    let received = Rc::new(RefCell::new(Vec::new()));
    let record = received.clone();
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene.cx.update(|_, cx| {
        cx.subscribe(&model, move |_, event: &desk::Happened, _| {
            if let desk::Happened::PasteAgent {
                lease,
                words,
                notes,
            } = event
            {
                record
                    .borrow_mut()
                    .push((lease.clone(), words.clone(), notes.clone()));
            }
        })
        .detach();
    });
    scene.keys("cmd-l");
    scene.write("old draft");
    scene.comment("new-2", "better name");
    let mut current = scene.desk(|desk| desk.open().unwrap().clone());
    current.terminal = Some("shop-cli".into());
    scene.rows(vec![current], &[]);
    // The running terminal can still receive a paste during engine startup.
    scene.cx.update(|_, cx| {
        model.update(cx, |m, _| m.desk.engine = desk::Engine::Connecting);
    });
    scene.press("send-notes");
    let mut last = 0;
    scene.cx.update(|_, cx| {
        model.update(cx, |m, cx| {
            let msg = serde_json::json!({"what":"words","at":feed::now(),"row":{"text":"review"}});
            m.from_guest(msg.clone(), &mut last, cx);
            m.from_guest(msg, &mut last, cx);
        })
    });
    scene.cx.run_until_parked();
    assert_eq!(
        received.borrow().as_slice(),
        [
            (
                "shop-cli".into(),
                "Comments on the code:\n\na.rs:2\n> second\n\nComment: better name".into(),
                vec![scene.notes()[0].id.clone()]
            ),
            ("shop-cli".into(), "review".into(), vec![])
        ]
    );
    assert!(scene.sent().is_empty() && launches.borrow().is_empty());
    assert_eq!(scene.field(), "old draft");
    // The host has not confirmed the paste.
    assert_eq!(scene.notes()[0].sent, 0);
}

#[gpui::test]
fn comments_go_with_the_next_message_once(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    assert!(!scene.sees("notes-chip"));
    scene.comment("new-2", "a better name");
    assert!(scene.sees("notes-chip") && scene.sees("send-notes"));
    // Taken off, it waits beside the code.
    scene.press("notes-off");
    assert!(!scene.sees("notes-chip"));
    scene.keys("cmd-l");
    scene.write("hello");
    scene.keys("enter");
    assert_eq!(scene.sent(), [("hello".into(), false)]);
    scene.comment("new-3", "and here");
    scene.keys("cmd-l");
    scene.write("fix these");
    scene.keys("enter");
    let words = "fix these\n\nComments on the code:\n\na.rs:3\n> third\n\nComment: and here";
    assert_eq!(scene.sent(), [(words.into(), false)]);
    let first = scene.last.get();
    assert!(!scene.sees("notes-chip"));
    // The button beside the code sends also what was taken off.
    scene.press("send-notes");
    let words = "Comments on the code:\n\na.rs:2\n> second\n\nComment: a better name";
    assert_eq!(scene.sent(), [(words.into(), false)]);
    let second = scene.last.get();
    assert!(scene.notes().iter().all(|n| n.sent == 0));
    assert!(!scene.sees("send-notes"));
    scene.hear(vec![Word::News(News::Reply {
        to: second,
        error: None,
    })]);
    assert!(scene.notes()[0].sent > 0 && scene.notes()[1].sent == 0);
    scene.hear(vec![Word::News(News::Reply {
        to: first,
        error: None,
    })]);
    assert!(scene.notes().iter().all(|n| n.sent > 0));
    // A comment that is changed has to go again.
    scene.press("edit-note-0");
    scene.write("r");
    scene.keys("enter");
    assert!(scene.sees("send-notes"));
}

#[gpui::test]
fn comments_answer_no_question_unless_they_are_sent_with_an_answer(cx: &mut TestAppContext) {
    let head = Head {
        status: Status::Blocked,
        asks: vec![leave("x")],
        ..Head::default()
    };
    let mut scene = Scene::beside(cx, head);
    scene.comment("new-2", "one");
    scene.keys("cmd-l");
    scene.write("half");
    scene.press("send-notes");
    let sent = scene.sent();
    assert!(sent[0].0.starts_with("Comments on the code:"), "{sent:?}");
    assert_eq!(scene.field(), "half");
    scene.comment("new-3", "two");
    scene.keys("cmd-l enter");
    let answers = scene.answers();
    let [Answer::Deny(why)] = &answers[..] else {
        panic!("{answers:?}");
    };
    assert!(why.starts_with("half\n\nComments on the code:"), "{why}");
}

#[gpui::test]
fn comments_without_a_thread_begin_one(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.comment("new-2", "one");
    scene.go(Page::New);
    scene.press("send-notes");
    // The second agent.
    scene.press("line-1");
    assert_eq!(scene.desk(|d| d.kept.agent.clone()), "codex");
    assert!(scene.sees("notes-chip"));
    scene.asked();
    scene.keys("enter");
    let asked = scene.asked();
    let [
        Request::New { folder, agent, .. },
        Request::Send { message, .. },
        ..,
    ] = &asked[..]
    else {
        panic!("{asked:?}");
    };
    assert_eq!((folder.as_str(), agent.as_str()), (SHOP, "codex"));
    assert!(message.text.starts_with("Comments on the code:"));
    let title = scene.desk(|d| d.rows()[0].title.clone());
    assert_eq!(title, Title::Words("Comments on the code".into()));
}

#[gpui::test]
fn without_a_repository_the_panel_says_why(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.keys("cmd-shift-g");
    scene.hear(vec![Word::News(News::Changes {
        folder: SHOP.into(),
        changes: Err(Trouble::NoRepository),
    })]);
    assert!(scene.sees("why") && !scene.sees("file-0"));
    scene.changes(Changes::default());
    assert!(scene.sees("why"));
    scene.changes(state());
    assert!(!scene.sees("why"));
}

#[gpui::test]
fn comment_hints_follow_the_field_when_the_pointer_is_elsewhere(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene
        .cx
        .simulate_resize(gpui::size(gpui::px(1350.), gpui::px(920.)));
    scene.cx.run_until_parked();
    scene.press("new-2");
    scene.cx.simulate_mouse_move(
        gpui::point(gpui::px(1200.), gpui::px(890.)),
        gpui::MouseButton::Left,
        Modifiers::default(),
    );
    scene.write("@ca");
    scene.hear(vec![Word::News(News::Found {
        folder: SHOP.into(),
        words: "ca".into(),
        files: (0..40).map(|i| format!("cart{i}.rs")).collect(),
    })]);
    let field = scene.cx.debug_bounds("note-field").unwrap();
    let hints = scene.cx.debug_bounds("hints").unwrap();
    assert!(hints.top() >= field.bottom(), "{hints:?} for {field:?}");
    assert!((280.0..=296.0).contains(&f32::from(hints.size.height)));
    scene.keys("down enter");
    assert!(scene.sees("note-field") && !scene.sees("hints"));
}

#[gpui::test]
fn a_comment_has_files_and_skills_to_choose_from(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.press("new-2");
    scene.write("as in @ca");
    let asked = scene.asked();
    let find = |r: &Request| matches!(r, Request::Find { words, .. } if words == "ca");
    assert!(asked.iter().any(find), "{asked:?}");
    scene.hear(vec![Word::News(News::Found {
        folder: SHOP.into(),
        words: "ca".into(),
        files: vec!["src/cart.rs".into()],
    })]);
    assert!(scene.sees("hint-0"));
    // Enter takes the file and does not add the comment yet.
    scene.keys("enter");
    assert!(scene.sees("note-field"));
    scene.write("/re");
    let command = |name: &str, first| Command {
        name: name.into(),
        about: String::new(),
        first,
    };
    scene.hear(vec![Word::News(News::Commands {
        agent: "claude".into(),
        folder: SHOP.into(),
        commands: Some(vec![command("review", false), command("resume", true)]),
    })]);
    // A command that has to stand first is of no use here.
    assert!(scene.sees("hint-0") && !scene.sees("hint-1"));
    scene.keys("escape enter");
    assert_eq!(scene.notes()[0].text, "as in @src/cart.rs /re");
}

#[gpui::test]
fn the_panel_and_its_list_are_dragged_to_a_size_that_is_kept(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    let (left, none) = (gpui::MouseButton::Left, Modifiers::default());
    let pull = |scene: &mut Scene, what: &'static str, x: f32, y: f32| {
        let from = scene.at(what);
        let to = from + gpui::point(gpui::px(x), gpui::px(y));
        scene.cx.simulate_mouse_down(from, left, none);
        // The first move begins it.
        for at in [from + (to - from) / 2., to, to] {
            scene.cx.simulate_mouse_move(at, left, none);
        }
        scene.cx.simulate_mouse_up(to, left, none);
        scene.cx.run_until_parked();
        let moved = scene.at(what) - to;
        (f32::from(moved.x).abs(), f32::from(moved.y).abs())
    };
    assert!(pull(&mut scene, "pull-panel", 60., 0.).0 < 3.);
    assert!(pull(&mut scene, "pull-files", 0., -20.).1 < 3.);
    let panel = scene.desk(|d| d.kept.panel.clone());
    assert!(panel.split > 0. && panel.code < 560.);
    // The narrowest it gets.
    pull(&mut scene, "pull-panel", 900., 0.);
    assert_eq!(scene.desk(|d| d.kept.panel.code), 300.);
}

#[gpui::test]
fn each_checkout_is_as_it_was_left(cx: &mut TestAppContext) {
    let site = Row {
        folder: "/w/site".into(),
        ..row("b", 2, Status::Idle)
    };
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle), site]);
    scene.go(Page::Chat("a".into()));
    scene.keys("cmd-shift-g");
    scene.changes(state());
    scene.diff("a.rs", "1");
    scene.press("in-a-row");
    scene.press("head-0");
    let root = |scene: &Scene| scene.model(|m| m.checkout().map(|c| c.root.clone()));
    assert_eq!(root(&scene).as_deref(), Some(SHOP));
    // The panel goes with the thread, and with the folder of the next one.
    scene.go(Page::Chat("b".into()));
    assert_eq!(root(&scene).as_deref(), Some("/w/site"));
    assert!(scene.sees("changes") && !scene.sees("file-0"));
    scene.go(Page::New);
    let folder = scene.desk(|d| d.kept.folder.clone());
    assert_eq!(root(&scene), Some(folder));
    // The fold is where it was, and nothing had to be read for it.
    scene.go(Page::Chat("a".into()));
    assert!(scene.sees("head-0") && scene.sees("head-1"));
    assert!(!scene.sees("new-1"));
}

#[gpui::test]
fn the_list_counts_the_comments_that_wait(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    assert!(!scene.sees("waits-0"));
    scene.comment("new-2", "one");
    scene.comment("new-3", "two");
    assert!(scene.sees("waits-0") && !scene.sees("waits-1"));
    scene.press("send-notes");
    assert!(!scene.sees("waits-0"));
}

#[gpui::test]
fn a_double_press_opens_a_changed_file(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.keys("cmd-shift-g");
    let mut state = state();
    state.work[1].how = How::Deleted;
    scene.changes(state);
    scene.diff("a.rs", "1");
    let twice = |scene: &mut Scene, what| {
        let at = scene.at(what);
        for click_count in [1, 2] {
            let (button, modifiers) = (gpui::MouseButton::Left, Modifiers::default());
            scene.cx.simulate_event(gpui::MouseDownEvent {
                position: at,
                button,
                modifiers,
                click_count,
                first_mouse: false,
            });
            scene.cx.simulate_event(gpui::MouseUpEvent {
                position: at,
                button,
                modifiers,
                click_count,
            });
        }
        scene.cx.run_until_parked();
    };
    twice(&mut scene, "file-0");
    assert_eq!(scene.tab(), Some(Tab::Files));
    scene.press("paper-back");
    assert_eq!(scene.tab(), Some(Tab::Changes));
    // The button is there once the mouse is over the row.
    let over = scene.at("file-0");
    scene
        .cx
        .simulate_mouse_move(over, None, Modifiers::default());
    scene.press("open-0");
    assert_eq!(scene.tab(), Some(Tab::Files));
    scene.press("paper-back");
    // One that is deleted is only looked at.
    assert!(!scene.sees("open-1"));
    twice(&mut scene, "file-1");
    assert_eq!(scene.tab(), Some(Tab::Changes));
}

#[gpui::test]
fn at_window_zoom_the_splitter_tracks_platform_points_after_resize(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    let (left, none) = (gpui::MouseButton::Left, Modifiers::default());
    for zoom in [1.5, 0.8, 1.0] {
        scene.cx.update(|w, cx| {
            w.set_content_zoom(zoom, cx);
            w.bounds_changed(cx);
        });
        scene.cx.run_until_parked();
        let physical = |scene: &mut Scene| scene.at("pull-panel").map(|p| p * zoom);
        let from = physical(&mut scene);
        let to = from + gpui::point(gpui::px(30.), gpui::px(0.));
        scene.cx.simulate_mouse_down(from, left, none);
        for at in [from + (to - from) / 2., to, to] {
            scene.cx.simulate_mouse_move(at, left, none);
        }
        scene.cx.simulate_mouse_up(to, left, none);
        scene.cx.run_until_parked();
        let delta = f32::from(physical(&mut scene).x - to.x);
        assert!(delta.abs() < 4., "zoom {zoom}, off by {delta} points");
    }
}

#[gpui::test]
fn reopening_the_panel_shows_the_last_checkout_while_refreshing(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    assert!(scene.sees("file-0"));
    scene.press("changes-tab");
    assert_eq!(scene.tab(), None);
    assert!(!scene.sees("file-0"));
    scene.asked();
    scene.press("changes-tab");
    assert!(scene.sees("file-0"));
    assert!(scene.asked().contains(&Request::Changes {
        folder: SHOP.into()
    }));
    let mut clean = state();
    clean.work.clear();
    scene.changes(clean);
    assert!(!scene.sees("file-0"));
}

#[gpui::test]
fn refused_comments_go_back_to_their_lines_without_becoming_draft_text(cx: &mut TestAppContext) {
    for asks in [false, true] {
        let head = if asks {
            Head {
                status: Status::Blocked,
                asks: vec![leave("run")],
                ..Head::default()
            }
        } else {
            Head::default()
        };
        let mut scene = Scene::beside(cx, head);
        scene.comment("new-2", "check this");
        scene.keys("cmd-l");
        scene.write("look here");
        // The send button slides out from behind the opening panel.
        scene.frame(190);
        scene.press("send");
        let first = scene.asked();
        assert!(!scene.sees("notes-chip"));
        assert!(
            first
                .iter()
                .any(|r| matches!(r, Request::Send { .. } | Request::Answer { .. }))
        );
        scene.write("then here");
        scene.hear(vec![Word::News(News::Reply {
            to: scene.last.get(),
            error: Some(Refusal::InUse),
        })]);
        assert_eq!(scene.field(), "look here\n\nthen here");
        assert!(scene.sees("notes-chip") && scene.sees("send-notes"));
        scene.press("send");
        let request = scene
            .asked()
            .into_iter()
            .find_map(|r| match r {
                Request::Send { message, .. } if !asks => Some(message.text),
                Request::Answer {
                    answer: Answer::Deny(words),
                    ..
                } if asks => Some(words),
                _ => None,
            })
            .unwrap();
        assert!(request.starts_with("look here\n\nthen here\n\nComments on the code:"));
        assert_eq!(request.matches("Comment: check this").count(), 1);
    }
}

#[gpui::test]
fn returned_permission_text_stays_apart_when_its_comments_are_still_waiting(
    cx: &mut TestAppContext,
) {
    let permission = |id| Head {
        status: Status::Blocked,
        asks: vec![leave(id)],
        ..Head::default()
    };
    let mut scene = Scene::beside(cx, permission("old"));
    scene.comment("new-2", "check this");
    scene.keys("cmd-l");
    scene.write("look here");
    scene.frame(190);
    scene.press("send");
    assert_eq!(scene.answers().len(), 1);
    scene.write("then here");
    scene.hear(vec![Word::News(News::Reply {
        to: scene.last.get(),
        error: Some(Refusal::NotReceived),
    })]);
    assert_eq!(scene.field(), "look here\n\nthen here");
    assert!(scene.sees("notes-chip"));
    look_at_the_card();
    scene.press("allow");
    assert_eq!(scene.answers(), [Answer::Allow]);
    scene.tell("a", permission("new"));
    assert!(scene.field().is_empty());
    scene.write("instead");
    scene.keys("enter");
    let answers = scene.answers();
    let [Answer::Deny(words)] = &answers[..] else {
        panic!("{answers:?}");
    };
    assert!(words.starts_with("instead\n\nComments on the code:"));
    assert_eq!(words.matches("Comment: check this").count(), 1);
    assert!(!words.contains("look here") && !words.contains("then here"));
    scene.tell("a", Head::default());
    scene.frame(240);
    scene.press("park-draft");
    assert_eq!(scene.field(), "look here\n\nthen here");
}

#[gpui::test]
fn the_first_answer_keeps_its_comment_until_the_last_one_gets_through(cx: &mut TestAppContext) {
    for cancel in [false, true] {
        let head = Head {
            status: Status::Blocked,
            asks: vec![super::cards::question("q", &["first", "last"])],
            ..Default::default()
        };
        let mut scene = Scene::beside(cx, head);
        scene.comment("new-2", "look here");
        scene.keys("cmd-l");
        scene.write("green");
        scene.frame(190);
        scene.press("send");
        assert!(scene.answers().is_empty() && !scene.sees("notes-chip"));
        assert_eq!(scene.notes()[0].sent, 0);
        if cancel {
            scene.tell("a", Head::default());
            assert!(scene.sees("notes-chip") && scene.sees("send-notes"));
            continue;
        }
        scene.frame(220);
        look_at_the_card();
        for attempt in 0..2 {
            scene.press("option-0");
            let answers = scene.answers();
            let [Answer::Chosen(chosen)] = &answers[..] else {
                panic!("{answers:?}")
            };
            assert!(chosen["first"][0].ends_with("Comment: look here"));
            assert_eq!(chosen["last"], ["red"]);
            assert_eq!(scene.notes()[0].sent, 0);
            let error = (attempt == 0).then_some(Refusal::InUse);
            scene.hear(vec![Word::News(News::Reply {
                to: scene.last.get(),
                error,
            })]);
            assert!(!scene.sees("notes-chip"));
        }
        assert!(scene.notes()[0].sent > 0);
        assert!(!scene.sees("send-notes"));
    }
}

#[gpui::test]
fn a_new_edit_to_a_comment_survives_the_old_receipt(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.comment("new-2", "fix this");
    scene.press("send-notes");
    let id = scene.last.get();
    scene.press("edit-note-0");
    scene.write(" again");
    scene.keys("enter");
    assert!(scene.sees("send-notes"));
    scene.hear(vec![Word::News(News::Reply {
        to: id,
        error: None,
    })]);
    assert_eq!(scene.notes()[0].sent, 0);
    assert!(scene.sees("notes-chip") && scene.sees("send-notes"));
    scene.press("send-notes");
    let second = scene.last.get();
    scene.hear(vec![Word::News(News::Reply {
        to: second,
        error: None,
    })]);
    assert!(scene.notes()[0].sent > 0);
}

#[gpui::test]
fn the_assistive_action_comments_on_the_right_side_of_a_diff(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.adapter(true);
    assert_eq!(scene.control("a.rs")["aria"]["selected"], true);
    for (label, text) in [
        ("Comment on the line 2, removed", "two"),
        ("Comment on the line 2, added", "second"),
    ] {
        scene.spoken_click(label);
        assert!(scene.sees("note-field"));
        scene.write(text);
        scene.keys("enter");
        assert!(scene.notes().iter().any(|note| note.from == 2
            && note.text == text
            && note.quote == text
            && note.old == (text == "two")));
    }
    scene.spoken_click("b.rs");
    assert!(scene.asked().contains(&wants(&[("b.rs", true)])));
}

#[gpui::test]
fn the_last_twenty_four_folders_keep_file_lists_but_only_six_keep_diffs(cx: &mut TestAppContext) {
    let path = |n| format!("/w/shop-{n}");
    let thread = |n| format!("shop-{n}");
    let rows = (0..25)
        .map(|n| Row {
            folder: path(n),
            ..row(&thread(n), n + 1, Status::Idle)
        })
        .collect();
    let mut scene = Scene::new(cx, None, rows);
    scene.go(Page::Chat(thread(0)));
    scene.keys("cmd-shift-g");
    for n in 0..25 {
        scene.go(Page::Chat(thread(n)));
        let mut known = state();
        known.branch = Some(thread(n));
        scene.hear(vec![
            Word::News(News::Changes {
                folder: path(n),
                changes: Ok(Box::new(known)),
            }),
            Word::News(News::Diffs {
                folder: path(n),
                scope: Scope::Work,
                diffs: vec![("a.rs".into(), "1".into(), Diff::from_patch(PATCH))],
            }),
        ]);
        assert!(scene.sees("file-0"));
    }
    let visit = |scene: &mut Scene, n| {
        scene.asked();
        scene.go(Page::Chat(thread(n)));
        let refresh = scene
            .asked()
            .contains(&Request::Changes { folder: path(n) });
        scene.model(|m| {
            let checkout = m.checkout().unwrap();
            (
                checkout.changes.as_ref().and_then(|c| c.branch.clone()),
                checkout.diffs.len(),
                refresh,
            )
        })
    };
    let mut late = state();
    late.branch = Some("updated".into());
    scene.hear(vec![Word::News(News::Changes {
        folder: path(18),
        changes: Ok(Box::new(late)),
    })]);
    assert_eq!(visit(&mut scene, 19), (Some(thread(19)), 1, true));
    assert_eq!(visit(&mut scene, 18), (Some("updated".into()), 0, true));
    assert!(scene.sees("file-0"));
    assert_eq!(visit(&mut scene, 1), (Some(thread(1)), 0, true));
    scene.press("file-0");
    assert_eq!(visit(&mut scene, 0), (None, 0, true));
    assert!(!scene.sees("file-0"));
    assert_eq!(visit(&mut scene, 2), (None, 0, true));
    assert_eq!(visit(&mut scene, 1), (Some(thread(1)), 0, false));
}

#[gpui::test]
fn the_checkout_and_tree_are_prepared_once_before_the_first_click(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let roots = Rc::new(RefCell::new(Vec::new()));
    let record = roots.clone();
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene.cx.update(|_, cx| {
        cx.subscribe(&model, move |_, event: &desk::Happened, _| {
            if let desk::Happened::Ahead(root) = event {
                record.borrow_mut().push(root.clone());
            }
        })
        .detach();
    });
    let read = Request::Changes {
        folder: SHOP.into(),
    };
    scene.pass(299);
    assert_eq!(scene.asked(), []);
    scene.pass(1);
    assert_eq!(scene.asked(), [read]);
    scene.changes(state());
    scene.pass(1000);
    assert_eq!(scene.asked(), []);
    assert_eq!(roots.borrow().as_slice(), [SHOP]);
    scene.press("changes-tab");
    assert!(scene.sees("file-0"));
    assert!(scene.asked().contains(&wants(&[("a.rs", false)])));
}

#[gpui::test]
fn an_inactive_window_defers_both_the_listing_and_its_diffs_until_return(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let follow = |on: bool| Request::Follow {
        folder: on.then(|| SHOP.to_owned()),
    };
    let read = Request::Changes {
        folder: SHOP.into(),
    };
    scene.press("changes-tab");
    assert_eq!(scene.asked(), [follow(true), read.clone()]);
    scene.front(false);
    assert_eq!(scene.asked(), [follow(false)]);
    scene.hear(vec![Word::News(News::Moved {
        folder: SHOP.into(),
    })]);
    scene.changes(state());
    scene.pass(2000);
    assert_eq!(scene.asked(), []);
    scene.front(true);
    assert_eq!(
        scene.asked(),
        [follow(true), read, wants(&[("a.rs", false)])]
    );
    scene.changes(state());
    assert!(scene.sees("file-0"));
    assert_eq!(scene.asked(), []);
}

#[gpui::test]
fn switching_away_cancels_the_warmup_and_return_starts_a_fresh_delay(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.pass(250);
    scene.front(false);
    scene.pass(2000);
    scene.front(true);
    scene.pass(299);
    assert_eq!(scene.asked(), []);
    scene.pass(1);
    assert_eq!(
        scene.asked(),
        [Request::Changes {
            folder: SHOP.into()
        }]
    );
}

impl Scene {
    pub fn wheel_over(&mut self, what: &'static str, delta: f32) {
        let position = self.at(what);
        self.cx
            .simulate_mouse_move(position, None, Modifiers::default());
        self.cx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(delta))),
            ..Default::default()
        });
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn the_comment_button_waits_for_the_last_wheel_stroke_on_a_long_diff(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.press("changes-tab");
    scene.changes(state());
    let mut patch = String::from("@@ -0,0 +1,160 @@\n");
    for n in 1..=160 {
        patch.push_str(&format!("+number {n}\n"));
    }
    let diff = Diff::from_patch(&patch);
    scene.hear(vec![Word::News(News::Diffs {
        folder: SHOP.into(),
        scope: Scope::Work,
        diffs: vec![("a.rs".into(), "1".into(), diff)],
    })]);
    assert!(scene.sees("new-6") && !scene.sees("new-158"));
    assert!(scene.sees("comment-new-6"));
    scene.wheel_over("new-6", -22.);
    assert!(scene.sees("new-6") && !scene.sees("comment-new-6"));
    scene.pass(115);
    scene.wheel_over("new-6", -22.);
    scene.pass(119);
    assert!(!scene.sees("comment-new-6"));
    scene.pass(1);
    assert!(scene.sees("comment-new-6"));
    scene.wheel_over("new-6", -5000.);
    assert!(!scene.sees("new-6") && scene.sees("new-158"));
    scene.comment("new-158", "review");
    assert_eq!(scene.notes().len(), 1);
}

impl Scene {
    /// Run between the press and the completion of the background read, even
    /// on a machine that answers the read immediately.
    fn during_location(&mut self, step: impl FnOnce(&mut Model, &mut gpui::Context<Model>)) {
        let (writer, model) = self
            .shell
            .read_with(&self.cx, |s, _| (s.composer.clone(), s.model.clone()));
        self.asked();
        let asked = self.asked.clone();
        self.cx.update(|window, cx| {
            writer.update(cx, |c, cx| c.enter(false, window, cx));
            assert!(asked.borrow().is_empty(), "the press waited for the disk");
            model.update(cx, step);
        });
        self.cx.run_until_parked();
    }

    fn assert_not_sent(&mut self) {
        let asked = self.asked();
        assert!(
            !asked.iter().any(|r| matches!(
                r,
                Request::Answer { .. }
                    | Request::New { .. }
                    | Request::Pass { .. }
                    | Request::Send { .. }
            )),
            "{asked:?}"
        );
        assert!(self.notes().iter().all(|n| n.sent == 0));
        assert!(self.sees("send-notes"));
    }
}

#[gpui::test]
fn a_new_question_during_a_comment_read_never_receives_the_message(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.comment("new-2", "check this");
    scene.keys("cmd-l");
    scene.write("send");
    scene.during_location(|model, cx| {
        let head = Head {
            status: Status::Blocked,
            asks: vec![leave("new")],
            ..Head::default()
        };
        model.hear(
            [Word::News(News::Chat {
                chat: "a".into(),
                start: 0,
                items: vec![],
                head: Box::new(head),
            })],
            cx,
        );
    });
    scene.assert_not_sent();
    assert_eq!(scene.field(), "send");
    scene.press("send-notes");
    assert_eq!(scene.sent().len(), 1);
    assert_eq!(scene.field(), "send");
}

#[gpui::test]
fn a_comment_read_cannot_send_to_another_checkout_or_take_new_words(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.comment("new-2", "move");
    scene.keys("cmd-l");
    scene.write("stay");
    scene.during_location(|model, cx| model.choose_tree("/w/shop-two".into(), cx));
    assert!(scene.sent().is_empty());
    assert_eq!(scene.field(), "stay");
    let handle = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene
        .cx
        .update(|_, cx| handle.update(cx, |model, cx| model.choose_tree(SHOP.into(), cx)));
    scene.cx.run_until_parked();
    assert!(scene.sees("send-notes"));
    scene.during_location(|_, cx| {
        cx.emit(desk::Happened::Words(desk::Draft {
            text: "new".into(),
            ..Default::default()
        }))
    });
    scene.assert_not_sent();
    assert!(scene.field().contains("new") && scene.field().contains("stay"));
    scene.keys("cmd-l enter");
    let sent = scene.sent();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].0.contains("new") && sent[0].0.contains("move"));
}

#[gpui::test]
fn a_second_press_while_locating_the_same_comments_sends_once(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.comment("new-2", "once");
    let writer = scene.shell.read_with(&scene.cx, |s, _| s.composer.clone());
    scene.cx.update(|window, cx| {
        writer.update(cx, |c, cx| {
            c.enter(false, window, cx);
            c.enter(false, window, cx);
        });
    });
    scene.cx.run_until_parked();
    assert_eq!(scene.sent().len(), 1);
    assert!(!scene.sees("send-notes"));
}

#[gpui::test]
fn sending_comments_beside_an_edit_keeps_the_edit_and_its_files(cx: &mut TestAppContext) {
    let mut scene = super::back::scene(cx);
    scene.keys("cmd-shift-g");
    scene.changes(state());
    scene.diff("a.rs", "1");
    scene.comment("new-2", "by itself");
    scene.frame(190);
    scene.rewrite("said-u1", "rewrite-u1");
    scene.keys("cmd-a k e e p");
    scene.asked();
    scene.press("send-notes");
    let requests = scene.asked();
    let [Request::Send { message, .. }] = requests.as_slice() else {
        panic!("{requests:?}")
    };
    assert!(message.text.starts_with("Comments on the code:"));
    assert!(message.files.is_empty());
    assert_eq!(scene.field(), "keep");
    scene.press("send");
    let requests = scene.asked();
    assert!(
        matches!(requests.as_slice(), [Request::Rewrite{instead,message,..}] if instead=="u1" && message.text=="keep" && message.files==["/w/shop/plan.md"]),
        "{requests:?}"
    );
}

#[gpui::test]
fn copying_or_starting_a_thread_uses_only_the_chosen_work_tree(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.comment("new-2", "in shop");
    scene.go(Page::New);
    scene.press("tree");
    scene.press("line-1");
    let other = "/w/shop-two";
    scene.hear(vec![
        Word::News(News::Changes {
            folder: other.into(),
            changes: Ok(Box::new(state())),
        }),
        Word::News(News::Diffs {
            folder: other.into(),
            scope: Scope::Work,
            diffs: vec![("a.rs".into(), "1".into(), Diff::from_patch(PATCH))],
        }),
    ]);
    scene.comment("new-3", "only here");
    scene.press("send-notes");
    scene.press("line-3");
    let text = scene
        .cx
        .read_from_clipboard()
        .and_then(|c| c.text())
        .unwrap();
    assert_eq!(text, "/w/shop-two/a.rs:3\n> third\n\nComment: only here");
    assert!(scene.sees("send-notes"));
    scene.press("send-notes");
    scene.press("line-1");
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), other);
    scene.asked();
    scene.keys("cmd-l enter");
    let requests = scene.asked();
    assert!(
        matches!(requests.as_slice(), [Request::New{agent,folder,..},Request::Send{message,..},..] if agent=="codex" && folder==other && message.text.contains("only here") && !message.text.contains("in shop")),
        "{requests:?}"
    );
}

#[gpui::test]
fn a_merge_in_the_worktree_has_a_visible_way_to_the_editor(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.keys("cmd-shift-g");
    let mut files = state();
    files.work[0].how = How::Conflict;
    scene.changes(files);
    scene.diff("a.rs", "1");
    assert!(scene.sees("resolve-0") && !scene.sees("resolve-1"));
    scene.press("resolve-0");
    assert_eq!(scene.tab(), Some(Tab::Files));
    scene.press("paper-back");
    assert_eq!(scene.tab(), Some(Tab::Changes));
    scene.press("in-a-row");
    scene.press("resolve-head-0");
    assert_eq!(scene.tab(), Some(Tab::Files));
}
