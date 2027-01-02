//! Real Git, the engine and two socket clients. The stand-in holds its
//! answer so the test can write files during exactly one turn.
use super::*;
mod range;
use std::fs;
use talk::review::{Action, Report, State};

fn ask(view: &mut View, tag: u64, action: Action) -> Result<Report, Trouble> {
    assert_eq!(
        view.ask(Request::Review {
            chat: CHAT.to_owned(),
            tag,
            action
        }),
        None
    );
    let response = view.till("turn review", |s| {
        s.reviews
            .iter()
            .any(|(chat, n, _)| chat == CHAT && *n == tag)
    });
    response
        .reviews
        .into_iter()
        .find(|(_, n, _)| *n == tag)
        .unwrap()
        .2
}

fn start(rig: &Rig, agent: &str) -> View {
    let root = rig.root.join("work");
    changes::git(&root, &["init", "-q", "-b", "main"]);
    fs::write(root.join("cart"), "in git\n").unwrap();
    changes::git(&root, &["add", "cart"]);
    changes::git(&root, &["commit", "-qm", "Cart"]);
    fs::write(root.join("cart"), "pending change\n").unwrap();
    let mut view = rig.view();
    view.begin(rig, agent);
    view
}

fn wait_for_review(view: &View, n: usize) {
    view.till("completed scan", |s| {
        s.reviews
            .iter()
            .filter(|(chat, tag, reply)| {
                chat == CHAT && *tag == 0 && matches!(reply, Ok(Report::Refresh))
            })
            .count()
            >= n
    });
}

#[test]
fn an_unwatched_turn_keeps_its_baseline_across_an_engine_crash_and_undo_is_explicit() {
    let mut rig = Rig::new("recover-review", USUAL);
    let file = rig.root.join("work/cart");
    let mut view = start(&rig, "claude");
    view.send("1", "hold stream", true);
    view.till("agent is writing", |s| s.texts().contains(&"Working"));
    assert_eq!(
        view.ask(Request::Unwatch {
            chat: CHAT.to_owned()
        }),
        None
    );
    fs::write(&file, "after\n").unwrap();
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    fs::write(rig.root.join("agent/retry-go"), "go").unwrap();
    view.answered("hold stream");
    wait_for_review(&view, 1);
    let Report::List(turns) = ask(&mut view, 1, Action::List).unwrap() else {
        unreachable!()
    };
    assert_eq!(turns.len(), 1);
    let t = &turns[0];
    assert_eq!(
        (t.number, t.message.as_str(), t.count, t.state),
        (1, "1", 1, State::Ready)
    );
    let id = t.id.clone();
    let Report::Files { files, .. } = ask(&mut view, 2, Action::Files { id: id.clone() }).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(files[0].path, "cart");
    let wanted = Wanted {
        path: "cart".into(),
        new: false,
        version: files[0].version.clone(),
    };
    let diff = |folder| Request::Diffs {
        folder,
        scope: Scope::Turn {
            chat: CHAT.into(),
            id: id.clone(),
        },
        files: vec![wanted.clone()],
    };
    assert_eq!(
        view.ask(diff(rig.root.join("work").to_string_lossy().into())),
        None
    );
    let shown = view.till("saved diff", |s| !s.diffs.is_empty());
    let text = serde_json::to_string(&shown.diffs).unwrap();
    assert!(
        text.contains("pending change") && text.contains("after") && !text.contains("in git"),
        "{text}"
    );
    assert_eq!(view.ask(diff(rig.root.to_string_lossy().into())), None);
    let wrong = view.till("denied diff", |s| s.diffs.len() == 2);
    assert!(matches!(
        wrong.diffs[1].2.about.as_slice(),
        [About::Failed(_)]
    ));
    let preview = |undo| Action::Preview {
        id: id.clone(),
        undo,
    };
    let Report::Preview {
        token: Some(token), ..
    } = ask(&mut view, 3, preview(false)).unwrap()
    else {
        unreachable!()
    };
    let apply = Action::Apply { token };
    assert!(ask(&mut rig.view(), 4, apply.clone()).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "after\n");
    assert!(matches!(ask(&mut view,5,apply.clone()),Ok(Report::Applied(t)) if t.restored));
    assert_eq!(fs::read_to_string(&file).unwrap(), "pending change\n");
    assert!(ask(&mut view, 6, apply).is_err());
    let Report::Preview {
        token: Some(token), ..
    } = ask(&mut view, 7, preview(true)).unwrap()
    else {
        unreachable!()
    };
    rig.crash();
    rig.again();
    let mut next = rig.view();
    next.watch();
    assert!(ask(&mut next, 8, Action::Apply { token }).is_err());
    let Report::Preview {
        token: Some(token), ..
    } = ask(&mut next, 9, preview(true)).unwrap()
    else {
        unreachable!()
    };
    assert!(matches!(ask(&mut next,10,Action::Apply{token}),Ok(Report::Applied(t)) if !t.restored));
    assert_eq!(fs::read_to_string(&file).unwrap(), "after\n");
}

#[test]
fn a_queued_turn_cannot_overtake_the_previous_scan() {
    let rig = Rig::new("queued-review", USUAL);
    let mut view = start(&rig, "codex");
    view.send("one", "hold stream", true);
    view.till("agent is writing", |s| s.texts().contains(&"Working"));
    fs::write(rig.root.join("work/cart"), "from agent").unwrap();
    view.send("two", "next", false);
    fs::write(rig.root.join("agent/retry-go"), "go").unwrap();
    view.answered("next");
    wait_for_review(&view, 2);
    let Report::List(turns) = ask(&mut view, 11, Action::List).unwrap() else {
        unreachable!()
    };
    assert_eq!(
        turns
            .iter()
            .map(|t| (t.message.as_str(), t.number, t.count, t.state))
            .collect::<Vec<_>>(),
        [("two", 2, 0, State::Ready), ("one", 1, 1, State::Ready)]
    );
}

#[test]
fn a_failed_scan_never_refuses_or_duplicates_the_prompt() {
    let rig = Rig::new("failed-review", USUAL);
    let mut view = start(&rig, "claude");
    fs::write(rig.root.join("work/invalid:path"), "unreviewable").unwrap();
    view.send("one", "first", true);
    view.answered("first");
    let Report::List(turns) = ask(&mut view, 1, Action::List).unwrap() else {
        unreachable!()
    };
    assert_eq!(turns[0].state, State::Incomplete);
    fs::remove_file(rig.root.join("work/invalid:path")).unwrap();
    view.send("two", "second", true);
    let seen = view.answered("second");
    assert_eq!(seen.texts(), ["Done: first", "Done: second"]);
    wait_for_review(&view, 1);
    let Report::List(turns) = ask(&mut view, 2, Action::List).unwrap() else {
        unreachable!()
    };
    assert_eq!(turns[0].state, State::Ready);
}
