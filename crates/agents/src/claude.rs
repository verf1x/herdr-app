//! Claude Code over its own stream-json protocol: the person's program, login
//! and settings. What is known of the protocol comes from herdr-kit, where it
//! was in daily use.

mod meter;
mod past;
mod record;
mod tools;

pub(crate) use tools::result as words;

pub(crate) use past::{Reader, is_typed};
pub use record::Card;
pub(crate) use record::{before, card, file, folder, live, title};

use crate::*;
use serde_json::json;
use std::collections::BTreeMap;
use talk::*;

/// Claude writes down who began a session. Without a name of its own it takes
/// itself for a script's and gives its conversations no titles.
pub const ENTRY: &str = "herdr-native";
/// Its fast mode. It is paid from usage credits, so it is on only where the
/// person has chosen it: https://code.claude.com/docs/en/fast-mode
const FAST: &str = "fast";
const HELLO: &str = "init";
/// Words of a finished job that are kept.
const REPORT: usize = 12_000;

/// What the person chose in its own settings, in the terminal too.
pub(crate) fn usual() -> Settings {
    let file = folder().map(|f| f.join("settings.json"));
    let words = file.and_then(|f| std::fs::read(f).ok()).unwrap_or_default();
    chosen_in(&serde_json::from_slice(&words).unwrap_or_default())
}

/// A mode that has no name here stays without one.
fn chosen_in(settings: &Value) -> Settings {
    let word = |v: &Value| v.as_str().filter(|w| !w.is_empty()).map(str::to_owned);
    let mode = &settings["permissions"]["defaultMode"];
    let mode = mode.as_str().unwrap_or("default");
    Settings {
        model: word(&settings["model"]),
        effort: word(&settings["effortLevel"]),
        access: MODES.iter().find(|m| m.1 == mode).map(|m| m.0),
        ..Settings::default()
    }
}

const MODES: [(Access, &str); 4] = [
    (Access::Ask, "default"),
    (Access::Edits, "acceptEdits"),
    (Access::Plan, "plan"),
    (Access::Full, "bypassPermissions"),
];

fn mode(access: Access) -> &'static str {
    MODES
        .iter()
        .find(|m| m.0 == access)
        .expect("every access has a mode")
        .1
}

