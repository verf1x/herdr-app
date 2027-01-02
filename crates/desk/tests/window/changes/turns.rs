//! The visible scope, the reviewed version and the confirmation all matter.
use super::*;
use talk::review::{Action, Report, State, Turn};

fn turn(n: u64) -> Turn {
    Turn {
        id: format!("t{n}"),
        number: n,
        count: 1,
        at: n,
        message: format!("m{n}"),
        restored: false,
        state: State::Ready,
    }
}

fn files(turn: &Turn) -> Action {
    Action::Files {
        id: turn.id.clone(),
    }
}

fn preview(turn: &Turn) -> Action {
    Action::Preview {
        id: turn.id.clone(),
        undo: turn.restored,
    }
}

fn confirm(turn: &Turn, token: &str) -> Report {
    Report::Preview {
        turn: turn.clone(),
        undo: turn.restored,
        blocked: vec![],
        token: Some(token.into()),
    }
}

impl Scene {
    fn review_asked(&mut self, expected: Action) -> u64 {
        let asked = self.asked();
        let requests: Vec<_> = asked
            .iter()
            .filter_map(|r| match r {
                Request::Review { chat, tag, action } => Some((chat, *tag, action)),
                _ => None,
            })
            .collect();
        let [(chat, tag, action)] = &requests[..] else {
            panic!("{asked:?}")
        };
        assert_eq!(chat.as_str(), "a");
        assert_eq!(**action, expected);
        assert_ne!(*tag, 0);
        *tag
    }

    fn no_review(&mut self) {
        assert!(
            !self
                .asked()
                .iter()
                .any(|r| matches!(r, Request::Review { .. }))
        )
    }

    fn review(&mut self, tag: u64, answer: Report) {
        self.hear(vec![Word::News(News::Review {
            chat: "a".into(),
            tag,
            answer: Ok(answer),
        })])
    }

    fn per_turn(&mut self, turns: &[Turn], path: &str) {
        self.press("by-turn");
        let tag = self.review_asked(Action::List);
        self.review(tag, Report::List(turns.to_vec()));
        let t = &turns[0];
        let tag = self.review_asked(files(t));
        self.review(
            tag,
            Report::Files {
                turn: t.clone(),
                files: vec![changed(path, How::Changed, "1")],
            },
        );
    }

    fn seen_version(&self, scope: Scope, path: &str, version: &str) -> bool {
        self.desk(|d| d.kept.panel.viewed(SHOP, &(scope, path.into()), version))
    }
}

#[gpui::test]
fn the_viewed_mark_belongs_to_one_version_of_one_comparison(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.press("viewed-0");
    assert!(scene.seen_version(Scope::Work, "a.rs", "1"));
    assert!(!scene.seen_version(Scope::Work, "b.rs", "1"));
    let t = turn(2);
    scene.per_turn(std::slice::from_ref(&t), "a.rs");
    let scope = Scope::Turn {
        chat: "a".into(),
        id: t.id,
    };
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r,Request::Diffs{scope:s,..} if s==&scope))
    );
    assert!(!scene.seen_version(scope.clone(), "a.rs", "1"));
    scene.press("viewed-0");
    assert!(scene.seen_version(scope.clone(), "a.rs", "1"));
    scene.press("viewed-0");
    assert!(!scene.seen_version(scope, "a.rs", "1"));
    assert!(scene.seen_version(Scope::Work, "a.rs", "1"));
    scene.press("by-turn");
    let mut changed = state();
    changed.work[0].version = "2".into();
    scene.changes(changed);
    assert!(!scene.seen_version(Scope::Work, "a.rs", "2"));
    scene.press("viewed-0");
    assert!(scene.seen_version(Scope::Work, "a.rs", "2"));
    assert!(!scene.seen_version(Scope::Work, "a.rs", "1"));
}

#[gpui::test]
fn a_restore_and_its_undo_each_require_a_fresh_preview_and_a_click(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    let mut t = turn(1);
    scene.per_turn(std::slice::from_ref(&t), "a.rs");
    scene.press("restore-turn");
    let tag = scene.review_asked(preview(&t));
    scene.review(tag, confirm(&t, "discard"));
    assert!(scene.sees("restore-preview"));
    assert!(scene.sees("restore-files-1"));
    scene.press("cancel-restore");
    assert!(!scene.sees("restore-preview"));
    scene.no_review();
    for token in ["before", "after"] {
        scene.press("restore-turn");
        let tag = scene.review_asked(preview(&t));
        scene.review(tag, confirm(&t, token));
        scene.no_review();
        scene.press("confirm-restore");
        let tag = scene.review_asked(Action::Apply {
            token: token.into(),
        });
        assert!(!scene.sees("confirm-restore"));
        t.restored = !t.restored;
        scene.review(tag, Report::Applied(t.clone()));
        scene.no_review();
    }
}

