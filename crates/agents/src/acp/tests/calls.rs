//! ACP calls as a sequence of updates, including messages after completion.
use super::*;
use talk::{Act, Body, Step, StepState, TaskState};

struct Stream {
    bridge: Box<dyn Bridge>,
    settings: Settings,
    turn: talk::Talk,
    at: Time,
}

impl Stream {
    fn new() -> Self {
        let (mut bridge, settings) = launch(Access::Ask);
        let msg = message();
        let w = Want {
            settings: settings.clone(),
            message: Some(&msg),
            ..Default::default()
        };
        take(&mut *bridge, &w, "session/prompt");
        let mut turn = talk::Talk::default();
        turn.hear(Event::Sent(msg), 0);
        Self {
            bridge,
            settings,
            turn,
            at: 0,
        }
    }
    fn send(&mut self, update: Value) {
        self.at += 1;
        let mut out = Heard::default();
        self.bridge.heard(
            &json!({"method":"session/update","params":{"sessionId":"a","update":update}}),
            &self.settings,
            self.at,
            &mut out,
        );
        for event in out.events {
            self.turn.hear(event, self.at);
        }
    }
    fn call(&mut self, key: &str, mut change: Value) {
        change["sessionUpdate"] = "tool_call_update".into();
        change["toolCallId"] = key.into();
        self.send(change);
    }
    fn step(&self, key: &str) -> &Step {
        let id = format!(":tool:{key}");
        self.turn
            .items()
            .iter()
            .find_map(|i| match &i.body {
                Body::Step(s) if i.id.ends_with(&id) => Some(s),
                _ => None,
            })
            .expect("tool call")
    }
    fn say(&mut self, id: &str, words: &str) {
        self.send(
            json!({"sessionUpdate":"agent_message_chunk","messageId":id,"content":{"text":words}}),
        );
    }
}

fn words(text: &str) -> Value {
    json!({"type":"content","content":{"type":"text","text":text}})
}

