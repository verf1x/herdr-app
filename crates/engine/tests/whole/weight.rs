//! What the engine and a host take, against the budgets of
//! `docs/native/architecture.md`. `scripts/check-native --cost` runs it on the
//! release build: a debug build weighs more.

mod streams;

use crate::rig::*;
use std::time::{Duration, Instant};
use talk::*;

const TURNS: usize = 5_000;
/// Sent at once. The queue goes with every update, and nobody has a long one.
const AT_ONCE: usize = 20;

/// Megabytes of memory that are the process's own.
#[cfg(target_os = "macos")]
pub(super) fn weight(pid: i32) -> f64 {
    let mut usage: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    let into = (&raw mut usage).cast();
    let failed = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, into) };
    assert_eq!(failed, 0, "no process {pid}");
    usage.ri_phys_footprint as f64 / 1e6
}

#[cfg(target_os = "linux")]
pub(super) fn weight(pid: i32) -> f64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let line = status.lines().find(|l| l.starts_with("RssAnon")).unwrap();
    let number = line.split_whitespace().nth(1).unwrap();
    number.parse::<f64>().unwrap() / 1e3
}

fn parent(pid: i32) -> i32 {
    let ps = std::process::Command::new("ps")
        .args(["-o", "ppid=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&ps.stdout).trim().parse().unwrap()
}

#[test]
#[ignore = "a measurement of the release build"]
fn a_long_chat_and_its_host() {
    let mut rig = Rig::new("weight", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    let engine = |rig: &Rig| weight(rig.engine.id() as i32);
    let empty = engine(&rig);
    let began = Instant::now();
    for n in 0..TURNS {
        view.send(&format!("u{n}"), "x", false);
        if (n + 1) % AT_ONCE == 0 {
            view.within(8, "all of it", |s| {
                s.items.len() == 2 * (n + 1) && s.head.status == Status::Idle
            });
        }
        if n + 1 == TURNS / 10 {
            println!("the first tenth in {:?}", began.elapsed());
        }
    }
    println!("{TURNS} turns in {:?}", began.elapsed());
    let calm = weight(parent(rig.agent()));
    // A long answer: the host holds only what the engine has not saved yet.
    view.send("long", "count 20000 every 0", true);
    view.within(60, "the long answer", |s| {
        s.texts().last().is_some_and(|t| t.starts_with("Done")) && s.head.status == Status::Idle
    });
    std::thread::sleep(Duration::from_millis(1500));
    let host = weight(parent(rig.agent()));
    let full = engine(&rig);
    drop(view);

    rig.crash();
    rig.again();
    let again = engine(&rig);
    let mut view = rig.view();
    let began = Instant::now();
    view.watch();
    let opened = began.elapsed();
    let seen = view.now();
    assert!(seen.items.len() >= 200 && seen.start > 9_000);
    println!(
        "host {calm:.1} MB, {host:.1} MB after an answer of 20,000 words at once; engine {empty:.1} MB empty, {full:.1} MB after the talk, \
         {again:.1} MB started again, {:.1} MB with the talk open; opened in {opened:?}",
        engine(&rig)
    );
    assert!(host <= 3.0, "a host: {host} MB");
    assert!(opened < Duration::from_millis(20), "opened in {opened:?}");
}
