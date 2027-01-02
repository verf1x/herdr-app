use super::*;
use std::fs;
use std::path::PathBuf;
use std::process::{self, Command};
use std::thread;
use std::time::{Duration, Instant};

const ROLE: &str = "HERDR_TEST_JOB_ROLE";
const DIR: &str = "HERDR_TEST_JOB_DIR";

fn program() -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([
        "--exact",
        "job::commands::tests::two_jobs_cannot_observe_or_stop_each_others_children",
    ]);
    command
}

fn start() -> (Child, Monitor, u32) {
    let folder = tempfile::tempdir().unwrap();
    let agent = crate::job::spawn(program().env(ROLE, "agent").env(DIR, folder.path())).unwrap();
    // In this fixture we are the host. Never discover other processes.
    let host =
        owned(unsafe { OpenProcess(PROCESS_DUP_HANDLE | PROCESS_SYNCHRONIZE, 0, process::id()) })
            .unwrap();
    let monitor = agent.started().bind(host).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(pid) = fs::read_to_string(folder.path().join("child"))
            .ok()
            .and_then(|s| s.parse().ok())
        {
            return (agent, monitor, pid);
        }
        assert!(Instant::now() < deadline, "missing helper");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn two_jobs_cannot_observe_or_stop_each_others_children() {
    match std::env::var(ROLE).as_deref() {
        Ok("agent") => {
            assert!(
                crate::background(program().env(ROLE, "child"))
                    .status()
                    .unwrap()
                    .success()
            );
            return;
        }
        Ok("child") => {
            let path = PathBuf::from(std::env::var_os(DIR).unwrap()).join("child");
            fs::write(path, process::id().to_string()).unwrap();
            thread::sleep(Duration::from_secs(30));
            return;
        }
        _ => {}
    }
    let (a, first, pid) = start();
    let (b, second, other) = start();
    let only = |monitor: &Monitor| {
        let mut commands = monitor.commands().unwrap();
        assert_eq!(
            commands.len(),
            1,
            "unexpected commands in a test job: {:?}",
            commands.iter().map(Observed::name).collect::<Vec<_>>()
        );
        commands.pop().unwrap()
    };
    let pinned = only(&first);
    assert_eq!(pinned.pid(&first), Some(pid));
    assert_ne!(a.id(), pid);
    assert_eq!(pinned.pid(&second), None);
    assert!(pinned.same(&only(&first)));
    assert!(!pinned.same(&only(&second)));
    assert!(!only(&first).stop_confirmed(&second, 0));
    assert!(!only(&first).stop_confirmed(&first, u64::MAX));
    let mut stale = only(&first);
    stale.start ^= 1;
    assert!(!stale.stop_confirmed(&first, 0));
    assert!(crate::job::alive(pid) && crate::job::alive(other));

    // The pinned process and monitor must not keep the job alive.
    drop(a);
    let deadline = Instant::now() + Duration::from_secs(5);
    while crate::job::alive(pid) {
        assert!(Instant::now() < deadline, "observer kept the job alive");
        thread::sleep(Duration::from_millis(10));
    }
    assert!(first.commands().is_none());
    assert!(!pinned.stop_confirmed(&first, 0));
    assert_eq!(only(&second).pid(&second), Some(other));
    assert!(crate::job::alive(other) && crate::job::alive(b.id()));
}
