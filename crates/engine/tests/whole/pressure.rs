//! Hold more sockets than the child engine can open, including during a turn.
use crate::rig::*;
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use talk::{Answer, Status};

#[test]
fn three_hundred_connections_do_not_interrupt_a_turn() {
    // Split the callers across processes so a test runner with a low soft
    // limit can run this together with all the other integration tests.
    if let Some(path) = std::env::var_os("TEST_HN_PRESSURE_SOCKET") {
        let mut clients = Vec::new();
        for _ in 0..100 {
            until("a connection", || match UnixStream::connect(&path) {
                Ok(s) => {
                    clients.push(s);
                    true
                }
                Err(_) => false,
            });
        }
        println!("connected");
        let _ = std::io::stdin().read_line(&mut String::new());
        return;
    }
    let mut rig = Rig::new("low-limit", USUAL);
    rig.crash();
    let mut engine = Rig::command(&rig.root, USUAL);
    // SAFETY: this changes only the child's limit before exec. The hard
    // ceiling prevents the normal startup raise from masking the test.
    unsafe {
        engine.pre_exec(|| {
            let limit = libc::rlimit {
                rlim_cur: 256,
                rlim_max: 256,
            };
            if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    rig.engine = engine.arg("engine").spawn().unwrap();
    until("the new engine", || {
        UnixStream::connect(rig.socket()).is_ok()
    });
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("u1", "ask", true);
    view.till("question", |s| s.head.status == Status::Blocked);
    let agent = rig.agent();
    let mut callers = vec![];
    for _ in 0..3 {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "pressure::three_hundred_connections_do_not_interrupt_a_turn",
                "--nocapture",
            ])
            .env("TEST_HN_PRESSURE_SOCKET", rig.socket())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        while !line.ends_with("connected\n") {
            assert_ne!(lines.read_line(&mut line).unwrap(), 0, "{line}");
        }
        callers.push((child, lines));
    }
    view.answer(Answer::Allow);
    assert_eq!(view.answered("ask").texts()[0], "Answer: yes");
    assert_eq!(rig.agent(), agent);
    for (mut child, _lines) in callers {
        assert!(child.wait().unwrap().success());
    }
    let mut next = rig.view();
    next.watch();
    next.send("u2", "again", true);
    next.answered("again");
    assert_eq!(rig.agent(), agent);
}