#[gpui::test]
fn a_refresh_during_restore_keeps_the_blocked_file_warning_until_dismissed(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::beside(cx, Head::default());
    let t = turn(1);
    scene.per_turn(std::slice::from_ref(&t), "cart.txt");
    scene.press("restore-turn");
    let tag = scene.review_asked(preview(&t));
    scene.review(tag, confirm(&t, "before"));
    scene.press("confirm-restore");
    let tag = scene.review_asked(Action::Apply {
        token: "before".into(),
    });
    scene.review(0, Report::Refresh);
    scene.no_review();
    scene.review(
        tag,
        Report::Preview {
            turn: t.clone(),
            undo: false,
            token: None,
            blocked: vec!["cart.txt".into()],
        },
    );
    let tag = scene.review_asked(Action::List);
    scene.review(tag, Report::List(vec![t.clone()]));
    let tag = scene.review_asked(files(&t));
    scene.review(
        tag,
        Report::Files {
            turn: t,
            files: vec![changed("cart.txt", How::Changed, "2")],
        },
    );
    assert!(scene.sees("review-warning"));
    assert!(!scene.sees("confirm-restore"));
    scene.press("dismiss-restore");
    assert!(scene.sees("restore-turn") && !scene.sees("review-warning"));
}

#[gpui::test]
fn late_answers_cannot_replace_the_chosen_turn_or_revive_a_confirmation(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    let (a, b) = (turn(2), turn(1));
    scene.per_turn(&[a.clone(), b.clone()], "a.rs");
    scene.press("restore-turn");
    let stale = scene.review_asked(preview(&a));
    scene.press("previous-turn");
    let tag = scene.review_asked(files(&b));
    scene.review(stale, confirm(&a, "not-this-turn"));
    assert!(!scene.sees("confirm-restore"));
    scene.review(
        tag,
        Report::Files {
            turn: b.clone(),
            files: vec![changed("b.rs", How::New, "2")],
        },
    );
    scene.press("restore-turn");
    let tag = scene.review_asked(preview(&b));
    scene.review(
        tag,
        Report::Preview {
            turn: b,
            undo: false,
            token: None,
            blocked: vec!["b.rs".into()],
        },
    );
    assert!(scene.sees("review-warning") && !scene.sees("confirm-restore"));
    scene.press("dismiss-restore");
    scene.press("next-turn");
    let next = scene.review_asked(files(&a));
    scene.front(false);
    scene.review(
        next,
        Report::Files {
            turn: a,
            files: vec![changed("a.rs", How::Changed, "3")],
        },
    );
    scene.front(true);
    assert!(!scene.sees("restore-turn"));
    assert!(scene.sees("file-0"));
    scene.no_review();
}

#[gpui::test]
fn the_window_does_not_restore_over_a_draft_from_the_files_tab(cx: &mut TestAppContext) {
    let mut f = crate::files::Files::open(cx);
    f.press("leaf-0");
    f.press("leaf-2");
    f.press("paper-body");
    f.keys("cmd-up");
    f.write("// uncommitted editor text\n");
    assert!(f.sees("paper-save"));
    f.keys("cmd-shift-g");
    let folder = f.root.clone();
    f.hear(vec![Word::News(News::Changes {
        folder,
        changes: Ok(Box::new(state())),
    })]);
    f.per_turn(&[turn(1)], "src/cart.rs");
    f.press("restore-turn");
    assert!(f.sees("review-warning") && !f.sees("confirm-restore"));
    f.no_review();
}

#[gpui::test]
fn an_overlapping_turn_is_read_only_and_an_incomplete_one_has_no_diff(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    let a = Turn {
        state: State::Overlap,
        ..turn(4)
    };
    let b = Turn {
        state: State::Incomplete,
        ..turn(3)
    };
    scene.per_turn(&[a, b.clone()], "a.rs");
    assert!(scene.sees("file-0") && !scene.sees("restore-turn"));
    scene.review(0, Report::Refresh);
    let tag = scene.review_asked(Action::List);
    scene.review(tag, Report::List(vec![b]));
    assert!(!scene.sees("file-0") && !scene.sees("restore-turn"));
    scene.no_review();
    scene.keys("cmd-w");
    assert!(scene.sees("file-0") && scene.sees("file-1"));
}

