//! What git tells of a folder that a window follows.

use crate::*;
use std::path::Path;

pub fn git(root: &Path, args: &[&str]) {
    let mut git = std::process::Command::new("git");
    for (name, value) in [("NAME", "kim"), ("EMAIL", "kim@shop.test")] {
        git.env(format!("GIT_AUTHOR_{name}"), value);
        git.env(format!("GIT_COMMITTER_{name}"), value);
    }
    git.env("GIT_CONFIG_GLOBAL", "/dev/null");
    let done = git.arg("-C").arg(root).args(args).output().unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
}

#[test]
fn a_window_hears_of_changes_and_reads_only_what_it_asks_for() {
    let rig = Rig::new("changes", USUAL);
    let root = rig.root.join("work");
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("a.rs"), "one\ntwo\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "The first"]);
    let folder = root.to_string_lossy().into_owned();
    let mut view = rig.view();
    let read = Request::Changes {
        folder: folder.clone(),
    };
    let follow = |folder: Option<&String>| Request::Follow {
        folder: folder.cloned(),
    };
    assert_eq!(view.ask(follow(Some(&folder))), None);
    assert_eq!(view.ask(read.clone()), None);
    let clean = view.till("nothing changed", |s| s.changes.is_some());
    let clean = clean.changes.unwrap().unwrap();
    assert_eq!((clean.work.len(), clean.commits.len()), (0, 1));
    std::fs::write(root.join("a.rs"), "one\nsecond\n").unwrap();
    let moves = view.till("the move", |s| s.moves > 0).moves;
    assert_eq!(view.ask(read.clone()), None);
    let seen = view.till(
        "the change",
        |s| matches!(&s.changes, Some(Ok(c)) if c.work.len() == 1),
    );
    let file = seen.changes.unwrap().unwrap().work.remove(0);
    assert_eq!((file.path.as_str(), file.how), ("a.rs", How::Changed));
    let diffs = Request::Diffs {
        folder: folder.clone(),
        scope: Scope::Work,
        files: vec![Wanted {
            path: file.path,
            new: false,
            version: file.version.clone(),
        }],
    };
    assert_eq!(view.ask(diffs), None);
    let seen = view.till("the diff", |s| !s.diffs.is_empty());
    let (path, version, diff) = &seen.diffs[0];
    assert_eq!((path.as_str(), version), ("a.rs", &file.version));
    assert_eq!(diff.lines.len(), 3, "{diff:?}");
    let commit = Request::Commit {
        folder: folder.clone(),
        commit: clean.commits[0].id.clone(),
    };
    assert_eq!(view.ask(commit), None);
    let seen = view.till("the commit", |s| s.commit.is_some());
    assert_eq!(seen.commit.unwrap()[0].how, How::Added);
    // Not followed any more, it says nothing.
    assert_eq!(view.ask(follow(None)), None);
    let moves = view.now().moves.max(moves);
    std::fs::write(root.join("a.rs"), "third\n").unwrap();
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(view.now().moves, moves);
    // Outside of git and without a folder the answer says so.
    for (folder, why) in [
        (rig.root.join("home"), Trouble::NoRepository),
        (rig.root.join("none"), Trouble::Gone),
    ] {
        let read = Request::Changes {
            folder: folder.to_string_lossy().into_owned(),
        };
        assert_eq!(view.ask(read), None);
        view.till("why", |s| s.changes == Some(Err(why.clone())));
    }
}

