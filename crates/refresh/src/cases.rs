//! Only standalone private fixtures. Neither gh nor curl leaves this directory.
use super::*;
use crate::{layout::BIN, network::Network, network::tests::program};
use serde_json::json;
use std::cell::RefCell;
use std::fs;
use std::io::{Cursor, Write};
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use tempfile::TempDir;
use zip::{ZipWriter, write::SimpleFileOptions};

struct Rig {
    root: TempDir,
    app: Layout,
    net: Network,
}

impl Rig {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let path = dir.join("native");
        layout::mkdir(&path).unwrap();
        let app = Layout::create(&path).unwrap();
        let net = Network {
            curl: program(
                dir,
                "curl",
                r#"while [ "$1" != "--output" ]; do shift; done
printf '%s\n' "$3" >> fetches
case "$3" in
  https://api.github.com/*) cp releases "$2" ;;
  https://github.com/*) cp package "$2" ;;
  *) exit 2 ;;
esac"#,
            ),
            gh: program(
                dir,
                "gh",
                r#"test "$1" = attestation && test "$2" = verify && test -f "$3"
printf '%s\n' "$@" >> proofs
test ! -f untrusted"#,
            ),
        };
        Self { app, net, root }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn publish(&self, n: u32, case: &str) -> Build {
        let tag = format!("v1.{n}.0");
        let target = Target::here().unwrap().file();
        let format = match case {
            "core" | "missing-core" => 2,
            "unknown-format" => 3,
            _ => 1,
        };
        let manifest = json!({"format":format,"repo":REPOSITORY,"tag":tag,
            "target":if case=="other"{"elsewhere"}else{&target},"wire":talk::wire::VERSION});
        let mut zip = ZipWriter::new(Cursor::new(vec![]));
        let mut names = package::files(1).unwrap();
        if matches!(case, "core" | "extra-core") {
            names.insert("core/herdr-core".into(), true);
            names.insert("core/LICENSE".into(), false);
            names.insert("core/THIRD-PARTY-NOTICES".into(), false);
        }
        for (name, exe) in names {
            let opts = SimpleFileOptions::default();
            let window = name.ends_with("/window");
            if window && case == "absent" {
                continue;
            }
            if window && case == "link" {
                zip.add_symlink(&name, "../../data/profile", opts).unwrap();
                continue;
            }
            let name = if window && case == "outside" {
                "../bad"
            } else {
                &name
            };
            zip.start_file(name, opts).unwrap();
            if name == "build.json" {
                zip.write_all(&serde_json::to_vec(&manifest).unwrap())
                    .unwrap();
            } else if exe {
                writeln!(zip, "#!/bin/sh\n# {tag}").unwrap();
                if window && case == "fail" {
                    writeln!(zip, "exit 1").unwrap();
                } else if window && case == "late" {
                    writeln!(zip, "case \"$0\" in */current/*) exit 1 ;; esac").unwrap();
                } else {
                    writeln!(zip, "exit 0").unwrap();
                }
            } else {
                zip.write_all(b"shop").unwrap();
            }
        }
        let bytes = zip.finish().unwrap().into_inner();
        fs::write(self.file("package"), &bytes).unwrap();
        use sha2::Digest;
        let digest = format!("{:x}", sha2::Sha256::digest(&bytes));
        let row = json!({"tag_name":tag,"draft":false,"prerelease":false,
          "assets":[{"name":target, "digest":format!("sha256:{digest}")}]});
        fs::write(self.file("releases"), serde_json::to_vec(&row).unwrap()).unwrap();
        Build {
            repo: REPOSITORY.into(),
            tag,
            digest,
        }
    }

    fn run(&self, action: Action, at: u64) -> Result<Report> {
        self.app.perform(&self.net, action, at, &|_| {})
    }
    fn boot(&self, n: u32) -> Build {
        let build = self.publish(n, "good");
        let state = self.run(bootstrap(None), u64::from(n)).unwrap().state;
        assert_eq!(state.installed.as_ref(), Some(&build));
        self.same(&build);
        build
    }
    fn same(&self, build: &Build) {
        self.app.points_to(Some(build)).unwrap();
        let path = self.app.programs().unwrap().join("window");
        assert!(fs::read_to_string(path).unwrap().contains(&build.tag));
        assert_eq!(self.app.state().unwrap().installed.as_ref(), Some(build));
    }
}

fn bootstrap(tag: Option<&str>) -> Action {
    Action::Bootstrap {
        tag: tag.map(str::to_string),
        now: false,
        file: None,
    }
}

