use super::*;
use crate::chat::Chat;

const THREAD: &str = "th";

impl Chat<Codex> {
    fn new(begin: Begin) -> Self {
        Self::with(Codex::new(&begin, "/r"), Settings::default())
    }

    /// Its conversation is open.
    fn open() -> Self {
        let mut c = Self::new(Begin::New(String::new()));
        let hello = c.go(&[], false);
        c.hear([done(&hello[0], json!({}))]);
        let asked = c.go(&[], false);
        c.hear([done(&asked[3], opened())]);
        c
    }

    /// With a first message, in a turn that goes on.
    fn begun() -> Self {
        let mut c = Self::open();
        let turn = c.say("u", "x");
        c.hear([
            started("1"),
            done(&turn[0], json!({"turn": {"id": "1"}})),
            mine("u"),
        ]);
        c.talk.update();
        c
    }

    fn want(&self, want: Want) -> Vec<Value> {
        self.bridge.next(&want)
    }

    fn write(&mut self, lines: &[Value]) {
        for line in lines {
            self.bridge.wrote(line, self.at, &mut Heard::default());
        }
    }
}

fn opened() -> Value {
    json!({"thread": {"id": THREAD}, "model": "gpt", "reasoningEffort": "medium", "serviceTier": null, "approvalPolicy": "on-request", "sandbox": {"type": "readOnly"}})
}

fn done(call: &Value, result: Value) -> Value {
    json!({"id": call["id"], "result": result})
}

fn refused(call: &Value, words: &str) -> Value {
    json!({"id": call["id"], "error": {"code": -32600, "message": words}})
}

fn within(thread: &str, method: &str, mut params: Value) -> Value {
    params["threadId"] = thread.into();
    json!({"method": method, "params": params})
}

fn news(method: &str, params: Value) -> Value {
    within(THREAD, method, params)
}

fn started(turn: &str) -> Value {
    news("turn/started", json!({"turn": {"id": turn}}))
}

fn over(mut turn: Value) -> Value {
    if turn.get("id").is_none() {
        turn["id"] = "1".into();
    }
    news("turn/completed", json!({"turn": turn}))
}

fn whole() -> Value {
    over(json!({"status": "completed", "error": null}))
}

fn mine(id: &str) -> Value {
    item(
        true,
        json!({"type": "userMessage", "id": "x", "clientId": id}),
    )
}

fn item(done: bool, item: Value) -> Value {
    let method = if done {
        "item/completed"
    } else {
        "item/started"
    };
    news(method, json!({"item": item}))
}

fn command(id: &str, status: &str) -> Value {
    let done = status != "inProgress";
    item(
        done,
        json!({"type": "commandExecution", "id": id, "processId": format!("p{id}"), "command": "/bin/zsh -lc 'npm run dev'", "status": status, "aggregatedOutput": if done { json!("out\n") } else { Value::Null }}),
    )
}

fn says(id: &str, words: &str) -> Value {
    item(
        true,
        json!({"type": "agentMessage", "id": id, "text": words, "phase": "final_answer"}),
    )
}

fn asks(id: Value, method: &str, params: Value) -> Value {
    let mut line = news(method, params);
    line["id"] = id;
    line
}

fn methods(lines: &[Value]) -> Vec<&str> {
    lines
        .iter()
        .map(|l| l["method"].as_str().unwrap_or("answer"))
        .collect()
}

#[test]
fn a_conversation_is_opened_ahead_of_the_first_message() {
    let mut c = Chat::new(Begin::New("ours".into()));
    let hello = c.go(&[], false);
    assert_eq!(
        (methods(&hello), c.go(&[], false)),
        (vec!["initialize"], vec![])
    );
    c.hear([done(&hello[0], json!({}))]);
    let asked = c.go(&[], false);
    assert_eq!(
        methods(&asked),
        ["initialized", "model/list", "skills/list", "thread/start"]
    );
    assert_eq!(
        (&asked[0]["id"], asked[3]["params"]["cwd"].as_str()),
        (&Value::Null, Some("/r"))
    );
    // The message waits for the conversation, and goes to it.
    assert_eq!(c.say("u", "Look"), Vec::<Value>::new());
    c.hear([done(&asked[3], opened())]);
    let turn = c.go(&[], false);
    let params = &turn[0]["params"];
    assert!(params.get("sandboxPolicy").is_none());
    assert!(params.get("serviceTier").is_none());
    assert_eq!(
        (
            methods(&turn),
            params["threadId"].as_str(),
            params["clientUserMessageId"].as_str(),
            params["input"][0]["text"].as_str(),
            params.get("model"),
            params.get("approvalPolicy")
        ),
        (
            vec!["turn/start"],
            Some(THREAD),
            Some("u"),
            Some("Look"),
            None,
            None
        )
    );
    assert_eq!(
        (c.talk.session.as_deref(), c.talk.head().model.as_deref()),
        (Some(THREAD), Some("gpt"))
    );
    assert_eq!((c.status(), c.go(&[], false)), (Status::Working, vec![]));
}

#[test]
fn a_message_goes_with_its_files_and_what_was_said_before() {
    let mut c = Chat::open();
    let message = Message {
        id: "u".into(),
        text: "Look".into(),
        files: vec!["/a/b.rs".into(), "/a/c.png".into()],
        now: false,
    };
    let lines = c.want(Want {
        message: Some(&message),
        before: Some("we spoke"),
        ..Want::default()
    });
    let input = &lines[0]["params"]["input"];
    assert_eq!(
        (
            input[1]["text"].as_str(),
            input[2]["path"].as_str(),
            &input[3]
        ),
        (
            Some("Look\n\n[File: /a/b.rs]\n[Image: /a/c.png]"),
            Some("/a/c.png"),
            &Value::Null
        )
    );
    assert!(input[0]["text"].as_str().unwrap().contains("we spoke"));
    let mut out = Heard::default();
    c.bridge.wrote(&lines[0], 1, &mut out);
    assert_eq!(out.events, [Event::Sent(message)]);
}

#[test]
fn codex_inherits_its_tier_until_a_choice_and_standard_overrides_fast() {
    let mut c = Chat::new(Begin::New(String::new()));
    let hello = c.go(&[], false);
    c.hear([done(&hello[0], json!({}))]);
    let asked = c.go(&[], false);
    let mut initial = opened();
    initial["serviceTier"] = "priority".into();
    c.hear([done(&asked[3], initial)]);
    for (id, speed, expected) in [
        ("a", None, None),
        ("b", Some("default"), Some("default")),
        ("c", Some("default"), Some("default")),
        ("d", None, Some("priority")),
    ] {
        c.settings.speed = speed.map(String::from);
        let turn = c.say(id, "check");
        assert_eq!(
            turn[0]["params"].get("serviceTier"),
            expected.map(Value::from).as_ref()
        );
        c.hear([
            started(id),
            done(&turn[0], json!({})),
            mine(id),
            over(json!({"id":id,"status":"completed"})),
        ]);
    }
}

#[test]
fn a_turn_is_begun_with_what_was_chosen_and_a_choice_can_be_taken_back() {
    let mut c = Chat::open();
    c.settings = Settings {
        model: Some("mini".into()),
        effort: Some("low".into()),
        speed: Some("priority".into()),
        access: Some(Access::Full),
        usual: None,
    };
    let turn = c.say("u", "x");
    let params = &turn[0]["params"];
    assert_eq!(
        json!([
            params["model"],
            params["effort"],
            params["serviceTier"],
            params["approvalPolicy"],
            params["sandboxPolicy"]["type"]
        ]),
        json!(["mini", "low", "priority", "never", "dangerFullAccess"])
    );
    c.hear([started("1"), done(&turn[0], json!({})), mine("u"), whole()]);
    c.settings = Settings::default();
    let turn = c.say("v", "y");
    let params = &turn[0]["params"];
    assert_eq!(
        json!([
            params["model"],
            params["effort"],
            params.get("serviceTier"),
            params["approvalPolicy"],
            params["sandboxPolicy"]["type"]
        ]),
        json!(["gpt", "medium", null, "on-request", "readOnly"])
    );
    assert!(params.get("serviceTier").is_some());
    let policies = [Access::Plan, Access::Ask, Access::Edits].map(|a| {
        let (policy, sandbox) = rights(a);
        (policy, sandbox["type"].as_str().unwrap().to_owned())
    });
    assert_eq!(
        policies,
        [
            ("on-request", "readOnly".into()),
            ("untrusted", "workspaceWrite".into()),
            ("on-request", "workspaceWrite".into())
        ]
    );
}

