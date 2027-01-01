//! What the window and the engine say to each other: JSON, a line each.
//!
//! The engine does one thing after another and a socket keeps the order, so an
//! [`News::Update`] always continues what the view was told before it.

mod work;
pub use work::{LargeCommand, TurnLimit, TurnUsage, Work, WorkSettings, limit_until};

use crate::item::is_false;
use crate::*;
use serde::{Deserialize, Serialize};

/// Only actions that a trusted phone can request. The relay never sees
/// an engine call and the phone cannot supply a launch directory or program.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneAction {
    Send(Message),
    Answer { ask: String, answer: Answer },
    New(String),
    Set(Settings),
    Stop(u64),
}

/// Bound to the selected chat on the SSH side. The engine rechecks it
/// after any pending directory or journal work, at the point of mutation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteWatch {
    pub folder: String,
    pub session: Option<String>,
    pub turn: u64,
    pub ask: Option<Ask>,
}

/// Grows when an older side could not follow.
// Older engines would ignore the destination of a desktop submission.
pub const VERSION: u32 = 58;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseMode {
    Close,
    Stop(u64),
    Sweep,
}

/// One appearance in this engine. Never persisted with a draft.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opening {
    pub generation: u64,
    pub opening: u64,
    /// Before the first row, only the original connection can name its
    /// own still-pending creation. Reconnecting invalidates this proof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creating: Option<u64>,
}

impl Opening {
    pub fn matches(
        self,
        generation: u64,
        opening: u64,
        creator: Option<(u64, u64)>,
        client: u64,
    ) -> bool {
        self.generation == generation
            && match self.creating {
                Some(call) => self.opening == 0 && creator == Some((client, call)),
                None => self.opening != 0 && self.opening == opening,
            }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Auto,
    En,
    Ru,
}

impl Language {
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "auto" => Some(Self::Auto),
            "en" => Some(Self::En),
            "ru" => Some(Self::Ru),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::En => "en",
            Self::Ru => "ru",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NextAgent {
    pub agent: String,
    pub settings: Settings,
}

/// A line of a file where words were found.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Hit {
    pub path: String,
    pub line: u32,
    pub text: String,
}

/// A request with the number its [`News::Reply`] will name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub id: u64,
    #[serde(flatten)]
    pub request: Request,
}

/// One desktop operation across connections. The clock limits how long a
/// delayed packet may be accepted, even after its receipt has expired.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Operation {
    pub issued: Time,
    pub nonce: [u8; 16],
}

/// The engine also accepts ordinary, unmarked calls from non-window clients.
#[derive(Debug, Serialize, Deserialize)]
pub struct WindowCall {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<Operation>,
    /// The chat seen when composing, or the source when copying. Other
    /// clients can still explicitly send by id, including to a closed chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_opening: Option<Opening>,
    #[serde(flatten)]
    pub request: Request,
}

/// Only a compatible engine can rejoin a live window. A queued upgrade
/// waits even when that would be possible. Removal has no next engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transition {
    pub next: Option<u32>,
    pub idle: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Maintenance {
    pub version: u32,
    pub busy: Vec<String>,
    pub windows: usize,
    /// A transfer or new worktree still owes its caller a response.
    pub preparing: bool,
    pub leaving: bool,
}

