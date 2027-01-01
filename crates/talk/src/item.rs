use crate::Edit;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Milliseconds since 1970.
pub type Time = u64;

/// One thing in a conversation: a message, a paragraph of the agent, a step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub at: Time,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<Time>,
    /// An answer ends here: what comes after it is said by itself, not in reply.
    #[serde(default, skip_serializing_if = "is_false")]
    pub over: bool,
    #[serde(flatten)]
    pub body: Body,
}

pub(crate) fn is_false(b: &bool) -> bool {
    !b
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum Body {
    User(Said),
    Text { text: String },
    Thought { text: String },
    Step(Step),
    Note(Note),
    Error(Problem),
}

/// A message of the person that waits or goes to the agent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub text: String,
    /// Absolute paths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// It goes at once, into the turn that goes on.
    #[serde(default, skip_serializing_if = "is_false")]
    pub now: bool,
}

/// Starts a separate turn even if the person presses Send now.
pub const COMPACT: &str = "/compact";

/// Includes an instruction after the command, never a skill with a similar name.
pub fn compacts(text: &str) -> bool {
    text.split_whitespace().next() == Some(COMPACT)
}

/// A message of the person in the conversation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Said {
    /// Previous and new agent at the first message of a new part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<Box<(String, String)>>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Said into a turn that already went on.
    #[serde(default, skip_serializing_if = "is_false")]
    pub mid: bool,
    pub reached: Reached,
    /// The agent's own name of the turn it began, for going back to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reached {
    /// On its way.
    Sent,
    /// The agent has it.
    Taken,
    /// The agent went away and nobody knows whether it heard.
    Unsure,
}

/// Something the agent did or does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub act: Act,
    pub state: StepState,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub out: String,
    /// The whole output on disk, where the agent keeps one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<Edit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<String>,
    /// The work it began, see [`Job`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    /// It goes on after its turn.
    #[serde(default, skip_serializing_if = "is_false")]
    pub back: bool,
    /// The last steps of a sub-agent, and how many there were.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inner: Vec<Inner>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub count: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Step {
    pub fn new(act: Act) -> Self {
        Self {
            act,
            state: StepState::Runs,
            out: String::new(),
            log: None,
            edits: vec![],
            pictures: vec![],
            job: None,
            back: false,
            inner: vec![],
            count: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Runs,
    Done,
    Failed,
    Stopped,
}

/// What a step does. The same words for every agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum Act {
    Run {
        command: String,
        about: String,
    },
    Read {
        path: String,
    },
    Edit {
        path: String,
    },
    Write {
        path: String,
    },
    Search {
        what: String,
        place: String,
    },
    Web {
        what: String,
    },
    Agent {
        about: String,
        prompt: String,
    },
    /// Words to a sub-agent that works already.
    Tell {
        about: String,
        text: String,
    },
    Ask {
        questions: Vec<String>,
        answers: Vec<(String, String)>,
    },
    /// A plan the person was asked to accept.
    Plan {
        text: String,
    },
    /// A change of the agent's task list: the list itself shows it.
    Tasks,
    Skill {
        name: String,
    },
    Picture {
        prompt: String,
    },
    Other {
        name: String,
        input: String,
    },
}

impl Act {
    /// Agent-proposed Markdown is a step, not the agent's acknowledgement.
    pub fn plan(markdown: &str) -> Self {
        Self::Plan {
            text: markdown.chars().take(40_000).collect(),
        }
    }
}

/// A step of a sub-agent, inside the row of the one that began it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Inner {
    pub id: String,
    #[serde(flatten)]
    pub what: InnerWhat,
    pub state: StepState,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum InnerWhat {
    Says { text: String },
    Does(Act),
}

/// Work that may outlive its turn: a sub-agent or a command in the background.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    /// The step that began it.
    pub item: String,
    pub agent: bool,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub now: String,
    pub since: Time,
    #[serde(default, skip_serializing_if = "is_false")]
    pub back: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub text: String,
    pub state: TaskState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Todo,
    Now,
    Done,
}

