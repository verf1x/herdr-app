//! Codex over `codex app-server`, one connection for each conversation. What is
//! known of the protocol comes from herdr-kit, where it was in daily use, and
//! from the types the program writes itself: `codex app-server generate-ts`.

mod goals;
mod items;
mod past;

pub use items::born as child_in;
pub(crate) use past::{listed, read};

use crate::*;
use serde_json::{Map, json};
use std::collections::{BTreeMap, BTreeSet};
use talk::*;

/// Words of a sub-agent's report that are kept.
const REPORT: usize = 12_000;
/// What a turn may be begun with, and what Codex calls the same when it opens a conversation.
const CHOICES: [(&str, &str); 5] = [
    ("model", "model"),
    ("effort", "reasoningEffort"),
    ("serviceTier", "serviceTier"),
    ("approvalPolicy", "approvalPolicy"),
    ("sandboxPolicy", "sandbox"),
];

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Codex {
    folder: String,
    stage: Stage,
    open: Open,
    /// It heard that we are ready and was asked what it offers.
    introduced: bool,
    guides: Option<String>,
    /// It could not begin: tried again only when the person sends.
    failed: bool,
    thread: Option<String>,
    /// How many calls were made, and those without an answer.
    calls: u64,
    waiting: BTreeMap<String, Call>,
    /// Deadlines for calls outside setup, measured from the recorded write.
    deadlines: BTreeMap<String, Time>,
    /// The requests of Codex the person has to answer.
    asks: BTreeMap<String, Value>,
    /// Answers that need nobody, until they are written.
    owed: BTreeMap<String, Value>,

    /// What the conversation began with, and what of it was changed since.
    usual: Value,
    told: BTreeSet<String>,
    goals: goals::Goals,

    /// The turn that goes on.
    turn: Option<String>,
    finished: crate::RecentEnds,
    /// The RPC can name a turn before it actually starts. A stop still
    /// waits for turn/started, but a different notification cannot win.
    announced: Option<String>,
    /// A steer may reach stdin after the last answer. Only a normal
    /// completion allows a rejected steer to become the next prompt.
    rested: bool,
    /// One was asked for and has not begun.
    starting: bool,
    /// The provider owns the review input. It cannot accept a steer.
    reviewing: bool,
    /// Its message was seen before the turn ID arrived.
    unnamed: Option<String>,
    stopping: bool,
    held: bool,
    /// When a used-up limit comes back.
    limit: Option<Time>,
    commands: BTreeMap<String, Running>,
    /// Some commands may have ended with their turn: Codex is asked which.
    check: bool,
    /// Changes of files that go on: a request for leave only names them.
    changes: BTreeMap<String, (Act, Vec<Edit>)>,
    /// Sub-agents by their threads.
    kids: BTreeMap<String, Kid>,
    offers: Offers,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
enum Stage {
    #[default]
    New,
    Greeting,
    /// It answered and may hear the rest.
    Greeted,
    Opening,
    Open,
}

/// How its conversation is opened.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
enum Open {
    #[default]
    Start,
    Resume {
        thread: String,
        at: Option<String>,
    },
    Cut {
        thread: String,
        at: String,
    },
    Fork {
        from: String,
        at: Option<String>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
enum Call {
    Hello,
    Open,
    Models,
    Commands,
    Goal {
        clear: bool,
        starts: bool,
    },
    /// With the id of the message.
    Turn(String),
    Steer(String),
    Compact(String),
    Terminals,
    /// Older running conversations did not save which item was stopped.
    Terminate,
    StopCommand(String),
    Other,
}

/// A command that runs.
#[derive(Debug, Serialize, Deserialize)]
struct Running {
    /// Codex's name of the process: without one it can't outlive the turn.
    process: Option<String>,
    title: String,
    since: Time,
    back: bool,
    /// It was told to stop.
    ending: bool,
    /// Acknowledged stops sometimes get neither a final item nor a new list.
    #[serde(default)]
    stop_by: Option<Time>,
    /// Its end is told already.
    over: bool,
}

/// The work of a sub-agent shows in the row of the call that began it.
#[derive(Debug, Serialize, Deserialize)]
struct Kid {
    item: String,
    title: String,
    /// The one the conversation itself began, for a sub-agent of a sub-agent.
    under: Option<String>,
    turn: Option<String>,
    back: bool,
    /// It was told to stop.
    ending: bool,
    said: String,
}

/// What the person chose in `config.toml`, in the terminal too.
pub(crate) fn usual() -> Settings {
    let file = crate::plan::codex_folder().map(|f| f.join("config.toml"));
    let words = file.and_then(|f| std::fs::read_to_string(f).ok());
    chosen_in(&words.unwrap_or_default())
}

/// Display defaults only. Never send a guessed permission policy to Codex.
fn chosen_in(config: &str) -> Settings {
    let Ok(top) = config.parse::<toml::Table>() else {
        return Settings::default();
    };
    let word = |key: &str| top.get(key)?.as_str().filter(|s| !s.is_empty());
    let access = match (word("approval_policy"), word("sandbox_mode")) {
        (Some("never"), Some("danger-full-access")) => Some(Access::Full),
        (Some("untrusted"), _) => Some(Access::Ask),
        (_, Some("read-only")) => Some(Access::Plan),
        (_, Some("workspace-write")) => Some(Access::Edits),
        _ => None,
    };
    Settings {
        model: word("model").map(str::to_owned),
        effort: word("model_reasoning_effort").map(str::to_owned),
        speed: word("service_tier").map(|tier| match tier {
            "fast" => "priority".to_owned(),
            tier => tier.to_owned(),
        }),
        access,
        usual: None,
    }
}

impl Codex {
    pub fn new(begin: &Begin, folder: &str) -> Self {
        let open = match begin.clone() {
            // Codex names its conversations itself.
            Begin::New(_) => Open::Start,
            Begin::Resume { session, at } => Open::Resume {
                thread: session,
                at,
            },
            Begin::Copy { from, at, .. } => Open::Fork { from, at },
        };
        Self {
            folder: folder.into(),
            open,
            ..Self::default()
        }
    }

    pub fn load(state: Value) -> serde_json::Result<Self> {
        serde_json::from_value(state)
    }

    pub fn program() -> Program {
        Program {
            name: "codex".into(),
            args: vec!["app-server".into()],
            env: vec![],
        }
    }

    fn opening(&self) -> (&'static str, Value) {
        let config = json!({"tools.update_plan.enabled": true});
        let cwd = &self.folder;
        match &self.open {
            Open::Start => ("thread/start", json!({"cwd": cwd, "config": config})),
            Open::Resume { thread, .. } => (
                "thread/resume",
                json!({"threadId": thread, "cwd": cwd, "excludeTurns": true, "config": config}),
            ),
            Open::Cut { thread, at } => (
                "thread/revert",
                json!({"threadId": thread, "beforeTurnId": at}),
            ),
            Open::Fork { from, at } => (
                "thread/fork",
                json!({"threadId": from, "beforeTurnId": at, "cwd": cwd, "excludeTurns": true, "config": config}),
            ),
        }
    }

    /// The settings a turn is begun with. What is not chosen is left out: the
    /// person's own config decides, unless a choice made before is taken back.
    fn chosen(&self, settings: &Settings) -> Map<String, Value> {
        let (policy, sandbox) = settings.access.map(rights).unzip();
        let chosen = |name: &str| match name {
            "model" => settings.model.clone().map(Value::from),
            "effort" => settings.effort.clone().map(Value::from),
            "serviceTier" => settings.speed.clone().map(Value::from),
            "approvalPolicy" => policy.map(Value::from),
            _ => sandbox.clone(),
        };
        let back = |name, usual: &str| self.told.contains(name).then(|| self.usual[usual].clone());
        CHOICES
            .iter()
            .filter_map(|(name, usual)| {
                let value = chosen(name).or_else(|| back(*name, usual))?;
                Some(((*name).to_owned(), value))
            })
            .collect()
    }

    fn is_waiting(&self, which: impl Fn(&Call) -> bool) -> bool {
        self.waiting.values().any(which)
    }
}

impl Bridge for Codex {
    fn goal_controls(&self, session: &str, settings: &Settings) -> Option<goal::Controls> {
        self.controls(session, settings)
    }
    fn starts_goal(&self) -> bool {
        self.is_waiting(|c| matches!(c, Call::Goal { starts: true, .. }))
    }
    fn goal_request(&self, action: &goal::Action) -> Option<Value> {
        self.goal_line(action)
    }

    fn pending_setup(&self) -> Option<crate::Setup> {
        match self.stage {
            Stage::Greeting => Some(crate::Setup::Greeting),
            Stage::Opening => Some(crate::Setup::Session),
            Stage::Open
                if self.is_waiting(|call| matches!(call, Call::Turn(_) | Call::Compact(_))) =>
            {
                Some(crate::Setup::Receipt)
            }
            _ => None,
        }
    }

    fn receipt_due(&self) -> Option<Time> {
        self.deadlines.iter().find_map(|(id, at)| {
            matches!(self.waiting.get(id), Some(Call::Steer(_))).then_some(*at)
        })
    }

    fn reply_by(&self) -> Option<Time> {
        self.deadlines
            .values()
            .copied()
            .chain(self.commands.values().filter_map(|command| command.stop_by))
            .min()
    }

    fn expire_replies(&mut self, at: Time, out: &mut Heard) {
        self.deadlines.retain(|id, due| {
            if *due > at {
                return true;
            }
            match self.waiting.remove(id) {
                Some(Call::Steer(id)) => out.tell(Event::Unconfirmed { id }),
                Some(Call::Goal { .. }) => self.goals.timed_out(out),
                Some(Call::Terminate | Call::StopCommand(_)) => self.check = true,
                _ => {}
            }
            false
        });
        self.finish_commands(out, |command, _| {
            command.stop_by.is_some_and(|due| due <= at)
        });
    }

    fn guides(&mut self, root: &str, _: Option<&str>) {
        self.guides = Some(root.into())
    }
    fn can(&self) -> Can {
        Can {
            steer: true,
            pictures: true,
            stop_job: true,
            go_back: true,
            compact: true,
            speed_costs: false,
            reset_speed: true,
            plan_reset: Some(PlanReset::Confirm),
            compact_instructions: false,
            review: true,
            titles: true,
            hear_why: false,
            mark: '$',
        }
    }

    fn has_offered(&self) -> bool {
        self.introduced && !self.is_waiting(|c| matches!(c, Call::Models | Call::Commands))
    }

    /// Every turn is begun with all of its settings.
    fn stuck(&self) -> bool {
        false
    }

    fn save(&self) -> Value {
        serde_json::to_value(self).expect("plain data")
    }

    fn leave(&self) -> Vec<Value> {
        let (Stage::Open, Some(thread)) = (self.stage, &self.thread) else {
            return vec![];
        };
        let mut lines = vec![];
        let mut call = |method: &str, params: Value| {
            let id = format!("leave-{}", lines.len());
            lines.push(json!({"id": id, "method": method, "params": params}));
        };
        for (kid, state) in &self.kids {
            if let Some(turn) = state.turn.as_ref().filter(|_| !state.ending) {
                call("turn/interrupt", json!({"threadId": kid, "turnId": turn}));
            }
        }
        let params = json!({"threadId": thread});
        call("thread/backgroundTerminals/clean", params.clone());
        call("thread/unsubscribe", params);
        lines
    }

    fn next(&self, want: &Want) -> Vec<Value> {
        let mut lines: Vec<Value> = self.owed.values().cloned().collect();
        let mut calls = self.calls;
        let mut call = |lines: &mut Vec<Value>, method: &str, params: Value| {
            calls += 1;
            lines.push(json!({"id": calls, "method": method, "params": params}));
        };
        if self.failed && want.message.is_none() {
            return lines;
        }
        let thread = match (self.stage, &self.thread) {
            (Stage::New, _) => {
                let me = json!({"name": "herdr-native", "title": "Herdr Native", "version": env!("CARGO_PKG_VERSION")});
                call(
                    &mut lines,
                    "initialize",
                    json!({"clientInfo": me, "capabilities": {"experimentalApi": true, "requestAttestation": false}}),
                );
                return lines;
            }
            (Stage::Greeted, _) => {
                if !self.introduced {
                    lines.push(json!({"method": "initialized"}));
                    // Optional on older servers. Keep initialization moving even if
                    // this call is ignored or answered with method-not-found.
                    if let Some(path) = &self.guides {
                        call(
                            &mut lines,
                            "skills/extraRoots/set",
                            json!({"extraRoots":[path]}),
                        );
                    }
                    call(&mut lines, "model/list", json!({}));
                    call(&mut lines, "skills/list", json!({"cwds": [self.folder]}));
                }
                if want.offers_only || want.draft {
                    return lines;
                }
                let (method, params) = self.opening();
                call(&mut lines, method, params);
                return lines;
            }
            (Stage::Open, Some(thread)) => thread,
            _ => return lines,
        };
        for (id, answer) in want.answers {
            if let Some(asked) = self.asks.get(id) {
                lines.push(json!({"id": asked["id"], "result": reply(asked, answer)}));
            }
        }
        for id in want.stop_jobs {
            if let Some(kid) = self.kids.get(id) {
                if let Some(turn) = kid.turn.as_ref().filter(|_| !kid.ending) {
                    let params = json!({"threadId": id, "turnId": turn});
                    call(&mut lines, "turn/interrupt", params);
                }
            } else if self
                .commands
                .values()
                .any(|c| c.process.as_ref() == Some(id) && !c.ending)
            {
                call(
                    &mut lines,
                    "thread/backgroundTerminals/terminate",
                    json!({"threadId": thread, "processId": id}),
                );
            }
        }
        if self.check && !self.is_waiting(|c| matches!(c, Call::Terminals)) {
            call(
                &mut lines,
                "thread/backgroundTerminals/list",
                json!({"threadId": thread}),
            );
        }
        if want.stop {
            // Right after a message the turn has no name yet: it is stopped as soon as it has one.
            if let Some(turn) = self.turn.as_ref().filter(|_| !self.stopping) {
                call(
                    &mut lines,
                    "turn/interrupt",
                    json!({"threadId": thread, "turnId": turn}),
                );
            }
            return lines;
        }
        let Some(message) = want.message else {
            return lines;
        };
        // One after another, so they come in their order.
        if self.starting
            || self.reviewing
            || self.is_waiting(|c| {
                matches!(
                    c,
                    Call::Turn(_)
                        | Call::Steer(_)
                        | Call::Compact(_)
                        | Call::Goal { starts: true, .. }
                )
            })
        {
            return lines;
        }
        if want.before.is_none()
            && message.files.is_empty()
            && let Some(target) = talk::review::Target::parse(&message.text)
        {
            if self.turn.is_none() && !want.mid {
                // review/start has no clientUserMessageId. Put the receipt in
                // the RPC id, which survives a host handoff and a log replay.
                lines.push(json!({
                    "id":format!("review {}", message.id),
                    "method":"review/start",
                    "params":{"threadId":thread, "delivery":"inline", "target":target}
                }));
            }
            return lines;
        }
        if message.text.trim() == COMPACT {
            // It is a turn of its own: it goes after the one that goes on.
            if self.turn.is_some() {
                return lines;
            }
            // Nothing in this call could name the message but the name of the call.
            lines.push(json!({"id": format!("{COMPACT} {}", message.id), "method": "thread/compact/start", "params": {"threadId": thread}}));
            return lines;
        }
        let texts = want
            .before
            .map(attach::before)
            .into_iter()
            .chain([attach::join(&message.text, &message.files)]);
        let mut input: Vec<Value> = texts
            .map(|t| json!({"type": "text", "text": t, "text_elements": []}))
            .collect();
        input.extend(
            message
                .files
                .iter()
                .filter(|f| is_picture(f))
                .map(|f| json!({"type": "localImage", "path": f})),
        );
        let mut params =
            json!({"threadId": thread, "clientUserMessageId": message.id, "input": input});
        if let Some(turn) = &self.turn {
            params["expectedTurnId"] = turn.clone().into();
            call(&mut lines, "turn/steer", params);
        } else {
            params["summary"] = "auto".into();
            for (name, value) in self.chosen(&want.settings) {
                params[name] = value;
            }
            call(&mut lines, "turn/start", params);
        }
        lines
    }

    fn wrote(&mut self, line: &Value, at: Time, out: &mut Heard) {
        let id = key(&line["id"]);
        let Some(method) = line["method"].as_str() else {
            self.owed.remove(&id);
            if self.asks.remove(&id).is_some() {
                out.tell(Event::Unasked { id });
            }
            return;
        };
        let params = &line["params"];
        let message = || text(params, "clientUserMessageId").to_owned();
        let call = match method {
            "initialized" => {
                self.introduced = true;
                return;
            }
            "initialize" => {
                self.stage = Stage::Greeting;
                Call::Hello
            }
            "thread/start" | "thread/resume" | "thread/revert" | "thread/fork" => {
                (self.stage, self.failed) = (Stage::Opening, false);
                Call::Open
            }
            "thread/goal/get" | "thread/goal/set" | "thread/goal/clear" => {
                self.asked_goal(method, params, out)
            }
            "model/list" => Call::Models,
            "skills/list" => Call::Commands,
            "review/start" => {
                self.starting = true;
                self.reviewing = true;
                let message = line["id"].as_str().and_then(|v| v.strip_prefix("review "));
                Call::Turn(message.unwrap_or_default().into())
            }
            "turn/start" => {
                self.starting = true;
                self.goals.turn(params);
                let names = CHOICES.iter().map(|c| c.0);
                let told = names.filter(|n| params.get(*n).is_some());
                self.told.extend(told.map(Into::into));
                Call::Turn(message())
            }
            "turn/steer" => Call::Steer(message()),
            "thread/compact/start" => {
                self.starting = true;
                let id = line["id"].as_str().and_then(|i| i.split_once(' '));
                Call::Compact(id.map_or("", |i| i.1).into())
            }
            "turn/interrupt" => {
                match self.kids.get_mut(text(params, "threadId")) {
                    Some(kid) => kid.ending = true,
                    None => self.stopping = true,
                }
                Call::Other
            }
            "thread/backgroundTerminals/list" => {
                self.check = false;
                Call::Terminals
            }
            "thread/backgroundTerminals/terminate" => {
                let process = params["processId"].as_str();
                let command = self
                    .commands
                    .iter_mut()
                    .find(|(_, c)| process.is_some() && c.process.as_deref() == process && !c.over);
                if let Some((item, command)) = command {
                    command.ending = true;
                    Call::StopCommand(item.clone())
                } else {
                    Call::Terminate
                }
            }
            _ => Call::Other,
        };
        if matches!(call, Call::Turn(_) | Call::Compact(_)) {
            self.rested = false;
        }
        match &call {
            Call::Turn(id) if method == "review/start" => {
                if let Ok(target) =
                    serde_json::from_value::<talk::review::Target>(params["target"].clone())
                {
                    out.tell(Event::Sent(Message {
                        id: id.clone(),
                        text: target.command(),
                        ..Message::default()
                    }));
                }
            }
            Call::Turn(message) | Call::Steer(message) => {
                let words = list(&params["input"])
                    .filter_map(|i| i["text"].as_str())
                    .next_back();
                let (text, files) = attach::split(words.unwrap_or(""));
                let sent = Message {
                    id: message.clone(),
                    text,
                    files,
                    now: false,
                };
                out.tell(if matches!(call, Call::Steer(_)) {
                    Event::Steered(sent)
                } else {
                    Event::Sent(sent)
                });
            }
            Call::Compact(message) => out.tell(Event::Compacting {
                id: message.clone(),
            }),
            _ => {}
        }
        self.calls = self.calls.max(line["id"].as_u64().unwrap_or(0));
        if !matches!(
            call,
            Call::Hello | Call::Open | Call::Turn(_) | Call::Compact(_)
        ) {
            let timeout = if matches!(call, Call::Goal { .. }) {
                10_000
            } else {
                60_000
            };
            self.deadlines
                .insert(id.clone(), at.saturating_add(timeout));
        }
        self.waiting.insert(id, call);
    }

    fn heard(&mut self, line: &Value, settings: &Settings, at: Time, out: &mut Heard) {
        let params = &line["params"];
        match (line["method"].as_str(), line.get("id")) {
            (Some(method), Some(id)) => self.requested(method, id, params, out),
            (Some(method), None) => self.news(method, params, settings, at, out),
            (None, Some(id)) => self.replied(&key(id), line, at, out),
            (None, None) => out.tell(Event::Unknown("malformed message".into())),
        }
    }
}

impl Codex {
    fn replied(&mut self, id: &str, line: &Value, at: Time, out: &mut Heard) {
        if matches!(self.waiting.get(id), Some(Call::Turn(_)))
            && let Some(turn) = line["result"]["turn"]["id"].as_str()
            && !self.finished.fresh(turn)
        {
            return;
        }
        self.deadlines.remove(id);
        let Some(call) = self.waiting.remove(id) else {
            return;
        };
        let result = &line["result"];
        let error = line.get("error").map(|e| text(e, "message").to_owned());
        match (call, &error) {
            (Call::Hello, None) => self.stage = Stage::Greeted,
            (Call::Hello, Some(words)) => {
                self.stage = Stage::New;
                self.refuse(words, out);
            }
            (Call::Open, None) => self.opened(result, out),
            (Call::Goal { clear, .. }, _) => self.goal_result(line, clear, out),
            (Call::Open, Some(words)) => {
                self.stage = Stage::Greeted;
                // Conversations of the older kind can't be cut, only copied.
                if let Open::Cut { thread, at } = &self.open {
                    self.open = Open::Fork {
                        from: thread.clone(),
                        at: Some(at.clone()),
                    };
                } else {
                    self.refuse(words, out);
                }
            }
            (Call::Models, None) => {
                self.offers.models = models(result);
                out.offers = Some(self.offers.clone());
            }
            (Call::Commands, None) => {
                self.offers.commands = Some(skills(result));
                out.offers = Some(self.offers.clone());
            }
            (Call::Turn(message), None) => {
                let turn = result["turn"]["id"].as_str().map(String::from);
                self.announced.clone_from(&turn);
                out.tell(Event::Taken { id: message, turn });
            }
            (Call::Compact(message), None) => out.tell(Event::Taken {
                id: message,
                turn: None,
            }),
            (Call::Turn(message) | Call::Compact(message), Some(words)) => {
                self.goals.refused_turn();
                self.starting = false;
                self.reviewing = false;
                out.tell(Event::Unsent { id: message });
                out.tell(Event::Refused(Problem {
                    why: Why::Other,
                    text: words.clone(),
                }));
            }
            // It is over already, or making the conversation shorter is a turn,
            // too, and nothing joins that one: the message goes after it.
            (Call::Steer(message), Some(_)) => {
                out.tell(Event::Unsent { id: message });
                if self.rested {
                    out.tell(Event::Rests);
                }
            }
            // Codex tells of the end itself, as a rule.
            (Call::StopCommand(item), error) => {
                if error.is_none()
                    && result["terminated"] != false
                    && let Some(command) = self.commands.get_mut(&item)
                    && command.back
                    && command.ending
                    && !command.over
                {
                    command.stop_by = Some(at.saturating_add(2_000));
                }
                self.check = true;
            }
            (Call::Terminate, _) => self.check = true,
            (Call::Terminals, None) => self.ended_with_the_turn(result, out),
            _ => {}
        }
        out.tell(Event::Replied {
            id: id.into(),
            error,
        });
    }

    fn refuse(&mut self, words: &str, out: &mut Heard) {
        self.failed = true;
        let why = if words.contains("active writer") {
            Why::InTerminal
        } else {
            Why::Other
        };
        out.tell(Event::Refused(Problem {
            why,
            text: words.into(),
        }));
    }

    fn opened(&mut self, result: &Value, out: &mut Heard) {
        self.stage = Stage::Open;
        if let Open::Cut { thread, .. } = &self.open {
            self.thread = Some(thread.clone());
            return;
        }
        for (_, name) in CHOICES {
            self.usual[name] = result[name].clone();
        }
        if let Some(model) = result["model"].as_str() {
            out.tell(Event::Model(model.into()));
        }
        if let Open::Resume {
            thread,
            at: Some(at),
        } = &self.open
        {
            self.open = Open::Cut {
                thread: thread.clone(),
                at: at.clone(),
            };
            self.stage = Stage::Greeted;
            return;
        }
        let Some(thread) = result["thread"]["id"].as_str() else {
            self.stage = Stage::Greeted;
            return self.refuse("no thread id", out);
        };
        self.thread = Some(thread.into());
        out.tell(Event::Session(thread.into()));
    }

    /// Of the commands that went on after the turn some ended with it, without a word.
    fn ended_with_the_turn(&mut self, result: &Value, out: &mut Heard) {
        let live: Vec<&str> = list(&result["data"])
            .filter_map(|t| t["processId"].as_str())
            .collect();
        self.finish_commands(out, |_, process| !live.contains(&process));
    }

    fn finish_commands(&mut self, out: &mut Heard, stopped: impl Fn(&Running, &str) -> bool) {
        for (item, c) in &mut self.commands {
            if let Some(process) = c
                .process
                .as_deref()
                .filter(|p| c.back && !c.over && stopped(c, p))
            {
                c.over = true;
                c.stop_by = None;
                out.tell(Event::JobEnded {
                    id: process.into(),
                    item: item.clone(),
                    state: StepState::Stopped,
                    out: String::new(),
                    log: None,
                });
            }
        }
    }

    fn news(
        &mut self,
        method: &str,
        params: &Value,
        settings: &Settings,
        at: Time,
        out: &mut Heard,
    ) {
        if matches!(method, "thread/goal/updated" | "thread/goal/cleared") {
            return self.goal_news(method, params, out);
        }
        let thread = params["threadId"].as_str();
        // Before it is open every word is about it: there is nothing else.
        if let (Some(own), Some(thread)) = (&self.thread, thread)
            && own != thread
        {
            return self.kid(thread, method, params, at, out);
        }
        // The socket can carry a late result, or a duplicate start/end
        // pair. Reject it before clearing a hold or advancing either queue.
        if matches!(method, "turn/started" | "turn/completed") {
            let Some(turn) = params["turn"]["id"].as_str() else {
                return;
            };
            if self.thread.as_deref() != thread
                || !self.finished.fresh(turn)
                || self
                    .turn
                    .as_ref()
                    .or(self.announced.as_ref())
                    .is_some_and(|active| active != turn)
            {
                return;
            }
            if method == "turn/completed" {
                let status = text(&params["turn"], "status");
                if self.turn.is_none() && !self.starting
                    || !matches!(status, "completed" | "interrupted" | "failed")
                {
                    return;
                }
                out.confirmed_end = status == "completed"
                    && (self.turn.is_some() || self.announced.is_some())
                    && thread.is_some()
                    && params["turn"]["error"].is_null();
                self.finished.keep(turn);
                self.announced = None;
            }
        }
        if (method.starts_with("item/") || method == "turn/completed")
            && std::mem::take(&mut self.held)
        {
            out.tell(Event::Freed);
        }
        let id = || text(params, "itemId").to_owned();
        let delta = text(params, "delta");
        if self.starting {
            let item = &params["item"];
            let ours = match method {
                "item/agentMessage/delta" | "item/reasoning/summaryTextDelta" => !delta.is_empty(),
                "item/started" | "item/completed" => match text(item, "type") {
                    "userMessage" => self.is_waiting(|call| {
                        matches!(call, Call::Turn(id)
                        if id == text(item, "clientId"))
                    }),
                    "agentMessage" | "reasoning" | "contextCompaction" => true,
                    "enteredReviewMode" | "exitedReviewMode" => self.reviewing,
                    _ => false,
                },
                _ => false,
            };
            if ours
                && params["turnId"].as_str().is_none_or(|id| {
                    self.finished.fresh(id)
                        && self
                            .turn
                            .as_deref()
                            .or(self.announced.as_deref())
                            .is_none_or(|active| active == id)
                })
            {
                self.accepted(params["turnId"].as_str(), out);
            }
        }
        match method {
            "turn/started" => {
                self.rested = false;
                self.accepted(params["turn"]["id"].as_str(), out);
                self.turn = params["turn"]["id"].as_str().map(Into::into);
                self.unnamed = None;
                self.starting = false;
                out.tell(Event::Began);
            }
            "turn/completed" => self.turn_over(&params["turn"], out),
            "turn/plan/updated" => out.tell(Event::Tasks(items::tasks(&params["plan"]))),
            "item/started" => self.item(&params["item"], false, at, out),
            "item/completed" => self.item(&params["item"], true, at, out),
            "item/agentMessage/delta" | "item/reasoning/summaryTextDelta" if !delta.is_empty() => {
                out.tell(Event::Grew {
                    id: id(),
                    thought: method.contains("reasoning"),
                    more: delta.into(),
                })
            }
            "item/reasoning/summaryPartAdded" => {
                if params["summaryIndex"].as_u64() > Some(0) {
                    out.tell(Event::Grew {
                        id: id(),
                        thought: true,
                        more: "\n\n".into(),
                    });
                }
            }
            "item/commandExecution/outputDelta" => out.tell(Event::Prints {
                id: id(),
                more: delta.into(),
            }),
            "thread/tokenUsage/updated" => {
                let usage = &params["tokenUsage"];
                out.tell(Event::Context {
                    used: usage["last"]["totalTokens"].as_u64().unwrap_or(0),
                    window: usage["modelContextWindow"].as_u64(),
                });
            }
            "thread/name/updated" => {
                if let Some(name) = params["threadName"].as_str() {
                    out.tell(Event::Title(crate::attach::titled(name).into()));
                }
            }
            "model/rerouted" => {
                let (from, to) = (text(params, "fromModel"), text(params, "toModel"));
                if from.trim().is_empty()
                    || to.trim().is_empty()
                    || from == to
                    || self.turn.is_none() && !self.starting
                    || params["turnId"]
                        .as_str()
                        .is_some_and(|id| self.turn.as_deref() != Some(id))
                {
                    return;
                }
                // A manual selection for the next turn takes precedence. An
                // automatic choice stays automatic, with the live model in Head.
                if settings.model.as_deref() == Some(from) {
                    out.model = Some(to.into());
                }
                out.tell(Event::Model(to.into()));
                out.tell(Event::Note(Note::Model {
                    from: from.into(),
                    to: to.into(),
                }));
            }
            // One it gives up on comes again with the end of the turn.
            "error" => {
                if params["willRetry"] == true {
                    self.held = true;
                    out.tell(Event::Held(retry(&params["error"])));
                }
            }
            "account/rateLimits/updated" => {
                let limits = &params["rateLimits"];
                self.limit = [&limits["primary"], &limits["secondary"]]
                    .iter()
                    .filter(|w| w["usedPercent"].as_f64() >= Some(100.0))
                    .filter_map(|w| w["resetsAt"].as_u64())
                    .max()
                    .map(|s| s * 1000);
            }
            "serverRequest/resolved" => self.resolved(params, out),
            "mcpServer/startupStatus/updated" => {
                out.servers = crate::Servers::codex(params);
                if params["status"] == "failed" {
                    out.tell(Event::NoteOnce(Note::ServerFailed {
                        name: crate::Servers::label(text(params, "name")).into(),
                    }));
                }
            }
            "warning" => out.tell(Event::NoteOnce(Note::Warning {
                text: text(params, "message").into(),
            })),
            _ if is_nothing(method) => {}
            other => out.tell(Event::Unknown(other.into())),
        }
    }

    /// Notifications can precede or replace the reply. A late refusal must
    /// never put an already running turn back in the queue.
    fn accepted(&mut self, turn: Option<&str>, out: &mut Heard) {
        if !self.starting {
            return;
        }
        let mut message = turn.and_then(|_| self.unnamed.take());
        self.waiting.retain(|_, call| match call {
            Call::Turn(id) | Call::Compact(id) => {
                message = Some(id.clone());
                false
            }
            _ => true,
        });
        if let Some(id) = message {
            if let Some(turn) = turn {
                self.turn = Some(turn.into());
                self.starting = false;
            } else {
                self.unnamed = Some(id.clone());
            }
            out.tell(Event::Taken {
                id,
                turn: turn.map(Into::into),
            });
        }
    }

    fn turn_over(&mut self, turn: &Value, out: &mut Heard) {
        self.accepted(turn["id"].as_str(), out);
        self.unnamed = None;
        (self.turn, self.starting, self.stopping) = (None, false, false);
        self.rested = false;
        self.reviewing = false;
        // Commands that still run stay with the conversation, and so do sub-agents.
        for (item, c) in &mut self.commands {
            if let Some(process) = c.process.as_ref().filter(|_| !c.back) {
                (c.back, self.check) = (true, true);
                out.tell(Event::Job(Job {
                    id: process.clone(),
                    item: item.clone(),
                    agent: false,
                    title: c.title.clone(),
                    now: String::new(),
                    since: c.since,
                    back: true,
                    tokens: None,
                    log: None,
                }));
            }
        }
        self.commands.retain(|_, c| c.back);
        self.changes.clear();
        for (thread, kid) in &mut self.kids {
            if kid.under.is_none() && kid.turn.is_some() && !std::mem::replace(&mut kid.back, true)
            {
                out.tell(Event::JobBack { id: thread.clone() });
            }
        }
        let error = &turn["error"];
        if turn["status"] == "interrupted" {
            return out.tell(Event::Ended(End::Stopped));
        }
        if error.is_null() && turn["status"] != "failed" {
            self.rested = true;
            out.tell(Event::Ended(End::Done));
            return out.tell(Event::Rests);
        }
        let why = match error["codexErrorInfo"].as_str() {
            Some("unauthorized") => Why::LoggedOut,
            Some(kind) if kind.ends_with("LimitExceeded") && kind != "rateLimitExceeded" => {
                Why::Limit { until: self.limit }
            }
            _ => Why::Other,
        };
        out.tell(Event::Ended(End::Broken(Problem {
            why,
            text: text(error, "message").into(),
        })));
    }

    /// Something in the conversation itself.
    fn item(&mut self, item: &Value, done: bool, at: Time, out: &mut Heard) {
        let id = text(item, "id").to_owned();
        match text(item, "type") {
            // Our own message is on screen already: now it is in the conversation, too.
            "userMessage" => {
                if let Some(id) = item["clientId"].as_str() {
                    self.waiting.retain(|key, call| {
                        if matches!(call, Call::Steer(message) if message == id) {
                            self.deadlines.remove(key);
                            return false;
                        }
                        true
                    });
                    out.tell(Event::Taken {
                        id: id.into(),
                        turn: None,
                    });
                }
            }
            "exitedReviewMode" if done && self.reviewing => {
                let review = text(item, "review");
                if !review.trim().is_empty() {
                    out.tell(Event::Said {
                        id,
                        thought: false,
                        text: review.into(),
                    });
                    out.tell(Event::Answered);
                }
            }
            kind @ ("agentMessage" | "reasoning") => {
                let words = if kind == "reasoning" {
                    strings(&item["summary"]).join("\n\n")
                } else {
                    text(item, "text").to_owned()
                };
                if !done || words.is_empty() {
                    return;
                }
                out.tell(Event::Said {
                    id,
                    thought: kind == "reasoning",
                    text: words,
                });
                if item["phase"] == "final_answer" {
                    out.tell(Event::Answered);
                }
            }
            "contextCompaction" if done => {
                out.tell(Event::Freed);
                out.tell(Event::Note(Note::Compacted {
                    from: None,
                    to: None,
                }));
            }
            "contextCompaction" => {
                self.held = true;
                out.tell(Event::Held(Hold::Compact));
            }
            kind => match items::act(item) {
                Some((act, edits)) => self.step(id, act, edits, item, done, at, out),
                None if is_no_item(kind) => {}
                None => out.tell(Event::Unknown(format!("item {kind}"))),
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn step(
        &mut self,
        id: String,
        act: Act,
        edits: Vec<Edit>,
        item: &Value,
        done: bool,
        at: Time,
        out: &mut Heard,
    ) {
        if let Some(thread) = items::born(item) {
            // The call that began a sub-agent is over at once, the sub-agent
            // isn't: its own thread tells its end.
            if !self.kids.contains_key(thread) {
                let title = items::gist(&act);
                self.kids.insert(thread.into(), Kid::new(&id, title, None));
                out.tell(Event::Step { id, act, edits });
            }
            return;
        }
        let command = item["type"] == "commandExecution";
        out.tell(Event::Step {
            id: id.clone(),
            act: act.clone(),
            edits: edits.clone(),
        });
        if !done {
            if command {
                let running = Running {
                    process: item["processId"].as_str().map(Into::into),
                    title: items::gist(&act),
                    since: at,
                    back: false,
                    ending: false,
                    stop_by: None,
                    over: false,
                };
                self.commands.insert(id, running);
            } else if item["type"] == "fileChange" {
                self.changes.insert(id, (act, edits));
            }
            return;
        }
        self.changes.remove(&id);
        let ran = self.commands.remove(&id);
        let mut state = items::state(item);
        if ran.as_ref().is_some_and(|c| c.ending || c.over) {
            state = StepState::Stopped;
        }
        let (words, pictures) = items::brought(item);
        if let Some(process) = ran.filter(|c| c.back && !c.over).and_then(|c| c.process) {
            out.tell(Event::JobEnded {
                id: process,
                item: id.clone(),
                state,
                out: String::new(),
                log: None,
            });
        }
        out.tell(Event::StepEnded {
            id,
            state,
            out: words,
            edits: None,
            pictures,
            answers: vec![],
        });
    }

    /// Something in the thread of a sub-agent.
    fn kid(&mut self, thread: &str, method: &str, params: &Value, at: Time, out: &mut Heard) {
        if method == "serverRequest/resolved" {
            return self.resolved(params, out);
        }
        let Some(kid) = self.kids.get_mut(thread) else {
            return;
        };
        let first = kid.under.is_none();
        let job = kid.under.clone().unwrap_or_else(|| thread.to_owned());
        let item = kid.item.clone();
        match method {
            "turn/started" => {
                kid.turn = params["turn"]["id"].as_str().map(Into::into);
                kid.ending = false;
                if first {
                    kid.back = self.turn.is_none();
                    out.tell(Event::Job(Job {
                        id: job,
                        item,
                        agent: true,
                        title: kid.title.clone(),
                        now: String::new(),
                        since: at,
                        back: kid.back,
                        tokens: None,
                        log: None,
                    }));
                }
            }
            "turn/completed" => {
                kid.turn = None;
                let said = std::mem::take(&mut kid.said);
                if !first {
                    return;
                }
                let turn = &params["turn"];
                let (state, words) = match text(turn, "status") {
                    "interrupted" => (StepState::Stopped, said),
                    "failed" => (StepState::Failed, text(&turn["error"], "message").into()),
                    _ => (StepState::Done, said),
                };
                let words = clip(&words, REPORT);
                out.tell(Event::JobEnded {
                    id: job,
                    item: item.clone(),
                    state,
                    out: words.clone(),
                    log: None,
                });
                // While the turn of the conversation goes on the row is an ordinary step.
                out.tell(Event::StepEnded {
                    id: item,
                    state,
                    out: words,
                    edits: None,
                    pictures: vec![],
                    answers: vec![],
                });
            }
            "item/started" | "item/completed" => {
                let (what, done) = (&params["item"], method == "item/completed");
                let id = text(what, "id").to_owned();
                if what["type"] == "agentMessage" {
                    let words = text(what, "text").trim();
                    if !done || words.is_empty() {
                        return;
                    }
                    kid.said = clip(words, REPORT);
                    if what["phase"] != "final_answer" {
                        let inner = Inner {
                            id,
                            what: InnerWhat::Says {
                                text: clip(words, 400),
                            },
                            state: StepState::Done,
                        };
                        out.tell(Event::Inner { item, inner });
                    }
                    return;
                }
                let Some((act, edits)) = items::act(what) else {
                    return;
                };
                if let Some(born) = items::born(what) {
                    let own = Kid::new(&item, String::new(), Some(job.clone()));
                    self.kids.entry(born.into()).or_insert(own);
                }
                if what["type"] == "fileChange" {
                    if done {
                        self.changes.remove(&id);
                    } else {
                        self.changes.insert(id.clone(), (act.clone(), edits));
                    }
                }
                out.tell(Event::JobNow {
                    id: job,
                    now: items::gist(&act),
                    tokens: None,
                });
                let state = if done {
                    items::state(what)
                } else {
                    StepState::Runs
                };
                let what = InnerWhat::Does(act);
                out.tell(Event::Inner {
                    item,
                    inner: Inner { id, what, state },
                });
            }
            _ => {}
        }
    }

    /// Codex wants something from the person.
    fn requested(&mut self, method: &str, id: &Value, params: &Value, out: &mut Heard) {
        let thread = text(params, "threadId");
        let from = self
            .kids
            .get(thread)
            .map(|k| k.under.clone().unwrap_or_else(|| thread.to_owned()));
        let known = from.is_some() || self.thread.as_deref() == Some(thread);
        let what = self.question(method, params);
        if what.is_none() {
            out.tell(Event::Unknown(format!("request {method}")));
        }
        let what = what.filter(|_| known);
        let name = key(id);
        let Some(what) = what else {
            // It waits for the rest: say no rather than hang it.
            let no = json!({"code": -32601, "message": "not supported by herdr-native"});
            self.owed.insert(name, json!({"id": id, "error": no}));
            return;
        };
        if from.is_none() {
            self.accepted(params["turnId"].as_str(), out);
        }
        let mut asked = json!({"id": id, "method": method, "permissions": params["permissions"]});
        if method == "mcpServer/elicitation/request"
            && let AskWhat::Leave {
                only_no, always, ..
            } = &what
        {
            // The adapter must enforce exactly the choices offered on the card,
            // even after restoring the bridge and receiving a stale answer.
            asked["allow"] = json!(!only_no);
            asked["session"] = json!(always.is_some());
        }
        self.asks.insert(name.clone(), asked);
        out.tell(Event::Asked(Ask {
            id: name,
            from,
            what,
        }));
    }

    fn resolved(&mut self, params: &Value, out: &mut Heard) {
        let id = key(&params["requestId"]);
        self.owed.remove(&id);
        if self.asks.remove(&id).is_some() {
            out.tell(Event::Unasked { id });
        }
    }

    /// None: nobody here can answer it.
    fn question(&self, method: &str, params: &Value) -> Option<AskWhat> {
        let why = text(params, "reason").to_owned();
        let session = Some(vec![Grant {
            what: Granted::Same,
            span: Span::Session,
        }]);
        Some(match method {
            "item/commandExecution/requestApproval" => {
                let host = params["networkApprovalContext"]["host"].as_str();
                let mut rights = items::rights(&params["additionalPermissions"]);
                rights.extend(host.map(|h| Right::Host(h.into())));
                let run = json!({"type": "commandExecution", "command": params["command"]});
                AskWhat::Leave {
                    act: items::act(&run)?.0,
                    edits: vec![],
                    why,
                    always: session,
                    only_no: false,
                    choices: vec![],
                    rights,
                }
            }
            "item/fileChange/requestApproval" => {
                let known = self.changes.get(text(params, "itemId")).cloned();
                let (act, edits) = known.unwrap_or((
                    Act::Edit {
                        path: String::new(),
                    },
                    vec![],
                ));
                let root = params["grantRoot"].as_str();
                AskWhat::Leave {
                    act,
                    edits,
                    why,
                    always: session,
                    only_no: false,
                    choices: vec![],
                    rights: root.map(|r| Right::Write(r.into())).into_iter().collect(),
                }
            }
            "item/permissions/requestApproval" => AskWhat::Rights {
                rights: items::rights(&params["permissions"]),
                why,
            },
            "mcpServer/elicitation/request" => {
                let meta = &params["_meta"];
                // The arguments of a tool, or the page it wants opened.
                let given = meta["tool_params"]
                    .as_object()
                    .filter(|o| !o.is_empty())
                    .and_then(|o| serde_json::to_string_pretty(o).ok());
                let input = params["url"].as_str().map(Into::into).or(given);
                // A form has fields, and here is nowhere to fill them in: only a no is an honest answer.
                let form = list(&params["requestedSchema"]["required"])
                    .next()
                    .is_some()
                    || params["mode"] == "openai/userVerification";
                let persist = &meta["persist"];
                let lasts = persist == "session" || list(persist).any(|p| p == "session");
                let says = [text(params, "message"), text(params, "description")];
                AskWhat::Leave {
                    act: Act::Other {
                        name: text(params, "serverName").into(),
                        input: clip(&input.unwrap_or_default(), 4_000),
                    },
                    edits: vec![],
                    why: says
                        .into_iter()
                        .find(|s| !s.is_empty())
                        .unwrap_or("")
                        .into(),
                    always: session.filter(|_| lasts && !form),
                    only_no: form,
                    choices: vec![],
                    rights: vec![],
                }
            }
            "item/tool/requestUserInput" => {
                let choice = |o: &Value| Choice {
                    label: text(o, "label").into(),
                    about: text(o, "description").into(),
                };
                let question = |q: &Value| Question {
                    id: text(q, "id").into(),
                    header: text(q, "header").into(),
                    text: text(q, "question").into(),
                    many: false,
                    attachments: q["isSecret"] != true
                        && (q["isOther"] == true || list(&q["options"]).next().is_none()),
                    options: list(&q["options"]).map(choice).collect(),
                };
                AskWhat::Questions {
                    questions: list(&params["questions"]).map(question).collect(),
                }
            }
            _ => return None,
        })
    }
}

impl Kid {
    fn new(item: &str, title: String, under: Option<String>) -> Self {
        Self {
            item: item.into(),
            title,
            under,
            turn: None,
            back: false,
            ending: false,
            said: String::new(),
        }
    }
}

/// An id of the protocol, a number or words, as a name.
fn key(id: &Value) -> String {
    id.as_str().map_or_else(|| id.to_string(), Into::into)
}

/// Our access as its approval policy and sandbox.
fn rights(access: Access) -> (&'static str, Value) {
    let workspace = json!({"type": "workspaceWrite", "writableRoots": [], "networkAccess": false, "excludeTmpdirEnvVar": false, "excludeSlashTmp": false});
    match access {
        Access::Plan => (
            "on-request",
            json!({"type": "readOnly", "networkAccess": false}),
        ),
        Access::Ask => ("untrusted", workspace),
        Access::Edits => ("on-request", workspace),
        Access::Full => ("never", json!({"type": "dangerFullAccess"})),
    }
}

/// The person's answer in the words of the protocol.
fn reply(asked: &Value, answer: &Answer) -> Value {
    let yes = matches!(answer, Answer::Allow | Answer::Always);
    let always = *answer == Answer::Always;
    match text(asked, "method") {
        "item/tool/requestUserInput" => {
            let chosen = match answer {
                Answer::Chosen(chosen) => chosen.clone(),
                _ => BTreeMap::new(),
            };
            let answers: Map<String, Value> = chosen
                .into_iter()
                .map(|(id, l)| (id, json!({"answers": l})))
                .collect();
            json!({"answers": answers})
        }
        "mcpServer/elicitation/request"
            if yes && asked["allow"] == true && (!always || asked["session"] == true) =>
        {
            let meta = always.then(|| json!({"persist": "session"}));
            json!({"action": "accept", "content": {}, "_meta": meta})
        }
        "mcpServer/elicitation/request" => {
            json!({"action": "decline", "content": null, "_meta": null})
        }
        "item/permissions/requestApproval" => {
            let given = if yes {
                asked["permissions"].clone()
            } else {
                json!({})
            };
            json!({"permissions": given, "scope": if always { "session" } else { "turn" }})
        }
        _ if always => json!({"decision": "acceptForSession"}),
        _ => json!({"decision": if yes { "accept" } else { "decline" }}),
    }
}

fn retry(error: &Value) -> Hold {
    let why = match error["codexErrorInfo"].as_str() {
        Some("rateLimitExceeded") => RetryWhy::TooMany,
        Some("serverOverloaded") => RetryWhy::Overloaded,
        _ => match crate::retry_detail(text(error, "message")) {
            None => RetryWhy::Offline,
            Some(words) => RetryWhy::Words(words),
        },
    };
    Hold::Retry {
        detail: match why {
            RetryWhy::Words(_) | RetryWhy::Offline => None,
            _ => crate::retry_detail(text(error, "message")),
        },
        why,
        count: None,
        max: None,
        until: None,
    }
}

fn models(result: &Value) -> Vec<Model> {
    let model = |m: &Value| Model {
        id: text(m, "model").into(),
        name: text(m, "displayName").into(),
        about: text(m, "description").into(),
        efforts: list(&m["supportedReasoningEfforts"])
            .filter_map(|e| e["reasoningEffort"].as_str())
            .map(Into::into)
            .collect(),
        speeds: list(&m["serviceTiers"])
            .map(|t| (text(t, "id").into(), text(t, "name").into()))
            .collect(),
    };
    list(&result["data"])
        .filter(|m| m["hidden"] != true)
        .map(model)
        .collect()
}

/// The skills Codex sees in the folder: a message calls one as `$name`.
fn skills(result: &Value) -> Vec<Command> {
    list(&result["data"])
        .flat_map(|d| list(&d["skills"]))
        .filter(|s| s["enabled"] != false)
        .map(|s| Command {
            name: text(s, "name").into(),
            about: s["interface"]["shortDescription"]
                .as_str()
                .unwrap_or(text(s, "description"))
                .into(),
            first: false,
        })
        .collect()
}

/// News that say nothing about the conversation, or say it a second time.
fn is_nothing(method: &str) -> bool {
    const KINDS: [&str; 16] = [
        "thread/",
        "item/",
        "hook/",
        "account/",
        "skills/",
        "project/",
        "app/",
        "fs/",
        "remoteControl/",
        "rawResponse",
        "turn/",
        "model/",
        "modelProvider/",
        "mcpServer/",
        "autoApprovalReview/",
        "configWarning",
    ];
    KINDS.iter().any(|k| method.starts_with(k))
}

fn is_no_item(kind: &str) -> bool {
    matches!(
        kind,
        "hookPrompt"
            | "functionCallOutput"
            | "collabAgentToolCall"
            | "subAgentActivity"
            | "sleep"
            | "enteredReviewMode"
            | "exitedReviewMode"
    )
}

#[cfg(test)]
mod tests;