#[test]
fn the_same_installer_pins_a_release_without_restarting_it() {
    let rig = Rig::new();
    let first = rig.publish(1, "good");
    rig.run(bootstrap(Some("v1.1.0")), 1).unwrap();
    rig.same(&first);
    let at = rig
        .app
        .active()
        .symlink_metadata()
        .unwrap()
        .modified()
        .unwrap();
    let proofs = fs::read(rig.file("proofs")).unwrap();
    rig.run(bootstrap(None), 2).unwrap();
    assert_eq!(
        rig.app
            .active()
            .symlink_metadata()
            .unwrap()
            .modified()
            .unwrap(),
        at
    );
    assert_eq!(fs::read(rig.file("proofs")).unwrap(), proofs);
    assert!(
        fs::read_to_string(rig.file("fetches"))
            .unwrap()
            .contains("releases/tags/v1.1.0")
    );
    assert_eq!(rig.app.state().unwrap().history.len(), 1);
    assert_eq!(
        rig.run(bootstrap(Some("v1.2.0")), 3).unwrap_err(),
        Problem::NoBuild
    );
    rig.same(&first);
}

#[test]
fn a_failed_download_or_proof_never_extracts_and_a_local_copy_needs_both() {
    let rig = Rig::new();
    let first = rig.boot(1);
    let second = rig.publish(2, "good");
    let held = rig.file("local.zip");
    fs::copy(rig.file("package"), &held).unwrap();
    rig.run(Action::Check, 5).unwrap();
    fs::write(rig.file("package"), b"cut").unwrap();
    let action = || Action::Install(second.clone());
    assert_eq!(rig.run(action(), 6).unwrap_err(), Problem::Checksum);
    fs::write(rig.file("untrusted"), b"").unwrap();
    let local = || Action::Local(second.clone(), held.clone());
    assert_eq!(rig.run(local(), 7).unwrap_err(), Problem::Proof);
    assert_eq!(rig.app.versions().read_dir().unwrap().count(), 1);
    rig.same(&first);
    fs::remove_file(rig.file("untrusted")).unwrap();
    let before = fs::read(rig.file("fetches")).unwrap();
    rig.run(local(), 8).unwrap();
    assert_eq!(fs::read(rig.file("fetches")).unwrap(), before);
    rig.same(&second);
}

#[test]
fn incomplete_redirected_and_nonstarting_packages_leave_no_program_or_temp_file() {
    let rig = Rig::new();
    let first = rig.boot(1);
    for case in [
        "unknown-format",
        "extra-core",
        "missing-core",
        "link",
        "absent",
        "outside",
        "other",
        "fail",
        "late",
    ] {
        let build = rig.publish(2, case);
        rig.run(Action::Check, 8).unwrap();
        let err = rig.run(Action::Install(build), 9).unwrap_err();
        assert_eq!(
            err,
            if matches!(case, "fail" | "late") {
                Problem::Startup
            } else {
                Problem::Package
            },
            "{case}"
        );
        rig.same(&first);
        assert_eq!(rig.app.versions().read_dir().unwrap().count(), 1);
        assert!(rig.app.updates().read_dir().unwrap().all(|e| matches!(
            e.unwrap().file_name().to_str(),
            Some("state.json" | "package.zip")
        )));
        assert!(!rig.app.path().join("bad").exists());
    }
    assert_eq!(rig.app.state().unwrap().history[0].change, Change::Reverted);
}

#[test]
fn rolling_back_preserves_current_keys_sessions_and_window_geometry() {
    let rig = Rig::new();
    let files = [
        "data/profile/keys.json",
        "data/engine/window.json",
        "data/engine/journal.db",
    ];
    for n in 1..=5 {
        rig.boot(n);
        for file in files {
            if n > 1 {
                assert_eq!(fs::read(rig.app.path().join(file)).unwrap(), [n as u8 - 1]);
            }
            fs::write(rig.app.path().join(file), [n as u8]).unwrap();
        }
    }
    assert_eq!(rig.app.versions().read_dir().unwrap().count(), 4);
    let state = rig.app.state().unwrap();
    let previous = state.backups[0].clone();
    assert_eq!(
        rig.run(Action::Restore(state.backups[1].clone()), 6)
            .unwrap_err(),
        Problem::Changed
    );
    rig.run(Action::Restore(previous.clone()), 7).unwrap();
    rig.same(&previous);
    for file in files {
        assert_eq!(fs::read(rig.app.path().join(file)).unwrap(), [5]);
    }
    let old = rig.app.state().unwrap().backups[0].clone();
    fs::write(
        rig.app.place(&old).unwrap().join(BIN).join("window"),
        b"damaged",
    )
    .unwrap();
    assert_eq!(
        rig.run(Action::Restore(old), 8).unwrap_err(),
        Problem::Package
    );
    rig.same(&previous);
}

