use super::*;
use talk::kit::Through;

fn user(view: &View, id: &str) -> Action {
    let seen = view.now();
    let item = seen.items.iter().find(|i| i.id == id).unwrap();
    Action::Rewind {
        through: Through {
            id: id.into(),
            at: item.at,
        },
    }
}

fn token(report: Report) -> String {
    let Report::Rewind {
        token: Some(t),
        blocked,
        ..
    } = report
    else {
        panic!("missing permit {report:?}")
    };
    assert!(blocked.is_empty());
    t
}

fn apply(token: &str, copy: &str) -> Action {
    Action::RewindApply {
        token: token.into(),
        copy: copy.into(),
    }
}

fn edit(rig: &Rig, view: &mut View, id: &str, bytes: &str, n: usize) {
    let ready = rig.root.join("agent/retry-go");
    if ready.is_file() {
        fs::remove_file(&ready).unwrap();
    }
    let old = view
        .now()
        .texts()
        .iter()
        .filter(|s| **s == "Working")
        .count();
    view.send(id, "hold stream", true);
    view.till("writing", |s| {
        s.texts().iter().filter(|t| **t == "Working").count() > old
    });
    fs::write(rig.root.join("work/cart"), bytes).unwrap();
    fs::write(ready, "go").unwrap();
    wait_for_review(view, n);
}

#[test]
fn an_answer_removes_only_later_turns_and_the_original_can_undo_after_restart() {
    let mut rig = Rig::new("return-files", USUAL);
    let mut view = start(&rig, "claude");
    view.send("one", "first", true);
    let first = view.answered("first");
    wait_for_review(&view, 1);
    let item = first
        .items
        .iter()
        .find(|i| matches!(&i.body,Body::Text{text} if text=="Done: first"))
        .unwrap();
    let after = Action::Rewind {
        through: Through {
            id: item.id.clone(),
            at: item.at,
        },
    };
    assert!(ask(&mut view, 10, after.clone()).is_err());
    edit(&rig, &mut view, "two", "second\n", 2);
    edit(&rig, &mut view, "three", "third\n", 3);
    let original = view.now().items;
    let undo_two = user(&view, "two");
    let preview = ask(&mut view, 11, undo_two).unwrap();
    assert!(
        matches!(preview,Report::Rewind{before:true,turns:2,ref files,..} if files.len()==1 && files[0].path=="cart"),
        "{preview:?}"
    );
    let superseded = token(preview);
    let preview = ask(&mut view, 12, after.clone()).unwrap();
    assert!(matches!(
        preview,
        Report::Rewind {
            before: false,
            turns: 2,
            ..
        }
    ));
    assert!(ask(&mut view, 13, apply(&superseded, "stale")).is_err());
    let t = token(ask(&mut view, 14, after).unwrap());
    assert!(ask(&mut rig.view(), 15, apply(&t, "another")).is_err());
    let file = rig.root.join("work/cart");
    assert_eq!(fs::read(&file).unwrap(), b"third\n");
    let moved = ask(&mut view, 16, apply(&t, "earlier")).unwrap();
    assert_eq!(
        moved,
        Report::Rewound {
            copy: "earlier".into()
        }
    );
    assert_eq!(fs::read(&file).unwrap(), b"pending change\n");
    assert_eq!(view.now().items, original);
    assert!(ask(&mut view, 17, apply(&t, "twice")).is_err());
    let mut copy = rig.view();
    copy.turn_to("earlier");
    let saved = copy.till("copy with one answer", |s| s.texts() == ["Done: first"]);
    assert!(saved.head.queue.is_empty() && saved.head.status == Status::Idle);
    assert!(
        saved
            .rows
            .iter()
            .all(|r| !["twice", "stale", "another"].contains(&r.chat.as_str()))
    );
    rig.crash();
    rig.again();
    let mut restored = rig.view();
    restored.watch();
    let Report::List(turns) = ask(&mut restored, 18, Action::List).unwrap() else {
        unreachable!()
    };
    assert_eq!((turns[0].number, turns[0].rewound_to()), (2, Some(3)));
    let Report::Preview {
        token: Some(receipt),
        ..
    } = ask(
        &mut restored,
        19,
        Action::Preview {
            id: turns[0].id.clone(),
            undo: true,
        },
    )
    .unwrap()
    else {
        unreachable!()
    };
    assert!(matches!(
        ask(&mut restored, 20, Action::Apply { token: receipt }),
        Ok(Report::Applied(_))
    ));
    assert_eq!(fs::read(&file).unwrap(), b"third\n");
    assert_eq!(restored.now().items, original);
}

