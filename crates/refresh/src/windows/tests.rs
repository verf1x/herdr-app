use super::*;
use crate::{REPOSITORY, State, Target, package};
use std::process::Stdio;
use std::time::{Duration, Instant};

fn edition(layout: &Layout, n: u8) -> Result<Build> {
    let build = Build {
        digest: format!("{n:064x}"),
        tag: format!("v1.0.{n}"),
        repo: REPOSITORY.into(),
    };
    let folder = layout.place(&build)?;
    layout::mkdir(&folder)?;
    layout::mkdir(&folder.join("bin"))?;
    fs::copy(
        std::env::current_exe()?,
        folder.join("bin/herdr-native-engine.exe"),
    )?;
    Ok(build)
}

#[test]
fn launcher_and_rollback_select_other_versions_while_the_old_program_runs() -> Result<()> {
    if let Some(path) = std::env::var_os("NATIVE_TEST_ENGINE_READY") {
        fs::write(path, b"running")?;
        std::io::stdin().read_to_end(&mut Vec::new())?;
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("Мой проект").join("Herdr Desktop");
    client::private::directory(&root)?;
    let app = Layout::create(&root)?;
    let old = edition(&app, 1)?;
    let new = edition(&app, 2)?;
    app.activate(Some(&old))?;
    let executable = app.programs()?.join("herdr-native-engine.exe");
    let ready = temp.path().join("ready");
    let mut child = client::background(&mut Command::new(&executable))
        .arg("--exact")
        .arg("windows::tests::launcher_and_rollback_select_other_versions_while_the_old_program_runs")
        .env("NATIVE_TEST_ENGINE_READY", &ready)
        .env("HERDR_NATIVE_HOME", app.data().join("engine"))
        .env("HERDR_APP_HOME", app.data().join("profile"))
        .env("HC_SESSION", format!("refresh-{}",std::process::id()))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()?;
    // The test executable stays mapped until the parent closes its pipe.
    // Always reap the child, including on an error halfway through a switch.
    let result = (|| {
        let until = Instant::now() + Duration::from_secs(8);
        while !ready.exists() {
            if Instant::now() >= until || child.try_wait()?.is_some() {
                return Err(Problem::Startup);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let profile = app.data().join("profile/draft");
        fs::write(&profile, b"keep")?;
        app.activate(Some(&new))?;
        app.points_to(Some(&new))?;
        if app.programs()?.join("herdr-native-engine.exe") == executable {
            return Err(Problem::Installation);
        }
        app.activate(Some(&old))?;
        app.points_to(Some(&old))?;
        if child.try_wait()?.is_some() || !executable.exists() || fs::read(&profile)? != b"keep" {
            return Err(Problem::Startup);
        }
        Ok(())
    })();
    drop(child.stdin.take());
    let status = child.wait()?;
    result?;
    assert!(status.success());
    app.activate(None)?;
    app.points_to(None)
}

#[test]
fn installed_commands_keep_their_owner_and_the_selector_rejects_non_digests() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("Тест с пробелами");
    let root = home.join(".local/share/herdr-desktop");
    client::private::directory(&root)?;
    let layout = Layout::create(&root)?;
    for (path, target) in links(&home) {
        client::private::directory(path.parent().unwrap())?;
        assert!(!owned(&path, &target)?);
        create_entry(&path, &target)?;
        assert!(owned(&path, &target)?);
        assert!(create_entry(&path, &target).is_err());
        fs::write(&path, "other program")?;
        assert!(owned(&path, &target).is_err());
        assert_eq!(fs::read(path)?, b"other program");
    }
    for value in ["../other", "", &"0".repeat(65), &"z".repeat(64)] {
        client::replace_private(&layout.active(), value.as_bytes())?;
        assert!(layout.selected().is_err());
        assert!(layout.recover(&State::default()).is_err());
    }
    let lock = first_lock(root.parent().unwrap())?;
    assert!(first_lock(root.parent().unwrap()).is_err());
    drop(lock);
    first_lock(root.parent().unwrap())?;
    Ok(())
}

#[test]
fn only_windows_executables_belong_in_the_package() {
    let files = package::files(1).unwrap();
    assert_eq!(files.len(), 5);
    let bundled = package::files(2).unwrap();
    assert_eq!(bundled.len(), 10);
    assert!(bundled["core/herdr-core.exe"]);
    assert!(!bundled["core/conpty/conpty.dll"]);
    assert!(bundled["core/conpty/x64/OpenConsole.exe"]);
    for name in ["herdr-desktop", "herdr-native-engine", "window"] {
        assert_eq!(files.get(&format!("bin/{name}.exe")), Some(&true));
        assert!(!files.contains_key(&format!("bin/{name}")));
    }
    assert!(
        Target::here()
            .unwrap()
            .file()
            .starts_with("herdr-desktop-windows-")
    );
}

#[test]
fn offline_windows_install_verifies_before_switching_and_never_touches_herdr() -> anyhow::Result<()>
{
    exercise_install(None)
}

#[test]
#[ignore = "requires local packages or DESKTOP_BIN and DESKTOP_CORE_DIR"]
fn two_local_packages_switch_and_restore_the_installed_windows_commands() -> anyhow::Result<()> {
    if let Some(dir) = std::env::var_os("HERDR_DESKTOP_TEST_PACKAGES") {
        let packages = PathBuf::from(dir).canonicalize()?;
        assert!(packages.starts_with(std::env::temp_dir().canonicalize()?));
        return exercise_install(Some(&packages));
    }
    let packages = crate::candidate::windows_update_fixtures()?;
    exercise_install(Some(packages.path()))
}

fn installed_version(home: &Path, tag: &str) -> anyhow::Result<()> {
    let output = Command::new("pwsh.exe")
        .args(["-NoProfile", "-NonInteractive", "-File"])
        .arg(home.join(".local/bin/herdr-desktop.ps1"))
        .arg("--version")
        .current_dir(home)
        .env("USERPROFILE", home)
        .env("HOME", home)
        .env("TEMP", home)
        .env("TMP", home)
        .env("LOCALAPPDATA", home.join("Local"))
        .env("APPDATA", home.join("Roaming"))
        .env(
            "HERDR_NATIVE_HOME",
            home.join(".local/share/herdr-desktop/data/engine"),
        )
        .env(
            "HERDR_APP_HOME",
            home.join(".local/share/herdr-desktop/data/profile"),
        )
        .env("HC_SESSION", format!("test-package-{}", std::process::id()))
        .output()?;
    assert!(
        output.status.success(),
        "installed launcher failed for {tag}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(&format!(
        "Herdr Desktop {tag} (wire {})",
        talk::wire::VERSION
    )));
    Ok(())
}

