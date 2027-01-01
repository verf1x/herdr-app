//! A release-only comparison with herdr-kit's tests/load.ts. Measure the
//! engine and all its hosts together. The simulated agents and the clients
//! run in separate processes from those measured.
use super::*;
use crate::changes::git;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use talk::wire::{Call, Request, VERSION};

const AGENTS: usize = 12;

/// Before an engine restart each host is a direct child. Do not count
/// agents, editor processes or other developers' instances of the engine.
fn processes(engine: i32) -> Vec<i32> {
    let output = std::process::Command::new("ps")
        .args(["-ax", "-o", "pid=,ppid=,comm="])
        .output()
        .unwrap();
    assert!(output.status.success());
    let lines = String::from_utf8_lossy(&output.stdout);
    let mut pids = vec![engine];
    for line in lines.lines() {
        let mut fields = line.split_whitespace();
        let pid = fields.next().unwrap();
        let parent = fields.next().unwrap().parse::<i32>().unwrap();
        if parent == engine && line.contains("herdr-native") {
            pids.push(pid.parse().unwrap());
        }
    }
    pids
}

#[cfg(target_os = "macos")]
fn cpu(pids: &[i32]) -> f64 {
    let list = pids
        .iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let out = std::process::Command::new("ps")
        .args(["-o", "time=", "-p", &list])
        .output()
        .unwrap();
    assert!(out.status.success());
    let times = String::from_utf8_lossy(&out.stdout);
    assert_eq!(times.lines().count(), pids.len());
    times
        .lines()
        .map(|line| {
            line.trim()
                .split(':')
                .fold(0., |s, n| s * 60. + n.parse::<f64>().unwrap())
        })
        .sum()
}

#[cfg(target_os = "linux")]
fn cpu(pids: &[i32]) -> f64 {
    // SAFETY: this reads the clock frequency and takes no pointers.
    let frequency = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    assert!(frequency > 0);
    pids.iter()
        .map(|pid| {
            let line = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
            let (_, usage) = line.rsplit_once(") ").unwrap();
            // State is field 3. User and system time are fields 14 and 15.
            usage
                .split_whitespace()
                .skip(11)
                .take(2)
                .map(|s| s.parse::<f64>().unwrap())
                .sum::<f64>()
                / frequency as f64
        })
        .sum()
}

fn call(socket: &mut UnixStream, id: u64, request: Request) {
    writeln!(
        socket,
        "{}",
        serde_json::to_string(&Call { id, request }).unwrap()
    )
    .unwrap();
}

/// A suspended reader catches up without making other readers wait.
fn catch_up(mut socket: UnixStream) -> Seen {
    call(&mut socket, 4, Request::Viewing { chat: None });
    socket
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    let mut seen = Seen::watching(CHAT);
    for line in BufReader::new(socket).lines() {
        let news = serde_json::from_str(&line.unwrap()).unwrap();
        if matches!(news, talk::wire::News::Reply { to: 4, error: None }) {
            return seen;
        }
        seen.hear(news);
    }
    panic!("the slow client was disconnected");
}

#[test]
#[ignore = "a measurement of the release build"]
fn twelve_streams_leave_time_for_git_and_a_slow_reader() {
    let mut rig = Rig::new("streams", USUAL);
    let root = rig.root.join("work");
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["commit", "--allow-empty", "-qm", "Shop"]);
    let folder = root.to_string_lossy().to_string();
    let pid = rig.engine.id() as i32;
    let mut main = rig.view();
    let mut readers = Vec::new();
    for n in 1..=AGENTS {
        let mut view = rig.view();
        let chat = format!("c{n}");
        assert_eq!(
            view.ask(Request::New {
                chat: chat.clone(),
                agent: "claude".into(),
                folder: folder.clone(),
                settings: Settings::default(),
            }),
            None
        );
        view.turn_to(&chat);
        readers.push(view);
    }
    let watch = || Request::Watch { chat: CHAT.into() };
    let mut slow = client::connect(rig.socket()).unwrap();
    call(&mut slow, 1, Request::Hello { version: VERSION });
    call(&mut slow, 2, watch());
    let text = |n| format!("storm 8 shop{n}");
    for (n, view) in readers.iter_mut().enumerate() {
        view.send(&format!("u{n}"), &text(n), false);
    }
    for view in &readers {
        view.till("the first words", |s| {
            s.head.status == Status::Working && !s.texts().is_empty()
        });
    }
    let pids = processes(pid);
    assert_eq!(pids.len(), AGENTS + 1);
    let start = cpu(&pids);
    let began = Instant::now();
    std::thread::sleep(Duration::from_millis(1500));
    call(&mut slow, 3, watch());
    let mut times = Vec::new();
    while began.elapsed() < Duration::from_secs(6) {
        let count = times.len();
        let tick = Instant::now();
        assert_eq!(
            main.ask(Request::Branches {
                folder: folder.clone()
            }),
            None
        );
        let got = main.till("worktrees", |s| s.branches.len() > count);
        assert!(got.branches[count].2.iter().any(|b| b == "main"));
        assert_eq!(main.ask(Request::Viewing { chat: None }), None);
        times.push(tick.elapsed());
        std::thread::sleep(Duration::from_millis(15));
    }
    let used = (cpu(&pids) - start) / began.elapsed().as_secs_f64();
    let during: f64 = pids.iter().copied().map(weight).sum();
    times.sort();
    let worst = *times.last().unwrap();
    println!(
        "{AGENTS} streams: {} requests for the worktrees and a receipt each, median {:?}, worst {worst:?}, engine and {AGENTS} hosts {:.1}% of a core, {during:.1} MB",
        times.len(),
        times[times.len() / 2],
        used * 100.
    );
    let mut updates = 0;
    let mut logs = Vec::new();
    for (n, reader) in readers.iter().enumerate() {
        let seen = reader.answered(&text(n));
        assert!(
            seen.items
                .iter()
                .filter(|i| matches!(i.body, Body::Step(_)))
                .count()
                >= 12
        );
        updates += seen.updates;
        logs.push(seen.items);
    }
    let behind = catch_up(slow);
    let mut fresh = rig.view();
    fresh.watch();
    assert_eq!(behind.items, fresh.now().items);
    assert_eq!(behind.head.status, Status::Idle);
    assert_eq!(behind.items, readers[0].now().items);
    drop(fresh);
    drop(readers);
    drop(main);
    until("unused hosts are retired", || processes(pid).len() <= 5);
    let remaining = processes(pid);
    let memory: f64 = remaining.iter().copied().map(weight).sum();
    println!(
        "{AGENTS} finished, {updates} updates, {:.1} MB with {} idle hosts after closing the views",
        memory,
        remaining.len() - 1
    );
    rig.crash();
    rig.again();
    let mut again = rig.view();
    assert_eq!(again.now().rows.len(), AGENTS);
    for (n, items) in logs.into_iter().enumerate() {
        again.turn_to(&format!("c{}", n + 1));
        assert_eq!(again.now().items, items);
    }
    assert!(times.len() >= 30 && worst < Duration::from_millis(150));
    assert!(used > 0. && used < 0.60, "{:.1}% of a core", used * 100.);
    assert!(memory < 200., "{memory} MB");
}