#[test]
fn a_new_message_or_a_disk_edit_expires_confirmation_without_creating_a_copy() {
    let rig = Rig::new("return-stale", USUAL);
    let mut view = start(&rig, "codex");
    edit(&rig, &mut view, "one", "after\n", 1);
    let file = rig.root.join("work/cart");
    let back = user(&view, "one");
    let t = token(ask(&mut view, 30, back.clone()).unwrap());
    fs::write(&file, "mine").unwrap();
    assert!(ask(&mut view, 31, apply(&t, "copy")).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"mine");
    fs::write(&file, "after\n").unwrap();
    assert!(ask(&mut view, 32, apply(&t, "copy")).is_err());
    let t = token(ask(&mut view, 33, back.clone()).unwrap());
    let finished = view
        .now()
        .reviews
        .iter()
        .filter(|(_, tag, r)| *tag == 0 && matches!(r, Ok(Report::Refresh)))
        .count();
    view.send("new", "last", true);
    view.answered("last");
    wait_for_review(&view, finished + 1);
    assert!(ask(&mut view, 34, apply(&t, "copy")).is_err());
    for (n, id) in [CHAT, "../file", ""].into_iter().enumerate() {
        let t = token(ask(&mut view, 35 + n as u64 * 2, back.clone()).unwrap());
        assert!(ask(&mut view, 36 + n as u64 * 2, apply(&t, id)).is_err());
    }
    assert_eq!(fs::read(&file).unwrap(), b"after\n");
    assert!(view.now().rows.iter().all(|r| r.chat == CHAT));
    // Before the first prompt is a valid, empty conversation. No new
    // prompt or agent process is implied by the copy.
    let t = token(ask(&mut view, 41, back).unwrap());
    assert_eq!(
        ask(&mut view, 42, apply(&t, "copy")).unwrap(),
        Report::Rewound {
            copy: "copy".into()
        }
    );
    let mut copy = rig.view();
    copy.turn_to("copy");
    assert!(copy.now().items.is_empty());
    assert_eq!(fs::read(&file).unwrap(), b"pending change\n");
}

#[test]
fn a_foreign_turn_in_the_same_checkout_requires_a_new_confirmation() {
    let rig = Rig::new("return-active", USUAL);
    let mut view = start(&rig, "claude");
    edit(&rig, &mut view, "one", "first\n", 1);
    let action = user(&view, "one");
    let t = token(ask(&mut view, 1, action.clone()).unwrap());
    let mut other = rig.view();
    assert_eq!(
        other.ask(Request::New {
            chat: "other".into(),
            agent: "codex".into(),
            folder: rig.root.join("work").to_string_lossy().into(),
            settings: Default::default()
        }),
        None
    );
    other.turn_to("other");
    let ready = rig.root.join("agent/retry-go");
    fs::remove_file(&ready).unwrap();
    other.send("x", "hold stream", true);
    other.till("second agent active", |s| s.texts().contains(&"Working"));
    assert!(ask(&mut view, 2, apply(&t, "copy")).is_err());
    assert!(ask(&mut view, 3, action).is_err());
    fs::write(ready, "go").unwrap();
    other.answered("hold stream");
    other.till("other scan saved", |s| {
        s.reviews
            .iter()
            .any(|(chat, _, r)| chat == "other" && matches!(r, Ok(Report::Refresh)))
    });
    assert!(ask(&mut view, 4, apply(&t, "copy")).is_err());
    assert_eq!(fs::read(rig.root.join("work/cart")).unwrap(), b"first\n");
}