#[test]
fn a_conversation_is_gone_on_with_cut_and_copied() {
    let open = |begin: Begin| {
        let mut c = Chat::new(begin);
        let hello = c.go(&[], false);
        c.hear([done(&hello[0], json!({}))]);
        let line = c.go(&[], false).pop().unwrap();
        (c, line)
    };
    let (mut c, line) = open(Begin::Resume {
        session: "old".into(),
        at: Some("t2".into()),
    });
    assert_eq!(
        (line["method"].as_str(), line["params"]["threadId"].as_str()),
        (Some("thread/resume"), Some("old"))
    );
    c.hear([done(&line, opened())]);
    let cut = c.go(&[], false);
    assert_eq!(
        (methods(&cut), cut[0]["params"]["beforeTurnId"].as_str()),
        (vec!["thread/revert"], Some("t2"))
    );
    // One of the older kind can't be cut, only copied.
    c.hear([refused(&cut[0], "legacy")]);
    let copy = c.go(&[], false);
    assert_eq!(
        (methods(&copy), copy[0]["params"]["beforeTurnId"].as_str()),
        (vec!["thread/fork"], Some("t2"))
    );
    c.hear([done(&copy[0], json!({"thread": {"id": "new"}}))]);
    assert_eq!(
        (c.talk.session.as_deref(), c.talk.items().len()),
        (Some("new"), 0)
    );

    let (mut c, line) = open(Begin::Resume {
        session: "old".into(),
        at: Some("t2".into()),
    });
    c.hear([done(&line, opened())]);
    let cut = c.go(&[], false);
    c.hear([done(&cut[0], json!({}))]);
    assert_eq!(c.say("u", "x")[0]["params"]["threadId"], "old");

    let (_, line) = open(Begin::Copy {
        from: "old".into(),
        session: String::new(),
        at: None,
    });
    assert_eq!(
        (
            line["method"].as_str(),
            &line["params"]["beforeTurnId"],
            line["params"]["threadId"].as_str()
        ),
        (Some("thread/fork"), &Value::Null, Some("old"))
    );
}

#[test]
fn a_conversation_open_in_a_terminal_is_told_and_tried_again_with_the_next_message() {
    let mut c = Chat::new(Begin::Resume {
        session: "old".into(),
        at: None,
    });
    let hello = c.go(&[], false);
    c.hear([done(&hello[0], json!({}))]);
    let asked = c.go(&[], false);
    c.say("u", "x");
    c.hear([refused(&asked[3], "thread has an active writer")]);
    let last = c.talk.items().last().unwrap();
    assert!(matches!(&last.body, Body::Error(p) if p.why == Why::InTerminal));
    // It is not tried over and over.
    assert_eq!((c.go(&[], false), c.talk.head().queue.len()), (vec![], 1));
    assert_eq!(methods(&c.say("v", "again")), ["thread/resume"]);
}

#[test]
fn a_message_joins_the_turn_that_goes_on() {
    let mut c = Chat::open();
    let turn = c.say("u", "x");
    // The turn has no name yet.
    assert_eq!(c.say("v", "and this"), Vec::<Value>::new());
    c.hear([done(&turn[0], json!({"turn": {"id": "1"}}))]);
    assert_eq!(c.go(&[], false), Vec::<Value>::new());
    c.hear([started("1")]);
    let steer = c.go(&[], false);
    assert_eq!(
        (
            methods(&steer),
            steer[0]["params"]["expectedTurnId"].as_str()
        ),
        (vec!["turn/steer"], Some("1"))
    );
    // One after another.
    assert_eq!(c.say("w", "and that"), Vec::<Value>::new());
    c.hear([done(&steer[0], json!({"turnId": "1"}))]);
    assert_eq!(methods(&c.go(&[], false)), ["turn/steer"]);
    c.hear([mine("u"), mine("v")]);
    let said = |id: &str| match &c.talk.item(id).unwrap().body {
        Body::User(s) => (s.mid, s.reached, s.turn.clone()),
        other => panic!("{other:?}"),
    };
    assert_eq!(said("u"), (false, Reached::Taken, Some("1".into())));
    assert_eq!(said("v"), (true, Reached::Taken, None));
    assert_eq!(said("w"), (true, Reached::Sent, None));
}

#[test]
fn a_steering_write_after_the_turn_does_not_invent_a_turn_or_release_a_stopped_queue() {
    for (finish, ready) in [
        (whole(), true),
        (over(json!({"status":"interrupted"})), false),
        (
            over(json!({"status":"failed","error":{"message":"failed"}})),
            false,
        ),
    ] {
        let mut c = Chat::begun();
        c.talk.queue(
            Message {
                id: "v".into(),
                text: "why".into(),
                ..Message::default()
            },
            true,
        );
        let steer = c.bridge.next(&Want {
            settings: c.settings.clone(),
            message: c.talk.due(),
            mid: true,
            ..Want::default()
        });
        assert_eq!(methods(&steer), ["turn/steer"]);
        c.hear([finish]);
        c.bridge = Codex::load(c.bridge.save()).unwrap();
        let mut out = Heard::default();
        c.bridge.wrote(&steer[0], c.at + 1, &mut out);
        c.at += 1;
        for event in out.events {
            c.talk.hear(event, c.at);
        }
        assert!(c.talk.idle());
        assert_eq!(c.talk.turns(), 1);
        assert!(c.talk.due().is_none());
        c.bridge = Codex::load(c.bridge.save()).unwrap();
        c.hear([refused(&steer[0], "no active turn to steer")]);
        assert_eq!(c.talk.head().queue.len(), 1);
        assert_eq!(c.talk.head().queue[0].text, "why");
        assert_eq!(c.talk.due().is_some(), ready);
        assert_eq!(c.talk.queue_paused(), !ready);
        let go = c.go(&[], false);
        if ready {
            assert_eq!(methods(&go), ["turn/start"]);
        } else {
            assert!(go.is_empty());
        }
    }
}

#[test]
fn a_message_that_cannot_join_the_turn_goes_after_it() {
    // Before the turn is over, and after it.
    for late in [false, true] {
        let mut c = Chat::begun();
        let steer = c.say("v", "y");
        let no = refused(&steer[0], "no active turn to steer");
        if late {
            c.hear([whole(), no]);
        } else {
            c.hear([no]);
            assert_eq!(c.go(&[], false), Vec::<Value>::new());
            c.hear([whole()]);
        }
        let turn = c.go(&[], false);
        assert_eq!(
            (
                methods(&turn),
                turn[0]["params"]["clientUserMessageId"].as_str()
            ),
            (vec!["turn/start"], Some("v")),
            "late: {late}"
        );
    }
}

#[test]
fn a_turn_that_is_refused_leaves_the_message_with_the_person() {
    let mut c = Chat::open();
    let turn = c.say("u", "x");
    c.hear([refused(&turn[0], "no such model")]);
    assert_eq!(
        (
            c.talk.idle(),
            c.talk.head().queue[0].id.clone(),
            c.go(&[], false)
        ),
        (true, "u".into(), vec![])
    );
    assert!(
        matches!(&c.talk.items()[0].body, Body::Error(p) if p.text == "no such model"),
        "{:?}",
        c.talk.items()
    );
}

