//! The files and the new thread require one explicit, fresh confirmation.
use super::*;
use talk::review::{Action, Report};

fn ask(s: &mut Scene, selector: &'static str, id: &str) -> u64 {
    s.asked();
    s.press_right(selector);
    s.press("rewind-from-message");
    assert!(s.sees("rewind") && !s.sees("rewind-apply"));
    let requests = s.asked();
    let [
        Request::Review {
            chat,
            tag,
            action: Action::Rewind { through },
        },
    ] = &requests[..]
    else {
        panic!("{requests:?}")
    };
    assert_eq!(chat, "a");
    assert_ne!(*tag, 0);
    assert_eq!((&*through.id, through.at), (id, 1));
    *tag
}

fn preview(before: bool) -> Report {
    Report::Rewind {
        before,
        turns: 2,
        files: vec![Changed {
            path: "src/cart.rs".into(),
            how: How::Changed,
            added: 3,
            removed: 2,
            version: "earlier".into(),
        }],
        blocked: vec![],
        token: Some("only here".into()),
    }
}
fn reply(s: &mut Scene, tag: u64, report: Report) {
    s.hear(vec![Word::News(News::Review {
        chat: "a".into(),
        tag,
        answer: Ok(report),
    })]);
}
fn apply(s: &mut Scene) -> (u64, String) {
    assert!(s.sees("rewind-path-0"));
    s.asked();
    s.press("rewind-apply");
    assert!(!s.sees("rewind-apply"));
    let requests = s.asked();
    let [
        Request::Review {
            chat,
            tag,
            action: Action::RewindApply { token, copy },
        },
    ] = &requests[..]
    else {
        panic!("{requests:?}")
    };
    assert_eq!(chat, "a");
    assert_eq!(token, "only here");
    assert!(!copy.is_empty() && copy != "a");
    (*tag, copy.clone())
}
fn no_write(s: &mut Scene) {
    for req in s.asked() {
        assert!(
            !matches!(
                req,
                Request::Review {
                    action: Action::RewindApply { .. },
                    ..
                } | Request::Copy { .. }
                    | Request::CloseIf { .. }
                    | Request::Close { .. }
                    | Request::Send { .. }
            ),
            "{req:?}"
        );
    }
}

#[gpui::test]
fn returning_with_files_preserves_the_original_and_waits_for_both_receipts(
    cx: &mut TestAppContext,
) {
    for (selector, id, before, rows_first) in [
        ("said-u2", "u2", true, false),
        ("message-menu-1", "a1", false, true),
    ] {
        let mut s = scene(cx);
        s.write("draft on original");
        let preview_tag = ask(&mut s, selector, id);
        reply(&mut s, preview_tag, preview(before));
        let (tag, copy) = apply(&mut s);
        assert_ne!(tag, preview_tag);
        let mut row = Row {
            copy: true,
            ..row(&copy, 12, Status::Idle)
        };
        if rows_first {
            row.agent = "codex".into();
        }
        let applied = Report::Rewound { copy: copy.clone() };
        if rows_first {
            s.rows(vec![row.clone()], &[])
        } else {
            reply(&mut s, tag, applied.clone())
        }
        assert_eq!(s.desk(|d| d.page.clone()), Page::Chat("a".into()));
        if rows_first {
            reply(&mut s, tag, applied)
        } else {
            s.rows(vec![row], &[])
        }
        assert_eq!(s.desk(|d| d.page.clone()), Page::Chat(copy));
        assert!(s.desk(|d| d.row("a").is_some()) && !s.sees("rewind"));
        no_write(&mut s);
        s.press("row-a");
        assert_eq!(s.field(), "draft on original");
    }
}

#[gpui::test]
fn cancel_a_preview_or_receive_it_late_without_reusing_its_confirmation(cx: &mut TestAppContext) {
    let mut s = scene(cx);
    let first = ask(&mut s, "said-u2", "u2");
    reply(&mut s, first, preview(true));
    s.press("rewind-close");
    no_write(&mut s);
    let second = ask(&mut s, "message-menu-1", "a1");
    assert_ne!(first, second);
    reply(&mut s, first, preview(true));
    assert!(!s.sees("rewind-apply"));
    reply(&mut s, second, preview(true));
    assert!(s.sees("rewind-warning") && !s.sees("rewind-apply"));
    s.keys("escape");
    let last = ask(&mut s, "said-u2", "u2");
    s.keys("escape");
    reply(&mut s, last, preview(true));
    assert!(!s.sees("rewind"));
    no_write(&mut s);
}

#[gpui::test]
fn blocked_paths_and_changed_turns_never_replace_files(cx: &mut TestAppContext) {
    let mut s = scene(cx);
    let first = ask(&mut s, "said-u2", "u2");
    let mut review = preview(true);
    let Report::Rewind { blocked, .. } = &mut review else {
        unreachable!()
    };
    blocked.push("later.txt".into());
    reply(&mut s, first, review);
    assert!(s.sees("rewind-warning") && !s.sees("rewind-apply") && s.sees("rewind-path-1"));
    s.keys("escape");
    let second = ask(&mut s, "said-u2", "u2");
    reply(&mut s, second, preview(true));
    s.rows(
        vec![Row {
            turn: 8,
            ..row("a", 1, Status::Idle)
        }],
        &[],
    );
    if s.sees("rewind-apply") {
        s.press("rewind-apply")
    }
    assert!(s.sees("rewind-warning") && !s.sees("rewind-apply"));
    no_write(&mut s);
    s.keys("escape");
    s.rows(vec![row("a", 1, Status::Working)], &[]);
    s.press_right("said-u2");
    assert!(!s.sees("rewind-from-message") && s.sees("branch-from-message"));
}

