//! The first bytes of a connection are private to one run of one engine.
use crate::rig::*;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::time::Duration;
use talk::wire::{Request, VERSION};

/// A silent client gets no greeting, reply or broadcast.
fn refused(rig: &Rig, prefix: &[u8]) {
    let mut stream = UnixStream::connect(rig.socket()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut hello = prefix.to_vec();
    writeln!(hello, r#"{{"id":1,"do":"hello","version":{VERSION}}}"#).unwrap();
    stream.write_all(&hello).unwrap();
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut byte = [0];
    match stream.read(&mut byte) {
        Ok(0) => {}
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
        got => panic!("a stranger at the socket: {got:?}"),
    }
}

#[test]
fn the_socket_alone_cannot_greet_or_observe_a_window() {
    let rig = Rig::new("local", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    refused(&rig, b"");
    refused(&rig, b"this is not a greeting\n");
    let mut stream = UnixStream::connect(rig.socket()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    view.send("1", "shop", true);
    view.answered("shop");
    let err = stream.read(&mut [0]).unwrap_err();
    assert!(matches!(
        err.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    ));
}

#[test]
fn only_this_run_knows_the_first_line_and_a_browser_request_never_counts() {
    let mut rig = Rig::new("opening", USUAL);
    let key = rig.socket().with_extension("key");
    assert_eq!(key.metadata().unwrap().mode() & 0o777, 0o600);
    let first = std::fs::read(&key).unwrap();
    let other = Rig::new("next-door", USUAL);
    refused(&other, &first);
    let mut http = b"GET / HTTP/1.1\r\nOrigin: https://shop.example\r\nAuthorization: ".to_vec();
    http.extend_from_slice(&first);
    http.extend_from_slice(b"\r\n");
    refused(&rig, &http);
    rig.crash();
    rig.again();
    assert_ne!(std::fs::read(&key).unwrap(), first);
    refused(&rig, &first);
    assert_eq!(rig.view().ask(Request::Leave), None);
    until("the engine ends", || {
        rig.engine.try_wait().unwrap().is_some()
    });
    assert!(!key.exists() && !rig.socket().exists());
}

fn stop(rig: &Rig) {
    let output = Rig::command(&rig.root, USUAL).arg("stop").output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn the_stop_command_ignores_stale_pids_and_an_old_socket() {
    struct Stranger(std::process::Child);
    impl Drop for Stranger {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut rig = Rig::new("other-process", USUAL);
    let mut stranger = Stranger(
        std::process::Command::new("/bin/sleep")
            .arg("120")
            .spawn()
            .unwrap(),
    );
    rig.crash();
    let pid = stranger.0.id().to_string();
    std::fs::write(rig.home().path().join("engine.pid"), &pid).unwrap();
    std::fs::write(rig.root.join("engine.pid"), &pid).unwrap();
    stop(&rig);
    assert!(stranger.0.try_wait().unwrap().is_none());
    rig.again();
    assert_eq!(
        rig.view().ask(Request::Shutdown {
            version: VERSION - 1
        }),
        Some(talk::wire::Refusal::Version)
    );
    assert!(rig.engine.try_wait().unwrap().is_none());
    stop(&rig);
    until("successful shutdown", || {
        rig.engine.try_wait().unwrap().is_some_and(|s| s.success())
    });
    drop(rig);
    assert!(stranger.0.try_wait().unwrap().is_none());
}

#[test]
fn shutdown_saves_the_queue_and_waits_for_the_host_before_confirming() {
    use talk::{Body, Note, Status};
    for agent in ["claude", "codex", "kimi"] {
        let mut rig = Rig::new("shutdown", USUAL);
        if agent == "kimi" {
            rig.install_acp(".kimi-code/bin", "kimi");
        }
        let mut view = rig.view();
        view.begin(&rig, agent);
        view.send("1", "ask", true);
        view.till("question", |s| s.head.status == Status::Blocked);
        let pid = rig.agent();
        view.send("2", "site", false);
        view.till("message waits", |s| s.head.queue.len() == 1);
        stop(&rig);
        assert!(!alive(pid));
        until("the engine ends", || {
            rig.engine.try_wait().unwrap().is_some_and(|s| s.success())
        });
        until("the host heard the last receipt", || rig.hosts() == 0);
        rig.again();
        let mut view = rig.view();
        view.watch();
        let past = view.till("stopped with a queue", |s| {
            s.head.status == Status::Idle && s.head.queue.len() == 1
        });
        assert_eq!(past.head.queue[0].text, "site");
        assert!(!past.head.queue[0].now);
        assert!(past.head.asks.is_empty());
        assert!(
            past.items
                .iter()
                .any(|i| matches!(i.body, Body::Note(Note::Stopped)))
        );
        assert_eq!(rig.hosts(), 0);
        view.send("3", "shop", true);
        view.answered("shop");
    }
}