#[test]
fn a_stop_waits_for_the_name_of_the_turn_and_is_said_once() {
    let mut c = Chat::open();
    let turn = c.say("u", "x");
    assert_eq!(c.go(&[], true), Vec::<Value>::new());
    c.hear([done(&turn[0], json!({"turn": {"id": "1"}}))]);
    assert_eq!(c.go(&[], true), Vec::<Value>::new());
    c.hear([started("1"), mine("u")]);
    let stop = c.go(&[], true);
    assert_eq!(
        (methods(&stop), stop[0]["params"]["turnId"].as_str()),
        (vec!["turn/interrupt"], Some("1"))
    );
    assert_eq!(c.go(&[], true), Vec::<Value>::new());
    c.hear([
        done(&stop[0], json!({})),
        over(json!({"status": "interrupted"})),
    ]);
    assert_eq!((c.talk.idle(), c.notes()), (true, vec![&Note::Stopped]));
    // The next turn can be stopped, too.
    c.say("v", "y");
    c.hear([started("2")]);
    assert_eq!(methods(&c.go(&[], true)), ["turn/interrupt"]);
}

#[test]
fn a_message_codex_wrote_down_is_taken_and_one_cut_by_a_stop_is_not() {
    let mut c = Chat::begun();
    for id in ["a", "b"] {
        let steer = c.say(id, id);
        c.hear([done(&steer[0], json!({}))]);
    }
    c.hear([mine("a"), over(json!({"status": "interrupted"}))]);
    let queue = &c.talk.head().queue;
    assert_eq!(
        (
            queue[0].id.as_str(),
            queue.len(),
            c.talk.item("a").is_some(),
            c.talk.item("b").is_some(),
            c.talk.due()
        ),
        ("b", 1, true, false, None)
    );
}

#[test]
fn endings_differ_and_only_a_whole_turn_lets_the_queue_go() {
    let limit = json!({"status": "failed", "error": {"message": "used up", "codexErrorInfo": "usageLimitExceeded"}});
    let login =
        json!({"status": "failed", "error": {"message": "", "codexErrorInfo": "unauthorized"}});
    let other = json!({"status": "failed", "error": {"message": "broken", "codexErrorInfo": {"httpConnectionFailed": {}}}});
    let often = json!({"status": "failed", "error": {"message": "slower", "codexErrorInfo": "rateLimitExceeded"}});
    for (turn, why) in [
        (limit, Some(Why::Limit { until: Some(9_000) })),
        (login, Some(Why::LoggedOut)),
        (other, Some(Why::Other)),
        (often, Some(Why::Other)),
        (json!({"status": "completed"}), None),
    ] {
        let mut c = Chat::begun();
        c.talk.queue(
            Message {
                id: "q".into(),
                ..Message::default()
            },
            false,
        );
        c.hear([
            json!({"method": "account/rateLimits/updated", "params": {"rateLimits": {"primary": {"usedPercent": 100, "resetsAt": 9}, "secondary": {"usedPercent": 40, "resetsAt": 99}}}}),
            news("error", json!({"willRetry": true, "error": {"message": "network"}})),
        ]);
        assert!(
            matches!(&c.talk.head().hold, Some(Hold::Retry { why: RetryWhy::Words(w), .. }) if w == "network")
        );
        c.hear([says("m", "back again")]);
        assert_eq!(c.talk.head().hold, None);
        c.hear([over(turn)]);
        let broken = match &c.talk.items().last().unwrap().body {
            Body::Error(p) => Some(p.why.clone()),
            _ => None,
        };
        assert_eq!(c.talk.due().is_some(), why.is_none());
        assert_eq!(broken, why);
    }
}

#[test]
fn words_come_streamed_and_whole_and_thoughts_apart() {
    let mut c = Chat::begun();
    let thought = |method: &str, more: Value| {
        let mut p = json!({"itemId": "r"});
        for (k, v) in more.as_object().unwrap() {
            p[k] = v.clone();
        }
        news(&format!("item/reasoning/{method}"), p)
    };
    c.hear([
        thought("summaryPartAdded", json!({"summaryIndex": 0})),
        thought("summaryTextDelta", json!({"delta": "one"})),
        thought("summaryPartAdded", json!({"summaryIndex": 1})),
        thought("summaryTextDelta", json!({"delta": "two"})),
        news(
            "item/agentMessage/delta",
            json!({"itemId": "m", "delta": "при"}),
        ),
        news(
            "item/agentMessage/delta",
            json!({"itemId": "m", "delta": "вет"}),
        ),
        says("m", "привет"),
        item(
            true,
            json!({"type": "reasoning", "id": "empty", "summary": []}),
        ),
    ]);
    let items = &c.talk.items()[1..];
    assert_eq!(items.len(), 2);
    assert!(matches!(&items[0].body, Body::Thought { text } if text == "one\n\ntwo"));
    assert_eq!((c.texts(), items[1].over), (vec!["привет"], true));
}

#[test]
fn a_command_that_outlives_the_turn_goes_on_in_the_list() {
    let mut c = Chat::begun();
    c.hear([
        command("a", "inProgress"),
        command("b", "inProgress"),
        command("c", "inProgress"),
        news(
            "item/commandExecution/outputDelta",
            json!({"itemId": "a", "delta": "li"}),
        ),
    ]);
    assert_eq!(c.step("a").out, "li");
    c.hear([command("a", "completed"), whole()]);
    let jobs = &c.talk.head().jobs;
    assert_eq!(
        (
            c.talk.idle(),
            c.step("a").state,
            c.step("a").out.as_str(),
            c.step("b").state,
            jobs.len(),
            jobs[0].title.as_str()
        ),
        (
            true,
            StepState::Done,
            "out",
            StepState::Runs,
            2,
            "npm run dev"
        )
    );
    // Which of them ended with the turn only Codex knows.
    let list = c.go(&[], false);
    assert_eq!(
        (methods(&list), c.go(&[], false)),
        (vec!["thread/backgroundTerminals/list"], vec![])
    );
    c.hear([done(&list[0], json!({"data": [{"processId": "pb"}]}))]);
    assert_eq!(
        (c.step("b").state, c.step("c").state),
        (StepState::Runs, StepState::Stopped)
    );
    c.hear([command("b", "completed"), command("c", "failed")]);
    assert_eq!(
        (
            c.step("b").state,
            c.step("b").out.as_str(),
            c.step("c").state,
            c.talk.quiet()
        ),
        (StepState::Done, "out", StepState::Stopped, true)
    );
}

#[test]
fn a_command_in_the_background_is_stopped_once() {
    for codex_tells in [true, false] {
        stop_a_command(codex_tells);
    }
}

fn stop_a_command(codex_tells: bool) {
    let mut c = Chat::begun();
    c.hear([command("b", "inProgress"), whole()]);
    let list = c.go(&[], false);
    c.hear([done(&list[0], json!({"data": [{"processId": "pb"}]}))]);
    let jobs = ["pb".to_owned(), "nobody".into()];
    let stop = || Want {
        stop_jobs: &jobs,
        ..Want::default()
    };
    let lines = c.want(stop());
    assert_eq!(
        (methods(&lines), lines[0]["params"]["processId"].as_str()),
        (vec!["thread/backgroundTerminals/terminate"], Some("pb"))
    );
    c.write(&lines);
    assert_eq!(c.want(stop()), Vec::<Value>::new());
    if codex_tells {
        c.hear([command("b", "failed")]);
        assert_eq!(c.step("b").state, StepState::Stopped);
        return;
    }
    // Codex says nothing of its end: it is asked.
    c.hear([done(&lines[0], json!({"terminated": true}))]);
    let list = c.go(&[], false);
    c.hear([done(&list[0], json!({"data": []}))]);
    assert_eq!(
        (c.step("b").state, c.talk.quiet()),
        (StepState::Stopped, true)
    );
}

