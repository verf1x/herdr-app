//! One chat: its conversation, the bridge to its agent and the host that holds it.

mod answer_files;
pub(crate) mod attachments;
pub(crate) mod capacity;
mod goals;
mod later;
pub(crate) use later::Delivery;
mod switch;
mod terminal;
use crate::Home;
use crate::host::{NoStart, Spec};
use crate::link::{Link, Word};
use crate::past::Ours;
use crate::{now, programs, shrink};
use agents::{Agent, Begin, Bridge, Heard, Picture, Want};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use client::place;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use talk::wire::{Refusal, Row};
use talk::*;

/// Only transitions into or out of background work change the list.
/// Progress, tokens and logs go to the open conversation.
fn job_summary(status: Status, jobs: &[Job]) -> (Option<String>, Option<(usize, usize)>) {
    if status != Status::Idle {
        return (None, None);
    }
    let mut active = jobs.iter().filter(|j| j.back);
    let Some(first) = active.next() else {
        return (None, None);
    };
    let (mut agents, mut commands) = (0, 0);
    for job in std::iter::once(first).chain(active) {
        if job.agent {
            agents += 1
        } else {
            commands += 1
        }
    }
    if agents + commands == 1 && !first.title.trim().is_empty() {
        return (Some(clip(&one_line(&first.title), 140)), None);
    }
    // Older clients still get the total and the presence of a running job.
    (
        Some((agents + commands).to_string()),
        Some((agents, commands)),
    )
}

// Inspect every existing component. A dangling symlink is not a new file.
fn local_file(folder: &str, relative: &std::path::Path) -> bool {
    let mut at = PathBuf::from(folder);
    if !at.is_absolute() || !at.is_dir() {
        return false;
    }
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return false;
        };
        at.push(name);
        match at.symlink_metadata() {
            Ok(meta) if meta.is_symlink() => return false,
            #[cfg(windows)]
            Ok(meta) => {
                use std::os::windows::fs::MetadataExt;
                use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
                if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                    return false;
                }
            }
            #[cfg(unix)]
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            Err(_) => return false,
        }
    }
    at.is_file()
}

/// A stop belongs to a single turn. Repeated presses cannot extend it.
struct Stopping {
    began: Instant,
    turn: u64,
    sent: usize,
    grace: Option<Instant>,
}

impl Stopping {
    const RETRIES: [u64; 4] = [600, 1500, 3000, 5000];

    fn new(turn: u64) -> Self {
        Self {
            began: Instant::now(),
            turn,
            sent: 0,
            grace: None,
        }
    }

    fn next(&self, end: Instant) -> Option<Instant> {
        let at = self.began + Duration::from_millis(*Self::RETRIES.get(self.sent)?);
        (at <= end).then_some(at)
    }

    fn skip_elapsed(&mut self, now: Instant) {
        self.sent =
            Self::RETRIES.partition_point(|ms| self.began + Duration::from_millis(*ms) <= now);
    }
}

/// Who began a thread and where the result of the current assignment goes.
/// Stored in the same journal transaction as the messages.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Family {
    pub creator: Option<String>,
    pub parent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) output: Option<Box<crate::kit::output::Output>>,
    pub owes: bool,
    pub reported: Option<Time>,
    pub after: usize,
    pub following: bool,
    pub interrupted: bool,
    retry: Option<Retry>,
    pub starting: bool,
    pub handoff: bool,
    /// The successor accepted the handoff. Its predecessor often sends
    /// one last reply before it stops.
    pub handed_over: Option<Time>,
    pub closed_with: Option<String>,
}

/// Only failures *before* delivery may be retried.
#[derive(Debug, Serialize, Deserialize)]
struct Retry {
    message: String,
    attempts: usize,
    due: Option<Time>,
}

/// All of a chat that is kept but its items.
#[derive(Debug, Serialize, Deserialize)]
pub struct Kept {
    pub id: String,
    #[serde(default)]
    pub family: Family,
    pub agent: String,
    pub folder: String,
    pub settings: Settings,
    /// The access from before a plan: it comes back when the plan is accepted.
    #[serde(default)]
    before_plan: Option<Access>,
    /// When it came into the list.
    pub created: Time,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    original: Option<Time>,
    #[serde(default)]
    pinned: Time,
    /// The person marked it so.
    #[serde(default)]
    unread: bool,
    /// The name the person gave it.
    #[serde(default)]
    name: String,
    #[serde(default)]
    name_revision: u64,
    pub updated: Time,
    /// When the person last saw its end.
    #[serde(default)]
    seen: Time,
    #[serde(default)]
    ended: Ended,
    #[serde(default)]
    line: String,
    #[serde(default)]
    title: String,
    /// What to call it while it has no words.
    #[serde(default)]
    wordless: Title,
    #[serde(default)]
    pub run: Option<Run>,
    #[serde(default)]
    bridge: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    briefed: Option<(String, String)>,
    /// It was begun in another program: there is a conversation to go on with,
    /// whatever is known of it here.
    #[serde(default)]
    found: bool,
    /// Only the person's name or pin exists. Read the record on first use.
    #[serde(default)]
    bookmark: bool,
    /// Its record has to be read before anything else happens.
    #[serde(default)]
    reads: bool,
    /// Set from the durable grant through the final history merge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    /// How long the record was when all of it was known here. Longer now:
    /// another program went on with it.
    #[serde(default)]
    record: Option<u64>,
    /// A still uncounted part of the original session, before item zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier: Option<crate::past::earlier::Earlier>,
    /// First item on the last screens of a counted large session. Its
    /// beginning can go back to the journal even with a window open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<usize>,
    /// How its agent begins, where it does not just go on: until it has heard
    /// a message.
    #[serde(default)]
    start: Option<Start>,
    #[serde(default)]
    redo: Option<Redo>,
    /// Its agent was started before anything is said: nobody knows of it yet.
    #[serde(default)]
    ahead: bool,
    #[serde(default)]
    changes: switch::Changes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    appointment: Option<Box<later::Appointment>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    accepted_timers: Vec<([u8; 16], Time)>,
    // The automatic turn is never itself a source, even if it queues
    // through a crash before its host writes the prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after_message: Option<String>,
    /// Survives a restart while this chat waits for another chat to finish.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) slot_order: Option<u64>,
    /// Saved before the first prompt of a turn leaves for the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture: Option<crate::review::Capture>,
    /// Independent histories after /clear. Include their SDK records in
    /// search, without letting their addresses target the new conversation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cleared: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    clear_ticket: Option<String>,
    pub talk: Talk,
}

#[derive(Debug, Serialize, Deserialize)]
enum Start {
    /// A local copy awaiting its first message, without a remote fork.
    Retell,
    /// Its own conversation is cut there.
    Cut(String),
    /// A copy of another one, cut there or whole. `till`: the turn that one
    /// went on with since, which the copy does not have.
    Copy {
        of: String,
        at: Option<String>,
        till: Option<String>,
    },
}

impl Start {
    fn copy(of: String, at: Option<String>) -> Self {
        let till = None;
        Start::Copy { of, at, till }
    }
}

/// A message instead of one that was said before. It waits for the end of the
/// turn and of the agent's program.
#[derive(Debug, Serialize, Deserialize)]
struct Redo {
    instead: String,
    /// None: nothing was said before it, the conversation begins anew.
    at: Option<String>,
    message: Message,
}

/// The host that holds the agent, and its last line that is in the journal
/// together with all that came of it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Run {
    pub host: String,
    /// A managed update lets this host drain its current work. A crash
    /// and a routine reconnect do not shorten the normal idle timeout.
    #[serde(default)]
    retiring: bool,
    /// Cleared durably before the first write. Older runs have no such proof.
    #[serde(default)]
    starting: bool,
    /// None on recovery. A newly launched replacement cannot retry forever.
    #[serde(skip)]
    spawned: Option<Instant>,
    /// Host timestamp of the setup request. Unrelated output cannot renew it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    setup_at: Option<Time>,
    /// Choices awaiting a numbered write from this particular host.
    /// They are saved with its cursor, never copied to a new run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending: Vec<(Ask, Answer)>,
    /// Provider RPC numbers can be revoked and reused within a turn.
    /// Only the opaque ID of this occurrence goes to any client.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    questions: BTreeMap<String, String>,
    /// Path checks are valid only for the live submission. Keep just the
    /// question and receipt until its host echoes the write.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) file_answers: BTreeMap<String, Option<talk::wire::Operation>>,
    seen: u64,
}

impl Run {
    pub fn seen(&self) -> u64 {
        self.seen
    }
}

/// The pause before the second look for a title. Every next one is twice as long.
const LOOK: Duration = Duration::from_secs(1);
/// With this pause there is no other.
const LAST_LOOK: Duration = Duration::from_secs(16);

/// How long a copy waits for its first words.
const COPIES: Time = 30 * 24 * 3_600_000;

/// Why the agent was told to end.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ending {
    /// Nobody needs it now, or it has to begin anew with other settings.
    Rest,
    /// It did not hear a stop.
    Deaf,
}

fn next_opening() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub struct Chat {
    pub kept: Kept,
    pub opening: u64,
    pub created_by: Option<(u64, u64)>,
    /// An acknowledged New may be followed by its first Send on reconnect.
    /// Keep its address without restoring an empty row in the list.
    pub restored_empty: bool,
    agent: Agent,
    bridge: Option<Box<dyn Bridge>>,
    link: Option<Link>,
    /// The host of an agent that ended: it leaves when its last line is saved.
    left: Option<(Link, u64)>,
    /// All that the host kept was heard.
    caught_up: bool,
    /// Lines given to the host that it has not numbered yet: until then the
    /// bridge does not know of them.
    flying: usize,
    goal_in_flight: bool,
    receipt: later::Receipt,
    waiting_slot: Option<u16>,
    ending: Option<Ending>,
    answers: Vec<(String, Answer)>,
    stop: Option<Stopping>,
    stop_jobs: Vec<String>,
    quiet: Option<Instant>,
    /// When to look for a title the agent wrote down, and after how long once more.
    look: Option<(Instant, Duration)>,
    /// When a line went to the agent or came from it last.
    stirred: Instant,
    /// Client numbers belong only to the current engine.
    pub ahead_client: Option<u64>,
    /// Since when it runs ahead.
    began: Instant,
    /// The large pictures of the next message, made smaller. None: they are
    /// being made.
    small: Option<Vec<(String, Option<Picture>)>>,

    /// The repository of the folder.
    pub project: String,
    pub in_repository: bool,
    checkout: String,
    branch: Option<String>,
    /// Another program has it open.
    pub live: Option<Live>,
    /// The person has written, and another program holds the conversation:
    /// since when, and when to look again.
    held: Option<(Instant, Instant)>,
    /// Where the agent writes it down.
    file: Option<PathBuf>,
    /// The items are in memory.
    loaded: bool,
    pub watchers: Vec<u64>,
    /// What the journal does not have yet.
    unsaved: bool,
    cut: Option<usize>,
    places: BTreeSet<usize>,
    /// The row the clients know.
    pub told: Option<Row>,
}

/// What a chat wants of the engine after a line.
#[derive(Default)]
pub struct Asks {
    /// Opaque question IDs whose answers the host just echoed.
    pub written: Vec<String>,
    pub offers: Option<Offers>,
    pub servers: Option<agents::Servers>,
    pub unknown: Vec<String>,
    /// The turn that the agent began for a message, and its conversation.
    pub began: Option<(String, String)>,
    pub completed: Option<[u8; 16]>,
    /// Worth saving at once, not in a second.
    pub save: bool,
}

/// How long the engine waits for an agent.
#[derive(Clone, Copy)]
pub struct Waits {
    /// For a stop to be heard.
    pub deaf: Duration,
    /// Before an agent with nothing to do is ended.
    pub idle: Duration,
    /// For another program to let go of the conversation.
    pub others: Duration,
    /// For any word after a message, before the person is told.
    pub silent: Duration,
    /// For the first message, with an agent that was started before it.
    pub ahead: Duration,
}

impl Chat {
    pub(crate) fn observable(&self) -> bool {
        self.link
            .as_ref()
            .is_some_and(crate::link::Link::observable)
    }

    pub(crate) fn monitor(&self) -> Option<crate::link::Monitor> {
        #[cfg(windows)]
        if client::wsl::current().is_some() || !self.visible() || !self.row().offers_ports() {
            return None;
        }
        self.link.as_ref()?.monitor()
    }

