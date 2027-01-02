//! Real Git diffs, worktree selection and inline comments.
use super::*;
use std::{fs, process::Command};

fn stock_repository(rig: &Rig, linked: bool) {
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
    if linked {
        git(&["worktree", "add", "-q", "-b", "review", "../review"]);
        fs::write(rig.root.join("review/stock.txt"), "tea\ncoffee\nmatcha\n").unwrap();
    }
    fs::write(&file, "tea\noolong\n").unwrap();
}

fn stock_diff(m: &Model, tree: &str, item: &str) -> bool {
    let Some(checkout) = m.checkout() else { return false };
    let key = (Scope::Work, "stock.txt".into());
    std::path::Path::new(&checkout.root).ends_with(tree)
        && checkout.shown().as_ref() == Some(&key)
        && checkout
            .diffs
            .get(&key)
            .is_some_and(|shown| shown.diff.lines.iter().any(|line| line.text == item))
}

#[gpui::test]
fn switching_git_worktrees_loads_the_diff_only_in_the_choosing_window(cx: &mut TestAppContext) {
    let rig = Rig::new("git-windows", USUAL);
    stock_repository(&rig, true);
    let mut observer = rig.view();
    observer.begin(&rig, "claude");
    let mut first = open(cx, &rig);
    assert_eq!(
        observer.ask(Request::New {
            chat: "sibling".into(),
            agent: "claude".into(),
            folder: rig.root.join("work").to_string_lossy().into_owned(),
            settings: Settings::default(),
        }),
        None
    );
    let mut second = Real::with_file(cx, &rig, rig.root.join("second.json"), || Ok(()));
    second.till("second chat", |m, _| m.desk.row("sibling").is_some());
    second.scene.cx.simulate_resize(gpui::size(gpui::px(1180.), gpui::px(780.)));
    second.scene.go(Page::Chat("sibling".into()));
    second.till("second feed", |m, _| m.here().is_some_and(|o| o.chat == "sibling"));
    second.scene.frame(260);

    for (window, draft) in [(&mut first, "check tea"), (&mut second, "review coffee")] {
        window.scene.keys("cmd-shift-g");
        window.till("main stock diff", |m, _| stock_diff(m, "work", "oolong"));
        window.scene.frame(240);
        assert!(window.scene.sees("new-2"));
        window.scene.keys("cmd-l");
        window.scene.write(draft);
    }

    // Git lists the main worktree first, even from the linked checkout.
    for (line, tree, item, row) in [
        ("line-1", "review", "matcha", "new-3"),
        ("line-0", "work", "oolong", "new-2"),
    ] {
        first.scene.press("tree");
        first.scene.press(line);
        first.till(item, |m, _| stock_diff(m, tree, item));
        first.scene.frame(240);
        assert!(first.scene.sees(row));
        assert_eq!(first.current().chat, CHAT);
        assert_eq!(first.scene.field(), "check tea");

        second.scene.hear(second.words.try_iter().collect());
        second.scene.frame(240);
        assert!(second.scene.model(|m| stock_diff(m, "work", "oolong")));
        assert!(second.scene.sees("new-2"));
        assert!(!second.scene.sees("new-3"));
        assert_eq!(second.current().chat, "sibling");
        assert_eq!(second.scene.field(), "review coffee");
    }
}

#[gpui::test]
fn an_inline_git_comment_reaches_the_agent_with_its_context(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!(
        "hn-{}-git-inline-comment",
        &uuid::Uuid::new_v4().simple().to_string()[..10]
    ));
    let rig = Rig::with_setup(root, USUAL, |root| {
        fs::write(root.join("agent/record-claude-input"), "").unwrap();
    });
    stock_repository(&rig, false);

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
