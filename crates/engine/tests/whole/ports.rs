use super::*;
use std::fs;

#[test]
fn ports_belong_to_one_running_chat_and_one_request_and_are_not_probed() {
    let rig = Rig::new("local-ports", "500,1800,600000");
    let mut view = rig.view();
    let other = rig.view();
    let unrelated = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let separate = unrelated.local_addr().unwrap().port();
    view.begin(&rig, "codex");
    let gate = rig.root.join("agent/hold-step");
    let listening = rig.root.join("agent/listening");
    fs::write(&gate, "").unwrap();
    fs::write(&listening, "").unwrap();
    view.send("1", "local-listener hold-step", true);
    let port = u16::try_from(rig.pid("listener")).unwrap();
    assert_ne!(port, separate);
    let turn = view
        .till("thread at work", |s| s.row().status == Status::Working)
        .row()
        .turn;
    let read = |view: &mut View, tag, turn| {
        assert_eq!(
            view.ask(Request::Ports {
                chat: CHAT.into(),
                turn,
                tag
            }),
            None
        );
        let mut seen = view.till("individual port snapshot", |s| {
            s.ports.last().is_some_and(|p| p.tag == tag)
        });
        let result = seen.ports.pop().unwrap();
        assert_eq!(result.chat, CHAT);
        assert!(!result.partial, "incomplete port snapshot at request {tag}");
        result.listeners
    };
    assert_eq!(read(&mut view, 1, turn + 1), None);
    assert_eq!(read(&mut view, 2, turn), Some(vec![port]));
    assert!(other.now().ports.is_empty());
    fs::remove_file(gate).unwrap();
    view.till("agent idle, command still listening", |s| {
        s.row().status == Status::Idle && s.row().idle_host
    });
    assert_eq!(read(&mut view, 3, turn), Some(vec![port]));
    fs::remove_file(listening).unwrap();
    until("no connection was made", || {
        rig.root.join("agent/closed").exists()
    });
    assert!(!alive(rig.pid("closed")));
    assert_eq!(read(&mut view, 4, turn), Some(vec![]));
    view.till("host retired", |s| !s.row().idle_host);
    assert_eq!(read(&mut view, 5, turn), None);
    assert!(other.now().ports.is_empty());
    assert_eq!(view.now().ports.len(), 5);
}
