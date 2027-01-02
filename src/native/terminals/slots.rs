//! Capacity belongs to the whole side panel, including parked folders.
use super::*;
use serde_json::Value;
use std::collections::HashSet;

const LIMIT: usize = 12;

fn full() -> anyhow::Error {
    anyhow::anyhow!("{}", tr::TERMINALS_BUSY.get())
}

struct Processes {
    parents: HashSet<u64>,
    present: Option<HashSet<u64>>,
}

// A shell at the front can still be waiting for background jobs. Only pay
// for the process table when reclaiming slots. Missing data is never idle.
#[cfg(unix)]
fn processes() -> Option<Processes> {
    let output = std::process::Command::new("/bin/ps")
        .args(["-A", "-o", "ppid="])
        .output()
        .ok()?;
    if !output.status.success() || output.stdout.is_empty() {
        return None;
    }
    let parents = std::str::from_utf8(&output.stdout)
        .ok()?
        .split_whitespace()
        .map(|s| s.parse().ok())
        .collect::<Option<_>>()?;
    Some(Processes {
        parents,
        present: None,
    })
}

#[cfg(any(windows, test))]
fn windows_processes(
    wsl: bool,
    snapshot: impl FnOnce() -> Option<Vec<(u32, u32)>>,
) -> Option<Processes> {
    // Guest PIDs can coincide with unrelated processes on the Windows host.
    if wsl {
        return None;
    }
    let mut parents = HashSet::new();
    let mut present = HashSet::new();
    for (pid, parent) in snapshot()? {
        parents.insert(u64::from(parent));
        if !present.insert(u64::from(pid)) {
            return None;
        }
    }
    if !present.contains(&u64::from(std::process::id())) {
        return None;
    }
    Some(Processes {
        parents,
        present: Some(present),
    })
}

#[cfg(windows)]
fn processes() -> Option<Processes> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{ERROR_NO_MORE_FILES, GetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    windows_processes(crate::wsl::active().is_some(), || {
        // SAFETY: take ownership of one valid snapshot handle and supply
        // a sized entry on every call. Never inspect a failed read.
        unsafe {
            let handle = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                return None;
            }
            let table = OwnedHandle::from_raw_handle(handle);
            let size = size_of::<PROCESSENTRY32W>() as u32;
            let mut entry = PROCESSENTRY32W {
                dwSize: size,
                ..Default::default()
            };
            if Process32FirstW(table.as_raw_handle(), &mut entry) == 0 {
                return None;
            }
            let mut rows = Vec::new();
            loop {
                if entry.dwSize < size {
                    return None;
                }
                rows.push((entry.th32ProcessID, entry.th32ParentProcessID));
                entry.dwSize = size;
                if Process32NextW(table.as_raw_handle(), &mut entry) == 0 {
                    return (GetLastError() == ERROR_NO_MORE_FILES).then_some(rows);
                }
            }
        }
    })
}

fn idle(row: &Value, table: &Processes) -> Option<u64> {
    let pid = row["pid"].as_u64()?;
    let fg = &row["foreground"];
    (pid > 1
        && fg["pid"].as_u64() == Some(pid)
        && !fg["name"].as_str()?.trim_start_matches('-').is_empty()
        && live::status(row).program.is_none()
        && !table.parents.contains(&pid)
        && table.present.as_ref().is_none_or(|ids| ids.contains(&pid))
        && row["state"] == "live"
        && row["labels"]["native"] == "terminal")
        .then_some(pid)
}

fn candidate<'a>(
    list: &Value,
    sessions: &'a [Session],
    visible: Option<&str>,
    table: &Processes,
) -> Option<(&'a Session, u64)> {
    let rows = list["terminals"].as_array()?;
    sessions
        .iter()
        .filter(|s| Some(s.address.as_str()) != visible)
        .find_map(|s| {
            let row = rows.iter().find(|r| r["address"] == s.address)?;
            Some((s, idle(row, table)?))
        })
}

