//! Local launch settings never arrive through the wire.
use super::*;
use ::client::agent_profile::Profile;
use std::fs;
use std::path::Path;

fn rig() -> Rig {
    let name = format!("hn-{}-profiles", uuid::Uuid::new_v4().simple());
    Rig::with_setup(std::env::temp_dir().join(name), USUAL, |root| {
        fs::write(root.join("agent/profile-test"), "").unwrap();
    })
}

fn wrapper(rig: &Rig, name: &str) -> Profile {
    let path = rig.root.join("home").join(format!("{name} launch"));
    let body = format!(
        r#"#!/bin/sh
set -eu
[ "$1" = "--folder" ]
[ "$2" = 'shop space ; $HOME *' ]
[ "$SHOP_TARGET" = "$SHOP_SOURCE" ]
[ -n "$SHOP_TARGET" ]
shift 2
echo opened >> "$STAND_IN_HOME/custom-{name}"
exec "$HOME/.local/bin/{name}" "$@"
"#
    );
    script(&path, &body);
    Profile::from_fields(
        path.to_str().unwrap(),
        "--folder\nshop space ; $HOME *",
        "SHOP_TARGET SHOP_SOURCE",
        "shop/review\nsite/check",
    )
    .unwrap()
}

fn no_value_in_state(rig: &Rig) {
    for entry in fs::read_dir(rig.home().path()).unwrap().flatten() {
        let path = entry.path();
        if path.is_file() {
            let bytes = fs::read(path).unwrap();
            assert!(
                !bytes
                    .windows(b"fake-launch-value-only".len())
                    .any(|s| s == b"fake-launch-value-only")
            );
        }
    }
}

#[test]
fn literal_launch_profiles_apply_to_new_chats_and_terminals_and_never_change_a_running_agent() {
    let rig = rig();
    let mut old = rig.view();
    assert_eq!(
        old.ask(Request::New {
            chat: "site".into(),
            agent: "claude".into(),
            folder: rig.root.join("work").to_string_lossy().into_owned(),
            settings: Settings::default()
        }),
        None
    );
    old.turn_to("site");
    old.send("first", "first", true);
    old.answered("first");
    let running = rig.agent();
    let mut view = rig.view();
    let profile = wrapper(&rig, "claude");
    let blank = Profile::default();
    let known = |s: &Seen| {
        s.agents
            .iter()
            .find(|a| a.agent == "claude")
            .is_some_and(|row| row.installed && row.models.iter().any(|m| m.id == "shop/review"))
    };
    profile.save(rig.home().path(), "claude", &blank).unwrap();
    assert_eq!(view.ask(Request::Agents), None);
    old.till("models sent to the first window", known);
    view.till("new models", known);
    let agent = view.agents("claude");
    let wire = serde_json::to_string(&agent).unwrap();
    for hidden in [
        "SHOP_TARGET",
        "SHOP_SOURCE",
        "fake-launch-value-only",
        "claude launch",
        "--folder",
    ] {
        assert!(!wire.contains(hidden));
    }
    old.send("second", "second", true);
    old.answered("second");
    assert_eq!(rig.agent(), running);
    let proof = rig.root.join("agent/custom-claude");
    assert!(!proof.exists());
    view.begin(&rig, "claude");
    view.send("1", "site", true);
    view.answered("site");
    assert_eq!(fs::read_to_string(&proof).unwrap(), "opened\n");
    let done = view.till("saved session", |s| {
        s.row().status == Status::Idle && s.row().session.is_some()
    });
    let session = done.row().session.as_deref().unwrap();
    let lease = uuid::Uuid::new_v4().to_string();
    let mut terminal = Rig::command(&rig.root, USUAL)
        .current_dir(rig.root.join("work"))
        .arg("terminal")
        .arg(rig.home().path())
        .args(["claude", "{}", "resume", CHAT, session, &lease])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    until("terminal uses the same profile", || {
        rig.root.join("agent/cli-open").exists()
    });
    drop(terminal.stdin.take());
    assert!(terminal.wait().unwrap().success());
    assert_eq!(fs::read_to_string(&proof).unwrap(), "opened\nopened\n");
    blank.save(rig.home().path(), "claude", &profile).unwrap();
    assert_eq!(view.ask(Request::Agents), None);
    view.till("custom models removed", |s| !known(s));
    assert!(alive(running));
    no_value_in_state(&rig);
}

