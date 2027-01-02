//! ACP on the same recorded pipe as the other bridges. Only a recorded write
//! advances a request. Replaying a host log never sends a prompt twice.
mod calls;
mod goals;
mod history;
mod known;
pub use history::{Transcript, past_page};
mod offer;
mod permissions;
mod questions;
mod steering;
mod targets;
mod updates;
use crate::{Begin, Bridge, Heard, Program, Want, attach, list, text};
pub(crate) use known::ALL;
pub use known::{Adapter, ROWS, Row, older};
use offer::{Offer, Set};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use talk::{
    Access, Answer, Can, Command, End, Event, Message, Model, Offers, Problem, Settings, Time, Why,
};

#[derive(Serialize, Deserialize)]
pub struct Acp {
    agent: Adapter,
    folder: String,
    start: Begin,
    born: Option<Access>,
    hello: bool,
    open: Option<String>,
    capabilities: Value,
    #[serde(default)]
    steering: steering::Steering,
    session: Option<String>,
    #[serde(default)]
    guides: Option<String>,
    #[serde(default)]
    briefed: Option<String>,
    pending: Option<String>,
    active: Option<String>,
    /// Late output can extend this turn without restoring its permissions.
    #[serde(default)]
    finished: Option<String>,
    access: Option<Access>,
    attempts: usize,
    cancelled: bool,
    failed: bool,
    restart: bool,
    offered: Offer,
    #[serde(default)]
    initial: Option<Settings>,
    #[serde(default)]
    changed: Settings,
    commands: Option<Vec<Command>>,
    replies: VecDeque<Value>,
    permissions: BTreeMap<String, Value>,
    paragraph: usize,
    thought: Option<bool>,
    #[serde(default)]
    message_id: String,
    #[serde(default)]
    native_tasks: bool,
    tools: BTreeMap<String, Value>,
}

fn request(id: &str, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}
fn problem(words: &str) -> Problem {
    Problem {
        why: Why::Other,
        text: words.into(),
    }
}