#[gpui::test]
fn search_reads_folded_and_unopened_diffs_in_batches_then_moves_to_a_matching_line(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.press("find-changes");
    assert!(scene.sees("change-search"));
    scene.write("secOND");
    scene.pass(100);
    assert!(scene.asked().is_empty());
    scene.pass(90);
    assert_eq!(
        scene.asked(),
        [wants(&[("b.rs", true), ("Cargo.lock", false)])]
    );
    assert!(scene.sees("change-match"));
    scene.diff("b.rs", "1");
    scene.diff("Cargo.lock", "1");
    assert!(scene.sees("changes-hits-1-3"));
    assert_eq!(scene.model(|m| m.checkout().unwrap().diffs.len()), 1);
    scene.keys("enter");
    assert_eq!(scene.asked(), [wants(&[("b.rs", true)])]);
    scene.diff("b.rs", "1");
    assert!(scene.sees("change-match") && scene.sees("changes-hits-2-3"));
    scene.press("search-next");
    assert_eq!(scene.asked(), [wants(&[("Cargo.lock", false)])]);
    scene.diff("Cargo.lock", "1");
    assert!(scene.sees("change-match") && scene.sees("changes-hits-3-3"));
    scene.press("search-back");
    assert!(scene.sees("changes-hits-2-3"));
    scene.press("search-close");
    assert!(!scene.sees("change-search") && !scene.sees("change-match"));
    scene.keys("cmd-f");
    assert!(scene.sees("change-search"));
    scene.write("b.rs");
    scene.pass(200);
    assert!(scene.sees("changes-hits-1-1"));
    scene.keys("escape");
    assert!(!scene.sees("change-search"));
    assert!(scene.asked().is_empty());
}

#[gpui::test]
fn a_new_comparison_drops_the_search_and_the_late_batch(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.press("find-changes");
    scene.write("third");
    scene.pass(200);
    assert!(!scene.asked().is_empty());
    scene.press("by-turn");
    let tag = scene.review_asked(Action::List);
    let t = turn(1);
    scene.review(tag, Report::List(vec![t.clone()]));
    let tag = scene.review_asked(files(&t));
    scene.review(
        tag,
        Report::Files {
            turn: t,
            files: vec![changed("b.rs", How::Changed, "1")],
        },
    );
    scene.asked();
    scene.diff("b.rs", "1");
    assert!(!scene.sees("change-search") && !scene.sees("change-match"));
    assert_eq!(scene.model(|m| m.checkout().unwrap().diffs.len()), 0);
    scene.press("find-changes");
    scene.write("third");
    scene.pass(200);
    assert!(scene.asked().is_empty());
    scene.hear(vec![Word::News(News::Diffs {
        folder: SHOP.into(),
        scope: Scope::Turn {
            chat: "a".into(),
            id: "t1".into(),
        },
        diffs: vec![("b.rs".into(), "1".into(), Diff::from_patch(PATCH))],
    })]);
    assert!(scene.sees("changes-hits-1-1") && scene.sees("change-match"));
}

#[gpui::test]
fn stale_versions_do_not_replace_the_reviewed_diff_or_make_a_hit(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    let mut files = state();
    files.work.truncate(1);
    files.work[0].version = "2".into();
    scene.changes(files);
    scene.hear(vec![Word::News(News::Diffs {
        folder: SHOP.into(),
        scope: Scope::Work,
        diffs: vec![(
            "a.rs".into(),
            "2".into(),
            Diff::from_patch("@@ -1 +1 @@\n-old\n+new\n"),
        )],
    })]);
    scene.asked();
    scene.diff("a.rs", "1");
    scene.press("find-changes");
    scene.write("third");
    scene.pass(200);
    assert!(scene.sees("changes-hits-0-0") && !scene.sees("change-match"));
    assert!(scene.asked().is_empty());
}