#[test]
fn the_answer_keeps_growing_across_an_update_of_an_existing_call() {
    let mut s = Stream::new();
    s.say("", "\n");
    s.say("a", "One");
    s.call("a", json!({"title":"shell","rawInput":{"command":"ls"}}));
    s.say("a", "Two");
    s.call("a", json!({"status":"completed","rawOutput":"file"}));
    s.say("", " more");
    s.call("a", json!({"content":[],"rawOutput":{},"locations":[]}));
    s.say("a", " words");
    s.say("b", "Three");
    s.send(json!({"sessionUpdate":"agent_thought_chunk","content":{"text":"think"}}));
    s.say("b", "Four");
    let parts: Vec<_> = s
        .turn
        .items()
        .iter()
        .filter_map(|i| match &i.body {
            Body::Text { text } | Body::Thought { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(parts, ["One", "Two more words", "Three", "think", "Four"]);
}

#[test]
fn output_that_arrives_after_the_end_keeps_the_command_and_the_first_end_time() {
    let mut s = Stream::new();
    s.call(
        "1",
        json!({"title":"run_shell_command","rawInput":{"command":"ls","description":"Show files"}}),
    );
    s.call("1",json!({"title":"Running","status":"in_progress","rawInput":{},"content":[words("$ ls"),words("site    ")]}));
    assert_eq!(s.step("1").out, "site");
    s.call("1", json!({"status":"completed","content":[]}));
    let ended = s.at;
    assert_eq!(s.step("1").out, "site");
    s.call(
        "1",
        json!({"content":[words("$ ls"),words("site    \nshop\n<shellId: 1>")]}),
    );
    s.call(
        "1",
        json!({"status":"completed","rawOutput":{},"content":[]}),
    );
    let step = s.step("1");
    assert_eq!(step.out, "site\nshop");
    assert_eq!(
        step.act,
        Act::Run {
            command: "ls".into(),
            about: "Show files".into()
        }
    );
    assert_eq!(step.state, StepState::Done);
    assert_eq!(s.turn.items().last().unwrap().end, Some(ended));
    assert!(!s.bridge.save().to_string().contains("shellId"));
}

#[test]
fn a_diff_block_string_replacement_new_file_and_result_patch_become_edits() {
    let mut s = Stream::new();
    s.call("1",json!({"kind":"edit","content":[{"type":"diff","path":"src/shop","oldText":"-- /dev/null","newText":"++ b/src/shop\nnew"}]}));
    s.call("1", json!({"status":"completed","content":[words("ok")]}));
    s.call("1", json!({"status":"completed","locations":[]}));
    let edit = &s.step("1").edits[0];
    assert_eq!(
        (edit.added, edit.removed, edit.lines[0].text.as_str()),
        (1, 0, "new")
    );
    assert!(matches!(&s.step("1").act,Act::Write{path} if path=="src/shop"));
    for (old, new) in [
        ("old_str", "new_str"),
        ("old_text", "new_text"),
        ("oldString", "newString"),
        ("oldText", "newText"),
        ("old_string", "new_string"),
    ] {
        s.call(old,json!({"name":"str_replace_editor","rawInput":{"filePath":"shop",(old):"one",(new):"two"}}));
        assert!(matches!(&s.step(old).act,Act::Edit{path} if path=="shop"));
        let edit = &s.step(old).edits[0];
        assert_eq!((edit.added, edit.removed), (1, 1));
    }
    s.call(
        "2",
        json!({"title":"WriteFile","kind":"edit","rawInput":{"path":"site","content":"new file"}}),
    );
    assert!(matches!(&s.step("2").act, Act::Write{path} if path=="site"));
    let patch = "@@ -1 +1,2 @@\n-old\n+one\n+two\n";
    for (id, late) in [("3", false), ("4", true)] {
        s.call(
            id,
            json!({"kind":"edit","rawInput":{"path":"shop","old_string":"a","new_string":"b"}}),
        );
        if late {
            s.call(id, json!({"status":"completed"}));
        }
        s.call(
            id,
            json!({"status":"completed","rawOutput":{"metadata":{"diff":patch}}}),
        );
        let edit = &s.step(id).edits[0];
        assert_eq!(
            (edit.path.as_str(), edit.added, edit.removed),
            ("shop", 2, 1)
        );
        assert_eq!(edit.lines[0].text, "old");
    }
}

#[test]
fn names_in_nested_metadata_and_arguments_in_text_use_the_common_actions() {
    let mut s = Stream::new();
    for (name, input, expected) in [
        (
            "execute-terminal",
            json!({"commands":["pwd","ls"]}),
            Act::Run {
                command: "pwd\nls".into(),
                about: String::new(),
            },
        ),
        (
            "runCommand",
            json!({"cmd":"date"}),
            Act::Run {
                command: "date".into(),
                about: String::new(),
            },
        ),
        (
            "read-many_files",
            json!({"file_path":"site"}),
            Act::Read {
                path: "site".into(),
            },
        ),
        (
            "viewFile",
            json!({"path":"shop"}),
            Act::Read {
                path: "shop".into(),
            },
        ),
        (
            "grep_search",
            json!({"regex":"foo","path":"src"}),
            Act::Search {
                what: "foo".into(),
                place: "src".into(),
            },
        ),
        (
            "fetchURL",
            json!({"url":"https://example.org"}),
            Act::Web {
                what: "https://example.org".into(),
            },
        ),
        (
            "web-search",
            json!({"query":"cost"}),
            Act::Web {
                what: "cost".into(),
            },
        ),
        (
            "call_subagent",
            json!({"description":"review","task":"review changes"}),
            Act::Agent {
                about: "review".into(),
                prompt: "review changes".into(),
            },
        ),
        (
            "ask_user_question",
            json!({"questions":[{"prompt":"Which?"},{"question":"Size?"}]}),
            Act::Ask {
                questions: vec!["Which?".into(), "Size?".into()],
                answers: vec![],
            },
        ),
        (
            "request_user_input",
            json!({"question":"Sure?"}),
            Act::Ask {
                questions: vec!["Sure?".into()],
                answers: vec![],
            },
        ),
        (
            "ExitPlanMode",
            json!({"plan":"# Next"}),
            Act::Plan {
                text: "# Next".into(),
            },
        ),
    ] {
        s.call(name,json!({"_meta":{"goose":{"toolCall":{"toolName":name}}},"kind":"other","content":[words(" {\"half\":")]}));
        s.call(name, json!({"content":[words(&format!("  {input}"))]}));
        s.call(
            name,
            json!({"status":"completed","_meta":{},"title":"Done"}),
        );
        assert_eq!(s.step(name).act, expected, "{name}");
        assert_eq!(s.step(name).out, "");
    }
}

#[test]
fn a_plan_from_a_tool_stops_replacing_the_agents_own_list() {
    let mut s = Stream::new();
    s.call("first",json!({"title":"update_plan","rawInput":{"plan":[{"step":"open","status":"done"},{"title":"read","status":"active"},{"description":"check"}]}}));
    let found: Vec<_> = s
        .turn
        .head()
        .tasks
        .iter()
        .map(|t| (t.text.as_str(), &t.state))
        .collect();
    assert_eq!(
        found,
        [
            ("open", &TaskState::Done),
            ("read", &TaskState::Now),
            ("check", &TaskState::Todo)
        ]
    );
    s.call(
        "second",
        json!({"name":"todo_write","rawInput":{"items":[{}]}}),
    );
    assert_eq!(s.turn.head().tasks.len(), 3);
    s.send(json!({"sessionUpdate":"plan","entries":[{"content":"mine","status":"in_progress"}]}));
    s.call(
        "third",
        json!({"name":"todo_write","rawInput":{"todos":[]}}),
    );
    assert_eq!(s.turn.head().tasks[0].text, "mine");
}

#[test]
fn the_plan_is_bounded_and_only_eight_result_images_are_kept() {
    let mut s = Stream::new();
    s.call("p",json!({"kind":"switch_mode","rawInput":{"plan":"я".repeat(40_001)},"status":"completed","rawOutput":"confirmed"}));
    assert!(matches!(&s.step("p").act,Act::Plan{text} if text.chars().count()==40_000));
    assert!(s.step("p").out.is_empty());
    let image =
        json!({"type":"content","content":{"type":"image","mimeType":"image/png","data":"YQ=="}});
    s.call(
        "a",
        json!({"title":"shop","status":"in_progress","content":vec![image;10]}),
    );
    s.call("a", json!({"status":"completed","content":[words("done")]}));
    s.call("a", json!({"content":[words("done twice")]}));
    assert_eq!(s.step("a").pictures.len(), 8);
    assert_eq!(s.step("a").out, "done twice");
    assert!(!s.bridge.save().to_string().contains("YQ=="));
    s.call(
        "b",
        json!({"title":"read_file","rawInput":{"path":"site.png"},"status":"completed"}),
    );
    assert_eq!(s.step("b").pictures, ["/shop/site.png"]);
}

#[test]
fn a_late_result_after_restoring_the_bridge_keeps_its_original_step() {
    let mut s = Stream::new();
    s.call("r",json!({"title":"Bash","rawInput":{"cmd":"ls"},"status":"completed","rawOutput":"First response"}));
    let state = s.bridge.save();
    let mut stream: Acp = serde_json::from_value(state).unwrap();
    let mut out = Heard::default();
    let params = json!({"sessionId":"a","update":{"sessionUpdate":"tool_call_update","toolCallId":"r","content":[words("$ ls"),words("site")] }});
    stream.update(&params, 9, &mut out);
    for e in out.events {
        s.turn.hear(e, 9);
    }
    assert_eq!(s.step("r").out, "site");
    assert_eq!(s.turn.items().last().unwrap().end, Some(1));
    assert!(matches!(&s.step("r").act,Act::Run{command,..} if command=="ls"));
}

#[test]
fn a_partial_argument_after_a_known_input_does_not_replace_the_result() {
    let mut s = Stream::new();
    s.call("r",json!({"title":"Bash","rawInput":"{\"command\":\"pwd\"}","content":[words("  {\"command\":")]}));
    assert!(s.step("r").out.is_empty());
    s.call(
        "r",
        json!({"status":"completed","content":[words("$ pwd"),words("/shop\n")]}),
    );
    assert_eq!(s.step("r").out, "/shop");
    assert!(matches!(&s.step("r").act,Act::Run{command,..} if command=="pwd"));
}

#[test]
fn the_latest_result_wins_over_progress_and_incomplete_input() {
    let mut s = Stream::new();
    s.call(
        "a",
        json!({"title":"Bash","rawInput":{"command":"ls"},"content":[words("checking")]}),
    );
    s.call("a", json!({"title":"Running","rawInput":"{\"command\":"}));
    assert!(matches!(&s.step("a").act,Act::Run{command,..} if command=="ls"));
    s.call(
        "a",
        json!({"status":"completed","rawOutput":{"stdout":"new file"}}),
    );
    assert_eq!(s.step("a").out, "new file");
    s.call("b",json!({"title":"Bash","rawInput":{"command":"ls"},"rawOutput":{"type":"shell_result","output":"checking"}}));
    s.call(
        "b",
        json!({"status":"completed","content":[words("new file")]}),
    );
    assert_eq!(s.step("b").out, "new file");
    s.call(
        "c",
        json!({"title":"Bash","rawInput":{"command":"ls"},"content":[words("started")]}),
    );
    s.call("c", json!({"content":[words("{\"command\":")]}));
    s.call("c", json!({"status":"completed"}));
    assert_eq!(s.step("c").out, "started");
}