/// Only addresses attached to this window at the time of the confirmation
/// are candidates. Core exit notifications handle removal from the pane list.
pub(super) fn retire(
    core: &Core,
    folder: &str,
    addresses: &HashSet<String>,
    still_hidden: impl Fn() -> bool,
) {
    let Ok(list) = core.call("terminal.list", json!({})) else {
        return;
    };
    let Some(children) = processes() else { return };
    for session in existing(&list) {
        if session.project != folder || !addresses.contains(&session.address) {
            continue;
        }
        let Some((_, pid)) = candidate(&list, std::slice::from_ref(&session), None, &children)
        else {
            continue;
        };
        if !still_hidden() {
            return;
        }
        let _ = close_idle(core, &session, pid, &still_hidden);
    }
}

fn close_idle(
    core: &Core,
    session: &Session,
    pid: u64,
    still_hidden: impl Fn() -> bool,
) -> anyhow::Result<()> {
    let params = json!({"terminal":session.address});
    let now = core.call("terminal.get", params.clone())?;
    if now["address"] != session.address
        || now["labels"]["native_project"] != session.project
        || idle(&now, &processes().ok_or_else(full)?) != Some(pid)
        || !still_hidden()
    {
        return Err(full());
    }
    core.call("terminal.kill", params)?;
    Ok(())
}