#[gpui::test]
fn reviewing_a_turn_uses_its_own_excerpt_even_when_the_working_tree_is_different(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.per_turn(&[turn(1)], "a.rs");
    scene.press("agent-review");
    assert!(!scene.sees("review-draft"));
    scene.diff("a.rs", "1");
    assert!(!scene.sees("review-draft"));
    scene.hear(vec![Word::News(News::Diffs {
        folder: SHOP.into(),
        scope: Scope::Turn {
            chat: "a".into(),
            id: "t1".into(),
        },
        diffs: vec![(
            "a.rs".into(),
            "1".into(),
            Diff::from_patch("@@ -1 +1 @@\n-old\n+at turn one\n"),
        )],
    })]);
    scene.press("review-draft");
    assert!(scene.field().contains("+at turn one"), "{}", scene.field());
    assert!(!scene.field().contains("+second"));
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn reviewing_a_turn_reads_closed_files_in_batches_and_discards_old_versions(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::beside(cx, Head::default());
    let mut turn = turn(1);
    turn.count = 10;
    scene.press("by-turn");
    let list = scene.review_asked(Action::List);
    scene.review(list, Report::List(vec![turn.clone()]));
    let set = scene.review_asked(files(&turn));
    let files = (0..10)
        .map(|i| changed(&format!("part{i}.rs"), How::Changed, "2"))
        .collect();
    scene.review(set, Report::Files { turn, files });
    let scope = Scope::Turn {
        chat: "a".into(),
        id: "t1".into(),
    };
    let wanted = |scene: &mut Scene| {
        let mut paths = Vec::new();
        for r in scene.asked() {
            if let Request::Diffs {
                scope: s, files, ..
            } = r
            {
                assert_eq!(s, scope);
                assert!(files.iter().all(|f| f.version == "2"));
                paths.extend(files.into_iter().map(|f| f.path));
            }
        }
        paths
    };
    let reply = |scene: &mut Scene, paths: &[String], version: &str| {
        let patch = format!(
            "@@ -1 +1 @@\n-old\n+version {version}\n+{}\n",
            "а".repeat(9000)
        );
        scene.hear(vec![Word::News(News::Diffs {
            folder: SHOP.into(),
            scope: scope.clone(),
            diffs: paths
                .iter()
                .map(|p| (p.clone(), version.into(), Diff::from_patch(&patch)))
                .collect(),
        })]);
    };
    let open = wanted(&mut scene);
    assert_eq!(open.len(), 1);
    reply(&mut scene, &open, "2");
    scene.press("agent-review");
    for count in [4, 4, 1] {
        let paths = wanted(&mut scene);
        assert_eq!(paths.len(), count);
        reply(&mut scene, &paths, "1");
        assert!(wanted(&mut scene).is_empty());
        assert!(!scene.sees("review-draft"));
        reply(&mut scene, &paths, "2");
    }
    assert!(wanted(&mut scene).is_empty());
    scene.press("review-order");
    let prompt = scene.field();
    assert_eq!(prompt.matches("version 2").count(), 10);
    assert!(!prompt.contains("version 1"));
    assert!(prompt.len() < 32 * 1024);
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn a_rewind_has_its_own_range_in_the_picker_and_confirmed_undo(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.adapter(true);
    let mut t = Turn {
        id: "rewind-5-cart".into(),
        restored: true,
        ..turn(3)
    };
    let single = Turn {
        id: "rewind-2-shop".into(),
        ..turn(2)
    };
    scene.per_turn(&[t.clone(), turn(3), single], "cart.rs");
    let range = "Rewind · turns 3–5";
    assert_eq!(scene.control(range)["aria"]["role"], "Button");
    scene.press("view");
    let menu = scene.tree();
    for label in [range, "Turn 3", "Rewind · turn 2"] {
        assert!(
            menu.iter()
                .any(|node| node["aria"]["role"] == "MenuItem" && node["aria"]["label"] == label),
            "{label}"
        );
    }
    scene.keys("escape");
    for token in ["original", "rewind"] {
        let label = if t.restored {
            "Undo file rewind"
        } else {
            "Redo file rewind"
        };
        assert_eq!(scene.control(label)["aria"]["role"], "Button");
        scene.press("restore-turn");
        let tag = scene.review_asked(preview(&t));
        scene.review(tag, confirm(&t, token));
        let summary = format!("{range} · Files (1) · cart.rs");
        assert_eq!(scene.control(&summary)["aria"]["role"], "Status");
        scene.no_review();
        scene.press("confirm-restore");
        let tag = scene.review_asked(Action::Apply {
            token: token.into(),
        });
        t.restored = !t.restored;
        scene.review(tag, Report::Applied(t.clone()));
        scene.no_review();
    }
}
