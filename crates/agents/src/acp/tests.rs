//! Exercise the wire one recorded line at a time, including a restart.
use super::*;

mod contracts;
mod steering;
use crate::{Agent, Picture};

fn take(b: &mut dyn Bridge, w: &Want, method: &str) -> Value {
    let next = b.next(w);
    assert_eq!(next.len(), 1, "expected {method}: {next:?}");
    assert_eq!(text(&next[0], "method"), method);
    b.wrote(&next[0], 0, &mut Heard::default());
    next[0].clone()
}
fn hear(b: &mut dyn Bridge, v: Value, settings: &Settings) -> Heard {
    let mut out = Heard::default();
    b.heard(&v, settings, 1, &mut out);
    out
}
fn reply(b: &mut dyn Bridge, id: &str, result: Value, s: &Settings) -> Heard {
    hear(b, json!({"jsonrpc":"2.0","id":id,"result":result}), s)
}
fn launch(access: Access) -> (Box<dyn Bridge>, Settings) {
    with_images(access, true)
}

fn with_images(access: Access, images: bool) -> (Box<dyn Bridge>, Settings) {
    let s = Settings {
        access: Some(access),
        ..Default::default()
    };
    let (_, mut b) = Acp::begin(Adapter::Cursor, &Begin::New("new".into()), &s, "/shop");
    take(&mut *b, &Want::default(), "initialize");
    reply(
        &mut *b,
        "hello",
        json!({"protocolVersion":1,"agentCapabilities":{"promptCapabilities":{"image":images}}}),
        &s,
    );
    let open = take(&mut *b, &Want::default(), "session/new");
    assert_eq!(open["params"]["mcpServers"], json!([]));
    let out = reply(
        &mut *b,
        "open",
        json!({"sessionId":"a","modes":{"currentModeId":"agent","availableModes":[{"id":"agent"},{"id":"plan"}]}}),
        &s,
    );
    assert!(matches!(out.events.as_slice(), [Event::Session(_)]));
    (b, s)
}
fn message() -> Message {
    Message {
        id: "u1".into(),
        text: "check".into(),
        ..Default::default()
    }
}
fn ask(session: &str, kind: &str) -> Value {
    json!({"method":"session/request_permission","id":12,"params":{"sessionId":session,
        "toolCall":{"kind":kind,"title":"check"},
        "options":[{"optionId":"y","kind":"allow_once"},{"optionId":"n","kind":"reject_once"}]}})
}
#[test]
fn late_words_require_a_successful_prompt_in_this_session() {
    for reason in ["end_turn", "cancelled", "refusal"] {
        let (mut b, settings) = launch(Access::Ask);
        let chunk = |session: &str| json!({"method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"postscript"}}}});
        assert!(hear(&mut *b, chunk("a"), &settings).events.is_empty());
        let m = message();
        let w = Want {
            settings,
            message: Some(&m),
            ..Default::default()
        };
        let prompt = take(&mut *b, &w, "session/prompt");
        reply(
            &mut *b,
            prompt["id"].as_str().unwrap(),
            json!({"stopReason":reason}),
            &w.settings,
        );
        let mut b = Agent::Acp(Adapter::Cursor).load(b.save()).unwrap();
        assert!(hear(&mut *b, chunk("other"), &w.settings).events.is_empty());
        let words = hear(&mut *b, chunk("a"), &w.settings);
        assert_eq!(
            matches!(words.events.as_slice(),[Event::Grew { id,more,.. }] if id=="u1:1" && more=="postscript"),
            reason == "end_turn"
        );
        let question = hear(&mut *b, ask("a", "execute"), &w.settings);
        assert!(!question.events.iter().any(|e| matches!(e, Event::Asked(_))));
        assert_eq!(take(&mut *b, &w, "")["result"]["outcome"]["optionId"], "n");
    }
}

#[test]
fn permissions_use_the_sent_policy_and_session_after_restart() {
    for (mode, session, kind, answer) in [
        (Access::Ask, "a", "execute", None),
        (Access::Edits, "a", "execute", None),
        (Access::Edits, "a", "edit", None),
        (Access::Full, "a", "execute", Some("y")),
        (Access::Full, "b", "execute", Some("n")),
        (Access::Plan, "a", "edit", Some("n")),
    ] {
        let (mut b, settings) = launch(mode);
        let m = message();
        let w = Want {
            settings,
            message: Some(&m),
            ..Default::default()
        };
        if mode == Access::Plan {
            take(&mut *b, &w, "session/set_mode");
            reply(&mut *b, "configure", json!({}), &w.settings);
        }
        take(&mut *b, &w, "session/prompt");
        let mut b = Agent::Acp(Adapter::Cursor).load(b.save()).unwrap();
        let changed = Settings {
            access: Some(Access::Full),
            ..Default::default()
        };
        let out = hear(&mut *b, ask(session, kind), &changed);
        if let Some(expected) = answer {
            let sent = take(&mut *b, &w, "");
            assert_eq!(sent["result"]["outcome"]["optionId"], expected);
        } else {
            assert!(matches!(out.events.as_slice(), [Event::Asked(_)]));
        }
        assert!(b.next(&w).is_empty());
    }
}

#[test]
fn outdated_and_incompatible_agents_never_receive_the_prompt() {
    let settings = Settings::default();
    let m = message();
    for hello in [
        json!({"protocolVersion":1,"agentInfo":{"version":"1.9.9"}}),
        json!({"protocolVersion":2}),
    ] {
        let (_, mut b) = Acp::begin(
            Adapter::Opencode,
            &Begin::New("new".into()),
            &settings,
            "/shop",
        );
        take(&mut *b, &Want::default(), "initialize");
        let heard = reply(&mut *b, "hello", hello, &settings);
        assert!(matches!(heard.events.as_slice(), [Event::Refused(_)]));
        assert!(
            b.next(&Want {
                message: Some(&m),
                ..Default::default()
            })
            .is_empty()
        );
    }
    assert!(older("v1.9", "1.18"));
    assert!(!older("unknown", "1.18"));
}

#[test]
fn acp_versions_fail_with_the_right_update_or_open_when_unknown() {
    let settings = Settings::default();
    for agent in Agent::ALL {
        let Agent::Acp(adapter) = agent else { continue };
        let profile = adapter.profile();
        for version in ["0.0.0", "local build", profile.from] {
            let (_, mut b) = Acp::begin(adapter, &Begin::New("new".into()), &settings, "/shop");
            take(&mut *b, &Want::default(), "initialize");
            let hello = json!({"protocolVersion":1,"agentInfo":{"version":version}});
            let heard = reply(&mut *b, "hello", hello, &settings);
            if version == "0.0.0" && !profile.from.is_empty() {
                let [Event::Refused(failure)] = heard.events.as_slice() else {
                    panic!("{}", profile.id)
                };
                let mut expected = format!(
                    "{} 0.0.0 is too old, at least {} is needed.",
                    profile.name, profile.from
                );
                if let Some(cmd) = profile.installer() {
                    expected.push_str(&format!(" To update: {cmd}"));
                }
                assert_eq!(failure.text, expected);
                assert!(b.next(&Want::default()).is_empty());
            } else {
                assert!(heard.events.is_empty());
                let open = take(&mut *b, &Want::default(), "session/new");
                assert_eq!(open["params"]["mcpServers"], json!([]));
            }
        }
    }
}

#[test]
fn new_updates_and_requests_report_just_the_name_and_never_block_a_turn() {
    let (mut bridge, settings) = launch(Access::Ask);
    let words = message();
    let w = Want {
        settings,
        message: Some(&words),
        ..Default::default()
    };
    take(&mut *bridge, &w, "session/prompt");
    for (line, expected) in [
        (
            json!({"method":"new/status","params":{"text":"private text"}}),
            "new/status",
        ),
        (
            json!({"method":"session/update","params":{"sessionId":"a","update":{"sessionUpdate":"new_progress","text":"private text"}}}),
            "update new_progress",
        ),
        (
            json!({"method":"new/ask","id":7,"params":{"text":"private text"}}),
            "request new/ask",
        ),
    ] {
        let out = hear(&mut *bridge, line, &w.settings);
        assert!(matches!(out.events.as_slice(), [Event::Unknown(name)] if name == expected));
    }
    let no = take(&mut *bridge, &w, "");
    assert_eq!(no["id"], 7);
    assert_eq!(no["error"]["code"], -32601);
    assert!(bridge.next(&w).is_empty());
}

#[test]
fn pictures_plans_output_and_usage_are_session_scoped() {
    let (mut b, settings) = launch(Access::Ask);
    let m = message();
    let w = Want {
        settings,
        message: Some(&m),
        pictures: vec![Picture {
            media: "image/png".into(),
            data: "YQ==".into(),
        }],
        ..Default::default()
    };
    let sent = take(&mut *b, &w, "session/prompt");
    assert_eq!(sent["params"]["prompt"][1]["mimeType"], "image/png");
    let mut update = |session: &str, body: Value| {
        hear(
            &mut *b,
            json!({"method":"session/update","params":{"sessionId":session,"update":body}}),
            &w.settings,
        )
        .events
    };
    let usage = json!({"sessionUpdate":"usage_update","used":20,"size":100});
    assert!(update("b", usage.clone()).is_empty());
    assert!(matches!(
        update("a", usage).as_slice(),
        [Event::Context {
            used: 20,
            window: Some(100)
        }]
    ));
    assert!(
        matches!(update("a",json!({"sessionUpdate":"plan","entries":[{"content":"read","status":"in_progress"}]})).as_slice(),[Event::Tasks(rows)] if rows[0].text=="read")
    );
    update(
        "a",
        json!({"sessionUpdate":"tool_call","kind":"execute","title":"ls","toolCallId":"1"}),
    );
    let events = update(
        "a",
        json!({"sessionUpdate":"tool_call_update","toolCallId":"1","status":"completed","rawOutput":"site"}),
    );
    assert!(
        matches!(events.as_slice(),[Event::Step{act:talk::Act::Run{command,..},..},Event::StepEnded{out,..}] if command=="ls" && out=="site")
    );
}

#[test]
fn login_and_quota_errors_are_distinct_before_and_during_a_turn() {
    for fault in [
        json!({"code":-32000}),
        json!({"code":-32603,"data":{"status":401}}),
        json!({"message":"Internal error: unauthorized"}),
        json!({"data":{"errorKind":"login_required"}}),
        json!({"data":{"details":"Invalid API key"}}),
    ] {
        assert_eq!(
            failure(&fault),
            Problem {
                why: Why::LoggedOut,
                text: String::new()
            }
        );
    }
    for reset in [
        json!(123),
        json!("1970-01-01T00:02:03Z"),
        json!("1970-01-01T03:02:03+03:00"),
    ] {
        let fault = json!({"code":-32000,"data":{"status":429,"resetAt":reset}});
        assert_eq!(
            failure(&fault).why,
            Why::Limit {
                until: Some(123_000)
            }
        );
    }
    let limited = json!({"message":"rate-limit","data":{"resetsAt":1700000000000u64}});
    assert_eq!(
        failure(&limited).why,
        Why::Limit {
            until: Some(1700000000000)
        }
    );
    let other =
        failure(&json!({"message":"Internal error: unavailable","data":{"details":"try again"}}));
    assert_eq!(other, problem("unavailable. try again"));
    for input in [
        json!({"code":-1}),
        json!({"message":" Internal error:  ", "data":"  "}),
    ] {
        assert_eq!(failure(&input), problem(""));
    }
    assert_eq!(
        failure(
            &json!({"message":"Internal error: unavailable.","data":{"message":"unavailable", "details":"  try again  "}})
        ),
        problem("unavailable. try again")
    );
    assert_eq!(
        failure(&json!({"message":"denied","data":"Internal error: denied"})),
        problem("denied")
    );
    let (mut bridge, settings) = launch(Access::Ask);
    let msg = message();
    let w = Want {
        settings,
        message: Some(&msg),
        ..Default::default()
    };
    let sent = take(&mut *bridge, &w, "session/prompt");
    let out = hear(
        &mut *bridge,
        json!({"id":sent["id"],"error":{"code":401}}),
        &w.settings,
    );
    assert!(matches!(
        out.events.as_slice(),
        [Event::Ended(End::Broken(Problem {
            why: Why::LoggedOut,
            ..
        }))]
    ));
}

#[test]
fn edits_require_every_target_in_the_project_even_in_incremental_calls() {
    for (fields, free) in [
        (
            json!({"locations":[{"path":"./src/a"},{"path":"/shop/src/b"}]}),
            true,
        ),
        (json!({"rawInput":{"files":["a",{"file_path":"b"}]}}), true),
        (json!({"rawInput":{"path":"a","command":"ls"}}), false),
        (json!({"rawInput":{"path":"a","commands":["ls"]}}), false),
        (json!({"title":"Bash","rawInput":{"path":"a"}}), false),
        (json!({"toolCallId":"completed"}), false),
        (json!({"toolCallId":"display"}), false),
        (json!({"toolCallId":"json"}), false),
        (json!({"rawInput":{"filePath":"../a"}}), false),
        (json!({"rawInput":{"paths":["a","/shop2/a"]}}), false),
        (json!({"rawInput":{"paths":["a",null]}}), false),
        (json!({"rawInput":{"path":"file:///shop/b"}}), false),
        (json!({"rawInput":{"path":"linked"}}), false),
        (json!({"rawInput":{"path":""}}), false),
        (
            json!({"locations":[{"path":"a"}],"content":[{"type":"diff","path":"../site"}]}),
            false,
        ),
        (
            json!({"locations":[{"path":"a"}],"rawInput":{"file_path":"../site"}}),
            false,
        ),
        (json!({"locations":[{"path":"a"}],"toolCallId":"1"}), false),
        (json!({"toolCallId":"2"}), true),
    ] {
        let (mut bridge, settings) = launch(Access::Edits);
        let msg = message();
        let w = Want {
            settings,
            message: Some(&msg),
            ..Default::default()
        };
        take(&mut *bridge, &w, "session/prompt");
        for (key, path) in [("1", "../site"), ("2", "a")] {
            hear(
                &mut *bridge,
                json!({"method":"session/update","params":{"sessionId":"a","update":{"sessionUpdate":"tool_call","kind":"edit","toolCallId":key,"locations":[{"path":path}]}}}),
                &w.settings,
            );
        }
        hear(
            &mut *bridge,
            json!({"method":"session/update","params":{"sessionId":"a","update":{"sessionUpdate":"tool_call","kind":"edit","toolCallId":"completed","rawInput":{"path":"a"},"status":"completed"}}}),
            &w.settings,
        );
        for key in ["display", "json"] {
            let path = json!({"path":"a"}).to_string();
            let mut u = json!({"sessionUpdate":"tool_call","kind":"edit","toolCallId":key});
            if key == "display" {
                u["content"] = json!([{"type":"content","content":{"type":"text","text":path}}]);
            } else {
                u["rawInput"] = path.into();
            }
            hear(
                &mut *bridge,
                json!({"method":"session/update","params":{"sessionId":"a","update":u}}),
                &w.settings,
            );
        }
        let mut line = ask("a", "edit");
        line["params"]["toolCall"]
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let mut h = Heard::default();
        bridge.heard_in(&line, &w.settings, 1, &mut h, &|path| {
            path != std::path::Path::new("linked")
        });
        if free {
            assert_eq!(
                take(&mut *bridge, &w, "")["result"]["outcome"]["optionId"],
                "y",
                "{fields}"
            );
        } else {
            assert!(matches!(h.events.as_slice(), [Event::Asked(_)]), "{fields}");
        }
    }
}

#[test]
fn full_prefers_once_but_waits_for_plans_and_yields_to_stop() {
    let (mut b, settings) = launch(Access::Full);
    let msg = message();
    let mut w = Want {
        settings,
        message: Some(&msg),
        ..Default::default()
    };
    take(&mut *b, &w, "session/prompt");
    let mut line = ask("a", "execute");
    line["params"]["options"]
        .as_array_mut()
        .unwrap()
        .insert(0, json!({"kind":"allow_always","optionId":"all"}));
    hear(&mut *b, line.clone(), &w.settings);
    assert_eq!(take(&mut *b, &w, "")["result"]["outcome"]["optionId"], "y");
    line["params"]["options"].as_array_mut().unwrap().remove(1);
    hear(&mut *b, line.clone(), &w.settings);
    assert_eq!(
        take(&mut *b, &w, "")["result"]["outcome"]["optionId"],
        "all"
    );
    let mut plan = ask("a", "switch_mode");
    plan["id"] = json!("plan");
    plan["params"]["toolCall"]["rawInput"] = json!({"plan":"Check shop"});
    assert!(
        matches!(hear(&mut *b,plan,&w.settings).events.as_slice(),[Event::Asked(talk::Ask{what:talk::AskWhat::Plan{text},..})] if text=="Check shop")
    );
    hear(&mut *b, line.clone(), &w.settings);
    w.stop = true;
    take(&mut *b, &w, "session/cancel");
    assert_eq!(
        take(&mut *b, &w, "")["result"]["outcome"]["outcome"],
        "cancelled"
    );
    assert_eq!(take(&mut *b, &w, "")["result"]["outcome"]["optionId"], "n");
    hear(&mut *b, line, &w.settings);
    assert_eq!(take(&mut *b, &w, "")["result"]["outcome"]["optionId"], "n");
}

#[test]
fn commands_do_not_offer_an_access_override() {
    let (mut b, s) = launch(Access::Ask);
    let offered=hear(&mut *b,json!({"method":"session/update","params":{"sessionId":"a","update":{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"allow-all"},{"name":"always_approve"},{"name":"/permissions"},{"name":"autopilot"},{"name":" /YOLO "},{"name":"/check"}]}}}),&s).offers.unwrap();
    let allowed = offered.commands.unwrap();
    assert_eq!(allowed.len(), 1);
    assert_eq!(allowed[0].name, "check");
}

