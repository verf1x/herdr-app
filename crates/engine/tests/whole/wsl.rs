//! The Windows command boundary with an isolated stand-in for the Windows
//! launcher. The Linux shell, agent process and JSON protocol are real.
use ::client::wsl::Machine;
use agents::{Agent, Begin, Heard, Want};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;
use talk::{Event, Message};

fn program(path: &Path, script: &str) {
    super::rig::script(path, &format!("#!/bin/sh\nset -eu\n{script}\n"));
}

#[test]
fn wsl_agent_replies_over_stdio_with_the_project_and_picture_in_linux() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let work = root.join("Shop & tea $HOME");
    let bin = root.join(".local/bin");
    let state = root.join("agent");
    fs::create_dir_all(&bin)?;
    fs::create_dir(&state)?;
    fs::create_dir(&work)?;
    let launcher = root.join("wsl.exe");
    program(
        &launcher,
        r#"
[ "$1" = --distribution ] && [ "$2" = Shop ] && [ "$3" = --cd ] &&
[ "$4" = / ] && [ "$5" = --exec ] || exit 1
here=$(dirname "$0")
shift 5
cd /
exec /usr/bin/env -i HOME="$here" SHELL=/bin/sh PATH=/usr/bin:/bin \
  HC_SESSION=test-wsl HERDR_APP_HOME="$here/profile" HERDR_NATIVE_HOME="$here/engine" \
  WSL_DISTRO_NAME=Shop STAND_IN_HOME="$here/agent" "$@"
"#,
    );
    let binary = super::rig::program()
        .with_file_name("examples")
        .join("stand-in");
    ensure!(binary.is_file(), "Build the stand-in first");
    std::os::unix::fs::symlink(binary, state.join("codex"))?;
    program(
        &bin.join("codex"),
        r#"
printf '%s' "$PWD" >"$HOME/cwd"
exec "$HOME/agent/codex" "$@"
"#,
    );
    assert!(Machine::probe(launcher.clone(), "Site", &["codex"]).is_err());
    let guest = Machine::probe(launcher, "Shop", &["codex", "missing-shop-agent"])?;
    assert!(guest.program("missing-shop-agent").is_none());
    program(&bin.join("missing-shop-agent"), "exit 0");
    assert!(guest.refresh(&["codex", "missing-shop-agent"])?);
    assert!(guest.program("missing-shop-agent").is_some());
    assert!(!guest.refresh(&["codex", "missing-shop-agent"])?);
    let windows =
        |path: &Path| format!(r"\\wsl$\Shop{}", path.to_str().unwrap().replace('/', r"\"));
    let picture = work.join("Чай с мятой.png");
    image::RgbImage::new(8, 6).save(&picture)?;
    let original = windows(&picture);
    let cwd = windows(&work);
    let folder = guest.paths.from_windows(&cwd).unwrap();
    let message = Message {
        id: "one".into(),
        text: "show tea".into(),
        files: vec![guest.paths.from_windows(&original).unwrap()],
        ..Default::default()
    };
    let (spec, mut bridge) = Agent::Codex.begin(
        &Begin::New("shop".into()),
        &Default::default(),
        &folder,
        vec![],
    );
    let mut cli = Command::new(guest.program(&spec.name).context("no Linux program")?);
    cli.args(spec.args);
    assert!(guest.command(&cli, Some("//wsl$/Site/work/Shop")).is_err());
    let missing = windows(&root.join("missing"));
    assert!(
        !guest
            .command(&cli, Some(&missing))?
            .output()?
            .status
            .success()
    );
    assert!(!root.join("cwd").exists());
    let interactive = guest.interactive(&cwd, &["/bin/sh".into(), "-c".into(), "pwd".into()])?;
    let shell = Command::new(&interactive[0])
        .args(&interactive[1..])
        .output()?;
    assert!(shell.status.success());
    assert_eq!(String::from_utf8(shell.stdout)?.trim(), folder);
    let mut child = guest
        .command(&cli, Some(&cwd))?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let (write, lines) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            if write.send(line).is_err() {
                break;
            }
        }
    });
    let result = (move || -> Result<()> {
        let mut input = input;
        let mut want = Want {
            message: Some(&message),
            ..Default::default()
        };
        let mut opened = false;
        let mut replied = false;
        for _ in 0..64 {
            for outgoing in bridge.next(&want) {
                if outgoing["method"] == "thread/start" {
                    ensure!(outgoing["params"]["cwd"] == folder);
                    opened = true;
                }
                writeln!(input, "{outgoing}")?;
                bridge.wrote(&outgoing, 0, &mut Heard::default());
                if outgoing["method"] == "turn/start" {
                    want.message = None;
                }
            }
            let incoming = lines.recv_timeout(Duration::from_secs(5))??;
            replied |= incoming.contains("Done: show tea");
            let mut heard = Heard::default();
            bridge.heard(
                &serde_json::from_str(&incoming)?,
                &want.settings,
                1,
                &mut heard,
            );
            if heard.events.iter().any(|e| matches!(e, Event::Ended(_))) {
                ensure!(opened && replied, "Missing folder or answer");
                return Ok(());
            }
        }
        anyhow::bail!("No completed turn")
    })();
    let _ = child.kill();
    child.wait()?;
    reader.join().unwrap();
    result?;
    assert_eq!(
        fs::read_to_string(root.join("cwd"))?,
        work.to_str().unwrap()
    );
    let attached: Value = serde_json::from_slice(&fs::read(state.join("attachments.json"))?)?;
    assert!(
        attached
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["type"] == "localImage" && item["path"] == picture.to_str().unwrap())
    );
    assert!(!attached.to_string().contains("wsl$"));
    Ok(())
}