#[test]
fn an_acknowledged_stop_expires_only_that_command_after_two_seconds() {
    let mut c = Chat::begun();
    c.hear([
        command("b", "inProgress"),
        command("c", "inProgress"),
        whole(),
    ]);
    let list = c.go(&[], false);
    let live = json!({"data": [{"processId": "pb"}, {"processId": "pc"}]});
    c.hear([done(&list[0], live.clone())]);
    let jobs = ["pb".to_owned(), "pc".to_owned()];
    let stop = c.want(Want {
        stop_jobs: &jobs,
        ..Default::default()
    });
    assert_eq!(stop.len(), 2);
    c.write(&stop);
    c.hear([
        refused(&stop[1], "try later"),
        done(&stop[0], json!({"terminated":true})),
    ]);
    let deadline = c.at + 2_000;
    let list = c.go(&[], false);
    c.hear([done(&list[0], live)]);
    // The engine can restart while the final event is missing.
    c.bridge = serde_json::from_value(c.bridge.save()).unwrap();
    assert_eq!(c.bridge.reply_by(), Some(deadline));
    let mut heard = Heard::default();
    c.bridge.expire_replies(deadline - 1, &mut heard);
    assert!(heard.events.is_empty());
    c.bridge.expire_replies(deadline, &mut heard);
    assert_eq!(heard.events.len(), 1);
    for event in heard.events {
        c.talk.hear(event, deadline);
    }
    assert_eq!(c.step("b").state, StepState::Stopped);
    assert_eq!(c.step("c").state, StepState::Runs);
    assert_eq!(c.talk.head().jobs.len(), 1);
    assert_eq!(c.talk.head().jobs[0].id, "pc");
    assert_ne!(c.bridge.reply_by(), Some(deadline));
    c.hear([command("b", "completed")]);
    assert_eq!(c.step("b").state, StepState::Stopped);
    assert_eq!(c.step("b").out, "out");
    assert_eq!(c.talk.head().jobs.len(), 1);
}

fn kid_works(c: &mut Chat<Codex>) {
    c.hear([
        item(
            true,
            json!({"type": "subAgentActivity", "kind": "started", "id": "s", "agentPath": "/root/find_it", "agentThreadId": "kid"}),
        ),
        within("kid", "turn/started", json!({"turn": {"id": "7"}})),
    ]);
}

#[test]
fn leave_only_cleans_an_open_thread_and_interrupts_each_child_once() {
    let opening = Chat::new(Begin::New("other".into()));
    assert!(opening.bridge.leave().is_empty());
    let mut c = Chat::begun();
    kid_works(&mut c);
    let leave = c.bridge.leave();
    assert_eq!(
        methods(&leave),
        [
            "turn/interrupt",
            "thread/backgroundTerminals/clean",
            "thread/unsubscribe"
        ]
    );
    assert_eq!(leave[0]["params"], json!({"threadId":"kid", "turnId":"7"}));
    assert!(leave[1..].iter().all(|l| l["params"]["threadId"] == THREAD));
    c.write(&leave[..1]);
    assert_eq!(
        methods(&c.bridge.leave()),
        ["thread/backgroundTerminals/clean", "thread/unsubscribe"]
    );
}

#[test]
fn a_sub_agent_lives_in_its_row_beyond_the_turn() {
    let mut c = Chat::begun();
    kid_works(&mut c);
    assert_eq!(c.talk.head().jobs[0].title, "find it");
    // Told a second time, by another item.
    c.hear([
        item(true, json!({"type": "collabAgentToolCall", "tool": "spawnAgent", "id": "s2", "receiverThreadIds": ["kid"]})),
        whole(),
    ]);
    assert_eq!(
        (
            c.step("s").state,
            c.talk.head().jobs[0].back,
            c.talk.item("s2")
        ),
        (StepState::Runs, true, None)
    );
    let inner = |i: Value| within("kid", "item/completed", json!({"item": i}));
    c.hear([
        inner(json!({"type": "commandExecution", "id": "x", "command": "ls", "status": "completed"})),
        // It has a helper of its own: that one shows in the same row.
        inner(json!({"type": "subAgentActivity", "kind": "started", "id": "k", "agentPath": "/root/a/b", "agentThreadId": "grand"})),
        within("grand", "turn/started", json!({"turn": {"id": "8"}})),
    ]);
    assert_eq!(c.talk.head().jobs.len(), 1);
    assert_eq!(c.talk.head().jobs[0].id, "kid");
    c.hear([
        within("grand", "item/started", json!({"item": {"type": "commandExecution", "id": "y", "command": "pwd", "status": "inProgress"}})),
        within("grand", "turn/completed", json!({"turn": {"status": "completed"}})),
        inner(json!({"type": "agentMessage", "id": "m", "text": "Found", "phase": "final_answer"})),
        within("kid", "turn/completed", json!({"turn": {"status": "completed"}})),
    ]);
    let row = c.step("s");
    assert_eq!(
        (row.state, row.out.as_str(), row.count, c.talk.quiet()),
        (StepState::Done, "Found", 3, true)
    );
}

#[test]
fn a_background_review_keeps_its_live_step_and_the_first_twelve_thousand_characters() {
    let mut c = Chat::begun();
    kid_works(&mut c);
    c.hear([whole()]);
    let command = json!({"type":"commandExecution","id":"x","command":"pwd","status":"inProgress"});
    c.hear([within("kid", "item/started", json!({"item":command}))]);
    assert!(c.talk.head().jobs[0].back);
    assert!(c.talk.head().jobs[0].now.contains("pwd"));
    let message = |id, phase, words| {
        within(
            "kid",
            "item/completed",
            json!({
                "item": {"id":id, "type":"agentMessage", "text":words, "phase":phase}
            }),
        )
    };
    c.hear([message("1", "commentary", "Looking")]);
    let row = c.step("s");
    assert_eq!(row.count, 1);
    assert!(matches!(&row.inner[1].what, InnerWhat::Says { text } if text == "Looking"));
    let report = "🛍".repeat(12_000);
    c.hear([message("2", "final_answer", &format!("{report}overflow"))]);
    assert!(!c.bridge.save().to_string().contains("overflow"));
    c.hear([within(
        "kid",
        "turn/completed",
        json!({"turn":{"status":"completed"}}),
    )]);
    assert!(c.talk.head().jobs.is_empty());
    assert_eq!(c.step("s").state, StepState::Done);
    assert_eq!(c.step("s").out, format!("{report}…"));
}

#[test]
fn a_sub_agent_ends_within_the_turn_or_is_stopped() {
    let mut c = Chat::begun();
    kid_works(&mut c);
    let jobs = ["kid".to_owned()];
    let stop = || Want {
        stop_jobs: &jobs,
        ..Want::default()
    };
    let lines = c.want(stop());
    assert_eq!(
        (
            methods(&lines),
            lines[0]["params"]["threadId"].as_str(),
            lines[0]["params"]["turnId"].as_str()
        ),
        (vec!["turn/interrupt"], Some("kid"), Some("7"))
    );
    c.write(&lines);
    assert_eq!(c.want(stop()), Vec::<Value>::new());
    // The turn of the conversation itself can still be stopped.
    assert_eq!(methods(&c.go(&[], true)), ["turn/interrupt"]);
    c.hear([within(
        "kid",
        "turn/completed",
        json!({"turn": {"status": "interrupted"}}),
    )]);
    assert_eq!(
        (c.step("s").state, c.talk.head().jobs.len(), c.status()),
        (StepState::Stopped, 0, Status::Working)
    );
}