    pub fn new(id: String, agent: Agent, folder: String, settings: Settings) -> Self {
        let at = now();
        let settings = Self::fit(agent, settings);
        let mut chat = Self::load(Kept {
            id,
            agent: agent.id().into(),
            folder,
            settings,
            before_plan: None,
            family: Family::default(),
            created: at,
            original: None,
            pinned: 0,
            unread: false,
            name: String::new(),
            name_revision: 0,
            updated: at,
            seen: at,
            ended: Ended::No,
            line: String::new(),
            title: String::new(),
            wordless: Title::None,
            run: None,
            bridge: Value::Null,
            briefed: None,
            found: false,
            bookmark: false,
            reads: false,
            terminal: None,
            record: None,
            earlier: None,
            page: None,
            start: None,
            redo: None,
            ahead: false,
            changes: Default::default(),
            appointment: None,
            accepted_timers: Vec::new(),
            after_message: None,
            slot_order: None,
            capture: None,
            cleared: vec![],
            clear_ticket: None,
            talk: Talk::default(),
        })
        .expect("a known agent");
        chat.restored_empty = false;
        (chat.loaded, chat.unsaved) = (true, true);
        chat
    }

    /// Its agent begins now, before the first message.
    pub fn started_ahead(mut self, client: u64) -> Self {
        self.ahead_client = Some(client);
        self.kept.ahead = true;
        self
    }

    /// Since when its agent runs ahead of the first message.
    pub fn ahead(&self) -> Option<Instant> {
        self.kept.ahead.then_some(self.began)
    }

    /// The first message comes. False: this is not the agent for it.
    pub fn takes_over(&mut self, agent: &str, folder: &str, settings: &Settings) -> bool {
        let kept = &mut self.kept;
        if !kept.ahead || kept.agent != agent || kept.folder != folder {
            return false;
        }
        self.ahead_client = None;
        (kept.ahead, kept.created) = (false, now());
        (kept.updated, kept.seen) = (kept.created, kept.created);
        if kept.settings != *settings {
            self.set(settings.clone());
        }
        self.unsaved = true;
        true
    }

    /// One that has said the same as this one, up to a message or whole.
    pub fn copy(&self, id: String, before: Option<&str>) -> Result<Self, Refusal> {
        let old = &self.kept.talk;
        // The turn that goes on stays here.
        let before = before.or_else(|| old.going().map(|i| i.id.as_str()));
        // An ACP fork has no cut parameter. Only a whole, unchanged
        // conversation with one speaker can be copied by the agent.
        let whole_acp = self.agent.acp().is_some()
            && before.is_none()
            && !self.kept.changes.any()
            && self.kept.start.is_none()
            && self.live.is_none()
            && old.idle()
            && old.due().is_none()
            && self.source().is_some();
        if self.retold() && !whole_acp {
            return self.copy_part(id, before);
        }
        let start = match before {
            Some(before) => self
                .cut_at(before)?
                .map(|(of, at)| Start::copy(of, Some(at))),
            None => self
                .source()
                .map(|(of, at)| Start::copy(of.into(), at.map(Into::into))),
        };
        let (kept, talk) = (&self.kept, old.copied(before).ok_or(Refusal::NoMessage)?);
        let mut chat = Self::new(id, self.agent, kept.folder.clone(), kept.settings.clone());
        (chat.kept.name, chat.kept.title) = (kept.name.clone(), kept.title.clone());
        chat.kept.wordless = kept.wordless.clone();
        (chat.kept.start, chat.kept.talk) = (start, talk);
        chat.end();
        Ok(chat)
    }

    /// With no native cut point the local history is still complete.
    /// A later send retells this prefix in a fresh session.
    pub(crate) fn rewind_copy(&self, id: String, boundary: &str) -> Result<Self, Refusal> {
        match self.copy(id.clone(), Some(boundary)) {
            Err(Refusal::NoReturn) => self.copy_part(id, Some(boundary)),
            result => result,
        }
    }

    /// What the agent has of what is said here: a conversation of its own, and
    /// where that one is cut.
    fn source(&self) -> Option<(&str, Option<&str>)> {
        let session = self.kept.talk.session.as_deref();
        match &self.kept.start {
            Some(Start::Copy { of, at, .. }) => Some((of, at.as_deref())),
            Some(Start::Cut(at)) => Some((session?, Some(at))),
            Some(Start::Retell) => None,
            None => session
                .filter(|_| self.kept.talk.heard() || self.kept.found)
                .map(|s| (s, None)),
        }
    }

    /// Where the agent's conversation is cut for a message and all after it to
    /// be gone. None: nothing was said before it.
    fn cut_at(&self, message: &str) -> Result<Option<(String, String)>, Refusal> {
        let talk = &self.kept.talk;
        let Some(Body::User(said)) = talk.item(message).map(|i| &i.body) else {
            return Err(Refusal::NoMessage);
        };
        if said.mid {
            return Err(Refusal::Midway);
        }
        if !talk.has_before(message) {
            return Ok(None);
        }
        let cut = || {
            let (of, _) = self.source()?;
            let at = self.agent.cut(of, said.turn.as_deref()?)?;
            Some((of.to_owned(), at))
        };
        cut().map(Some).ok_or(Refusal::NoReturn)
    }

    /// Goes back to a message and says this instead of it.
    pub fn rewrite(&mut self, instead: String, message: Message) -> Result<(), Refusal> {
        if self.kept.terminal.is_some() {
            return Err(Refusal::InTerminal);
        }
        if self.live.is_some() {
            return Err(Refusal::InUse);
        }
        let at = if self.retold() {
            Self::check_boundary(&self.kept.talk, &instead)?;
            None
        } else {
            self.cut_at(&instead)?.map(|(_, at)| at)
        };
        self.kept.redo = Some(Redo {
            instead,
            at,
            message,
        });
        self.unsaved = true;
        Ok(())
    }

    /// Whether it has yet to be copied from this conversation of its agent.
    fn copies(&self, session: &str) -> bool {
        matches!(&self.kept.start, Some(Start::Copy { of, .. }) if of == session)
    }

    /// Whether other chats still need its conversation as it is.
    pub fn is_needed(&self, others: &BTreeMap<String, Chat>) -> bool {
        let session = self.kept.talk.session.as_deref();
        self.kept.redo.is_some() && session.is_some_and(|s| others.values().any(|c| c.copies(s)))
    }

    /// The conversation it copies has gone on with this turn.
    pub fn went_on(&mut self, session: &str, turn: &str) {
        if let Some(Start::Copy { of, at: None, till }) = &mut self.kept.start
            && of == session
            && till.is_none()
        {
            (*till, self.unsaved) = (Some(turn.to_owned()), true);
            if let Some(bridge) = &mut self.bridge {
                bridge.source_advanced(turn);
            }
        }
    }

    /// Nothing goes on any more: what was to be forgotten is. `needed`: but not
    /// by the agent, it goes on in a copy.
    fn redo(&mut self, needed: bool) {
        let Some(redo) = self.kept.redo.take() else {
            return;
        };
        if self.retold() {
            self.kept.talk.forget(&redo.instead);
            self.kept.start = None;
            self.retell_after_cut();
            self.kept.talk.queue(redo.message, true);
            self.unsaved = true;
            return;
        }
        let talk = &mut self.kept.talk;
        talk.forget(&redo.instead);
        self.kept.start = match (redo.at, self.kept.start.take()) {
            (Some(at), Some(Start::Copy { of, .. })) => Some(Start::copy(of, Some(at))),
            (Some(at), _) => match talk.session.clone().filter(|_| needed) {
                Some(of) => Some(Start::copy(of, Some(at))),
                None => Some(Start::Cut(at)),
            },
            (None, _) => {
                talk.change_session(None);
                (self.kept.found, self.kept.record, self.file) = (false, None, None);
                None
            }
        };
        talk.queue(redo.message, true);
        self.unsaved = true;
    }

    /// A copy nobody has spoken in for long, or of a conversation that is gone.
    pub fn is_stale_copy(&self) -> bool {
        let gone = |of: &str| self.agent.keeps_files() && self.agent.record(of).is_none();
        self.is_bare_copy()
            && (self.kept.created + COPIES < now() || self.source().is_some_and(|s| gone(s.0)))
    }

    /// A copy where nothing was said yet.
    pub fn is_bare_copy(&self) -> bool {
        matches!(self.kept.start, Some(Start::Copy { .. } | Start::Retell))
            && self.kept.redo.is_none()
            && self.kept.run.is_none()
            && self.kept.talk.head().queue.is_empty()
    }

    /// One that was begun elsewhere. Its record is read next.
    pub fn found(id: String, agent: Agent, folder: String, session: String, title: String) -> Self {
        let mut chat = Self::new(id, agent, folder, Settings::default());
        chat.kept.title = title;
        chat.kept.talk.session = Some(session);
        (chat.kept.found, chat.kept.reads) = (true, true);
        chat
    }

    pub fn bookmark(id: String, agent: Agent, past: &Past) -> Self {
        let mut chat = Self::found(
            id,
            agent,
            past.folder.clone(),
            past.session.clone(),
            past.title.clone(),
        );
        chat.kept.reads = false;
        chat.kept.bookmark = true;
        chat.kept.updated = past.updated;
        chat.kept.seen = past.updated;
        chat.look = None;
        chat
    }

    /// None: of an agent that this version does not know.
    pub fn load(mut kept: Kept) -> Option<Self> {
        #[cfg(windows)]
        {
            kept.folder = place::wire(std::path::Path::new(&kept.folder));
        }
        let agent = Agent::find(&kept.agent)?;
        let bridge = kept.run.as_ref().map(|_| agent.load(kept.bridge.take()));
        // A bridge of another version can't be read: its agent is ended.
        let bridge = bridge.and_then(Result::ok);
        let mut retired = agent.acp().is_some() && kept.talk.retire_plan();
        retired |= Self::restore_timer(&mut kept);
        kept.talk.update();
        let mut answers = vec![];
        if let Some(run) = &mut kept.run {
            // An older host can still be waiting for its first answer.
            for ask in &kept.talk.head().asks {
                run.questions.entry(ask.id.clone()).or_insert_with(|| {
                    retired = true;
                    id()
                });
            }
            retired |= !run.file_answers.is_empty();
            run.file_answers.clear();
            for (ask, answer) in run.pending.drain(..) {
                if bridge.is_some() && kept.talk.head().asks.contains(&ask) {
                    answers.push((ask.id, answer));
                }
            }
        }
        // The engine may have ended before the agent had thought of a title.
        let look = !kept.bookmark && kept.talk.title.is_none() && kept.talk.session.is_some();
        let place = place::locate(&kept.folder);
        Some(Self {
            opening: next_opening(),
            created_by: None,
            restored_empty: !kept.found
                && kept.start.is_none()
                && kept.redo.is_none()
                && kept.run.is_none()
                && kept.terminal.is_none()
                && kept.family.creator.is_none()
                && kept.talk.session.is_none()
                && kept.talk.turns() == 0
                && kept.clear_ticket.is_none()
                && kept.appointment.is_none()
                && kept.talk.head().queue.is_empty(),
            branch: place.branch(),
            in_repository: place.in_repository(),
            project: place.project,
            checkout: place.checkout,
            live: kept.terminal.as_ref().map(|_| Self::terminal_live()),
            held: None,
            file: None,
            kept,
            agent,
            bridge,
            link: None,
            left: None,
            caught_up: false,
            flying: 0,
            goal_in_flight: false,
            receipt: later::Receipt::default(),
            waiting_slot: None,
            ending: None,
            answers,
            stop: None,
            stop_jobs: vec![],
            quiet: None,
            look: look.then(|| (Instant::now(), LAST_LOOK)),
            stirred: Instant::now(),
            ahead_client: None,
            began: Instant::now(),
            small: Some(vec![]),
            loaded: false,
            watchers: vec![],
            unsaved: retired,
            cut: None,
            places: BTreeSet::new(),
            told: None,
        })
    }

    pub fn visible(&self) -> bool {
        self.ahead().is_none() && !self.kept.family.starting && !self.restored_empty
    }

    pub fn family(&mut self) -> &mut Family {
        self.unsaved = true;
        &mut self.kept.family
    }