fn exercise_install(packages: Option<&Path>) -> anyhow::Result<()> {
    use crate::{Action, install, network::Network};
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::io::{Cursor, Write};
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let home = root.join("Мой проект");
    let other = home.join(".config/herdr-app");
    fs::create_dir_all(&other)?;
    fs::write(other.join("settings"), b"keep")?;
    let net = Network {
        curl: root.join("curl.exe"),
        gh: root.join("gh.exe"),
    };
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/windows_peer.rs");
    assert!(
        Command::new("rustc")
            .arg(source)
            .args(["--edition", "2024", "-o"])
            .arg(&net.gh)
            .status()?
            .success()
    );
    let peer = fs::read(&net.gh)?;
    fs::copy(&net.gh, &net.curl)?;
    let target = Target::here()?.file();
    let archive_bytes = |tag: &str| -> anyhow::Result<Vec<u8>> {
        if let Some(dir) = packages {
            return Ok(fs::read(dir.join(tag).join(&target))?);
        }
        let format = if tag == "v1.0.0" { 1 } else { 2 };
        let doc = json!({"format":format,"repo":REPOSITORY,"tag":tag,"target":target,"wire":talk::wire::VERSION});
        let mut archive = ZipWriter::new(Cursor::new(vec![]));
        for (name, exe) in package::files(format)? {
            archive.start_file(&name, SimpleFileOptions::default())?;
            if exe {
                archive.write_all(&peer)?
            } else if name == "build.json" {
                serde_json::to_writer(&mut archive, &doc)?
            } else {
                archive.write_all(b"notice")?
            }
        }
        Ok(archive.finish()?.into_inner())
    };
    let publish = |tag: &str| -> anyhow::Result<()> {
        let bytes = archive_bytes(tag)?;
        let digest = format!("sha256:{:x}", Sha256::digest(&bytes));
        fs::write(root.join("package.zip"), bytes)?;
        let metadata = json!({"tag_name":tag,"draft":false,"prerelease":false,
          "assets":[{"name":target, "digest":digest}]});
        fs::write(root.join("metadata"), serde_json::to_vec(&metadata)?)?;
        Ok(())
    };
    let install = || {
        install::install(
            &home,
            Action::Bootstrap {
                tag: None,
                now: false,
                file: None,
            },
            1,
            &|_| {},
            &net,
        )
    };
    publish("v1.0.0")?;
    fs::write(root.join("reject"), b"")?;
    assert_eq!(install().unwrap_err(), Problem::Proof);
    assert!(!home.join(".local/bin/herdr-desktop.ps1").exists());
    fs::remove_file(root.join("reject"))?;
    use anyhow::Context;
    let first = install()
        .context("first verified installation")?
        .state
        .installed
        .unwrap();
    let app = Layout::installed(&home)?;
    app.points_to(Some(&first))?;
    fs::write(app.data().join("profile/draft"), b"draft")?;
    let pinned = if packages.is_some() {
        // Keep the installed executable readable but forbid replacement until
        // both switches and all installed launcher checks have finished.
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        installed_version(&home, &first.tag)?;
        Some(
            File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(app.programs()?.join("herdr-native-engine.exe"))?,
        )
    } else {
        None
    };
    publish("v1.1.0")?;
    let second = install()
        .context("update of the installed version")?
        .state
        .installed
        .unwrap();
    app.points_to(Some(&second))?;
    assert_ne!(first, second);
    if packages.is_some() {
        installed_version(&home, &second.tag)?;
    }
    app.perform(&net, Action::Restore(first.clone()), 3, &|_| {})
        .context("rollback")?;
    app.points_to(Some(&first))?;
    if packages.is_some() {
        installed_version(&home, &first.tag)?;
    }
    drop(pinned);
    assert_eq!(fs::read(app.data().join("profile/draft"))?, b"draft");
    app.remove(&home, false, false)
        .context("remove without deleting the profile")?;
    assert!(!home.join(".local/bin/herdr-desktop.ps1").exists());
    assert_eq!(fs::read(app.data().join("profile/draft"))?, b"draft");
    assert_eq!(fs::read(other.join("settings"))?, b"keep");

    if packages.is_some() {
        return Ok(());
    }

    // Exercise the real PowerShell bootstrap with the same two offline peers.
    let installer = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install-native.ps1");
    // Both programs can occur more than once in PATH. Only the first one
    // has the offline fixtures beside it.
    let other_bin = root.join("other bin");
    fs::create_dir(&other_bin)?;
    fs::copy(&net.gh, other_bin.join("gh.exe"))?;
    fs::copy(&net.curl, other_bin.join("curl.exe"))?;
    let launcher = target.replace(".zip", "-launcher.exe");
    let bootstrap = |digest: &str, pinned: bool| -> anyhow::Result<bool> {
        let shot = json!({"tag_name":"v1.0.0","draft":false,"prerelease":false,
            "assets":[{"name":launcher,"digest":digest}]});
        fs::write(root.join("bootstrap"), serde_json::to_vec(&shot)?)?;
        let mut paths = vec![root.to_owned(), other_bin.clone()];
        paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        Ok(Command::new("pwsh.exe")
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(&installer)
            .args(if pinned {
                &["-Version", "1.0.0"][..]
            } else {
                &[][..]
            })
            .env(
                "DESKTOP_TEST_RELEASE",
                if pinned { "tags/v1.0.0" } else { "latest" },
            )
            .env("PATH", std::env::join_paths(paths)?)
            .env("NATIVE_TEST_BOOTSTRAP", root.join("called"))
            .env("TEMP", root)
            .env("TMP", root)
            .status()?
            .success())
    };
    assert!(!bootstrap(&format!("sha256:{}", "0".repeat(64)), true)?);
    assert!(!root.join("called").exists());
    let digest = format!("sha256:{:x}", Sha256::digest(&peer));
    fs::write(root.join("reject"), b"")?;
    assert!(!bootstrap(&digest, true)?);
    assert!(!root.join("called").exists());
    fs::remove_file(root.join("reject"))?;
    assert!(bootstrap(&digest, true)?);
    fs::remove_file(root.join("called"))?;
    assert!(bootstrap(&digest, false)?);
    assert_eq!(
        fs::read_to_string(root.join("called"))?,
        "install\n--version\nv1.0.0"
    );
    Ok(())
}