#[test]
fn the_lock_and_confirmation_both_cover_the_full_transaction() {
    let rig = Rig::new();
    let first = rig.boot(1);
    let stale = rig.publish(2, "good");
    rig.run(Action::Check, 5).unwrap();
    let third = rig.publish(3, "good");
    rig.run(Action::Check, 6).unwrap();
    assert_eq!(
        rig.run(Action::Install(stale), 7).unwrap_err(),
        Problem::Changed
    );
    rig.same(&first);
    let phases = RefCell::new(vec![]);
    let progress = |p| {
        phases.borrow_mut().push(p);
        assert_eq!(rig.run(Action::Check, 9).unwrap_err(), Problem::Locked);
    };
    rig.app
        .perform(&rig.net, Action::Install(third.clone()), 8, &progress)
        .unwrap();
    rig.same(&third);
    assert_eq!(
        *phases.borrow(),
        [Phase::Fetching, Phase::Verifying, Phase::Installing]
    );
}

#[test]
fn the_next_start_recovers_a_crash_between_the_link_and_the_state_file() {
    let rig = Rig::new();
    let first = rig.boot(1);
    let current = rig.boot(2);
    rig.app.activate(Some(&first)).unwrap();
    let marker = rig.app.updates().join("switch.json");
    fs::write(
        &marker,
        serde_json::to_vec(&json!({"old":current,"new":first})).unwrap(),
    )
    .unwrap();
    let state = rig.app.state().unwrap();
    rig.app.recover(&state).unwrap();
    rig.same(&current);
    assert!(!marker.exists());
}

#[test]
fn a_foreign_installation_or_link_is_never_replaced() {
    let rig = Rig::new();
    let other = rig.file("shop");
    layout::mkdir(&other).unwrap();
    fs::write(other.join("keep"), b"keep").unwrap();
    assert!(Layout::open(&other).is_err());
    assert!(Layout::create(&other).is_err());
    symlink(&other, rig.app.active()).unwrap();
    assert_eq!(
        rig.run(Action::Check, 1).unwrap_err(),
        Problem::Installation
    );
    assert_eq!(fs::read(other.join("keep")).unwrap(), b"keep");
    assert_eq!(rig.app.active().read_link().unwrap(), other);
}

#[test]
fn the_launcher_and_both_removal_modes_leave_herdr_and_provider_sessions_alone() {
    let rig = Rig::new();
    let home = rig.file("home");
    layout::mkdir(&home).unwrap();
    let ordinary = home.join(".config/herdr-app/settings.json");
    let agent = home.join(".claude/projects/shop/session.jsonl");
    let native = home.join(".local/share/herdr-native/identity");
    let native_command = home.join(".local/bin/herdr-native");
    for file in [&ordinary, &agent, &native, &native_command] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, b"original").unwrap();
    }
    let install = || install::install(&home, bootstrap(None), 10, &|_| {}, &rig.net);
    let launcher = home.join(".local/bin/herdr-desktop");
    rig.publish(1, "good");
    install().unwrap();
    let installed = Layout::installed(&home).unwrap();
    assert!(launcher.is_file());
    assert!(installed.data().join("state/agent/bin/kit").is_file());
    #[cfg(target_os = "macos")]
    assert!(home.join("Applications/Herdr Desktop.app").is_dir());
    let window = installed.window().unwrap();
    let env = |name: &str| {
        window
            .get_envs()
            .find(|(k, _)| *k == name)
            .and_then(|(_, v)| v)
            .unwrap()
    };
    assert_eq!(
        env("HERDR_APP_HOME"),
        installed.data().join("profile").as_os_str()
    );
    assert_eq!(
        env("HERDR_NATIVE_HOME"),
        installed.data().join("engine").as_os_str()
    );
    let session = env("HC_SESSION");
    assert_eq!(session, env("HERDR_CORE_SESSION"));
    assert!(session.to_str().unwrap().starts_with("desk-") && session.len() == 13);
    let private = installed.data().join("engine/journal.db");
    fs::write(&private, b"same chat").unwrap();
    rig.publish(2, "good");
    install().unwrap();
    assert_eq!(fs::read(&private).unwrap(), b"same chat");
    installed.remove(&home, false, false).unwrap();
    assert!(!launcher.is_symlink() && !installed.active().is_symlink());
    assert_eq!(installed.versions().read_dir().unwrap().count(), 0);
    assert_eq!(fs::read(&private).unwrap(), b"same chat");
    install().unwrap();
    assert_eq!(fs::read(&private).unwrap(), b"same chat");
    installed.remove(&home, true, false).unwrap();
    assert!(!installed.path().exists() && !launcher.is_symlink());
    for file in [ordinary, agent, native, native_command] {
        assert_eq!(fs::read(file).unwrap(), b"original");
    }
}

