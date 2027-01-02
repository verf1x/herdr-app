//! Claude Code and Codex without a model, for tests: whose name it is started
//! by, that protocol it speaks. The words of a message choose what it does, see
//! [`StandIn::turn`]. After herdr-kit's `tests/fake-claude.ts` and `fake-codex.ts`.
//!
//! What it was told is written down in `STAND_IN_HOME`, a file for each
//! conversation, so that one that goes on with a conversation knows it.

use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

// Give the Windows integration test time to start its local CIM provider.
const PROBE_TICKS: usize = if cfg!(windows) { 1500 } else { 500 };

/// Something the app said, whatever the protocol.
enum Told {
    Message { id: String, text: String, mid: bool },
    Answer { id: String, answer: String },
    Stop,
    StopJob(String),
    Nothing,
}

#[derive(Clone, Copy, PartialEq)]
enum End {
    Whole,
    Stopped,
    Limit,
}

/// The way an agent says things.
trait Dialect {
    fn read(&mut self, line: &Value, busy: bool) -> Told;
    fn session(&self) -> &str;
    fn taken(&mut self, id: &str);
    fn begins(&mut self, id: &str);
    /// Writes down what was said, for one that goes back to it.
    fn records(&mut self, id: &str, text: &str);
    fn paragraph(&mut self, id: &str);
    fn word(&mut self, id: &str, word: &str);
    fn retry(&mut self);
    fn said(&mut self, id: &str, whole: &str);
    fn step(&mut self, id: &str, command: &str, back: bool);
    fn stepped(&mut self, id: &str, out: &str);
    /// It goes on after the turn.
    fn job_over(&mut self, id: &str, command: &str);
    fn ask(&mut self, id: &str, command: &str);
    fn question(&mut self, id: &str);
    fn stale_completion(&self);
    fn ends(&mut self, end: End);
    /// The title it makes up beside its work.
    fn names(&mut self, title: &str);
}

// Deliberately mix a banner, broken UTF-8, a malformed object,
// and a non-protocol JSON value before a valid reply.
fn noise() {
    let mut pipe = std::io::stdout().lock();
    pipe.write_all(b"starting\n\xff\n{\"damage\":\"\xff\"}\n{bad json\n[1]\n")
        .unwrap();
    pipe.flush().unwrap();
}

fn out(line: Value) {
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
}

fn arg(name: &str) -> Option<String> {
    let mut args = std::env::args().skip_while(|a| a != name);
    args.nth(1)
}

fn record_attachments(input: &Value) {
    if input.as_array().is_some_and(|parts| {
        parts.iter().any(|b| {
            b["text"]
                .as_str()
                .is_some_and(|s| s.starts_with("show tea\n\n[Image: "))
        })
    }) {
        std::fs::write(home().join("attachments.json"), input.to_string()).unwrap();
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("STAND_IN_HOME").expect("STAND_IN_HOME"))
}