#[test]
#[ignore = "scripts/test-native-wsl supplies a private Alpine guest and built Windows programs"]
fn the_linux_connector_checks_the_installed_command_in_a_unicode_home() -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use std::io::Write as _;

    let name = std::env::var("HERDR_TEST_WSL")?;
    ensure!(
        cfg!(target_arch = "x86_64")
            && std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
            && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted")
            && name.strip_prefix("hn-wsl-").is_some_and(|id| id.len() == 32
                && id
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))),
        "Expected the disposable hosted Windows test"
    );
    let temp = tempfile::tempdir()?;
    let home = temp.path().join("Чай Shop");
    let root = home.join(".local/share/herdr-desktop");
    client::private::directory(&root)?;
    let app = Layout::create(&root)?;
    let build = edition(&app, 3)?;
    app.activate(Some(&build))?;
    let test = std::env::current_exe()?;
    let bin = test.ancestors().nth(2).context("Missing build directory")?;
    let programs = app.programs()?;
    for (from, to) in [
        ("herdr-desktop-launcher.exe", "herdr-desktop.exe"),
        ("herdr-native-engine.exe", "herdr-native-engine.exe"),
    ] {
        fs::copy(bin.join(from), programs.join(to))
            .with_context(|| format!("Build {from} first"))?;
    }
    for (target, command) in links(&home) {
        fs::create_dir_all(target.parent().unwrap())?;
        create_entry(&target, &command)?;
    }
    let system =
        PathBuf::from(std::env::var_os("SystemRoot").context("No SystemRoot")?).join("System32");
    let run = |program: &str| -> anyhow::Result<Command> {
        let mut cmd = Command::new(system.join(program));
        cmd.env_clear()
            .current_dir(&home)
            .env("HOME", &home)
            .env("HC_SESSION", format!("test-wsl-{}", std::process::id()))
            .env("HERDR_NATIVE_HOME", app.data().join("engine"))
            .env("HERDR_APP_HOME", app.data().join("profile"))
            .env("HERDR_NATIVE_DEFER_PROBES", "1")
            .env("WSLENV", "")
            .env("WSL_UTF8", "1");
        check_environment(&mut cmd, &home)?;
        for key in ["SystemDrive", "ComSpec", "PATHEXT"] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        Ok(cmd)
    };

    let from_linux = |selected: &str| -> anyhow::Result<()> {
        let mut guest = run("wsl.exe")?
            .args([
                "--distribution",
                &name,
                "--cd",
                "/",
                "--exec",
                "/bin/sh",
                "-eu",
                "-s",
                "--",
                &name,
            ])
            .arg(&home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        // Never consult a real Windows profile, even if interop drops
        // a variable. Probe the returned path before invoking the connector.
        let guard = r#"
[ "$WSL_DISTRO_NAME" = "$1" ] && [ -f /etc/alpine-release ] || { echo 'Wrong WSL guest' >&2; exit 1; }
echo 'Entered the disposable Linux guest' >&2
cd "$(wslpath -a -u "$2")" || { echo 'Cannot enter the disposable Windows directory' >&2; exit 1; }
export USERPROFILE="$2" TEMP="$2" TMP="$2" APPDATA="$2\Roaming" LOCALAPPDATA="$2\Local"
export HC_SESSION="test-$1" HERDR_NATIVE_DEFER_PROBES=1
export WSLENV=USERPROFILE/w:TEMP/w:TMP/w:APPDATA/w:LOCALAPPDATA/w:HC_SESSION/w:HERDR_NATIVE_DEFER_PROBES/w
PATH=/usr/bin:/bin
export PATH
ps=$(wslpath -a -u 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe')
[ -x "$ps" ] || { echo 'PowerShell unavailable on the Windows drive' >&2; exit 1; }
actual=$("$ps" -NoProfile -NonInteractive -Command '[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); [Console]::Write($env:USERPROFILE)' </dev/null) || {
    echo "PowerShell interop failed with status $?" >&2
    exit 1
}
[ "$actual" = "$USERPROFILE" ] || { echo 'Missing isolated Windows profile' >&2; exit 1; }
echo 'Confirmed the isolated Windows profile' >&2
"#;
        let script = include_str!("../../../../scripts/connect-native-wsl");
        let sent = guest.stdin.take().unwrap().write_all(
            format!("{guard}\n{script}\n")
                .replace("\r\n", "\n")
                .as_bytes(),
        );
        let reply = guest.wait_with_output()?;
        sent?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&reply.stdout),
            String::from_utf8_lossy(&reply.stderr)
        );
        if selected == name {
            ensure!(
                reply.status.success() && text.contains(&format!("WSL ({name})")),
                "Windows launcher was not found from Linux ({}): {text}",
                reply.status
            );
        } else {
            ensure!(
                !reply.status.success()
                    && text.contains(selected)
                    && text.contains(&name)
                    && text.contains("herdr-desktop.ps1 wsl"),
                "The mismatched distribution must explain the Windows choice ({}): {text}",
                reply.status
            );
        }
        Ok(())
    };
    from_linux("Windows")?;
    let launch = home.join(".local/bin/herdr-desktop.ps1");
    let select = |target: &str| -> anyhow::Result<()> {
        let status = run("WindowsPowerShell/v1.0/powershell.exe")?
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(&launch)
            .args(["wsl", target])
            .status()?;
        ensure!(
            status.success(),
            "Cannot select {target} with the installed command"
        );
        Ok(())
    };
    select(&name)?;
    from_linux(&name)?;
    select("--windows")?;
    Ok(())
}