#[test]
fn a_rejected_first_install_leaves_no_launcher_package_or_staging_folder() {
    let rig = Rig::new();
    let home = rig.file("empty");
    layout::mkdir(&home).unwrap();
    let install = || install::install(&home, bootstrap(None), 10, &|_| {}, &rig.net);
    let launcher = home.join(".local/bin/herdr-desktop");
    rig.publish(1, "fail");
    assert_eq!(install().unwrap_err(), Problem::Startup);
    assert!(!launcher.is_symlink());
    assert_eq!(home.join(".local/share").read_dir().unwrap().count(), 0);
    fs::write(&launcher, b"another program").unwrap();
    rig.publish(1, "good");
    assert_eq!(install().unwrap_err(), Problem::Installation);
    assert_eq!(fs::read(&launcher).unwrap(), b"another program");
    assert_eq!(home.join(".local/share").read_dir().unwrap().count(), 0);
}

#[test]
fn a_scheduled_install_is_bound_to_the_confirmed_digest_and_reports_its_result() {
    let rig = Rig::new();
    let first = rig.boot(1);
    let next = rig.publish(2, "good");
    let found = rig.run(Action::Tick, 2).unwrap();
    assert_eq!(found.notice, Some(Notice::Available(next.clone())));
    assert!(found.state.cached.is_none());
    rig.run(Action::Queue(next.clone()), 3).unwrap();
    let other = rig.publish(3, "good");
    let changed = rig.run(Action::Tick, 86_400).unwrap();
    assert_eq!(changed.notice, Some(Notice::Failed(next, Problem::Changed)));
    rig.same(&first);
    rig.run(Action::Queue(other.clone()), 86_401).unwrap();
    rig.run(Action::Cancel(other.clone()), 86_402).unwrap();
    rig.run(Action::Tick, 86_403).unwrap();
    rig.same(&first);
    rig.run(Action::Queue(other.clone()), 86_404).unwrap();
    let applied = rig.run(Action::Tick, 86_405).unwrap();
    assert_eq!(applied.notice, Some(Notice::Installed(other.clone())));
    rig.same(&other);
    let bad = rig.publish(4, "fail");
    rig.run(Action::Check, 90_000).unwrap();
    rig.run(Action::Queue(bad.clone()), 90_001).unwrap();
    let failed = rig.run(Action::Tick, 90_002).unwrap();
    assert_eq!(failed.notice, Some(Notice::Failed(bad, Problem::Startup)));
    assert!(failed.state.pending.is_none());
    rig.same(&other);
}

#[test]
fn a_silent_offline_tick_manual_retry_and_prefetch_need_no_refetch() {
    let rig = Rig::new();
    rig.boot(1);
    let next = rig.publish(2, "good");
    let prefs = Settings {
        notify: false,
        prefetch: true,
        ..Default::default()
    };
    rig.run(Action::Preferences(prefs), 1).unwrap();
    let body = fs::read(rig.file("releases")).unwrap();
    fs::remove_file(rig.file("releases")).unwrap();
    let background = rig.run(Action::Tick, 2).unwrap();
    assert!(background.notice.is_none() && background.state.checked.is_none());
    assert_eq!(rig.run(Action::Check, 3).unwrap_err(), Problem::Download);
    fs::write(rig.file("releases"), body).unwrap();
    let prefetch = rig.run(Action::Tick, 4).unwrap();
    assert!(prefetch.notice.is_none());
    assert_eq!(prefetch.state.cached.as_ref(), Some(&next));
    let calls = fs::read(rig.file("fetches")).unwrap();
    rig.run(Action::Tick, 5).unwrap();
    rig.run(Action::Fetch(next.clone()), 6).unwrap();
    rig.run(Action::Install(next.clone()), 7).unwrap();
    assert_eq!(calls, fs::read(rig.file("fetches")).unwrap());
    rig.same(&next);
}

