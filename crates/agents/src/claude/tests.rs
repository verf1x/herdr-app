use super::*;
use crate::chat::Chat;

impl Chat<Claude> {
    fn new(settings: Settings) -> Self {
        let bridge = Claude::new(&Begin::New("s1".into()), &settings, vec![]);
        Self::with(bridge, settings)
    }

    /// It has answered the greeting.
    fn ready() -> Self {
        let mut chat = Self::new(Settings::default());
        chat.go(&[], false);
        chat.hear([greeted()]);
        chat
    }

    /// With a first message that the agent has taken.
    fn begun() -> Self {
        let mut chat = Self::ready();
        chat.say("u", "x");
        chat.hear([life("u", "started")]);
        chat.talk.update();
        chat
    }
}

fn greeted() -> Value {
    json!({"type": "control_response", "response": {"subtype": "success", "request_id": HELLO, "response": {}}})
}

fn with(mut v: Value, more: Value) -> Value {
    for (k, x) in more.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

fn system(what: &str, more: Value) -> Value {
    with(json!({"type": "system", "subtype": what}), more)
}

fn life(id: &str, state: &str) -> Value {
    json!({"type": "command_lifecycle", "command_uuid": id, "state": state})
}

fn event(e: Value) -> Value {
    json!({"type": "stream_event", "event": e})
}

fn tool(id: &str, name: &str, input: Value) -> Value {
    json!({"type": "assistant", "message": {"id": format!("m{id}"), "content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}})
}

fn result(id: &str, words: &str) -> Value {
    json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": words}]}})
}

fn asks(id: &str, tool: &str, input: Value) -> Value {
    json!({"type": "control_request", "request_id": id, "request": {"subtype": "can_use_tool", "tool_name": tool, "input": input}})
}

fn says(id: &str, words: &str, stop: &str) -> [Value; 4] {
    [
        event(
            json!({"type": "message_start", "message": {"id": id, "usage": {"input_tokens": 5}}}),
        ),
        event(
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text"}}),
        ),
        event(json!({"type": "content_block_delta", "index": 0, "delta": {"text": words}})),
        event(json!({"type": "message_delta", "delta": {"stop_reason": stop}})),
    ]
}

fn over() -> Value {
    json!({"type": "result"})
}

fn kinds(lines: &[Value]) -> Vec<&str> {
    lines
        .iter()
        .map(|l| {
            l["request"]["subtype"]
                .as_str()
                .or(l["type"].as_str())
                .unwrap()
        })
        .collect()
}

#[test]
fn the_first_message_goes_after_a_greeting_and_comes_back_with_its_files() {
    let mut c = Chat::new(Settings::default());
    c.talk.queue(
        Message {
            id: "u".into(),
            text: "Look".into(),
            files: vec!["/a/b.rs".into()],
            now: true,
        },
        true,
    );
    // One that can't even begin does not take the message with it.
    let hello = c.go(&[], false);
    assert_eq!(
        (kinds(&hello), c.go(&[], false)),
        (vec!["initialize"], vec![])
    );
    assert_eq!(c.talk.head().queue.len(), 1);
    c.hear([greeted()]);
    let lines = c.go(&[], false);
    assert_eq!(
        (
            kinds(&lines),
            lines[0]["uuid"].as_str(),
            lines[0]["session_id"].as_str(),
            lines[0].get("priority")
        ),
        (vec!["user"], Some("u"), Some("s1"), None)
    );
    assert!(
        matches!(&c.talk.item("u").unwrap().body, Body::User(s) if s.text == "Look" && s.files == ["/a/b.rs"])
    );
    assert_eq!((c.status(), c.go(&[], false)), (Status::Working, vec![]));
    // Into the turn that goes on.
    assert_eq!(c.say("v", "and this")[0]["priority"], "next");
}

#[test]
fn what_was_said_before_and_pictures_go_with_the_message_but_are_not_its_words() {
    let c = Chat::ready();
    let message = Message {
        id: "u".into(),
        text: "/review".into(),
        ..Message::default()
    };
    let picture = Picture {
        media: "image/png".into(),
        data: "AAAA".into(),
    };
    let lines = c.bridge.next(&Want {
        message: Some(&message),
        before: Some("we spoke"),
        pictures: vec![picture],
        ..Want::default()
    });
    let content = &lines[0]["message"]["content"];
    assert_eq!(
        (
            content[1]["text"].as_str(),
            content[2]["source"]["data"].as_str()
        ),
        (Some("/review"), Some("AAAA"))
    );
    let (mut bridge, mut out) = (c.bridge, Heard::default());
    bridge.wrote(&lines[0], 1, &mut out);
    assert_eq!(out.events, [Event::Sent(message)]);
}

#[test]
fn new_settings_are_told_before_the_next_message_and_answered_first() {
    let mut c = Chat::begun();
    c.settings = Settings {
        model: Some("opus".into()),
        effort: Some("high".into()),
        speed: Some("fast".into()),
        access: Some(Access::Edits),
        usual: None,
    };
    // Not in the middle of a turn.
    assert_eq!(kinds(&c.say("mid", "x")), ["user"]);
    c.hear([life("mid", "started"), over()]);
    let asked = c.say("v", "y");
    assert_eq!(
        kinds(&asked),
        [
            "set_model",
            "apply_flag_settings",
            "apply_flag_settings",
            "set_permission_mode"
        ]
    );
    assert_eq!(
        (c.go(&[], false), asked[3]["request"]["mode"].as_str()),
        (vec![], Some("acceptEdits"))
    );
    c.hear(asked.iter().map(|a| json!({"type": "control_response", "response": {"subtype": "success", "request_id": a["request_id"]}})));
    assert_eq!(
        (kinds(&c.go(&[], false)), c.bridge.stuck()),
        (vec!["user"], false)
    );
    c.hear([life("v", "started"), over()]);
    // Back to what is set for everywhere.
    c.settings.model = None;
    let asked = c.say("w", "z");
    assert_eq!(
        (kinds(&asked), asked[0]["request"].get("model")),
        (vec!["set_model"], None)
    );
    // One it refuses is not asked again: the message goes, and the program waits to be started anew.
    c.hear([json!({"type": "control_response", "response": {"subtype": "error", "request_id": asked[0]["request_id"], "error": "no"}})]);
    assert_eq!(
        (c.bridge.stuck(), kinds(&c.go(&[], false))),
        (true, vec!["user"])
    );
}

#[test]
fn each_permission_mode_round_trips_between_the_command_and_cli_settings() {
    for (choice, word) in [
        (Access::Ask, "default"),
        (Access::Edits, "acceptEdits"),
        (Access::Plan, "plan"),
        (Access::Full, "bypassPermissions"),
    ] {
        let settings = chosen_in(&json!({"permissions":{"defaultMode":word}}));
        assert_eq!(settings.access, Some(choice));
        let command = Claude::program(&Begin::New("a".into()), &settings);
        let modes: Vec<_> = command
            .args
            .windows(2)
            .filter(|pair| pair[0] == "--permission-mode")
            .map(|pair| pair[1].as_str())
            .collect();
        assert_eq!(modes, [word]);
    }
}

#[test]
fn the_program_is_started_with_all_that_was_chosen() {
    let settings = Settings {
        model: Some("opus".into()),
        effort: Some("low".into()),
        speed: Some("fast".into()),
        access: Some(Access::Full),
        usual: None,
    };
    let p = Claude::program(
        &Begin::Copy {
            from: "a".into(),
            session: "b".into(),
            at: Some("r".into()),
        },
        &settings,
    );
    let args = p.args.join(" ");
    assert!(args.contains(r#"--model opus --effort low --settings {"fastMode":true} --permission-mode bypassPermissions"#));
    assert!(args.ends_with("--resume a --fork-session --session-id b --resume-session-at r"));
    assert!(
        !Claude::program(&Begin::New("n".into()), &Settings::default())
            .args
            .contains(&"--permission-mode".to_owned())
    );
}

#[test]
fn words_come_once_whether_streamed_or_whole() {
    let mut c = Chat::begun();
    let whole = |id: &str| json!({"type": "assistant", "message": {"id": id, "content": [{"type": "text", "text": "привет"}]}});
    c.hear(says("a", "привет", "end_turn"));
    c.hear([
        whole("a"),
        whole("b"),
        json!({"type": "result", "modelUsage": {"x": {"contextWindow": 200}}}),
    ]);
    assert_eq!(
        (c.texts(), c.talk.idle(), c.talk.head().context),
        (vec!["привет", "привет"], true, Some((5, 200)))
    );
}

#[test]
fn an_answer_is_whole_before_the_agent_goes_on_by_itself() {
    let whole = |c: &Chat<Claude>| {
        c.talk
            .items()
            .iter()
            .filter(|i| i.over)
            .map(|i| i.id.clone())
            .collect::<Vec<_>>()
    };
    let mut c = Chat::begun();
    c.hear(says("way", "on the way", "tool_use"));
    c.hear(says("answer", "answer", "end_turn"));
    assert_eq!(whole(&c), Vec::<String>::new());
    // A hook sends it on within the turn, a job in the background begins another.
    c.hear(says("hook", "after a hook", "end_turn"));
    assert_eq!(whole(&c), ["answer:0"]);
    c.hear([over(), system("init", json!({}))]);
    c.hear(says("task", "after a task", "end_turn"));
    assert_eq!(
        (whole(&c), c.status()),
        (vec!["answer:0".into(), "hook:0".into()], Status::Working)
    );
}

#[test]
fn a_background_command_outlives_the_turn_and_a_plain_one_ends_with_its_result() {
    let mut c = Chat::begun();
    c.hear([
        tool("b", "Bash", json!({"command": "dev"})),
        system("task_started", json!({"task_id": "1", "tool_use_id": "b", "is_backgrounded": true, "task_type": "local_bash"})),
        result("b", "running"),
        tool("f", "Bash", json!({"command": "ls"})),
        system("task_started", json!({"task_id": "2", "tool_use_id": "f", "task_type": "local_bash"})),
        system("task_notification", json!({"task_id": "2", "tool_use_id": "f", "status": "completed", "summary": "s"})),
        result("f", "a.rs"),
        over(),
    ]);
    assert_eq!(
        (
            c.talk.idle(),
            c.step("b").state,
            c.step("f").out.as_str(),
            c.talk.head().jobs.len()
        ),
        (true, StepState::Runs, "a.rs", 1)
    );
    // The person stops it.
    let want = Want {
        stop_jobs: &["1".into(), "2".into()],
        ..Want::default()
    };
    let lines = c.bridge.next(&want);
    assert_eq!(
        (kinds(&lines), lines[0]["request"]["task_id"].as_str()),
        (vec!["stop_task"], Some("1"))
    );
    c.bridge.wrote(&lines[0], 1, &mut Heard::default());
    assert_eq!(c.bridge.next(&want), Vec::<Value>::new());
    c.hear([system("task_notification", json!({"task_id": "1", "tool_use_id": "b", "status": "stopped", "summary": "the end", "output_file": "/tmp/1"}))]);
    assert_eq!(
        (
            c.step("b").state,
            c.step("b").out.as_str(),
            c.step("b").log.as_deref(),
            c.talk.quiet()
        ),
        (StepState::Stopped, "the end", Some("/tmp/1"), true)
    );
}

#[test]
fn a_running_tool_can_move_to_the_background_without_listing_housekeeping() {
    for update in [
        system(
            "task_updated",
            json!({"task_id":"job","patch":{"is_backgrounded":true}}),
        ),
        system(
            "background_tasks_changed",
            json!({"tasks":[{"task_id":"internal"},{"task_id":"job"}]}),
        ),
    ] {
        let mut c = Chat::begun();
        c.hear([
            system(
                "task_started",
                json!({"task_id":"internal","ambient":true,"is_backgrounded":true}),
            ),
            system(
                "task_started",
                json!({"task_id":"cache","skip_transcript":true,"is_backgrounded":true}),
            ),
            tool("build", "Bash", json!({"command":"build"})),
            system(
                "task_started",
                json!({"task_id":"job","tool_use_id":"build","task_type":"local_bash"}),
            ),
        ]);
        assert_eq!(c.talk.head().jobs.len(), 1);
        assert!(!c.talk.head().jobs[0].back);
        c.hear([update.clone(), update, result("build", "running"), over()]);
        assert_eq!(c.talk.head().jobs.len(), 1);
        assert!(c.talk.head().jobs[0].back && c.step("build").back);
        assert_eq!(c.step("build").state, StepState::Runs);
        c.hear([system(
            "task_notification",
            json!({"task_id":"job","status":"completed","summary":"ready"}),
        )]);
        assert_eq!(c.step("build").out, "ready");
        assert!(c.talk.quiet());
    }
}

#[test]
fn subagent_progress_retains_its_latest_token_count_until_the_job_ends() {
    let mut c = Chat::begun();
    c.hear([
        tool("a", "Agent", json!({"description": "Check totals"})),
        system("task_started", json!({"task_id":"job","tool_use_id":"a","task_type":"local_agent","is_backgrounded":true})),
        system("task_progress", json!({"task_id":"job","description":"Read cart","usage":{"total_tokens":137}})),
        system("task_progress", json!({"task_id":"job","description":"Check tax"})),
    ]);
    let jobs = &c.talk.head().jobs;
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].agent && jobs[0].item == "a");
    assert_eq!(jobs[0].tokens, Some(137));
    assert_eq!(jobs[0].now, "Check tax");
    c.hear([system(
        "task_progress",
        json!({"task_id":"job","usage":{"total_tokens":12345}}),
    )]);
    assert_eq!(c.talk.head().jobs[0].tokens, Some(12_345));
    c.hear([system(
        "task_notification",
        json!({"task_id":"job","tool_use_id":"a","status":"completed","summary":"OK"}),
    )]);
    assert!(c.talk.head().jobs.is_empty());
}

#[test]
fn steps_of_a_sub_agents_sub_agent_show_in_the_first_ones_row() {
    let under = |parent: &str, v: Value| with(v, json!({"parent_tool_use_id": parent}));
    let mut c = Chat::begun();
    c.hear([
        tool("a", "Agent", json!({"description": "x"})),
        under("a", tool("k", "Agent", json!({"description": "y"}))),
        under("k", tool("z", "Bash", json!({"command": "ls"}))),
        under("k", result("z", "ok")),
    ]);
    let inner = &c.step("a").inner;
    assert_eq!(
        (c.talk.items().len(), inner.len(), inner[1].state),
        (2, 2, StepState::Done)
    );
}

#[test]
fn a_stop_is_told_once_and_the_queue_waits_after_it() {
    let mut c = Chat::begun();
    c.talk.queue(
        Message {
            id: "q".into(),
            ..Message::default()
        },
        false,
    );
    assert_eq!(kinds(&c.go(&[], true)), ["interrupt"]);
    assert_eq!(c.go(&[], true), Vec::<Value>::new());
    c.hear([
        json!({"type": "result", "terminal_reason": "aborted_streaming", "is_error": true}),
        system("session_state_changed", json!({"state": "idle"})),
    ]);
    assert_eq!(
        (c.talk.idle(), c.notes(), c.talk.due()),
        (true, vec![&Note::Stopped], None)
    );
    // The next turn can be stopped, too.
    c.say("v", "y");
    assert_eq!(kinds(&c.go(&[], true)), ["interrupt"]);
}

#[test]
fn a_question_is_answered_in_the_words_of_the_protocol() {
    let mut c = Chat::begun();
    c.hear([asks("1", "AskUserQuestion", json!({"questions": [{"question": "How?", "multiSelect": true, "options": [{"label": "a", "description": "A"}]}]}))]);
    assert_eq!(c.status(), Status::Blocked);
    let AskWhat::Questions { questions } = &c.talk.head().asks[0].what else {
        panic!()
    };
    assert!(questions[0].attachments && questions[0].many && questions[0].options[0].about == "A");
    let chosen = Answer::Chosen([("0".to_owned(), vec!["a".to_owned(), "b".to_owned()])].into());
    let lines = c.go(&[("1".into(), chosen.clone())], false);
    assert_eq!(
        lines[0]["response"]["response"]["updatedInput"]["answers"],
        json!({"How?": "a, b"})
    );
    assert_eq!(
        (c.status(), c.go(&[("1".into(), chosen)], false)),
        (Status::Working, vec![])
    );
}

#[test]
fn leave_is_given_once_for_always_or_not_at_all() {
    let rules = json!([{"type": "addRules", "rules": [{"toolName": "Bash", "ruleContent": "git push:*"}, {"toolName": "Read"}], "destination": "localSettings"}, {"type": "setMode", "mode": "acceptEdits"}]);
    let answered = |answer: Answer| {
        let mut c = Chat::begun();
        let mut ask = asks("1", "Bash", json!({"command": "ls"}));
        ask["request"]["permission_suggestions"] = rules.clone();
        c.hear([ask]);
        let asked = c.talk.head().asks[0].what.clone();
        (
            asked,
            c.go(&[("1".into(), answer)], false)[0]["response"]["response"].clone(),
        )
    };
    let (asked, yes) = answered(Answer::Allow);
    let AskWhat::Leave {
        act,
        always: Some(always),
        ..
    } = asked
    else {
        panic!()
    };
    assert_eq!(
        act,
        Act::Run {
            command: "ls".into(),
            about: String::new()
        }
    );
    let of = |what, span| Grant { what, span };
    assert_eq!(
        always,
        [
            of(Granted::Rule("Bash(git push:*)".into()), Span::Project),
            of(Granted::Tool("Read".into()), Span::Project),
            of(Granted::Access(Access::Edits), Span::Session)
        ]
    );
    assert_eq!(
        yes,
        json!({"behavior": "allow", "updatedInput": {"command": "ls"}})
    );
    assert_eq!(answered(Answer::Always).1["updatedPermissions"], rules);
    assert_eq!(
        answered(Answer::Deny("not now".into())).1,
        json!({"behavior": "deny", "message": "not now"})
    );
}

#[test]
fn an_accepted_plan_goes_on_in_the_access_from_before_it() {
    for (access, usual, to) in [
        (Some(Access::Full), None, "bypassPermissions"),
        (None, Some(Access::Edits), "acceptEdits"),
        (None, Some(Access::Plan), "default"),
        (Some(Access::Plan), None, "default"),
    ] {
        let mut c = Chat::new(Settings {
            access: Some(Access::Plan),
            ..Settings::default()
        });
        c.say("u", "x");
        c.hear([greeted()]);
        c.go(&[], false);
        c.hear([
            life("u", "started"),
            asks("1", "ExitPlanMode", json!({"plan": "# Do"})),
        ]);
        assert_eq!(
            c.talk.head().asks[0].what,
            AskWhat::Plan {
                text: "# Do".into()
            }
        );
        c.settings = Settings {
            access,
            usual,
            ..Settings::default()
        };
        let lines = c.go(&[("1".into(), Answer::Allow)], false);
        assert_eq!(
            lines[0]["response"]["response"]["updatedPermissions"][0]["mode"],
            to
        );
        // It is told already: not once more with the next message.
        c.hear([over()]);
        if access != Some(Access::Plan) && usual != Some(Access::Plan) {
            assert_eq!(kinds(&c.say("v", "y")), ["user"]);
        }
    }
}

#[test]
fn full_access_asks_leave_for_nothing() {
    // The mode of the program, what the chat is set to, the tool: is it answered at once?
    let free = |runs: &str, chosen: Option<Access>, tool: &str, more: Value| {
        let mut c = Chat::begun();
        c.settings.access = chosen;
        let mut ask = asks("1", tool, json!({"command": "rm -rf lib"}));
        ask["request"] = with(
            ask["request"].clone(),
            with(json!({"decision_reason_type": "safetyCheck"}), more),
        );
        c.hear([
            system("init", json!({"permissionMode": "default"})),
            system("status", json!({"permissionMode": runs})),
            ask,
        ]);
        let lines = c.go(&[], false);
        assert_eq!(lines.is_empty(), c.status() == Status::Blocked);
        if let Some(line) = lines.first() {
            assert_eq!(
                line["response"]["response"],
                json!({"behavior": "allow", "updatedInput": {"command": "rm -rf lib"}})
            );
            assert_eq!(c.go(&[], false), Vec::<Value>::new());
        }
        !lines.is_empty()
    };
    let (bypass, full, no) = ("bypassPermissions", Some(Access::Full), json!({}));
    assert!(
        free(bypass, None, "Bash", no.clone())
            && free(bypass, full, "Bash", no.clone())
            && free(bypass, None, "Bash", json!({"agent_id": "a"}))
    );
    // Chosen while the turn goes on: it counts at once.
    assert!(
        free("default", full, "Bash", no.clone())
            && !free(bypass, Some(Access::Ask), "Bash", no.clone())
    );
    for mode in ["default", "acceptEdits", "plan"] {
        assert!(!free(mode, None, "Bash", no.clone()), "{mode}");
    }
    for tool in ["AskUserQuestion", "ExitPlanMode", "SendMessage"] {
        assert!(!free(bypass, full, tool, no.clone()), "{tool}");
    }
    for why in ["rule", "hook"] {
        assert!(
            !free(bypass, full, "Bash", json!({"decision_reason_type": why})),
            "{why}"
        );
    }
    assert!(!free(
        bypass,
        None,
        "mcp__x__y",
        json!({"requires_user_interaction": true})
    ));
}

#[test]
fn what_nobody_can_answer_is_refused_and_a_dialog_is_left_in_silence() {
    let mut c = Chat::begun();
    let ask = |what: &str| json!({"type": "control_request", "request_id": what, "request": {"subtype": what}});
    c.hear([ask("hook_callback"), ask("request_user_dialog")]);
    let lines = c.go(&[], false);
    assert_eq!(
        (
            lines.len(),
            lines[0]["response"]["request_id"].as_str(),
            lines[0]["response"]["subtype"].as_str()
        ),
        (1, Some("hook_callback"), Some("error"))
    );
    // One it takes back needs no answer.
    c.hear([
        ask("other"),
        json!({"type": "control_cancel_request", "request_id": "other"}),
    ]);
    assert_eq!(c.go(&[], false), Vec::<Value>::new());
}

#[test]
fn a_used_up_limit_and_a_lost_login_are_told_apart() {
    for (kind, why) in [
        ("rate_limit", Why::Limit { until: Some(7000) }),
        ("authentication_failed", Why::LoggedOut),
        ("overloaded", Why::Other),
    ] {
        let mut c = Chat::begun();
        c.hear([
            json!({"type": "rate_limit_event", "rate_limit_info": {"status": "rejected", "resetsAt": 7}}),
            json!({"type": "assistant", "error": kind, "message": {"content": [{"text": "w"}]}}),
            json!({"type": "result", "is_error": true}),
        ]);
        assert_eq!(
            c.talk.items().last().unwrap().body,
            Body::Error(Problem {
                why,
                text: "w".into()
            })
        );
    }
}

#[test]
fn a_retry_is_told_until_the_answer_goes_on() {
    let mut c = Chat::begun();
    c.hear([system(
        "api_retry",
        json!({"attempt": 2, "max_retries": 10, "error_status": 529, "retry_delay_ms": 100, "error_message": "busy"}),
    )]);
    assert!(matches!(
        &c.talk.head().hold,
        Some(Hold::Retry {
            why: RetryWhy::Overloaded,
            detail: Some(reason),
            count: Some(2),
            until: Some(100..),
            ..
        }) if reason == "busy"
    ));
    c.hear(says("a", "x", "end_turn"));
    assert_eq!(c.talk.head().hold, None);
}

#[test]
fn what_happens_to_the_conversation_is_told_in_it() {
    let mut c = Chat::begun();
    let server = json!({"mcp_servers": [{"name": "shop", "status": "failed"}, {"name": "ok", "status": "connected"}]});
    c.hear([system("init", server.clone()), system("init", server)]);
    c.hear([system("status", json!({"status": "compacting"}))]);
    assert_eq!(c.talk.head().hold, Some(Hold::Compact));
    c.hear([
        system(
            "status",
            json!({"status": null, "compact_result": "failed", "compact_error": "too short"}),
        ),
        system("status", json!({"status": "compacting"})),
        system(
            "compact_boundary",
            json!({"compact_metadata": {"pre_tokens": 182_000, "post_tokens": 21_000}}),
        ),
        system(
            "model_refusal_fallback",
            json!({"original_model": "big", "fallback_model": "small"}),
        ),
    ]);
    assert_eq!(c.talk.head().hold, None);
    assert_eq!(
        c.notes(),
        [
            &Note::ServerFailed {
                name: "shop".into()
            },
            &Note::CompactFailed {
                why: "too short".into()
            },
            &Note::Compacted {
                from: Some(182_000),
                to: Some(21_000)
            },
            &Note::Model {
                from: "big".into(),
                to: "small".into()
            },
        ]
    );
    assert_eq!(c.talk.head().model.as_deref(), Some("small"));
    // A turn that failed has its own words, or none.
    c.hear([json!({"type": "result", "is_error": true, "errors": ["no space left"]})]);
    let problem = |text: &str| {
        Body::Error(Problem {
            why: Why::Other,
            text: text.into(),
        })
    };
    assert_eq!(
        c.talk.items().last().unwrap().body,
        problem("no space left")
    );
}

#[test]
fn an_answered_question_and_an_accepted_plan_say_nothing_twice() {
    let mut c = Chat::begun();
    let asked = json!({"questions": [{"question": "How?"}]});
    c.hear([
        tool("q", "AskUserQuestion", asked),
        with(
            result("q", "Your questions have been answered"),
            json!({"tool_use_result": {"answers": {"How?": "slowly"}}}),
        ),
        tool("p", "ExitPlanMode", json!({"plan": "# First\nsleep"})),
        result("p", "You can now start"),
    ]);
    let step = |id: &str| match &c.talk.item(id).unwrap().body {
        Body::Step(step) => step.clone(),
        body => panic!("{body:?}"),
    };
    let Act::Ask { answers, .. } = step("q").act else {
        panic!()
    };
    assert_eq!(answers, [("How?".to_owned(), "slowly".to_owned())]);
    assert_eq!(
        (step("q").out, step("p").out),
        (String::new(), String::new())
    );
    assert!(matches!(step("p").act, Act::Plan { text } if text.starts_with("# First")));
}

#[test]
fn the_room_of_the_context_is_that_of_the_threads_own_model() {
    let mut c = Chat::begun();
    c.hear([system(
        "init",
        json!({"session_id": "s1", "model": "small"}),
    )]);
    c.hear(says("a", "x", "end_turn"));
    let used = json!({"small": {"contextWindow": 200_000}, "huge": {"contextWindow": 1_000_000}});
    c.hear([with(over(), json!({"modelUsage": used}))]);
    assert_eq!(c.talk.head().context.map(|c| c.1), Some(200_000));
}

#[test]
fn a_cleared_conversation_goes_on_in_a_new_session() {
    let mut c = Chat::begun();
    c.hear([system("init", json!({"session_id": "s1", "model": "m"}))]);
    assert_eq!(
        (c.talk.session.as_deref(), c.talk.items().len()),
        (Some("s1"), 1)
    );
    c.talk.hear(
        Event::Context {
            used: 120,
            window: Some(1000),
        },
        2,
    );
    assert!(c.talk.head().context.is_some());
    c.hear([system("init", json!({"session_id": "s2"})), over()]);
    assert!(c.talk.previous.is_empty());
    assert_eq!(c.talk.head().context, None);
    assert_eq!(
        (c.talk.session.as_deref(), c.notes(), c.talk.items().len()),
        (Some("s2"), vec![&Note::Cleared], 1)
    );
    assert_eq!(c.say("v", "x")[0]["session_id"], "s2");
}

#[test]
fn fast_mode_says_why_it_is_off_and_only_once() {
    let mut c = Chat::begun();
    let state = |state: &str, why: Value| {
        system(
            "init",
            json!({"fast_mode_state": state, "fast_mode_disabled_reason": why}),
        )
    };
    c.hear([
        state("off", json!("sdk_opt_in_required")),
        state("on", Value::Null),
        state("off", Value::Null),
    ]);
    assert_eq!(c.notes(), Vec::<&Note>::new());
    c.hear([
        state("off", json!("extra_usage_disabled")),
        state("off", json!("extra_usage_disabled")),
        state("cooldown", Value::Null),
        state("off", json!("Team setting")),
        state("off", json!("Team setting")),
    ]);
    assert_eq!(
        c.notes(),
        [
            &Note::FastOff {
                why: FastOff::NoCredits
            },
            &Note::FastOff {
                why: FastOff::Cooldown
            },
            &Note::FastOff {
                why: FastOff::Other("Team setting".into())
            }
        ]
    );
}

#[test]
fn what_it_offers_is_read_and_what_is_removed_is_left_out() {
    let told = json!({
        "models": [{"value": "fable", "displayName": "Fable", "description":"Long tasks", "supportsFastMode": true, "supportedEffortLevels": ["low"]}, {"value": "claude-opus-4-8", "supportsFastMode": true}],
        "commands": [{"name": "review", "description": "Review", "builtin": true}, {"name": "__x"}, {"name": "old", "description": "(removed) x"}]
    });
    let mut bridge = Chat::new(Settings::default()).bridge;
    let mut out = Heard::default();
    bridge.wrote(&json!({"type": "control_request", "request_id": HELLO, "request": {"subtype": "initialize"}}), 0, &mut out);
    bridge.heard(
        &json!({"type": "control_response", "response": {"request_id": HELLO, "response": told}}),
        &Settings::default(),
        0,
        &mut out,
    );
    let offers = out.offers.unwrap();
    assert_eq!(offers.models[0].name, "Fable");
    assert_eq!(offers.models[0].about, "Long tasks");
    assert_eq!(offers.models[0].efforts, ["low"]);
    assert_eq!(
        (
            offers.models[0].speeds.len(),
            offers.models[1].speeds.len(),
            offers.models[0].efforts.len()
        ),
        (1, 0, 1)
    );
    assert_eq!(
        offers.commands.unwrap(),
        [Command {
            name: "review".into(),
            about: "Review".into(),
            first: true
        }]
    );
}

#[test]
fn a_new_kind_of_message_is_told_and_harms_nothing() {
    let mut c = Chat::begun();
    c.hear([
        json!({"type": "hologram"}),
        json!({"type":"control_request", "request_id":"q", "request":{"subtype":"open_portal","contents":"private text"}}),
        json!({"no": "type"}),
        json!([1]),
        system("surprise", json!({})),
        over(),
    ]);
    assert_eq!(
        (c.unknown.clone(), c.talk.idle()),
        (
            vec![
                "hologram".into(),
                "request open_portal".into(),
                String::new(),
                String::new()
            ],
            true
        )
    );
}

/// The engine may end between any two lines: a bridge and a talk that were
/// written down there and read back go on as the ones that never stopped.
#[test]
fn a_turn_goes_on_from_any_line() {
    let mut lines = vec![
        life("u", "started"),
        system(
            "init",
            json!({"session_id": "s1", "model": "m", "permissionMode": "default"}),
        ),
    ];
    lines.extend(says("a", "I will look. ", "tool_use"));
    lines.extend([
        tool("t", "TaskCreate", json!({"subject": "Read"})),
        with(result("t", ""), json!({"tool_use_result": {"task": {"id": "1", "subject": "Read"}}})),
        tool("s", "Agent", json!({"description": "help"})),
        system("task_started", json!({"task_id": "j", "tool_use_id": "s", "task_type": "local_agent", "is_backgrounded": true})),
        result("s", "launched"),
        with(tool("k", "Agent", json!({})), json!({"parent_tool_use_id": "s"})),
        with(tool("z", "Bash", json!({"command": "ls"})), json!({"parent_tool_use_id": "k"})),
        asks("1", "Bash", json!({"command": "rm x"})),
        json!({"type": "control_request", "request_id": "2", "request": {"subtype": "hook_callback"}}),
        tool("e", "Edit", json!({"file_path": "/a", "old_string": "a", "new_string": "b"})),
        with(result("e", "ok"), json!({"tool_use_result": {"structuredPatch": [{"oldStart": 3, "oldLines": 1, "newStart": 3, "newLines": 1, "lines": ["-a", "+b"]}]}})),
    ]);
    lines.extend(says("b", "Done.", "end_turn"));
    lines.extend([
        over(),
        system(
            "task_notification",
            json!({"task_id": "j", "status": "completed", "summary": "helped"}),
        ),
        system("session_state_changed", json!({"state": "idle"})),
    ]);
    let told = |c: &Chat<Claude>| {
        (
            c.talk.items().to_vec(),
            serde_json::to_string(&c.talk).unwrap(),
            c.bridge.save(),
        )
    };
    let run = |stop: usize| {
        let mut c = Chat::begun();
        let mut written = vec![];
        for (n, line) in lines.iter().enumerate() {
            if n == stop {
                let (items, talk, bridge) = told(&c);
                c.talk = serde_json::from_str(&talk).unwrap();
                c.talk.load(items);
                c.bridge = Claude::load(bridge).unwrap();
            }
            c.hear([line.clone()]);
            written.extend(c.go(&[("1".into(), Answer::Allow)], false));
        }
        (told(&c), written)
    };
    let whole = run(usize::MAX);
    assert_eq!(whole.1.len(), 2);
    for (stop, line) in lines.iter().enumerate() {
        assert_eq!(run(stop), whole, "written down before line {stop}: {line}");
    }
}

#[test]
fn the_persons_own_settings_are_known_before_a_session() {
    let of = |v: Value| chosen_in(&v);
    let own = json!({"model": "opus[1m]", "effortLevel": "high", "permissions": {"defaultMode": "acceptEdits"}});
    let known = Settings {
        model: Some("opus[1m]".into()),
        effort: Some("high".into()),
        access: Some(Access::Edits),
        ..Settings::default()
    };
    assert_eq!(of(own), known);
    // Nothing is chosen: it asks. A mode we do not know has no name.
    assert_eq!(of(json!({})).access, Some(Access::Ask));
    let strange = json!({"permissions": {"defaultMode": "auto"}});
    assert_eq!(of(strange), Settings::default());
}

#[test]
fn changing_fast_mode_waits_for_the_next_turn_in_both_directions() {
    let mut c = Chat::begun();
    for (on, mid, next) in [(true, "a", "b"), (false, "c", "d")] {
        c.settings.speed = on.then(|| "fast".to_string());
        assert_eq!(kinds(&c.say(mid, "now")), ["user"]);
        c.hear([life(mid, "started"), over()]);
        let asked = c.say(next, "later");
        assert_eq!(kinds(&asked), ["apply_flag_settings"]);
        assert_eq!(asked[0]["request"]["settings"]["fastMode"], on);
        c.hear([json!({"type":"control_response","response":{"subtype":"success","request_id":asked[0]["request_id"]}})]);
        assert_eq!(kinds(&c.go(&[], false)), ["user"]);
        c.hear([life(next, "started")]);
    }
}

fn window_report(id: &Value, usage: Value) -> Value {
    json!({"type": "control_response", "response": {
        "subtype": "success", "request_id": id, "response": usage,
    }})
}

fn metered(model: Option<&str>, version: &str, usage: Value) -> Chat<Claude> {
    let mut c = Chat::begun();
    c.hear([system(
        "init",
        json!({
            "session_id":"s1", "model":model, "claude_code_version":version
        }),
    )]);
    c.hear(says("a", "here", "end_turn"));
    c.hear([with(over(), json!({"modelUsage":usage}))]);
    assert!(c.talk.idle());
    c
}

#[test]
fn the_next_working_window_precedes_raw_and_compacted_capacity() {
    for (version, summary, expected) in [
        (
            "2.1.257",
            json!({"totalTokens": 50100, "autoWindowAhead": 400000, "rawMaxTokens": 1000000, "maxTokens": 800000}),
            (50100, 400000),
        ),
        (
            "v2.1.358",
            json!({"autoWindowAhead": 0, "rawMaxTokens":325000, "maxTokens":300000}),
            (5, 325000),
        ),
        (
            "2.2.0 (Claude Code)",
            json!({"autoWindowAhead":-1, "rawMaxTokens":false, "maxTokens":300000, "totalTokens":0}),
            (5, 300000),
        ),
        (
            "3.0.0+build",
            json!({"rawMaxTokens":0, "maxTokens":"8000"}),
            (5, 200000),
        ),
    ] {
        let mut c = metered(
            Some("main[1m]"),
            version,
            json!({"main":{"contextWindow":200000}, "helper":{"contextWindow":1000000}}),
        );
        let waiting = c.bridge.save();
        c.bridge = Claude::load(waiting).unwrap();
        let requests = c.go(&[], false);
        assert_eq!(requests.len(), 1);
        let id = &requests[0]["request_id"];
        assert_eq!(
            requests[0]["request"],
            json!({"subtype":"get_context_usage","detail":"summary"})
        );
        assert!(c.bridge.waiting.is_empty());
        c.bridge = Claude::load(c.bridge.save()).unwrap();
        assert!(c.go(&[], false).is_empty());
        c.hear([window_report(&json!("foreign"), summary.clone())]);
        assert_eq!(c.talk.head().context, Some((5, 0)));
        c.hear([
            window_report(id, summary),
            window_report(id, json!({"maxTokens": 1})),
        ]);
        assert_eq!(c.talk.head().context, Some(expected), "{version}");
        assert!(c.talk.idle() && c.unknown.is_empty());
    }
}

#[test]
fn a_summary_error_keeps_the_main_capacity_and_does_not_refuse_a_message() {
    let mut c = metered(
        Some("main"),
        "2.1.257",
        json!({"main":{"contextWindow":200000}}),
    );
    let query = c.go(&[], false).remove(0);
    c.hear([json!({"type":"control_response","response":{
        "request_id":query["request_id"], "subtype":"error","error":"not available",
        "response":{"maxTokens":1}
    }})]);
    assert_eq!(c.talk.head().context, Some((5, 200000)));
    assert!(c.talk.idle() && !c.bridge.stuck());
    assert_eq!(c.say("2", "next")[0]["type"], "user");
}

#[test]
fn old_unreported_and_malformed_versions_never_request_counts_or_use_a_helper() {
    for version in [
        "",
        "2.1.256",
        "v2.1",
        "other",
        "2.1.257-rc1",
        "2.1.257.invalid",
    ] {
        let usage = json!({"main":{"contextWindow":200000},"helper":{"contextWindow":1000000}});
        let mut c = metered(Some("main[1m]"), version, usage.clone());
        assert_eq!(c.talk.head().context, Some((5, 200000)));
        assert!(c.go(&[], false).is_empty());
        for model in [None, Some("unlisted")] {
            let mut c = metered(model, version, usage.clone());
            assert_eq!(c.talk.head().context, Some((5, 0)));
            assert!(c.go(&[], false).is_empty());
        }
    }
    let c = metered(
        Some("main[1m]"),
        "2.1.255",
        json!({"main":{"contextWindow":200000},"main[1m]":{"contextWindow":1000000}}),
    );
    assert_eq!(c.talk.head().context, Some((5, 1000000)));
}

#[test]
fn late_meter_replies_never_overwrite_another_turn_or_model() {
    let mut c = metered(Some("main"), "2.1.300", json!({}));
    let old = c.go(&[], false).remove(0);
    let response = |req: &Value| {
        window_report(
            &req["request_id"],
            json!({"totalTokens":50000,"autoWindowAhead":400000}),
        )
    };
    assert_eq!(c.say("next", "next")[0]["type"], "user");
    c.hear([response(&old)]);
    assert_eq!(c.talk.head().context, Some((5, 0)));
    c.hear([system(
        "init",
        json!({"model":"main", "claude_code_version":"2.1.300"}),
    )]);
    c.hear(says("b", "next", "end_turn"));
    c.hear([over()]);
    let new = c.go(&[], false).remove(0);
    assert_ne!(old["request_id"], new["request_id"]);
    c.hear([response(&old)]);
    assert_eq!(c.talk.head().context, Some((5, 0)));
    c.hear([
        system("model_refusal_fallback", json!({"fallback_model":"small"})),
        response(&new),
    ]);
    assert_eq!(c.talk.head().context, None);
    c.hear(says("c", "again", "end_turn"));
    c.hear([over()]);
    let last = c.go(&[], false).remove(0);
    c.hear([system("init", json!({"model":"another"})), response(&last)]);
    assert_eq!(c.talk.head().context, None);
    assert_eq!(c.talk.head().model.as_deref(), Some("another"));
    c.hear([over()]);
    assert!(c.go(&[], false).is_empty());
}

#[test]
fn a_prompt_suggestion_is_one_explicit_event_after_our_successful_turn() {
    let mut c = Chat::<Claude>::begun();
    let prompt = |session: &str, id: &str, text: &str| json!({"type":"prompt_suggestion","uuid":id,"session_id":session,"suggestion":text});
    let result = |bad: bool| json!({"type":"result","subtype":if bad {"error"} else {"success"},"session_id":"s1","is_error":bad});
    c.hear([
        prompt("s1", "early", "wait"),
        result(false),
        prompt("other", "bad", "wrong"),
        prompt("s1", "", "no id"),
        prompt("s1", "empty", "  "),
        with(
            prompt("s1", "child", "a child"),
            json!({"parent_tool_use_id":"kid"}),
        ),
    ]);
    assert!(c.talk.head().suggestion.is_none());
    c.hear([
        prompt("s1", "one", "check shop"),
        prompt("s1", "two", "another"),
    ]);
    let first = c.talk.head().suggestion.as_ref().unwrap();
    assert_eq!((&*first.id, &*first.text), ("one", "check shop"));
    assert!(c.go(&[], false).is_empty() && c.unknown.is_empty());
    c.say("v", "second");
    assert!(c.talk.head().suggestion.is_none());
    c.hear([result(false), prompt("s1", "one", "duplicate")]);
    assert!(c.talk.head().suggestion.is_none());
    c.say("w", "third");
    c.hear([result(true), prompt("s1", "three", "after failure")]);
    assert!(c.talk.head().suggestion.is_none());
}

#[test]
fn a_duplicate_result_and_idle_do_not_release_the_next_turn() {
    let mut c = Chat::begun();
    let result = |id: &str| {
        json!({"type":"result","subtype":"success",
        "session_id":"s1", "uuid":id, "is_error":false})
    };
    let idle = || system("session_state_changed", json!({"state":"idle"}));
    c.hear([result("first"), idle()]);
    c.bridge = Claude::load(c.bridge.save()).unwrap();
    c.say("v", "site");
    c.hear([life("v", "started")]);
    c.talk.queue(
        Message {
            id: "next".into(),
            text: "later".into(),
            ..Default::default()
        },
        false,
    );
    c.hear([
        result("first"),
        idle(),
        over(),
        with(result("missing-session"), json!({"session_id":null})),
        with(result("unknown"), json!({"subtype":"other"})),
        with(result("foreign"), json!({"session_id":"other"})),
        with(result("wrong"), json!({"command_uuid":"u"})),
        with(result("child"), json!({"parent_tool_use_id":"job"})),
        idle(),
    ]);
    assert!(c.talk.busy() && c.talk.due().is_none());
    let mut out = Heard::default();
    c.bridge
        .heard(&result("second"), &c.settings, c.at, &mut out);
    assert!(out.confirmed_end);
    for event in out.events {
        c.talk.hear(event, c.at);
    }
    assert_eq!(c.talk.due().unwrap().id, "next");
}

#[test]
fn the_result_of_a_background_wake_only_completes_the_local_turn() {
    let mut c = Chat::begun();
    let result = |id: &str| {
        json!({"type":"result","subtype":"success",
        "session_id":"s1", "uuid":id, "is_error":false})
    };
    c.hear([
        result("first"),
        life("wake", "started"),
        system("init", json!({"session_id":"s1"})),
    ]);
    let mut out = Heard::default();
    let wake = with(result("second"), json!({"command_uuid":"wake"}));
    c.bridge.heard(&wake, &c.settings, c.at, &mut out);
    assert!(
        out.events
            .iter()
            .any(|e| matches!(e, Event::Ended(End::Done)))
    );
    assert!(!out.confirmed_end);
}
