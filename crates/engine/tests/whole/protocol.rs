//! Exercise the public diagnostic CLI with no installed provider or account.
use super::*;
use std::fs;
use std::io::Write;
use std::process::Stdio;

fn fixture(shared: bool) -> Rig {
    let root = std::env::temp_dir().join(format!(
        "hn-{}-proto",
        &uuid::Uuid::new_v4().simple().to_string()[..10]
    ));
    Rig::with_setup(root, USUAL, |root| {
        fs::write(root.join("agent/record-protocol"), "").unwrap();
        if shared {
            fs::write(root.join("agent/pooled"), "").unwrap();
            std::os::unix::fs::symlink(rig::program(), root.join("agent/launcher")).unwrap();
        }
    })
}

fn check_cli(rig: &Rig, agent: &str) {
    let sample = rig.home().path().join("protocol-1.json");
    until("complete projected exchange", || {
        fs::read_to_string(&sample).is_ok_and(|s| s.contains("\"done\""))
    });
    let command = |args: &[&str]| {
        let mut command = Rig::command(&rig.root, USUAL);
        command.arg("protocol").args(args);
        command
    };
    let list = command(&["list"]).output().unwrap();
    assert!(list.status.success());
    assert!(
        String::from_utf8(list.stdout)
            .unwrap()
            .starts_with(&format!("1\t{agent}\t"))
    );
    let out = command(&["export", "1"]).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let body = String::from_utf8(out.stdout).unwrap();
    assert!(!rig.home().path().join("log").exists());
    for name in [
        "secret-id",
        "secret-prompt",
        "secret-arguments",
        rig.root.to_str().unwrap(),
        "shop-token",
        "same",
    ] {
        assert!(!body.contains(name), "{name} in projection");
    }
    let trace: serde_json::Value = serde_json::from_str(&body).unwrap();
    let events = trace["frames"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|f| f["events"].as_array().unwrap())
        .collect::<Vec<_>>();
    assert!(
        events
            .iter()
            .any(|label| **label == "answer-delta" || **label == "answer"),
        "{body}"
    );
    assert!(events.iter().any(|label| **label == "done"));
    let expected = command(&["replay", "1"]).output().unwrap();
    assert!(expected.status.success());
    let mut pipe = command(&["replay", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    pipe.stdin
        .take()
        .unwrap()
        .write_all(body.as_bytes())
        .unwrap();
    let result = pipe.wait_with_output().unwrap();
    assert!(result.status.success());
    assert_eq!(expected.stdout, result.stdout);
    let unknown = command(&["export", "../secret-arguments"])
        .output()
        .unwrap();
    assert!(!unknown.status.success() && unknown.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&unknown.stderr).contains("secret-arguments"));
    // A previous version can legitimately produce different events. It
    // stays exportable, but playback must report the first divergence.
    let mut tampered = trace;
    tampered["frames"][0]["events"] = json!(["done", "failed"]);
    let old = rig.home().path().join("protocol-16.json");
    ::client::create_private(&old, tampered.to_string().as_bytes()).unwrap();
    assert!(
        command(&["export", "16"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let changed = command(&["replay", "16"]).output().unwrap();
    assert!(!changed.status.success());
    assert!(String::from_utf8_lossy(&changed.stderr).contains("differed at line 1"));
    tampered["frames"][0]["packet"]["env"] = json!({"SAMPLE_TOKEN":"shop-token"});
    fs::write(old, tampered.to_string()).unwrap();
    let bad = command(&["export", "16"]).output().unwrap();
    assert!(!bad.status.success() && bad.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&bad.stderr).contains("shop-token"));
}

#[test]
fn cli_replays_the_three_bridges_without_original_words_or_paths() {
    for agent in ["claude", "codex", "opencode"] {
        let rig = fixture(false);
        if let Some(row) = agents::Agent::find(agent).unwrap().acp() {
            rig.install_acp(
                row.dirs.iter().find_map(|s| s.strip_prefix("~/")).unwrap(),
                row.bin,
            );
        }
        let mut view = rig.view();
        view.begin(&rig, agent);
        view.send("secret-id", "secret-prompt", true);
        view.answered("secret-prompt");
        check_cli(&rig, agent);
    }
}

#[test]
fn shared_codex_uses_the_same_private_projection_for_approval_calls() {
    let rig = fixture(true);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("secret-id", "secret-prompt", true);
    view.till("question", |s| {
        s.head.status == Status::Blocked && s.head.asks.len() == 1
    });
    view.answer(Answer::Deny("secret-arguments".into()));
    view.till("response", |s| {
        s.head.status == Status::Idle && s.texts().contains(&"no: secret-prompt")
    });
    check_cli(&rig, "codex");
}

#[test]
fn normal_runs_do_not_create_protocol_files() {
    let rig = Rig::new("proto-off", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("test-id", "shop", true);
    view.answered("shop");
    assert!(!rig.home().path().join("log").exists());
    assert!(!rig.home().path().join("protocol-1.json").exists());
}