pub(super) fn make_room(
    core: &Core,
    list: &Value,
    sessions: &mut Vec<Session>,
    visible: Option<&str>,
) -> anyhow::Result<()> {
    if sessions.len() < LIMIT {
        return Ok(());
    }
    // Never close several shells on a single click after a downgrade.
    anyhow::ensure!(sessions.len() == LIMIT, "{}", full());
    let (session, pid) =
        candidate(list, sessions, visible, &processes().ok_or_else(full)?).ok_or_else(full)?;
    let address = session.address.clone();
    close_idle(core, session, pid, || true)?;
    sessions.retain(|s| s.address != address);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shells() -> Value {
        let rows: Vec<_> = (1..=12)
            .rev()
            .map(|n| {
                json!({
                    "address":format!("t{n}"),"pid":100+n,"created_ms":n,"state":"live",
                    "labels":{"native":"terminal","native_project":if n%2==0{"/shop"}else{"/site"}},
                    "foreground":{"pid":100+n,"name":"-zsh"}
                })
            })
            .collect();
        json!({"terminals":rows})
    }

    #[test]
    fn oldest_hidden_shell_without_work_across_folders() {
        let mut list = shells();
        let rows = list["terminals"].as_array_mut().unwrap();
        rows[10]["foreground"]["name"] = json!("cargo");
        rows[9]["foreground"] = Value::Null;
        rows[8]["foreground"]["pid"] = json!(999);
        rows[7]["pid"] = Value::Null;
        let sessions = existing(&list);
        let table = Processes {
            parents: HashSet::from([106]),
            present: None,
        };
        let (quiet, _) = candidate(&list, &sessions, Some("t1"), &table).unwrap();
        assert_eq!(quiet.address, "t7");
    }

    #[test]
    fn windows_reclaims_only_known_childless_shells_and_never_uses_host_pids_for_wsl() {
        let here = std::process::id();
        let shell = here + 1;
        let child = here + 2;
        let row = json!({"pid":shell,"foreground":{"pid":shell,"name":"powershell.exe"},
                         "state":"live","labels":{"native":"terminal"}});
        assert!(windows_processes(true, || unreachable!()).is_none());
        assert!(windows_processes(false, || None).is_none());
        assert!(windows_processes(false, || Some(vec![(shell, 0)])).is_none());
        assert!(windows_processes(false, || Some(vec![(here, 0), (here, 0)])).is_none());
        let live = |rows| windows_processes(false, || Some(rows)).unwrap();
        assert_eq!(idle(&row, &live(vec![(here, 0)])), None);
        assert_eq!(
            idle(&row, &live(vec![(here, 0), (shell, 0), (child, shell)])),
            None
        );
        assert_eq!(
            idle(&row, &live(vec![(here, 0), (shell, 0)])),
            Some(u64::from(shell))
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_real_windows_snapshot_sees_a_running_child() {
        use std::{io::Read, process::Stdio};
        const CHILD: &str = "HERDR_TEST_TERMINAL_SNAPSHOT_CHILD";
        if std::env::var_os(CHILD).is_some() {
            // Stay alive until the parent drops the writer.
            assert_eq!(std::io::stdin().read(&mut [0]).unwrap(), 0);
            return;
        }
        let mut child = crate::spawn::command(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "native::terminals::slots::tests::a_real_windows_snapshot_sees_a_running_child",
            ])
            .env(CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let table = processes();
        let id = u64::from(child.id());
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        let table = table.expect("a complete native Windows snapshot");
        assert!(table.present.unwrap().contains(&id));
        assert!(table.parents.contains(&u64::from(std::process::id())));
    }

    #[test]
    fn no_kill_when_every_slot_is_busy_or_the_shell_changed() {
        let mut list = shells();
        for row in list["terminals"].as_array_mut().unwrap() {
            row["foreground"]["name"] = json!("vim");
        }
        let mut sessions = existing(&list);
        let core = crate::hc::with_test_rpc(|q| {
            assert_eq!(q["method"], "terminal.get");
            let mut now = shells()["terminals"][11].take();
            now["foreground"]["name"] = json!("sleep");
            Some(Ok(now))
        });
        assert!(make_room(&core, &list, &mut sessions, None).is_err());
        assert_eq!(sessions.len(), LIMIT);
        assert!(make_room(&core, &shells(), &mut sessions, None).is_err());
        sessions.pop();
        make_room(&core, &list, &mut sessions, None).unwrap();
    }

    /// Only scripts/test-native-terminal starts this in a fresh Core.
    #[test]
    #[ignore]
    #[cfg(unix)]
    fn capacity_in_a_private_core() {
        let home = std::env::home_dir().unwrap().canonicalize().unwrap();
        assert!(home.starts_with("/private/tmp") || home.starts_with("/tmp"));
        assert!(std::env::var("HC_SESSION").unwrap().starts_with("test-"));
        let core = Core::connect().unwrap();
        let list = || core.call("terminal.list", json!({})).unwrap();
        assert!(existing(&list()).is_empty());
        let mut own = vec![];
        for n in 0..LIMIT {
            let cmd = match n {
                0 => vec!["/bin/sleep".into(), "60".into()],
                2 => vec!["/bin/sh".into(), "-c".into(), "sleep 60 & wait".into()],
                _ => vec!["/bin/sh".into(), "-i".into()],
            };
            let address = core
                .run(
                    cmd,
                    Some(home.to_string_lossy().into_owned()),
                    json!({"native":"terminal","native_project":home,"native_lease":format!("shop-{n}")}),
                    None,
                    None,
                    json!({}),
                )
                .unwrap();
            own.push(address);
        }
        let mut current = list();
        for _ in 0..100 {
            if current["terminals"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["foreground"]["pid"].is_number())
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
            current = list();
        }
        let mut sessions = existing(&current);
        assert_eq!(sessions.len(), LIMIT);
        assert!(sessions.iter().all(|s| own.contains(&s.address)));
        let protected = Some(own[1].as_str());
        let (oldest, _) =
            candidate(&current, &sessions, protected, &processes().unwrap()).expect("idle shells");
        assert_eq!(oldest.address, own[3]);
        make_room(&core, &current, &mut sessions, protected).unwrap();
        let remaining = existing(&list());
        assert_eq!(remaining.len(), LIMIT - 1);
        assert!(remaining.iter().all(|s| s.address != own[3]));
        let hidden = remaining
            .iter()
            .filter(|s| Some(s.address.as_str()) != protected)
            .map(|s| s.address.clone())
            .collect::<HashSet<_>>();
        retire(&core, &home.to_string_lossy(), &hidden, || false);
        assert_eq!(existing(&list()).len(), LIMIT - 1);
        retire(&core, &home.to_string_lossy(), &hidden, || true);
        let remaining = existing(&list());
        assert_eq!(
            remaining.iter().map(|s| &s.address).collect::<HashSet<_>>(),
            own[..3].iter().collect()
        );
        assert!(super::super::return_chat(&core, "expired").is_err());
        assert_eq!(existing(&list()).len(), 3);
        super::super::return_chat(&core, "shop-0").unwrap();
        let remaining = existing(&list());
        assert_eq!(
            remaining.iter().map(|s| &s.address).collect::<HashSet<_>>(),
            own[1..3].iter().collect()
        );
        for s in remaining {
            assert!(own.contains(&s.address));
            core.call("terminal.kill", json!({"terminal":s.address}))
                .unwrap();
        }
    }

    #[gpui::test]
    #[ignore = "scripts/test-native-terminal provides a private Core"]
    fn plus_reclaims_one_hidden_shell_and_explains_a_full_panel(cx: &mut gpui::TestAppContext) {
        use gpui::{MouseButton, VisualTestContext};
        use std::{fs, time::Duration};
        let home = std::env::home_dir().unwrap().canonicalize().unwrap();
        assert!(home.starts_with("/private/tmp") || home.starts_with("/tmp"));
        assert!(std::env::var("HC_SESSION").unwrap().starts_with("test-"));
        assert_eq!(std::env::var("SHELL").unwrap(), "/bin/sh");
        cx.executor().allow_parking();
        let core = Core::connect().unwrap();
        let list = || core.call("terminal.list", json!({})).unwrap();
        assert!(existing(&list()).is_empty());
        let work = home.join("checkout");
        let parked = home.join("parked");
        fs::create_dir(&work).unwrap();
        fs::create_dir(&parked).unwrap();
        let mut own = vec![];
        for n in 0..LIMIT {
            let command = if n == 1 {
                vec!["/bin/sh".into(), "-i".into()]
            } else {
                vec!["/bin/sleep".into(), "60".into()]
            };
            own.push(
                core.run(
                    command,
                    Some(parked.to_string_lossy().into_owned()),
                    json!({"native":"terminal","native_project":parked}),
                    None,
                    None,
                    json!({}),
                )
                .unwrap(),
            );
        }
        let step = Duration::from_millis(25);
        for _ in 0..120 {
            if list()["terminals"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["address"] == own[1] && r["foreground"]["pid"] == r["pid"])
            {
                break;
            }
            std::thread::sleep(step);
        }
        cx.update(|cx| {
            gpui_base::init(cx);
            if std::env::var_os("NATIVE_DARK").is_some() {
                Look::dark()
            } else {
                Look::light()
            }
            .install(cx);
        });
        let window = cx.add_window(|_, _| Terminals {
            project: work.to_string_lossy().into_owned(),
            ..Default::default()
        });
        let panel = window.root(cx).unwrap();
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        let wait = |cx: &mut VisualTestContext| {
            std::thread::sleep(step);
            cx.executor().advance_clock(step);
            cx.run_until_parked();
        };
        let add = |cx: &mut VisualTestContext| {
            let at = cx.debug_bounds("new-terminal").unwrap().center();
            cx.simulate_mouse_down(at, MouseButton::Left, Default::default());
            cx.simulate_mouse_up(at, MouseButton::Left, Default::default());
            for _ in 0..120 {
                wait(cx);
                if !panel.read_with(cx, |p, _| p.starting) {
                    return;
                }
            }
            panic!("terminal start took too long");
        };
        cx.run_until_parked();
        add(cx);
        let visible = panel.read_with(cx, |p, cx| {
            assert!(p.error.is_none(), "{:?}", p.error);
            assert_eq!(p.panes.len(), 1);
            p.panes[0].view.read(cx).address.clone()
        });
        let remaining = || {
            existing(&list())
                .into_iter()
                .map(|s| s.address)
                .collect::<HashSet<_>>()
        };
        let mut expected = own.into_iter().collect::<Vec<_>>();
        expected[1] = visible;
        let expected = expected.into_iter().collect::<HashSet<_>>();
        assert_eq!(remaining(), expected);
        // Even when the foreground is the only quiet shell it is protected.
        add(cx);
        assert!(cx.debug_bounds("terminal-error").is_some());
        assert_eq!(remaining(), expected);
        cx.simulate_input("sleep 60");
        cx.simulate_keystrokes("enter");
        for _ in 0..120 {
            wait(cx);
            if cx.debug_bounds("terminal-running-0-true").is_some() {
                break;
            }
        }
        assert!(cx.debug_bounds("terminal-running-0-true").is_some());
        add(cx);
        assert_eq!(
            panel.read_with(cx, |p, _| p.error.clone()),
            Some(full().to_string())
        );
        assert!(cx.debug_bounds("terminal-error").is_some());
        assert_eq!(remaining(), expected);
        for id in expected {
            core.call("terminal.kill", json!({"terminal":id})).unwrap();
        }
    }
}