#[test]
fn clearing_one_download_requires_the_same_unqueued_file_and_preserves_rollback() {
    let rig = Rig::new();
    let backup = rig.boot(1);
    let installed = rig.boot(2);
    let next = rig.publish(3, "good");
    rig.run(Action::Check, 3).unwrap();
    rig.run(Action::Fetch(next.clone()), 4).unwrap();
    let path = rig.app.updates().join("package.zip");
    let files = fs::read(rig.file("fetches")).unwrap();
    let first = rig.app.download().unwrap().unwrap();
    assert_eq!(first.bytes, path.metadata().unwrap().len());
    rig.run(Action::Queue(next.clone()), 5).unwrap();
    let queued = rig.app.download().unwrap().unwrap();
    assert!(queued.queued);
    for package in [first.clone(), queued] {
        assert_eq!(
            rig.run(Action::Discard(package), 6).unwrap_err(),
            Problem::Changed
        );
    }
    let mut before = rig.run(Action::Cancel(next), 7).unwrap().state;
    let old = path.with_file_name("previous");
    fs::rename(&path, &old).unwrap();
    symlink(&old, &path).unwrap();
    assert!(rig.run(Action::Discard(first.clone()), 8).is_err());
    assert!(path.is_symlink() && old.is_file());
    fs::remove_file(&path).unwrap();
    fs::copy(&old, &path).unwrap();
    assert_eq!(
        rig.run(Action::Discard(first), 9).unwrap_err(),
        Problem::Changed
    );
    let current = rig.app.download().unwrap().unwrap();
    let guard = rig.app.lock().unwrap();
    assert_eq!(
        rig.run(Action::Discard(current.clone()), 10).unwrap_err(),
        Problem::Locked
    );
    drop(guard);
    before.cached = None;
    let report = rig.run(Action::Discard(current), 11).unwrap();
    assert_eq!(report.state, before);
    assert_eq!(rig.app.state().unwrap(), before);
    assert!(rig.app.download().unwrap().is_none());
    assert!(!path.exists() && old.is_file());
    assert!(rig.app.place(&backup).unwrap().is_dir());
    assert_eq!(files, fs::read(rig.file("fetches")).unwrap());
    rig.same(&installed);
}

#[test]
fn the_socket_can_go_away_a_moment_before_the_engine_lock() {
    let rig = Rig::new();
    let lock = rig.app.engine_home().unwrap().open_lock().unwrap();
    lock.try_lock().unwrap();
    let finishing = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(60));
        drop(lock);
    });
    assert!(service::report(&rig.app).unwrap().is_none());
    finishing.join().unwrap();
}

#[test]
fn the_launcher_does_not_follow_redirected_installation_directories() {
    let rig = Rig::new();
    let home = rig.file("home");
    let other = rig.file("other");
    layout::mkdir(&home).unwrap();
    layout::mkdir(&other).unwrap();
    let local = home.join(".local");
    symlink(&other, &local).unwrap();
    let install = || install::install(&home, bootstrap(None), 10, &|_| {}, &rig.net);
    rig.publish(1, "good");
    assert_eq!(install().unwrap_err(), Problem::Installation);
    assert_eq!(other.read_dir().unwrap().count(), 0);
    fs::remove_file(local).unwrap();
    install().unwrap();
    assert!(!home.join(".config/herdr-app").exists());
    let app = Layout::installed(&home).unwrap();
    let agent = app.data().join("state/agent");
    fs::rename(&agent, other.join("agent")).unwrap();
    symlink(other.join("agent"), &agent).unwrap();
    assert_eq!(install().unwrap_err(), Problem::Installation);
    assert_eq!(
        app.remove(&home, true, false).unwrap_err(),
        Problem::Installation
    );
    assert!(other.join("agent/bin/kit").is_file());
    assert!(app.active().is_symlink());
}

#[test]
fn another_program_can_replace_a_launcher_during_an_unsuccessful_installation() {
    let rig = Rig::new();
    let home = rig.file("home");
    layout::mkdir(&home).unwrap();
    rig.publish(1, "fail");
    let path = home.join(".local/bin/herdr-desktop");
    let progress = |phase| {
        if phase == Phase::Checking {
            fs::remove_file(&path).unwrap();
            fs::write(&path, "other program").unwrap();
        }
    };
    let failed = install::install(&home, bootstrap(None), 10, &progress, &rig.net);
    assert_eq!(failed.unwrap_err(), Problem::Startup);
    assert_eq!(fs::read_to_string(path).unwrap(), "other program");
}

