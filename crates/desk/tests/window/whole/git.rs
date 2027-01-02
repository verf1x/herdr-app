//! A comment on a real working-tree diff reaches the agent with its line.
use super::*;
use std::{fs, process::Command};

#[gpui::test]
fn an_inline_git_comment_reaches_the_agent_with_its_context(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!(
        "hn-{}-git-inline-comment",
        &uuid::Uuid::new_v4().simple().to_string()[..10]
    ));
    let rig = Rig::with_setup(root, USUAL, |root| {
        fs::write(root.join("agent/record-claude-input"), "").unwrap();
    });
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

    let comment = "Keep a separate row for oolong.";
    let prompt = format!(
        "Review stock\n\nComments on the code:\n\nstock.txt:2\n> oolong\n\nComment: {comment}"
    );
    r.done("claude", &prompt);
    assert!(!r.scene.sees("notes-chip"));
    r.post("Continue");
    r.done("claude", "Continue");

    // The reply only echoes the last text block. Check the original input instead.
    let input = fs::read_to_string(rig.root.join("agent/claude-input.jsonl")).unwrap();
    let requests: Vec<serde_json::Value> = input
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let [first, second] = requests.as_slice() else {
        panic!("expected two Claude user requests, got {}", requests.len());
    };
    for (request, expected, occurrences) in [(first, prompt.as_str(), 1), (second, "Continue", 0)] {
        let texts: Vec<_> = request["message"]["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect();
        assert!(texts.contains(&expected), "missing expected prompt in {} text blocks", texts.len());
        assert_eq!(
            texts
                .iter()
                .map(|text| text.matches(comment).count())
                .sum::<usize>(),
            occurrences,
            "unexpected number of inline comments across {} text blocks",
            texts.len()
        );
    }
}
