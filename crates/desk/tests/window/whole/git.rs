//! A comment on a real working-tree diff reaches the agent with its line.
use super::*;
use std::{fs, process::Command};

#[gpui::test]
fn an_inline_git_comment_reaches_the_agent_with_its_context(cx: &mut TestAppContext) {
    let rig = Rig::new("git-inline-comment", USUAL);
    let work = rig.root.join("work");
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", rig.root.join("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(&work)
            .args(["-c", "user.name=Shop", "-c", "user.email=shop@example.test"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    };
    git(&["init", "-q", "--template=", "-b", "main"]);
    let file = work.join("stock.txt");
    fs::write(&file, "tea\ncoffee\n").unwrap();
    git(&["add", "stock.txt"]);
    git(&["commit", "-qm", "Initial stock"]);
    fs::write(&file, "tea\noolong\n").unwrap();

    let mut observer = rig.view();
    observer.begin(&rig, "claude");
    let mut r = open(cx, &rig);
    r.scene.keys("cmd-shift-g");
    r.till("Git diff for stock.txt", |m, _| {
        m.checkout().is_some_and(|checkout| {
            checkout.diffs.contains_key(&(Scope::Work, "stock.txt".into()))
        })
    });
    r.scene.frame(240);
    r.scene.comment("new-2", "Keep a separate row for oolong.");
    assert!(r.scene.sees("note-0") && r.scene.sees("notes-chip"));
    r.scene.keys("cmd-l");
    r.scene.frame(240);
    r.post("Review stock");

    // The stand-in echoes the input received on the actual provider connection.
    r.done(
        "claude",
        "Review stock\n\nComments on the code:\n\nstock.txt:2\n> oolong\n\nComment: Keep a separate row for oolong.",
    );
    assert!(!r.scene.sees("notes-chip"));
    r.post("Continue");
    r.done("claude", "Continue");
}