fn failure(error: &Value) -> Problem {
    fn words(s: &str) -> &str {
        let s = s.trim();
        s.strip_prefix("Internal error:").unwrap_or(s).trim()
    }
    let details = &error["data"];
    let message = words(error["message"].as_str().unwrap_or(""));
    let extra = [
        &details["message"],
        &details["details"],
        &details["error"],
        details,
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .map(words)
    .find(|s| !s.is_empty() && !message.contains(s));
    let kind = [
        &details["code"],
        &details["errorName"],
        &details["errorKind"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .collect::<Vec<_>>()
    .join(" ");
    let all = format!("{message} {} {kind}", extra.unwrap_or(""))
        .to_ascii_lowercase()
        .replace(['_', '-'], " ");
    let has = |phrases: &[&str]| phrases.iter().any(|s| all.contains(s));
    let codes = [error["code"].as_i64(), details["status"].as_i64()];
    if codes.contains(&Some(429))
        || has(&[
            "rate limit",
            "quota",
            "usage limit",
            "too many requests",
            "insufficient balance",
        ])
    {
        let until = [&details["resetsAt"], &details["resetAt"]]
            .into_iter()
            .find_map(|value| {
                if let Some(n) = value.as_u64() {
                    return if n < 100_000_000_000 {
                        n.checked_mul(1000)
                    } else {
                        Some(n)
                    };
                }
                let at = value.as_str()?.parse::<jiff::Timestamp>().ok()?;
                u64::try_from(at.as_millisecond()).ok()
            });
        return Problem {
            why: Why::Limit { until },
            text: String::new(),
        };
    }
    if codes.contains(&Some(-32000))
        || codes.contains(&Some(401))
        || has(&[
            "authentication required",
            "unauthorized",
            "not logged in",
            "invalid api key",
            "incorrect api key",
            "api key is missing",
            "no api key",
            "login required",
        ])
    {
        return Problem {
            why: Why::LoggedOut,
            text: String::new(),
        };
    }
    match extra {
        None => problem(message),
        Some(more) if more.contains(message) => problem(more),
        Some(more) if message.ends_with(['.', ':', '?', '!']) => {
            problem(&format!("{message} {more}"))
        }
        Some(more) => problem(&format!("{message}. {more}")),
    }
}

/// Only an explicit failure of the resume method may start a replacement.
/// Never replay a prompt after an ambiguous transport or login failure.
fn unavailable(error: &Value, fault: &Problem) -> bool {
    if fault.why != Why::Other {
        return false;
    }
    let kind = &error["data"];
    let reason = format!(
        "{} {} {} {}",
        fault.text,
        text(kind, "code"),
        text(kind, "errorName"),
        text(kind, "errorKind")
    )
    .to_ascii_lowercase()
    .replace(['_', '-'], " ");
    if [
        "permission",
        "denied",
        "forbidden",
        "auth",
        "login",
        "timed out",
        "timeout",
        "busy",
        "locked",
    ]
    .iter()
    .any(|s| reason.contains(s))
        || kind["status"] == 403
        || error["code"] == 403
    {
        return false;
    }
    error["code"] == -32601
        || [
            "session not found",
            "sessionnotfound",
            "unknown session",
            "no such session",
            "session does not exist",
            "session expired",
            "session is missing",
            "session no longer exists",
            "session has expired",
            "cannot resume sessions",
            "resume not supported",
            "load not supported",
            "fork not supported",
            "fork is not supported",
            "fork unsupported",
        ]
        .iter()
        .any(|s| reason.contains(s))
}

impl Acp {
    pub fn begin(
        agent: Adapter,
        start: &Begin,
        settings: &Settings,
        folder: &str,
    ) -> (Program, Box<dyn Bridge>) {
        let row = agent.profile();
        let mut env: Vec<(String, String)> = row
            .env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        if let Some(way) = row.access(settings.access) {
            if let Some((key, value)) = way.env {
                env.push((key.into(), value.into()));
            }
            if way.rules {
                env.push(("HERDR_ACP_RULES".into(), row.id.into()));
            }
        }
        let program = Program {
            name: row.bin.into(),
            args: row.args.iter().map(|s| s.to_string()).collect(),
            env,
        };
        (
            program,
            Box::new(Self::fresh(agent, start, settings, folder)),
        )
    }
    fn fresh(agent: Adapter, start: &Begin, settings: &Settings, folder: &str) -> Self {
        Self {
            agent,
            folder: folder.into(),
            start: start.clone(),
            born: settings.access,
            hello: false,
            open: None,
            capabilities: Value::Null,
            steering: steering::Steering::default(),
            session: None,
            guides: None,
            briefed: None,
            pending: None,
            active: None,
            finished: None,
            access: None,
            attempts: 0,
            cancelled: false,
            failed: false,
            restart: false,
            offered: Offer::default(),
            initial: None,
            changed: Settings::default(),
            commands: None,
            replies: VecDeque::new(),
            permissions: BTreeMap::new(),
            paragraph: 0,
            thought: None,
            message_id: String::new(),
            native_tasks: false,
            tools: BTreeMap::new(),
        }
    }
    fn cancel(&self) -> Value {
        json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":self.session}})
    }
    fn refuse(&mut self, reason: &str, out: &mut Heard) {
        self.failed = true;
        out.tell(Event::Refused(problem(reason)));
    }
    fn offers(&self, out: &mut Heard) {
        let current = self.offered.now("model");
        if let Some(model) = &current {
            out.tell(Event::Model(model.clone()));
        }
        let efforts = self
            .offered
            .choices("effort")
            .iter()
            .filter_map(|v| v["id"].as_str().map(String::from))
            .collect::<Vec<_>>();
        let models = self
            .offered
            .choices("model")
            .iter()
            .filter_map(|v| {
                Some(Model {
                    id: v["id"].as_str()?.into(),
                    name: text(v, "name").into(),
                    about: text(v, "about").into(),
                    efforts: if v["id"].as_str() == current.as_deref() {
                        efforts.clone()
                    } else {
                        vec![]
                    },
                    speeds: vec![],
                })
            })
            .collect();
        out.offers = Some(Offers {
            current,
            initial: if matches!(self.start, Begin::New(_)) {
                self.initial.clone()
            } else {
                None
            },
            models,
            commands: self.commands.clone(),
        });
    }
    /// The same mode can mean Ask or Edits. Keep the person's choice if it
    /// still describes the mode and its accompanying option.
    fn reported_access(&self, keep: Option<Access>) -> Option<Access> {
        let row = self.agent.profile();
        if row.modes.iter().any(|w| w.rules) {
            return None;
        }
        let mode = self.offered.now("mode").filter(|mode| !mode.is_empty())?;
        keep.into_iter().chain(row.allowed()).find(|a| {
            row.access(Some(*a)).is_some_and(|w| {
                w.mode == mode
                    && w.set
                        .is_none_or(|(key, value)| self.offered.now(key).as_deref() == Some(value))
            })
        })
    }

    fn initial_access(&self) -> Option<Access> {
        let row = self.agent.profile();
        let base = row.allowed().first().copied()?;
        if row.modes.iter().all(|w| w.env.is_some()) {
            return Some(base);
        }
        // A server can start in a permissive mode. Clearing our choice must
        // not give it more authority than it would have at a fresh start.
        self.reported_access(None).map(|a| a.min(base))
    }

    fn effective_access(&self, choice: Option<Access>) -> Option<Access> {
        choice.or_else(|| {
            // Older snapshots can contain an elevated mode or a mode whose
            // real permissions were defined by launch rules.
            self.initial.as_ref()?.access.filter(|a| {
                *a == Access::Plan && !self.agent.profile().modes.iter().any(|w| w.rules)
            })
        })
    }

    fn configure(&self, settings: &Settings) -> Result<Option<Value>, String> {
        let row = self.agent.profile();
        let way = row
            .access(self.effective_access(settings.access))
            .ok_or_else(|| format!("{} does not support this access", row.name))?;
        let mut choices = vec![];
        if !way.mode.is_empty() {
            choices.push(("mode", way.mode));
        }
        choices.extend(way.set);
        let initial = self.initial.as_ref();
        let model = settings.model.as_ref().or_else(|| {
            initial?
                .model
                .as_ref()
                .filter(|_| self.changed.model.is_some())
        });
        if let Some(id) = model {
            choices.push(("model", id))
        }
        let effort = settings.effort.as_ref().or_else(|| {
            initial?.effort.as_ref().filter(|_| {
                self.changed.effort.is_some() && model == initial.and_then(|s| s.model.as_ref())
            })
        });
        if let Some(level) = effort {
            choices.push(("effort", level))
        }
        for (name, value) in choices {
            let set = self.offered.set(name, value);
            let session = &self.session;
            let (method, params) = match set {
                Some(Set::Already) => continue,
                Some(Set::Mode(mode)) => (
                    "session/set_mode",
                    json!({"sessionId":session,"modeId":mode}),
                ),
                Some(Set::Model(id)) => (
                    "session/set_model",
                    json!({"sessionId":session,"modelId":id}),
                ),
                Some(Set::Option(key, mut opt)) => {
                    opt["configId"] = key.into();
                    opt["sessionId"] = json!(session);
                    ("session/set_config_option", opt)
                }
                None if name == "effort" => continue,
                None if name == "model" => {
                    return Err(format!(
                        "{} doesn't know the model {value}. Choose another one.",
                        row.name
                    ));
                }
                None if name == "mode" && (way.rules || way.id == "full") => continue,
                None => return Err(format!("{} has no {name} {value}", row.name)),
            };
            return Ok(Some(request("configure", method, params)));
        }
        Ok(None)
    }
    fn reply(&mut self, line: &Value, settings: &Settings, out: &mut Heard) {
        let id = text(line, "id");
        if self.steering.matches(id) {
            self.received(line, out);
            return;
        }
        if self.pending.as_deref() != Some(id) {
            return;
        }
        self.pending = None;
        let result = &line["result"];
        let error = line.get("error").filter(|e| !e.is_null()).map(failure);
        if self.active.is_some() {
            let end = if self.cancelled || result["stopReason"] == "cancelled" {
                End::Stopped
            } else if let Some(problem) = error {
                End::Broken(problem)
            } else if result["stopReason"] == "refusal" {
                End::Broken(problem("The model refused to answer"))
            } else if result["stopReason"] == "max_tokens" {
                out.tell(Event::Note(talk::Note::AnswerLimit));
                End::Done
            } else if result["stopReason"] == "max_turn_requests" {
                out.tell(Event::Note(talk::Note::StepLimit));
                End::Done
            } else if result["stopReason"] == "end_turn" {
                End::Done
            } else {
                End::Broken(problem("The agent did not confirm the end of the turn"))
            };
            self.withdraw();
            out.confirmed_end = matches!(end, End::Done) && result["stopReason"] == "end_turn";
            self.finished = self.active.take().filter(|_| matches!(end, End::Done));
            self.cancelled = false;
            self.thought = None;
            if self.finished.is_none() {
                self.tools.clear();
            }
            for key in std::mem::take(&mut self.permissions).into_keys() {
                out.tell(Event::Unasked { id: key });
            }
            if self.finished.is_none() {
                self.steering.return_unread(out);
            }
            out.tell(Event::Ended(end));
            if self.finished.is_some() && self.steering.free() {
                out.tell(Event::Rests);
            }
            return;
        }
        if let Some(fault) = error {
            if id == "open"
                && matches!(
                    self.open.as_deref(),
                    Some("session/load" | "session/resume" | "session/fork")
                )
                && unavailable(&line["error"], &fault)
            {
                self.open = Some("session/new".into());
                return;
            }
            self.failed = true;
            out.tell(Event::Refused(fault));
            return;
        }
        match id {
            "hello" => {
                if result["protocolVersion"] != 1 {
                    return self.refuse("Unsupported ACP protocol", out);
                }
                let row = self.agent.profile();
                let version = text(&result["agentInfo"], "version");
                if older(version, row.from) {
                    let mut reason = format!(
                        "{} {version} is too old, at least {} is needed.",
                        row.name, row.from
                    );
                    if let Some(command) = row.installer() {
                        reason.push_str(" To update: ");
                        reason.push_str(command);
                    }
                    return self.refuse(&reason, out);
                }
                self.capabilities = result["agentCapabilities"].clone();
                self.steering.learn(result);
                let sessions = &self.capabilities["sessionCapabilities"];
                self.open = Some(
                    match &self.start {
                        Begin::New(_) => "session/new",
                        Begin::Resume { at: None, .. } if sessions["resume"].is_object() => {
                            "session/resume"
                        }
                        Begin::Resume { at: None, .. }
                            if self.capabilities["loadSession"] == true =>
                        {
                            "session/load"
                        }
                        Begin::Copy { at: None, .. } if sessions["fork"].is_object() => {
                            "session/fork"
                        }
                        _ => "session/new",
                    }
                    .into(),
                );
            }
            "open" => {
                let fresh = self.open.as_deref() == Some("session/new");
                let session = result["sessionId"].as_str().or(match &self.start {
                    Begin::Resume { session, .. } if !fresh => Some(session.as_str()),
                    _ => None,
                });
                if let Begin::Copy { from, at, .. } = &self.start {
                    // A fork can race a new turn in its source. Use the
                    // local snapshot when the boundary is no longer exact.
                    if !fresh
                        && (at.is_some()
                            || session.is_none_or(|s| s.trim().is_empty() || s == from))
                    {
                        self.open = Some("session/new".into());
                        return;
                    }
                    if session == Some(from.as_str()) {
                        return self.refuse("The agent reused the original session id", out);
                    }
                }
                let Some(session) = session.filter(|s| !s.trim().is_empty()) else {
                    return self.refuse("No ACP session id", out);
                };
                if fresh {
                    self.briefed = None
                }
                out.retell = fresh && !matches!(self.start, Begin::New(_));
                self.session = Some(session.into());
                out.tell(Event::Session(session.into()));
                self.offered = Offer::of(result);
                let access = self.initial_access();
                self.initial = Some(Settings {
                    model: self.offered.now("model"),
                    effort: self.offered.now("effort"),
                    access,
                    ..Default::default()
                });
                self.offers(out);
            }
            "configure" => {
                self.attempts += 1;
                if self.attempts > 8 {
                    return self.refuse("Agent did not accept the requested settings", out);
                }
                self.offered.renew(&result["configOptions"]);
                self.offers(out);
            }
            _ => return,
        }
        if self.session.is_some()
            && let Err(error) = self.configure(settings)
        {
            self.refuse(&error, out)
        }
    }
}

impl Bridge for Acp {
    fn source_advanced(&mut self, turn: &str) {
        if self.session.is_none()
            && let Begin::Copy { at, .. } = &mut self.start
        {
            *at = Some(turn.into());
        }
    }

    fn pending_setup(&self) -> Option<crate::Setup> {
        match self.pending.as_deref() {
            Some("hello") => Some(crate::Setup::Greeting),
            Some("open" | "configure") => Some(crate::Setup::Session),
            _ => None,
        }
    }

    fn guides(&mut self, root: &str, previous: Option<&str>) {
        self.guides = Some(root.to_owned());
        self.briefed = previous.map(str::to_owned);
    }
    fn heard(&mut self, line: &Value, settings: &Settings, at: Time, out: &mut Heard) {
        self.heard_in(line, settings, at, out, &|_| false)
    }
    fn heard_in(
        &mut self,
        line: &Value,
        settings: &Settings,
        at: Time,
        out: &mut Heard,
        safe: &dyn Fn(&std::path::Path) -> bool,
    ) {
        if self.failed {
            return;
        }
        let method = text(line, "method");
        let p = &line["params"];
        match method {
            "" => self.reply(line, settings, out),
            "session/update" => self.live_update(p, at, settings, out),
            "qwen/notify/session/retry-status" => {
                if self.current(p) {
                    updates::retry_status(p, out);
                }
            }
            _ if line.get("id").is_none() => out.tell(Event::Unknown(method.into())),
            _ if self.permissions.contains_key(&line["id"].to_string())
                || self.replies.iter().any(|r| r["id"] == line["id"]) => {}
            _ if self.interaction(line, out) => {}
            "session/request_permission" => self.permission(line, out, safe),
            _ => {
                out.tell(Event::Unknown(format!("request {method}")));
                self.replies.push_back(json!({"jsonrpc":"2.0","id":line["id"],"error":{"code":-32601,"message":"Unsupported method"}}));
            }
        }
        let row = self.agent.profile();
        if row.access(self.born).map(|w| (w.rules, w.env))
            != row.access(settings.access).map(|w| (w.rules, w.env))
        {
            self.restart = true;
        }
    }
    fn wrote(&mut self, line: &Value, at: Time, out: &mut Heard) {
        let p = &line["params"];
        match text(line, "method") {
            "" => {
                if self.replies.front() == Some(line) {
                    self.replies.pop_front();
                }
                let id = line["id"].to_string();
                if self.permissions.remove(&id).is_some() {
                    out.tell(Event::Unasked { id });
                }
                return;
            }
            "initialize" => self.hello = true,
            "session/cancel" => {
                self.cancelled = true;
                self.withdraw();
                return;
            }
            "_session/steering" => return self.steered(line, at, out),
            "session/prompt" => {
                let id = text(line, "id").trim_start_matches("prompt:").to_string();
                let brief = p["_meta"]["herdr.dev/guides"] == true;
                if brief {
                    self.briefed = self.session.clone();
                    out.briefed = self.session.clone();
                }
                let visible = p["prompt"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .rev()
                    .skip(usize::from(brief))
                    .find_map(|b| b["text"].as_str())
                    .unwrap_or_default();
                let (words, files) = attach::split(visible);
                // Record the permission policy with the prompt. A later change
                // in the composer must never grant a running tool more access.
                self.access = serde_json::from_value(p["_meta"]["herdr.dev/access"].clone())
                    .unwrap_or(Some(Access::Ask));
                self.attempts = 0;
                self.finished = None;
                self.tools.clear();
                self.active = Some(id.clone());
                self.paragraph = 0;
                self.thought = None;
                self.message_id.clear();
                self.native_tasks = false;
                out.tell(Event::Sent(Message {
                    id: id.clone(),
                    text: words,
                    files,
                    now: false,
                }));
                // An ACP cut uses the local journal boundary.
                out.tell(Event::Taken {
                    turn: Some(id.clone()),
                    id,
                });
                out.tell(Event::Began);
            }
            "session/set_mode" => self.offered.moded(text(p, "modeId")),
            "session/set_model" => self.offered.chosen(&Set::Model(text(p, "modelId").into())),
            "session/set_config_option" => self
                .offered
                .chosen(&Set::Option(text(p, "configId").into(), p.clone())),
            _ => {}
        }
        if text(line, "id") == "configure" {
            self.changed.model = self.offered.now("model");
            self.changed.effort = self.offered.now("effort");
        }
        self.pending = Some(text(line, "id").into());
    }
    fn next(&self, want: &Want) -> Vec<Value> {
        if self.failed {
            return vec![];
        }
        if want.stop && !self.cancelled && self.active.is_some() {
            return vec![self.cancel()];
        }
        if let Some(reply) = self.replies.front() {
            return vec![reply.clone()];
        }
        if !self.cancelled {
            for (id, answer) in want.answers {
                if let Some(line) = self.permissions.get(id) {
                    return vec![Self::decide(line, answer)];
                }
            }
        }
        if !self.steering.free() {
            return vec![];
        }
        if self.active.is_some() {
            return self.steer(want).into_iter().collect();
        }
        if self.pending.is_some() {
            return vec![];
        }
        if !self.hello {
            return vec![request(
                "hello",
                "initialize",
                json!({"protocolVersion":1,"clientCapabilities":{"session":{"configOptions":{"boolean":{}}}},"clientInfo":{"name":"herdr-native","version":env!("CARGO_PKG_VERSION")}}),
            )];
        }
        if want.draft {
            return vec![];
        }
        let Some(method) = &self.open else {
            return vec![];
        };
        if self.session.is_none() {
            let mut params = json!({"cwd":self.folder,"mcpServers":[]});
            match &self.start {
                _ if method == "session/new" => {}
                Begin::New(_) => {}
                Begin::Resume { session, .. } => params["sessionId"] = json!(session),
                Begin::Copy { from, .. } => params["sessionId"] = json!(from),
            }
            return vec![request("open", method, params)];
        }
        if want.offers_only {
            return self
                .configure(&want.settings)
                .ok()
                .flatten()
                .into_iter()
                .collect();
        }
        if want.mid || want.stop {
            return vec![];
        }
        let Some(message) = want.message else {
            return vec![];
        };
        if self.needs_restart(&want.settings) {
            return vec![];
        }
        if let Ok(Some(set)) = self.configure(&want.settings) {
            return vec![set];
        }
        let mut words = attach::join(&message.text, &message.files);
        if words == talk::COMPACT {
            words = self.agent.profile().compact.into();
        }
        let mut blocks = self.blocks(want, words, want.before);
        let mut meta = json!({"herdr.dev/access":want.settings.access});
        if let Some(root) = &self.guides
            && self.briefed != self.session
            && !message.text.trim_start().starts_with('/')
            && message.text != talk::COMPACT
        {
            let note = format!(
                "\n<about-this-chat>\nThe user reads this conversation in Herdr. Read the relevant guide before using these features.\nFor interactive charts, diagrams, tables or choices read {root}/visual/SKILL.md.\nFor work with other threads or projects using kit read {root}/threads/SKILL.md.\nTo show a file or folder in the app read {root}/show/SKILL.md.\n</about-this-chat>"
            );
            meta["herdr.dev/guides"] = true.into();
            blocks.push(json!({"type":"text","text":note}));
        }
        vec![request(
            &format!("prompt:{}", message.id),
            "session/prompt",
            json!({"sessionId":self.session,"prompt":blocks,"_meta":meta}),
        )]
    }
    fn repeat_cancel(&self) -> Option<Value> {
        (self.active.is_some() && self.cancelled).then(|| self.cancel())
    }
    fn needs_restart(&self, settings: &Settings) -> bool {
        let row = self.agent.profile();
        let launch = |mode| row.access(mode).map(|w| (w.rules, w.env));
        launch(self.born) != launch(settings.access)
            || self.session.is_some() && self.configure(settings).is_err()
    }
    fn stuck(&self) -> bool {
        self.failed || self.restart
    }
    fn receipt_due(&self) -> Option<Time> {
        self.steering.due()
    }

    fn expire_replies(&mut self, _: Time, out: &mut Heard) {
        self.unconfirmed(out);
    }

    fn can(&self) -> Can {
        Can {
            steer: self.steering.supported,
            mark: '/',
            pictures: true,
            go_back: true,
            compact: !self.agent.profile().compact.is_empty(),
            ..Can::default()
        }
    }
    fn has_offered(&self) -> bool {
        self.session.is_some() && self.pending.is_none() || self.failed
    }
    fn save(&self) -> Value {
        serde_json::to_value(self).expect("ACP state")
    }
}

#[cfg(test)]
mod tests;