#[test]
fn a_slow_checkout_does_not_hold_up_another_request_from_the_same_window() {
    let rig = Rig::new("slow-changes", USUAL);
    let shop = rig.root.join("work");
    git(&shop, &["init", "-q", "-b", "main"]);
    git(&shop, &["commit", "--allow-empty", "-qm", "First"]);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    let bin = rig.root.join("commands");
    std::fs::create_dir(&bin).unwrap();
    let proxy = bin.join("git");
    let pending = rig.root.join("agent/hold");
    let blocked = rig.root.join("agent/reading");
    std::fs::write(&pending, []).unwrap();
    script(
        &proxy,
        r#"#!/bin/sh
case " $* " in
  *" log "*)
    : > "$STAND_IN_HOME/reading"
    n=0
    while test -f "$STAND_IN_HOME/hold" && test "$n" -lt 500; do
        sleep 0.02
        n=$((n+1))
    done
    ;;
esac
exec /usr/bin/git "$@"
"#,
    );
    let folder = shop.to_string_lossy().into_owned();
    assert_eq!(
        view.ask(Request::Changes {
            folder: folder.clone()
        }),
        None
    );
    until("history is waiting", || blocked.exists());
    assert_eq!(view.ask(Request::Branches { folder }), None);
    view.till("branches", |s| {
        s.branches
            .iter()
            .any(|b| b.2.iter().any(|name| name == "main"))
    });
    view.send("1", "shop", true);
    let answered = view.answered("shop");
    assert!(answered.changes.is_none());
    std::fs::remove_file(pending).unwrap();
    let done = view.till("checkout", |s| s.changes.is_some());
    assert_eq!(done.changes.unwrap().unwrap().commits.len(), 1);
    assert_eq!(done.items, answered.items);
}

#[test]
fn the_three_unmerged_versions_go_only_to_the_requester_and_never_update_the_index() {
    let rig = Rig::new("index", USUAL);
    let root = rig.root.join("work");
    git(&root, &["init", "-q", "-b", "main"]);
    let path = "shop [tea].rs";
    let save = |line: &str| {
        std::fs::write(root.join(path), line).unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", line]);
    };
    save("common");
    git(&root, &["checkout", "-qb", "site"]);
    save("incoming");
    git(&root, &["checkout", "-q", "main"]);
    save("current");
    git(&root, &["read-tree", "-m", "HEAD^", "HEAD", "site"]);
    let folder = root.to_string_lossy().to_string();
    let mut first = rig.view();
    let mut other = rig.view();
    let bytes = || std::fs::read(root.join(".git/index")).unwrap();
    let before = bytes();
    let ask = |path: &str, tag| Request::Merge {
        folder: folder.clone(),
        path: path.into(),
        tag,
    };
    assert_eq!(first.ask(ask(path, 19)), None);
    let answer = first.till("three unmerged stages", |s| !s.merges.is_empty());
    let (tag, sides) = &answer.merges[0];
    assert_eq!(*tag, 19);
    let sides = sides.as_deref().unwrap();
    assert_eq!(sides.ours.as_deref(), Some("current"));
    assert_eq!(sides.theirs.as_deref(), Some("incoming"));
    assert_eq!(sides.base.as_deref(), Some("common"));
    assert_eq!(other.ask(Request::Viewing { chat: None }), None);
    assert!(other.now().merges.is_empty());
    assert_eq!(bytes(), before);
    assert_eq!(std::fs::read_to_string(root.join(path)).unwrap(), "current");
    // A previous listing cannot keep an entry alive after a separate Git operation.
    git(&root, &["add", "."]);
    assert_eq!(first.ask(ask(path, 20)), None);
    let gone = first.till("conflict already gone", |s| s.merges.len() == 2);
    assert_eq!(gone.merges[1], (20, None));
}

#[test]
fn an_explicit_codex_review_is_receipted_once_and_visible_after_restart() {
    let mut rig = Rig::new("review-command", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("ask", "/review", false);
    let report = |s: &Seen| s.head.status == Status::Idle && s.texts() == ["Check the cart total."];
    let answer = view.till("a review report", report);
    assert_eq!(answer.said("ask").unwrap().text, "/review");
    assert!(answer.head.queue.is_empty());
    drop(view);
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    view.till("the previous review", report);
    view.send("later", "shop", false);
    view.answered("shop");
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/review-calls"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}