#[test]
fn questions_are_asked_answered_and_withdrawn() {
    let run = "item/commandExecution/requestApproval";
    let answers = |answer: Answer| {
        let mut c = Chat::begun();
        c.hear([asks(
            json!(5),
            run,
            json!({"command": "/bin/sh -lc 'rm x'", "reason": "to clean"}),
        )]);
        assert_eq!(c.status(), Status::Blocked);
        assert!(matches!(
            &c.talk.head().asks[0].what,
            AskWhat::Leave { act: Act::Run { command, .. }, why, always: Some(_), .. } if command == "rm x" && why == "to clean"
        ));
        let lines = c.go(&[("5".into(), answer)], false);
        assert_eq!(
            (c.status(), lines[0]["id"].as_u64()),
            (Status::Working, Some(5))
        );
        lines[0]["result"]["decision"].as_str().unwrap().to_owned()
    };
    assert_eq!(
        [Answer::Allow, Answer::Always, Answer::Deny("why".into())].map(answers),
        ["accept", "acceptForSession", "decline"]
    );
    let mut c = Chat::begun();
    c.hear([
        asks(json!("a"), run, json!({"command": "ls"})),
        news("serverRequest/resolved", json!({"requestId": "a"})),
    ]);
    assert_eq!(
        (c.status(), c.go(&[("a".into(), Answer::Allow)], false)),
        (Status::Working, vec![])
    );
    // Nobody here can answer these: no is better than silence.
    let mut stranger = asks(json!(2), run, json!({}));
    stranger["params"]["threadId"] = "stranger".into();
    c.hear([asks(json!(1), "x/y", json!({})), stranger]);
    let no = c.go(&[], false);
    assert_eq!(
        (no.len(), no[0]["error"]["code"].as_i64(), c.go(&[], false)),
        (2, Some(-32601), vec![])
    );
}

#[test]
fn leave_to_change_files_shows_the_change() {
    let mut c = Chat::begun();
    c.hear([
        item(false, json!({"type": "fileChange", "id": "f", "status": "inProgress", "changes": [{"path": "/r/a", "kind": {"type": "update"}, "diff": "@@ -1 +1 @@\n-a\n+b\n"}]})),
        asks(json!(1), "item/fileChange/requestApproval", json!({"itemId": "f", "grantRoot": "/r"})),
    ]);
    let AskWhat::Leave { edits, rights, .. } = &c.talk.head().asks[0].what else {
        panic!()
    };
    assert_eq!(
        (edits[0].added, edits[0].removed, &rights[..]),
        (1, 1, &[Right::Write("/r".into())][..])
    );
}

#[test]
fn a_card_says_what_is_being_given_and_gives_that() {
    let ask = |method: &str, params: Value, answer: Answer| {
        let mut c = Chat::begun();
        c.hear([asks(json!(1), method, params)]);
        let what = c.talk.head().asks[0].what.clone();
        let lines = c.go(&[("1".into(), answer)], false);
        (what, lines[0]["result"].clone())
    };
    let rights = json!({"network": {"enabled": true}});
    let (what, given) = ask(
        "item/permissions/requestApproval",
        json!({"reason": "needed", "permissions": rights}),
        Answer::Allow,
    );
    assert_eq!(
        (what, given),
        (
            AskWhat::Rights {
                rights: vec![Right::Network],
                why: "needed".into()
            },
            json!({"permissions": rights, "scope": "turn"})
        )
    );
    let server = "mcpServer/elicitation/request";
    let form = |schema: Value| json!({"serverName": "shop", "message": "May I?", "_meta": {"persist": ["session", "always"], "tool_params": {"to": "a@b"}}, "mode": "form", "requestedSchema": schema});
    let (what, given) = ask(server, form(json!({"properties": {}})), Answer::Always);
    assert!(
        matches!(&what, AskWhat::Leave { act: Act::Other { name, input }, always: Some(_), only_no: false, .. } if name == "shop" && input.contains("a@b"))
    );
    assert_eq!(given["_meta"]["persist"], "session");
    let page = json!({"serverName":"shop", "url":"https://shop.invalid/cart", "_meta":{"persist":["once"]}});
    let (what, given) = ask(server, page.clone(), Answer::Allow);
    assert!(
        matches!(what, AskWhat::Leave {act:Act::Other { name, input }, always:None, ..}
        if name=="shop" && input=="https://shop.invalid/cart")
    );
    assert_eq!(given["action"], "accept");
    assert_eq!(ask(server, page, Answer::Always).1["action"], "decline");
    assert_eq!(
        ask(server, form(json!({"required":["name"]})), Answer::Allow).1["action"],
        "decline"
    );
    let (what, given) = ask(
        server,
        form(json!({"required": ["name"]})),
        Answer::Deny(String::new()),
    );
    assert!(matches!(
        what,
        AskWhat::Leave {
            only_no: true,
            always: None,
            ..
        }
    ));
    assert_eq!(given["action"], "decline");
    let chosen = BTreeMap::from([("color".to_owned(), vec!["red".to_owned()])]);
    let (what, given) = ask(
        "item/tool/requestUserInput",
        json!({"questions": [{"id": "color", "header": "Colour", "question": "Which?", "options": [{"label": "red", "description": ""}]}]}),
        Answer::Chosen(chosen),
    );
    assert!(
        matches!(&what, AskWhat::Questions { questions } if questions[0].options[0].label == "red" && !questions[0].attachments)
    );
    assert_eq!(given, json!({"answers": {"color": {"answers": ["red"]}}}));
    let (what, _) = ask(
        "item/tool/requestUserInput",
        json!({"questions":[
            {"id":"custom","question":"Which?","isOther":true,"options":[{"label":"red"}]},
            {"id":"secret","question":"Key?","isOther":true,"isSecret":true},
            {"id":"plain","question":"What?"}
        ]}),
        Answer::Chosen(BTreeMap::new()),
    );
    assert!(
        matches!(what,AskWhat::Questions{questions} if questions.iter().map(|q|q.attachments).eq([true,false,true]))
    );
}

#[test]
fn a_sub_agents_question_outlives_the_turn() {
    let mut c = Chat::begun();
    kid_works(&mut c);
    let mut ask = asks(
        json!(3),
        "item/commandExecution/requestApproval",
        json!({"command": "ls"}),
    );
    ask["params"]["threadId"] = "kid".into();
    c.hear([ask, whole()]);
    assert_eq!(
        (c.status(), c.talk.head().asks[0].from.as_deref()),
        (Status::Blocked, Some("kid"))
    );
    c.go(&[("3".into(), Answer::Allow)], false);
    assert_eq!(c.status(), Status::Idle);
}

#[test]
fn a_conversation_is_made_shorter_by_a_message() {
    let mut c = Chat::begun();
    // It is a turn of its own.
    assert_eq!(c.say("c", "/compact"), Vec::<Value>::new());
    c.hear([whole()]);
    let lines = c.go(&[], false);
    assert_eq!(methods(&lines), ["thread/compact/start"]);
    assert!(c.talk.item("c").is_none());
    assert!(c.talk.compacting_request("c"));
    assert_eq!(c.talk.head().hold, Some(Hold::Compact));
    c.hear([
        done(&lines[0], json!({})),
        started("2"),
        item(false, json!({"type": "contextCompaction", "id": "k"})),
    ]);
    assert_eq!(c.talk.head().hold, Some(Hold::Compact));
    c.hear([
        item(true, json!({"type": "contextCompaction", "id": "k"})),
        over(json!({"id":"2","status":"completed"})),
    ]);
    assert!(!c.talk.compacting_request("c"));
    assert!(matches!(
        c.talk.item("c").unwrap().body,
        Body::Note(Note::Compacted { .. })
    ));
    assert_eq!(
        (&c.talk.head().hold, c.notes(), c.talk.idle()),
        (
            &None,
            vec![&Note::Compacted {
                from: None,
                to: None
            }],
            true
        )
    );
}