#[test]
fn a_second_first_install_cannot_take_over_the_first_launchers() {
    let rig = Rig::new();
    let home = rig.file("home");
    layout::mkdir(&home).unwrap();
    rig.publish(1, "good");
    let progress = |phase| {
        if phase == Phase::Checking {
            let other = install::install(&home, bootstrap(None), 10, &|_| {}, &rig.net);
            assert_eq!(other.unwrap_err(), Problem::Locked);
        }
    };
    install::install(&home, bootstrap(None), 10, &progress, &rig.net).unwrap();
    assert!(home.join(".local/bin/herdr-desktop").is_file());
    assert!(Layout::installed(&home).unwrap().active().is_symlink());
}

#[test]
fn standalone_identity_is_rejected() {
    let rig = Rig::new();
    fs::write(
        rig.app.path().join("identity"),
        b"dev.herdr-native.desk\n1\n",
    )
    .unwrap();
    assert!(Layout::open(rig.app.path()).is_err());
}

#[test]
fn standalone_build_is_rejected() {
    let build = Build {
        repo: "KirillSachkov/herdr-native".into(),
        tag: "v1.2.3".into(),
        digest: "a".repeat(64),
    };
    assert!(build.validate().is_err());
}

#[test]
fn desktop_can_install_a_bundled_core_then_restore_the_previous_format() {
    let rig = Rig::new();
    let first = rig.boot(1);
    let next = rig.publish(2, "core");
    rig.run(bootstrap(None), 2).unwrap();
    rig.same(&next);
    let bundled = rig.app.place(&next).unwrap().join("core/herdr-core");
    assert!(bundled.is_file());
    let alias = bundled.with_file_name("hc");
    assert!(alias.is_file());
    fs::remove_file(&alias).unwrap(); // Simulate an existing format-2 installation.
    let window = rig.app.window().unwrap();
    assert_eq!(window.get_args().count(), 0);
    assert!(alias.is_file());
    let path = window
        .get_envs()
        .find(|(key, _)| *key == "PATH")
        .unwrap()
        .1
        .unwrap();
    assert_eq!(
        std::env::split_paths(path).next().unwrap(),
        rig.app.selected().unwrap().join("core")
    );
    let dirs = window
        .get_envs()
        .find(|(key, _)| *key == "HERDR_CORE_DIRS")
        .unwrap()
        .1
        .unwrap();
    assert_eq!(
        std::env::split_paths(dirs).collect::<Vec<_>>(),
        [rig.app.selected().unwrap().join("core")]
    );
    rig.run(Action::Restore(first.clone()), 3).unwrap();
    rig.same(&first);
    assert!(!rig.app.selected().unwrap().join("core").exists());
    fs::write(bundled, "modified").unwrap();
    assert_eq!(
        rig.run(Action::Restore(next), 4).unwrap_err(),
        Problem::Package
    );
    rig.same(&first);
}

#[test]
fn disabling_checks_stops_requests_even_with_prefetch_and_a_manual_offer() {
    let rig = Rig::new();
    rig.boot(1);
    let next = rig.publish(2, "good");
    let stable: serde_json::Value =
        serde_json::from_slice(&fs::read(rig.file("releases")).unwrap()).unwrap();
    let mut preview = stable.clone();
    preview["tag_name"] = json!("v1.3.0");
    preview["prerelease"] = json!(true);
    fs::write(rig.file("releases"), json!([preview, stable]).to_string()).unwrap();

    let log = rig.file("fetches");
    fs::write(&log, "").unwrap();
    let endpoint = "https://api.github.com/repos/verf1x/herdr-app/releases/latest\n";
    let automatic = rig.run(Action::Tick, 86_400).unwrap();
    assert_eq!(automatic.state.offer(), Some(&next));
    assert_eq!(fs::read_to_string(&log).unwrap(), endpoint);

    let off = Settings {
        channel: Channel::Off,
        prefetch: true,
        ..Default::default()
    };
    rig.run(Action::Preferences(off), 86_401).unwrap();
    rig.run(Action::Tick, 172_800).unwrap();
    assert_eq!(fs::read_to_string(&log).unwrap(), endpoint);
    let manual = rig.run(Action::Check, 172_801).unwrap();
    assert_eq!(manual.state.offer(), Some(&next));
    rig.run(Action::Tick, 259_200).unwrap();
    assert_eq!(fs::read_to_string(&log).unwrap(), endpoint.repeat(2));
}
