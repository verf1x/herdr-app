use super::*;

fn cursor_owner(terminal: bool) -> Option<std::fs::File> {
    let file = match std::fs::File::options()
        .read(true)
        .write(true)
        .open(home().join("cursor-owner.lock"))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => panic!("cannot open the test ownership lock: {error}"),
    };
    let role = if terminal { "terminal" } else { "chat" };
    add(
        &home().join("cursor-owners"),
        &format!("{role} {}", std::process::id()),
    );
    file.try_lock().expect("two Cursor owners ran at once");
    Some(file)
}

pub fn run(row: &agents::AcpRow) {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let setup = std::fs::read_to_string(home().join("acp-environment")).ok();
    if args == ["--version"] {
        let version = setup.as_deref().unwrap_or("2.0.0");
        println!("OpenCode {version}");
        return;
    }
    let terminal = row.id == "cursor" && args == ["--resume", "shop"];
    // The guard owns the lock until this process leaves either path.
    let ownership = if row.id == "cursor"
        && (terminal || std::env::var_os("HERDR_NATIVE_CHAT").is_some())
    {
        cursor_owner(terminal)
    } else {
        None
    };
    if terminal {
        if ownership.is_some() {
            std::fs::write(home().join("cli-pid"), std::process::id().to_string()).unwrap();
        }
        std::fs::write(home().join("cli-open"), "shop").unwrap();
        let _ = std::io::stdin().read_line(&mut String::new());
        std::fs::write(home().join("cli-returned"), "shop").unwrap();
        return;
    }
    assert_eq!(args, row.args);
    assert!(std::env::var_os("HERDR_ACP_RULES").is_none());
    for name in row.unset {
        assert!(std::env::var_os(name).is_none());
    }
    for (name, value) in row.env {
        if *name != "KILO_PERMISSION" {
            assert_eq!(std::env::var(name).unwrap(), *value);
        }
    }
    if row.id == "opencode" {
        // OpenCode handles plans itself. An asking build gets explicit
        // rules because its default mode is also used for full access.
        let config = std::env::var("OPENCODE_CONFIG_CONTENT");
        if home().join("profile").is_file() && std::env::var_os("HERDR_NATIVE_CHAT").is_some() {
            add(
                &home().join("rules"),
                if config.is_ok() { "ask" } else { "default" },
            );
        }
        if let Ok(config) = config {
            let cfg: Value = serde_json::from_str(&config).unwrap();
            if let Some(version) = setup {
                assert_eq!(cfg["model"], "shop");
                let rules = cfg["permissions"].as_array().unwrap();
                assert_eq!(
                    rules[0],
                    json!({"action":"read","effect":"allow","resource":"work"})
                );
                let legacy = std::env::var("OPENCODE_PERMISSION").ok();
                if version.starts_with("1.") {
                    assert_eq!(rules.len(), 1);
                    let policy: Value = serde_json::from_str(&legacy.unwrap()).unwrap();
                    assert_eq!(policy, json!({"edit":"ask","bash":"ask"}));
                } else {
                    assert!(legacy.is_none());
                    assert_eq!(
                        rules[1..],
                        [
                            json!({"action":"shell","resource":"*","effect":"ask"}),
                            json!({"action":"edit","resource":"*","effect":"ask"}),
                        ]
                    );
                }
            } else {
                assert_eq!(cfg["permissions"][1]["effect"], "ask");
            }
        } else {
            assert!(home().join("profile").is_file());
        }
    }
    if row.id == "kilo" {
        let cfg: Value = serde_json::from_str(&std::env::var("KILO_PERMISSION").unwrap()).unwrap();
        assert_eq!(cfg["bash"], "ask");
        assert_eq!(cfg["question"], "deny");
    }

    // Restrict the fixture to one advertised interface at a time.
    // Other tests deliberately offer both generations together.
    let restrict = std::fs::read_to_string(home().join("profile")).ok();
    let profile = restrict.as_deref().filter(|id| *id == row.id);
    let mut pending = Value::Null;
    let reply = |id: &Value, result: Value| out(json!({"jsonrpc":"2.0","id":id,"result":result}));
    let replaced = home().join("missing-session").exists();
    let override_id = std::fs::read_to_string(home().join("session-id")).ok();
    let session = override_id
        .as_deref()
        .unwrap_or(if replaced { "site" } else { "shop" });
    let done = |id: &Value, words: &str| {
        out(
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":format!("Done: {words}")}}}}),
        );
        reply(id, json!({"stopReason":"end_turn"}));
    };
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let v: Value = serde_json::from_str(&line).unwrap();
        block_setup(&v);
        if std::env::var_os("HERDR_NATIVE_CHAT").is_some() {
            match v["method"].as_str() {
                Some("initialize") => {
                    add(&home().join("greetings"), &std::process::id().to_string())
                }
                Some(
                    method @ ("session/new" | "session/load" | "session/resume" | "session/fork"),
                ) => add(&home().join("chat-opens"), method),
                _ => {}
            }
        }
        let p = &v["params"];
        let id = &v["id"];
        match v["method"].as_str().unwrap_or("") {
            "initialize" => {
                let mut hello = json!({"protocolVersion":1,"agentInfo":{"version":row.from},"agentCapabilities":{"loadSession":true,"sessionCapabilities":{"list":{},"close":{}},"promptCapabilities":{"image":true}}});

                match profile {
                    Some("opencode") => {
                        hello["agentCapabilities"]["sessionCapabilities"] =
                            json!({"list":{},"resume":{},"fork":{},"delete":{}});
                        hello["_meta"] = json!({"steering":{"supported":true}});
                    }
                    Some("gemini") => hello["agentCapabilities"]["sessionCapabilities"] = json!({}),
                    Some("dsh") => {
                        hello["agentCapabilities"] = json!({"loadSession":false,"sessionCapabilities":{"list":{},"resume":{}},"promptCapabilities":{"image":false}})
                    }
                    _ => {}
                }
                if home().join("steering").is_file() {
                    hello["_meta"] = json!({"steering":{"supported":true}});
                }
                if home().join("forks").is_file() {
                    hello["agentCapabilities"]["sessionCapabilities"]["fork"] = json!({});
                }
                reply(id, hello);
            }
            "session/list" => {
                if p["cursor"].is_null() && home().join("hold-list").exists() {
                    add(&home().join("list-attempts"), "asked");
                    for _ in 0..500 {
                        if !home().join("hold-list").exists() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
                let folder = home().parent().unwrap().join("work");
                if home().join("long-list").exists() {
                    let cursor = p["cursor"].as_str().unwrap_or("first");
                    add(&home().join("list-pages"), cursor);
                    let ids = match cursor {
                        "first" => 0..250,
                        "second" => 249..530,
                        _ => 530..550,
                    };
                    let private = std::env::current_dir().unwrap();
                    let mut sessions = vec![
                        json!({"sessionId":"helper","cwd":private,"title":"catalogue-private"}),
                        json!({"sessionId":"alias","cwd":private.join("."),"title":"catalogue-alias"}),
                    ];
                    for n in ids {
                        sessions.push(json!({"sessionId":format!("shop-{n:04}"),"cwd":folder,
                            "title":format!("catalogue-{n:04}"),"updatedAt":1700000000000u64 + n}));
                    }
                    reply(
                        id,
                        json!({"sessions":sessions,"nextCursor":if cursor == "first" { "second" } else { "third" }}),
                    );
                } else if !home().join("past-shop").exists() {
                    reply(id, json!({"sessions":[]}));
                } else if p["cursor"] == "page-two" {
                    reply(
                        id,
                        json!({"sessions":[{"sessionId":"shop","cwd":folder,"title":"Blue buttons","updatedAt":"2026-03-01T10:01:00Z"}]}),
                    );
                } else {
                    reply(
                        id,
                        json!({"sessions":[{"sessionId":"private","cwd":std::env::current_dir().unwrap(),"title":"Blue helper"}],"nextCursor":"page-two"}),
                    );
                }
            }
            "session/close" => reply(id, json!({})),
            "session/new" if home().join("needs-login").is_file() => {
                out(
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"login required"}}),
                );
            }
            "session/new" | "session/load" | "session/resume" | "session/fork" => {
                if v["method"] == "session/resume" {
                    assert!(matches!(profile, Some("opencode" | "dsh")));
                    assert_eq!(p["sessionId"], "shop");
                }
                if v["method"] == "session/fork" {
                    assert_eq!(p["sessionId"], "shop");
                    assert!(home().join("forks").is_file());
                }
                if v["method"] == "session/load" {
                    assert_eq!(p["sessionId"], "shop");
                    if profile == Some("gemini") {
                        out(
                            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"shop","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Done: shop"}}}}),
                        );
                    }
                    if replaced {
                        add(&home().join("opens"), "session/load");
                        out(
                            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":"Session not found"}}),
                        );
                        continue;
                    }
                    if home().join("cli-returned").exists() {
                        for (kind, words) in [
                            ("user_message_chunk", "first"),
                            ("agent_message_chunk", "Old copy"),
                            ("user_message_chunk", "first"),
                            ("agent_message_chunk", "Terminal reply"),
                        ] {
                            out(
                                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"shop","update":{"sessionUpdate":kind,"content":{"type":"text","text":words}}}}),
                            );
                        }
                    } else if home().join("past-shop").exists() {
                        for (session, kind, words) in [
                            ("shop", "user_message_chunk", "Paint "),
                            ("shop", "user_message_chunk", "it"),
                            ("other", "agent_message_chunk", "hidden"),
                            ("shop", "agent_message_chunk", "Blue"),
                        ] {
                            out(
                                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":kind,"content":{"type":"text","text":words}}}}),
                            );
                        }
                    }
                }
                let catalogue = std::env::current_dir()
                    .unwrap()
                    .ends_with(format!("catalogues/{}", row.id));
                if catalogue {
                    std::fs::write(home().join("probe-pid"), std::process::id().to_string())
                        .unwrap();
                    add(&home().join("probes"), row.id);
                    let hold = home().join("hold-catalogue");
                    for _ in 0..1000 {
                        if !hold.exists() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                } else {
                    started();
                    add(&home().join("opens"), v["method"].as_str().unwrap());
                    if profile == Some("dsh") {
                        add(
                            &home().join("sandboxes"),
                            &std::env::var("DSH_PERMISSION_MODE").unwrap(),
                        );
                    }
                }
                let modes = row
                    .modes
                    .iter()
                    .filter(|w| !w.mode.is_empty())
                    .map(|w| json!({"id":w.mode}))
                    .collect::<Vec<_>>();
                let mut offer = json!({"sessionId":session});
                if matches!(profile, None | Some("gemini")) {
                    offer["modes"] =
                        json!({"currentModeId":row.modes[0].mode,"availableModes":modes});
                    if !home().join("no-models").exists() {
                        offer["models"] = json!({"currentModelId":"small","availableModels":[{"modelId":"small","name":"Small"},{"modelId":"big","name":"Big"}]});
                    }
                }
                match profile {
                    None => {
                        offer["configOptions"] = json!([{"id":"allow_all","currentValue":"off","options":[{"value":"off"},{"value":"on"}]},{"id":"effort","currentValue":"low","options":[{"value":"low"},{"value":"medium"}]}])
                    }
                    Some("opencode") => {
                        offer["configOptions"] = json!([
                            {"id":"size","category":"model","type":"select","currentValue":"small","options":[{"value":"small","name":"Small"},{"value":"big","name":"Big"}]},
                            {"id":"work","category":"mode","type":"select","currentValue":"build","options":[{"value":"build","name":"Build"},{"value":"plan","name":"Plan"}]}
                        ])
                    }
                    _ => {}
                }
                reply(id, offer);
                if catalogue {
                    out(
                        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"shop","update":{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"check"},{"name":"yolo"}]}}}),
                    );
                }
            }
            "session/set_model" | "session/set_mode" | "session/set_config_option" => {
                add(&home().join("settings"), &line);
                if profile.is_none() && v["method"] == "session/set_model" {
                    let efforts = if p["modelId"] == "big" {
                        json!([{"value":"high"}])
                    } else {
                        json!([{"value":"low"},{"value":"medium"}])
                    };
                    reply(
                        id,
                        json!({"configOptions":[{"id":"allow_all","currentValue":"off","options":[{"value":"off"},{"value":"on"}]},{"id":"effort","currentValue":efforts[0]["value"],"options":efforts}]}),
                    );
                } else {
                    reply(id, json!({}));
                }
            }
            "_session/steering" => {
                assert!(profile == Some("opencode") || home().join("steering").is_file());
                assert_eq!(p["sessionId"], session);
                let words = p["prompt"][0]["text"].as_str().unwrap();
                add(&home().join("steered"), words);
                match words.lines().next().unwrap_or("") {
                    "lost" => {}
                    "refuse" => out(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"busy"}}),
                    ),
                    "early" => {
                        reply(id, json!({"outcome":"promptRequired"}));
                        done(&pending, "first");
                    }
                    "late" => {
                        done(&pending, "first");
                        reply(id, json!({"outcome":"promptRequired"}));
                    }
                    "bad" => reply(id, json!({"outcome":"unknown"})),
                    "fail main" | "end limit" => {
                        reply(id, json!({"outcome":"injected"}));
                        if words == "fail main" {
                            reply(&pending, json!({"stopReason":"refusal"}));
                        } else {
                            out(
                                json!({"jsonrpc":"2.0","id":pending,"error":{"code":429,"message":"Rate limit"}}),
                            );
                        }
                    }
                    _ => {
                        reply(id, json!({"outcome":"injected"}));
                        if words == "finish" {
                            done(&pending, "together");
                        }
                    }
                }
            }
            "session/prompt" => {
                record_attachments(&p["prompt"]);
                assert_eq!(p["sessionId"], session);
                let mut blocks = p["prompt"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|b| b["text"].as_str());
                let mut words = blocks.next_back().unwrap();
                if p["_meta"]["herdr.dev/guides"] == true {
                    add(&home().join("guides"), &words.replace('\n', " "));
                    words = blocks.next_back().unwrap();
                }
                if let Some(before) = blocks.next() {
                    std::fs::write(home().join("retelling"), before).unwrap();
                }
                if words == "non-json" {
                    noise();
                }
                add(&home().join("words"), words);
                pending = id.clone();
                match words {
                    "shop commands" | "forget commands" => {
                        let commands = if words == "shop commands" {
                            json!([{"name":"shop-review", "description":"Review shop"}, {"name":"yolo"}])
                        } else {
                            json!([])
                        };
                        out(
                            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"available_commands_update","availableCommands":commands}}}),
                        );
                        done(&pending, words);
                    }
                    "exit with log" => die(&format!(
                        "debug noise\n  Failure {}\n   101 \n---",
                        "я".repeat(400)
                    )),
                    "name the cart" | "rename the cart" => {
                        let given = if words == "name the cart" {
                            "Shopping cart"
                        } else {
                            "Cart review"
                        };
                        for title in ["Untitled", given, "New session 2"] {
                            let update =
                                json!({"sessionUpdate":"session_info_update","title":title});
                            out(
                                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":update}}),
                            );
                        }
                        done(id, words);
                    }
                    "half a plan" | "plan done" => {
                        let finished = words == "plan done";
                        let status = if finished { "completed" } else { "in_progress" };
                        for update in [
                            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Shop"}}),
                            json!({"sessionUpdate":"tool_call","toolCallId":"cart","kind":"execute","title":"check cart","status":"in_progress"}),
                            json!({"sessionUpdate":"plan","entries":[{"content":"read","status":status}]}),
                        ] {
                            out(
                                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":update}}),
                            );
                        }
                        if finished {
                            done(id, words);
                        }
                    }
                    "postscript" => {
                        done(id, words);
                        std::thread::sleep(std::time::Duration::from_millis(100));
                        for update in [
                            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Added "}}),
                            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"later"}}),
                            json!({"sessionUpdate":"tool_call","toolCallId":"cart","kind":"execute","title":"check cart","status":"in_progress"}),
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"cart","status":"completed"}),
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"cart","content":[{"type":"content","content":{"type":"text","text":"cart passed"}}]}),
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"cart","content":[],"rawOutput":{}}),
                        ] {
                            out(
                                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":update}}),
                            );
                        }
                    }
                    "measure context" => {
                        out(
                            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"usage_update","used":120000,"size":200000}}}),
                        );
                        done(id, words);
                    }
                    "hang" => {}
                    "question" => out(
                        json!({"jsonrpc":"2.0","method":"cursor/ask_question","id":"choose","params":{"sessionId":"shop","questions":[{"id":"color","prompt":"Color?","options":[{"id":"r","label":"Red"},{"id":"g","label":"Green"}]}]}}),
                    ),
                    "edit" | "linked" | "escape" => {
                        let path = match words {
                            "edit" => "src/shop.rs",
                            "linked" => "link/shop.rs",
                            _ => "../site",
                        };
                        out(
                            json!({"jsonrpc":"2.0","method":"session/request_permission","id":42,"params":{"sessionId":"shop","toolCall":{"kind":"edit","title":"patch","content":[{"type":"diff","path":path,"oldText":"blue","newText":"green"}]},"options":[{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"}]}}),
                        );
                    }
                    "review plan" => out(
                        json!({"jsonrpc":"2.0","method":"session/request_permission","id":42,"params":{"sessionId":"shop","toolCall":{"kind":"switch_mode","title":"Plan","rawInput":{"plan":"Check shop"}},"options":[{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"}]}}),
                    ),
                    "ask" => out(
                        json!({"jsonrpc":"2.0","method":"session/request_permission","id":42,"params":{"sessionId":"shop","toolCall":{"kind":"execute","title":"ls"},"options":[{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"}]}}),
                    ),
                    _ => done(id, words),
                }
            }
            "" if id == "choose" => {
                let choice = &v["result"]["outcome"]["answers"][0]["selectedOptionIds"][0];
                assert_eq!(choice, "g");
                add(&home().join("chosen"), "g");
                done(&pending, "green");
            }
            "" if id == 42 => done(
                &pending,
                v["result"]["outcome"]["optionId"].as_str().unwrap(),
            ),
            "session/cancel" => {
                let attempts = home().join("cancels");
                add(&attempts, p["sessionId"].as_str().unwrap());
                let missed = std::fs::read_to_string(home().join("miss-stops"))
                    .unwrap_or_default()
                    .parse::<usize>()
                    .unwrap_or(0);
                if std::fs::read_to_string(&attempts).unwrap().lines().count() > missed {
                    reply(&pending, json!({"stopReason":"cancelled"}));
                }
            }
            _ => panic!("Unknown method {v}"),
        }
    }
}