#[test]
fn what_codex_warns_of_is_told_once_and_its_plan_moves() {
    let mut c = Chat::begun();
    let warns = news("warning", json!({"message": "old config"}));
    let status = json!({"name": "shop", "status": "failed"});
    let fails = news("mcpServer/startupStatus/updated", status);
    c.hear([warns.clone(), fails.clone(), warns, fails]);
    let text = "old config".to_owned();
    let name = "shop".to_owned();
    assert_eq!(
        c.notes(),
        [&Note::Warning { text }, &Note::ServerFailed { name }]
    );
    let plan = |first: &str, second: &str| {
        let steps = [("Read", first), ("Fix", second)];
        let steps = steps.map(|(step, status)| json!({"step": step, "status": status}));
        news("turn/plan/updated", json!({"plan": steps}))
    };
    let states = |c: &Chat<Codex>| {
        c.talk
            .head()
            .tasks
            .iter()
            .map(|t| t.state)
            .collect::<Vec<_>>()
    };
    c.hear([plan("inProgress", "pending")]);
    assert_eq!(states(&c), [TaskState::Now, TaskState::Todo]);
    c.hear([plan("completed", "inProgress")]);
    assert_eq!(states(&c), [TaskState::Done, TaskState::Now]);
}

#[test]
fn it_tells_its_models_and_skills() {
    let mut c = Chat::new(Begin::New(String::new()));
    let hello = c.go(&[], false);
    c.hear([done(&hello[0], json!({}))]);
    let asked = c.go(&[], false);
    let mut out = Heard::default();
    let models = json!({"data": [{"model": "gpt", "displayName": "GPT", "description": "best", "hidden": false, "serviceTiers": [{"id": "priority", "name": "Fast"}], "supportedReasoningEfforts": [{"reasoningEffort": "low"}]}, {"model": "old", "hidden": true}]});
    let skills = json!({"data": [{"skills": [{"name": "review", "description": "Long", "interface": {"shortDescription": "Short"}, "enabled": true}, {"name": "off", "enabled": false}]}]});
    for line in [done(&asked[1], models), done(&asked[2], skills)] {
        c.bridge.heard(&line, &c.settings, 1, &mut out);
    }
    let offers = out.offers.unwrap();
    assert_eq!(
        (offers.models.len(), &offers.models[0].speeds[..]),
        (1, &[("priority".to_owned(), "Fast".to_owned())][..])
    );
    assert_eq!(offers.models[0].name, "GPT");
    assert_eq!(offers.models[0].about, "best");
    assert_eq!(offers.models[0].efforts, ["low"]);
    assert_eq!(
        offers.commands.unwrap(),
        [Command {
            name: "review".into(),
            about: "Short".into(),
            first: false
        }]
    );
}

#[test]
fn news_nobody_knows_are_told_and_harm_nothing() {
    let mut c = Chat::begun();
    c.hear([
        news("hologram/shown", json!({})),
        news("thread/status/changed", json!({})),
        item(true, json!({"type": "hologram", "id": "h"})),
        json!({"id": 99, "result": {}}),
        json!({"payload": "private text"}),
        json!({"method":"new/ask", "id": 101, "params": {"text":"private text"}}),
        news(
            "mcpServer/startupStatus/updated",
            json!({"status": "failed", "name": "shop"}),
        ),
        news(
            "mcpServer/startupStatus/updated",
            json!({"status": "failed", "name": "shop"}),
        ),
        whole(),
    ]);
    assert_eq!(
        (c.unknown.clone(), c.notes().len(), c.talk.idle()),
        (
            vec![
                "hologram/shown".into(),
                "item hologram".into(),
                "malformed message".into(),
                "request new/ask".into()
            ],
            1,
            true
        )
    );
}

/// The engine may end between any two lines: a bridge and a talk that were
/// written down there and read back go on as the ones that never stopped.
#[test]
fn a_turn_goes_on_from_any_line() {
    let lines = [
        news(
            "item/agentMessage/delta",
            json!({"itemId": "m", "delta": "I will "}),
        ),
        news(
            "item/agentMessage/delta",
            json!({"itemId": "m", "delta": "look"}),
        ),
        item(
            false,
            json!({"type": "fileChange", "id": "f", "status": "inProgress", "changes": [{"path": "/r/a", "kind": {"type": "add"}, "diff": "x\n"}]}),
        ),
        asks(
            json!(1),
            "item/fileChange/requestApproval",
            json!({"itemId": "f"}),
        ),
        item(
            true,
            json!({"type": "fileChange", "id": "f", "status": "completed", "changes": [{"path": "/r/a", "kind": {"type": "add"}, "diff": "x\n"}]}),
        ),
        asks(json!(2), "x/y", json!({})),
        command("a", "inProgress"),
        command("b", "inProgress"),
        item(
            true,
            json!({"type": "subAgentActivity", "kind": "started", "id": "s", "agentPath": "/root/find_it", "agentThreadId": "kid"}),
        ),
        within("kid", "turn/started", json!({"turn": {"id": "7"}})),
        within(
            "kid",
            "item/completed",
            json!({"item": {"type": "agentMessage", "id": "k", "text": "Found"}}),
        ),
        command("a", "completed"),
        news(
            "error",
            json!({"willRetry": true, "error": {"message": "network"}}),
        ),
        says("n", "Done"),
        whole(),
        within(
            "kid",
            "turn/completed",
            json!({"turn": {"status": "completed"}}),
        ),
        // The answer to the list of commands that go on: the sixth call.
        json!({"id": 6, "result": {"data": []}}),
    ];
    let told = |c: &Chat<Codex>| {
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
                c.bridge = Codex::load(bridge).unwrap();
            }
            c.hear([line.clone()]);
            written.extend(c.go(&[("1".into(), Answer::Allow)], false));
        }
        assert!(c.talk.quiet(), "{:?}", c.talk.head().jobs);
        (told(&c), written)
    };
    let whole = run(usize::MAX);
    assert_eq!(
        methods(&whole.1),
        ["answer", "answer", "thread/backgroundTerminals/list"]
    );
    for (stop, line) in lines.iter().enumerate() {
        assert_eq!(run(stop), whole, "written down before line {stop}: {line}");
    }
}

#[test]
fn the_persons_own_settings_are_the_first_lines_of_the_config() {
    let config = "# mine\nmodel = \"gpt-6\"\nmodel_reasoning_effort='high' # much\nnotify = [\"x\"]\n[profiles.a]\nmodel = \"small\"\n";
    let known = chosen_in(config);
    let words = (known.model.as_deref(), known.effort.as_deref());
    assert_eq!(words, (Some("gpt-6"), Some("high")));
    assert_eq!(chosen_in("model = 5\n"), Settings::default());
}