#[test]
fn five_question_formats_round_trip_through_saved_requests() {
    let options = json!([{"id":"r","label":"Red"},{"id":"b","label":"Blue"}]);
    let cases = [
        (
            "cursor/ask_question",
            json!({"questions":[{"id":"0","prompt":"Color?","allowMultiple":true,"options":options}]}),
            json!({"outcome":{"outcome":"answered","answers":[{"questionId":"0","selectedOptionIds":["r","b"]}]}}),
        ),
        (
            "_x.ai/ask_user_question",
            json!({"questions":[{"question":"Color?","multiSelect":true,"options":options}]}),
            json!({"outcome":"accepted","answers":{"Color?":["Red","Blue"]},"annotations":{"Color?":{"notes":"custom"}}}),
        ),
        (
            "session/request_permission",
            json!({"toolCall":{"_meta":{"qwenInteractionKind":"user_question","qwenQuestions":[{"question":"Color?","options":options,"multiSelect":true}]}}}),
            json!({"outcome":{"outcome":"selected","optionId":"proceed_once"},"answers":{"0":"Red, Blue, custom"}}),
        ),
        (
            "session/request_permission",
            json!({"toolCall":{"title":"Color?"},"options":[{"kind":"allow_once","name":"Red","optionId":"r"},{"kind":"reject_once","optionId":"__ask_question_skip__"}]}),
            json!({"outcome":{"outcome":"selected","optionId":"r"}}),
        ),
        (
            "elicitation/create",
            json!({"requestedSchema":{"properties":{"0":{"description":"Color?\nRed\nBlue","type":"array","items":{"enum":["Red","Blue"]}},"0_custom":{"type":"string"},"total":{"type":"integer"},"active":{"type":"boolean"},"size":{"type":"number"},"choice":{"oneOf":[{"const":"x","title":"Small"}]}}}}),
            json!({"action":"accept","content":{"0":["Red","Blue"],"0_custom":"custom","total":3,"active":false,"size":2.5,"choice":"x"}}),
        ),
    ];
    for (index, (method, mut params, result)) in cases.into_iter().enumerate() {
        let (mut b, settings) = launch(Access::Full);
        let msg = message();
        let mut w = Want {
            settings,
            message: Some(&msg),
            ..Default::default()
        };
        take(&mut *b, &w, "session/prompt");
        params["sessionId"] = json!("a");
        let line = json!({"id":8,"method":method,"params":params});
        let h = hear(&mut *b, line.clone(), &w.settings);
        assert!(
            matches!(&h.events[..],[Event::Asked(talk::Ask{what:talk::AskWhat::Questions{questions},..})]
                if questions[0].text=="Color?" && questions[0].attachments == matches!(index, 1 | 2 | 4)
                    && questions.iter().skip(1).all(|q| !q.attachments)),
            "{h:?}"
        );
        assert!(hear(&mut *b, line, &w.settings).events.is_empty());
        assert!(b.next(&w).is_empty());
        let mut b = Agent::Acp(Adapter::Cursor).load(b.save()).unwrap();
        let given = BTreeMap::from([
            (
                "0".into(),
                vec!["Red".into(), "Blue".into(), "custom".into()],
            ),
            ("active".into(), vec!["No".into()]),
            ("size".into(), vec!["2.5".into()]),
            ("total".into(), vec!["3".into()]),
            ("choice".into(), vec!["Small".into()]),
        ]);
        let answers = [("8".into(), Answer::Chosen(given))];
        w.answers = &answers;
        let sent = take(&mut *b, &w, "");
        assert_eq!(sent["result"], result, "{method}");
        assert!(b.next(&w).is_empty());
    }
}