    /// Both quiet ACP sessions and counted large files can serve a page
    /// directly from the journal until the first write needs the body.
    pub fn can_page(&self) -> bool {
        !self.loaded
            && (self.kept.page.is_some()
                || self.agent.acp().is_some() && self.kept.record.is_none())
            && self.kept.run.is_none()
            && !self.kept.reads
            && !self.kept.bookmark
            && self.kept.terminal.is_none()
            && self.kept.redo.is_none()
            && !self.kept.family.starting
            && self.kept.talk.quiet()
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    pub fn fill(&mut self, items: Vec<Item>) {
        self.kept.talk.load(items);
        self.kept.talk.update();
        self.loaded = true;
    }

    /// Quiet chats return to disk. A window on a large counted file
    /// already has its page and can ask the journal for another one.
    pub fn rest(&mut self) {
        if self.loaded
            && !self.kept.reads
            && !self.kept.family.starting
            && (self.watchers.is_empty() || self.kept.page.is_some())
            && self.kept.run.is_none()
            && !self.unsaved
            && self.kept.redo.is_none()
            && self.kept.talk.quiet()
        {
            self.kept.talk.load(vec![]);
            self.kept.talk.update();
            self.loaded = false;
        }
    }

    pub fn row(&self) -> Row {
        let talk = &self.kept.talk;
        // One that waits for its agent to start is at work for the person.
        let status = match talk.head().status {
            Status::Idle
                if self.waiting_slot.is_none()
                    && (talk.due().is_some() || self.kept.redo.is_some()) =>
            {
                Status::Working
            }
            status => status,
        };
        let ended = match status {
            Status::Idle => self.kept.ended,
            _ => Ended::No,
        };
        let (agent, settings, session) = self.kept.changes.original().unwrap_or((
            &self.kept.agent,
            &self.kept.settings,
            &talk.session,
        ));
        let (going, background) = job_summary(status, &talk.head().jobs);
        Row {
            chat: self.kept.id.clone(),
            others: self.kept.changes.others(),
            session: session.clone(),
            parent: self.kept.family.parent.clone(),
            handoff_from: self
                .kept
                .family
                .creator
                .clone()
                .filter(|_| self.kept.family.handoff),
            child_asks: if self.kept.family.parent.is_some() {
                self.public_questions()
            } else {
                vec![]
            },
            agent: agent.into(),
            folder: self.kept.folder.clone(),
            project: self.project.clone(),
            checkout: self.checkout.clone(),
            branch: self.branch.clone(),
            live: self.live.clone(),
            terminal: self.kept.terminal.clone(),
            idle_host: status == Status::Idle && self.kept.run.is_some() && self.observable(),
            copy: self.is_bare_copy(),
            temporary: self.kept.redo.is_none() && !self.survives_close(self.is_bare_copy()),
            reading: self.kept.reads,
            settings: settings.clone(),
            title: self.title(),
            name_revision: self.kept.name_revision,
            line: match status {
                Status::Blocked => talk.asks(),
                _ => self.kept.line.clone(),
            },
            status,
            ended,
            unread: status == Status::Idle && self.kept.unread
                || matches!(ended, Ended::Done | Ended::Broken)
                    && self.kept.updated > self.kept.seen
                    && self
                        .kept
                        .family
                        .handed_over
                        .is_none_or(|at| self.kept.updated >= at.saturating_add(120_000)),
            going,
            background,
            recipients: self.kept.changes.waiting.clone(),
            // The first Working row can precede the host's write receipt.
            // A stop from that row must still address this same turn after it.
            completion: self.completion(),
            turn: self.list_turn(),
            since: talk.head().since,
            opened: self.kept.created,
            opening: self.opening,
            original: self.kept.original,
            pinned: self.kept.pinned,
            updated: self.kept.updated,
        }
    }

    /// What the person called it, else the agent, else its first words.
    fn title(&self) -> Title {
        let kept = &self.kept;
        let given = kept.talk.title.as_deref().map(neat);
        let all = [Some(kept.name.clone()), given, Some(kept.title.clone())];
        match all.into_iter().flatten().find(|t| !t.is_empty()) {
            Some(words) => Title::Words(words),
            None => kept.wordless.clone(),
        }
    }

    /// As the search knows it.
    pub fn prior_parts(&self) -> Vec<(String, String)> {
        self.kept.changes.sessions()
    }

    pub fn ours(&self) -> Ours {
        self.kept.ours(self.kept.run.is_some())
    }

    // The record another program may have written into.

    /// Whether there is more in the record than what is known here.
    pub fn has_more(&mut self) -> bool {
        if self.kept.terminal.is_some() {
            return self.kept.reads;
        }
        if std::mem::take(&mut self.kept.bookmark) {
            self.kept.reads = true;
            self.unsaved = true;
        }
        if self.kept.reads {
            return true;
        }
        if self.kept.changes.any() || self.kept.run.is_some() || !self.kept.talk.idle() {
            return false;
        }
        let Some(knew) = self.kept.record else {
            return false;
        };
        self.kept.reads = self.record_size().is_some_and(|size| size != knew);
        self.unsaved |= self.kept.reads;
        self.kept.reads
    }

    /// The next thing is to start its agent.
    pub fn begins(&self) -> bool {
        let has_words = self.kept.talk.due().is_some() || self.kept.redo.is_some();
        self.kept.run.is_none()
            && self.kept.terminal.is_none()
            && !self.kept.reads
            && has_words
            && self.waiting_slot.is_none()
    }

    pub fn reads(&self) -> bool {
        self.kept.reads
    }

    /// Two programs at once would spoil a conversation: the other one gets a
    /// moment to let go of it. None: nobody else has it.
    pub fn wait_for(&mut self, other: Option<Live>, waits: Waits, home: &Home) -> bool {
        self.is_live(other);
        if self.live.is_none() {
            self.held = None;
            return false;
        }
        let now_ = Instant::now();
        let since = self.held.map_or(now_, |h| h.0);
        self.held = Some((since, now_ + waits.others / 12));
        if since.elapsed() >= waits.others {
            self.held = None;
            let problem = Problem {
                why: Why::InTerminal,
                text: String::new(),
            };
            self.apply(Event::Refused(problem), now(), home);
        }
        true
    }

    /// When to look whether the other one is gone.
    pub fn waits_till(&self) -> Option<Instant> {
        self.held.map(|h| h.1)
    }

    fn record_size(&mut self) -> Option<u64> {
        let session = self.kept.talk.session.as_deref()?;
        let file = self.file.take().filter(|f| f.is_file());
        self.file = file.or_else(|| self.agent.record(session));
        Some(self.file.as_ref()?.metadata().ok()?.len())
    }

    pub fn agent(&self) -> Agent {
        self.agent
    }

    /// Another program that has the conversation open, as the agent says.
    pub fn is_live(&mut self, live: Option<Live>) -> bool {
        if self.kept.terminal.is_some() {
            return false;
        }
        let live = live.filter(|_| self.kept.run.is_none());
        let is_new = self.live != live;
        self.live = live;
        is_new
    }

    /// The conversation as its record has it, in place of what was known.
    pub fn read(&mut self, told: anyhow::Result<crate::past::earlier::Record>, home: &Home) {
        if !std::mem::take(&mut self.kept.reads) {
            return;
        }
        self.unsaved = true;
        if self.kept.terminal.take().is_some() {
            self.live = None;
            self.merge_terminal(told.map(|r| (r.events, r.size)), home);
            return;
        }
        let crate::past::earlier::Record {
            events,
            size,
            earlier,
        } = match told {
            Ok(told) => told,
            Err(e) => {
                let problem = Problem {
                    why: Why::Other,
                    text: format!("{e:#}"),
                };
                return self.apply(Event::Refused(problem), now(), home);
            }
        };
        self.kept.earlier = earlier;
        self.kept.record = (size > 0).then_some(size);
        let old = std::mem::take(&mut self.kept.talk);
        (self.kept.talk.session, self.kept.talk.title) = (old.session.clone(), old.title.clone());
        self.kept.talk.previous.clone_from(&old.previous);
        let last = events.last().map(|e| e.0);
        for (at, event) in events {
            self.kept.talk.hear(filed(event, home), at);
        }
        self.kept.updated = last.unwrap_or(self.kept.updated);
        // It is before the person's eyes, or they know of it.
        self.kept.seen = self.kept.updated;
        self.end();
        for message in &old.head().queue {
            let now = message.now;
            self.kept.talk.queue(message.clone(), now);
        }
        // Reading the last turn another program wrote is not permission to
        // retry a refused send. Queueing on an idle talk promotes its head.
        if let Some(id) = old.paused_report() {
            self.kept.talk.hold_reports(id.to_owned());
        } else if !old.head().queue.is_empty() && old.due().is_none() {
            self.kept.talk.hold();
        }
        self.cut = Some(0);
        self.look = Some((Instant::now(), LAST_LOOK));
        self.look_around();
    }

    pub fn recent_only(&self) -> bool {
        self.agent.keeps_files()
            && self.kept.terminal.is_none()
            && self.kept.found
            && (self.kept.record.is_none() || self.kept.earlier.is_some())
    }

    pub fn head(&self) -> Head {
        let mut head = self.kept.talk.head().clone();
        self.for_view(&mut head);
        head
    }

    fn for_view(&self, head: &mut Head) {
        self.identify_questions(&mut head.asks);
        head.earlier = self.kept.earlier.is_some();
        head.paged = true;
        head.steers = self.session_steers();
        head.queue_paused = self.kept.talk.queue_paused();
        head.waiting_slot = self.waiting_slot;
        if self.waiting_slot.is_some() {
            for message in &mut head.queue {
                message.now = false;
            }
        }
        head.later = self.later().cloned().map(Box::new);
        head.queued_schedule = self.queued_schedule().map(str::to_owned);
        head.goal_controls = self.goal_controls();
        if head.later.is_some()
            || head.queued_schedule.is_some()
            || self.live.is_some()
            || self.kept.terminal.is_some()
        {
            head.suggestion = None;
        }
        // A message can be first in line in the journal and still have to
        // wait for the other agent's jobs. It stays editable in the tray.
        if !head.jobs.is_empty() {
            for message in &mut head.queue {
                if self.kept.changes.waiting.contains_key(&message.id) {
                    message.now = false;
                }
            }
        }
    }

    pub fn prepend(&mut self, earlier: Talk) -> usize {
        let count = self.kept.talk.prepend(earlier);
        self.kept.earlier = None;
        self.unsaved = true;
        if count > 0 {
            self.cut = Some(0);
            self.places.extend(0..self.kept.talk.items().len());
            self.end();
        }
        count
    }

    /// The branch the folder is on now.
    pub fn look_around(&mut self) {
        let place = place::locate(&self.kept.folder);
        self.branch = place.branch();
        self.in_repository = place.in_repository();
        (self.project, self.checkout) = (place.project, place.checkout);
    }

    // What the person does.

    /// Local /clear in Kit 4be42fd47fbb947aa0384ec85e7130b2439e54d1 (MIT,
    /// see THIRD-PARTY-NOTICES). Never send it to the agent or kill active work.
    pub fn clear(
        &mut self,
        turn: u64,
        session: Option<&str>,
        ticket: String,
        home: &Home,
    ) -> Result<(), Refusal> {
        if ticket.is_empty() || ticket.len() > 64 {
            return Err(Refusal::Over);
        }
        let kept = &self.kept;
        if kept.clear_ticket.as_ref() == Some(&ticket) {
            return Ok(());
        }
        if kept.terminal.is_some() {
            return Err(Refusal::InTerminal);
        }
        if self.live.is_some() {
            return Err(Refusal::InUse);
        }
        if !self.is_quiet()
            || kept.appointment.is_some()
            || !kept.talk.head().queue.is_empty()
            || kept.reads
            || kept.run.is_some() && (!self.caught_up || self.link.is_none())
            || kept.family.starting
            || kept.family.retry.is_some()
            || self.ending.is_some()
        {
            return Err(Refusal::PendingWork);
        }
        if self.list_turn() != turn || self.row().session.as_deref() != session {
            return Err(Refusal::Over);
        }
        if kept.talk.session.is_none() && kept.start.is_none() && !kept.talk.heard() {
            return Err(Refusal::EmptyConversation);
        }
        let now = now();
        self.remove();
        self.apply(Event::Cleared, now, home);
        self.kept.talk.new_speaker(None);
        self.kept.clear_ticket = Some(ticket);
        self.kept.unread = false;
        self.kept.updated = now.max(self.kept.updated.saturating_add(1));
        self.kept.seen = self.kept.updated;
        self.look = None;
        self.end();
        Ok(())
    }

    fn session_steers(&self) -> bool {
        self.agent.acp().is_some() && self.bridge.as_ref().is_some_and(|b| b.can().steer)
    }

    fn can_deliver_now(&self, message: &Message) -> bool {
        let talk = &self.kept.talk;
        talk.idle()
            || self.agent.acp().is_none()
            || talk.busy() && self.session_steers() && !message.text.trim_start().starts_with('/')
    }

    /// The same request may arrive again after a disconnect.
    pub fn send(&mut self, message: Message, now: bool) -> Result<(), Refusal> {
        if crate::wsl::message(&message).is_err() {
            return Err(Refusal::Unknown);
        }
        let now = now && self.can_deliver_now(&message);
        let talk = &mut self.kept.talk;
        let known = talk.head().queue.iter().any(|m| m.id == message.id);
        let known = known
            || self
                .kept
                .redo
                .as_ref()
                .is_some_and(|r| r.message.id == message.id);
        if known || talk.item(&message.id).is_some() || talk.compacting_request(&message.id) {
            return Ok(());
        }
        if self.kept.terminal.is_some() {
            return Err(Refusal::InTerminal);
        }
        if compacts(&message.text)
            && !self.kept.found
            && talk.idle()
            && talk.due().is_none()
            && !talk.heard()
        {
            return Err(Refusal::NothingToCompact);
        }
        if self.kept.title.is_empty() {
            match Title::of(&message) {
                Title::Words(words) => self.kept.title = words,
                wordless => self.kept.wordless = wordless,
            }
        }
        // An unaccepted steer (including the words of a refusal) may be
        // back at the front for its own turn. A new send cannot overtake
        // a turn already due. Explicit Deliver still chooses its own item.
        if now
            && talk.idle()
            && talk
                .due()
                .is_some_and(|first| !self.kept.changes.waiting.contains_key(&first.id))
        {
            talk.reserve_first();
        }
        talk.queue(message, now);
        self.unsaved = true;
        Ok(())
    }

    fn identify_questions(&self, asks: &mut Vec<Ask>) {
        let run = self.kept.run.as_ref();
        asks.retain_mut(|ask| {
            let Some(token) = run.and_then(|r| r.questions.get(&ask.id)) else {
                return false;
            };
            ask.id.clone_from(token);
            true
        });
    }

    pub fn public_questions(&self) -> Vec<Ask> {
        let mut asks = self.kept.talk.head().asks.clone();
        self.identify_questions(&mut asks);
        asks
    }

    fn provider_id(&self, token: &str) -> Option<String> {
        self.kept
            .run
            .as_ref()?
            .questions
            .iter()
            .find_map(|(id, shown)| (token == shown).then(|| id.clone()))
    }

    pub fn file_pending(&self, token: &str) -> bool {
        self.kept.run.as_ref().is_some_and(|run| {
            run.file_answers.keys().any(|id| {
                run.questions.get(id).is_some_and(|shown| shown == token)
                    && self.kept.talk.head().asks.iter().any(|ask| ask.id == *id)
            })
        })
    }

    /// False: no such open question, or another window already answered.
    pub fn answer(&mut self, token: &str, answer: Answer) -> bool {
        self.provider_id(token)
            .is_some_and(|id| self.answer_provider(id, answer))
    }

    fn answer_provider(&mut self, ask: String, answer: Answer) -> bool {
        let talk = &mut self.kept.talk;
        let mut matching = talk.head().asks.iter().filter(|a| a.id == ask);
        let Some(asked) = matching.next() else {
            return false;
        };
        if matching.next().is_some() || self.answers.iter().any(|a| a.0 == ask) {
            return false;
        }
        let accepts = matches!(answer, Answer::Allow | Answer::Always);
        if matches!(asked.what, AskWhat::Plan { .. })
            && accepts
            && self.kept.settings.access == Some(Access::Plan)
        {
            self.kept.settings.access = self.kept.before_plan.take();
        }
        // One that can't be told why it may not hears it as a message.
        if let Answer::Deny(why) = &answer
            && !why.trim().is_empty()
            && self.bridge.as_ref().is_some_and(|b| !b.can().hear_why)
        {
            let message = Message {
                id: id(),
                text: why.clone(),
                ..Message::default()
            };
            talk.queue(message, true);
        }
        self.answers.push((ask, answer));
        self.unsaved = true;
        true
    }

    /// Only a live, uninterrupted turn can open a private desktop form.
    pub(crate) fn asking_host(&self) -> Option<&str> {
        if self.link.is_some()
            && self.caught_up
            && self.ending.is_none()
            && self.stop.is_none()
            && self.visible()
            && self.kept.terminal.is_none()
            && self.kept.talk.busy()
            && self.kept.talk.head().status == Status::Working
        {
            return Some(&self.kept.run.as_ref()?.host);
        }
        None
    }

    pub fn list_turn(&self) -> u64 {
        let talk = &self.kept.talk;
        talk.turns() + u64::from(talk.idle() && talk.due().is_some())
    }

    pub fn stop(&mut self, turn: u64) {
        if self.list_turn() != turn {
            return;
        }
        self.pause_later(dispatch::Paused::Interrupted);
        if self.kept.changes.urgent.take().is_some() {
            self.unsaved = true;
        }
        let talk = &mut self.kept.talk;
        if talk.busy() {
            self.stop.get_or_insert_with(|| Stopping::new(turn));
        } else if !talk.head().asks.is_empty() {
            // The main turn has ended. An interrupt has no target, but the
            // sub-agents still need individual answers to let go.
            for ask in &talk.head().asks {
                if !self.answers.iter().any(|(id, _)| id == &ask.id) {
                    self.answers
                        .push((ask.id.clone(), Answer::Deny(String::new())));
                }
            }
        } else if talk.due().is_some() {
            // If the host is already writing the prompt, its receipt will
            // begin this turn even though we have just held the queue.
            if self.flying > 0 {
                self.stop.get_or_insert_with(|| Stopping::new(turn));
            }
            talk.hold();
            // The queued request may be edited or removed after Stop. Do
            // not tear down a handoff while replay or a write is in flight.
            if self.kept.run.is_none() || self.caught_up && self.flying == 0 {
                self.restore_agent();
            }
            self.unsaved = true;
        }
    }

    /// False: it has ended.
    pub fn stop_job(&mut self, job: String) -> bool {
        let is_there = self.kept.talk.head().jobs.iter().any(|j| j.id == job);
        if is_there && !self.stop_jobs.contains(&job) {
            self.stop_jobs.push(job);
        }
        is_there
    }

    fn fit(agent: Agent, mut settings: Settings) -> Settings {
        if let Some(row) = agent.acp()
            && settings.access == Some(Access::Plan)
            && row.way("plan").is_none()
        {
            settings.access = Some(Access::Ask);
        }
        settings
    }

    pub fn set(&mut self, settings: Settings) {
        let settings = Self::fit(self.agent, settings);
        let old = self.kept.settings.access;
        if settings.access == Some(Access::Plan) && old != settings.access {
            self.kept.before_plan = old;
        }
        if self.agent == Agent::Codex && self.kept.settings != settings && self.bridge.is_some() {
            self.kept.talk.refresh();
        }
        self.kept.settings = settings;
        self.unsaved = true;
    }

    pub fn seen(&mut self) {
        if self.kept.seen < self.kept.updated || self.kept.unread {
            self.kept.seen = self.kept.updated.max(self.kept.seen);
            self.kept.unread = false;
            self.unsaved = true;
        }
    }

    /// Until it is looked at anew or goes on.
    pub fn mark_unread(&mut self) {
        if self.kept.talk.idle() {
            (self.kept.unread, self.unsaved) = (true, true);
        }
    }

    pub fn rename(&mut self, name: &str) {
        self.unsaved |= self.kept.rename(name);
    }

    pub fn pin(&mut self, on: bool) {
        if on != (self.kept.pinned > 0) {
            self.kept.pinned = if on { now() } else { 0 };
            self.unsaved = true;
        }
    }

    /// Whatever the person changes in the conversation itself.
    pub fn talk(&mut self) -> &mut Talk {
        self.unsaved = true;
        &mut self.kept.talk
    }

    // What the agent does.

    pub fn hear(&mut self, word: Word, home: &Home) -> Asks {
        let mut asks = Asks::default();
        match word {
            Word::Open(link) => {
                if self.bridge.is_none() {
                    self.ending = Some(Ending::Rest);
                    link.end();
                }
                self.link = Some(link);
            }
            Word::Now => {
                self.caught_up = true;
                if self.goal_controls().is_some() {
                    self.kept.talk.refresh();
                }
                if let Some(run) = &mut self.kept.run
                    && run.starting
                {
                    run.starting = false;
                    self.unsaved = true;
                    // Engine::settle saves before drive can write to this host.
                    asks.save = true;
                }
            }
            Word::NoStart(why) => {
                let why = match why {
                    NoStart::NoProgram => (
                        Why::NotInstalled,
                        self.agent
                            .acp()
                            .and_then(programs::installer)
                            .or_else(|| {
                                talk::wire::builtin_install_for(
                                    self.agent.id(),
                                    cfg!(windows) && client::wsl::current().is_none(),
                                )
                            })
                            .map(|recipe| {
                                format!(
                                    "{} isn't installed. To install: {recipe}",
                                    self.agent.name()
                                )
                            })
                            .unwrap_or_default(),
                    ),
                    NoStart::NoFolder => (Why::NoFolder, self.kept.folder.clone()),
                    NoStart::Other(words) => (Why::Other, words),
                };
                self.forget_host();
                let problem = Problem {
                    why: why.0,
                    text: why.1,
                };
                self.apply(Event::Refused(problem), now(), home);
                asks.save = true;
            }
            Word::Line { n, at, out, line } => {
                self.stirred = Instant::now();
                self.flying -= (out && self.caught_up && self.flying > 0) as usize;
                if self.flying == 0 {
                    self.goal_in_flight = false;
                }
                if !self.is_new(n) {
                    return asks;
                }
                let Some(bridge) = &mut self.bridge else {
                    return asks;
                };
                let Ok(line) = serde_json::from_slice(&line) else {
                    return asks;
                };
                let mut heard = Heard::default();
                let previous = bridge.pending_setup();
                if out {
                    bridge.wrote(&line, at, &mut heard);
                } else {
                    bridge.heard_in(&line, &self.kept.settings, at, &mut heard, &|path| {
                        local_file(&self.kept.folder, path)
                    });
                }
                let phase = bridge.pending_setup();
                if previous != phase
                    && let Some(run) = &mut self.kept.run
                {
                    run.setup_at = phase.map(|_| at);
                    self.unsaved = true;
                }
                if let Some(session) = heard.briefed.take() {
                    self.kept.briefed = Some((self.kept.agent.clone(), session));
                }
                if heard.retell {
                    let kept = &mut self.kept;
                    kept.changes.before = switch::retell(&kept.talk, &kept.id, 0);
                    kept.talk.new_speaker(None);
                    kept.start = None;
                }
                if let Some(access) = heard.access {
                    self.set(Settings {
                        access: Some(access),
                        ..self.kept.settings.clone()
                    });
                }
                if let Some(model) = heard.model {
                    self.kept.settings.model = Some(model);
                    self.kept.settings.effort = None;
                    self.unsaved = true;
                }
                asks.offers = heard.offers;
                asks.servers = heard.servers;
                let before = self.kept.talk.head().status;
                for event in heard.events {
                    // Incoming cancellation also withdraws the question.
                    // Only a numbered outgoing line confirms delivery.
                    if out
                        && let Event::Unasked { id } = &event
                        && let Some(run) = &self.kept.run
                        && run.file_answers.contains_key(id)
                        && let Some(token) = run.questions.get(id)
                    {
                        asks.written.push(token.clone());
                    }
                    if heard.confirmed_end && matches!(event, Event::Ended(End::Done)) {
                        asks.completed = self.completion();
                    }
                    // A second permission need not change the Blocked status.
                    asks.save |= matches!(event, Event::Asked(_) | Event::Unasked { .. });
                    match event {
                        Event::Unknown(what) => asks.unknown.push(what),
                        Event::Taken {
                            ref id,
                            turn: Some(ref turn),
                        } => {
                            let (id, turn) = (id.clone(), turn.clone());
                            // A copy has not told the name of its own yet, and
                            // nobody can have copied it.
                            let is_new = matches!(self.kept.start, Some(Start::Copy { .. }));
                            self.apply(event, at, home);
                            let talk = &self.kept.talk;
                            let own = talk.item(&id).is_some_and(
                                |i| matches!(&i.body, Body::User(s) if s.turn.is_some()),
                            );
                            let session = talk.session.clone().filter(|_| own && !is_new);
                            asks.began = session.map(|s| (s, turn));
                        }
                        event => self.apply(event, at, home),
                    }
                }
                asks.save |= heard.retell || self.kept.talk.head().status != before;
            }
            Word::Gone { n, at, words } => {
                if self.is_new(n) {
                    self.left = self.link.take().map(|link| (link, n));
                    self.gone(Why::Gone, words, at, home);
                }
                asks.save = true;
            }
            Word::Missing
                if self
                    .kept
                    .run
                    .as_ref()
                    .is_some_and(|run| run.starting && run.seen == 0) =>
            {
                // The old engine never reached the first write. Preserve the
                // opening and its exact message for a fresh host.
                self.forget_host();
                asks.save = true;
            }
            Word::Missing | Word::Lost => {
                if self.kept.family.owes && self.kept.talk.busy() && !self.caught_up {
                    self.family().interrupted = true;
                }
                if let Some(run) = &self.kept.run {
                    let why = if run.spawned.is_none() && !self.caught_up {
                        Why::Restarted
                    } else {
                        Why::Gone
                    };
                    self.gone(why, String::new(), now(), home);
                }
                asks.save = true;
            }
        }
        asks
    }

    /// Whether a line of the host was not heard before; now it was.
    fn is_new(&mut self, n: u64) -> bool {
        let Some(run) = self.kept.run.as_mut().filter(|r| r.seen < n) else {
            return false;
        };
        run.seen = n;
        self.unsaved = true;
        true
    }

    fn apply(&mut self, event: Event, at: Time, home: &Home) {
        let mut event = filed(event, home);
        if matches!(&event,Event::Title(name) if self.kept.talk.title.as_ref()!=Some(name)) {
            self.kept.name_revision = self.kept.name_revision.saturating_add(1);
        }
        if let Event::Refused(fault) | Event::Ended(End::Broken(fault)) = &mut event
            && fault.why == Why::LoggedOut
        {
            let agent = self.agent.id();
            let command = self
                .agent
                .acp()
                .map(|row| {
                    std::iter::once(row.bin)
                        .chain(row.login.iter().copied())
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .or_else(|| talk::wire::builtin_login(agent));
            if let Some(command) = command {
                fault.why = Why::SignIn {
                    agent: agent.into(),
                    name: self.agent.name().into(),
                    command: command.join(" "),
                    interactive: command.len() == 1,
                };
                fault.text.clear();
            }
        }
        self.note_receipt(&event);
        let mark = self.passing_event(&event);
        match &event {
            // A cancellation and a different question can share an RPC
            // number in the same batch, before the next drive.
            Event::Unasked { id: rpc } | Event::Asked(Ask { id: rpc, .. }) => {
                self.answers.retain(|a| a.0 != *rpc);
                if let Some(run) = &mut self.kept.run {
                    run.file_answers.remove(rpc);
                    if matches!(event, Event::Asked(_)) {
                        run.questions.insert(rpc.clone(), id());
                    } else {
                        run.questions.remove(rpc);
                    }
                }
            }
            Event::Refused(_) => self.failed_delivery(at),
            Event::Sent(_) | Event::Steered(_) => self.kept.family.retry = None,
            Event::Cleared => {
                // A queued switch is still the person's request. Its agent
                // must start fresh, without the pre-clear session or summary.
                let kept = &mut self.kept;
                kept.cleared.extend(kept.changes.sessions());
                if let Some(session) = &kept.talk.session {
                    kept.cleared.push((kept.agent.clone(), session.clone()));
                }
                kept.cleared.sort_unstable();
                kept.cleared.dedup();
                kept.changes = kept.changes.fresh();
                kept.start = None;
                kept.redo = None;
                kept.briefed = None;
                kept.record = None;
                kept.earlier = None;
                kept.found = false;
                kept.reads = false;
                self.file = None;
            }
            _ => {}
        }
        // A command may have gone to another branch.
        if matches!(event, Event::StepEnded { .. } | Event::Ended(_)) {
            self.look_around();
        }
        if matches!(event, Event::Ended(_)) {
            self.look = Some((Instant::now(), LOOK));
        }
        if matches!(event, Event::Taken { .. }) {
            self.kept.start = None;
        }
        // The new words are not lost with the way back.
        if matches!(event, Event::Refused(_))
            && let Some(redo) = self.kept.redo.take()
        {
            self.kept.talk.queue(redo.message, true);
        }
        if matches!(
            event,
            Event::Ended(End::Stopped | End::Broken(_)) | Event::Refused(_)
        ) {
            self.pause_later(dispatch::Paused::Interrupted);
        }
        let broken = matches!(event, Event::Ended(End::Broken(_)));
        let marks = matches!(
            event,
            Event::Sent(_)
                | Event::Steered(_)
                | Event::Compacting { .. }
                | Event::Ended(_)
                | Event::Refused(_)
        );
        self.kept.talk.hear(event, at);
        if broken {
            self.pass_after_break();
        }
        if let Some((id, old)) = mark {
            self.kept.talk.mark_agent(&id, old, self.kept.agent.clone());
        }
        self.unsaved = true;
        if marks {
            self.kept.unread = false;
            // Two ends in one millisecond are two all the same.
            self.kept.updated = at.max(self.kept.seen + 1);
            self.end();
        }
    }

    /// The words and the mark of the row, which outlive the items in memory.
    fn end(&mut self) {
        (self.kept.line, self.kept.ended) = (self.kept.talk.line(), self.kept.talk.ended());
    }

    fn gone(&mut self, why: Why, words: String, at: Time, home: &Home) {
        let words = if self.agent.acp().is_some() {
            let last = words
                .lines()
                .rev()
                .map(str::trim)
                .find(|line| line.chars().any(char::is_alphabetic))
                .unwrap_or_default();
            if last.chars().nth(300).is_some() {
                clip(last, 299)
            } else {
                last.to_owned()
            }
        } else {
            words
        };
        let ending = self.ending;
        if ending == Some(Ending::Deaf) && self.kept.talk.busy() {
            self.apply(Event::Ended(End::Stopped), at, home);
        }
        let busy = self.kept.talk.busy();
        // Ending::Rest is local to the engine that asked the old host
        // to leave. The journal still identifies the next recipient.
        let handing_over = self.kept.talk.idle() && self.passing();
        self.apply(
            Event::Gone(Problem {
                why: why.clone(),
                text: words.clone(),
            }),
            at,
            home,
        );
        if busy {
            self.kept.updated = at.max(self.kept.seen + 1);
        }
        self.end();
        // Without a word of the person it would be started, and end, over and over.
        if ending.is_none() && !handing_over && self.kept.talk.due().is_some() {
            if busy {
                self.kept.talk.hold();
            } else {
                let problem = Problem { why, text: words };
                self.apply(Event::Refused(problem), at, home);
            }
        }
        if busy {
            self.pass_after_break();
        }
        self.forget_host();
    }

    fn forget_host(&mut self) {
        if self.agent == Agent::Codex && self.bridge.is_some() {
            self.kept.talk.refresh();
        }
        self.receipt = later::Receipt::default();
        (self.kept.run, self.bridge, self.link) = (None, None, None);
        (self.caught_up, self.flying, self.ending) = (false, 0, None);
        self.goal_in_flight = false;
        self.answers.clear();
        self.stop_jobs.clear();
        (self.stop, self.quiet) = (None, None);
        // What it wrote was heard, too.
        if self.kept.talk.session.is_some() {
            self.kept.record = self.record_size();
        }
        self.unsaved = true;
    }

    pub fn set_capture(&mut self, capture: Option<crate::review::Capture>) {
        self.kept.capture = capture;
        self.unsaved = true;
    }

    pub fn checkout(&self) -> &str {
        &self.checkout
    }

    /// Rewriting the last message can enqueue a new turn with the same
    /// number. Decide on its baseline after finishing any earlier capture.
    pub fn prepare_drive(&mut self, needed: bool) -> bool {
        if self.waiting_slot.is_some() {
            return false;
        }
        if self.kept.run.is_none() && !self.kept.reads && self.kept.terminal.is_none() {
            self.redo(needed);
        }
        true
    }

    /// Gives the agent what it should hear now. A chat that needs an agent and
    /// has none gets one: the caller saves the chat, then starts the host.
    pub fn drive(
        &mut self,
        home: &Home,
        check_delivery: impl FnOnce(Delivery<'_>) -> Option<Vec<Picture>>,
    ) -> Option<(String, Spec)> {
        if self.kept.reads || self.kept.terminal.is_some() {
            return None;
        }
        let talk = &self.kept.talk;
        if self.kept.run.is_none() {
            let due = talk.due().filter(|_| self.waiting_slot.is_none());
            if let Some(message) = due
                && let Some(p) = &self.kept.appointment
                && p.guards(&message.id)
                && check_delivery(p.delivery(message, false)).is_none()
            {
                return None;
            }
            return match due {
                Some(_) => self.begin(home),
                None if self.kept.ahead => self.begin(home),
                None => None,
            };
        }
        let (Some(link), Some(bridge)) = (&self.link, &self.bridge) else {
            return None;
        };
        if !self.caught_up || self.flying > 0 || self.ending.is_some() {
            return None;
        }
        let head = talk.head();
        self.answers
            .retain(|a| head.asks.iter().any(|ask| ask.id == a.0));
        self.stop_jobs
            .retain(|j| head.jobs.iter().any(|job| job.id == *j));
        let goes_back = self.kept.redo.is_some();
        if self.stop.as_ref().is_some_and(|s| s.turn != talk.turns()) {
            self.stop = None;
        }
        match talk.busy() {
            true if goes_back => _ = self.stop.get_or_insert_with(|| Stopping::new(talk.turns())),
            true => {}
            false => self.stop = None,
        }
        if talk.idle() && bridge.receipt_due().is_some() {
            // A late steering answer still owns the bridge, even if a
            // switch or a settings change is waiting for the end of the turn.
            return None;
        }
        let passing = self.passing();
        if passing && talk.idle() && head.jobs.is_empty()
            || goes_back && !talk.busy()
            || (bridge.stuck() || bridge.needs_restart(&self.kept.settings))
                && talk.idle()
                && head.jobs.is_empty()
        {
            self.ending = Some(Ending::Rest);
            self.leave(link);
            return None;
        }
        let message = talk
            .due()
            .filter(|_| self.waiting_slot.is_none() && !goes_back && !passing);
        let small = self.small.as_deref();
        // A scheduled prompt never uses the ordinary by-path image cache.
        // While verification is pending, the bridge may still send setup,
        // approvals and stops independently.
        let mut verified = None;
        let message = match (message, &mut self.kept.appointment, &self.kept.run) {
            (Some(m), Some(p), Some(run)) if p.guards(&m.id) => {
                verified = p.verify_write(
                    m,
                    run,
                    bridge.pending_setup().is_some(),
                    self.agent.takes_pictures(),
                    check_delivery,
                );
                verified.as_ref().map(|_| m)
            }
            _ => message.filter(|_| small.is_some()),
        };
        // Read pixels on Windows. LocalImage and the text the CLI receives
        // must instead name those same files in the selected Linux.
        let translated = match message.map(crate::wsl::message).transpose() {
            Ok(value) => value,
            Err(why) => {
                self.apply(
                    Event::Refused(Problem {
                        why: Why::Other,
                        text: why.to_string(),
                    }),
                    now(),
                    home,
                );
                return None;
            }
        };
        let want = Want {
            settings: self.kept.settings.clone(),
            message: translated.as_deref(),
            mid: talk.busy(),
            before: self
                .kept
                .changes
                .before
                .as_deref()
                .filter(|_| message.is_some()),
            pictures: verified.unwrap_or_else(|| {
                message
                    .filter(|_| self.agent.takes_pictures())
                    .map(|m| pictures(m, small.unwrap_or_default()))
                    .unwrap_or_default()
            }),
            answers: &self.answers,
            stop: self.stop.is_some(),
            stop_jobs: &self.stop_jobs,
            offers_only: false,
            draft: self.kept.ahead,
        };
        for line in bridge.next(&want) {
            link.write(line.to_string().as_bytes());
            self.flying += 1;
        }
        None
    }

    fn begin(&mut self, home: &Home) -> Option<(String, Spec)> {
        let folder = match crate::wsl::folder(&self.kept.folder) {
            Ok(value) => value.into_owned(),
            Err(why) => {
                self.apply(
                    Event::Refused(Problem {
                        why: Why::NoFolder,
                        text: why.to_string(),
                    }),
                    now(),
                    home,
                );
                return None;
            }
        };
        if let Some(row) = self.agent.acp()
            && row.access(self.kept.settings.access).is_none()
        {
            self.apply(
                Event::Refused(Problem {
                    why: Why::Other,
                    text: format!(
                        "{} cannot ask before every change. Choose another access mode.",
                        row.name
                    ),
                }),
                now(),
                home,
            );
            return None;
        }
        if self.agent.acp().is_some()
            && matches!(&self.kept.start, Some(Start::Copy { till: Some(_), .. }))
        {
            self.retell_after_cut();
            self.kept.start = Some(Start::Retell);
        }
        if let Some(Start::Copy { of, at, till }) = &mut self.kept.start
            && let Some(turn) = till
        {
            *at = self.agent.cut(of, turn);
            if at.is_none() {
                let problem = Problem {
                    why: Why::NoReturn,
                    text: String::new(),
                };
                self.apply(Event::Refused(problem), now(), home);
                return None;
            }
            *till = None;
        }
        let talk = &self.kept.talk;
        let begin = match (self.source(), &self.kept.start) {
            (Some((of, at)), Some(Start::Copy { .. })) => Begin::Copy {
                from: of.to_owned(),
                session: id(),
                at: at.map(str::to_owned),
            },
            (Some((session, at)), _) => Begin::Resume {
                session: session.to_owned(),
                at: at.map(str::to_owned),
            },
            _ => Begin::New(id()),
        };
        let (mut program, mut bridge) = self.agent.begin(
            &begin,
            &self.kept.settings,
            &folder,
            talk.head().tasks.clone(),
        );
        let previous = self
            .kept
            .briefed
            .as_ref()
            .filter(|(agent, _)| agent == &self.kept.agent)
            .map(|(_, session)| session.as_str());
        crate::kit::guides::attach(home, self.agent, &mut program, &mut *bridge, previous);
        let host = id()[..8].to_owned();
        self.bridge = Some(bridge);
        self.kept.run = Some(Run {
            host: host.clone(),
            retiring: false,
            spawned: Some(Instant::now()),
            setup_at: None,
            starting: true,
            pending: vec![],
            questions: BTreeMap::new(),
            file_answers: BTreeMap::new(),
            seen: 0,
        });
        self.unsaved = true;
        let mut spec = Spec {
            program: programs::executable(&program.name),
            args: program.args,
            env: program.env,
            folder: self.kept.folder.clone(),
        };
        crate::kit::environment(home, &self.kept.id, &mut spec);
        Some((host, spec))
    }

    /// Pictures of the next message that have to be made smaller. They are told
    /// once: the message waits for [`Chat::shrunk`].
    pub fn shrinks(&mut self) -> Option<Vec<String>> {
        let small = self.small.as_mut()?;
        let due = self.kept.talk.due().filter(|_| self.waiting_slot.is_none());
        let Some(due) = due.filter(|m| {
            self.agent.takes_pictures()
                && !self
                    .kept
                    .appointment
                    .as_ref()
                    .is_some_and(|p| p.guards(&m.id))
        }) else {
            small.clear();
            return None;
        };
        small.retain(|s| due.files.contains(&s.0));
        let is_new = |f: &String| !small.iter().any(|s| s.0 == *f);
        // The queue may have changed while we worked. Replace the whole
        // batch together so two overlapping batches cannot alternate forever.
        let large: Vec<String> = due
            .files
            .iter()
            .filter(|f| is_picture(f) && shrink::is_large(f))
            .cloned()
            .collect();
        if !large.iter().any(is_new) {
            return None;
        }
        self.small = None;
        Some(large)
    }

    pub fn shrunk(&mut self, small: Vec<(String, Option<Picture>)>) {
        self.small = Some(small);
    }

    /// Connecting to a socket does not prove a host is serving it. Only a
    /// run saved before the very first write is safe to replace on timeout.
    pub fn host_deadline(&self, cap: Duration) -> Option<Instant> {
        let run = self.kept.run.as_ref()?;
        (run.starting && run.seen == 0)
            .then(|| run.spawned.unwrap_or(self.stirred) + cap.min(Duration::from_secs(8)))
    }

    pub fn abandon_start(&mut self, home: &Home) {
        let retry = self
            .kept
            .run
            .as_ref()
            .is_some_and(|run| run.spawned.is_none());
        if let Some(link) = self.link.take() {
            link.abandon();
        }
        self.forget_host();
        if !retry {
            self.setup_failed(home);
        }
    }

    /// Wait for host replay before making a decision. A reply received while
    /// the engine was down may already be buffered behind the greeting.
    pub fn setup_left(&mut self, cap: Duration) -> Option<(agents::Setup, Duration)> {
        let phase = self.bridge.as_ref()?.pending_setup()?;
        if !self.caught_up
            || self.link.is_none()
            || self.ending.is_some()
            || self.stop.is_some()
            || self.kept.talk.busy() && phase != agents::Setup::Receipt
            || !self.kept.talk.head().asks.is_empty()
        {
            return None;
        }
        let limit = match (self.agent, phase) {
            (Agent::Codex, agents::Setup::Greeting) => 10,
            (Agent::Codex, agents::Setup::Session) | (_, agents::Setup::Receipt) => 60,
            (_, agents::Setup::Greeting) => 45,
            (_, agents::Setup::Session) => 90,
        };
        let started = self.kept.run.as_mut()?.setup_at.get_or_insert_with(now);
        let elapsed = Duration::from_millis(now().saturating_sub(*started));
        Some((
            phase,
            cap.min(Duration::from_secs(limit)).saturating_sub(elapsed),
        ))
    }

    pub fn setup_failed(&mut self, home: &Home) {
        let text = if self.agent == Agent::Codex {
            "Codex didn't answer"
        } else {
            "The agent didn't answer"
        };
        let problem = Problem {
            why: Why::Other,
            text: text.into(),
        };
        // A written turn may have reached the agent. Leave it in the feed
        // as uncertain and hold the queue, including any urgent messages.
        let event = if self.kept.talk.busy() {
            Event::Gone(problem)
        } else {
            Event::Refused(problem)
        };
        self.apply(event, now(), home);
        // Ignore late protocol lines even across a restart. Loading a run
        // without a bridge tells the host to end before another one starts.
        if self.bridge.take().is_some()
            && let Some(link) = &self.link
        {
            self.ending = Some(Ending::Rest);
            link.end();
        }
    }

    /// Give a recorded response precedence over time spent disconnected.
    pub fn reply_left(&self) -> Option<Duration> {
        if !self.caught_up || self.link.is_none() || self.ending.is_some() {
            return None;
        }
        let due = self.bridge.as_ref()?.reply_by()?;
        Some(Duration::from_millis(due.saturating_sub(now()).min(20_000)))
    }

    pub fn expire_replies(&mut self, home: &Home) {
        let mut heard = Heard::default();
        if let Some(bridge) = &mut self.bridge {
            bridge.expire_replies(now(), &mut heard);
        }
        for event in heard.events {
            self.apply(event, now(), home);
        }
        self.unsaved = true;
    }

    /// When it is worth telling that the agent says nothing at all.
    pub fn silent_at(&self, waits: Waits) -> Option<Instant> {
        let waits_for_it = self.link.is_some() && self.ending.is_none() && self.stop.is_none();
        (waits_for_it && self.kept.talk.is_unheard()).then(|| self.stirred + waits.silent)
    }

    pub fn is_silent(&mut self) {
        self.kept.talk.hear(Event::Held(Hold::Silent), now());
        self.unsaved = true;
    }

    /// Reads the title the agent wrote down. It makes one up beside its work,
    /// so after a short first turn there is none yet. True: it is a new one.
    pub fn look(&mut self) -> bool {
        let Some((_, pause)) = self.look.take_if(|(at, _)| *at <= Instant::now()) else {
            return false;
        };
        let talk = &mut self.kept.talk;
        let found = talk.session.as_deref().and_then(|s| self.agent.title(s));
        if found.is_none() && talk.title.is_none() && pause < LAST_LOOK {
            self.look = Some((Instant::now() + pause, pause * 2));
        }
        let is_new = found.is_some() && found != talk.title;
        if is_new {
            self.kept.name_revision = self.kept.name_revision.saturating_add(1);
            (talk.title, self.unsaved) = (found, true);
        }
        is_new
    }

    pub fn looks_at(&self) -> Option<Instant> {
        self.look.map(|l| l.0)
    }

    /// What is due by the clock, and when to look again.
    fn failed_delivery(&mut self, at: Time) {
        let Some(m) = self.kept.talk.due().filter(|m| m.id.starts_with("reply/")) else {
            return;
        };
        let attempts = self
            .kept
            .family
            .retry
            .as_ref()
            .filter(|r| r.message == m.id)
            .map_or(0, |r| r.attempts);
        let due = [15_000, 60_000, 300_000]
            .get(attempts)
            .map(|delay| at + delay);
        self.kept.family.retry = due.map(|due| Retry {
            message: m.id.clone(),
            attempts: attempts + 1,
            due: Some(due),
        });
    }

    pub fn retry_at(&self) -> Option<Time> {
        self.kept.family.retry.as_ref()?.due
    }

    pub fn retry_delivery(&mut self) {
        let Some(mut retry) = self.kept.family.retry.take() else {
            return;
        };
        self.unsaved = true;
        if !self.kept.talk.idle()
            || self.kept.talk.due().is_some()
            || self.kept.talk.paused_report().is_some()
        {
            return;
        }
        if let Some(message) = self.kept.talk.unqueue(&retry.message) {
            retry.due = None;
            self.kept.family.retry = Some(retry);
            self.kept.talk.queue(message, true);
        }
    }

    pub fn busy_for_update(&self) -> bool {
        !self.is_quiet()
            || !self.kept.talk.head().asks.is_empty()
            || !self.kept.changes.waiting.is_empty()
            || self.kept.terminal.is_some()
            || self.retry_at().is_some()
    }

    pub fn retire_after_update(&mut self) {
        if let Some(run) = &mut self.kept.run {
            run.retiring = true;
            self.unsaved = true;
        }
    }

    pub fn clock(&mut self, waits: Waits) -> Option<Instant> {
        let (link, now) = (self.link.as_ref()?, Instant::now());
        if self.ending.is_some() || self.kept.run.is_none() {
            return None;
        }
        let talk = &self.kept.talk;
        if self.flying == 0
            && self
                .stop
                .as_ref()
                .is_some_and(|s| s.turn != talk.turns() || !talk.busy())
        {
            self.stop = None;
        }
        if let Some(stop) = &mut self.stop {
            let till = stop.began + waits.deaf;
            if self.agent.acp().is_some()
                && let Some(at) = stop.next(till)
            {
                if at > now {
                    return Some(at);
                }
                // A suspended machine can wake past several deadlines. Only
                // one cancellation is useful then, and none for the next turn.
                stop.skip_elapsed(now);
                if self.caught_up
                    && self.flying == 0
                    && let Some(cancel) = self.bridge.as_ref().and_then(|b| b.repeat_cancel())
                {
                    link.write(cancel.to_string().as_bytes());
                    self.flying += 1;
                    if now >= till {
                        // Let the last line reach the agent before ending its host.
                        stop.grace = Some(now + Duration::from_millis(150));
                    }
                }
                if let Some(at) = stop.next(till) {
                    return Some(at);
                }
            }
            let deadline = stop.grace.unwrap_or(till);
            if deadline > now {
                return Some(deadline);
            }
            self.ending = Some(Ending::Deaf);
            link.end();
            return None;
        }
        let retiring = self.kept.run.as_ref().is_some_and(|run| run.retiring);
        // A user-held draft after Stop has no work due. Leave it in
        // the journal and allow the previous host to retire.
        let working = if retiring {
            self.busy_for_update()
        } else {
            !self.is_quiet() || self.waiting_slot.is_none() && !talk.head().queue.is_empty()
        };
        if !self.caught_up || working || !talk.head().asks.is_empty() || self.kept.ahead {
            self.quiet = None;
            return None;
        }
        // Leave time for a final tool event or a child completing its report.
        let idle = if retiring {
            waits.idle.min(Duration::from_secs(2))
        } else {
            waits.idle
        };
        let till = *self.quiet.get_or_insert(now) + idle;
        if till > now {
            return Some(till);
        }
        self.release_idle_agent();
        None
    }

    /// Only called after clock has excluded live work and before the
    /// next input. Keep the link until the old agent relinquishes its session.
    pub fn ready_since(&self) -> Option<Instant> {
        if self.ending.is_some() || self.stop.is_some() || self.link.is_none() {
            return None;
        }
        self.quiet
    }

    pub fn release_idle_agent(&mut self) {
        if let Some(link) = &self.link {
            self.ending = Some(Ending::Rest);
            self.leave(link);
        }
    }

    fn leave(&self, link: &Link) {
        let last = self
            .bridge
            .as_ref()
            .map(|bridge| bridge.leave())
            .unwrap_or_default();
        if last.is_empty() {
            return link.end();
        }
        for line in last {
            link.write(line.to_string().as_bytes());
        }
        link.drain();
    }

    /// Nothing goes on here that the engine has to stay for.
    pub fn is_quiet(&self) -> bool {
        self.quiet_except_for_queue()
            && self.flying == 0
            && (self.waiting_slot.is_some() || self.kept.talk.due().is_none())
    }

    pub fn can_close(&self) -> bool {
        self.kept.talk.due().is_none() && self.quiet_except_for_queue()
    }

    fn quiet_except_for_queue(&self) -> bool {
        self.kept.talk.idle()
            && self.kept.talk.head().jobs.is_empty()
            && self
                .goal_controls()
                .is_none_or(|c| c.access != goal::Access::Pending)
            && self.kept.redo.is_none()
            && self
                .bridge
                .as_ref()
                .is_none_or(|b| b.receipt_due().is_none())
    }

    /// An explicit stop keeps pending messages for the person, even if a
    /// turn ended successfully just as the host was being stopped.
    pub fn hold_for_shutdown(&mut self) -> bool {
        if self.kept.terminal.is_some() {
            return false;
        }
        let queued = self.kept.redo.is_some() || !self.kept.talk.head().queue.is_empty();
        self.unsaved |= self.kept.family.retry.take().is_some();
        if let Some(redo) = self.kept.redo.take() {
            self.talk().queue(redo.message, false);
        }
        if queued {
            self.talk().hold();
        }
        queued
    }

    /// Keep the link until the final lines and the host exit are durable.
    pub fn end_for_shutdown(&mut self) {
        if self.ending.is_none()
            && let Some(link) = &self.link
        {
            self.ending = Some(Ending::Deaf);
            self.leave(link);
        }
    }

    /// The engine ends, and nobody needs this agent.
    pub fn let_go(&mut self) {
        if self.is_quiet() {
            self.remove();
        }
    }

    /// Only a fully caught-up idle agent can wait for an immediate undo.
    pub fn pause_close(&mut self) -> bool {
        if !self.is_quiet()
            || !self.caught_up
            || self.link.is_none()
            || self.ending.is_some()
            || self.stop.is_some()
            || self.kept.reads
            || self.kept.terminal.is_some()
            || self.kept.talk.items().is_empty()
            || !self.kept.talk.head().queue.is_empty()
            || self.is_bare_copy()
        {
            return false;
        }
        self.kept.family.retry = None;
        self.watchers.clear();
        self.talk().hold();
        self.pin(false);
        true
    }

    /// The agent ends, and whatever it says at the end nobody wants to hear.
    fn remove(&mut self) {
        if let Some(link) = self.link.take() {
            if self.ending.is_none() {
                self.leave(&link);
            }
            link.ack(u64::MAX);
            self.forget_host();
        }
    }

    /// The person is done with it: what goes on is stopped, the queue waits.
    /// False: nothing was ever said here.
    pub fn close(&mut self, home: &Home) -> bool {
        self.set_capacity_wait(None);
        self.pause_later(dispatch::Paused::Interrupted);
        self.kept.family.retry = None;
        let is_bare = self.is_bare_copy();
        if let Some(redo) = self.kept.redo.take() {
            self.kept.talk.queue(redo.message, false);
        }
        self.remove();
        if !self.kept.talk.quiet() {
            self.ending = Some(Ending::Deaf);
            self.gone(Why::Gone, String::new(), now(), home);
        }
        self.forget_host();
        self.kept.talk.hold();
        self.pin(false);
        self.survives_close(is_bare)
    }

    fn survives_close(&self, is_bare: bool) -> bool {
        let talk = &self.kept.talk;
        self.kept.appointment.is_some()
            || !is_bare
                && (!talk.items().is_empty() || !talk.head().queue.is_empty() || self.kept.bookmark)
    }

    /// Back in the list, on top.
    pub fn reopened(&mut self) {
        self.shown_at(now());
    }

    /// A terminal supplies its own position in the list. That time need
    /// not be unique, even for the same name and folder.
    pub fn shown_at(&mut self, at: Time) {
        self.opening = next_opening();
        self.created_by = None;
        self.kept.original.get_or_insert(self.kept.created);
        (self.kept.created, self.unsaved) = (at, true);
    }

    // For views and the journal.

    pub fn update(&mut self) -> Update {
        let mut update = self.kept.talk.update();
        if let Some(head) = &mut update.head {
            self.for_view(head);
        }
        if let Some(cut) = update.cut {
            self.cut = Some(self.cut.map_or(cut, |c| c.min(cut)));
        }
        self.places.extend(update.items.iter().map(|i| i.0));
        self.places.extend(update.grown.iter().map(|g| g.place));
        self.unsaved |= !update.is_empty();
        update
    }

    pub fn is_unsaved(&self) -> bool {
        self.unsaved
    }

    /// After [`Chat::update`], so that nothing is left out.
    pub fn save(&mut self, to: &crate::journal::Writer) -> anyhow::Result<()> {
        if !self.kept.accepted_timers.is_empty() {
            self.expire_timers(now());
        }
        let id = self.kept.id.clone();
        self.kept.bridge = self.bridge.as_ref().map_or(Value::Null, |b| b.save());
        if let Some(run) = &mut self.kept.run {
            let asks = &self.kept.talk.head().asks;
            run.questions
                .retain(|id, _| asks.iter().any(|ask| ask.id == *id));
            run.pending = self
                .answers
                .iter()
                .filter_map(|(id, answer)| {
                    if run.file_answers.contains_key(id) {
                        return None;
                    }
                    let ask = asks.iter().find(|ask| ask.id == *id)?;
                    Some((ask.clone(), answer.clone()))
                })
                .collect();
        }
        let items = self.kept.talk.items();
        if self.loaded {
            self.kept.page = (self.kept.found
                && self.kept.earlier.is_none()
                && self
                    .kept
                    .record
                    .is_some_and(|n| n > crate::past::earlier::TAIL))
            .then(|| crate::engine::begins(items));
        }
        to.chat(&id, &self.kept)?;
        if let Some(cut) = self.cut {
            to.cut(&id, cut)?;
        }
        for (place, item) in self.places.iter().filter_map(|&n| Some((n, items.get(n)?))) {
            to.item(&id, place, item)?;
        }
        Ok(())
    }

    /// It is in the journal: the host may forget the lines.
    pub fn saved(&mut self) {
        (self.unsaved, self.cut) = (false, None);
        self.places.clear();
        if let (Some(link), Some(run)) = (&self.link, &self.kept.run) {
            link.ack(run.seen);
        }
        if let Some((link, n)) = self.left.take() {
            link.ack(n);
        }
    }
}

impl Kept {
    pub fn rename(&mut self, name: &str) -> bool {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() {
            return false;
        }
        self.name = clip(&name, 200);
        self.name_revision = self.name_revision.saturating_add(1);
        true
    }
    /// A closed record can still have a host if the engine crashed while
    /// waiting for undo. End only that recorded host before forgetting it.
    pub fn finish_close(&mut self, home: &Home) {
        if let Some(run) = self.run.take() {
            crate::link::dismiss_closed(home, &run.host);
            self.bridge = Value::Null;
        }
    }

    /// As the search knows it.
    pub fn ours(&self, runs: bool) -> Ours {
        let talk = &self.talk;
        let given = talk.title.as_deref().map(neat).unwrap_or_default();
        let names = [self.name.clone(), given, self.title.clone()];
        let mut names: Vec<String> = names.into_iter().filter(|n| !n.is_empty()).collect();
        Ours {
            past: Past {
                agent: self.agent.clone(),
                session: talk.session.clone().unwrap_or_default(),
                folder: self.folder.clone(),
                title: names.first().cloned().unwrap_or_default(),
                updated: self.updated,
                chat: Some(self.id.clone()),
                ..Past::default()
            },
            names: names.split_off(1.min(names.len())),
            previous: talk.previous.clone(),
            cleared: self.cleared.clone(),
            parts: self.changes.sessions(),
            closed_with: self.family.closed_with.clone(),
            runs,
        }
    }
}

/// Pictures that came inside an event become files.
pub(crate) fn filed(mut event: Event, home: &Home) -> Event {
    // History pages, terminal hand-backs and live events use this same path.
    if let Some(guest) = client::wsl::current() {
        crate::wsl::receive(&guest.paths, &mut event);
    }
    let files = |l: Vec<String>| l.into_iter().filter_map(|p| file(p, home)).collect();
    match event {
        Event::StepUpdate {
            id,
            act,
            edits,
            state,
            out,
            pictures,
        } => Event::StepUpdate {
            id,
            act,
            edits,
            state,
            out,
            pictures: files(pictures),
        },
        Event::StepEnded {
            id,
            state,
            out,
            edits,
            pictures,
            answers,
        } => Event::StepEnded {
            id,
            state,
            out,
            edits,
            answers,
            pictures: files(pictures),
        },
        Event::Sent(mut message) => {
            let count = message.files.len();
            message.files = files(message.files);
            if message.files.len() < count {
                let words = format!("{}\n{}", agents::LOST, message.text);
                message.text = words.trim().to_owned();
            }
            Event::Sent(message)
        }
        event => event,
    }
}

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// `small`: what the large ones became.
fn pictures(message: &Message, small: &[(String, Option<Picture>)]) -> Vec<Picture> {
    let read = |path: &String| {
        if let Some((_, small)) = small.iter().find(|s| s.0 == *path) {
            return small.clone();
        }
        shrink::original(&std::fs::read(path).ok()?)
    };
    let files = message.files.iter().filter(|f| is_picture(f));
    files.filter_map(read).collect()
}

/// A picture that came as `data:` becomes a file, named by what is in it.
fn file(picture: String, home: &Home) -> Option<String> {
    let Some(data) = picture.strip_prefix("data:") else {
        return Some(picture);
    };
    let (media, data) = data.split_once(";base64,")?;
    let kind = match media {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => return None,
    };
    let data = BASE64_STANDARD.decode(data).ok()?;
    let name: String = Sha256::digest(&data)[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let file = home.pictures().join(format!("{name}.{kind}"));
    #[cfg(windows)]
    client::private::directory(&home.pictures()).ok()?;
    if !file.exists() {
        #[cfg(unix)]
        std::fs::create_dir_all(home.pictures()).ok()?;
        // Whole or not at all: the name promises what is in it.
        client::replace_private(&file, &data).ok()?;
    }
    #[cfg(windows)]
    client::private::open_read(&file).ok()?;
    Some(client::place::wire(&file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_send_does_not_overtake_a_refusal_that_missed_the_end_of_the_turn() {
        let message = |id: &str| Message {
            id: id.into(),
            text: id.into(),
            ..Message::default()
        };
        for late in [false, true] {
            for manual in [false, true] {
                let mut chat = Chat::new(
                    "shop".into(),
                    Agent::Codex,
                    "/w/shop".into(),
                    Settings::default(),
                );
                let talk = chat.talk();
                talk.hear(Event::Sent(message("ask")), 1);
                talk.hear(
                    Event::Taken {
                        id: "ask".into(),
                        turn: None,
                    },
                    2,
                );
                talk.queue(message("later"), false);
                // Codex needs a separate message for the words of a refusal.
                talk.queue(message("why"), true);
                talk.hear(Event::Steered(message("why")), 3);
                let refused = || Event::Unsent { id: "why".into() };
                if !late {
                    talk.hear(refused(), 4);
                }
                talk.hear(Event::Ended(End::Done), 5);
                talk.hear(Event::Rests, 6);
                if late {
                    talk.hear(refused(), 7);
                }
                assert_eq!(talk.due().unwrap().id, "why");
                if manual {
                    // Explicitly choosing a different queued item is still allowed.
                    chat.deliver("later", chat.list_turn(), None).unwrap();
                    assert_eq!(chat.talk().due().unwrap().id, "later");
                } else {
                    chat.send(message("next"), true).unwrap();
                    let order: Vec<_> = chat
                        .talk()
                        .head()
                        .queue
                        .iter()
                        .map(|m| m.id.as_str())
                        .collect();
                    assert_eq!(order, ["why", "next", "later"]);
                }
            }
        }
    }

    #[test]
    fn a_handoff_quiets_only_the_last_words_and_survives_reload() {
        let mut c = Chat::new(
            "shop".into(),
            Agent::Claude,
            "/w/shop".into(),
            Settings::default(),
        );
        let at = c.kept.created + 1;
        c.kept.ended = Ended::Done;
        c.kept.updated = at;
        assert!(c.row().unread);
        c.family().handed_over = Some(at);
        assert!(!c.row().unread);
        let mut c =
            Chat::load(serde_json::from_slice(&serde_json::to_vec(&c.kept).unwrap()).unwrap())
                .unwrap();
        c.kept.updated += 119_999;
        assert!(!c.row().unread);
        c.mark_unread();
        assert!(c.row().unread);
        c.seen();
        c.kept.updated += 1;
        assert!(c.row().unread);
    }

    #[test]
    fn only_a_provably_unwritten_switch_can_restart_without_a_listener() {
        let home = Home::at(std::env::temp_dir().join(format!("hn-start-{}", id()))).unwrap();
        for ready in [false, true] {
            let mut c = Chat::new(
                "shop".into(),
                Agent::Claude,
                "/w/shop".into(),
                Settings::default(),
            );
            c.pass(
                Message {
                    id: "m2".into(),
                    text: "site".into(),
                    ..Default::default()
                },
                talk::wire::NextAgent {
                    agent: "codex".into(),
                    ..Default::default()
                },
            )
            .unwrap();
            c.prepare_agent();
            c.kept.run = Some(Run {
                host: "new".into(),
                retiring: false,
                spawned: None,
                setup_at: None,
                starting: true,
                pending: vec![],
                questions: BTreeMap::new(),
                file_answers: BTreeMap::new(),
                seen: 0,
            });
            if ready {
                assert!(c.hear(Word::Now, &home).save);
                assert!(!c.kept.run.as_ref().unwrap().starting);
            }
            let bytes = serde_json::to_vec(&c.kept).unwrap();
            let mut c = Chat::load(serde_json::from_slice(&bytes).unwrap()).unwrap();
            c.fill(vec![]);
            assert!(c.hear(Word::Missing, &home).save);
            c.prepare_agent();
            assert!(c.kept.run.is_none());
            assert_eq!(c.kept.talk.head().queue.len(), 1);
            assert_eq!(c.kept.talk.head().queue[0].id, "m2");
            assert_eq!(c.begins(), !ready);
            assert_eq!(c.kept.agent, if ready { "claude" } else { "codex" });
        }
        let older: Run = serde_json::from_str(r#"{"host":"old","seen":0}"#).unwrap();
        assert!(!older.starting);
        std::fs::remove_dir_all(home.path()).unwrap();
    }

    #[test]
    fn a_departing_host_cannot_refuse_the_next_agents_message_after_restart() {
        let home = Home::at(std::env::temp_dir().join(format!("hn-pass-{}", id()))).unwrap();
        for lost in [false, true] {
            for target in ["codex", "claude"] {
                let mut c = Chat::new(
                    "shop".into(),
                    Agent::Claude,
                    "/w/shop".into(),
                    Settings::default(),
                );
                c.kept.run = Some(Run {
                    host: "old".into(),
                    retiring: false,
                    spawned: None,
                    setup_at: None,
                    starting: false,
                    pending: vec![],
                    questions: BTreeMap::new(),
                    file_answers: BTreeMap::new(),
                    seen: 1,
                });
                c.pass(
                    Message {
                        id: "m2".into(),
                        text: "site".into(),
                        ..Default::default()
                    },
                    talk::wire::NextAgent {
                        agent: target.into(),
                        ..Default::default()
                    },
                )
                .unwrap();
                // Rest belongs to the old process. Its final event may be
                // the first thing the restarted engine learns from the host.
                c.ending = Some(Ending::Rest);
                let bytes = serde_json::to_vec(&c.kept).unwrap();
                let mut c = Chat::load(serde_json::from_slice(&bytes).unwrap()).unwrap();
                c.fill(vec![]);
                assert!(c.ending.is_none());
                let word = if lost {
                    Word::Lost
                } else {
                    Word::Gone {
                        n: 2,
                        at: 2,
                        words: String::new(),
                    }
                };
                c.hear(word, &home);
                c.prepare_agent();
                assert_eq!(c.kept.talk.head().queue.len(), 1);
                if target == "codex" {
                    assert_eq!(c.kept.agent, target);
                    assert_eq!(c.kept.talk.due().unwrap().id, "m2");
                    assert!(
                        !c.kept
                            .talk
                            .items()
                            .iter()
                            .any(|i| matches!(i.body, Body::Error(_)))
                    );
                } else {
                    assert!(c.kept.talk.due().is_none());
                    assert!(
                        c.kept
                            .talk
                            .items()
                            .iter()
                            .any(|i| matches!(i.body, Body::Error(_)))
                    );
                }
            }
        }
        std::fs::remove_dir_all(home.path()).unwrap();
    }

    #[test]
    fn stop_between_turns_declines_only_unanswered_questions_once() {
        let mut c = Chat::new(
            "shop".into(),
            Agent::Codex,
            "/w/shop".into(),
            Settings::default(),
        );
        c.talk().hear(
            Event::Sent(Message {
                id: "m1".into(),
                text: "check".into(),
                ..Default::default()
            }),
            1,
        );
        c.talk().hear(
            Event::Job(Job {
                id: "child".into(),
                item: "step".into(),
                agent: true,
                title: "shop".into(),
                now: String::new(),
                since: 1,
                back: true,
                tokens: None,
                log: None,
            }),
            1,
        );
        for id in ["plan", "tool", "read"] {
            c.talk().hear(
                Event::Asked(Ask {
                    id: id.into(),
                    from: Some("child".into()),
                    what: AskWhat::Questions { questions: vec![] },
                }),
                2,
            );
        }
        c.talk().hear(Event::Ended(End::Done), 3);
        assert_eq!(c.row().status, Status::Blocked);
        assert!(c.answer_provider("read".into(), Answer::Allow));
        let turn = c.list_turn();
        c.stop(turn + 1);
        assert_eq!(c.answers.len(), 1);
        c.stop(turn);
        c.stop(turn);
        assert_eq!(
            c.answers,
            [
                ("read".into(), Answer::Allow),
                ("plan".into(), Answer::Deny(String::new())),
                ("tool".into(), Answer::Deny(String::new())),
            ]
        );
        assert!(c.stop.is_none());
    }

    #[test]
    fn the_first_working_row_can_stop_a_turn_across_the_write_receipt() {
        for before in [true, false] {
            let mut c = Chat::new(
                "shop".into(),
                Agent::Claude,
                "/w/shop".into(),
                Settings::default(),
            );
            let prompt = Message {
                id: "first".into(),
                text: "read".into(),
                ..Default::default()
            };
            c.send(prompt.clone(), false).unwrap();
            let first = c.row();
            assert_eq!(first.status, Status::Working);
            c.flying = 1;
            if before {
                c.stop(first.turn);
            }
            c.talk().hear(Event::Sent(prompt), 1);
            c.flying = 0;
            assert_eq!(first.turn, c.row().turn);
            if !before {
                c.stop(first.turn);
            }
            assert_eq!(c.stop.as_ref().unwrap().turn, c.kept.talk.turns());
            c.talk().hear(Event::Ended(End::Stopped), 2);
            c.stop = None;
            let next = Message {
                id: "second".into(),
                text: "resume".into(),
                ..Default::default()
            };
            c.send(next.clone(), true).unwrap();
            c.stop(first.turn);
            assert!(c.kept.talk.due().is_some());
            c.talk().hear(Event::Sent(next), 3);
            c.stop(first.turn);
            assert!(c.stop.is_none());
        }
    }

    #[test]
    fn list_reports_background_counts_and_ignores_progress() {
        let mut c = Chat::new(
            "c".into(),
            Agent::Claude,
            "/w/shop".into(),
            Settings::default(),
        );
        let job = |name: &str, agent, back| {
            Event::Job(Job {
                id: name.into(),
                item: name.into(),
                agent,
                title: name.into(),
                now: String::new(),
                since: 0,
                back,
                tokens: None,
                log: None,
            })
        };
        let finish = |id: &str| Event::JobEnded {
            id: id.into(),
            item: id.into(),
            state: StepState::Done,
            out: String::new(),
            log: None,
        };
        c.talk().hear(job("foreground", false, false), 1);
        assert!(c.row().going.is_none());
        c.talk().hear(job("check", false, true), 2);
        let before = c.row();
        assert_eq!(before.going.as_deref(), Some("check"));
        assert_eq!(before.background, None);
        c.talk().hear(
            Event::JobNow {
                id: "check".into(),
                now: "step two".into(),
                tokens: Some(40),
            },
            3,
        );
        assert_eq!(before, c.row());
        c.talk().hear(job("test", false, true), 4);
        assert_eq!(c.row().background, Some((0, 2)));
        c.talk().hear(job("review", true, true), 5);
        assert_eq!(c.row().background, Some((1, 2)));
        c.talk().hear(finish("test"), 6);
        c.talk().hear(finish("check"), 7);
        assert_eq!(c.row().going.as_deref(), Some("review"));
        c.talk().hear(finish("review"), 8);
        assert_eq!(c.row().going, None);
        assert_eq!(c.row().background, None);
    }

    #[test]
    fn retrying_an_older_reply_cannot_release_an_interrupted_child() {
        let mut c = Chat::new(
            "c".into(),
            Agent::Claude,
            "/w/shop".into(),
            Settings::default(),
        );
        let reply = |id: &str| Message {
            id: format!("reply/{id}"),
            text: "Totals".into(),
            ..Default::default()
        };
        c.send(reply("first"), false).unwrap();
        c.failed_delivery(100);
        assert!(c.retry_at().is_some());
        c.talk().wait_in_queue(reply("second"));
        c.talk().hold_reports("reply/second".to_owned());
        c.retry_delivery();
        assert_eq!(c.retry_at(), None);
        assert!(c.talk().queue_paused() && c.talk().due().is_none());
        assert_eq!(c.talk().head().queue, [reply("first"), reply("second")]);
    }

    #[test]
    fn an_unstarted_reply_retries_three_times_and_then_waits() {
        let mut c = Chat::new(
            "c".into(),
            Agent::Claude,
            "/w/shop".into(),
            Settings::default(),
        );
        let reply = Message {
            id: "reply/b/one".into(),
            text: "Totals".into(),
            ..Default::default()
        };
        c.send(reply.clone(), false).unwrap();
        for delay in [15000, 60000, 300000] {
            c.failed_delivery(100);
            c.talk().hold();
            assert_eq!(c.retry_at(), Some(100 + delay));
            c.retry_delivery();
            assert_eq!(c.kept.talk.due().unwrap().id, reply.id);
            assert_eq!(c.kept.talk.head().queue.len(), 1);
        }
        c.failed_delivery(100);
        c.talk().hold();
        assert_eq!(c.retry_at(), None);
        assert!(c.kept.talk.due().is_none());
        assert_eq!(c.kept.talk.head().queue, [reply]);
    }

    #[test]
    fn a_copy_waits_for_its_words_a_month_while_there_is_something_to_copy() {
        let copy = |agent, age: Time| {
            let mut chat = Chat::new("c".into(), agent, "/w/shop".into(), Settings::default());
            chat.kept.start = Some(Start::copy("nobody-has-this".into(), None));
            chat.kept.created -= age;
            chat
        };
        // Codex keeps its own; of Claude Code the file is not there.
        assert!(!copy(Agent::Codex, COPIES - 60_000).is_stale_copy());
        assert!(copy(Agent::Codex, COPIES + 60_000).is_stale_copy());
        assert!(copy(Agent::Claude, 0).is_stale_copy());
        // One that has something to say stays.
        let mut spoken = copy(Agent::Codex, COPIES * 2);
        spoken.send(Message::default(), true).unwrap();
        assert!(!spoken.is_stale_copy());
    }
}