#[test]
fn configured_tier_and_closest_access_are_top_level_only() {
    for (approval, sandbox, expected) in [
        ("never", "danger-full-access", Some(Access::Full)),
        ("on-request", "read-only", Some(Access::Plan)),
        ("on-request", "workspace-write", Some(Access::Edits)),
        ("untrusted", "workspace-write", Some(Access::Ask)),
        ("untrusted", "read-only", Some(Access::Ask)),
        ("never", "read-only", Some(Access::Plan)),
        ("never", "workspace-write", Some(Access::Edits)),
        ("on-request", "danger-full-access", None),
    ] {
        let text = format!(
            r#"
            service_tier = 'fast'
            approval_policy = '{approval}'
            sandbox_mode = '{sandbox}'
            [profiles.site]
            service_tier = 'flex'
            sandbox_mode = 'workspace-write'
        "#
        );
        let settings = chosen_in(&text);
        assert_eq!(settings.access, expected);
        assert_eq!(settings.speed.as_deref(), Some("priority"));
    }
    assert_eq!(
        chosen_in("service_tier='flex'").speed.as_deref(),
        Some("flex")
    );
    assert_eq!(
        chosen_in(
            r#"notes = """
model = 'small'
service_tier = 'fast'
"""
[profiles.site]
approval_policy = 'never'
sandbox_mode = 'danger-full-access'"#
        ),
        Settings::default()
    );
    assert_eq!(chosen_in("service_tier = 'fast"), Settings::default());
}

#[test]
fn a_reroute_reports_both_the_new_model_and_the_change() {
    let mut c = Chat::begun();
    let mut out = Heard::default();
    let line = news(
        "model/rerouted",
        json!({"fromModel":"big","toModel":"small"}),
    );
    c.bridge.heard(&line, &c.settings, 1, &mut out);
    assert_eq!(
        out.events,
        [
            Event::Model("small".into()),
            Event::Note(Note::Model {
                from: "big".into(),
                to: "small".into()
            })
        ]
    );
}

#[test]
fn a_reroute_follows_the_live_turn_and_respects_a_newer_model_choice() {
    let mut c = Chat::begun();
    let changed = |turn: &str, to: &str| {
        news(
            "model/rerouted",
            json!({"turnId":turn,"fromModel":"big","toModel":to}),
        )
    };
    let mut hear = |selected: Option<&str>, line: Value| {
        let mut out = Heard::default();
        c.settings.model = selected.map(str::to_owned);
        c.bridge.heard(&line, &c.settings, 1, &mut out);
        out
    };
    for late in [
        changed("previous", "small"),
        changed("1", ""),
        changed("1", "big"),
        news("model/rerouted", json!({"turnId":"1","toModel":"small"})),
        within(
            "other",
            "model/rerouted",
            json!({"turnId":"1","fromModel":"big","toModel":"small"}),
        ),
    ] {
        let out = hear(Some("big"), late);
        assert!(out.events.is_empty() && out.model.is_none(), "{out:?}");
    }
    let current = changed("1", "small");
    let out = hear(Some("big"), current.clone());
    assert_eq!(out.model.as_deref(), Some("small"));
    for selected in [None, Some("other")] {
        let out = hear(selected, current.clone());
        assert_eq!(out.model, None);
        assert!(matches!(out.events.first(),Some(Event::Model(id)) if id == "small"));
    }
    hear(None, whole());
    let late = hear(Some("big"), current);
    assert!(late.events.is_empty() && late.model.is_none());
}

#[test]
fn subagent_messages_and_images_are_separate_steps() {
    let mut c = Chat::begun();
    c.hear([
        item(true,json!({"type":"collabAgentToolCall","id":"a","tool":"spawnAgent","prompt":"check","receiverThreadIds":["kid"]})),
        item(true,json!({"type":"collabAgentToolCall","id":"b","tool":"sendInput","prompt":"also test","receiverThreadIds":["kid"]})),
        item(true,json!({"type":"imageView","id":"c","path":"/shop/card.png"})),
        item(true,json!({"type":"imageGeneration","id":"d","savedPath":"/shop/hero.png","revisedPrompt":"cart"})),
    ]);
    assert!(matches!(&c.step("a").act,Act::Agent{prompt,..} if prompt=="check"));
    assert!(matches!(&c.step("b").act,Act::Tell{text,..} if text=="also test"));
    assert!(matches!(&c.step("c").act,Act::Read{path} if path=="/shop/card.png"));
    assert_eq!(c.step("c").pictures, ["/shop/card.png"]);
    assert!(matches!(&c.step("d").act,Act::Picture{prompt} if prompt=="cart"));
    assert_eq!(c.step("d").pictures, ["/shop/hero.png"]);
}

#[test]
fn a_retry_has_its_category_and_the_original_explanation() {
    let problem = json!({"codexErrorInfo": "serverOverloaded", "message": "server busy", "metadata": "internal"});
    assert!(
        matches!(retry(&problem), Hold::Retry {why: RetryWhy::Overloaded, detail: Some(msg), .. } if msg == "server busy")
    );
}

#[test]
fn a_refused_compaction_returns_to_the_queue_without_a_fake_user_turn() {
    let mut c = Chat::begun();
    c.hear([whole()]);
    let lines = c.say("c", "/compact");
    assert_eq!(methods(&lines), ["thread/compact/start"]);
    c.hear([refused(&lines[0], "not ready")]);
    assert!(c.talk.idle());
    assert!(c.talk.head().hold.is_none());
    assert!(c.talk.item("c").is_none());
    assert_eq!(c.talk.head().queue[0].text, "/compact");
    assert!(c.talk.due().is_none());
    assert!(c.go(&[], false).is_empty());
}

#[test]
fn the_turn_itself_is_a_receipt_but_a_childs_turn_is_not() {
    for completed in [false, true] {
        let mut c = Chat::open();
        let request = c.say("u", "shop");
        c.hear([within(
            "kid",
            "turn/started",
            json!({"turn":{"id":"child"}}),
        )]);
        assert_eq!(c.bridge.pending_setup(), Some(crate::Setup::Receipt));
        if !completed {
            c.hear([started("1")]);
            assert_eq!(c.bridge.pending_setup(), None);
        }
        c.hear([
            over(json!({"id":"1","status":"completed"})),
            refused(&request[0], "late"),
        ]);
        assert_eq!(c.bridge.pending_setup(), None);
        assert!(matches!(&c.talk.item("u").unwrap().body,
            Body::User(s) if s.reached == Reached::Taken && s.turn.as_deref() == Some("1")));
        assert!(c.talk.head().queue.is_empty());
        assert_eq!(methods(&c.say("v", "site")), ["turn/start"]);
    }
}

#[test]
fn an_unacknowledged_steer_is_never_sent_twice_even_after_replay() {
    for while_busy in [false, true] {
        let mut c = Chat::begun();
        let steer = c.say("v", "site");
        let due = c.at + 60_000;
        assert_eq!(c.bridge.receipt_due(), Some(due));
        if !while_busy {
            c.hear([whole()]);
        }
        c.bridge = Codex::load(c.bridge.save()).unwrap();
        let mut out = Heard::default();
        c.bridge.expire_replies(due - 1, &mut out);
        assert!(out.events.is_empty());
        assert_eq!(c.bridge.reply_by(), Some(due));
        c.bridge.expire_replies(due, &mut out);
        assert_eq!(out.events, [Event::Unconfirmed { id: "v".into() }]);
        for event in out.events {
            c.talk.hear(event, due);
        }
        assert_eq!(c.bridge.reply_by(), None);
        c.hear([refused(&steer[0], "no active turn")]);
        assert!(
            matches!(&c.talk.item("v").unwrap().body, Body::User(s) if s.reached == Reached::Unsure && s.mid)
        );
        assert_eq!(c.talk.busy(), while_busy);
        assert!(c.talk.head().queue.is_empty());
        assert!(c.go(&[], false).is_empty());
        c.hear([mine("v")]);
        assert!(
            matches!(&c.talk.item("v").unwrap().body, Body::User(s) if s.reached == Reached::Taken)
        );
        assert_eq!(
            methods(&c.say("w", "shop")),
            [if while_busy {
                "turn/steer"
            } else {
                "turn/start"
            }]
        );
    }
}

#[test]
fn seeing_the_steered_message_releases_the_next_one_before_the_rpc_reply() {
    let mut c = Chat::begun();
    let first = c.say("v", "shop");
    assert!(c.say("w", "site").is_empty());
    c.hear([mine("u")]);
    assert!(c.go(&[], false).is_empty());
    c.hear([mine("v")]);
    assert_eq!(c.bridge.receipt_due(), None);
    let next = c.go(&[], false);
    assert_eq!(methods(&next), ["turn/steer"]);
    assert_eq!(next[0]["params"]["clientUserMessageId"], "w");
    c.hear([refused(&first[0], "late"), mine("w"), whole()]);
    assert!(c.talk.head().queue.is_empty());
    assert_eq!(c.bridge.receipt_due(), None);
}

#[test]
fn the_agent_can_start_work_before_giving_the_turn_a_name() {
    for evidence in [
        mine("u"),
        news(
            "item/agentMessage/delta",
            json!({"itemId":"x","delta":"shop"}),
        ),
        asks(
            json!(7),
            "item/fileChange/requestApproval",
            json!({"itemId": "f", "grantRoot": "/r"}),
        ),
    ] {
        let mut c = Chat::open();
        let request = c.say("u", "shop");
        c.hear([
            mine("earlier"),
            news("thread/name/updated", json!({"name":"site"})),
        ]);
        assert_eq!(c.bridge.pending_setup(), Some(crate::Setup::Receipt));
        c.hear([evidence]);
        assert_eq!(c.bridge.pending_setup(), None);
        c.bridge = Codex::load(c.bridge.save()).unwrap();
        c.hear([started("1"), refused(&request[0], "late")]);
        assert!(c.talk.head().queue.is_empty());
        assert!(matches!(&c.talk.item("u").unwrap().body, Body::User(s)
            if s.reached == Reached::Taken && s.turn.as_deref() == Some("1")));
    }
}

mod review;

mod goals {
    use super::*;
    use talk::goal::{Access as Support, Action, Status as State};

    fn goal(status: &str) -> Value {
        json!({"threadId":THREAD,"objective":"check shop","status":status,"tokenBudget":7000,
               "tokensUsed":350,"timeUsedSeconds":21,"createdAt":120,"updatedAt":140})
    }
    fn support(c: &Chat<Codex>) -> goal::Controls {
        c.bridge.goal_controls(THREAD, &c.settings).unwrap()
    }
    fn request(c: &mut Chat<Codex>, action: Action) -> Value {
        let line = c.bridge.goal_request(&action).unwrap();
        c.write(std::slice::from_ref(&line));
        assert_eq!(support(c).access, Support::Pending);
        assert!(c.bridge.goal_request(&action).is_none());
        line
    }

    #[test]
    fn only_a_user_action_can_change_a_goal_and_a_provider_turn_is_not_echoed() {
        let mut c = Chat::<Codex>::begun();
        c.hear([whole()]);
        assert_eq!(support(&c).access, Support::Unknown);
        assert!(c.bridge.goal_controls("another", &c.settings).is_none());
        assert!(c.bridge.goal_request(&Action::Resume).is_none());
        let read = request(&mut c, Action::Read);
        assert_eq!(read["method"], "thread/goal/get");
        assert_eq!(read["params"], json!({"threadId":THREAD}));
        c.hear([done(&read, json!({"goal":null}))]);
        assert_eq!(
            support(&c),
            goal::Controls {
                access: Support::Ready,
                can_start: true
            }
        );
        let set = request(
            &mut c,
            Action::Set {
                objective: "check shop".into(),
                budget: Some(7000),
            },
        );
        assert_eq!(set["method"], "thread/goal/set");
        assert_eq!(
            set["params"],
            json!({"threadId":THREAD,"origin":"user","objective":"check shop","status":"active","tokenBudget":7000})
        );
        c.bridge = Codex::load(c.bridge.save()).unwrap();
        assert_eq!(support(&c).access, Support::Pending);
        assert!(c.go(&[], false).is_empty());
        c.hear([
            done(&set, json!({"goal":goal("active")})),
            started("second"),
        ]);
        assert!(c.talk.busy() && c.go(&[], false).is_empty());
        let view = c.talk.head().goal.as_ref().unwrap();
        assert_eq!((view.tokens, view.seconds), (Some(350), Some(21)));
        assert_eq!(view.status, State::Active);
        assert!(!support(&c).can_start);
        let pause = request(&mut c, Action::Pause);
        assert_eq!(
            pause["params"],
            json!({"threadId":THREAD, "origin":"user","status":"paused"})
        );
        c.hear([
            done(&pause, json!({"goal":goal("paused")})),
            over(json!({"id":"second","status":"completed"})),
        ]);
        assert!(support(&c).can_start);
        c.settings.access = Some(Access::Full);
        assert!(!support(&c).can_start);
        c.settings.access = None;
        let resume = request(&mut c, Action::Resume);
        assert_eq!(
            resume["params"],
            json!({"threadId":THREAD,"origin":"user","status":"active"})
        );
        c.hear([done(&resume, json!({"goal":goal("active")}))]);
        let clear = request(&mut c, Action::Clear);
        assert_eq!(clear["method"], "thread/goal/clear");
        assert_eq!(clear["params"], json!({"threadId":THREAD,"origin":"user"}));
        c.hear([done(&clear, json!({"cleared":true}))]);
        assert!(c.talk.head().goal.is_none() && c.go(&[], false).is_empty());
    }

    #[test]
    fn prefer_a_matching_live_goal_over_a_stale_response_or_a_subagent() {
        let mut c = Chat::<Codex>::open();
        let read = request(&mut c, Action::Read);
        let update = |g: Value| news("thread/goal/updated", json!({"goal":g}));
        c.hear([
            update(goal("budgetLimited")),
            done(&read, json!({"goal":goal("paused")})),
        ]);
        let mut wrong = goal("complete");
        wrong["threadId"] = "other".into();
        c.hear([
            update(wrong),
            update(goal("unknown")),
            within("child", "thread/goal/cleared", json!({})),
            json!({"method":"thread/goal/cleared","params":{}}),
        ]);
        assert_eq!(
            c.talk.head().goal.as_deref().unwrap().status,
            State::BudgetLimited
        );
        assert!(!support(&c).can_start);
        c.hear([news("thread/goal/cleared", json!({}))]);
        assert!(c.talk.head().goal.is_none());
    }

    #[test]
    fn rejecting_or_losing_a_goal_rpc_never_sends_or_retries_a_prompt() {
        for (error, access) in [
            ("goals feature is disabled", Support::Unsupported),
            ("permission denied", Support::Rejected),
        ] {
            let mut c = Chat::<Codex>::open();
            let read = request(&mut c, Action::Read);
            c.hear([refused(&read, error)]);
            assert_eq!(support(&c).access, access);
            assert!(c.go(&[], false).is_empty() && c.unknown.is_empty());
        }
        let mut c = Chat::<Codex>::open();
        let read = request(&mut c, Action::Read);
        c.bridge
            .expire_replies(c.at + 10_001, &mut Heard::default());
        c.hear([done(&read, json!({"goal":goal("active")}))]);
        assert!(c.talk.head().goal.is_none());
        assert_eq!(support(&c).access, Support::TimedOut);
        assert!(c.go(&[], false).is_empty());
    }
}

#[test]
fn a_mismatched_or_replayed_finish_cannot_advance_either_queue() {
    let mut c = Chat::begun();
    c.hear([whole()]);
    c.bridge = Codex::load(c.bridge.save()).unwrap();
    let turn = c.say("v", "site");
    c.talk.queue(
        Message {
            id: "next".into(),
            text: "later".into(),
            ..Default::default()
        },
        false,
    );
    // A replay of the preceding turn cannot stand in for the next receipt.
    c.hear([started("1"), whole()]);
    assert!(c.talk.busy() && c.talk.due().is_none());
    c.hear([done(&turn[0], json!({"turn":{"id":"current"}}))]);
    c.hear([
        started("other"),
        over(json!({"id":"other","status":"completed"})),
        started("current"),
        news("turn/completed", json!({"turn":{"status":"completed"}})),
        over(json!({"id":"current","status":"inProgress"})),
        over(json!({"id":"other","status":"completed"})),
        whole(),
    ]);
    assert!(c.talk.busy() && c.talk.due().is_none());
    assert_eq!(c.bridge.turn.as_deref(), Some("current"));
    let finish = over(json!({"id":"current","status":"completed"}));
    let mut out = Heard::default();
    c.bridge.heard(&finish, &c.settings, c.at, &mut out);
    assert!(out.confirmed_end);
    for event in out.events {
        c.talk.hear(event, c.at);
    }
    assert_eq!(c.talk.due().unwrap().id, "next");
    let mut replayed = Heard::default();
    c.bridge.heard(&finish, &c.settings, c.at, &mut replayed);
    assert!(replayed.events.is_empty() && !replayed.confirmed_end);
}
