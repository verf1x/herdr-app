use super::*;

fn active(here: &str, flag: Value) -> (Box<dyn Bridge>, Settings) {
    let settings = Settings {
        access: Some(Access::Ask),
        ..Default::default()
    };
    let (_, mut b) = Acp::begin(
        Adapter::Cursor,
        &Begin::New("new".into()),
        &settings,
        "/shop",
    );
    take(&mut *b, &Want::default(), "initialize");
    let mut hello =
        json!({"protocolVersion":1,"agentCapabilities":{"promptCapabilities":{"image":true}}});
    let meta = json!({"steering":{"supported":flag}});
    if here == "root" {
        hello["_meta"] = meta
    } else {
        hello["agentCapabilities"]["_meta"] = meta
    }
    reply(&mut *b, "hello", hello, &settings);
    take(&mut *b, &Want::default(), "session/new");
    reply(
        &mut *b,
        "open",
        json!({"sessionId":"a","modes":{"currentModeId":"agent","availableModes":[{"id":"agent"},{"id":"plan"}]}}),
        &settings,
    );
    let initial = message();
    take(
        &mut *b,
        &Want {
            message: Some(&initial),
            settings: settings.clone(),
            ..Default::default()
        },
        "session/prompt",
    );
    (b, settings)
}

fn extra() -> Message {
    Message {
        id: "extra:1".into(),
        text: "inspect".into(),
        files: vec!["/shop/logo.png".into()],
        now: true,
    }
}

#[test]
fn both_steering_flags_take_an_image_without_repeating_the_brief_or_starting_a_turn() {
    for here in ["root", "capabilities"] {
        let (mut b, settings) = active(here, json!(true));
        assert!(b.can().steer);
        b.guides("/shop/guides", None);
        let m = extra();
        let want = Want {
            message: Some(&m),
            settings: settings.clone(),
            mid: true,
            before: Some("earlier work"),
            pictures: vec![Picture {
                media: "image/png".into(),
                data: "YXNk".into(),
            }],
            ..Default::default()
        };
        let send = b.next(&want).pop().unwrap();
        assert_eq!(send["method"], "_session/steering");
        assert_eq!(send["params"]["sessionId"], "a");
        let prompt = send["params"]["prompt"].as_array().unwrap();
        assert_eq!(prompt.len(), 2);
        assert!(prompt[0]["text"].as_str().unwrap().contains("inspect"));
        assert_eq!(prompt[1]["mimeType"], "image/png");
        assert_eq!(b.next(&want).as_slice(), std::slice::from_ref(&send));
        let mut out = Heard::default();
        b.wrote(&send, 11, &mut out);
        assert!(matches!(&out.events[..],[Event::Steered(sent)] if sent==&m));
        assert_eq!(b.receipt_due(), Some(20_011));
        b = Agent::Acp(Adapter::Cursor).load(b.save()).unwrap();
        assert!(b.next(&want).is_empty());
        let id = send["id"].as_str().unwrap();
        let answer = json!({"outcome":"injected"});
        assert!(
            reply(&mut *b, "another", answer.clone(), &settings)
                .events
                .is_empty()
        );
        assert_eq!(
            reply(&mut *b, id, answer.clone(), &settings).events,
            [Event::Taken {
                id: m.id.clone(),
                turn: None
            }]
        );
        assert_eq!(b.receipt_due(), None);
        assert!(reply(&mut *b, id, answer, &settings).events.is_empty());
        assert_eq!(
            reply(
                &mut *b,
                "prompt:u1",
                json!({"stopReason":"end_turn"}),
                &settings
            )
            .events,
            [Event::Ended(End::Done), Event::Rests]
        );
    }
}

#[test]
fn a_command_or_an_undeclared_extension_never_enters_the_turn() {
    for flag in [json!(false), json!("true"), Value::Null, json!(true)] {
        let (b, settings) = active("root", flag.clone());
        assert_eq!(b.can().steer, flag == true);
        let m = Message {
            text: if flag == true { "  /review" } else { "shop" }.into(),
            ..extra()
        };
        assert!(
            b.next(&Want {
                message: Some(&m),
                settings,
                mid: true,
                ..Default::default()
            })
            .is_empty()
        );
    }
}

#[test]
fn a_missing_receipt_neither_resends_nor_blocks_the_next_prompt() {
    let (mut b, settings) = active("root", json!(true));
    let m = extra();
    let w = Want {
        message: Some(&m),
        mid: true,
        ..Default::default()
    };
    let packet = take(&mut *b, &w, "_session/steering");
    let id = packet["id"].as_str().unwrap();
    let end = reply(
        &mut *b,
        "prompt:u1",
        json!({"stopReason":"end_turn"}),
        &settings,
    );
    assert_eq!(end.events, [Event::Ended(End::Done)]);
    let w = Want { mid: false, ..w };
    assert!(b.next(&w).is_empty());
    let mut out = Heard::default();
    b.expire_replies(b.receipt_due().unwrap(), &mut out);
    assert_eq!(
        out.events,
        [Event::Unconfirmed { id: m.id.clone() }, Event::Rests]
    );
    assert!(
        reply(&mut *b, id, json!({"outcome":"injected"}), &settings)
            .events
            .is_empty()
    );
    take(&mut *b, &w, "session/prompt");
}

#[test]
fn an_old_receipt_cannot_acknowledge_a_second_attempt_with_the_same_id() {
    let (mut b, settings) = active("root", json!(true));
    let m = extra();
    let w = Want {
        message: Some(&m),
        mid: true,
        ..Default::default()
    };
    let first = take(&mut *b, &w, "_session/steering");
    assert_eq!(
        reply(
            &mut *b,
            first["id"].as_str().unwrap(),
            json!({"outcome":"promptRequired"}),
            &settings
        )
        .events,
        [Event::Unsent { id: m.id.clone() }]
    );
    let second = take(&mut *b, &w, "_session/steering");
    assert_ne!(second["id"], first["id"]);
    assert!(
        reply(
            &mut *b,
            first["id"].as_str().unwrap(),
            json!({"outcome":"injected"}),
            &settings
        )
        .events
        .is_empty()
    );
    take(&mut *b, &Want { stop: true, ..w }, "session/cancel");
    assert_eq!(
        reply(
            &mut *b,
            "prompt:u1",
            json!({"stopReason":"end_turn"}),
            &settings
        )
        .events,
        [
            Event::Unsent { id: m.id.clone() },
            Event::Ended(End::Stopped)
        ]
    );
    assert!(
        reply(
            &mut *b,
            second["id"].as_str().unwrap(),
            json!({"outcome":"injected"}),
            &settings
        )
        .events
        .is_empty()
    );
}

#[test]
fn a_steering_write_after_cancellation_cannot_remove_the_queued_item() {
    let (mut bridge, settings) = active("root", json!(true));
    let message = extra();
    let packet = bridge
        .next(&Want {
            message: Some(&message),
            mid: true,
            ..Default::default()
        })
        .pop()
        .unwrap();
    let end = reply(
        &mut *bridge,
        "prompt:u1",
        json!({"stopReason":"cancelled"}),
        &settings,
    );
    assert_eq!(end.events, [Event::Ended(End::Stopped)]);
    let mut out = Heard::default();
    bridge.wrote(&packet, 41, &mut out);
    assert!(out.events.is_empty());
    assert_eq!(bridge.receipt_due(), None);
    let response = reply(
        &mut *bridge,
        packet["id"].as_str().unwrap(),
        json!({"outcome":"injected"}),
        &settings,
    );
    assert!(response.events.is_empty());
}