/// Periodic output must not turn a missing protocol reply into progress.
fn block_setup(line: &Value) {
    if std::env::var_os("HERDR_NATIVE_CHAT").is_none() {
        return;
    }
    let Some(
        method @ ("initialize"
        | "thread/start"
        | "session/new"
        | "turn/start"
        | "thread/compact/start"),
    ) = line["method"].as_str()
    else {
        return;
    };
    let flag = home().join("block-setup");
    if std::fs::read_to_string(&flag).ok().as_deref() != Some(method) {
        return;
    }
    std::fs::write(home().join("blocked-pid"), std::process::id().to_string()).unwrap();
    add(&home().join("setup-attempts"), method);
    for _ in 0..400 {
        if !flag.exists() {
            break;
        }
        if method != "turn/start" {
            out(json!({"jsonrpc":"2.0","method":"still/waiting","params":{}}));
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// Told to the test. One that is asked for limits or for what was before is not
/// the agent a test looks for.
fn started() {
    #[cfg(unix)]
    if home().join("report-priority").is_file() {
        // SAFETY: query this stand-in only, never an externally supplied pid.
        let priority = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
        std::fs::write(home().join("own-priority"), priority.to_string()).unwrap();
    }
    std::fs::write(home().join("pid"), std::process::id().to_string()).unwrap();
}

// Only the profile test creates these throwaway account folders.
fn signed_in(agent: &str) -> bool {
    let variable = match agent {
        "codex" => "CODEX_HOME",
        "claude" => "CLAUDE_CONFIG_DIR",
        _ => unreachable!(),
    };
    let dir = home().join(format!("{agent} account"));
    assert_eq!(std::env::var_os(variable).as_deref(), Some(dir.as_os_str()));
    assert!(std::env::var_os("CODEX_THREAD_ID").is_none());
    assert!(std::env::var_os("CLAUDECODE").is_none());
    std::fs::read_to_string(dir.join("identity")).is_ok_and(|s| s == agent)
}

fn plan_account(agent: &str) -> bool {
    if !home().join("check-accounts").exists() {
        return true;
    }
    assert!(std::env::var_os("HERDR_NATIVE_CHAT").is_none());
    add(
        &home().join(format!("{agent}-plans")),
        &std::process::id().to_string(),
    );
    let gate = home().join("hold-plans");
    for _ in 0..1000 {
        if !gate.is_file() {
            return signed_in(agent);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    die("plan check timed out")
}

fn die(words: &str) -> ! {
    eprintln!("{words}");
    std::process::exit(1)
}

/// Lines of a file; none, when there is no such file.
fn lines(file: &PathBuf) -> Vec<String> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

fn add(file: &PathBuf, line: &str) {
    let file = std::fs::File::options()
        .create(true)
        .append(true)
        .open(file);
    writeln!(file.unwrap(), "{line}").unwrap();
}

fn put(file: &PathBuf, lines: &[String]) {
    std::fs::write(
        file,
        lines.iter().map(|l| format!("{l}\n")).collect::<String>(),
    )
    .unwrap();
}

#[derive(Default)]
struct Claude {
    session: String,
    meter: bool,
    messages: usize,
    /// Its last record: the next one comes after it.
    last: Option<String>,
}

impl Claude {
    fn new() -> Self {
        let session = match arg("--resume") {
            Some(s) if !home().join(&s).exists() => {
                die(&format!("No conversation found with session ID: {s}"))
            }
            Some(s) => s,
            // Asked apart from any conversation it has none.
            None => arg("--session-id").unwrap_or_default(),
        };
        let asked_apart = std::env::args().any(|a| a == "--safe-mode");
        if let Some(path) = arg("--plugin-dir") {
            assert!(!asked_apart);
            std::fs::write(home().join("guides-claude"), path).unwrap();
            if let Some(rules) = arg("--allowedTools") {
                std::fs::write(home().join("allowed-claude"), rules).unwrap();
            }
        }
        if !asked_apart {
            started();
        }
        let mut new = Self {
            session,
            meter: home().join("working-window").is_file(),
            ..Self::default()
        };
        new.go_back();
        new
    }

    /// The file the real one writes, by its name of a conversation.
    fn record(session: &str) -> PathBuf {
        let projects = home().with_file_name("home/.claude/projects");
        let name = format!("{session}.jsonl");
        std::fs::create_dir_all(projects.join("-work")).unwrap();
        let mut all = std::fs::read_dir(&projects).unwrap().flatten();
        let known = all.find_map(|p| Some(p.path().join(&name)).filter(|f| f.exists()));
        known.unwrap_or(projects.join("-work").join(name))
    }

    /// Goes on from a record in the middle, or in a copy.
    fn go_back(&mut self) {
        let from = self.session.clone();
        let all: Vec<Value> = lines(&Self::record(&from))
            .iter()
            .filter_map(|l| serde_json::from_str(l).ok())
            .filter(|l: &Value| l["uuid"].is_string())
            .collect();
        self.last = all.last().map(|l| l["uuid"].as_str().unwrap().into());
        let at = arg("--resume-session-at");
        let copies = std::env::args().any(|a| a == "--fork-session");
        if at.is_none() && !copies {
            return;
        }
        let (mut chain, mut next) = (vec![], at.clone().or(self.last.clone()));
        while let Some(id) = next {
            let Some(record) = all.iter().find(|l| l["uuid"] == *id) else {
                die(&format!("No message found with message.uuid of: {id}"));
            };
            next = record["parentUuid"].as_str().map(str::to_owned);
            chain.insert(0, record.clone());
        }
        self.last = at.or(self.last.take());
        if copies {
            self.session = arg("--session-id").expect("a name for the copy");
            let copy: Vec<String> = chain.iter().map(Value::to_string).collect();
            put(&Self::record(&self.session), &copy);
        }
        let said = chain.iter().filter(|l| l["type"] == "user");
        let said: Vec<String> = said
            .map(|l| l["message"]["content"].as_str().unwrap().into())
            .collect();
        put(&home().join(&self.session), &said);
    }

    fn stream(event: Value) {
        out(json!({"type": "stream_event", "event": event}));
    }

    fn answered_questions(input: &Value) -> Option<String> {
        let answers = input["answers"].as_object()?;
        let Some(questions) = input["questions"].as_array().filter(|qs| qs.len() > 1) else {
            return Some(answers.values().next()?.as_str()?.to_owned());
        };
        let (first, rest) = questions.split_first()?;
        let answer = |q: &Value| answers.get(q["question"].as_str()?)?.as_str();
        // The shared dialogue already labels the first answer "Colour".
        let mut words = answer(first)?.to_owned();
        for question in rest {
            let header = question["header"].as_str()?;
            words.push_str(&format!("\n{header}: {}", answer(question)?));
        }
        Some(words)
    }
}

impl Dialect for Claude {
    fn read(&mut self, line: &Value, _: bool) -> Told {
        let (request, response) = (&line["request"], &line["response"]);
        let told = match (line["type"].as_str(), request["subtype"].as_str()) {
            (Some("user"), _) => {
                if home().join("record-claude-input").is_file() {
                    add(&home().join("claude-input.jsonl"), &line.to_string());
                }
                let texts = line["message"]["content"].as_array().unwrap();
                let mut texts = texts.iter().filter_map(|b| b["text"].as_str());
                let text = texts.next_back().unwrap_or("");
                if text == "/clear" {
                    self.session = uuid::Uuid::new_v4().to_string();
                    self.last = None;
                    self.messages = 0;
                }
                return Told::Message {
                    id: line["uuid"].as_str().unwrap().into(),
                    text: text.into(),
                    mid: line["priority"] == "next",
                };
            }
            (Some("control_response"), _) => {
                let answer = &response["response"];
                let words = answer["message"]
                    .as_str()
                    .map(|m| format!("no: {m}"))
                    .or_else(|| Self::answered_questions(&answer["updatedInput"]));
                return Told::Answer {
                    id: response["request_id"].as_str().unwrap().into(),
                    answer: words.unwrap_or("yes".into()),
                };
            }
            (_, Some("get_usage")) if !plan_account("claude") => {
                out(
                    json!({"type":"control_response","response":{"subtype":"error","request_id":line["request_id"],"error":"not logged in"}}),
                );
                return Told::Nothing;
            }
            (_, Some("get_context_usage")) => {
                assert!(self.meter);
                assert_eq!(request["detail"], "summary");
                let info = json!({"autoWindowAhead": 400000, "rawMaxTokens": 1000000, "totalTokens": 51000});
                out(json!({"type": "control_response", "response": {
                    "subtype": "success", "request_id": line["request_id"], "response": info
                }}));
                return Told::Nothing;
            }
            (_, Some("interrupt")) => Told::Stop,
            (_, Some("stop_task")) => Told::StopJob(request["task_id"].as_str().unwrap().into()),
            _ => Told::Nothing,
        };
        // One that takes no other settings while it runs.
        if request["subtype"] == "apply_flag_settings" && home().join("stubborn").exists() {
            out(
                json!({"type": "control_response", "response": {"subtype": "error", "request_id": line["request_id"], "error": "not now"}}),
            );
            return told;
        }
        let here = std::env::current_dir().unwrap();
        let here = here.file_name().unwrap().to_string_lossy();
        let commands = json!([
            {"name": "review", "description": "Look at the changes"},
            {"name": "clear", "description": "Begin anew", "builtin": true},
            {"name": format!("for-{here}"), "description": "A skill of the folder"},
        ]);
        let models = if home().join("model-options").exists() {
            json!([
                {"value":"big","displayName":"Big","supportedEffortLevels":["low","high"],"supportsFastMode":true},
                {"value":"small","displayName":"Small","supportedEffortLevels":["low"]},
            ])
        } else {
            json!([{"value": "big", "displayName": "Big"}])
        };
        let offers = json!({"models": models, "commands": commands,
        "rate_limits": {"limits": [
            {"kind": "session", "percent": 42, "resets_at": "2126-01-01T00:00:00Z"},
            {"kind": "weekly_all", "percent": 91},
        ]}});
        out(
            json!({"type": "control_response", "response": {"subtype": "success", "request_id": line["request_id"], "response": offers}}),
        );
        told
    }

    fn session(&self) -> &str {
        &self.session
    }

    fn taken(&mut self, id: &str) {
        out(json!({"type": "command_lifecycle", "command_uuid": id, "state": "started"}));
    }

    fn begins(&mut self, id: &str) {
        self.taken(id);
        let mut init = json!({"type": "system", "subtype": "init", "session_id": self.session, "model": "big", "permissionMode": "default"});
        if home().join("tool-servers").is_file() {
            init["mcp_servers"] = json!([
                {"name":"cart","status":"connected","env":{"SHOP":"private-detail"}},
                {"name":"SECRET=private-name","status":"failed","error":"private-error"},
            ]);
        }
        if self.meter {
            init["model"] = "big[1m]".into();
            init["claude_code_version"] = "2.1.257".into();
        }
        out(init);
    }

    fn records(&mut self, id: &str, text: &str) {
        let file = Self::record(&self.session);
        let answer = format!("a-{id}");
        let here = std::env::current_dir().unwrap();
        let said = json!({"type": "user", "uuid": id, "entrypoint":"herdr-native", "parentUuid": self.last, "cwd": here, "message": {"role": "user", "content": text}});
        let done = json!({"type": "assistant", "uuid": answer, "parentUuid": id, "message": {"id": answer, "content": [{"type": "text", "text": format!("Done: {text}")}]}});
        add(&file, &said.to_string());
        add(&file, &done.to_string());
        self.last = Some(answer);
    }

    fn paragraph(&mut self, id: &str) {
        self.messages += 1;
        Self::stream(
            json!({"type": "message_start", "message": {"id": id, "usage": {"input_tokens": 1000 * self.messages}}}),
        );
        Self::stream(
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text"}}),
        );
    }

    fn retry(&mut self) {
        out(
            json!({"type":"system","subtype":"api_retry","attempt":2,"max_retries":10,"error_status":529,"retry_delay_ms":1000,"error_message":"busy"}),
        );
    }

    fn word(&mut self, _: &str, word: &str) {
        Self::stream(json!({"type": "content_block_delta", "index": 0, "delta": {"text": word}}));
    }

    fn said(&mut self, id: &str, whole: &str) {
        out(
            json!({"type": "assistant", "message": {"id": id, "content": [{"type": "text", "text": whole}]}}),
        );
    }

    fn step(&mut self, id: &str, command: &str, back: bool) {
        out(
            json!({"type": "assistant", "message": {"id": format!("m{id}"), "content": [{"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command}}]}}),
        );
        if back {
            let log = home().join("job.log");
            std::fs::write(&log, "listens\n").unwrap();
            out(
                json!({"type": "system", "subtype": "task_started", "task_id": format!("p{id}"), "tool_use_id": id, "description": command, "task_type": if command=="reviewer" {"local_agent"} else {"local_bash"}, "is_backgrounded": true, "output_file": log}),
            );
            self.stepped(id, "running");
        }
    }

    fn stepped(&mut self, id: &str, result: &str) {
        let content = if result == "picture" {
            json!([{"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}}])
        } else {
            result.into()
        };
        out(
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": content}]}}),
        );
    }

    fn job_over(&mut self, id: &str, _: &str) {
        out(
            json!({"type": "system", "subtype": "task_notification", "task_id": format!("p{id}"), "tool_use_id": id, "status": "stopped", "summary": "stopped"}),
        );
    }

    fn ask(&mut self, id: &str, command: &str) {
        out(
            json!({"type": "control_request", "request_id": id, "request": {"subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": command}}}),
        );
    }

    fn question(&mut self, id: &str) {
        let options =
            json!([{"label": "red", "description": ""}, {"label": "blue", "description": ""}]);
        let mut questions =
            vec![json!({"question":"Which colour?", "header":"Colour", "options": options})];
        if home().join("extra-questions").exists() {
            questions.extend([
                json!({"question":"Which days?", "header":"Days", "multiSelect":true, "options":[{"label":"Monday"},{"label":"Tuesday"}]}),
                json!({"question":"Which city?", "header":"City"}),
            ]);
        }
        out(
            json!({"type": "control_request", "request_id": id, "request": {"subtype": "can_use_tool", "tool_name": "AskUserQuestion", "input": {"questions": questions}}}),
        );
    }

    fn stale_completion(&self) {
        out(
            json!({"type":"result", "uuid":"old-result", "session_id":self.session,
            "command_uuid":"old-input", "terminal_reason":"completed", "is_error":false}),
        );
        out(json!({"type":"system","subtype":"session_state_changed","state":"idle"}));
    }

    fn ends(&mut self, end: End) {
        if end == End::Limit {
            out(
                json!({"type": "assistant", "error": "rate_limit", "message": {"id": "x", "content": [{"type": "text", "text": "used up"}]}}),
            );
        }
        out(
            json!({"type": "result", "uuid": uuid::Uuid::new_v4().to_string(), "session_id": self.session, "is_error": end == End::Limit, "terminal_reason": if end == End::Stopped { "aborted_streaming" } else { "completed" }, "modelUsage": {"big": {"contextWindow": 200000}}}),
        );
        out(json!({"type": "system", "subtype": "session_state_changed", "state": "idle"}));
        if end == End::Whole && std::fs::remove_file(home().join("suggest-next")).is_ok() {
            out(
                json!({"type":"prompt_suggestion","uuid":"idea-1","session_id":self.session,"suggestion":"check the cart"}),
            );
        }
    }

    /// Only into the file of the session, as the real one.
    fn names(&mut self, title: &str) {
        let title = json!({"type": "ai-title", "aiTitle": title, "sessionId": self.session});
        add(&Self::record(&self.session), &title.to_string());
    }
}

#[derive(Default)]
struct Codex {
    thread: String,
    goal: Option<Value>,
    turns: usize,
    commands: HashMap<String, String>,
    stale_plan: Option<Value>,
}

impl Codex {
    // Same outcomes as herdr-kit tests/fake-codex.ts at
    // c8e3ab5e756827ae6fbc82dcdd583a6bdc908a5d (MIT, THIRD-PARTY-NOTICES).
    // Here the stand-in account survives a new app-server and engine.
    fn consume(&mut self, params: &Value) -> &'static str {
        let key = params["idempotencyKey"].as_str().unwrap();
        assert!(uuid::Uuid::parse_str(key).is_ok());
        assert_eq!(params, &json!({"idempotencyKey":key}));
        add(&home().join("attempts"), key);
        let redeemed = home().join("redeemed");
        if lines(&redeemed).iter().any(|k| k == key) {
            return "alreadyRedeemed";
        }
        let path = home().join("reset-plan");
        let mut plan: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        if home().join("late-limits").exists() {
            self.stale_plan = Some(plan.clone());
        }
        if home().join("spent-elsewhere").is_file() {
            plan["rateLimitResetCredits"]["availableCount"] = 0.into();
            std::fs::write(path, plan.to_string()).unwrap();
            return "noCredit";
        }
        let count = plan["rateLimitResetCredits"]["availableCount"]
            .as_u64()
            .unwrap();
        if count == 0 {
            return "noCredit";
        }
        if plan["rateLimits"]["primary"]["usedPercent"] == 0 {
            return "nothingToReset";
        }
        plan["rateLimitResetCredits"]["availableCount"] = (count - 1).into();
        if let Some(credit) = plan["rateLimitResetCredits"]["credits"]
            .as_array_mut()
            .and_then(|rows| rows.iter_mut().find(|row| row["status"] == "available"))
        {
            credit["status"] = "redeemed".into();
        }
        if home().join("late-percent").exists() {
            self.stale_plan = Some(plan.clone());
        }
        plan["rateLimits"]["primary"]["usedPercent"] = 0.into();
        std::fs::write(path, plan.to_string()).unwrap();
        add(&redeemed, key);
        for _ in 0..PROBE_TICKS {
            if !home().join("hold-reset").is_file() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        "reset"
    }

    fn turn(&self) -> String {
        format!("t{}-{}", std::process::id(), self.turns)
    }

    /// The turn of every message.
    fn turns_of(thread: &str) -> PathBuf {
        home().join(format!("{thread}.turns"))
    }

    fn news(&self, method: &str, mut params: Value) {
        params["threadId"] = self.thread.clone().into();
        out(json!({"method": method, "params": params}));
    }

    fn item(&self, done: bool, item: Value) {
        let method = if done {
            "item/completed"
        } else {
            "item/started"
        };
        self.news(method, json!({"item": item}));
    }

    fn command(&self, id: &str, command: &str, status: &str, printed: &str) {
        let shell = format!("/bin/zsh -lc '{command}'");
        self.item(status != "inProgress", json!({"type": "commandExecution", "id": id, "command": shell, "processId": format!("p{id}"), "status": status, "aggregatedOutput": printed}));
    }
}

impl Dialect for Codex {
    fn read(&mut self, line: &Value, busy: bool) -> Told {
        block_setup(line);
        if titles::answer(line) {
            return Told::Nothing;
        }
        if matches!(
            line["method"].as_str(),
            Some("turn/interrupt" | "thread/backgroundTerminals/clean" | "thread/unsubscribe")
        ) && home().join("observe-leave").is_file()
        {
            add(
                &home().join(format!("leave-{}", std::process::id())),
                &line.to_string(),
            );
        }
        if let Some(
            method @ ("initialize" | "thread/read" | "thread/list" | "account/rateLimits/read"),
        ) = line["method"].as_str()
        {
            let probes = home().join("read-probes");
            if probes.is_dir() {
                assert!(std::env::var_os("HERDR_NATIVE_CHAT").is_none());
                add(&probes.join(std::process::id().to_string()), method);
                if method == "initialize" {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
        let (id, params) = (&line["id"], &line["params"]);
        let result = |v: Value| out(json!({"id": id, "result": v}));
        let refuse = |words: &str| {
            out(json!({"id": id, "error": {"code": -32600, "message": words}}));
        };
        let message = |mid| Told::Message {
            id: params["clientUserMessageId"].as_str().unwrap().into(),
            text: params["input"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|i| i["text"].as_str())
                .next_back()
                .unwrap_or("")
                .into(),
            mid,
        };
        let opened = |thread: &str| json!({"thread": {"id": thread}, "model": "big"});
        match line["method"].as_str() {
            None => {
                let given = &line["result"];
                let chosen = given["answers"]
                    .as_object()
                    .and_then(|a| a.values().next()?["answers"][0].as_str());
                let answer = chosen.unwrap_or(match given["decision"].as_str() {
                    Some("accept") => "yes",
                    _ => "no: ",
                });
                return Told::Answer {
                    id: id.as_str().unwrap().into(),
                    answer: answer.into(),
                };
            }
            Some("thread/start") => {
                add(&home().join("chat-opens"), "thread/start");
                started();
                self.thread = format!("th{}-{}", std::process::id(), line["id"]);
                result(opened(&self.thread));
            }
            Some("thread/resume") => {
                let thread = params["threadId"].as_str().unwrap();
                if home().join("unreadable").exists() {
                    refuse(&format!(
                        "failed to read thread {thread}: permission denied"
                    ));
                    return Told::Nothing;
                }
                if !home().join(thread).exists() {
                    refuse(&format!("no rollout found for thread id {thread}"));
                    return Told::Nothing;
                }
                started();
                self.thread = thread.into();
                result(opened(thread));
            }
            // One of the older kind can only be copied.
            Some("thread/revert") if home().join("old-codex").exists() => {
                refuse("this thread cannot be reverted");
            }
            Some(way @ ("thread/revert" | "thread/fork")) => {
                let of = params["threadId"].as_str().unwrap();
                let (mut said, turns) = (lines(&home().join(of)), lines(&Self::turns_of(of)));
                if let Some(before) = params["beforeTurnId"].as_str() {
                    let Some(at) = turns.iter().position(|t| t == before) else {
                        refuse(&format!("no turn {before}"));
                        return Told::Nothing;
                    };
                    said.truncate(at);
                }
                if way == "thread/fork" {
                    started();
                    self.thread = format!("th{}-{}", std::process::id(), line["id"]);
                }
                put(&home().join(&self.thread), &said);
                put(&Self::turns_of(&self.thread), &turns[..said.len()]);
                result(opened(&self.thread));
            }
            Some("review/start") => {
                assert!(!busy);
                assert_eq!(params["threadId"], self.thread);
                assert_eq!(params["delivery"], "inline");
                assert_eq!(params["target"], json!({"type":"uncommittedChanges"}));
                self.turns += 1;
                add(&home().join("review-calls"), &self.thread);
                let turn = json!({"id":self.turn(), "status":"inProgress"});
                result(json!({"turn":turn,"reviewThreadId":self.thread}));
                self.news("turn/started", json!({"turn":turn}));
                self.item(
                    true,
                    json!({"id":"enter-review","type":"enteredReviewMode","review":"changes"}),
                );
                self.item(true, json!({"id":"exit-review","type":"exitedReviewMode","review":"Check the cart total."}));
                self.ends(End::Whole);
            }
            Some("thread/compact/start") => {
                assert!(!busy);
                assert_eq!(params["threadId"], self.thread);
                add(&home().join("compacted"), &self.thread);
                self.turns += 1;
                result(json!({}));
                self.news("turn/started", json!({"turn":{"id":self.turn()}}));
                let note =
                    json!({"type":"contextCompaction","id":format!("compacted-{}",self.turn())});
                self.item(false, note.clone());
                self.news(
                    "thread/tokenUsage/updated",
                    json!({"tokenUsage":{"last":{"totalTokens":3000},"modelContextWindow":200000}}),
                );
                self.item(true, note);
                self.ends(End::Whole);
            }
            Some("thread/goal/get" | "thread/goal/set" | "thread/goal/clear") => self.goal(line),
            Some("turn/start") if std::fs::remove_file(home().join("refuse-once")).is_ok() => {
                refuse("refused before accepting the turn");
            }
            Some("turn/start") => {
                self.turns += 1;
                result(json!({"turn": {"id": self.turn()}}));
                return message(false);
            }
            Some("turn/steer") if home().join("silent-steer").exists() => {
                add(
                    &home().join("steers"),
                    params["clientUserMessageId"].as_str().unwrap(),
                );
            }
            Some("turn/steer") if busy => {
                result(json!({"turnId": self.turn()}));
                return message(true);
            }
            Some("turn/steer") => refuse("no active turn to steer"),
            Some("turn/interrupt") if params["turnId"] == "review" => {
                result(json!({}));
                return Told::StopJob(params["threadId"].as_str().unwrap().into());
            }
            Some("turn/interrupt") => {
                result(json!({}));
                return Told::Stop;
            }
            Some("thread/backgroundTerminals/terminate") => {
                result(json!({"terminated": true}));
                if home().join("silent-stop").exists() {
                    add(
                        &home().join("stopped-commands"),
                        params["processId"].as_str().unwrap(),
                    );
                    return Told::Nothing;
                }
                return Told::StopJob(params["processId"].as_str().unwrap().into());
            }
            Some("thread/backgroundTerminals/list") => {
                let live = self
                    .commands
                    .keys()
                    .map(|id| json!({"processId": format!("p{id}")}));
                result(json!({"data": live.collect::<Vec<_>>()}));
            }
            Some("model/list") => {
                result(json!({"data": [{"model": "big", "displayName": "Big", "hidden": false}]}))
            }
            Some("skills/extraRoots/set") => {
                let path = params["extraRoots"][0].as_str().unwrap();
                std::fs::write(home().join("guides-codex"), path).unwrap();
                refuse("method not found");
            }
            Some("skills/list") => {
                started();
                if home().join("tool-servers").is_file() {
                    for (name, status) in [
                        ("stock", "starting"),
                        ("stock", "ready"),
                        ("shop", "failed"),
                        ("sk-private-key", "failed"),
                    ] {
                        self.news("mcpServer/startupStatus/updated", json!({
                            "name":name,"status":status,"error":"private-error","args":["private-argument"]
                        }));
                    }
                    let gate = home().join("hold-tools");
                    if gate.is_file() {
                        std::fs::write(home().join("waiting-tools"), "").unwrap();
                        for _ in 0..1000 {
                            if !gate.is_file() {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    }
                }
                let folder = params["cwds"][0].as_str().unwrap();
                let here = folder.rsplit('/').next().unwrap();
                let skills = json!([
                    {"name": "review", "description": "Look at the changes"},
                    {"name": format!("for-{here}"), "description": "A skill of the folder"},
                ]);
                result(json!({"data": [{"cwd": folder, "skills": skills}]}));
            }
            // What it keeps is what a test has written down for it.
            Some(ask @ ("thread/list" | "thread/read")) => {
                if ask == "thread/read" {
                    let gate = home().join("hold-read");
                    if gate.is_file() {
                        std::fs::write(home().join("reading-pid"), std::process::id().to_string())
                            .unwrap();
                        for _ in 0..800 {
                            if !gate.is_file() {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    }
                }
                if ask == "thread/list" {
                    if home().join("tool-servers").is_file() {
                        std::fs::write(home().join("tool-history"), std::process::id().to_string())
                            .unwrap();
                    }
                    let gate = home().join("hold-history");
                    for _ in 0..800 {
                        if !gate.is_file() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                if home().join("deaf-codex").exists() {
                    std::thread::sleep(Duration::from_secs(60));
                }
                let kept = std::fs::read(home().join("threads.json")).unwrap_or(b"[]".into());
                let kept: Vec<Value> = serde_json::from_slice(&kept).unwrap();
                if ask == "thread/read" {
                    let one = kept.iter().find(|t| t["id"] == params["threadId"]);
                    match one {
                        Some(one) => result(json!({"thread": one})),
                        None => refuse("no such thread"),
                    }
                    return Told::Nothing;
                }
                // A page has one thread, so that the next is asked for.
                let at = params["cursor"].as_str().map_or(0, |c| c.parse().unwrap());
                let next = (at + 1 < kept.len()).then(|| (at + 1).to_string());
                result(
                    json!({"data": kept.get(at).into_iter().collect::<Vec<_>>(), "nextCursor": next}),
                );
                if home().join("read-probes").is_dir() {
                    // A stale duplicate must never answer a new page or a thread/read.
                    refuse("stale list reply");
                }
            }
            Some("account/rateLimits/read") => {
                if home().join("lose-limit-reply").exists() {
                    die("lost the reply");
                }
                if home().join("logged-out").exists() || !plan_account("codex") {
                    refuse("not logged in");
                    return Told::Nothing;
                }
                if let Some(plan) = self.stale_plan.take() {
                    if home().join("never-current").exists() {
                        self.stale_plan = Some(plan.clone());
                    }
                    result(plan);
                    return Told::Nothing;
                }
                if let Ok(plan) = std::fs::read(home().join("reset-plan")) {
                    result(serde_json::from_slice(&plan).unwrap());
                    return Told::Nothing;
                }
                let week = json!({"usedPercent": 7, "windowDurationMins": 10080});
                result(json!({"rateLimits": {"primary": week}}));
            }
            Some("account/rateLimitResetCredit/consume") => {
                let outcome = self.consume(params);
                if outcome == "reset" && home().join("exit-after-reset").is_file() {
                    die("disconnected after use");
                }
                if outcome == "reset" && home().join("lose-reset-reply").is_file() {
                    refuse("no answer");
                } else {
                    result(json!({"outcome":outcome}));
                }
            }
            Some("initialized") => {}
            Some(_) => result(json!({})),
        }
        Told::Nothing
    }

    fn session(&self) -> &str {
        &self.thread
    }

    fn taken(&mut self, id: &str) {
        self.item(
            true,
            json!({"type": "userMessage", "id": format!("u{id}"), "clientId": id}),
        );
    }

    fn records(&mut self, _: &str, _: &str) {
        add(&Self::turns_of(&self.thread), &self.turn());
    }

    fn begins(&mut self, id: &str) {
        self.news("turn/started", json!({"turn": {"id": self.turn()}}));
        self.taken(id);
    }

    fn paragraph(&mut self, _: &str) {}

    fn retry(&mut self) {
        self.news("error", json!({"willRetry":true,"error":{"codexErrorInfo":"serverOverloaded","message":"busy"}}));
    }

    fn word(&mut self, id: &str, word: &str) {
        self.news(
            "item/agentMessage/delta",
            json!({"itemId": id, "delta": word}),
        );
    }

    fn said(&mut self, id: &str, whole: &str) {
        if matches!(whole, "Done: reroute" | "Done: ask reroute") {
            self.news(
                "model/rerouted",
                json!({"turnId":self.turn(),"fromModel":"big","toModel":"small"}),
            );
        }
        if whole == "Done: measure context" {
            self.news(
                "thread/tokenUsage/updated",
                json!({"tokenUsage":{"last":{"totalTokens":120000},"modelContextWindow":200000}}),
            );
        }
        self.item(
            true,
            json!({"type": "agentMessage", "id": id, "text": whole}),
        );
    }

    fn step(&mut self, id: &str, command: &str, back: bool) {
        if command == "reviewer" && back {
            self.item(
                true,
                json!({"type":"subAgentActivity","kind":"started","id":id,
                "agentPath":"/root/reviewer","agentThreadId":id}),
            );
            out(json!({"method":"turn/started","params":{"threadId":id,"turn":{"id":"review"}}}));
            return;
        }
        self.command(id, command, "inProgress", "");
        if back {
            self.commands.insert(id.into(), command.into());
        }
    }

    fn stepped(&mut self, id: &str, result: &str) {
        self.command(id, "ls", "completed", result);
    }

    fn job_over(&mut self, id: &str, command: &str) {
        if command == "reviewer" {
            out(
                json!({"method":"turn/completed","params":{"threadId":id,"turn":{"id":"review","status":"interrupted"}}}),
            );
            return;
        }
        self.commands.remove(id);
        self.command(id, command, "failed", "");
    }

    fn ask(&mut self, id: &str, command: &str) {
        let shell = format!("/bin/zsh -lc '{command}'");
        out(
            json!({"id": id, "method": "item/commandExecution/requestApproval", "params": {"threadId": self.thread, "command": shell}}),
        );
    }

    fn question(&mut self, id: &str) {
        let options =
            json!([{"label": "red", "description": ""}, {"label": "blue", "description": ""}]);
        out(
            json!({"id": id, "method": "item/tool/requestUserInput", "params": {"threadId": self.thread, "questions": [{"id": "0", "header": "Colour", "question": "Which colour?", "isOther":true, "options": options}]}}),
        );
    }

    fn stale_completion(&self) {
        self.news("turn/started", json!({"turn":{"id":"prior"}}));
        self.news(
            "turn/completed",
            json!({"turn":{"id":"prior","status":"completed"}}),
        );
    }

    fn ends(&mut self, end: End) {
        let (status, error) = match end {
            End::Whole => ("completed", Value::Null),
            End::Stopped => ("interrupted", Value::Null),
            End::Limit => (
                "failed",
                json!({"message": "used up", "codexErrorInfo": "usageLimitExceeded"}),
            ),
        };
        self.news(
            "turn/completed",
            json!({"turn": {"id": self.turn(), "status": status, "error": error}}),
        );
    }

    fn names(&mut self, title: &str) {
        self.news("thread/name/updated", json!({"threadName": title}));
    }
}

struct StandIn {
    agent: Box<dyn Dialect>,
    inbox: Receiver<Value>,
    queue: VecDeque<(String, String)>,
    answers: HashMap<String, String>,
    /// Commands in the background, by their steps.
    jobs: HashMap<String, String>,
    busy: bool,
    stop: bool,
    deaf: bool,
    count: usize,
}

impl StandIn {
    fn name(&mut self) -> String {
        self.count += 1;
        format!("s{}-{}", std::process::id(), self.count)
    }

    /// Hears the app for a while, or till the first thing it says.
    fn wait(&mut self, time: Option<Duration>) {
        let till = time.map(|t| Instant::now() + t);
        loop {
            let line = match till {
                Some(till) => {
                    let left = till.saturating_duration_since(Instant::now());
                    match self.inbox.recv_timeout(left) {
                        Ok(line) => line,
                        Err(RecvTimeoutError::Timeout) => return,
                        Err(_) if self.deaf => {
                            return std::thread::sleep(left);
                        }
                        Err(_) => std::process::exit(0),
                    }
                }
                None => match self.inbox.recv() {
                    Ok(line) => line,
                    Err(_) => std::process::exit(0),
                },
            };
            if self.deaf {
                continue;
            }
            match self.agent.read(&line, self.busy) {
                Told::Message { id, text, mid } if mid && self.busy => {
                    self.agent.taken(&id);
                    self.keep(&id, &text);
                }
                Told::Message { id, text, .. } => self.queue.push_back((id, text)),
                Told::Answer { id, answer } => {
                    let trace = home().join("received-answers");
                    if trace.is_file() {
                        add(&trace, &answer);
                    }
                    self.answers.insert(id, answer);
                }
                Told::Stop => self.stop = true,
                Told::StopJob(process) => {
                    let id = process.trim_start_matches('p').to_owned();
                    if let Some(command) = self.jobs.remove(&id) {
                        self.agent.job_over(&id, &command);
                        // A command can wake the assistant for one more turn.
                        if let Ok(words) = std::fs::read_to_string(home().join("job-reply")) {
                            self.agent.begins("wake");
                            if !words.is_empty() {
                                self.say(&words, 0);
                            }
                            self.agent.ends(End::Whole);
                        }
                    }
                }
                Told::Nothing => {}
            }
            if time.is_none() {
                return;
            }
        }
    }

    fn pause(&mut self, ms: u64) {
        self.wait(Some(Duration::from_millis(ms)));
    }

    fn keep(&mut self, id: &str, text: &str) {
        add(&home().join(self.agent.session()), text);
        self.agent.records(id, text);
    }

    fn say(&mut self, text: &str, pause: u64) {
        self.stream_words(text, pause, None);
    }

    fn stream_words(&mut self, text: &str, pause: u64, mut gate: Option<PathBuf>) {
        let (id, mut said) = (self.name(), String::new());
        self.agent.paragraph(&id);
        for word in text.split_inclusive(' ') {
            if self.stop {
                break;
            }
            self.agent.word(&id, word);
            said.push_str(word);
            // The window test releases all counters after editing a draft
            // against the first delta. A missed release must fail the turn.
            if let Some(path) = gate.take() {
                let deadline = Instant::now() + Duration::from_secs(90);
                while !self.stop && path.try_exists().unwrap() {
                    assert!(Instant::now() < deadline, "waiting for the window to release count");
                    self.pause(20);
                }
            }
            self.pause(pause);
        }
        self.agent.said(&id, &said);
    }

    fn answer(&mut self, id: &str) -> Option<String> {
        while !self.stop {
            if let Some(answer) = self.answers.remove(id) {
                return Some(answer);
            }
            self.wait(None);
        }
        None
    }

    // Nobody waits for the command it leaves behind: that is what is tested.
    #[allow(clippy::zombie_processes)]
    fn turn(&mut self, id: &str, text: &str) {
        (self.busy, self.stop) = (true, false);
        self.agent.begins(id);
        let before = std::fs::read_to_string(home().join(self.agent.session()));
        self.keep(id, text);
        let has = |word: &str| text.split_whitespace().any(|w| w == word);
        let number = |word: &str| {
            let mut words = text.split_whitespace().skip_while(|w| *w != word);
            words.nth(1).and_then(|w| w.parse::<usize>().ok())
        };
        if matches!(text, "retry when ready" | "hold stream") {
            if text == "hold stream" {
                self.say("Working", 0);
            } else {
                self.agent.retry();
            }
            let ready = home().join("retry-go");
            for _ in 0..500 {
                if self.stop || ready.is_file() {
                    break;
                }
                self.pause(20);
            }
        }
        if has("non-json") {
            noise();
        }
        #[cfg(unix)]
        if has("nested-engine")
            && let Ok(config) = std::fs::read(home().join("nested.json"))
        {
            let (program, folder): (PathBuf, PathBuf) = serde_json::from_slice(&config).unwrap();
            let inner = client::Home::at(folder).unwrap();
            client::start_engine(&program, &inner).unwrap();
        }
        #[cfg(unix)]
        if has("orphan-fixture") {
            use std::os::unix::process::CommandExt;
            use std::process::{Command, Stdio};
            let program = std::env::current_exe().unwrap();
            let ready = ["orphan-command", "orphan-attached", "orphan-detached"];
            let mut workers = Vec::new();
            for name in ready {
                let mut cmd = if name == "orphan-command" {
                    Command::new(&program)
                } else {
                    let mut hup = Command::new("nohup");
                    hup.arg(&program);
                    hup
                };
                if name != "orphan-detached" {
                    cmd.process_group(0);
                }
                if name != "orphan-attached" {
                    cmd.stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null());
                }
                workers.push(
                    cmd.args(["--stand-in-orphan", name])
                        .arg(home())
                        .spawn()
                        .unwrap(),
                );
            }
            let start = Instant::now();
            while !ready.iter().all(|name| home().join(name).is_file())
                || !home().join("orphan-branch").is_file()
            {
                assert!(start.elapsed() < Duration::from_secs(8));
                self.pause(2);
            }
            // No grace period for the host's periodic tree snapshot.
            if has("vanish") {
                // Model a fatal external signal without targeting an arbitrary PID.
                unsafe { libc::raise(libc::SIGKILL) };
                unreachable!();
            }
            drop(workers);
        }
        for (marker, arg) in [
            ("local-listener", "--stand-in-listen"),
            ("large-command", "--stand-in-allocate"),
        ] {
            if !has(marker) {
                continue;
            }
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut child, 0);
            #[cfg(windows)]
            client::background(&mut child);
            child.arg(arg);
            if marker == "large-command" {
                child.arg(home());
            }
            let mut child = child.spawn().unwrap();
            std::thread::spawn(move || {
                let status = child.wait().unwrap();
                // Do not race a descriptor snapshot with the child's final
                // exit. A successful wait also proves that no probe arrived.
                if marker == "local-listener" && status.success() {
                    std::fs::write(home().join("closed"), child.id().to_string()).unwrap();
                }
            });
        }
        // A command in a group of its own, as the shells of agents are.
        if has("shell") {
            #[cfg(windows)]
            let child = client::background(&mut std::process::Command::new(
                std::env::current_exe().unwrap(),
            ))
            .arg("--stand-in-sleep")
            .spawn()
            .unwrap();
            #[cfg(unix)]
            use std::os::unix::process::CommandExt;
            #[cfg(unix)]
            let mut sleep = std::process::Command::new("sleep");
            #[cfg(unix)]
            let child = sleep.arg("300").process_group(0).spawn().unwrap();
            std::fs::write(home().join("shell"), child.id().to_string()).unwrap();
        }
        if has("steps") {
            for n in 0..3 {
                let id = self.name();
                self.agent.step(&id, &format!("ls {n}"), false);
                self.pause(20);
                self.agent.stepped(&id, &format!("file{n}"));
            }
        }
        if has("hold-step") {
            let id = self.name();
            let command = "ls missing";
            let gate = home().join("hold-step");
            self.agent.step(&id, command, false);
            for _ in 0..PROBE_TICKS {
                if self.stop || !gate.is_file() {
                    break;
                }
                self.pause(20);
            }
            self.agent.job_over(&id, command);
        }
        if has("picture") {
            let id = self.name();
            self.agent.step(&id, "draw", false);
            self.agent.stepped(&id, "picture");
        }
        if has("reviewer") {
            let id = self.name();
            self.agent.step(&id, "reviewer", true);
            self.jobs.insert(id, "reviewer".into());
        }
        if has("back") {
            let id = self.name();
            self.agent.step(&id, "npm run dev", true);
            self.jobs.insert(id, "npm run dev".into());
        }
        if has("stale-finish") {
            self.agent.stale_completion();
        }
        if has("ask") {
            let id = if has("shared-rpc") {
                "approval".into()
            } else {
                self.name()
            };
            self.agent.ask(&id, "rm x");
            if let Some(answer) = self.answer(&id) {
                self.say(&format!("Answer: {answer}"), 0);
            }
        }
        if text == "create the sample" {
            let id = self.name();
            self.agent.ask(&id, "touch sample.txt");
            if self.answer(&id).as_deref() == Some("yes") {
                std::fs::write(home().join("sample.txt"), "").unwrap();
            }
        }
        if text == "list private threads" {
            let id = self.name();
            let allowed = arg("--allowedTools")
                .is_some_and(|rules| rules.split(',').any(|r| r == "Bash(kit threads)"));
            if !allowed {
                self.agent.ask(&id, "kit threads");
            }
            if allowed || self.answer(&id).as_deref() == Some("yes") {
                let root = PathBuf::from(std::env::var_os("HERDR_NATIVE_HOME").unwrap());
                let bin = std::env::split_paths(&std::env::var_os("PATH").unwrap())
                    .next()
                    .unwrap();
                assert_eq!(bin, root.join("bin"));
                assert!(bin.join("kit").is_file());
                let reply = std::process::Command::new("kit")
                    .arg("threads")
                    .output()
                    .unwrap();
                assert!(
                    reply.status.success(),
                    "{}",
                    String::from_utf8_lossy(&reply.stderr)
                );
                assert!(String::from_utf8_lossy(&reply.stdout).contains("(this thread)"));
                let browser = PathBuf::from(std::env::var_os("BROWSER").unwrap());
                assert_eq!(browser, bin.join("xdg-open"));
                let open = std::process::Command::new(browser)
                    .env("PATH", &bin)
                    .arg(".")
                    .output()
                    .unwrap();
                assert!(open.status.success(), "{open:?}");
                self.say("Found my own thread", 0);
            }
        }
        if has("question") {
            let id = if has("shared-rpc") {
                "approval".into()
            } else {
                self.name()
            };
            self.agent.question(&id);
            if let Some(answer) = self.answer(&id) {
                self.say(&format!("Colour: {answer}"), 0);
            }
        }
        if has("deaf") {
            unsafe extern "C" {
                fn signal(signal: i32, handler: usize) -> usize;
            }
            const SIGTERM: i32 = 15;
            const SIG_IGN: usize = 1;
            unsafe { signal(SIGTERM, SIG_IGN) };
            self.deaf = true;
            self.say("I can't hear you.", 0);
            self.pause(600_000);
        }
        // The load case in herdr-kit tests/load.ts: a word every 8 ms,
        // Markdown and four short tool calls between paragraphs.
        if let Some(seconds) = number("storm") {
            let until = Instant::now() + Duration::from_secs(seconds as u64);
            for section in 1.. {
                if self.stop || Instant::now() >= until {
                    break;
                }
                let mut words = format!("## Review {section}\n\n");
                words.push_str("We changed the shop navigation to keep the current category visible while the next results load. The filter keeps its value.\n\n");
                words.push_str(
                    "- Start at the **catalogue**.\n- Open [details](src/item.rs:3).\n\n```rs\n",
                );
                for n in 0..14 {
                    words.push_str(&format!(
                        "let item_{n} = lookup({section}, {n}).unwrap();\n"
                    ));
                }
                words.push_str("```\n\n| Region | Items |\n|---|---|\n| West | 3 |\n| East | 8 |\n\nAll categories still work with the same filter.\n");
                self.say(&words, 8);
                for n in 0..4 {
                    if self.stop {
                        break;
                    }
                    let id = self.name();
                    self.agent.step(&id, &format!("cat src/item{n}.rs"), false);
                    self.pause(60);
                    self.agent.stepped(&id, "pub struct Item;");
                }
            }
        }
        if let Some(count) = number("count") {
            // As agents write, not in one endless line.
            let end = |n| match has("paragraphs") && n % 60 == 0 {
                true => "\n\n",
                false => " ",
            };
            let words: String = (1..=count).map(|n| format!("{n}{}", end(n))).collect();
            let gate = home().join("hold-after-first-count");
            self.stream_words(words.trim_end(), number("every").unwrap_or(2) as u64, Some(gate));
        }
        if has("crash") {
            die("out of luck");
        }
        if has("recall") {
            let before = before.unwrap_or_default();
            self.say(&before.lines().collect::<Vec<_>>().join("|"), 0);
        }
        let end = match (self.stop, has("limit")) {
            (true, _) => End::Stopped,
            (_, true) => End::Limit,
            _ => End::Whole,
        };
        if has("compact-only") {
            out(
                json!({"type":"system","subtype":"compact_boundary","compact_metadata":{"pre_tokens":100,"post_tokens":20}}),
            );
        } else if end == End::Whole {
            let text = talk::kit::Letter::parse(text).map_or(text, |l| l.text);
            self.say(&format!("Done: {text}"), 0);
        }
        if end == End::Limit
            && let Some(delay) = number("reset")
        {
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + delay as u64;
            out(
                json!({"method":"account/rateLimits/updated","params":{"rateLimits":{"primary":{"usedPercent":100,"resetsAt":at}}}}),
            );
        }
        self.busy = false;
        self.agent.ends(end);
        if has("named") {
            self.pause(300);
            self.agent.names("The door");
        }
    }
}

#[path = "stand-in/acp.rs"]
mod acp;
#[path = "stand-in/goals.rs"]
mod goals;
#[path = "stand-in/titles.rs"]
mod titles;

#[cfg(windows)]
#[path = "../../client/tests/support/console.rs"]
mod console;

#[cfg(unix)]
#[path = "stand-in/pooled.rs"]
mod pooled;

fn main() {
    // All launchers prepare the area. A delayed background probe must not
    // recreate a home after its owner has removed it.
    if !home().is_dir() {
        return;
    }
    #[cfg(unix)]
    if let Some(socket) = arg("--listen").and_then(|s| s.strip_prefix("unix://").map(str::to_owned))
    {
        return pooled::run(&socket);
    }
    #[cfg(windows)]
    {
        let folder = home().join("no-console");
        if folder.is_dir() {
            console::assert_hidden();
            std::fs::write(folder.join(std::process::id().to_string()), b"hidden").unwrap();
        }
    }
    #[cfg(unix)]
    if std::env::args().nth(1).as_deref() == Some("--stand-in-orphan") {
        let name = std::env::args().nth(2).unwrap();
        assert!(matches!(
            name.as_str(),
            "orphan-command" | "orphan-attached" | "orphan-detached" | "orphan-branch"
        ));
        if matches!(name.as_str(), "orphan-command" | "orphan-branch") {
            // A plain command and a worker inside a detached group need not
            // inherit a shell's choice to ignore hangups.
            unsafe { libc::signal(libc::SIGHUP, libc::SIG_DFL) };
        }
        if name == "orphan-command" && home().join("orphan-resist").exists() {
            unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
        }
        let branch = (name == "orphan-detached").then(|| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--stand-in-orphan", "orphan-branch"])
                .arg(home())
                .spawn()
                .unwrap()
        });
        std::fs::write(home().join(name), std::process::id().to_string()).unwrap();
        let start = Instant::now();
        while home().join("orphan-gate").exists() && start.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(10));
        }
        if let Some(mut branch) = branch {
            let _ = branch.wait();
        }
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--stand-in-listen") {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(home().join("listener"), port.to_string()).unwrap();
        for _ in 0..PROBE_TICKS {
            if !home().join("listening").is_file() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--stand-in-allocate") {
        let pages = vec![1u8; 12 * 1024 * 1024];
        std::hint::black_box(&pages);
        std::fs::write(home().join("large-pid"), std::process::id().to_string()).unwrap();
        std::thread::sleep(Duration::from_secs(30));
        std::hint::black_box(pages);
        return;
    }
    if home().join("broken").exists() {
        die("can't start");
    }
    let name = std::env::args().next().unwrap();
    #[cfg(windows)]
    let name = name.strip_suffix(".exe").unwrap_or(&name).to_owned();
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--stand-in-sleep") {
        std::thread::sleep(std::time::Duration::from_secs(60));
        return;
    }
    if home().join("check-accounts").is_file() && std::env::var_os("HERDR_NATIVE_CHAT").is_some() {
        assert!(signed_in(if name.ends_with("codex") {
            "codex"
        } else {
            "claude"
        }));
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    if home().join("tool-servers").is_file() {
        add(&home().join("tool-starts"), &std::process::id().to_string());
    }
    if name.ends_with("codex") && args == ["--no-daemon"] {
        let cwd = std::env::current_dir().unwrap();
        std::fs::write(home().join("cli-folder"), cwd.to_string_lossy().as_bytes()).unwrap();
        return;
    }
    let resumed = match args.as_slice() {
        [first, second, id]
            if name.ends_with("codex") && first == "--no-daemon" && second == "resume" =>
        {
            Some(id)
        }
        [first, id] if name.ends_with("claude") && first == "--resume" => Some(id),
        _ => None,
    };
    if let Some(id) = resumed {
        assert!(std::env::var_os("CODEX_THREAD_ID").is_none());
        assert!(std::env::var_os("HERDR_KIT_CHAT").is_none());
        assert_eq!(std::env::var("HERDR_NATIVE_CHAT").unwrap(), "c1");
        assert!(
            std::env::split_paths(&std::env::var_os("PATH").unwrap())
                .next()
                .unwrap()
                .ends_with("state/bin")
        );
        std::fs::write(home().join("cli-open"), id).unwrap();
        let _ = std::io::stdin().read_line(&mut String::new());
        if name.ends_with("claude") {
            Claude::new().records("terminal", "second");
        }
        return;
    }
    if let Some(row) = agents::ACP
        .iter()
        .find(|row| std::path::Path::new(&name).ends_with(row.bin))
    {
        return acp::run(row);
    }
    let agent: Box<dyn Dialect> = if name.ends_with("codex") {
        Box::<Codex>::default()
    } else {
        Box::new(Claude::new())
    };
    let (told, inbox) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            // A message with this word is as if it had never come.
            if line.contains("mute") {
                continue;
            }
            let value: Value = serde_json::from_str(&line).expect("a message");
            let input = if value["type"] == "user" {
                &value["message"]["content"]
            } else {
                &value["params"]["input"]
            };
            record_attachments(input);
            if let Some(first) = input[0]["text"]
                .as_str()
                .filter(|s| s.starts_with("<earlier-conversation>"))
            {
                std::fs::write(home().join("retelling"), first).unwrap();
            }
            let _ = told.send(value);
        }
    });
    let mut me = StandIn {
        agent,
        inbox,
        queue: VecDeque::new(),
        answers: HashMap::new(),
        jobs: HashMap::new(),
        busy: false,
        stop: false,
        deaf: false,
        count: 0,
    };
    loop {
        match me.queue.pop_front() {
            Some((id, text)) => me.turn(&id, &text),
            None => me.wait(None),
        }
    }
}
