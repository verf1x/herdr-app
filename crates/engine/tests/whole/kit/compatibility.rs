//! Run the installed private command, including its argument parser and stdin.
use super::*;
use std::io::Write;
use std::process::Stdio;

fn pipe(rig: &Rig, caller: &str, args: &[&str], text: &str) -> String {
    let mut child = command(rig, caller)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[test]
fn command_errors_exit_once_without_starting_or_changing_a_thread() {
    let rig = Rig::new("kit-errors", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    let before = run(&rig, CHAT, &["threads"]).unwrap();
    assert!(before.contains("claude  new"));
    for (args, reason) in [
        (vec!["neu", "write"], "Invalid command"),
        (vec!["new", "--reporting", "write"], "Unknown option"),
        (vec!["new", "--title"], "needs a value"),
        (vec!["new", "--worktree", "--from"], "needs a value"),
        (vec!["read"], "Invalid command"),
        (vec!["send", CHAT], "empty"),
        (vec!["send", CHAT, "-"], "empty"),
        (vec!["new", "   "], "empty"),
        (vec!["threads", "extra"], "Invalid command"),
        (vec!["read", CHAT, "--turns=x"], "takes a number"),
        (vec!["stop", CHAT, "extra"], "Invalid command"),
        (vec!["close", CHAT, "--confirmed=no"], "Unknown option"),
    ] {
        let out = command(&rig, CHAT).args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let why = String::from_utf8(out.stderr).unwrap();
        assert!(why.contains(reason), "{args:?} {why}");
        if reason == "Invalid command" || reason == "Unknown option" {
            assert!(why.contains("kit threads"), "{args:?} {why}");
        }
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    assert_eq!(run(&rig, CHAT, &["threads"]).unwrap(), before);
    assert!(view.now().items.is_empty());
}

#[test]
fn new_and_send_read_multiline_input_and_new_honours_the_callers_agent_or_override() {
    let rig = Rig::new("kit-stdin", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    let first = "я".repeat(60);
    let body = format!("{first} extra\ninside the thread");
    let started = pipe(&rig, CHAT, &["new", "-"], &body);
    let first_id = started.split_whitespace().next().unwrap();
    assert!(started.contains("No reply is due") && started.contains("the list"));
    view.turn_to(first_id);
    let ready = view.answered_by(&body, "claude");
    assert_eq!(ready.row().title.words().unwrap(), format!("{first}…"));
    let send = pipe(&rig, "", &["send", first_id, "-"], "more\ntwo");
    assert_eq!(send, "Sent");
    view.answered("more\ntwo");
    let read = |opts: &[&str]| {
        let mut args = vec!["read", first_id];
        args.extend_from_slice(opts);
        run(&rig, "", &args).unwrap()
    };
    assert_eq!(read(&["--turns", "0"]), read(&["--turns", "1"]));
    assert!(!read(&["--turns", "1"]).contains("inside the thread"));
    assert!(read(&["--all"]).contains(&body));
    let named = run(
        &rig,
        CHAT,
        &[
            "new",
            "--agent",
            "codex",
            "--model=big",
            "--effort",
            "high",
            "--title",
            "New shop",
            "steps",
        ],
    )
    .unwrap();
    let second = named.split_whitespace().next().unwrap();
    view.turn_to(second);
    let seen = view.answered_by("steps", "codex");
    let row = seen.row();
    assert_eq!(row.title.words(), Some("New shop"));
    assert_eq!(row.settings.model.as_deref(), Some("big"));
    assert_eq!(row.settings.effort.as_deref(), Some("high"));
    let list = run(&rig, CHAT, &["threads"]).unwrap();
    let lines = list.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 3, "{list}");
    for (line, id) in lines.iter().zip([second, first_id, CHAT]) {
        assert_eq!(line.split_whitespace().next().unwrap(), id);
    }
    assert!(
        lines[0].contains("codex  done  work  \"New shop\"  (made by you)"),
        "{list}"
    );
    assert!(lines[2].contains("(this thread)"));
    assert_eq!(
        run(&rig, CHAT, &["read", second, "--answer"]).unwrap(),
        "Done: steps"
    );
    view.send("last", "steps crash", false);
    view.till("a failed final step", |s| {
        s.rows
            .iter()
            .any(|r| r.chat == second && r.ended == Ended::Broken)
    });
    let error = run(&rig, CHAT, &["read", second, "--answer"]).unwrap();
    assert!(
        error.starts_with("It broke off: ") && !error.contains("Done: steps"),
        "{error}"
    );
    assert!(
        run(&rig, CHAT, &["threads"])
            .unwrap()
            .contains("codex  broke off")
    );
}

#[test]
fn sending_to_a_blocked_neighbour_waits_once_and_each_action_requires_confirmation() {
    let rig = Rig::new("kit-confirm", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    let other = run(&rig, "", &["new", "--agent", "codex", "question"]).unwrap();
    let id = other.split_whitespace().next().unwrap();
    view.turn_to(id);
    view.till("question", |s| !s.head.asks.is_empty());
    assert!(
        run(&rig, CHAT, &["threads"])
            .unwrap()
            .contains("asks the user")
    );
    for action in ["send", "stop", "close"] {
        let mut args = vec![action, id];
        if action == "send" {
            args.push("extra");
        }
        assert!(run(&rig, CHAT, &args).unwrap_err().contains("--confirmed"));
        args[1] = CHAT;
        args.push("--confirmed");
        assert!(run(&rig, CHAT, &args).unwrap_err().contains("itself"));
    }
    assert!(view.now().head.queue.is_empty());
    let msg = run(&rig, CHAT, &["send", id, "--confirmed", "check totals"]).unwrap();
    assert!(msg.contains("Queued") && msg.contains("Do not send it again"));
    let queued = view.till("the other agent holds the message", |s| {
        s.head.queue.len() == 1
    });
    let text = &queued.head.queue[0].text;
    assert!(
        text.contains("check totals")
            && text.contains("kind=\"message\"")
            && text.contains("Reply only if asked")
    );
    assert!(
        run(&rig, CHAT, &["close", id, "--confirmed"])
            .unwrap_err()
            .contains("Stop it first")
    );
    assert_eq!(
        run(&rig, CHAT, &["stop", id, "--confirmed"]).unwrap(),
        "Stopped"
    );
    view.till("stopped", |s| {
        s.rows
            .iter()
            .any(|r| r.chat == id && r.ended == Ended::Stopped)
    });
    assert!(
        run(&rig, CHAT, &["threads"])
            .unwrap()
            .contains("codex  stopped")
    );
    assert!(
        run(&rig, CHAT, &["stop", id, "--confirmed"])
            .unwrap_err()
            .contains("isn't working")
    );
    assert_eq!(
        run(&rig, CHAT, &["close", id, "--confirmed"]).unwrap(),
        "Closed"
    );
}