#[test]
fn recovery_with_a_changed_profile_uses_the_saved_host_instead_of_replaying_a_launch() {
    let mut rig = rig();
    let profile = wrapper(&rig, "claude");
    let blank = Profile::default();
    profile.save(rig.home().path(), "claude", &blank).unwrap();
    let mut view = rig.view();
    assert_eq!(view.ask(Request::Agents), None);
    view.begin(&rig, "claude");
    view.send("1", "shop", true);
    view.answered("shop");
    let running = rig.agent();
    rig.crash();
    blank.save(rig.home().path(), "claude", &profile).unwrap();
    fs::remove_file(&profile.command).unwrap();
    rig.again();
    let mut view = rig.view();
    view.watch();
    view.answered("shop");
    view.send("2", "site", true);
    view.answered("site");
    assert_eq!(rig.agent(), running);
    assert_eq!(
        fs::read_to_string(rig.root.join("agent/custom-claude")).unwrap(),
        "opened\n"
    );
    no_value_in_state(&rig);
}

#[test]
fn changing_an_acp_profile_retires_the_old_catalogue_without_starting_a_chat() {
    let rig = rig();
    rig.install_acp(".local/bin", "cursor-agent");
    let mut view = rig.view();
    let lookup = |view: &mut View, n| {
        assert_eq!(
            view.ask(Request::Commands {
                agent: "cursor".into(),
                folder: rig.root.join("work").to_string_lossy().into_owned(),
                model: None
            }),
            None
        );
        let answers = view.till("commands", |s| s.commands.len() > n);
        assert!(answers.commands[n].1.is_some());
        rig.pid("probe-pid")
    };
    let old = lookup(&mut view, 0);
    let profile = wrapper(&rig, "cursor-agent");
    profile
        .save(rig.home().path(), "cursor", &Profile::default())
        .unwrap();
    assert_eq!(view.ask(Request::Agents), None);
    let new = lookup(&mut view, 1);
    assert_ne!(old, new);
    until("old catalogue retired", || !alive(old));
    assert_eq!(
        fs::read_to_string(rig.root.join("agent/custom-cursor-agent")).unwrap(),
        "opened\n"
    );
    assert_eq!(rig.hosts(), 0);
    no_value_in_state(&rig);
}

#[test]
fn an_unavailable_custom_program_never_falls_back_to_the_default_executable() {
    let rig = rig();
    let mut view = rig.view();
    let mut profile = wrapper(&rig, "claude");
    fs::remove_file(&profile.command).unwrap();
    profile.models.clear();
    profile
        .save(rig.home().path(), "claude", &Profile::default())
        .unwrap();
    assert_eq!(view.ask(Request::Agents), None);
    view.till("not installed", |s| {
        s.agents.iter().any(|a| a.agent == "claude" && !a.installed)
    });
    view.begin(&rig, "claude");
    view.send("one", "hello", true);
    view.till("no automatic fallback", |s| s.problem().is_some());
    assert!(!rig.root.join("agent/pid").exists());
    no_value_in_state(&rig);
}

#[test]
fn startup_diagnostics_cannot_copy_a_forwarded_environment_value_into_the_journal() {
    let rig = rig();
    let mut view = rig.view();
    let profile = wrapper(&rig, "claude");
    script(
        Path::new(&profile.command),
        "#!/bin/sh\nprintf '%s\\n' \"$SHOP_TARGET\" >&2\nexit 1\n",
    );
    profile
        .save(rig.home().path(), "claude", &Profile::default())
        .unwrap();
    assert_eq!(view.ask(Request::Agents), None);
    view.begin(&rig, "claude");
    view.send("1", "shop", true);
    let ended = view.till("startup error", |s| s.problem().is_some());
    assert!(
        !serde_json::to_string(&ended.items)
            .unwrap()
            .contains("fake-launch-value-only")
    );
    no_value_in_state(&rig);
}
