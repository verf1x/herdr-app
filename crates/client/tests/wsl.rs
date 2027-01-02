//! Exercise the real child process boundary without a WSL installation.
//! The program path is supplied explicitly so a real distribution cannot run.
use anyhow::Result;
use client::wsl::Machine;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn peer(dir: &Path) -> Result<PathBuf> {
    let program = dir.join("Shop Чай.exe");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/wsl_peer.rs");
    assert!(
        Command::new("rustc")
            .arg(source)
            .args(["--edition", "2024", "-o"])
            .arg(&program)
            .status()?
            .success()
    );
    Ok(program)
}

#[test]
fn wsl_refusal_repeats_the_look_once_and_then_names_the_reason() -> Result<()> {
    let dir = tempfile::Builder::new().prefix("test shop ").tempdir()?;
    let program = peer(dir.path())?;
    let look = |plan: &str| -> Result<(Result<Machine>, u64)> {
        let calls = dir.path().join("calls");
        std::fs::write(dir.path().join("plan"), plan)?;
        std::fs::write(&calls, "")?;
        let guest = Machine::probe(program.clone(), "Shop Чай", &["codex"]);
        Ok((guest, calls.metadata()?.len()))
    };
    let (guest, calls) = look("1")?;
    assert!(guest?.program("codex").is_some());
    assert_eq!(calls, 2);

    let (guest, calls) = look("2")?;
    let error = format!("{:#}", guest.err().unwrap());
    assert!(
        error.contains("Shop Чай")
            && error.contains("Tried twice: wsl.exe refused")
            && error.contains(": Element not found."),
        "{error}"
    );
    assert_eq!(calls, 2);

    // Linux started and failed: that answer is final.
    let (guest, calls) = look("failed")?;
    let error = format!("{:#}", guest.err().unwrap());
    assert!(!error.contains("refused"), "{error}");
    assert_eq!(calls, 1);
    Ok(())
}

#[test]
fn wsl_transport_keeps_distribution_paths_arguments_and_bytes() -> Result<()> {
    let dir = tempfile::Builder::new().prefix("test shop ").tempdir()?;
    let program = peer(dir.path())?;
    let guest = Machine::probe(program.clone(), "Shop Чай", &["codex"])?;
    assert_eq!(
        guest.program("codex").as_deref(),
        Some(Path::new("/usr/bin/codex"))
    );
    let mut host = Command::new("/usr/bin/codex");
    host.args(["app-server", "a & b \"Shop\" $HOME", "C:\\a b\\"])
        .env("SHOP_MODE", "tea shop")
        .env("WSLENV", "OTHER")
        .env("WSL_DISTRO_NAME", "Site")
        .env("HERDR_ACP_RULES", "private");
    assert!(
        guest
            .command(&host, Some("//wsl.localhost/Site/home/user"))
            .is_err()
    );
    let mut command = guest.command(&host, Some("D:/Shop tools/Чай"))?;
    assert_eq!(command.get_program(), program.as_os_str());
    let mut child = client::background(&mut command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(b"shop\n")?;
    let result = child.wait_with_output()?;
    assert!(result.status.success());
    assert_eq!(result.stdout, "Чай\n".as_bytes());
    Ok(())
}