/// Only RGBA colours, appearance and the label language cross the local
/// connection. Neither the theme file nor its path is exposed.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhonePalette {
    pub dark: bool,
    #[serde(default)]
    pub russian: bool,
    pub colors: [u32; 18],
}
impl PhonePalette {
    pub const NAMES: [&'static str; 18] = [
        "chrome", "surface", "raised", "hover", "border", "fg", "muted", "accent", "solid",
        "inverse", "working", "blocked", "done", "selected", "red", "green", "orange", "blue",
    ];
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bookmark {
    Name(String),
    Pin,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Request {
    /// Ask about an earlier write. No text, destination or choice is repeated.
    Receipt {
        of: Operation,
    },
    /// This small handshake stays readable across incompatible versions.
    Maintenance {
        transition: Option<Transition>,
    },
    PhoneTheme {
        palette: PhonePalette,
    },
    Ports {
        chat: String,
        turn: u64,
        tag: u64,
    },
    PhoneDo {
        chat: String,
        agent: String,
        expected: Settings,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        watch: Option<Box<RemoteWatch>>,
        action: PhoneAction,
    },
    Phone {
        version: u32,
        tag: u64,
        args: Vec<String>,
    },
    /// The side terminal waits for the live host to release this exact session.
    Terminal {
        version: u32,
        chat: String,
        agent: String,
        session: String,
        lease: String,
    },
    /// An initial choice imported from a window never replaces a newer setting.
    Language {
        version: u32,
        choice: Option<Language>,
        initial: bool,
    },
    Agents,
    Branches {
        folder: String,
    },
    Secret {
        ticket: String,
        step: crate::secrets::Step,
    },
    Viewing {
        chat: Option<String>,
    },
    Kit {
        version: u32,
        caller: Option<String>,
        folder: String,
        command: crate::kit::Kit,
    },
    /// The first of all. Rows of the chats and what is known of the agents follow.
    Hello {
        version: u32,
    },
    New {
        chat: String,
        agent: String,
        folder: String,
        #[serde(default)]
        settings: Settings,
    },
    /// The person begins to write the first message of a thread: its agent
    /// starts already, so that it answers sooner. [`Request::New`] of the same
    /// name takes it over. There is one at a time, and not for long.
    Ahead {
        chat: String,
        agent: String,
        folder: String,
        #[serde(default)]
        settings: Settings,
    },
    /// `now`: into the turn that goes on.
    Send {
        chat: String,
        message: Message,
        #[serde(default)]
        now: bool,
    },
    /// Replace the exact queue that was on screen with one prompt.
    JoinQueue {
        chat: String,
        turn: u64,
        to: Box<dispatch::Destination>,
        expected: Vec<Message>,
        ticket: String,
    },
    /// A local draft. The engine starts the undo period on acceptance.
    Schedule {
        chat: String,
        message: Message,
        to: Box<dispatch::Destination>,
        when: dispatch::When,
    },
    /// Check the same draft for delivery now. EditQueue takes it back.
    SendEarly {
        chat: String,
        message: String,
    },
    /// One user action on the current provider thread. No retries on reconnect.
    Goal {
        chat: String,
        expected: Box<goal::Target>,
        action: goal::Action,
    },
    /// Switch at this message, never in the middle of the previous turn.
    Pass {
        chat: String,
        message: Message,
        next: NextAgent,
    },
    /// Instead of one that was said before: that one and all after it are
    /// forgotten, by the agent too. A turn that goes on is stopped first.
    Rewrite {
        chat: String,
        instead: String,
        message: Message,
    },
    /// A chat of its own that has said the same so far, up to the message
    /// `before` or whole. The other one goes on by itself.
    Copy {
        chat: String,
        of: String,
        #[serde(default)]
        before: Option<String>,
    },
    /// Retire the sessions of this idle turn. Replays must not erase a later one.
    Clear {
        chat: String,
        turn: u64,
        session: Option<String>,
        ticket: String,
    },
    Unqueue {
        chat: String,
        message: String,
    },
    /// One window may take a draft. The same ticket survives reconnects.
    EditQueue {
        chat: String,
        message: String,
        agent: String,
        ticket: String,
    },
    /// Deliver only the queued copy the person saw. A changed destination
    /// or turn requires a new press, especially when it would interrupt work.
    Deliver {
        chat: String,
        message: String,
        turn: u64,
        target: Option<String>,
    },
    Reorder {
        chat: String,
        message: String,
        place: usize,
    },
    Answer {
        chat: String,
        ask: String,
        answer: Answer,
    },
    AnswerFiles {
        chat: String,
        reply: Box<answer_files::WithFiles>,
    },
    /// `turn`: the one the person saw, a late stop must not hit the next.
    Stop {
        chat: String,
        turn: u64,
    },
    /// Ask for a new continuation, never resend a failed message. The
    /// confirmation expires if the session, turn or permissions change.
    ResumeInterrupted {
        chat: String,
        expected: Box<Interrupted>,
        ticket: String,
        russian: bool,
    },
    StopJob {
        chat: String,
        job: String,
    },
    /// The end of what a job has printed.
    Job {
        chat: String,
        job: String,
    },
    Set {
        chat: String,
        settings: Settings,
    },
    /// From now on every change of the chat is told, after it was told whole.
    Watch {
        chat: String,
    },
    /// On reconnect include the part the window already has, if small.
    WatchFrom {
        chat: String,
        start: usize,
    },
    Unwatch {
        chat: String,
    },
    /// Independent of Watch. Never changes the live subscription.
    History {
        chat: String,
        read: history::Read,
    },
    /// Up to `count` items before this one.
    Older {
        chat: String,
        before: usize,
        count: usize,
    },
    /// The prompts before the first item in a window. An index does not
    /// replace or expand the rows already on screen.
    Outline {
        chat: String,
        before: usize,
    },
    /// Search this engine's own sent prompts or read a chosen message.
    Recall {
        ticket: u64,
        query: crate::recall::Query,
    },
    /// Items of the whole chat that say these words.
    Look {
        chat: String,
        words: String,
    },
    /// What the agent can be told in a folder; an empty one is no folder in
    /// particular. The program is asked when that is not known or long known.
    Commands {
        agent: String,
        folder: String,
        /// Some providers expose effort levels only for the selected model.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// Only data announced by agents already in this directory.
    Tools {
        folder: String,
        tag: u64,
    },
    /// Files of a folder that have these letters in their path.
    Find {
        folder: String,
        words: String,
    },
    /// Lines of files in a folder that have these very words. A new search of
    /// the same client ends the one before it.
    Grep {
        folder: String,
        words: String,
    },
    /// From now on [`News::Moved`] tells when something changes in this folder.
    /// One folder for each client; None: no more.
    Follow {
        folder: Option<String>,
    },
    /// What changed in the checkout at this folder.
    Changes {
        folder: String,
    },
    Merge {
        folder: String,
        path: String,
        tag: u64,
    },
    /// Files of one commit.
    Commit {
        folder: String,
        commit: String,
    },
    Review {
        chat: String,
        tag: u64,
        action: review::Action,
    },
    Diffs {
        folder: String,
        scope: Scope,
        files: Vec<Wanted>,
    },
    /// What is left of the plans: the last known at once, then what the agents say.
    Plans,
    /// Explicit confirmation of the displayed Codex credit. Never a timer.
    UseReset {
        offer: [u8; 16],
    },
    /// Compare before writing so two windows cannot silently overwrite a choice.
    WorkSettings {
        before: WorkSettings,
        after: WorkSettings,
    },
    StopLarge {
        chat: String,
        token: String,
    },
    ContinueAfterLimit {
        chat: String,
        expected: Box<Interrupted>,
        /// The reset shown to the person. None cancels the existing timer.
        until: Option<Time>,
        russian: bool,
    },
    /// Tokens used between these moments, one day after another.
    Tokens {
        days: Vec<Time>,
    },
    /// The newest conversations on this computer that have these words in their
    /// title or in the name of their project, whoever began them.
    Past {
        words: String,
    },
    /// Only the agent terminals on this window's main pages.
    TerminalSessions {
        generation: u64,
        probes: Vec<TerminalProbe>,
    },
    /// Change metadata without opening, watching or resuming this session.
    Remember {
        past: Box<Past>,
        change: Bookmark,
    },
    /// Restore a lost list entry without reopening a deliberately closed thread.
    Recover {
        past: Box<Past>,
    },
    /// A conversation of [`Request::Past`] as a chat of this name.
    Open {
        chat: String,
        agent: String,
        session: String,
        folder: String,
        title: String,
        /// Keep a terminal's position when changing its presentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        terminal_opened: Option<Time>,
    },
    /// What the person says of a project for the list of them.
    Project {
        path: String,
        turn: Turn,
    },
    /// Out of the list, and its agent ends. What was said stays in the journal.
    Close {
        chat: String,
    },
    /// The person confirmed that this specific turn may be interrupted.
    StopAndClose {
        chat: String,
        turn: u64,
    },
    CloseIf {
        chat: String,
        #[serde(flatten)]
        expected: Opening,
        copy: bool,
        mode: CloseMode,
    },
    /// Back into the list, on top. A message to a closed chat does it, too.
    Reopen {
        chat: String,
    },
    /// The name the person gives it, instead of any other.
    Rename {
        chat: String,
        name: String,
    },
    SuggestTitle {
        ticket: u64,
        proposal: Box<naming::Proposal>,
    },
    RenameIf {
        expected: Box<naming::Target>,
        name: String,
    },
    Pin {
        chat: String,
        on: bool,
    },
    /// As if its last answer had not been read.
    Unread {
        chat: String,
    },
    /// The person has the end of it before their eyes: its answer is read.
    Seen {
        chat: String,
    },
    /// The local command asks for an orderly end, including this engine's hosts.
    Shutdown {
        version: u32,
    },
    /// An engine of another version takes over: this one ends, the agents work on.
    Leave,
}

impl Request {
    pub fn submission_target(&self) -> Option<&str> {
        match self {
            Self::Send { chat, .. }
            | Self::Pass { chat, .. }
            | Self::Schedule { chat, .. }
            | Self::Rewrite { chat, .. }
            // A side question also supplies the copy's title.
            | Self::Rename { chat, .. }
            | Self::Copy { of: chat, .. } => Some(chat),
            _ => None,
        }
    }

    pub fn closing(&self) -> Option<&str> {
        match self {
            Self::Close { chat } | Self::StopAndClose { chat, .. } | Self::CloseIf { chat, .. } => {
                Some(chat)
            }
            _ => None,
        }
    }

    /// A desktop action whose outcome must be checked instead of replayed.
    pub fn needs_receipt(&self) -> bool {
        self.closing().is_some()
            || matches!(
                self,
                Self::New { .. }
                    | Self::Copy { .. }
                    | Self::Send { .. }
                    | Self::Pass { .. }
                    | Self::Rewrite { .. }
                    | Self::Answer { .. }
                    | Self::AnswerFiles { .. }
                    | Self::Schedule { .. }
                    | Self::SendEarly { .. }
                    | Self::JoinQueue { .. }
                    | Self::Unqueue { .. }
                    | Self::EditQueue { .. }
                    | Self::Reorder { .. }
                    | Self::Deliver { .. }
                    | Self::Clear { .. }
                    | Self::Rename { .. }
                    | Self::RenameIf { .. }
            )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum News {
    Secret(crate::secrets::Notice),
    Maintenance(Maintenance),
    Ports(PortList),
    Phone {
        tag: u64,
        result: Result<serde_json::Value, String>,
    },
    /// The speculative thread has no public row. Only the requesting
    /// window may learn why it could not start.
    StartFailed {
        chat: String,
        problem: Problem,
    },
    Language {
        choice: Language,
    },
    Branches {
        folder: String,
        trees: Vec<Tree>,
        branches: Vec<String>,
    },
    Show {
        chat: String,
        path: String,
        line: Option<u32>,
    },
    Printed {
        result: Result<String, String>,
    },
    /// Private evidence of the original row, before the creation's
    /// positive reply. A receipt can recover it while this engine lives.
    Created {
        to: u64,
        opening: Opening,
        original: Time,
    },
    Reply {
        to: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<Refusal>,
    },
    /// New rows and those that changed.
    Rows {
        /// Journal generation and packet number, in send order.
        revision: [u64; 2],
        rows: Vec<Row>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        gone: Vec<String>,
    },
    Agent(AgentRow),
    /// The chat from its item `start` on, and all that is not an item.
    Chat {
        chat: String,
        start: usize,
        items: Vec<Item>,
        head: Box<Head>,
    },
    /// Places count from the very first item, also where a view has not all of them.
    Update {
        chat: String,
        update: Box<Update>,
    },
    /// The formerly uncounted prefix is now in the journal. Shift the
    /// absolute positions in a view without replacing its visible rows.
    Counted {
        chat: String,
        added: usize,
    },
    Older {
        chat: String,
        start: usize,
        items: Vec<Item>,
    },
    /// Nothing when the cursor no longer belongs to this conversation.
    History {
        chat: String,
        ticket: u64,
        page: Option<history::Page>,
    },
    /// The answer to [`Request::Job`]. None: it tells that only at its end.
    Job {
        chat: String,
        job: String,
        text: Option<String>,
    },
    /// The first loaded item anchors this index while a chat changes or
    /// receives older pages. A different id or timestamp invalidates it.
    Outline {
        chat: String,
        before: usize,
        first: Option<(String, Time)>,
        prompts: Vec<prompts::Prompt>,
    },
    Recall {
        ticket: u64,
        answer: crate::recall::Answer,
    },
    TitleSuggestion {
        ticket: u64,
        result: naming::Outcome,
    },
    /// The answer to [`Request::Look`], the first of all in front.
    Looked {
        chat: String,
        words: String,
        places: Vec<usize>,
    },
    /// The answer to [`Request::Commands`], once more when a newer one is here.
    Commands {
        agent: String,
        folder: String,
        /// None: the agent could not be asked.
        commands: Option<Vec<Command>>,
    },
    Tools(crate::tools::List),
    /// The answer to [`Request::Find`], paths inside the folder.
    Found {
        folder: String,
        words: String,
        files: Vec<String>,
    },
    /// The answer to [`Request::Grep`], by path and line. `more`: than are told.
    Lines {
        folder: String,
        words: String,
        lines: Vec<Hit>,
        more: bool,
    },
    /// Something changed in the folder that is followed.
    Moved {
        folder: String,
    },
    Changes {
        folder: String,
        changes: Result<Box<Changes>, Trouble>,
    },
    Merge {
        tag: u64,
        sides: Option<Box<MergeSides>>,
    },
    Commit {
        folder: String,
        commit: String,
        files: Result<Vec<Changed>, Trouble>,
    },
    Review {
        chat: String,
        tag: u64,
        answer: Result<review::Report, Trouble>,
    },
    /// Some of those asked for with [`Request::Diffs`], each with the version
    /// it was asked for; the others follow.
    Diffs {
        folder: String,
        scope: Scope,
        diffs: Vec<(String, String, Diff)>,
    },
    /// The answer to [`Request::Past`]: what is known at once, then what the
    /// agents have now.
    Past {
        words: String,
        found: Vec<Past>,
        /// They are still being looked through.
        looking: bool,
    },
    /// The conversation asked for with [`Request::Open`] is this chat already.
    Is {
        asked: String,
        chat: String,
    },
    TerminalSessions {
        generation: u64,
        sessions: Vec<(String, Past)>,
    },
    Projects(Projects),
    Work(Box<Work>),
    Plans {
        /// By the agent.
        plans: Vec<(String, Plan)>,
        /// The agents are asked now.
        #[serde(default)]
        asking: bool,
    },
    /// The answer to [`Request::Tokens`]: for each agent a number a day.
    Tokens {
        days: Vec<Time>,
        used: Vec<(String, Vec<u64>)>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        models: Vec<crate::usage::Series>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// A local reply to an operation the client cannot safely retry.
    #[serde(skip)]
    Restarting,
    /// The engine closed the operation without accepting it.
    NotReceived,
    /// Neither delivery nor rejection can be confirmed. Check before retrying.
    Unconfirmed,
    /// The other side is of another version.
    Version,
    /// Not a request, or not one of this version.
    Unknown,
    LanguageUnavailable,
    NoChat,
    NoAgent,
    /// The project was removed or its directory replaced by a file.
    MissingFolder,
    /// The directory could not be reached or its permissions checked.
    FolderUnavailable,
    /// There is one with this id.
    Exists,
    /// It was said on the way: there is no clean end before it to go back to.
    Midway,
    /// It is not in the conversation any more.
    NoMessage,
    /// The agent does not have the conversation as it was there.
    NoReturn,
    /// Another program has the conversation open.
    InUse,
    InTerminal,
    StillWorking,
    /// The agent has no conversation to summarise.
    NothingToCompact,
    EmptyConversation,
    PendingWork,
    /// The message has left the queue.
    Sent,
    /// The question has its answer already.
    Answered,
    NotWaiting,
    WholeAgent,
    /// The job has ended.
    Over,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Turn {
    /// Into the list, wherever the person works.
    Add,
    /// Out of it, for good.
    Hide,
    Pin,
    Unpin,
}

/// What makes the list of projects, by their paths.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Projects {
    pub pinned: Vec<String>,
    pub added: Vec<String>,
    pub hidden: Vec<String>,
    /// Where the person has worked in the last two weeks, and when, whatever the
    /// program. The newest first.
    pub used: Vec<(String, Time)>,
}

impl Projects {
    pub fn turn(&mut self, path: &str, turn: Turn) {
        let Self {
            pinned,
            added,
            hidden,
            ..
        } = self;
        let put = |list: &mut Vec<String>, on: bool| match on {
            true if list.iter().any(|p| p == path) => {}
            true => list.push(path.to_owned()),
            false => list.retain(|p| p != path),
        };
        match turn {
            Turn::Add => (put(added, true), put(hidden, false)),
            Turn::Hide => {
                put(pinned, false);
                (put(added, false), put(hidden, true))
            }
            Turn::Pin => (put(pinned, true), put(hidden, false)),
            // It stays where it would be without the pin.
            Turn::Unpin => (put(pinned, false), ()),
        };
    }
}

/// A chat in the list.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Row {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub others: std::collections::BTreeMap<String, Settings>,
    pub chat: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_from: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub child_asks: Vec<Ask>,
    pub agent: String,
    pub folder: String,
    /// The repository of the folder, else the folder.
    pub project: String,
    /// The checkout of the folder: the project itself or a worktree of it.
    #[serde(default)]
    pub checkout: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Another program has the conversation open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<Live>,
    /// Identifies only a terminal launched by this app for this session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    /// A command started this turn can outlive the agent's reply. Never
    /// persist or transmit the identity of the host or its processes.
    #[serde(default, skip_serializing_if = "is_false")]
    pub idle_host: bool,
    /// A copy of another one where nothing new was said yet.
    #[serde(default, skip_serializing_if = "is_false")]
    pub copy: bool,
    /// Closing it now would remove it from the journal entirely.
    #[serde(default, skip_serializing_if = "is_false")]
    pub temporary: bool,
    /// What was said before is still being read.
    #[serde(default, skip_serializing_if = "is_false")]
    pub reading: bool,
    pub settings: Settings,
    pub title: Title,
    #[serde(default, skip_serializing_if = "naming::initial")]
    pub name_revision: u64,
    /// What it asks, else how the last answer began or why it broke off.
    pub line: String,
    pub status: Status,
    pub ended: Ended,
    /// The last turn ended by itself and nobody has looked since, or the person said so.
    pub unread: bool,
    /// Its turn is over and this goes on without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub going: Option<String>,
    /// Agents and commands when the list needs a localized count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<(usize, usize)>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub recipients: std::collections::BTreeMap<String, NextAgent>,
    /// A one-turn receipt for scheduling. Never a process or session id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion: Option<[u8; 16]>,
    /// Which turn it is, for [`Request::Stop`].
    pub turn: u64,
    pub since: Time,
    /// When it came into the list: it is placed by this.
    pub opened: Time,
    /// Unique within the generation of Rows. Zero denotes a provisional row.
    #[serde(default)]
    pub opening: u64,
    /// Before the first undo of a close. Older rows only have `opened`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<Time>,
    /// When the person pinned it, 0: it is not.
    pub pinned: Time,
    pub updated: Time,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Interrupted {
    pub agent: String,
    pub session: String,
    pub turn: u64,
    pub updated: Time,
    pub settings: Settings,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortList {
    pub chat: String,
    pub tag: u64,
    /// None means no authenticated live agent or an unavailable reader.
    pub listeners: Option<Vec<u16>>,
    pub partial: bool,
}

/// One version of the unmerged index. A missing stage differs from a
/// present, empty file. The editor only uses these texts for comparison.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeSides {
    pub stages: String,
    pub marker_size: usize,
    pub base: Option<String>,
    pub ours: Option<String>,
    pub theirs: Option<String>,
}

impl Row {
    pub fn close_request(
        &self,
        generation: u64,
        creating: Option<u64>,
        mode: CloseMode,
    ) -> Request {
        Request::CloseIf {
            chat: self.chat.clone(),
            expected: Opening {
                generation,
                opening: self.opening,
                creating,
            },
            copy: self.copy,
            mode,
        }
    }

    /// Drafts follow the same thread through a close and reopen. Transient
    /// actions, including notifications, still belong to one opening.
    pub fn first_opened(&self) -> Time {
        self.original.unwrap_or(self.opened)
    }

    pub fn offers_ports(&self) -> bool {
        let local = |s: &str| s.starts_with('/') == cfg!(unix) && crate::dispatch::After::local(s);
        (self.status != Status::Idle || self.idle_host)
            && !self.agent.is_empty()
            && self.live.is_none()
            && self.terminal.is_none()
            && !self.reading
            && !self.copy
            && !crate::snapshot::is_view(&self.chat)
            && local(&self.folder)
            && (self.project.is_empty() || local(&self.project))
            && (self.checkout.is_empty() || local(&self.checkout))
    }

    /// Only sessions that ended in an error. A stop by the person is
    /// final. The engine also checks the queue and the last receipt.
    pub fn interruption(&self) -> Option<Interrupted> {
        if self.status != Status::Idle
            || self.ended != Ended::Broken
            || self.live.is_some()
            || self.terminal.is_some()
            || self.reading
            || self.copy
            || self.going.is_some()
            || self.background.is_some()
            || !self.child_asks.is_empty()
            || !self.recipients.is_empty()
            || crate::snapshot::is_view(&self.chat)
        {
            return None;
        }
        let session = self.session.as_ref().filter(|s| !s.is_empty())?;
        Some(Interrupted {
            agent: self.agent.clone(),
            session: session.clone(),
            turn: self.turn,
            updated: self.updated,
            settings: self.settings.clone(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AcpInfo {
    pub modes: Vec<Access>,
    pub install: String,
    pub site: String,
    pub minimum: String,
    pub login: Vec<String>,
    pub resume: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp: Option<Box<AcpInfo>>,
    pub agent: String,
    pub name: String,
    pub installed: bool,
    pub can: Can,
    pub models: Vec<Model>,
    /// What the person chose in the agent's own settings, as far as it is known.
    #[serde(default)]
    pub usual: Settings,
}

pub fn builtin_login(id: &str) -> Option<Vec<String>> {
    match id {
        "codex" => Some(vec!["codex".into(), "login".into()]),
        "claude" => Some(vec!["claude".into(), "auth".into(), "login".into()]),
        _ => None,
    }
}

/// As in the kit's catalogue. Only an explicit menu action runs an installer.
pub fn builtin_install(id: &str) -> Option<&'static str> {
    builtin_install_for(id, cfg!(windows))
}

pub fn builtin_install_for(id: &str, windows: bool) -> Option<&'static str> {
    match id {
        "claude" if windows => Some("winget install Anthropic.ClaudeCode"),
        "codex" if windows => Some("npm install -g @openai/codex"),
        "claude" => Some("curl -fsSL https://claude.ai/install.sh | bash"),
        "codex" => Some("curl -fsSL https://chatgpt.com/codex/install.sh | sh"),
        _ => None,
    }
}

impl AgentRow {
    /// A catalogue can withdraw a built-in action, never grant it to another agent.
    pub fn plan_reset(&self) -> Option<PlanReset> {
        self.can.plan_reset.filter(|action| {
            self.installed && self.acp.is_none() && PlanReset::builtin(&self.agent) == Some(*action)
        })
    }

    pub fn installer(&self) -> Option<&str> {
        self.installer_for(cfg!(windows))
    }

    pub fn installer_for(&self, windows: bool) -> Option<&str> {
        builtin_install_for(&self.agent, windows).or_else(|| {
            self.acp
                .as_ref()
                .map(|a| a.install.as_str())
                .filter(|s| !s.trim().is_empty())
        })
    }

    pub fn login(&self) -> Option<Vec<String>> {
        if !self.installed {
            return None;
        }
        match &self.acp {
            Some(info) => (!info.login.is_empty()).then(|| info.login.clone()),
            None => builtin_login(&self.agent),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_optional_destination_never_shadows_a_flat_close_condition() {
        let close = r#"{"id":7,"do":"close_if","chat":"shop","generation":2,"opening":4,"copy":false,"mode":"close"}"#;
        let expected = Opening {
            generation: 2,
            opening: 4,
            creating: None,
        };
        let packet: WindowCall = serde_json::from_str(close).unwrap();
        assert_eq!(packet.target_opening, None);
        assert_eq!(serde_json::to_string(&packet).unwrap(), close);
        assert!(
            matches!(packet.request, Request::CloseIf {expected: actual, ..} if actual == expected)
        );
        let original: Call = serde_json::from_str(close).unwrap();
        assert_eq!(original.request, packet.request);
        let plain = Call {
            id: 8,
            request: Request::Send {
                chat: "shop".into(),
                message: Message {
                    text: "words".into(),
                    ..Default::default()
                },
                now: false,
            },
        };
        let direct = serde_json::to_string(&plain).unwrap();
        let mut guarded: WindowCall = serde_json::from_str(&direct).unwrap();
        assert_eq!(serde_json::to_string(&guarded).unwrap(), direct);
        guarded.target_opening = Some(expected);
        let json = serde_json::to_string(&guarded).unwrap();
        assert_eq!(
            serde_json::from_str::<WindowCall>(&json)
                .unwrap()
                .target_opening,
            Some(expected)
        );
        assert_eq!(serde_json::from_str::<Call>(&json).unwrap(), plain);
    }

    #[test]
    fn a_project_is_in_the_list_or_out_of_it() {
        let mut all = Projects::default();
        for (path, turn) in [
            ("a", Turn::Add),
            ("b", Turn::Add),
            ("a", Turn::Add),
            ("b", Turn::Pin),
            ("c", Turn::Hide),
            ("b", Turn::Hide),
            ("c", Turn::Pin),
        ] {
            all.turn(path, turn);
        }
        assert_eq!(
            (all.pinned, all.added, all.hidden),
            (
                vec!["c".to_owned()],
                vec!["a".to_owned()],
                vec!["b".to_owned()]
            )
        );
    }

    #[test]
    fn a_line_comes_back_as_it_was_sent() {
        let call = Call {
            id: 7,
            request: Request::Answer {
                chat: "c".into(),
                ask: "5".into(),
                answer: Answer::Deny("why".into()),
            },
        };
        let line = serde_json::to_string(&call).unwrap();
        assert_eq!(
            line,
            r#"{"id":7,"do":"answer","chat":"c","ask":"5","answer":{"deny":"why"}}"#
        );
        assert_eq!(serde_json::from_str::<Call>(&line).unwrap(), call);
        let news = News::Chat {
            chat: "c".into(),
            start: 3,
            items: vec![Item {
                id: "a".into(),
                at: 1,
                end: None,
                over: true,
                body: Body::Note(Note::Stopped),
            }],
            head: Box::default(),
        };
        let line = serde_json::to_string(&news).unwrap();
        assert_eq!(serde_json::from_str::<News>(&line).unwrap(), news);
    }
}