fn access(mode: &str) -> Option<Access> {
    MODES.iter().find(|m| m.1 == mode).map(|m| m.0)
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Claude {
    session: Option<String>,
    /// We only receive suggestions a user already enabled in their provider.
    /// No prompt-suggestion flag or model request is added by the bridge.
    awaiting_result: bool,
    /// A background job can wake Claude without a user message. Its
    /// result completes that local turn only.
    background_turn: bool,
    command: Option<String>,
    finished: crate::RecentEnds,
    may_suggest: bool,
    last_suggestion: Option<String>,
    greeted: bool,
    /// What the program works with now.
    runs: Settings,
    /// Settings it refused to change to.
    refused: Option<Settings>,
    /// How many questions it was asked, and those without an answer.
    asked: u64,
    waiting: BTreeMap<String, Request>,
    /// What the person has to answer, as it was asked.
    asks: BTreeMap<String, Value>,
    /// Answers that need nobody, until they are written.
    owed: BTreeMap<String, Value>,
    stopping: bool,

    /// The mode it says it works in.
    mode: String,
    model: Option<String>,
    meter: meter::Meter,
    /// The message that is streamed, and the last ones that were: they come whole, too.
    message: String,
    streamed: Vec<String>,
    /// Paragraphs of the message by their number: is it a thought?
    paragraphs: BTreeMap<u64, bool>,
    /// The last message was a whole answer.
    answered: bool,
    acts: BTreeMap<String, Act>,
    /// Sub-agents of a sub-agent, by the call that began them: they show in the row of the first one.
    under: BTreeMap<String, String>,
    jobs: BTreeMap<String, KnownJob>,
    tasks: Vec<Task>,
    /// Its words about a failed request, and what kind it was.
    failed: Option<(String, String)>,
    /// When a used-up limit comes back.
    limit: Option<Time>,
    /// The turn was stopped or failed: the queue waits for the person.
    held: bool,
}

#[derive(Debug, Serialize, Deserialize)]
enum Request {
    Hello,
    Model(Option<String>),
    Effort(Option<String>),
    Fast(bool),
    Access(Option<Access>),
    Other,
}

#[derive(Debug, Serialize, Deserialize)]
struct KnownJob {
    agent: bool,
    back: bool,
    /// It was told to stop.
    ending: bool,
}

impl Claude {
    /// `tasks`: the list of the conversation so far.
    pub fn new(begin: &Begin, settings: &Settings, tasks: Vec<Task>) -> Self {
        let (Begin::New(session) | Begin::Resume { session, .. } | Begin::Copy { session, .. }) =
            begin;
        Self {
            session: Some(session.clone()),
            runs: settings.clone(),
            tasks,
            ..Self::default()
        }
    }

    pub fn load(state: Value) -> serde_json::Result<Self> {
        serde_json::from_value(state)
    }

    pub fn program(begin: &Begin, settings: &Settings) -> Program {
        let mut args = "-p --output-format stream-json --input-format stream-json --verbose --include-partial-messages --permission-prompt-tool stdio --thinking-display summarized"
            .split(' ')
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut add = |l: &[&str]| args.extend(l.iter().map(|s| (*s).to_owned()));
        if let Some(m) = &settings.model {
            add(&["--model", m]);
        }
        if let Some(e) = &settings.effort {
            add(&["--effort", e]);
        }
        if settings.speed.as_deref() == Some(FAST) {
            add(&["--settings", r#"{"fastMode":true}"#]);
        }
        if let Some(a) = settings.access {
            add(&["--permission-mode", mode(a)]);
        }
        // Not given by this, only possible to give later.
        add(&["--allow-dangerously-skip-permissions"]);
        let at = match begin {
            Begin::New(session) => {
                add(&["--session-id", session]);
                &None
            }
            Begin::Resume { session, at } => {
                add(&["--resume", session]);
                at
            }
            Begin::Copy { from, session, at } => {
                add(&["--resume", from, "--fork-session", "--session-id", session]);
                at
            }
        };
        if let Some(at) = at {
            add(&["--resume-session-at", at]);
        }
        // A task list, and a word when the agent has nothing left to do.
        let env = [
            ("CLAUDE_CODE_ENTRYPOINT", ENTRY),
            ("CLAUDE_CODE_ENABLE_TODO_TOOLS", "1"),
            ("CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS", "1"),
        ];
        Program {
            name: "claude".into(),
            args,
            env: env.map(|(k, v)| (k.into(), v.into())).into(),
        }
    }
}

impl Bridge for Claude {
    fn can(&self) -> Can {
        Can {
            steer: true,
            pictures: true,
            stop_job: true,
            go_back: true,
            compact: true,
            speed_costs: true,
            reset_speed: false,
            plan_reset: Some(PlanReset::OpenUsage),
            compact_instructions: true,
            review: false,
            titles: false,
            hear_why: true,
            mark: '/',
        }
    }

    fn has_offered(&self) -> bool {
        self.greeted && !self.waiting.values().any(|r| matches!(r, Request::Hello))
    }

    fn stuck(&self) -> bool {
        self.refused.is_some()
    }

    fn save(&self) -> Value {
        serde_json::to_value(self).expect("plain data")
    }

    fn next(&self, want: &Want) -> Vec<Value> {
        let mut lines: Vec<Value> = self.owed.values().cloned().collect();
        let mut asked = self.asked;
        let mut ask = |lines: &mut Vec<Value>, request: Value| {
            asked += 1;
            lines.push(json!({"type": "control_request", "request_id": format!("r{asked}"), "request": request}));
        };
        if !self.greeted {
            lines.push(json!({"type": "control_request", "request_id": HELLO, "request": {"subtype": "initialize"}}));
        }
        lines.extend(self.meter.request());
        for (id, answer) in want.answers {
            if let Some(asked) = self.asks.get(id) {
                lines.push(response(id, reply(asked, answer, &want.settings)));
            }
        }
        for id in want
            .stop_jobs
            .iter()
            .filter(|id| self.jobs.get(*id).is_some_and(|j| !j.ending))
        {
            ask(&mut lines, json!({"subtype": "stop_task", "task_id": id}));
        }
        if want.stop {
            if !self.stopping {
                ask(
                    &mut lines,
                    json!({"subtype": "interrupt", "cancel_queued": true}),
                );
            }
            return lines;
        }
        let Some(message) = want.message else {
            return lines;
        };
        // One that can't even begin should not take the message with it.
        let greeting = self.waiting.values().any(|r| matches!(r, Request::Hello));
        if !self.greeted || greeting {
            return lines;
        }
        // New settings wait for the end of the turn.
        let (to, runs) = (&want.settings, &self.runs);
        if !want.mid && self.refused.as_ref() != Some(to) {
            // The message goes after the last change was answered.
            if self.waiting.values().any(|r| !matches!(r, Request::Other)) {
                return lines;
            }
            let before = lines.len();
            if to.model != runs.model {
                // Without one it takes what is set for everywhere.
                ask(
                    &mut lines,
                    to.model.as_ref().map_or(
                        json!({"subtype": "set_model"}),
                        |m| json!({"subtype": "set_model", "model": m}),
                    ),
                );
            }
            if to.effort != runs.effort {
                ask(
                    &mut lines,
                    json!({"subtype": "apply_flag_settings", "settings": {"effortLevel": to.effort}}),
                );
            }
            if fast(to) != fast(runs) {
                ask(
                    &mut lines,
                    json!({"subtype": "apply_flag_settings", "settings": {"fastMode": fast(to)}}),
                );
            }
            if to.allows() != runs.allows() {
                ask(
                    &mut lines,
                    json!({"subtype": "set_permission_mode", "mode": mode(to.allows())}),
                );
            }
            if lines.len() > before {
                return lines;
            }
        }
        // The message is the last of the texts: only there it is taken for a command.
        let texts = want
            .before
            .map(attach::before)
            .into_iter()
            .chain([attach::join(&message.text, &message.files)]);
        let mut content: Vec<Value> = texts.map(|t| json!({"type": "text", "text": t})).collect();
        content.extend(want.pictures.iter().map(|p| json!({"type": "image", "source": {"type": "base64", "media_type": p.media, "data": p.data}})));
        let mut line = json!({"type": "user", "uuid": message.id, "message": {"role": "user", "content": content}, "parent_tool_use_id": null, "session_id": self.session});
        if want.mid {
            line["priority"] = "next".into();
        }
        lines.push(line);
        lines
    }

    fn wrote(&mut self, line: &Value, _: Time, out: &mut Heard) {
        match text(line, "type") {
            "user" => {
                if !self.awaiting_result {
                    self.command = line["uuid"].as_str().map(String::from);
                }
                self.awaiting_result = true;
                self.may_suggest = false;
                self.meter.cancel();
                let words = list(&line["message"]["content"])
                    .filter_map(|b| b["text"].as_str())
                    .next_back()
                    .unwrap_or("");
                let (words, files) = attach::split(words);
                out.tell(Event::Sent(Message {
                    id: text(line, "uuid").into(),
                    text: words,
                    files,
                    now: false,
                }));
            }
            "control_request" => {
                let (id, r) = (text(line, "request_id"), &line["request"]);
                if r["subtype"] == "get_context_usage" {
                    self.meter.wrote(id);
                    return;
                }
                let settings = &r["settings"];
                let request = match text(r, "subtype") {
                    "initialize" => {
                        self.greeted = true;
                        Request::Hello
                    }
                    "interrupt" => {
                        self.stopping = true;
                        Request::Other
                    }
                    "stop_task" => {
                        if let Some(job) = self.jobs.get_mut(text(r, "task_id")) {
                            job.ending = true;
                        }
                        Request::Other
                    }
                    "set_model" => Request::Model(r["model"].as_str().map(Into::into)),
                    "set_permission_mode" => Request::Access(access(text(r, "mode"))),
                    "apply_flag_settings" => match settings["fastMode"].as_bool() {
                        Some(on) => Request::Fast(on),
                        None => Request::Effort(settings["effortLevel"].as_str().map(Into::into)),
                    },
                    _ => Request::Other,
                };
                self.asked += (id != HELLO) as u64;
                self.waiting.insert(id.into(), request);
            }
            "control_response" => {
                let id = text(&line["response"], "request_id");
                self.owed.remove(id);
                for change in list(&line["response"]["response"]["updatedPermissions"])
                    .filter(|c| c["type"] == "setMode")
                {
                    self.runs.access = access(text(change, "mode"));
                }
                if self.asks.remove(id).is_some() {
                    out.tell(Event::Unasked { id: id.into() });
                }
            }
            _ => {}
        }
    }

    fn heard(&mut self, line: &Value, settings: &Settings, at: Time, out: &mut Heard) {
        let sub = line["parent_tool_use_id"]
            .as_str()
            .map(|s| self.under.get(s).cloned().unwrap_or_else(|| s.to_owned()));
        match text(line, "type") {
            // From here on a message is in the conversation; before that a stop drops it.
            "command_lifecycle" => {
                if line["state"] == "started" {
                    self.may_suggest = false;
                    // It names a turn by the message that began it.
                    let id = text(line, "command_uuid");
                    if !self.awaiting_result {
                        self.command = Some(id.into());
                    }
                    out.tell(Event::Taken {
                        id: id.into(),
                        turn: Some(id.into()),
                    });
                }
            }
            "stream_event" if sub.is_none() => self.stream(&line["event"], out),
            "stream_event" | "keep_alive" | "conversation_reset" | "tool_progress" => {}
            "assistant" => self.assistant(line, sub.as_deref(), out),
            "user" => self.results(line, sub.as_deref(), out),
            "control_request" => self.requested(line, settings, out),
            "control_cancel_request" => {
                let id = text(line, "request_id");
                self.owed.remove(id);
                self.asks.remove(id);
                out.tell(Event::Unasked { id: id.into() });
            }
            "control_response" => self.replied(&line["response"], settings, out),
            "system" => {
                if let Some(mode) = line["permissionMode"].as_str() {
                    self.mode = mode.into();
                }
                self.system(line, at, out);
            }
            "rate_limit_event" => {
                let info = &line["rate_limit_info"];
                self.limit = info["resetsAt"]
                    .as_u64()
                    .filter(|_| info["status"] == "rejected")
                    .map(|s| s * 1000);
            }
            "result" => self.result(line, out),
            "prompt_suggestion" => {
                let id = text(line, "uuid");
                let prompt = text(line, "suggestion").trim();
                if self.may_suggest
                    && !self.awaiting_result
                    && !self.stopping
                    && self.asks.is_empty()
                    && sub.is_none()
                    && self
                        .session
                        .as_deref()
                        .is_some_and(|s| !s.is_empty() && line["session_id"] == s)
                    && !id.trim().is_empty()
                    && id.len() <= 128
                    && self.last_suggestion.as_deref() != Some(id)
                    && talk::goal::valid(prompt)
                {
                    self.may_suggest = false;
                    self.last_suggestion = Some(id.into());
                    out.tell(Event::Suggestion(Box::new(talk::goal::Suggestion {
                        id: id.into(),
                        text: prompt.into(),
                    })));
                }
            }
            other => out.tell(Event::Unknown(other.into())),
        }
    }
}

impl Claude {
    fn system(&mut self, line: &Value, at: Time, out: &mut Heard) {
        match text(line, "subtype") {
            "init" => {
                self.meter.init(text(line, "claude_code_version"));
                if let Some(new) = line["session_id"].as_str()
                    && self.session.as_deref() != Some(new)
                {
                    // After `/clear` it goes on in a new session, and so does the chat.
                    if self.session.replace(new.into()).is_some() {
                        self.tasks.clear();
                        self.meter.clear(out);
                        out.tell(Event::Cleared);
                    }
                }
                out.events.extend(self.session.clone().map(Event::Session));
                let model = line["model"].as_str();
                if self.model.as_deref() != model {
                    self.meter.clear(out);
                    self.model = model.map(str::to_owned);
                }
                out.events.extend(self.model.clone().map(Event::Model));
                out.servers = crate::Servers::claude(&line["mcp_servers"]);
                for server in list(&line["mcp_servers"]).filter(|s| s["status"] == "failed") {
                    out.tell(Event::NoteOnce(Note::ServerFailed {
                        name: crate::Servers::label(text(server, "name")).into(),
                    }));
                }
                out.events.extend(slow(line));
                // Also a turn it began itself: a job in the background reported back.
                self.background_turn = !self.awaiting_result;
                out.tell(Event::Began);
            }
            "compact_boundary" => {
                out.tell(Event::Freed);
                let m = &line["compact_metadata"];
                out.tell(Event::Note(Note::Compacted {
                    from: m["pre_tokens"].as_u64(),
                    to: m["post_tokens"].as_u64(),
                }));
            }
            "status" => {
                out.tell(if line["status"] == "compacting" {
                    Event::Held(Hold::Compact)
                } else {
                    Event::Freed
                });
                if line["compact_result"] == "failed" {
                    out.tell(Event::Note(Note::CompactFailed {
                        why: text(line, "compact_error").into(),
                    }));
                }
            }
            "api_retry" => {
                let why = match line["error_status"].as_u64() {
                    None => RetryWhy::Offline,
                    Some(429) => RetryWhy::TooMany,
                    Some(500..) => RetryWhy::Overloaded,
                    _ => RetryWhy::Failed,
                };
                let until = line["retry_delay_ms"]
                    .as_u64()
                    .map(|ms| at.saturating_add(ms));
                out.tell(Event::Held(Hold::Retry {
                    why,
                    detail: crate::retry_detail(text(line, "error_message")),
                    count: line["attempt"].as_u64(),
                    max: line["max_retries"].as_u64(),
                    until,
                }));
            }
            "model_refusal_fallback" if line["scope"] != "local" => {
                let to = text(line, "fallback_model").to_owned();
                self.meter.clear(out);
                self.model = Some(to.clone());
                out.tell(Event::Model(to.clone()));
                out.tell(Event::Note(Note::Model {
                    from: text(line, "original_model").into(),
                    to,
                }));
            }
            // Nothing is left, not even in the background.
            "session_state_changed" => {
                if line["state"] == "idle" && !self.held && !self.awaiting_result {
                    out.tell(Event::Rests);
                }
            }
            what => self.job(what, line, at, out),
        }
    }

    /// Sub-agents and commands; Claude calls both tasks.
    fn job(&mut self, what: &str, line: &Value, at: Time, out: &mut Heard) {
        let (id, item) = (
            text(line, "task_id").to_owned(),
            text(line, "tool_use_id").to_owned(),
        );
        match what {
            "task_started" if line["ambient"] != true && line["skip_transcript"] != true => {
                let (agent, back) = (
                    line["task_type"] == "local_agent",
                    line["is_backgrounded"] == true,
                );
                self.jobs.insert(
                    id.clone(),
                    KnownJob {
                        agent,
                        back,
                        ending: false,
                    },
                );
                let log = line["output_file"].as_str().map(Into::into);
                out.tell(Event::Job(Job {
                    id,
                    item,
                    agent,
                    title: text(line, "description").into(),
                    now: String::new(),
                    since: at,
                    back,
                    tokens: None,
                    log,
                }));
            }
            "task_progress" => out.tell(Event::JobNow {
                id,
                now: text(line, "description").into(),
                tokens: line["usage"]["total_tokens"].as_u64(),
            }),
            "task_updated" if line["patch"]["is_backgrounded"] == true => self.goes_back(&id, out),
            "background_tasks_changed" => {
                for id in list(&line["tasks"]).filter_map(|t| t["task_id"].as_str()) {
                    self.goes_back(id, out);
                }
            }
            "task_notification" => {
                let agent = self.jobs.remove(&id).is_some_and(|j| j.agent);
                let state = match text(line, "status") {
                    "failed" => StepState::Failed,
                    "stopped" => StepState::Stopped,
                    _ => StepState::Done,
                };
                let log = line["output_file"]
                    .as_str()
                    .filter(|_| !agent)
                    .map(Into::into);
                out.tell(Event::JobEnded {
                    id,
                    item,
                    state,
                    out: clip(text(line, "summary"), REPORT),
                    log,
                });
            }
            _ => {}
        }
    }

    fn goes_back(&mut self, id: &str, out: &mut Heard) {
        if let Some(job) = self.jobs.get_mut(id)
            && !std::mem::replace(&mut job.back, true)
        {
            out.tell(Event::JobBack { id: id.into() });
        }
    }

    fn result(&mut self, line: &Value, out: &mut Heard) {
        let id = line["uuid"].as_str();
        let stopped = text(line, "terminal_reason").starts_with("aborted");
        let failed_result = line["is_error"] == true || text(line, "subtype").starts_with("error");
        let success = line["subtype"] == "success" || line["terminal_reason"] == "completed";
        // An older stream can omit result IDs. Once this connection has
        // supplied one, an anonymous status cannot release a pending turn.
        let named = self.finished.named() || line.get("uuid").is_some();
        let own = self
            .session
            .as_deref()
            .is_some_and(|s| !s.is_empty() && line["session_id"] == s);
        if !self.awaiting_result && !self.answered && !self.background_turn
            || !line["parent_tool_use_id"].is_null()
            || line.get("session_id").is_some() && !own
            || line
                .get("command_uuid")
                .is_some_and(|s| s.as_str() != self.command.as_deref())
            || named
                && (!own
                    || id.is_none_or(|id| !self.finished.fresh(id))
                    || !(stopped || failed_result || success))
        {
            return;
        }
        if let Some(id) = id {
            self.finished.keep(id);
        }
        self.command = None;
        self.background_turn = false;
        (self.answered, self.stopping) = (false, false);
        out.events.extend(slow(line));
        self.meter
            .finish(self.model.as_deref(), &line["modelUsage"], out);
        let failed = self.failed.take();
        let bad = !stopped && (failed_result || failed.is_some());
        self.held = stopped || bad;
        self.may_suggest = std::mem::take(&mut self.awaiting_result) && !self.held && own;
        if stopped {
            return out.tell(Event::Ended(End::Stopped));
        }
        if !bad {
            out.confirmed_end = self.may_suggest && id.is_some() && success;
            out.tell(Event::Ended(End::Done));
            // A job in the background holds nobody up.
            return out.tell(Event::Rests);
        }
        let (kind, words) = failed.unwrap_or_default();
        let result = [
            text(line, "result"),
            line["errors"][0].as_str().unwrap_or(""),
            &words,
        ]
        .into_iter()
        .find(|t| !t.is_empty())
        .unwrap_or("")
        .to_owned();
        let problem = problem(&kind, words, result, self.limit);
        out.tell(Event::Ended(End::Broken(problem)));
    }

    fn stream(&mut self, event: &Value, out: &mut Heard) {
        let number = event["index"].as_u64().unwrap_or(0);
        match text(event, "type") {
            "message_delta" => self.answered = event["delta"]["stop_reason"] == "end_turn",
            "message_start" => {
                if std::mem::take(&mut self.answered) {
                    out.tell(Event::Answered);
                }
                out.tell(Event::Freed);
                self.message = text(&event["message"], "id").into();
                self.streamed.push(self.message.clone());
                if self.streamed.len() > 8 {
                    self.streamed.remove(0);
                }
                self.paragraphs.clear();
                let usage = &event["message"]["usage"];
                self.meter.observed(used(usage), out);
            }
            "content_block_start" => {
                let block = &event["content_block"];
                match text(block, "type") {
                    "text" => _ = self.paragraphs.insert(number, false),
                    "thinking" => _ = self.paragraphs.insert(number, true),
                    "tool_use" => self.step(block, out),
                    _ => {}
                }
            }
            "content_block_delta" => {
                let more = event["delta"]["text"]
                    .as_str()
                    .or(event["delta"]["thinking"].as_str())
                    .unwrap_or("");
                if let Some(&thought) = self.paragraphs.get(&number)
                    && !more.is_empty()
                {
                    out.tell(Event::Grew {
                        id: format!("{}:{number}", self.message),
                        thought,
                        more: more.into(),
                    });
                }
            }
            _ => {}
        }
    }

    fn step(&mut self, block: &Value, out: &mut Heard) {
        let id = text(block, "id").to_owned();
        let (act, edits) = tools::act(text(block, "name"), &block["input"]);
        self.acts.insert(id.clone(), act.clone());
        out.tell(Event::Step { id, act, edits });
    }

    fn assistant(&mut self, line: &Value, sub: Option<&str>, out: &mut Heard) {
        let (message, content) = (text(&line["message"], "id"), &line["message"]["content"]);
        if let (Some(kind), None) = (line["error"].as_str(), sub) {
            self.failed = Some((kind.into(), text(&content[0], "text").into()));
            return;
        }
        for (number, block) in list(content).enumerate() {
            let id = format!("{message}:{number}");
            match (text(block, "type"), sub) {
                ("tool_use", None) => self.step(block, out),
                ("tool_use", Some(parent)) => {
                    let id = text(block, "id").to_owned();
                    let act = tools::act(text(block, "name"), &block["input"]).0;
                    if matches!(act, Act::Agent { .. }) {
                        self.under.insert(id.clone(), parent.into());
                    }
                    out.tell(Event::Inner {
                        item: parent.into(),
                        inner: Inner {
                            id,
                            what: InnerWhat::Does(act),
                            state: StepState::Runs,
                        },
                    });
                }
                ("text", Some(parent)) => {
                    let what = InnerWhat::Says {
                        text: clip(text(block, "text").trim(), 400),
                    };
                    out.tell(Event::Inner {
                        item: parent.into(),
                        inner: Inner {
                            id,
                            what,
                            state: StepState::Done,
                        },
                    });
                }
                // Only what wasn't streamed: messages the program makes itself.
                ("text", None) if !self.streamed.iter().any(|m| m == message) => {
                    out.tell(Event::Said {
                        id,
                        thought: false,
                        text: text(block, "text").into(),
                    })
                }
                _ => {}
            }
        }
    }

    fn results(&mut self, line: &Value, sub: Option<&str>, out: &mut Heard) {
        let whole = &line["tool_use_result"];
        for block in list(&line["message"]["content"]).filter(|b| b["type"] == "tool_result") {
            let id = text(block, "tool_use_id").to_owned();
            let state = if block["is_error"] == true {
                StepState::Failed
            } else {
                StepState::Done
            };
            if let Some(parent) = sub {
                out.tell(Event::InnerEnded {
                    item: parent.into(),
                    id,
                    state,
                });
                continue;
            }
            let (mut words, mut edits, mut answers) = (
                tools::report(&tools::result(&block["content"])),
                None,
                vec![],
            );
            let mut pictures = pictures(&block["content"]);
            match self.acts.remove(&id) {
                Some(Act::Agent { .. }) if whole["content"].is_array() => {
                    words = tools::result(&whole["content"])
                }
                Some(Act::Edit { path } | Act::Write { path }) => {
                    edits = tools::patched(&path, whole)
                }
                Some(Act::Read { path }) if is_picture(&path) => pictures = vec![path],
                // Only tells the agent that it may begin.
                Some(Act::Plan { .. }) => words.clear(),
                Some(Act::Ask { .. }) => {
                    let said = |a: &Value| a.as_str().map_or_else(|| a.to_string(), Into::into);
                    answers = whole["answers"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .map(|(q, a)| (q.clone(), said(a)))
                        .collect();
                    if !answers.is_empty() {
                        words.clear();
                    }
                }
                _ => {}
            }
            out.tell(Event::StepEnded {
                id,
                state,
                out: words,
                edits,
                pictures,
                answers,
            });
        }
        if sub.is_some() {
            return;
        }
        if let (Some(id), Some(log)) = (
            whole["backgroundTaskId"].as_str(),
            whole["backgroundOutputPath"].as_str(),
        ) {
            out.tell(Event::JobLog {
                id: id.into(),
                log: log.into(),
            });
        }
        if tools::tasks_after(&mut self.tasks, whole) {
            out.tell(Event::Tasks(self.tasks.clone()));
        }
    }

    fn requested(&mut self, line: &Value, settings: &Settings, out: &mut Heard) {
        let (id, r) = (text(line, "request_id"), &line["request"]);
        match text(r, "subtype") {
            // Even without questions it asks about some removals. Full access is the person's answer to them.
            "can_use_tool" if self.free(r, settings) => {
                self.owed.insert(
                    id.into(),
                    response(id, json!({"behavior": "allow", "updatedInput": r["input"]})),
                );
            }
            "can_use_tool" => {
                self.asks.insert(id.into(), json!({"tool": r["tool_name"], "input": r["input"], "suggestions": r["permission_suggestions"]}));
                out.tell(Event::Asked(Ask {
                    id: id.into(),
                    from: r["agent_id"].as_str().map(Into::into),
                    what: question(r),
                }));
            }
            // It expects silence for this one.
            "request_user_dialog" => {}
            // It waits for the rest: say no rather than hang it.
            other => {
                out.tell(Event::Unknown(format!("request {other}")));
                let no = json!({"type": "control_response", "response": {"subtype": "error", "request_id": id, "error": "not supported by herdr-native"}});
                self.owed.insert(id.into(), no);
            }
        }
    }

    /// With full access nothing needs leave. Still asked is what only the
    /// person knows, a question or a plan to accept, and what they told Claude
    /// to ask about: a rule, a hook, messages to other machines.
    fn free(&self, request: &Value, settings: &Settings) -> bool {
        let full = settings
            .access
            .map_or(self.mode == mode(Access::Full), |a| a == Access::Full);
        full && request["requires_user_interaction"] != true
            && !matches!(
                text(request, "tool_name"),
                "AskUserQuestion" | "ExitPlanMode" | "SendMessage" | "SendFile"
            )
            && !matches!(text(request, "decision_reason_type"), "rule" | "hook")
    }

    fn replied(&mut self, response: &Value, settings: &Settings, out: &mut Heard) {
        let id = text(response, "request_id");
        if self.meter.replied(id, response, out) {
            return;
        }
        let Some(request) = self.waiting.remove(id) else {
            return;
        };
        let error = response["error"].as_str().map(str::to_owned);
        if error.is_none() {
            match request {
                Request::Hello => out.offers = Some(offers(&response["response"])),
                Request::Model(model) => self.runs.model = model,
                Request::Effort(effort) => self.runs.effort = effort,
                Request::Fast(on) => self.runs.speed = on.then(|| FAST.into()),
                Request::Access(access) => self.runs.access = access,
                Request::Other => {}
            }
        } else if !matches!(request, Request::Hello | Request::Other) {
            self.refused = Some(settings.clone());
        }
        out.tell(Event::Replied {
            id: id.into(),
            error,
        });
    }
}

/// How much of the context a request took.
fn used(usage: &Value) -> u64 {
    [
        "input_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ]
    .iter()
    .filter_map(|k| usage[k].as_u64())
    .sum()
}

/// `words`: what it said of the failed request; `result`: of the whole turn.
fn problem(kind: &str, words: String, result: String, until: Option<Time>) -> Problem {
    let (why, text) = match kind {
        "authentication_failed" | "oauth_org_not_allowed" => (Why::LoggedOut, words),
        "rate_limit" => (Why::Limit { until }, words),
        _ => (Why::Other, result),
    };
    Problem { why, text }
}

fn fast(settings: &Settings) -> bool {
    settings.speed.as_deref() == Some(FAST)
}

fn response(id: &str, response: Value) -> Value {
    json!({"type": "control_response", "response": {"subtype": "success", "request_id": id, "response": response}})
}

/// The person's answer in the words of the protocol.
fn reply(asked: &Value, answer: &Answer, settings: &Settings) -> Value {
    let input = &asked["input"];
    match answer {
        Answer::Chosen(chosen) => {
            // The answers go by the text of the question.
            let answers: serde_json::Map<String, Value> = list(&input["questions"])
                .enumerate()
                .filter_map(|(n, q)| {
                    Some((
                        text(q, "question").to_owned(),
                        chosen.get(&n.to_string())?.join(", ").into(),
                    ))
                })
                .collect();
            json!({"behavior": "allow", "updatedInput": {"questions": input["questions"], "answers": answers}})
        }
        // An accepted plan is for doing: it goes on in the access that was there before it.
        Answer::Allow | Answer::Always if asked["tool"] == "ExitPlanMode" => {
            let to = Some(settings.allows())
                .filter(|a| *a != Access::Plan)
                .unwrap_or(Access::Ask);
            json!({"behavior": "allow", "updatedInput": input, "updatedPermissions": [{"type": "setMode", "mode": mode(to), "destination": "session"}]})
        }
        Answer::Allow => json!({"behavior": "allow", "updatedInput": input}),
        Answer::Always => {
            json!({"behavior": "allow", "updatedInput": input, "updatedPermissions": asked["suggestions"]})
        }
        Answer::Deny(why) => {
            json!({"behavior": "deny", "message": if why.trim().is_empty() { "The user declined the action" } else { why }})
        }
    }
}

/// Leave to use a tool, a plan to accept, or the agent's own questions.
fn question(request: &Value) -> AskWhat {
    let input = &request["input"];
    match text(request, "tool_name") {
        "AskUserQuestion" => {
            let choice = |o: &Value| Choice {
                label: text(o, "label").into(),
                about: text(o, "description").into(),
            };
            let question = |(n, q): (usize, &Value)| Question {
                id: n.to_string(),
                header: text(q, "header").into(),
                text: text(q, "question").into(),
                many: q["multiSelect"] == true,
                attachments: q["isSecret"] != true && q["allowCustom"] != false,
                options: list(&q["options"]).map(choice).collect(),
            };
            AskWhat::Questions {
                questions: list(&input["questions"])
                    .enumerate()
                    .map(question)
                    .collect(),
            }
        }
        "ExitPlanMode" => AskWhat::Plan {
            text: text(input, "plan").into(),
        },
        name => {
            let (act, edits) = tools::act(name, input);
            let always: Vec<Grant> = list(&request["permission_suggestions"])
                .flat_map(grants)
                .collect();
            AskWhat::Leave {
                act,
                edits,
                why: text(request, "decision_reason").into(),
                always: (!always.is_empty()).then_some(always),
                only_no: false,
                choices: vec![],
                rights: vec![],
            }
        }
    }
}

/// What “always” will allow, and for how long.
fn grants(suggestion: &Value) -> Vec<Grant> {
    let span = match text(suggestion, "destination") {
        "userSettings" => Span::Everywhere,
        "projectSettings" => Span::ProjectForAll,
        "localSettings" => Span::Project,
        _ => Span::Session,
    };
    let what: Vec<Granted> = match text(suggestion, "type") {
        "addRules" | "replaceRules" => list(&suggestion["rules"])
            .map(|r| match (text(r, "toolName"), r["ruleContent"].as_str()) {
                (tool, Some(rule)) => Granted::Rule(format!("{tool}({rule})")),
                (tool, None) => Granted::Tool(tool.into()),
            })
            .collect(),
        "addDirectories" => strings(&suggestion["directories"])
            .into_iter()
            .map(Granted::Folder)
            .collect(),
        "setMode" => access(text(suggestion, "mode"))
            .map(Granted::Access)
            .into_iter()
            .collect(),
        _ => vec![],
    };
    what.into_iter().map(|what| Grant { what, span }).collect()
}

/// Why the answers come at the usual speed though fast mode is chosen.
fn slow(line: &Value) -> Option<Event> {
    let why = match (
        text(line, "fast_mode_state"),
        line["fast_mode_disabled_reason"].as_str(),
    ) {
        ("cooldown", _) => FastOff::Cooldown,
        // Nobody has asked for it.
        ("off", Some("sdk_opt_in_required") | None) => return None,
        ("off", Some("extra_usage_disabled")) => FastOff::NoCredits,
        ("off", Some(why)) => FastOff::Other(why.into()),
        _ => return None,
    };
    Some(Event::NoteOnce(Note::FastOff { why }))
}

fn offers(told: &Value) -> Offers {
    let model = |m: &Value| {
        let id = text(m, "value");
        // The program still names Opus 4.8, and the API refuses its fast mode since 30.11.2026.
        let fast = m["supportsFastMode"] == true && !id.contains("opus-4-8");
        Model {
            id: id.into(),
            name: text(m, "displayName").into(),
            about: text(m, "description").into(),
            efforts: strings(&m["supportedEffortLevels"]),
            speeds: fast
                .then(|| (FAST.into(), "Fast".into()))
                .into_iter()
                .collect(),
        }
    };
    let gone = |c: &&Value| {
        text(c, "name").starts_with("__") || text(c, "description").starts_with("(removed)")
    };
    let command = |c: &Value| Command {
        name: text(c, "name").into(),
        about: text(c, "description").into(),
        first: c["builtin"] == true,
    };
    Offers {
        current: None,
        initial: None,
        models: list(&told["models"]).map(model).collect(),
        commands: Some(
            list(&told["commands"])
                .filter(|c| !gone(c))
                .map(command)
                .collect(),
        ),
    }
}

/// Pictures inside a result, as `data:` addresses: the engine makes files of them.
pub(crate) fn pictures(content: &Value) -> Vec<String> {
    let picture = |b: &Value| {
        let source = &b["source"];
        let data = source["data"].as_str().or(b["data"].as_str())?;
        let media = source["media_type"]
            .as_str()
            .or(b["mimeType"].as_str())
            .unwrap_or("image/png");
        Some(format!("data:{media};base64,{data}"))
    };
    list(content)
        .filter(|b| b["type"] == "image")
        .take(8)
        .filter_map(picture)
        .collect()
}

#[cfg(test)]
mod tests;
