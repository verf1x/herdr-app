use super::*;
use talk::wire::PortList;

fn requested(scene: &mut Scene) -> u64 {
    let calls = scene.asked();
    let [Request::Ports { chat, tag, turn }] = calls.as_slice() else {
        panic!("{calls:?}")
    };
    assert_eq!((chat.as_str(), *turn), ("a", 7));
    *tag
}

fn reply(tag: u64, chat: &str, listeners: Vec<u16>) -> Word {
    Word::News(News::Ports(PortList {
        chat: chat.into(),
        tag,
        listeners: Some(listeners),
        partial: false,
    }))
}

#[gpui::test]
fn the_thread_ports_snapshot_is_requested_once_copied_and_invalidated_on_disconnect(
    cx: &mut TestAppContext,
) {
    let open = row("a", 1, Status::Working);
    let mut scene = Scene::new(cx, None, vec![open]);
    scene.asked();
    scene.adapter(true);
    scene.press_right("row-a");
    assert!(scene.asked().is_empty());
    scene.spoken_click("Thread ports");
    let first = requested(&mut scene);
    assert!(scene.sees("ports-loading"));
    scene.hear(vec![reply(first, "b", vec![8080])]);
    assert!(scene.sees("ports-loading") && !scene.sees("port-8080"));
    scene.hear(vec![reply(first, "a", vec![3000, 8080])]);
    scene.press("port-8080");
    assert_eq!(
        scene
            .cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .as_deref(),
        Some("8080")
    );
    scene.pass(3000);
    assert!(scene.asked().is_empty());
    scene.press("ports-refresh");
    let second = requested(&mut scene);
    assert_ne!(second, first);
    scene.hear(vec![
        reply(first, "a", vec![3000]),
        reply(second, "a", vec![]),
    ]);
    assert!(scene.sees("ports-none") && !scene.sees("port-3000"));
    scene.press("ports-refresh");
    let third = requested(&mut scene);
    scene.hear(vec![
        Word::Away("offline".into()),
        Word::Here,
        reply(third, "a", vec![8080]),
    ]);
    assert!(scene.sees("ports-unavailable") && !scene.sees("port-8080"));
    scene.keys("escape");
    assert!(over(&scene).is_none());
}

#[gpui::test]
fn a_background_server_outlives_the_reply_but_not_its_host(cx: &mut TestAppContext) {
    let mut idle = row("a", 1, Status::Idle);
    idle.idle_host = true;
    let mut scene = Scene::new(cx, None, vec![idle.clone()]);
    scene.asked();
    scene.adapter(true);
    scene.press_right("row-a");
    scene.spoken_click("Thread ports");
    let tag = requested(&mut scene);
    scene.hear(vec![reply(tag, "a", vec![8080])]);
    scene.press("port-8080");
    // Historical summaries alone do not authenticate a live host.
    idle.background = Some((1, 1));
    idle.going = Some("server".into());
    idle.idle_host = false;
    scene.rows(vec![idle], &[]);
    assert!(scene.sees("ports-unavailable") && !scene.sees("port-8080"));
    scene.keys("escape");
    assert!(over(&scene).is_none());
}

#[gpui::test]
fn a_new_turn_or_an_external_agent_cannot_inherit_the_popups_reply(cx: &mut TestAppContext) {
    let mut open = row("a", 1, Status::Working);
    let mut scene = Scene::new(cx, None, vec![open.clone()]);
    scene.asked();
    scene.adapter(true);
    scene.press_right("row-a");
    scene.spoken_click("Thread ports");
    let tag = requested(&mut scene);
    open.turn += 1;
    scene.rows(vec![open.clone()], &[]);
    scene.hear(vec![reply(tag, "a", vec![8080])]);
    assert!(scene.sees("ports-unavailable"));
    assert!(!scene.sees("port-8080") && !scene.sees("ports-refresh"));
    scene.press("ports-close");
    for inaccessible in [
        Row {
            live: Some(talk::Live {
                app: "cli".into(),
                busy: true,
            }),
            ..open.clone()
        },
        Row {
            terminal: Some("console".into()),
            ..open.clone()
        },
        Row {
            folder: "ssh:site/shop".into(),
            ..open.clone()
        },
        Row {
            project: "hc://site".into(),
            ..open.clone()
        },
        Row {
            status: Status::Idle,
            ..open
        },
    ] {
        scene.rows(vec![inaccessible], &[]);
        scene.press_right("row-a");
        assert!(
            !scene
                .tree()
                .iter()
                .any(|e| e["aria"]["label"] == "Thread ports")
        );
        scene.keys("escape");
    }
}