#[test]
fn plans_appear_as_completed_steps_without_approving_execution() {
    let (mut b, settings) = launch(Access::Full);
    let msg = message();
    let w = Want {
        settings,
        message: Some(&msg),
        ..Default::default()
    };
    take(&mut *b, &w, "session/prompt");
    for method in ["cursor/create_plan", "_x.ai/exit_plan_mode"] {
        let h = hear(
            &mut *b,
            json!({"method":method,"id":2,"params":{"planContent":"# A"}}),
            &w.settings,
        );
        assert!(
            matches!(&h.events[..],[Event::Step{act:talk::Act::Plan{text},..},Event::StepEnded{..}] if text=="# A")
        );
        let reply = take(&mut *b, &w, "");
        if method.starts_with("cursor") {
            assert_eq!(reply["result"]["outcome"]["outcome"], "accepted");
        } else {
            assert_eq!(reply["result"]["outcome"], "abandoned");
        }
    }
}

#[test]
fn message_boundaries_pictures_notices_retries_and_refusals() {
    let (mut bridge, settings) = launch(Access::Ask);
    let m = message();
    let w = Want {
        settings,
        message: Some(&m),
        ..Default::default()
    };
    let msg = take(&mut *bridge, &w, "session/prompt");
    let mut send = |update: Value| {
        hear(
            &mut *bridge,
            json!({"method":"session/update","params":{"sessionId":"a","update":update}}),
            &w.settings,
        )
        .events
    };
    for (id, words, expected) in [
        ("1", "\n", None),
        ("1", "hi", Some("u1:1")),
        ("", " there", Some("u1:1")),
        ("2", "next", Some("u1:2")),
        ("2", "[MODE_UPDATE] old", None),
    ] {
        let events = send(
            json!({"sessionUpdate":"agent_message_chunk","messageId":id,"content":{"text":words}}),
        );
        if let Some(key) = expected {
            assert!(matches!(&events[..],[Event::Grew{id,..}] if id==key))
        } else {
            assert!(events.is_empty())
        }
    }
    assert!(matches!(
        &send(
            json!({"sessionUpdate":"agent_message_chunk","content":{"text":"[Retry 2/5] 429. Retrying in 4s..."}})
        )[..],
        [Event::Held(talk::Hold::Retry { count: Some(2), detail: Some(detail), .. })] if detail == "429."
    ));
    assert!(
        matches!(&send(json!({"sessionUpdate":"agent_message_chunk","content":{"type":"image","mimeType":"image/png","data":"YQ=="}}))[..],[Event::Step{act:talk::Act::Picture{..},..},Event::StepEnded{pictures,..}] if pictures==&["data:image/png;base64,YQ=="])
    );
    assert!(
        matches!(&send(json!({"sessionUpdate":"notice","message":"n".repeat(900)}))[..],[Event::Note(talk::Note::Warning{text})] if text.chars().count()<=601)
    );
    assert!(matches!(
        &send(json!({"sessionUpdate":"compaction_update","status":"completed"}))[..],
        [Event::Freed, Event::Note(talk::Note::Compacted { .. })]
    ));
    let end = reply(
        &mut *bridge,
        text(&msg, "id"),
        json!({"stopReason":"refusal"}),
        &w.settings,
    );
    assert!(
        matches!(&end.events[..],[Event::Ended(End::Broken(p))] if p.text=="The model refused to answer")
    );
}

