//! Use the same private CLI as a child. Every program is a stand-in.
use super::*;

fn parent(rig: &Rig, access: Access) -> View {
    let mut view = rig.view();
    view.begin(rig, "claude");
    view.set(Settings {
        access: Some(access),
        ..Default::default()
    });
    view
}

#[test]
fn an_agent_cannot_turn_a_plan_only_assignment_into_permission_to_edit() {
    let rig = Rig::new("delegate-plan", USUAL);
    rig.install_acp(".local/bin", "grok");
    let view = parent(&rig, Access::Plan);
    for mode in ["--report", "--handoff"] {
        let reply = run(&rig, CHAT, &["new", mode, "--agent", "grok", "shop"]);
        assert!(reply.unwrap_err().contains("cannot inherit"), "{mode}");
        assert_eq!(view.now().rows.len(), 1);
    }
    assert!(!rig.root.join("agent/words").exists());
    let reply = run(
        &rig,
        CHAT,
        &["new", "--report", "--agent", "codex", "question"],
    )
    .unwrap();
    let child = reply.split_whitespace().next().unwrap();
    let list = view.till("delegation", |s| s.rows.iter().any(|r| r.chat == child));
    assert_eq!(
        list.rows
            .iter()
            .find(|r| r.chat == child)
            .unwrap()
            .settings
            .access,
        Some(Access::Plan)
    );
}

#[test]
fn the_next_task_checks_the_current_permission_of_each_thread() {
    let rig = Rig::new("delegate-next", USUAL);
    let mut view = parent(&rig, Access::Edits);
    let reply = run(&rig, CHAT, &["new", "--report", "question"]).unwrap();
    let child = reply.split_whitespace().next().unwrap();
    let mut other = rig.view();
    other.turn_to(child);
    other.till("question", |s| s.head.status == Status::Blocked);
    view.set(Settings {
        access: Some(Access::Plan),
        ..Default::default()
    });
    let follow = || run(&rig, CHAT, &["send", child, "inspect"]);
    assert!(follow().unwrap_err().contains("broader access"));
    assert!(other.now().head.queue.is_empty());
    other.set(Settings {
        access: Some(Access::Plan),
        ..Default::default()
    });
    assert!(follow().is_ok());
    other.till("accepted in the queue", |s| s.head.queue.len() == 1);
}

const SCHEMA: &str = r#"{"type":"object","properties":{"verified":{"type":"boolean"}},"required":["verified"],"additionalProperties":false}"#;

fn typed(rig: &Rig, task: &str) -> String {
    run(rig, CHAT, &["new", "--report", "--schema", SCHEMA, task])
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned()
}

fn answers(seen: &Seen) -> Vec<talk::kit::Letter<'_>> {
    seen.items
        .iter()
        .filter_map(|i| match &i.body {
            Body::User(msg) => talk::kit::Letter::parse(&msg.text).filter(|l| l.kind == "report"),
            _ => None,
        })
        .collect()
}

#[test]
fn the_child_can_correct_bad_data_and_only_the_accepted_object_survives_restart() {
    use std::io::Write;
    use std::process::Stdio;
    let mut rig = Rig::new("delegate-data", USUAL);
    let mut source = parent(&rig, Access::Ask);
    source.send("hello", "first", false);
    source.answered("first");
    let child = typed(&rig, "check ask");
    let mut view = rig.view();
    view.turn_to(&child);
    let asked = view.till("question", |s| s.head.status == Status::Blocked);
    assert!(asked.items.iter().any(|i|matches!(&i.body,Body::User(v) if v.text.contains("kit output") && v.text.contains("verified"))));
    let valid = r#"{"verified":true}"#;
    let out = |id: &str, data: &str| run(&rig, id, &["output", data]);
    assert!(out(CHAT, valid).is_err());
    assert!(out("", valid).is_err());
    assert!(
        out(&child, r#"{"verified":1}"#)
            .unwrap_err()
            .contains("boolean")
    );
    let mut pipe = command(&rig, &child)
        .args(["output", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    pipe.stdin
        .take()
        .unwrap()
        .write_all(valid.as_bytes())
        .unwrap();
    assert!(pipe.wait_with_output().unwrap().status.success());
    assert!(out(&child, r#"{"verified":false}"#).is_err());
    assert!(answers(&source.now()).is_empty());
    rig.crash();
    rig.again();
    let mut source = rig.view();
    source.watch();
    let mut view = rig.view();
    view.turn_to(&child);
    view.till("same question", |s| !s.head.asks.is_empty());
    assert!(run(&rig, &child, &["output", valid]).is_ok());
    view.answer(Answer::Allow);
    let seen = source.till("verified child result", |s| !answers(s).is_empty());
    let reports = answers(&seen);
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].chat, child);
    assert_eq!(reports[0].text, valid);
    assert!(!reports[0].broken);
    assert!(run(&rig, &child, &["output", valid]).is_err());
    run(&rig, CHAT, &["send", &child, "second"]).unwrap();
    let next = source.till("plain follow up", |s| answers(s).len() == 2);
    let reports = answers(&next);
    assert!(reports[1].text.contains("Done: second") && !reports[1].text.contains("verified"));
}

#[test]
fn an_unmatched_answer_returns_an_error_without_replaying_the_bad_payload() {
    let rig = Rig::new("delegate-malformed", USUAL);
    let mut source = parent(&rig, Access::Ask);
    source.send("hello", "first", false);
    source.answered("first");
    for extra in [
        vec!["new", "--schema", SCHEMA, "shop"],
        vec!["new", "--report", "--schema", "{}", "shop"],
        vec![
            "new", "--report", "--schema", SCHEMA, "--schema", SCHEMA, "shop",
        ],
    ] {
        assert!(run(&rig, CHAT, &extra).is_err());
    }
    let id = typed(&rig, "plain answer");
    let seen = source.till("unmatched child", |s| !answers(s).is_empty());
    let reports = answers(&seen);
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].chat, id);
    assert!(reports[0].broken);
    assert!(reports[0].text.contains("kit read") && !reports[0].text.contains("plain answer"));
    assert_eq!(seen.rows.len(), 2);
}