#[gpui::test]
fn refusal_disconnect_and_late_completion_leave_focus_in_the_original(cx: &mut TestAppContext) {
    for mode in ["refuse", "break", "dismiss", "wrong"] {
        let mut s = scene(cx);
        let at = ask(&mut s, "said-u2", "u2");
        reply(&mut s, at, preview(true));
        let (tag, copy) = apply(&mut s);
        match mode {
            "refuse" => s.no(Refusal::InUse),
            "break" => s.hear(vec![Word::Away("break".into()), Word::Here]),
            "dismiss" => {
                s.keys("escape");
                assert!(!s.sees("rewind"));
            }
            _ => reply(
                &mut s,
                tag,
                Report::Rewound {
                    copy: "unrelated".into(),
                },
            ),
        }
        reply(&mut s, tag, Report::Rewound { copy: copy.clone() });
        s.rows(
            vec![row("a", 1, Status::Idle), row(&copy, 5, Status::Idle)],
            &[],
        );
        assert_eq!(s.desk(|d| d.page.clone()), Page::Chat("a".into()), "{mode}");
        assert!(!s.sees("rewind-apply"));
        no_write(&mut s);
    }
}

#[gpui::test]
fn rewind_from_a_message_detects_an_unsaved_file_tab(cx: &mut TestAppContext) {
    let mut f = crate::files::Files::open(cx);
    f.press("leaf-0");
    f.press("leaf-2");
    f.press("paper-body");
    f.keys("cmd-up");
    f.write("// uncommitted editor text\n");
    assert!(f.sees("paper-save"));
    f.keys("cmd-shift-e");
    f.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![said("u2", "two", true), text("a2", "The second.")],
        head: Box::default(),
    })]);
    let at = ask(&mut f, "said-u2", "u2");
    reply(&mut f, at, preview(true));
    assert!(f.sees("rewind-warning") && !f.sees("rewind-apply"));
    no_write(&mut f);
}

#[gpui::test]
fn the_same_message_id_and_time_cannot_confirm_a_rewritten_prompt(cx: &mut TestAppContext) {
    let mut s = scene(cx);
    let at = ask(&mut s, "said-u2", "u2");
    reply(&mut s, at, preview(true));
    s.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        head: Box::default(),
        items: vec![
            said("u1", "one", true),
            text("a1", "The first."),
            said("u2", "different", true),
            text("a2", "The second."),
        ],
    })]);
    if s.sees("rewind-apply") {
        s.press("rewind-apply")
    }
    assert!(s.sees("rewind-warning") && !s.sees("rewind-apply"));
    no_write(&mut s);
}

#[gpui::test]
fn a_large_preview_shows_only_visible_paths_and_errors_keep_the_source(cx: &mut TestAppContext) {
    let mut s = scene(cx);
    let first = ask(&mut s, "said-u2", "u2");
    let mut report = preview(true);
    let Report::Rewind { files, .. } = &mut report else {
        unreachable!()
    };
    files.extend((0..4000).map(|i| Changed {
        path: format!("file-{i}"),
        how: How::Deleted,
        added: 0,
        removed: 1,
        version: "earlier".into(),
    }));
    reply(&mut s, first, report);
    assert!(s.sees("rewind-path-0") && !s.sees("rewind-path-4000"));
    let (tag, _) = apply(&mut s);
    s.hear(vec![Word::News(News::Review {
        chat: "a".into(),
        tag,
        answer: Err(Trouble::Says("Changed after preview".into())),
    })]);
    assert!(s.sees("rewind-warning") && !s.sees("rewind-apply"));
    assert_eq!(s.desk(|d| d.page.clone()), Page::Chat("a".into()));
    no_write(&mut s);
}

#[gpui::test]
fn the_menu_offers_only_a_turn_boundary_and_checks_it_again_before_preview(
    cx: &mut TestAppContext,
) {
    let mut scene = scene(cx);
    let mut middle = said("u2", "continue", true);
    let Body::User(said_mid) = &mut middle.body else {
        unreachable!()
    };
    said_mid.mid = true;
    let mut draft = text("partial", "checking");
    draft.over = false;
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![
            said("u1", "initial", true),
            draft,
            middle,
            text("done", "Done."),
        ],
        head: Box::default(),
    })]);
    for selector in ["said-u2", "message-menu-1"] {
        scene.press_right(selector);
        assert!(scene.sees("branch-from-message"));
        assert!(!scene.sees("rewind-from-message"));
        scene.keys("escape");
    }
    scene.press_right("said-u1");
    assert!(scene.sees("rewind-from-message"));
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![
            said("u1", "rewritten before selection", true),
            text("done", "Done."),
        ],
        head: Box::default(),
    })]);
    if scene.sees("rewind-from-message") {
        scene.press("rewind-from-message");
    }
    assert!(!scene.sees("rewind"));
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Review { .. }))
    );
}