#[test]
fn later_tool_output_keeps_the_diff_and_native_tasks_take_priority() {
    let (mut b, settings) = launch(Access::Ask);
    let msg = message();
    let w = Want {
        settings,
        message: Some(&msg),
        ..Default::default()
    };
    take(&mut *b, &w, "session/prompt");
    let mut send = |update: Value| {
        hear(
            &mut *b,
            json!({"method":"session/update","params":{"sessionId":"a","update":update}}),
            &w.settings,
        )
        .events
    };
    send(
        json!({"sessionUpdate":"tool_call","kind":"edit","toolCallId":"1","content":[{"type":"diff","path":"a","oldText":"x","newText":"y"}]}),
    );
    let end = send(
        json!({"sessionUpdate":"tool_call_update","toolCallId":"1","status":"completed","content":[{"type":"content","content":{"text":"ok"}}]}),
    );
    assert!(
        matches!(&end[..],[Event::Step{act:talk::Act::Edit{path},edits,..},Event::StepEnded{out,..}] if path=="a" && edits[0].removed==1 && out=="ok")
    );
    let write = send(
        json!({"sessionUpdate":"tool_call","name":"write_file","toolCallId":"2","rawInput":{"filePath":"b","content":"new"}}),
    );
    assert!(
        matches!(&write[..],[Event::Step{act:talk::Act::Write{path},edits,..}] if path=="b" && edits[0].added==1)
    );
    let list = json!({"sessionUpdate":"tool_call","title":"TodoWrite","toolCallId":"3","rawInput":{"todos":[{"content":"read","status":"completed"}]}});
    assert!(
        matches!(&send(list.clone())[..],[Event::Tasks(t),Event::Step{..}] if t[0].text=="read")
    );
    send(json!({"sessionUpdate":"plan","entries":[{"content":"check"}]}));
    assert!(matches!(&send(list)[..], [Event::Step { .. }]));
}

