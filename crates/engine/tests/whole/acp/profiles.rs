//! Run a full option catalogue, the older models and modes, and an
//! agent whose sandbox can only be chosen before the process starts.
use super::*;

fn reopen(agent: &str, method: &str, model: Option<&str>) -> Rig {
    let mut rig = Rig::new(&format!("protocol-{agent}"), "300,200,600000");
    let row = agents::Agent::find(agent).unwrap().acp().unwrap();
    let data = rig.root.join("agent");
    std::fs::write(data.join("profile"), agent).unwrap();
    rig.install_acp(
        row.dirs.iter().find_map(|s| s.strip_prefix("~/")).unwrap(),
        row.bin,
    );
    let mut view = rig.view();
    view.begin(&rig, agent);
    view.send("1", "shop", true);
    let seen = view.answered("shop");
    assert_eq!(seen.texts(), ["Done: shop"]);
    view.set(Settings {
        access: Some(Access::Plan),
        model: model.map(String::from),
        ..Default::default()
    });
    // Exercise the real transport and restore the old session in a new
    // process. A replay during load must not duplicate existing items.
    let first = rig.agent();
    until("the idle process exits", || {
        !alive(first) && rig.hosts() == 0
    });
    rig.crash();
    rig.again();
    let mut view = rig.view();
    view.watch();
    view.till("saved messages", |s| s.texts() == ["Done: shop"]);
    view.send("2", "site", true);
    let last = view.answered("site");
    assert_eq!(last.texts(), ["Done: shop", "Done: site"]);
    assert_eq!(last.row().session.as_deref(), Some("shop"));
    let opens = std::fs::read_to_string(data.join("opens")).unwrap();
    assert_eq!(opens.lines().collect::<Vec<_>>(), ["session/new", method]);
    assert_ne!(rig.agent(), first);
    rig
}

#[test]
fn config_options_work_on_a_session_that_resumes_without_replay() {
    let rig = reopen("opencode", "session/resume", Some("big"));
    let settings = std::fs::read_to_string(rig.root.join("agent/settings")).unwrap();
    let rules = std::fs::read_to_string(rig.root.join("agent/rules")).unwrap();
    assert_eq!(rules.lines().collect::<Vec<_>>(), ["ask", "default"]);
    let values = settings
        .lines()
        .map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(v["method"], "session/set_config_option");
            (
                v["params"]["configId"].as_str().unwrap().to_string(),
                v["params"]["value"].as_str().unwrap().to_string(),
            )
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(values["size"], "big");
    assert_eq!(values["work"], "plan");
}

#[test]
fn legacy_lists_set_the_model_and_mode_and_ignore_a_replayed_answer() {
    let rig = reopen("gemini", "session/load", Some("big"));
    let settings = std::fs::read_to_string(rig.root.join("agent/settings")).unwrap();
    let values = settings
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert!(
        values
            .iter()
            .any(|v| v["method"] == "session/set_model" && v["params"]["modelId"] == "big")
    );
    assert!(
        values
            .iter()
            .any(|v| v["method"] == "session/set_mode" && v["params"]["modeId"] == "plan")
    );
    assert!(
        values
            .iter()
            .all(|v| v["method"] != "session/set_config_option")
    );
}

#[test]
fn a_sandbox_only_agent_resumes_in_a_new_process_with_the_right_permissions() {
    let rig = reopen("dsh", "session/resume", None);
    let starts = std::fs::read_to_string(rig.root.join("agent/sandboxes")).unwrap();
    assert_eq!(
        starts.lines().collect::<Vec<_>>(),
        ["workspace-write", "read-only"]
    );
    assert!(!rig.root.join("agent/settings").exists());
}

#[test]
fn the_cli_inherits_its_own_inline_options_and_never_grants_itself_more_access() {
    for (agent, version) in [
        ("opencode", "1.18.31"),
        ("opencode", "2.0.0"),
        ("copilot", "1.0.88"),
    ] {
        let root =
            std::env::temp_dir().join(format!("hn-{}-acp-env", uuid::Uuid::new_v4().simple()));
        let rig = Rig::with_setup(root, USUAL, |root| {
            std::fs::write(root.join("agent/acp-environment"), version).unwrap();
        });
        let profile = agents::Agent::find(agent).unwrap().acp().unwrap();
        rig.install_acp(
            profile
                .dirs
                .iter()
                .find_map(|s| s.strip_prefix("~/"))
                .unwrap(),
            profile.bin,
        );
        let mut view = rig.view();
        view.begin(&rig, agent);
        view.set(Settings {
            access: Some(Access::Ask),
            ..Default::default()
        });
        view.send("1", "shop", false);
        // The stand-in checks both environment rules and startup arguments
        // before it accepts a turn, using only the fixture values above.
        let seen = view.answered("shop");
        assert_eq!(seen.row().settings.allows(), Access::Ask);
    }
}