/// What waits for the person.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    pub id: String,
    /// The job that asks, when it is not the agent itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(flatten)]
    pub what: AskWhat,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "asks", rename_all = "snake_case")]
pub enum AskWhat {
    /// Leave to do something.
    Leave {
        act: Act,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        edits: Vec<Edit>,
        /// The agent's own reason.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        why: String,
        /// What “always” would allow; None: it can't be allowed for longer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        always: Option<Vec<Grant>>,
        /// It can only be refused here.
        #[serde(default, skip_serializing_if = "is_false")]
        only_no: bool,
        /// Provider-specific alternatives to the two standard grants (id, label).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        choices: Vec<(String, String)>,
        /// What it needs beyond the usual access.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        rights: Vec<Right>,
    },
    /// More access: “allow” gives it for this turn, “always” for the session.
    Rights {
        rights: Vec<Right>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        why: String,
    },
    Plan {
        text: String,
    },
    Questions {
        questions: Vec<Question>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Right {
    Network,
    Host(String),
    Read(String),
    Write(String),
    /// In the agent's own words.
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grant {
    pub what: Granted,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Granted {
    /// Calls that match a rule, in the agent's own words.
    Rule(String),
    /// Any call of a tool.
    Tool(String),
    Folder(String),
    Access(Access),
    /// All the rights that were asked for.
    Same,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Span {
    Session,
    Project,
    ProjectForAll,
    Everywhere,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub header: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub many: bool,
    /// Only a provider accepting custom text can receive selected paths.
    #[serde(default, skip_serializing_if = "is_false")]
    pub attachments: bool,
    pub options: Vec<Choice>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
}

/// What the person said to an [`Ask`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Allow,
    Always,
    /// With words for the agent, maybe empty.
    Deny(String),
    /// By the id of the question.
    Chosen(BTreeMap<String, Vec<String>>),
}

/// What an agent may do without asking, from the least to the most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    /// Reads and plans.
    Plan,
    Ask,
    /// Edits files, asks about the rest.
    Edits,
    Full,
}

/// What holds an answer up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "hold", rename_all = "snake_case")]
pub enum Hold {
    Retry {
        why: RetryWhy,
        /// Original short explanation when the category hides the agent's wording.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        count: Option<u64>,
        max: Option<u64>,
        until: Option<Time>,
    },
    Compact,
    /// The agent has said nothing since it was given a message: it may have it
    /// or not.
    Silent,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryWhy {
    Offline,
    TooMany,
    Overloaded,
    Failed,
    Words(String),
}

/// A remark of the app in the conversation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "note", rename_all = "snake_case")]
pub enum Note {
    Stopped,
    /// The agent completed a partial answer and can take the next turn.
    AnswerLimit,
    StepLimit,
    /// Tokens before and after, where the agent tells them.
    Compacted {
        from: Option<u64>,
        to: Option<u64>,
    },
    CompactFailed {
        why: String,
    },
    ServerFailed {
        name: String,
    },
    /// A parked session could not be resumed. Its local transcript is intact.
    SessionUnavailable {
        agent: String,
        missing: bool,
    },
    Model {
        from: String,
        to: String,
    },
    FastOff {
        why: FastOff,
    },
    /// The person asked the agent to forget what was before.
    Cleared,
    TerminalHistory {
        agent: String,
    },
    Warning {
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FastOff {
    Cooldown,
    NoCredits,
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    pub why: Why,
    /// The agent's own words, maybe empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    LoggedOut,
    /// Capture the agent before a failed handoff returns to its predecessor.
    /// The command is a display hint only. The window uses its own catalogue.
    SignIn {
        agent: String,
        name: String,
        command: String,
        interactive: bool,
    },
    Limit {
        until: Option<Time>,
    },
    /// The agent's program ended in the middle of the turn.
    Gone,
    /// On recovery, the old agent host also turned out to be gone.
    Restarted,
    /// The conversation is open in a terminal: two at once would spoil it.
    InTerminal,
    /// There is no such program on this computer.
    NotInstalled,
    /// The folder of the chat is gone.
    NoFolder,
    /// The agent does not have the conversation as it was there.
    NoReturn,
    Other,
}
