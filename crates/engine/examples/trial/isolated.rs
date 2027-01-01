//! Run the real launcher paths with a synthetic source, environment and
//! executable set. The test process itself never changes its own HOME.
use super::*;

const CHECK: &str = r#"#!/bin/sh
set -eu
root=${HOME%/*}
test "$PWD" = "$HOME"
test "$HERDR_APP_HOME" = "$root/profile"
test "$HERDR_NATIVE_HOME" = "$root/engine"
test "$HERDR_KIT_STATE" = "$root/state"
test "$HC_SESSION" = "native-$(/bin/cat "$root/session")"
test "$HERDR_CORE_SESSION" = "$HC_SESSION"
test "$HERDR_NATIVE_DEFER_PROBES" = "1"
test -z "${OPENAI_API_KEY-}${CODEX_HOME-}${CLAUDE_CONFIG_DIR-}${HC_SOCKET-}${TRIAL_CHECK-}"
name=${0##*/}
printf '%s %s\n' "$name" "$*" >>"$root/trace"
if [ "$name" = window ] && [ "${2-}" = --import-projects ]; then
    /bin/mkdir "$HERDR_APP_HOME/layouts"
    printf '{}' >"$HERDR_APP_HOME/layouts/kit.json"
fi
if [ "$name" = task-kit ] && [ $# -eq 1 ]; then "$HERDR_KIT_STATE/agent/bin/kit" threads; fi
"#;

/// Written by another process. One that a parallel test is starting would
/// keep our own handle open, and Linux runs no file that is open for writing.
fn executable(path: &Path, text: &str) -> Result<()> {
    let write = "printf %s \"$2\" > \"$1\" && chmod 700 \"$1\"";
    let mut writer = Command::new("/bin/sh");
    writer.args(["-c", write, "sh"]).arg(path).arg(text);
    ensure!(
        writer.status()?.success(),
        "Cannot write {}",
        path.display()
    );
    Ok(())
}

fn exercise() -> Result<()> {
    let root = std::env::current_dir()?;
    check(&root)?;
    let original = root.join("original");
    ensure!(
        std::env::home_dir().as_deref() == Some(original.as_path())
            && original.join(".test-marker").is_file(),
        "synthetic fixture only"
    );
    let bin = root.join("bin");
    run(
        &root,
        &bin,
        &[
            "--prepare-sessions".into(),
            original.join("profile").into_os_string(),
        ],
    )?;
    run(&root, &bin, &[])?;
    fs::write(root.join("engine/journal.db"), b"")?;
    run(&root, &bin, &[])?;
    ensure!(
        launch(&root, &bin, true)?
            .arg("--version")
            .status()?
            .success(),
        "trial engine failed"
    );
    for name in ["tasks", "knowledge", "skills"] {
        run(&root, &bin, &["--panel".into(), name.into()])?;
        run(&root, &bin, &["--panel".into(), name.into(), "off".into()])?;
    }
    // A substituted panel layout or thread command must never be used on
    // relaunch. The fake apps record every invocation in the same trace.
    let layout = root.join("profile/layouts/kit.json");
    fs::remove_file(&layout)?;
    fs::hard_link(original.join("profile/shared.json"), &layout)?;
    let args = ["--panel".into(), "tasks".into()];
    assert!(run(&root, &bin, &args).is_err());
    fs::remove_file(&layout)?;
    fs::write(layout, "{}")?;
    let kit = root.join("state/agent/bin/kit");
    fs::remove_file(&kit)?;
    symlink(original.join(".local/bin/hc"), kit)?;
    assert!(run(&root, &bin, &args).is_err());
    assert!(run(&root, &bin, &[]).is_err());
    Ok(())
}

#[test]
fn panels_and_snapshot_use_only_the_synthetic_trial() -> Result<()> {
    if std::env::var("TRIAL_CHECK").as_deref() == Ok("1") {
        return exercise();
    }
    let scratch = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .prefix("hn-trial.")
        .rand_bytes(8)
        .tempdir_in(Path::new("/tmp").canonicalize()?)?;
    let root = scratch.path();
    let id = root
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .strip_prefix("hn-trial.")
        .unwrap();
    fs::write(root.join("session"), id)?;
    for dir in [
        "home/.local/bin",
        "profile",
        "engine",
        "state",
        "bin",
        "original/profile",
        "original/.local/bin",
        "original/.local/state/herdr-kit",
        "original/.claude/projects/shop",
    ] {
        fs::create_dir_all(root.join(dir))?;
    }
    for name in ["window", "herdr-native-engine"] {
        executable(&root.join("bin").join(name), CHECK)?;
    }
    let original = root.join("original");
    fs::write(original.join(".test-marker"), b"")?;
    let path = original.join(".local/bin");
    for name in ["task-kit", "wiki-kit", "skl"] {
        executable(&path.join(name), CHECK)?;
    }
    for name in ["hc", "claude", "codex"] {
        executable(
            &path.join(name),
            "#!/bin/sh\nprintf touched >\"$HOME/unexpected\"\nexit 1\n",
        )?;
    }
    let kit = original.join(".local/state/herdr-kit");
    let inputs = [
        (
            original.join("profile/shared.json"),
            r#"{"kit.open":{"chat":"active"},"authorization":"fake-secret"}"#,
        ),
        (
            kit.join("chats.json"),
            r#"[{"id":"active","session":"live-session","agent":"claude","open":1,"title":"Cart","live":{"busy":true},"token":"fake-secret"}]"#,
        ),
        (kit.join("sessions.json"), "[]"),
        (
            original.join(".claude/projects/shop/live-session.jsonl"),
            r#"{"type":"user","message":{"content":"Cart"}}
{"type":"assistant","message":{"content":[{"type":"text","text":"Reply"},{"type":"tool_use","name":"Read","input":{"file":"fake-secret"}}]}}
"#,
        ),
        (original.join(".claude/.credentials.json"), "fake-secret"),
    ];
    for (file, data) in &inputs {
        fs::write(file, data)?;
    }
    let result = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "isolated::panels_and_snapshot_use_only_the_synthetic_trial",
        ])
        .env_clear()
        .env("HOME", &original)
        .env("PATH", &path)
        .env("USER", "shop")
        .env("TRIAL_CHECK", "1")
        .env("HERDR_APP_HOME", original.join("profile"))
        .env("HERDR_NATIVE_HOME", original.join("engine"))
        .env("HERDR_KIT_STATE", &kit)
        .env("OPENAI_API_KEY", "fake-secret")
        .env("CLAUDE_CONFIG_DIR", &original)
        .env("CODEX_HOME", &original)
        .env("HC_SESSION", "test-ordinary")
        .env("HERDR_CORE_SESSION", "test-ordinary")
        .env("HC_SOCKET", "foreign")
        .current_dir(root)
        .output()?;
    assert!(result.status.success(), "{result:?}");
    let trace = fs::read_to_string(root.join("trace"))?;
    assert_eq!(
        trace.lines().collect::<Vec<_>>(),
        [
            &format!(
                "window --native --import-projects {}",
                original.join("profile").display()
            ),
            "window --native",
            "window --native",
            "herdr-native-engine --version",
            "task-kit herdr",
            "kit threads",
            "task-kit herdr off",
            "wiki-kit herdr",
            "wiki-kit herdr off",
            "skl herdr --apply",
            "skl herdr off --apply",
        ]
    );
    for (file, data) in inputs {
        assert_eq!(fs::read_to_string(file)?, data);
    }
    assert!(!original.join("unexpected").exists());
    assert!(!root.join("home/unexpected").exists());
    assert!(!root.join("home/.claude").exists());
    let mut copied = false;
    for file in fs::read_dir(root.join("engine/kit-view"))? {
        let data = fs::read_to_string(file?.path())?;
        copied |= data.contains("Reply");
        assert!(!data.contains("fake-secret") && !data.contains("live-session"));
    }
    assert!(copied);
    Ok(())
}