#[test]
fn permissions_in_every_supported_mode_of_every_acp_profile() {
    let mut count = 0;
    for agent in Agent::ALL {
        let Agent::Acp(adapter) = agent else { continue };
        count += 1;
        let row = adapter.profile();
        if row.modes.iter().any(|w| w.rules) {
            assert_eq!(agent.usual().access, None)
        }
        for access in row.allowed() {
            for (kind, path) in [("edit", "/shop/a"), ("edit", "../site"), ("execute", "a")] {
                let settings = Settings {
                    access: Some(access),
                    ..Default::default()
                };
                let mut b = Acp::fresh(adapter, &Begin::New(String::new()), &settings, "/shop");
                b.active = Some("turn".into());
                b.session = Some("a".into());
                b.access = Some(access);
                let mut line = ask("a", kind);
                line["params"]["toolCall"]["rawInput"] = json!({"path":path});
                let mut h = Heard::default();
                b.heard_in(&line, &settings, 0, &mut h, &|_| true);
                let expected = match access {
                    Access::Full => Some("y"),
                    Access::Edits if path == "/shop/a" => Some("y"),
                    Access::Plan => Some("n"),
                    _ => None,
                };
                let response = b
                    .replies
                    .front()
                    .and_then(|v| v["result"]["outcome"]["optionId"].as_str());
                assert_eq!(response, expected, "{} {kind} {path} {access:?}", row.id);
                assert_eq!(h.events.len(), usize::from(expected.is_none()));
            }
        }
    }
    assert_eq!(count, 14);
}

#[test]
fn an_opening_mode_needs_evidence_and_cannot_grant_more_than_launch_allows() {
    for agent in Agent::ALL {
        let Agent::Acp(adapter) = agent else { continue };
        assert_eq!(
            agent.usual().access,
            (adapter == Adapter::Dsh).then_some(Access::Edits)
        );
    }
    let modes = |adapter: Adapter, mode: &str, allow_all: Option<&str>| {
        let mut b = Acp::fresh(
            adapter,
            &Begin::New(String::new()),
            &Settings::default(),
            "/shop",
        );
        b.offered = Offer::of(&json!({
            "modes": {"currentModeId":mode},
            "configOptions": [{"id":"allow_all","currentValue":allow_all}]
        }));
        b.initial_access()
    };
    assert_eq!(modes(Adapter::Cursor, "plan", None), Some(Access::Plan));
    assert_eq!(modes(Adapter::Cursor, "unknown", None), None);
    assert_eq!(modes(Adapter::Opencode, "plan", None), None);
    assert_eq!(modes(Adapter::Kilo, "code", None), None);
    assert_eq!(modes(Adapter::Dsh, "", None), Some(Access::Edits));
    assert_eq!(modes(Adapter::Grok, "plan", None), None);
    assert_eq!(modes(Adapter::Kimi, "yolo", None), Some(Access::Ask));
    assert_eq!(modes(Adapter::Qwen, "auto-edit", None), Some(Access::Ask));
    let mode = Adapter::Copilot
        .profile()
        .access(Some(Access::Plan))
        .unwrap()
        .mode;
    assert_eq!(modes(Adapter::Copilot, mode, None), None);
    assert_eq!(
        modes(Adapter::Copilot, mode, Some("off")),
        Some(Access::Plan)
    );
}

#[test]
fn leaving_a_plan_changes_the_next_turn_only_and_respects_a_newer_choice() {
    let (mut bridge, settings) = launch(Access::Plan);
    let msg = message();
    let w = Want {
        settings,
        message: Some(&msg),
        ..Default::default()
    };
    take(&mut *bridge, &w, "session/set_mode");
    reply(&mut *bridge, "configure", json!({}), &w.settings);
    take(&mut *bridge, &w, "session/prompt");
    let update = json!({"method":"session/update","params":{"sessionId":"a","update":{
        "sessionUpdate":"current_mode_update","currentModeId":"agent"
    }}});
    let changed = Settings {
        access: Some(Access::Edits),
        ..Default::default()
    };
    assert_eq!(hear(&mut *bridge, update.clone(), &changed).access, None);
    assert_eq!(
        hear(&mut *bridge, update, &w.settings).access,
        Some(Access::Ask)
    );
    hear(&mut *bridge, ask("a", "execute"), &w.settings);
    assert_eq!(
        take(&mut *bridge, &w, "")["result"]["outcome"]["optionId"],
        "n"
    );
}

