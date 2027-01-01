//! A click chooses a particular turn, never a later answer in the same row.
use super::*;
use talk::dispatch::After;

fn running(chat: &str) -> Row {
    Row {
        completion: Some([3; 16]),
        turn: 11,
        session: Some(format!("session-{chat}")),
        ..row(chat, 2, Status::Working)
    }
}

fn choose(s: &mut Scene) {
    s.asked();
    s.press("send-later");
    s.frame(230);
    s.press("later-after");
    s.frame(230);
    assert!(!s.sees("later-picker") && s.sees("after-query"));
    assert!(!s.sees("after-confirm"));
}

fn pick(s: &mut Scene) {
    s.press("after-source-0");
    assert!(s.sees("after-confirm"));
    assert!(!s.sees("after-query"));
    no_send(s);
}

fn no_send(s: &mut Scene) {
    assert!(!s.asked().iter().any(|r| matches!(
        r,
        Request::Schedule { .. }
            | Request::Send { .. }
            | Request::SendEarly { .. }
            | Request::New { .. }
    )));
}

#[gpui::test]
fn the_turn_picker_ignores_remote_idle_child_and_unconfirmed_sources(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let source = running("build");
    scene.rows(
        vec![
            source.clone(),
            Row {
                completion: None,
                ..running("starting")
            },
            Row {
                status: Status::Idle,
                ..running("idle")
            },
            Row {
                folder: "hc://remote/shop".into(),
                ..running("away")
            },
            Row {
                folder: "//wsl$/Ubuntu/shop".into(),
                ..running("linux")
            },
            Row {
                parent: Some("build".into()),
                ..running("child")
            },
            Row {
                copy: true,
                ..running("bare")
            },
            Row {
                reading: true,
                ..running("loading")
            },
        ],
        &[],
    );
    attach(&mut scene);
    scene.write("check shop");
    choose(&mut scene);
    assert!(scene.sees("after-source-0") && !scene.sees("after-source-1"));
    scene.write("other");
    assert!(!scene.sees("after-source-0"));
    scene.keys("cmd-a");
    scene.write("BUILD");
    pick(&mut scene);
    scene.press("after-back");
    pick(&mut scene);
    scene.press("after-confirm");
    let requests = scene.asked();
    let scheduled = requests
        .iter()
        .filter(|r| matches!(r, Request::Schedule { .. }))
        .count();
    assert_eq!(scheduled, 1);
    let target = row("a", 1, Status::Idle);
    let key = After::new(&source, Some(&target)).unwrap();
    assert!(requests.iter().any(|r|matches!(r,Request::Schedule{chat,message,to,when:When::After(after)}
        if chat=="a" && after==&key && **to==Destination::from(&target) && message.text=="check shop"
        && message.files==["/w/shop/cart.rs"])));
    assert!(
        !requests
            .iter()
            .any(|r| matches!(r, Request::Send { .. } | Request::SendEarly { .. }))
    );
    assert!(scene.field().is_empty() && files(&scene).is_empty());
    let to = scene.last.get();
    scene.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::Over),
    })]);
    assert_eq!(scene.field(), "check shop");
    assert_eq!(files(&scene), ["cart.rs"]);
}

#[gpui::test]
fn a_new_chat_can_wait_for_exactly_one_turn_after_an_explicit_confirmation(
    cx: &mut TestAppContext,
) {
    let mut s = Scene::with(cx, Head::default());
    let source = running("build");
    s.rows(vec![source.clone()], &[]);
    s.go(Page::New);
    s.write("read the report");
    choose(&mut s);
    pick(&mut s);
    s.keys("escape");
    assert_eq!(s.field(), "read the report");
    no_send(&mut s);
    choose(&mut s);
    pick(&mut s);
    s.press("after-confirm");
    let requests = s.asked();
    let created = requests
        .iter()
        .find_map(|r| match r {
            Request::New { chat, .. } => Some(chat),
            _ => None,
        })
        .unwrap();
    assert_ne!(created, "build");
    let key = After::new(&source, None).unwrap();
    assert!(requests.iter().any(
        |r| matches!(r,Request::Schedule{chat,message,when:When::After(after),..}
        if chat==created && message.text=="read the report" && after==&key)
    ));
    assert!(!requests.iter().any(|r| matches!(r, Request::Send { .. })));
}

#[gpui::test]
fn the_chosen_turn_cannot_be_substituted_or_retargeted(cx: &mut TestAppContext) {
    for changed in [
        Row {
            completion: Some([7; 16]),
            ..running("build")
        },
        Row {
            turn: 12,
            ..running("build")
        },
        Row {
            turn: 8,
            ..row("a", 1, Status::Idle)
        },
        Row {
            status: Status::Idle,
            ..running("build")
        },
    ] {
        let mut scene = Scene::with(cx, Head::default());
        scene.rows(vec![running("build")], &[]);
        scene.write("check shop");
        choose(&mut scene);
        pick(&mut scene);
        scene.rows(vec![changed], &[]);
        assert!(scene.sees("after-changed") && !scene.sees("after-confirm"));
        scene.press("after-cancel");
        no_send(&mut scene);
        assert_eq!(scene.field(), "check shop");
    }
}

#[gpui::test]
fn a_paused_dependency_has_no_deadline_or_send_now_and_returns_its_files(cx: &mut TestAppContext) {
    let source = running("build");
    let mut held = armed(false);
    let task = held.later.as_mut().unwrap();
    task.at = 0;
    task.after = After::new(&source, Some(&row("a", 1, Status::Idle)));
    let mut scene = Scene::with(cx, held.clone());
    scene.adapter(true);
    scene.rows(vec![source], &[]);
    scene.control("Waiting for a successful turn · thread build · Turn 11 · review cart");
    scene.frame(10_000);
    no_send(&mut scene);
    held.later.as_mut().unwrap().paused = Some(Paused::Interrupted);
    head(&mut scene, held);
    scene.control(
        "Paused. Take the draft back to review it. · thread build · Turn 11 · review cart",
    );
    assert!(scene.sees("later-return") && !scene.sees("later-send-now"));
    scene.keys("cmd-enter");
    no_send(&mut scene);
    scene.press("later-return");
    let id = scene.last.get();
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r,Request::EditQueue{chat,message,..}
        if chat=="a" && message=="hold"))
    );
    scene.hear(vec![Word::News(News::Reply {
        to: id,
        error: None,
    })]);
    assert_eq!(scene.field(), "review cart");
    assert_eq!(files(&scene), ["cart.rs"]);
    no_send(&mut scene);
}