#[test]
fn the_next_prompt_can_change_and_restore_the_opening_model_effort_and_mode() {
    let first = message();
    let mut second = first.clone();
    second.id = "u2".into();
    let mut third = first.clone();
    third.id = "u3".into();
    let w = Want {
        message: Some(&first),
        ..Default::default()
    };
    let (_, mut b) = Acp::begin(
        Adapter::Cursor,
        &Begin::New("new".into()),
        &w.settings,
        "/shop",
    );
    take(&mut *b, &w, "initialize");
    reply(&mut *b, "hello", json!({"protocolVersion":1}), &w.settings);
    take(&mut *b, &w, "session/new");
    let opening = reply(
        &mut *b,
        "open",
        json!({
            "sessionId":"a",
            "modes":{"currentModeId":"plan","availableModes":[{"id":"agent"},{"id":"plan"}]},
            "models":{"currentModelId":"small","availableModels":[{"modelId":"small","name":"Small","description":"Quick replies"},{"modelId":"big"}]},
            "configOptions":[{"id":"thinking","currentValue":"low","options":[{"value":"low"},{"value":"high"}]}]
        }),
        &w.settings,
    );
    let offered = opening.offers.unwrap();
    assert_eq!(offered.models[0].name, "Small");
    assert_eq!(offered.models[0].about, "Quick replies");
    assert_eq!(offered.models[0].efforts, ["low", "high"]);
    let initial = offered.initial.unwrap();
    assert_eq!(initial.access, Some(Access::Plan));
    assert_eq!(initial.model.as_deref(), Some("small"));
    assert_eq!(initial.effort.as_deref(), Some("low"));
    let first = take(&mut *b, &w, "session/prompt");
    let mut next = Want {
        message: Some(&second),
        settings: Settings {
            access: Some(Access::Edits),
            model: Some("big".into()),
            effort: Some("high".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(b.next(&next).is_empty());
    hear(&mut *b, ask("a", "execute"), &next.settings);
    assert_eq!(
        take(&mut *b, &next, "")["result"]["outcome"]["optionId"],
        "n"
    );
    reply(
        &mut *b,
        text(&first, "id"),
        json!({"stopReason":"end_turn"}),
        &next.settings,
    );

    for (mode, model, effort) in [("agent", "big", "high"), ("plan", "small", "low")] {
        assert!(!b.needs_restart(&next.settings));
        for (method, key, value) in [
            ("session/set_mode", "modeId", mode),
            ("session/set_model", "modelId", model),
            ("session/set_config_option", "value", effort),
        ] {
            let line = take(&mut *b, &next, method);
            assert_eq!(line["params"]["sessionId"], "a");
            assert_eq!(line["params"][key], value);
            let confirmed = reply(&mut *b, "configure", json!({}), &next.settings);
            assert_eq!(confirmed.offers.unwrap().initial.as_ref(), Some(&initial));
        }
        let prompt = take(&mut *b, &next, "session/prompt");
        assert_eq!(prompt["params"]["sessionId"], "a");
        next.settings = Settings::default();
        next.message = Some(&third);
        assert!(b.next(&next).is_empty());
        reply(
            &mut *b,
            text(&prompt, "id"),
            json!({"stopReason":"end_turn"}),
            &next.settings,
        );
        b = Agent::Acp(Adapter::Cursor).load(b.save()).unwrap();
    }
}

#[test]
fn agent_mode_notifications_never_upgrade_the_active_turn() {
    let (mut bridge, settings) = launch(Access::Edits);
    let msg = message();
    let w = Want {
        settings,
        message: Some(&msg),
        ..Default::default()
    };
    take(&mut *bridge, &w, "session/prompt");
    for (mode, access) in [
        ("agent", None),
        ("other", None),
        ("plan", Some(Access::Plan)),
    ] {
        let update = json!({"sessionUpdate":"current_mode_update","currentModeId":mode});
        let h = hear(
            &mut *bridge,
            json!({"method":"session/update","params":{"sessionId":"a","update":update}}),
            &w.settings,
        );
        assert_eq!(h.access, access);
    }
    hear(&mut *bridge, ask("a", "execute"), &w.settings);
    assert_eq!(
        take(&mut *bridge, &w, "")["result"]["outcome"]["optionId"],
        "n"
    );
}

#[test]
fn permission_options_keep_provider_labels_and_wire_ids() {
    let (mut b, settings) = launch(Access::Ask);
    let msg = message();
    let w = Want {
        settings,
        message: Some(&msg),
        ..Default::default()
    };
    take(&mut *b, &w, "session/prompt");
    let mut line = ask("a", "execute");
    let options = line["params"]["options"].as_array_mut().unwrap();
    options
        .push(json!({"kind":"allow_always","name":"Allow in this session","optionId":"session"}));
    let one = hear(&mut *b, line.clone(), &w.settings);
    assert!(
        matches!(&one.events[..],[Event::Asked(talk::Ask{what:talk::AskWhat::Leave{always:Some(grants),..},..})] if matches!(&grants[0].what,talk::Granted::Rule(r) if r=="Allow in this session"))
    );
    line["id"] = json!(13);
    line["params"]["options"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind":"allow_always","name":"Project","optionId":"local"}));
    let many = hear(&mut *b, line.clone(), &w.settings);
    assert!(
        matches!(&many.events[..],[Event::Asked(talk::Ask{what:talk::AskWhat::Leave{choices,..},..})] if choices.last().unwrap().1=="Project")
    );
    let choose = |id: &str| {
        Acp::decide(
            &line,
            &Answer::Chosen([("permission".into(), vec![id.into()])].into()),
        )
    };
    assert_eq!(choose("local")["result"]["outcome"]["optionId"], "local");
    assert_eq!(choose("other")["result"]["outcome"]["outcome"], "cancelled");
}

#[test]
fn placeholder_titles_json_arguments_model_changes_and_limits() {
    for reason in ["max_tokens", "max_turn_requests"] {
        let (mut bridge, settings) = launch(Access::Ask);
        let msg = message();
        let w = Want {
            settings,
            message: Some(&msg),
            ..Default::default()
        };
        let prompt = take(&mut *bridge, &w, "session/prompt");
        let mut send = |update: Value| {
            hear(
                &mut *bridge,
                json!({"method":"session/update","params":{"sessionId":"a","update":update}}),
                &w.settings,
            )
        };
        assert!(
            send(json!({"sessionUpdate":"session_info_update","title":"Shop <about-this"}))
                .events
                .iter()
                .any(|e| matches!(e,Event::Title(s) if s=="Shop"))
        );
        for title in [
            "Untitled",
            "New session 1",
            "New Chat",
            "<earlier-conversation> old words",
        ] {
            assert!(
                send(json!({"sessionUpdate":"session_info_update","title":title}))
                    .events
                    .is_empty()
            );
        }
        assert!(
            matches!(&send(json!({"sessionUpdate":"session_info_update","title":"About shop"})).events[..],[Event::Title(s)] if s=="About shop")
        );
        let cmd = json!({"command":"ls -la"}).to_string();
        let tool = send(
            json!({"sessionUpdate":"tool_call","kind":"execute","toolCallId":"a","content":[{"type":"content","content":{"text":cmd}}]}),
        );
        assert!(
            matches!(&tool.events[..],[Event::Step{act:talk::Act::Run{command,..},..}] if command=="ls -la")
        );
        let changed = send(
            json!({"sessionUpdate":"config_option_update","configOptions":[{"id":"model","currentValue":"new","options":[{"value":"new"}]}]}),
        );
        assert_eq!(changed.model.as_deref(), Some("new"));
        let h = reply(
            &mut *bridge,
            text(&prompt, "id"),
            json!({"stopReason":reason}),
            &w.settings,
        );
        let note = if reason == "max_tokens" {
            talk::Note::AnswerLimit
        } else {
            talk::Note::StepLimit
        };
        assert_eq!(
            h.events,
            [Event::Note(note), Event::Ended(End::Done), Event::Rests]
        );
    }
}

#[test]
fn unavailable_modes_are_refused_unless_full_can_answer_locally() {
    for (access, ok) in [(Access::Plan, false), (Access::Full, true)] {
        let settings = Settings {
            access: Some(access),
            ..Default::default()
        };
        let (_, mut b) = Acp::begin(
            Adapter::Cursor,
            &Begin::New("new".into()),
            &settings,
            "/shop",
        );
        take(&mut *b, &Want::default(), "initialize");
        reply(&mut *b, "hello", json!({"protocolVersion":1}), &settings);
        take(&mut *b, &Want::default(), "session/new");
        let h = reply(&mut *b, "open", json!({"sessionId":"a"}), &settings);
        let msg = message();
        let w = Want {
            settings,
            message: Some(&msg),
            ..Default::default()
        };
        assert_eq!(b.next(&w).is_empty(), !ok);
        if !ok {
            assert!(
                h.events
                    .iter()
                    .any(|e| matches!(e,Event::Refused(p) if p.text.contains("mode plan")))
            );
        }
    }
}

#[test]
fn a_fork_never_sends_to_the_original_or_a_later_revision() {
    let want = Want::default();
    for case in [
        "reused",
        "no-id",
        "changed",
        "forgotten",
        "rejected",
        "same-new",
    ] {
        let start = Begin::Copy {
            from: "shop".into(),
            session: "site".into(),
            at: None,
        };
        let (_, mut b) = Acp::begin(Adapter::Cursor, &start, &want.settings, "/shop");
        take(&mut *b, &want, "initialize");
        reply(
            &mut *b,
            "hello",
            json!({"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"fork":{}}}}),
            &want.settings,
        );
        let fork = take(&mut *b, &want, "session/fork");
        assert_eq!(
            fork["params"],
            json!({"sessionId":"shop","cwd":"/shop","mcpServers":[]})
        );
        if case == "changed" {
            b.source_advanced("u2");
            b = Agent::Acp(Adapter::Cursor).load(b.save()).unwrap();
        }
        let result = match case {
            "changed" => json!({"sessionId":"late"}),
            "no-id" => json!({}),
            _ => json!({"sessionId":"shop"}),
        };
        let heard = match case {
            "forgotten" => hear(
                &mut *b,
                json!({"id":"open","error":{"code":-32602,"message":"Session not found"}}),
                &want.settings,
            ),
            "rejected" => hear(
                &mut *b,
                json!({"id":"open","error":{"code":401,"message":"Log in"}}),
                &want.settings,
            ),
            _ => reply(&mut *b, "open", result, &want.settings),
        };
        if case == "rejected" {
            assert!(
                matches!(heard.events.as_slice(), [Event::Refused(fault)] if fault.why == Why::LoggedOut)
            );
            assert!(b.stuck());
            continue;
        }
        assert!(!heard.retell && heard.events.is_empty(), "{case}");
        let fresh = take(&mut *b, &want, "session/new");
        assert!(fresh["params"].get("sessionId").is_none());
        let next = if case == "same-new" { "shop" } else { "site" };
        let out = reply(
            &mut *b,
            "open",
            json!({"sessionId":next,"modes":{"currentModeId":"agent","availableModes":[{"id":"agent"}]}}),
            &want.settings,
        );
        if case == "same-new" {
            assert!(b.stuck() && matches!(out.events.as_slice(), [Event::Refused(_)]));
        } else {
            assert!(
                out.retell && matches!(out.events.as_slice(), [Event::Session(s)] if s=="site"),
                "{case}: {} {:?}",
                out.retell,
                out.events
            );
        }
    }
}

#[test]
fn replacing_a_missing_session_never_replays_a_failed_prompt_or_login() {
    fn resume(capabilities: Value) -> Box<dyn Bridge> {
        let start = Begin::Resume {
            session: "shop".into(),
            at: None,
        };
        let (_, mut b) = Acp::begin(Adapter::Cursor, &start, &Settings::default(), "/shop");
        take(&mut *b, &Want::default(), "initialize");
        reply(
            &mut *b,
            "hello",
            json!({"protocolVersion":1,"agentCapabilities":capabilities}),
            &Settings::default(),
        );
        b
    }
    let w = Want::default();
    for capabilities in [
        json!({}),
        json!({"loadSession":true}),
        json!({"sessionCapabilities":{"resume":{}}}),
    ] {
        let mut b = resume(capabilities.clone());
        if capabilities != json!({}) {
            let method = if capabilities["loadSession"] == true {
                "session/load"
            } else {
                "session/resume"
            };
            let open = take(&mut *b, &w, method);
            assert_eq!(open["params"]["sessionId"], "shop");
            let lost = hear(
                &mut *b,
                json!({"id":"open","error":{"code":-32602,"message":"Session not found"}}),
                &w.settings,
            );
            assert!(lost.events.is_empty());
        }
        let mut b = Agent::Acp(Adapter::Cursor).load(b.save()).unwrap();
        let new = take(&mut *b, &w, "session/new");
        assert!(new["params"].get("sessionId").is_none());
        let mut bad = Agent::Acp(Adapter::Cursor).load(b.save()).unwrap();
        let refused = reply(&mut *bad, "open", json!({}), &w.settings);
        assert!(bad.stuck() && !refused.retell);
        let fresh = reply(
            &mut *b,
            "open",
            json!({"sessionId":"site","modes":{"currentModeId":"agent","availableModes":[{"id":"agent"},{"id":"plan"}]}}),
            &w.settings,
        );
        assert!(
            fresh.retell && matches!(&fresh.events[..],[Event::Session(s)] if s=="site"),
            "{fresh:?}"
        );
        let m = message();
        let prompt = take(
            &mut *b,
            &Want {
                message: Some(&m),
                ..Default::default()
            },
            "session/prompt",
        );
        let fault = hear(
            &mut *b,
            json!({"id":prompt["id"],"error":{"message":"Session not found"}}),
            &w.settings,
        );
        assert!(
            !fault.retell
                && fault
                    .events
                    .iter()
                    .any(|e| matches!(e, Event::Ended(End::Broken(_))))
        );
    }
    for error in [
        json!({"code":-32000,"message":"Session not found"}),
        json!({"code":429,"message":"Session not found"}),
        json!({"message":"Session not found: permission denied"}),
        json!({"message":"Timed out"}),
        json!({"message":"Agent exited"}),
    ] {
        let mut b = resume(json!({"loadSession":true}));
        take(&mut *b, &w, "session/load");
        let failure = hear(&mut *b, json!({"id":"open","error":error}), &w.settings);
        assert!(b.stuck() && !failure.retell && matches!(&failure.events[..], [Event::Refused(_)]));
        assert!(b.next(&w).is_empty());
    }
}

#[test]
fn the_agent_table_controls_lookup_launch_and_saved_ids() {
    assert_eq!(
        Agent::ALL.map(|agent| agent.id()),
        [
            "claude", "codex", "opencode", "kimi", "dsh", "qwen", "gemini", "copilot", "cursor",
            "grok", "goose", "kilo", "omp", "droid", "auggie", "cline"
        ]
    );
    assert!(Agent::find("shop").is_none());
    let mut ids = std::collections::BTreeSet::new();
    assert!(Agent::find("unknown").is_none());
    assert_eq!(Agent::ALL.len(), ROWS.len() + 2);
    for profile in ROWS {
        assert!(ids.insert(profile.id));
        let agent = Agent::find(profile.id).unwrap();
        let Agent::Acp(adapter) = agent else { panic!() };
        assert_eq!(adapter.profile().bin, profile.bin);
        assert_eq!(serde_json::to_value(adapter).unwrap(), profile.id);
        assert_eq!(
            serde_json::from_value::<Adapter>(json!(profile.id)).unwrap(),
            adapter
        );
        assert!(!profile.bin.is_empty() && !profile.name.is_empty() && !profile.modes.is_empty());
        assert_eq!(profile.allowed().len(), profile.modes.len());
        assert!(!profile.install.is_empty() && profile.site.starts_with("https://"));
        assert!(profile.dirs.iter().any(|d| d.starts_with("~/")));
        if !profile.again.is_empty() {
            assert_eq!(
                profile
                    .again
                    .iter()
                    .filter(|arg| arg.contains("{}"))
                    .count(),
                1
            );
        }
    }
}

#[test]
fn images_are_only_sent_to_an_agent_that_accepts_them() {
    for images in [false, true] {
        let (mut bridge, settings) = with_images(Access::Ask, images);
        let mut m = message();
        m.files = vec!["/shop/cart.png".into()];
        let want = Want {
            settings,
            message: Some(&m),
            pictures: vec![Picture {
                media: "image/png".into(),
                data: "YQ==".into(),
            }],
            ..Default::default()
        };
        let sent = take(&mut *bridge, &want, "session/prompt");
        let blocks = sent["params"]["prompt"].as_array().unwrap();
        assert!(
            blocks[0]["text"]
                .as_str()
                .unwrap()
                .contains("/shop/cart.png")
        );
        assert_eq!(blocks.len(), if images { 2 } else { 1 });
        if images {
            assert_eq!(blocks[1]["type"], "image");
        }
    }
}

#[test]
fn shell_output_keeps_real_json_and_discards_only_protocol_wrappers() {
    let (mut bridge, settings) = launch(Access::Ask);
    let msg = message();
    let w = Want {
        settings,
        message: Some(&msg),
        ..Default::default()
    };
    take(&mut *bridge, &w, "session/prompt");
    let mut send = |update: Value| {
        hear(
            &mut *bridge,
            json!({"method":"session/update","params":{"sessionId":"a","update":update}}),
            &w.settings,
        )
        .events
    };
    let said = |s: &str| json!({"type":"content","content":{"type":"text","text":s}});
    send(
        json!({"sessionUpdate":"tool_call","kind":"execute","toolCallId":"1","content":[said("{\"command\":")]}),
    );
    let image =
        json!({"type":"content","content":{"type":"image","mimeType":"image/png","data":"YQ=="}});
    for (id, mut details, expected, pictures) in [
        ("1", json!({"rawOutput":{"stdout":"ready  "}}), "ready", 0),
        (
            "2",
            json!({"rawInput":{"command":"ls"},"content":[said("$ ls"),said("[current working directory /shop]"),said("a   \r\n  b \n<shellId: 7>")]}),
            "a\n  b",
            0,
        ),
        (
            "3",
            json!({"rawOutput":{"type":"shell_result","output":"ok"},"content":[said("For the agent")]}),
            "ok",
            0,
        ),
        (
            "4",
            json!({"content":[said("{\"total\":1}")]}),
            "{\"total\":1}",
            0,
        ),
        ("5", json!({"content":vec![image;10]}), "", 8),
        (
            "6",
            json!({"kind":"read","locations":[{"path":"logo.png"}]}),
            "",
            1,
        ),
        (
            "7",
            json!({"rawOutput":{"error":"gone"},"kind":"read","locations":[{"path":"missing.png"}]}),
            "gone",
            0,
        ),
    ] {
        details["sessionUpdate"] = json!("tool_call_update");
        details["toolCallId"] = json!(id);
        details["status"] = json!(if id == "7" { "failed" } else { "completed" });
        let events = send(details);
        let Some(Event::StepEnded {
            out,
            pictures: images,
            ..
        }) = events.last()
        else {
            panic!("{events:?}")
        };
        assert_eq!(out, expected, "{id}");
        assert_eq!(images.len(), pictures, "{id}");
        if id == "6" {
            assert_eq!(images, &["/shop/logo.png"]);
        }
    }
}

mod calls;

#[test]
fn goal_reports_require_the_matching_session_and_dialect_and_grant_no_controls() {
    use talk::goal::Status;
    let settings = Settings::default();
    let launch = |agent| {
        let mut b = Acp::fresh(agent, &Begin::New("new".into()), &settings, "/shop");
        b.session = Some("shop".into());
        b
    };
    let mut open = launch(Adapter::Opencode);
    let mut grok = launch(Adapter::Grok);
    let mut cursor = launch(Adapter::Cursor);
    let update = |b: &mut Acp, session: &str, value: Value| {
        hear(
            b,
            json!({"method":"session/update","params":{"sessionId":session,"update":value}}),
            &settings,
        )
        .events
    };
    let meta =
        |goal: Value| json!({"sessionUpdate":"session_info_update","_meta":{"opencode/goal":goal}});
    let info = meta(json!({"id":"g","objective":"check shop","status":"paused"}));
    assert!(
        matches!(update(&mut open,"shop",info.clone()).as_slice(),[Event::Goal(Some(g))] if g.status==Status::Paused && g.tokens.is_none())
    );
    for other in [&mut grok, &mut cursor] {
        assert!(update(other, "shop", info.clone()).is_empty());
    }
    assert!(update(&mut open, "other", meta(Value::Null)).is_empty());
    assert!(matches!(
        update(&mut open, "shop", meta(Value::Null)).as_slice(),
        [Event::Goal(None)]
    ));
    let event = |status: &str| {
        json!({"sessionUpdate":"goal_updated","goal_id":"shop-1","objective":"check shop",
        "status":status,"elapsed_ms":12500,"tokens_used":70,"token_budget":900})
    };
    assert!(
        matches!(update(&mut grok,"shop",event("user_paused")).as_slice(),
        [Event::Goal(Some(g))] if g.status==Status::Paused && g.seconds==Some(12) && g.tokens==Some(70) && g.budget==Some(900))
    );
    assert!(update(&mut grok, "shop", event("oops")).is_empty());
    assert!(update(&mut grok, "other", event("active")).is_empty());
    for agent in [&open, &grok, &cursor] {
        assert!(agent.goal_controls("shop", &settings).is_none());
        assert!(agent.goal_request(&talk::goal::Action::Resume).is_none());
    }
}

#[test]
fn only_the_matching_complete_prompt_can_release_a_follow_up() {
    for reason in [
        "end_turn",
        "max_tokens",
        "max_turn_requests",
        "refusal",
        "cancelled",
        "other",
    ] {
        let (mut bridge, settings) = launch(Access::Ask);
        let message = message();
        let want = Want {
            settings,
            message: Some(&message),
            ..Default::default()
        };
        let request = take(&mut *bridge, &want, "session/prompt");
        let done = json!({"stopReason":reason});
        let old = reply(&mut *bridge, "prompt:old", done.clone(), &want.settings);
        assert!(old.events.is_empty() && !old.confirmed_end);
        let id = text(&request, "id");
        let end = reply(&mut *bridge, id, done.clone(), &want.settings);
        assert_eq!(end.confirmed_end, reason == "end_turn");
        let replay = reply(&mut *bridge, id, done, &want.settings);
        assert!(replay.events.is_empty() && !replay.confirmed_end);
    }
}
