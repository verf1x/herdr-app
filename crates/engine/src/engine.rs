//! The loop of the engine.

mod brief;
mod shutdown;
pub use shutdown::stop;
mod earlier;
pub(crate) mod folders;
pub(crate) mod history;
mod later;
mod ports;
mod recall;
mod receipts;
mod resets;
mod reviews;
mod secrets;
mod threads;
mod titles;
mod tools;
pub(crate) mod trees;
mod work;

use crate::Home;
use crate::chat::{Asks, Chat, Kept, Waits};
use crate::clients::Clients;
use crate::files::Files;
use crate::journal::Journal;
use crate::link::{self, Word};
use crate::past::{self, Known, Ours, Projects as Places};
use crate::watch::Watches;
use crate::{now, offers, pictures, plans, programs, repo, shrink, tokens};
use agents::{Agent, Opened, Picture};
use anyhow::{Context, Result, bail};
use client::local::Listener as UnixListener;
use std::collections::{BTreeMap, BTreeSet, HashSet};
#[cfg(unix)]
use std::fs::File;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use talk::wire::{
    AgentRow, Call, CloseMode, News, Projects, Refusal, Request, Row, VERSION, WindowCall,
};
use talk::{Body, Command, Item, Model, Offers, Past, Phrase, Plan, TerminalProbe, Time};

/// Views hear of changes at most so often.
const FRAME: Duration = Duration::from_millis(33);
/// A growing answer is saved so often; anything the person did, at once.
const SAVE: Duration = Duration::from_secs(1);
/// Items a view gets at first.
const TAIL: usize = talk::history::PAGE;
/// Recently used agents to keep ready, apart from the one started ahead.
const READY: usize = 4;
/// Keep an idle agent through a quick undo in this or another window.
const UNDO: Duration = Duration::from_millis(250);
/// Commands older than this are told and asked for anew.
const STALE: Duration = Duration::from_secs(30);
/// An agent that could not tell its commands is not asked again so soon.
const SORRY: Duration = Duration::from_secs(3);
/// Bytes told of what a job has printed.
const PRINTED: u64 = 24_000;
/// Files told for one search.
const FOUND: usize = 200;

enum Flush<'a> {
    Frame,
    Save,
    Whole { id: &'a str, page: &'a News },
    Close { id: &'a str, keep_at: Option<Time> },
}

/// How long the engine waits for things. Tests are in a hurry.
#[derive(Clone, Copy)]
pub struct Limits {
    waits: Waits,
    /// With no client and no work.
    alone: Duration,
    /// Between two questions about the plans.
    plans: Duration,
    /// Between two looks at the conversations of all programs.
    past: Duration,
    setup: Duration,
}

impl Limits {
    /// `HERDR_NATIVE_LIMITS`: milliseconds for a deaf agent, an idle one, an engine
    /// nobody needs, between questions about the plans and about past
    /// conversations, for another program to let go of one, before an agent is
    /// said to be silent, before one that was started ahead ends, and an
    /// optional upper bound on protocol setup for tests.
    pub fn from_env() -> Self {
        Self::parse(&std::env::var("HERDR_NATIVE_LIMITS").unwrap_or_default())
    }

    fn past_due(&self, agent: Agent, age: Duration) -> bool {
        let delay = if agent.keeps_files() {
            self.past.min(Duration::from_millis(1_200))
        } else {
            self.past
        };
        age >= delay
    }

    fn parse(own: &str) -> Self {
        let mut own = own.split(',').map(|n| n.trim().parse().ok());
        let mut next = |usual: u64| Duration::from_millis(own.next().flatten().unwrap_or(usual));
        let (deaf, idle) = (next(5_000), next(20 * 60_000));
        Self {
            alone: next(30_000),
            plans: next(15_000),
            past: next(5_000),
            waits: Waits {
                deaf,
                idle,
                others: next(3_000),
                silent: next(60_000),
                ahead: next(300_000),
            },
            setup: next(90_000),
        }
    }
}

#[test]
fn bursts_refresh_local_sessions_and_codex_on_separate_clocks() {
    let limits = Limits::parse("");
    for (agent, delay) in [(Agent::Claude, 1_200), (Agent::Codex, 5_000)] {
        assert!(!limits.past_due(agent, Duration::from_millis(delay - 1)));
        assert!(limits.past_due(agent, Duration::from_millis(delay)));
        assert!(Limits::parse(",,,,0").past_due(agent, Duration::ZERO));
    }
}

enum In {
    Work(work::ResultOf),
    CheckedDraft(later::Checked),
    Ports(Box<ports::Reading>),
    Briefed {
        client: u64,
        pending: Box<threads::Pending>,
        brief: Result<String>,
    },
    Tree {
        client: u64,
        caller: Option<String>,
        new: Box<talk::kit::StartThread>,
        selection: threads::Selection,
        tree: Result<String>,
    },
    Client(u64, Arc<crate::clients::Connection>),
    /// None: it is gone.
    Asked(u64, Option<folders::Input>),
    Host {
        chat: String,
        host: String,
        word: Word,
    },
    /// What a program said it offers in a folder.
    Offered {
        agent: Agent,
        folder: String,
        offers: Option<Offers>,
        servers: tools::Known,
    },
    /// What is left of the plans now.
    Plans(plans::Report),
    Tokens(Vec<Time>, tokens::Totals),
    ProgramsChanged,
    Catalogue {
        client: u64,
        agent: Agent,
        folder: String,
        offers: Option<Offers>,
    },
    /// The conversations of an agent; not `whole`: as they were known before.
    Past {
        agent: Agent,
        /// A deadline or a failed lookup must not refresh old results.
        list: Option<Vec<Past>>,
        whole: bool,
    },
    /// The record of a chat.
    Read {
        chat: String,
        told: Result<past::earlier::Record>,
    },
    /// A preceding part of a long session, prepared off the engine loop.
    Earlier {
        chat: String,
        source: past::earlier::Earlier,
        result: Result<Box<talk::Talk>>,
    },
    /// The large pictures of the next message of a chat.
    Shrunk {
        chat: String,
        small: Vec<(String, Option<Picture>)>,
    },
    Captured {
        chat: String,
        id: String,
        success: bool,
    },
    Restored(u64, News),
    Title(Box<titles::Stage>),
    /// Something for one client that took its time.
    Ready(u64, News),
    /// Something changed in a folder that is followed.
    Moved(String),
}

/// What an agent can be told in a folder.
#[derive(Default)]
struct Shelf {
    commands: Option<Vec<Command>>,
    servers: tools::Known,
    /// When the last answer or failure arrived.
    at: Option<Instant>,
    /// It is asked now, and these wait for it.
    asking: Option<Vec<u64>>,
}

impl Shelf {
    fn due(&self, now: Instant) -> bool {
        let delay = if self.commands.is_some() {
            STALE
        } else {
            SORRY
        };
        self.asking.is_some()
            || self
                .at
                .is_none_or(|at| now.saturating_duration_since(at) >= delay)
    }

    fn finish(&mut self, commands: Option<Vec<Command>>, now: Instant) -> Vec<u64> {
        self.commands = commands.or(self.commands.take());
        self.at = Some(now);
        self.asking.take().unwrap_or_default()
    }
}

struct Engine {
    home: Home,
    limits: Limits,
    codex_retry: Option<Instant>,
    codex_reads: crate::codex_reads::Reads,
    journal: Journal,
    receipts: receipts::Receipts,
    chats: BTreeMap<String, Chat>,
    clients: Clients,
    folders: folders::Checks,
    reviews: reviews::Reviews,
    secrets: Vec<secrets::Pending>,
    drafts: later::Checks,
    starters: BTreeMap<String, u64>,
    briefing: HashSet<u64>,
    opening_trees: usize,
    reports: BTreeMap<String, Instant>,
    models: BTreeMap<&'static str, Vec<Model>>,
    catalogues: BTreeMap<&'static str, offers::Catalogue>,
    defaults: BTreeMap<&'static str, talk::Settings>,
    shelves: BTreeMap<(&'static str, String), Shelf>,
    files: Files,
    /// The last search of each client: a new one ends it.
    greps: BTreeMap<u64, Arc<AtomicBool>>,
    recalls: recall::Searches,
    reading_ports: bool,
    watches: Watches,
    work: work::Controls,
    token_reads: tokens::Reader,
    plans: Vec<(String, Plan)>,
    resets: resets::Controls,
    /// When they were asked for last, and whether they still are.
    plans_asked: Option<Instant>,
    asks_plans: bool,
    /// Conversations of all programs, by the agent.
    past: BTreeMap<&'static str, Vec<Past>>,
    acp_lists: BTreeMap<&'static str, past::AcpList>,
    /// When each was looked at last, and those that are now.
    past_asked: BTreeMap<&'static str, Instant>,
    past_asks: BTreeSet<&'static str>,
    /// Who waits for them, and with what words.
    past_waits: BTreeMap<u64, String>,
    terminal_waits: BTreeMap<u64, (u64, Vec<TerminalProbe>)>,
    /// Read from the disk by whoever needs it first.
    known: Arc<Mutex<Known>>,
    closed: BTreeMap<String, Ours>,
    /// Already closed in the journal and all clients. Only undo may reuse it.
    closing: BTreeMap<String, (Instant, Chat)>,
    /// Chats whose record is being read.
    reading: BTreeSet<String>,
    earlier: BTreeMap<String, earlier::Loading>,
    check_terminals: Instant,
    places: Places,
    projects: Projects,
    to_me: mpsc::Sender<In>,
    /// Chats something happened to since the views were told.
    touched: BTreeSet<String>,
    told: Instant,
    revision: [u64; 2],
    /// The oldest change that is not in the journal.
    unsaved: Option<Instant>,
    save_now: bool,
    /// Said only once what they answer to is in the journal.
    replies: Vec<(u64, News)>,
    unknown: BTreeSet<String>,
    alone: Option<Instant>,
    leaves: bool,
    stopping: bool,
    recorder: Option<crate::protocol::Recorder>,
}

const LOCK_GOES: Duration = Duration::from_secs(1);

#[cfg(windows)]
fn normalize_projects(list: &mut Projects) {
    for paths in [&mut list.pinned, &mut list.added, &mut list.hidden] {
        let mut seen = HashSet::new();
        paths.retain_mut(|path| {
            *path = client::place::wire(Path::new(path));
            seen.insert(path.clone())
        });
    }
    let mut seen = HashSet::new();
    list.used.retain_mut(|(path, _)| {
        *path = client::place::wire(Path::new(path));
        seen.insert(path.clone())
    });
}

#[cfg(windows)]
#[test]
fn old_and_current_project_paths_keep_one_entry_per_list() {
    let mut projects = Projects {
        pinned: vec![r"X:\my shop".into(), "X:/my shop".into()],
        added: vec![r"\\server\share\site".into()],
        hidden: vec![r"\\?\X:\old".into()],
        used: vec![(r"X:\my shop".into(), 2), ("X:/my shop".into(), 1)],
    };
    normalize_projects(&mut projects);
    assert_eq!(projects.pinned, ["X:/my shop"]);
    assert_eq!(projects.added, ["//server/share/site"]);
    assert_eq!(projects.hidden, ["X:/old"]);
    assert_eq!(projects.used, [("X:/my shop".into(), 2)]);
}

/// Only the first engine start may adopt an older window's project list.
/// Save it before reserving the first generation, even if it is empty.
fn initial_projects(home: &Home, journal: &Journal, generation: u64) -> Result<Projects> {
    if let Some(list) = journal.fact("projects")? {
        #[cfg(windows)]
        let list = {
            let mut list = list;
            normalize_projects(&mut list);
            list
        };
        return Ok(list);
    }
    let path = home.first_projects();
    if generation != 1 || !path.try_exists()? {
        return Ok(Projects::default());
    }
    #[cfg(windows)]
    let file = client::private::open_read(&path)?;
    #[cfg(unix)]
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let mut list: Projects =
        serde_json::from_reader(file).context("invalid initial project list")?;
    list.used.clear();
    #[cfg(windows)]
    normalize_projects(&mut list);
    journal.learn("projects", &list)?;
    Ok(list)
}

/// Runs until nobody needs it.
pub fn run(home: Home, limits: Limits) -> Result<()> {
    let lock = home.open_lock()?;
    // One killed as it was starting a program leaves the lock to the child for
    // the moment before that becomes the program.
    let till = Instant::now() + LOCK_GOES;
    while lock.try_lock().is_err() {
        if Instant::now() > till {
            bail!("an engine is running already");
        }
        thread::sleep(Duration::from_millis(20));
    }
    crate::wsl::activate(&home)?;
    programs::reload(&home);
    #[cfg(unix)]
    let mut codex = crate::host::codex::Owner::enter(&home);
    let socket = home.engine()?;
    // Of an engine that crashed: the lock says that there is no other.
    let _ = std::fs::remove_file(&socket);
    crate::kit::prepare(&home)?;
    let (to_me, inbox) = mpsc::channel();
    let comes = to_me.clone();
    let journal = Journal::open(&home.journal())?;
    let mut models = BTreeMap::new();
    for agent in Agent::ALL {
        let known = journal.fact(&format!("models {}", agent.id()))?;
        models.insert(agent.id(), known.unwrap_or_default());
    }
    let mut plans = journal
        .fact::<Vec<(String, Plan)>>("plans")?
        .unwrap_or_default();
    let resets = resets::Controls::open(&journal, &mut plans)?;
    // The engine lock makes this the only writer. Reserve the generation
    // before addressing any view, including one reconnecting after a crash.
    let generation = journal
        .fact::<u64>("list generation")?
        .unwrap_or_default()
        .checked_add(1)
        .context("list generation exhausted")?;
    let projects = initial_projects(&home, &journal, generation)?;
    let retire = journal.begin_engine(generation)?
        && std::env::var("HERDR_NATIVE_ON_CRASH").as_deref() == Ok("stop");
    let work = work::Controls::load(&journal)?;
    let mut engine = Engine {
        receipts: receipts::Receipts::load(&journal)?,
        revision: [generation, 0],
        codex_retry: None,
        codex_reads: Default::default(),
        limits,
        chats: BTreeMap::new(),
        clients: Clients::default(),
        folders: folders::Checks::new(&home),
        reviews: reviews::Reviews::default(),
        secrets: Vec::new(),
        drafts: later::Checks::default(),
        starters: BTreeMap::new(),
        briefing: HashSet::new(),
        opening_trees: 0,
        reports: BTreeMap::new(),
        models,
        catalogues: BTreeMap::new(),
        defaults: BTreeMap::new(),
        shelves: BTreeMap::new(),
        files: Files::default(),
        greps: BTreeMap::new(),
        recalls: Default::default(),
        reading_ports: false,
        watches: Watches::default(),
        plans,
        resets,
        token_reads: tokens::Reader::default(),
        work,
        plans_asked: None,
        asks_plans: false,
        past: BTreeMap::new(),
        acp_lists: BTreeMap::new(),
        past_asked: BTreeMap::new(),
        past_asks: BTreeSet::new(),
        past_waits: BTreeMap::new(),
        terminal_waits: BTreeMap::new(),
        known: Arc::default(),
        closed: BTreeMap::new(),
        closing: BTreeMap::new(),
        reading: BTreeSet::new(),
        earlier: BTreeMap::new(),
        check_terminals: Instant::now(),
        places: Places::default(),
        projects,
        to_me,
        touched: BTreeSet::new(),
        told: Instant::now(),
        unsaved: None,
        save_now: false,
        replies: vec![],
        unknown: BTreeSet::new(),
        alone: None,
        leaves: false,
        stopping: false,
        recorder: crate::protocol::Recorder::requested(&home),
        journal,
        home,
    };
    engine.load()?;
    if retire {
        engine.retire_after_crash(&inbox)?;
        #[cfg(unix)]
        {
            codex.stop();
            drop(codex);
            codex = crate::host::codex::Owner::enter(&engine.home);
        }
    }
    // Connecting also signals readiness. In particular a client cannot
    // submit work between discovering an old host and retiring it.
    let endpoint = crate::clients::Endpoint::publish(&socket)?;
    let listener = UnixListener::bind(&socket).with_context(|| format!("{}", socket.display()))?;
    crate::clients::listen(&endpoint, listener, move |id, client| {
        comes.send(In::Client(id, client)).is_ok()
    });
    pictures::tidy(&engine.home);
    let result = engine.serve(&inbox);
    #[cfg(unix)]
    if result.is_ok()
        && (engine.stopping
            || !engine
                .chats
                .values()
                .any(|chat| chat.agent() == Agent::Codex && chat.kept.run.is_some()))
    {
        codex.stop();
    }
    if result.is_ok() {
        engine.journal.end_engine()?;
    }
    result
}

impl Engine {
    fn load(&mut self) -> Result<()> {
        let valid = |id: &str, kept: &Kept| kept.id == id && Agent::find(&kept.agent).is_some();
        let open = self.journal.records(false, valid)?;
        let closed = self.journal.records(true, valid)?;
        for kept in open {
            let id = kept.id.clone();
            if let Some(run) = &kept.run {
                for mark in run.file_answers.values().flatten() {
                    self.receipts.resolve(*mark, Some(Refusal::Unconfirmed));
                }
            }
            let Some(mut chat) = Chat::load(kept) else {
                continue;
            };
            if self.drafts.restore(&id, &mut chat, now()) || chat.is_unsaved() {
                self.touched.insert(id.clone());
                self.save_now = true;
            }
            let host = chat.kept.run.clone();
            if chat.is_stale_copy() {
                self.journal.remove(&id)?;
                continue;
            }
            let waits = chat.begins() || chat.kept.family.starting || chat.kept.capture.is_some();
            self.chats.insert(id.clone(), chat);
            if let Some(run) = host {
                if !self.fill(&id)? {
                    continue;
                }
                let tell = self.teller(&id, &run.host);
                link::find(&self.home, &run.host, run.seen(), tell);
            }
            if waits {
                self.touched.insert(id);
            }
        }
        for mut kept in closed {
            if kept.run.is_some() {
                kept.finish_close(&self.home);
                self.journal.save(|to| to.chat(&kept.id, &kept))?;
            }
            self.closed.insert(kept.id.clone(), kept.ours(false));
        }
        Ok(())
    }

    fn teller(&self, chat: &str, host: &str) -> impl Fn(Word) + Send + 'static {
        let (to_me, chat, host) = (self.to_me.clone(), chat.to_owned(), host.to_owned());
        move |word| {
            let _ = to_me.send(In::Host {
                chat: chat.clone(),
                host: host.clone(),
                word,
            });
        }
    }

    fn serve(&mut self, inbox: &mpsc::Receiver<In>) -> Result<()> {
        loop {
            if self.stopping {
                return self.shutdown(inbox);
            }
            self.settle()?;
            let next = self.clock()?;
            if self.leaves {
                self.save()?;
                self.clients.close();
                return Ok(());
            }
            let wait = next.map(|t| t.saturating_duration_since(Instant::now()));
            let first = match wait {
                None => inbox.recv().ok(),
                Some(wait) => match inbox.recv_timeout(wait) {
                    Ok(input) => Some(input),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(e) => return Err(e.into()),
                },
            };
            // Whatever came together is settled together.
            for input in first.into_iter().chain(inbox.try_iter().take(1_000)) {
                self.take(input)?;
                // Never accept another send between the final idle check and
                // shutdown. Keepers can check the committed submissions.
                if self.leaves {
                    break;
                }
            }
        }
    }

    fn take(&mut self, input: In) -> Result<()> {
        match input {
            In::Work(result) => self.work_result(result)?,
            In::CheckedDraft(result) => self.checked_draft(result)?,
            In::Ports(reading) => self.ports_ready(*reading),
            In::Briefed {
                client,
                pending,
                brief,
            } => {
                self.briefing.remove(&client);
                if self.clients.get(client).is_some_and(|c| c.known) {
                    let result = self.finish_brief(client, *pending, brief);
                    self.print_result(client, result);
                }
            }
            In::Tree {
                client,
                caller,
                mut new,
                selection,
                tree,
            } => {
                self.opening_trees -= 1;
                new.worktree = false;
                let result = tree.and_then(|path| {
                    if caller.as_ref().is_some_and(|c| !self.chats.contains_key(c)) {
                        bail!("Source thread closed. Worktree retained in {path}");
                    }
                    self.launch(client, caller, path.clone(), *new, selection)
                        .with_context(|| format!("Worktree retained in {path}"))
                });
                if let Err(e) = result {
                    self.clients.tell(
                        client,
                        &News::Printed {
                            result: Err(format!("{e:#}")),
                        },
                    );
                }
            }
            In::Client(id, stream) => {
                let to_me = self.to_me.clone();
                let folders = self.folders.clone();
                let added = self.clients.add(id, stream, move |line| {
                    folders.read(&to_me, id, line);
                });
                if let Err(e) = added {
                    eprintln!("client: {e}");
                }
            }
            In::Asked(id, None) => {
                self.clients.remove(id);
                self.resets.forget(id);
                self.token_reads.forget(id);
                self.reviews.forget(id);
                for loading in self.earlier.values_mut() {
                    loading.remove(id);
                }
                self.terminal_waits.remove(&id);
                self.past_waits.remove(&id);
                self.recalls.cancel(id, None);
                if let Some(ends) = self.greps.remove(&id) {
                    ends.store(true, Ordering::Relaxed);
                }
                self.watches.follow(id, None, |_| {});
                for chat in self.chats.values_mut() {
                    chat.watchers.retain(|w| *w != id);
                }
            }
            In::Asked(id, Some(input)) => {
                if !matches!(input, folders::Input::Unknown(_))
                    && let Some(client) = self.clients.get(id)
                {
                    client.first_due = None;
                }
                return self.received(id, input);
            }
            In::Host { chat, host, word } => {
                // Do not reuse a bridge after throwing away one of its lines.
                if self
                    .closing
                    .get(&chat)
                    .is_some_and(|(_, c)| c.kept.run.as_ref().is_some_and(|r| r.host == host))
                {
                    self.finish_close(&chat)?;
                }
                let c = self.chats.get_mut(&chat);
                let c = c.filter(|c| c.kept.run.as_ref().is_some_and(|r| r.host == host));
                let Some(c) = c else {
                    // Late words of a host that was let go of. One that had
                    // only been starting then does not know it yet.
                    if let Word::Open(link) = word {
                        link.dismiss();
                    }
                    return Ok(());
                };
                if let Some(recorder) = &mut self.recorder
                    && let Word::Line { n, out, line, .. } = &word
                    && c.kept.run.as_ref().is_some_and(|run| run.seen() < *n)
                    && let Some(agent) = Agent::find(&c.kept.agent)
                {
                    recorder.push(&host, agent, *out, line);
                }
                let asks = c.hear(word, &self.home);
                if c.ahead().is_some()
                    && (c.kept.run.is_none()
                        || matches!(
                            c.kept.talk.items().last().map(|i| &i.body),
                            Some(Body::Error(_))
                        ))
                {
                    return self.failed_ahead();
                }
                let agent = Agent::find(&c.kept.agent).expect("a known one");
                let folder = c.kept.folder.clone();
                if let Some(token) = asks.completed {
                    self.finish_after(&chat, Some(token));
                }
                self.touched.insert(chat);
                if let Some((session, turn)) = &asks.began {
                    self.source_advanced(agent, session, turn);
                }
                self.listen(agent, &folder, asks)?;
            }
            In::Catalogue {
                client,
                agent,
                folder,
                offers,
            } => {
                // The helper runs outside the project. Its model choices are
                // useful everywhere, its commands only before the session speaks.
                let local = self
                    .shelves
                    .get(&(agent.id(), folder.clone()))
                    .and_then(|s| s.commands.clone());
                let commands = match offers {
                    Some(mut offered) => {
                        let global = offered.commands.take().unwrap_or_default();
                        self.learn(agent, offered)?;
                        local.or(Some(global))
                    }
                    None => local,
                };
                self.clients.tell(
                    client,
                    &News::Commands {
                        agent: agent.id().into(),
                        folder,
                        commands,
                    },
                );
            }
            In::Offered {
                agent,
                folder,
                offers,
                servers,
            } => {
                let key = (agent.id(), folder);
                let commands = if let Some(mut offers) = offers {
                    let commands = offers.commands.take();
                    self.learn(agent, offers)?;
                    commands
                } else {
                    None
                };
                let known = commands.is_some();
                let shelf = self.shelves.entry(key.clone()).or_default();
                if known {
                    shelf.servers.learn_catalogue(servers);
                }
                // None at all is an answer, too.
                let wait = shelf.finish(commands, Instant::now());
                let news = News::Commands {
                    agent: key.0.into(),
                    folder: key.1,
                    commands: shelf.commands.clone(),
                };
                // What they were told is still the best there is.
                if known || shelf.commands.is_none() {
                    self.clients.tell_all(&wait, &news);
                }
            }
            In::ProgramsChanged => {
                let clients = self.clients.everyone();
                for agent in Agent::ALL {
                    self.clients
                        .tell_all(&clients, &News::Agent(self.agent(agent)));
                }
            }
            In::Tokens(days, used) => {
                let clients = self.token_reads.finish(&days, &used);
                self.clients.tell_all(
                    &clients,
                    &News::Tokens {
                        days,
                        used: used.used,
                        models: used.models,
                    },
                );
                self.start_count();
            }
            In::Plans(report) => self.learn_plans(report)?,
            In::Shrunk { chat, small } => {
                if let Some(c) = self.chats.get_mut(&chat) {
                    c.shrunk(small);
                    self.touched.insert(chat);
                }
            }
            In::Captured { chat, id, success } => self.captured(chat, id, success),
            In::Restored(client, news) => self.restored(client, news),
            In::Ready(client, news) => self.clients.tell(client, &news),
            In::Title(stage) => self.title_stage(*stage),
            In::Moved(folder) => {
                let who = self.watches.who(&folder);
                self.clients.tell_all(&who, &News::Moved { folder });
            }
            In::Past { agent, list, whole } => {
                if let Some(list) = list {
                    self.past.insert(agent.id(), list);
                    if agent.acp().is_some() {
                        self.acp_lists
                            .entry(agent.id())
                            .or_default()
                            .received(Instant::now());
                    }
                }
                if whole {
                    self.past_asks.remove(agent.id());
                }
                let looking = !self.past_asks.is_empty();
                let opened = past::opened();
                let all = self.all_past(&opened);
                for (client, (generation, probes)) in &self.terminal_waits {
                    if probes.iter().any(|p| p.agent == agent.id()) {
                        self.clients.tell(
                            *client,
                            &News::TerminalSessions {
                                generation: *generation,
                                sessions: past::terminals::sessions(probes, &all, &opened),
                            },
                        );
                    }
                }
                self.terminal_waits.retain(|_, (_, probes)| {
                    probes
                        .iter()
                        .any(|p| self.past_asks.contains(p.agent.as_str()))
                });
                for (client, words) in &self.past_waits {
                    let news = News::Past {
                        words: words.clone(),
                        found: past::find(&all, words),
                        looking,
                    };
                    self.clients.tell(*client, &news);
                }
                if !looking {
                    self.past_waits.clear();
                }
                self.worked(&all)?;
            }
            In::Earlier {
                chat,
                source,
                result,
            } => self.got_earlier(&chat, source, result)?,
            In::Read { chat, told } => {
                self.reading.remove(&chat);
                if self.chats.get(&chat).is_some_and(Chat::reads) && self.fill(&chat)? {
                    self.chats
                        .get_mut(&chat)
                        .expect("filled")
                        .read(told, &self.home);
                    self.touched.insert(chat.clone());
                    self.tell_whole(&chat)?;
                }
                self.after_read(&chat)?;
            }
        }
        Ok(())
    }

    // Conversations of all programs.

    fn all_past(&mut self, opened: &[Opened]) -> Vec<Ours> {
        let now = Instant::now();
        self.past
            .retain(|id, _| self.acp_lists.get(id).is_none_or(|list| !list.expired(now)));
        let agents = self.past.values().flatten().cloned();
        let ours = self.chats.values().filter(|c| c.visible());
        let ours = ours.map(Chat::ours);
        let ours = ours.chain(self.closed.values().cloned()).collect();
        past::merge(agents, ours, opened, &mut self.places)
    }

    /// Tells what is known at once; when that is old, the agents are looked at.
    fn catalogue(&mut self, agent: Agent) -> offers::Catalogue {
        let to_me = self.to_me.clone();
        let worker = self.catalogues.entry(agent.id()).or_insert_with(|| {
            offers::Catalogue::new(
                agent,
                self.home.clone(),
                self.limits.waits.idle,
                move |client, folder, offers| {
                    let _ = to_me.send(In::Catalogue {
                        client,
                        agent,
                        folder,
                        offers,
                    });
                },
            )
        });
        worker.clone()
    }

    fn find_past(&mut self, client: u64, words: String) {
        self.look_for_past(None);
        // Opening the window's search lists saved threads, including closed
        // ones. Wait for a query before starting installed ACP programs.
        // The one-shot kit client refreshes by an empty lookup without Hello.
        if words.trim().chars().nth(1).is_some()
            || self.clients.get(client).is_some_and(|c| !c.known)
        {
            self.acp_past(None);
        }
        let looking = !self.past_asks.is_empty();
        let all = self.all_past(&past::opened());
        let found = past::find(&all, &words);
        if looking {
            self.past_waits.insert(client, words.clone());
        }
        let news = News::Past {
            words,
            found,
            looking,
        };
        self.clients.tell(client, &news);
    }

    // A window opening on its own should not start every installed ACP program.
    fn acp_past(&mut self, only: Option<&[TerminalProbe]>) {
        for agent in Agent::ALL {
            if only.is_some_and(|probes| {
                !probes
                    .iter()
                    .any(|p| p.agent == agent.id() && !p.ids.is_empty())
            }) || agent.acp().is_none()
                || self.past_asks.contains(agent.id())
                || self
                    .acp_lists
                    .get(agent.id())
                    .is_some_and(|list| list.recently_asked(Instant::now()))
                || programs::find(agent.id()).is_none()
            {
                continue;
            }
            let worker = self.catalogue(agent);
            let Ok(results) = worker.sessions() else {
                continue;
            };
            self.past_asks.insert(agent.id());
            self.acp_lists.entry(agent.id()).or_default().asked = Some(Instant::now());
            let to_me = self.to_me.clone();
            thread::spawn(move || {
                let finish = |list| {
                    let _ = to_me.send(In::Past {
                        agent,
                        list,
                        whole: true,
                    });
                };
                match results.recv_timeout(Duration::from_millis(2500)) {
                    Ok(Ok(list)) => {
                        finish(Some(list));
                    }
                    other => {
                        finish(None);
                        if matches!(other, Err(RecvTimeoutError::Timeout))
                            && let Ok(Ok(list)) = results.recv_timeout(Duration::from_secs(42))
                        {
                            finish(Some(list));
                        }
                    }
                }
            });
        }
    }

    /// Each agent on its own: one that hangs holds nobody up.
    fn look_for_past(&mut self, only: Option<&[TerminalProbe]>) {
        let old = |agent: &Agent| {
            if only.is_some_and(|probes| !probes.iter().any(|p| p.agent == agent.id())) {
                return false;
            }
            let at = self.past_asked.get(agent.id());
            !self.past_asks.contains(agent.id())
                && at.is_none_or(|at| self.limits.past_due(*agent, at.elapsed()))
        };
        let due: Vec<Agent> = Agent::PRIMARY.into_iter().filter(old).collect();
        if due.is_empty() {
            return;
        }
        // The SDK entrypoint filter belongs only to Claude's disk records.
        // Another provider using the same id cannot authorize one.
        let closed = self
            .closed
            .values()
            .filter(|o| o.past.agent == "claude")
            .map(|o| o.past.session.clone());
        let open = self
            .chats
            .values()
            .filter(|c| c.kept.agent == "claude")
            .map(|c| c.kept.talk.session.clone());
        let cleared = self
            .closed
            .values()
            .flat_map(|o| &o.cleared)
            .chain(self.chats.values().flat_map(|c| &c.kept.cleared));
        let ours: HashSet<String> = closed
            .chain(open.flatten())
            .chain(
                cleared
                    .filter(|(agent, _)| agent == "claude")
                    .map(|(_, id)| id.clone()),
            )
            .collect();
        let ours = Arc::new(ours);
        for agent in due {
            self.past_asks.insert(agent.id());
            self.past_asked.insert(agent.id(), Instant::now());
            let (known, ours) = (self.known.clone(), ours.clone());
            let (file, to_me) = (self.home.past(), self.to_me.clone());
            let first = !self.past.contains_key(agent.id());
            let reads = self.codex_reads.clone();
            thread::spawn(move || {
                if first {
                    let list = {
                        let mut known = known.lock().expect("no panic with it held");
                        known.load(&file);
                        known.list(agent, &ours)
                    };
                    let whole = false;
                    let _ = to_me.send(In::Past {
                        agent,
                        list: Some(list),
                        whole,
                    });
                }
                let list = past::read(&known, &file, agent, &ours, &reads);
                let whole = true;
                let _ = to_me.send(In::Past {
                    agent,
                    list: Some(list),
                    whole,
                });
            });
        }
    }

    /// Where the person has worked lately.
    fn worked(&mut self, all: &[Ours]) -> Result<()> {
        let mut used = past::used(all, &mut self.places, now());
        // A busy agent is no news every second.
        used.iter_mut().for_each(|u| u.1 -= u.1 % 3_600_000);
        if used != self.projects.used {
            self.projects.used = used;
            self.tell_projects()?;
        }
        Ok(())
    }

    fn tell_projects(&mut self) -> Result<()> {
        self.journal.learn("projects", &self.projects)?;
        let news = News::Projects(self.projects.clone());
        self.clients.tell_all(&self.clients.everyone(), &news);
        Ok(())
    }

    /// A name for an unopened session belongs in the closed index. Pinning
    /// makes a row visible without asking the agent for the conversation.
    fn remember_session(
        &mut self,
        past: &Past,
        change: &talk::wire::Bookmark,
    ) -> Result<Option<Refusal>> {
        use talk::wire::Bookmark;
        let Some(agent) = Agent::find(&past.agent) else {
            return Ok(Some(Refusal::NoAgent));
        };
        if past.session.is_empty()
            || past.session.contains(char::is_control)
            || (agent.acp().is_none()
                && (past.session.starts_with('-') || past.session.contains('/')))
            || !Path::new(&past.folder).is_absolute()
        {
            return Ok(Some(Refusal::Unknown));
        }
        let id = self
            .chat_of(&past.agent, &past.session)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        if let Bookmark::Name(name) = change
            && !self.chats.contains_key(&id)
        {
            let mut kept = if self.closed.contains_key(&id) {
                self.journal.closed::<Kept>(&id)?
            } else {
                Chat::bookmark(id.clone(), agent, past).kept
            };
            if !kept.rename(name) {
                return Ok(None);
            }
            self.journal.save(|w| w.closed(&id, &kept, now()))?;
            if let Some((_, ready)) = self.closing.get_mut(&id) {
                ready.rename(name);
            }
            self.closed.insert(id, kept.ours(false));
            return Ok(None);
        }
        self.reopen(&id)?;
        let chat = self
            .chats
            .entry(id.clone())
            .or_insert_with(|| Chat::bookmark(id.clone(), agent, past));
        match change {
            Bookmark::Pin => chat.pin(true),
            Bookmark::Name(name) => chat.rename(name),
        }
        self.touched.insert(id);
        self.save_now = true;
        Ok(None)
    }

    /// The chat that has this conversation already.
    fn chat_of(&self, agent: &str, session: &str) -> Option<String> {
        let is = |p: &Past| p.agent == agent && p.session == session;
        let open = self.chats.values().find(|c| is(&c.ours().past));
        open.map(|c| c.kept.id.clone()).or_else(|| {
            let closed = self.closed.iter().find(|(_, o)| is(&o.past));
            closed.map(|(id, _)| id.clone())
        })
    }

    /// Reads the record of a chat, when there is more in it than is known.
    fn read(&mut self, id: &str) {
        let Some(chat) = self.chats.get_mut(id).filter(|c| c.reads()) else {
            return;
        };
        if !self.reading.insert(id.to_owned()) {
            return;
        }
        let (agent, session) = (chat.agent(), chat.kept.talk.session.clone());
        let folder = chat.kept.folder.clone();
        let at = chat.kept.updated;
        let recent = chat.recent_only();
        let worker = agent.acp().map(|_| self.catalogue(agent));
        let reads = self.codex_reads.clone();
        let (to_me, chat) = (self.to_me.clone(), id.to_owned());
        thread::spawn(move || {
            let session = session.unwrap_or_default();
            let told = if agent.keeps_files() {
                past::earlier::Record::file(&session, recent)
            } else {
                match worker {
                    Some(worker) => worker.read(session, folder, at),
                    None => past::conversation(agent, &session, &reads),
                }
                .map(|(events, size)| past::earlier::Record {
                    events,
                    size,
                    earlier: None,
                })
            };
            let _ = to_me.send(In::Read { chat, told });
        });
    }

    /// The other program that has a conversation open.
    fn other(opened: &[Opened], chat: &Chat) -> Option<talk::Live> {
        let session = chat.kept.talk.session.as_deref()?;
        let of = opened
            .iter()
            .find(|o| o.agent == chat.agent() && o.session == session);
        of.map(|o| o.live.clone())
    }

    /// The conversation from its last screens on, for those who look at it.
    fn tell_whole(&mut self, id: &str) -> Result<()> {
        let Some(chat) = self.chats.get_mut(id) else {
            return Ok(());
        };
        // What they are told whole must not come once more as a change.
        // Consume its delta, then flush the whole batch. A send waiting
        // for this read and its receipt must share the same transaction.
        chat.update();
        // A quiet paged chat may release its items immediately after saving.
        if chat.watchers.is_empty() {
            return self.save();
        }
        let page = whole(id, chat, None);
        self.flush(Flush::Whole { id, page: &page })
    }

    fn listen(&mut self, agent: Agent, folder: &str, asks: Asks) -> Result<()> {
        for token in asks.written {
            self.finish_file(&token, None);
        }
        self.save_now |= asks.save;
        for what in asks.unknown {
            if let Some(name) = first_unknown(&mut self.unknown, agent, &what) {
                eprintln!("unknown message of {name}");
            }
        }
        if let Some(servers) = asks.servers {
            self.shelves
                .entry((agent.id(), folder.to_owned()))
                .or_default()
                .servers
                .live(servers);
        }
        if let Some(mut offers) = asks.offers {
            if let Some(commands) = offers.commands.take() {
                let shelf = self
                    .shelves
                    .entry((agent.id(), folder.to_owned()))
                    .or_default();
                let changed = shelf.commands.as_ref() != Some(&commands);
                shelf.commands = Some(commands);
                shelf.at = Some(Instant::now());
                if changed && agent.acp().is_some() {
                    let news = News::Commands {
                        agent: agent.id().into(),
                        folder: folder.into(),
                        commands: shelf.commands.clone(),
                    };
                    self.clients.tell_all(&self.clients.everyone(), &news);
                }
            }
            self.learn(agent, offers)?;
        }
        Ok(())
    }

    fn learn(&mut self, agent: Agent, mut offers: Offers) -> Result<()> {
        let mut notify = false;
        if let Some(initial) = offers.initial.take()
            && !self.defaults.contains_key(agent.id())
        {
            self.defaults.insert(agent.id(), initial);
            notify = true;
        }
        if agent.acp().is_some() {
            // Some agents list effort levels only for the selected model.
            let previous = &self.models[agent.id()];
            for model in &mut offers.models {
                if model.efforts.is_empty()
                    && offers.current.as_deref() != Some(&model.id)
                    && let Some(old) = previous.iter().find(|m| m.id == model.id)
                {
                    model.efforts.clone_from(&old.efforts);
                }
            }
        }
        if !offers.models.is_empty() && self.models[agent.id()] != offers.models {
            let fact = format!("models {}", agent.id());
            self.journal.learn(&fact, &offers.models)?;
            self.models.insert(agent.id(), offers.models);
            notify = true;
        }
        if notify {
            let row = News::Agent(self.agent(agent));
            self.clients.tell_all(&self.clients.everyone(), &row);
        }
        Ok(())
    }

    /// Tells what is known at once; an answer of the agent comes later.
    fn commands(&mut self, client: u64, agent: Agent, folder: String) {
        let shelf = self
            .shelves
            .entry((agent.id(), folder.clone()))
            .or_default();
        let asks = shelf.due(Instant::now());
        if shelf.commands.is_some() || !asks {
            let news = News::Commands {
                agent: agent.id().into(),
                folder: folder.clone(),
                commands: shelf.commands.clone(),
            };
            self.clients.tell(client, &news);
        }
        if !asks {
            return;
        }
        if let Some(waiting) = &mut shelf.asking {
            return waiting.push(client);
        }
        shelf.asking = Some(vec![client]);
        let to_me = self.to_me.clone();
        thread::spawn(move || {
            let home = || crate::wsl::agent_home().map(|h| client::place::wire(&h));
            let place = match folder.is_empty() {
                true => home().unwrap_or_default(),
                false => folder.clone(),
            };
            let mut servers = tools::Known::default();
            let offers = offers::ask(agent, &place, |list| servers.hear(list));
            let offers = offers.map_err(|e| eprintln!("{} offers: {e:#}", agent.id()));
            let _ = to_me.send(In::Offered {
                agent,
                folder,
                offers: offers.ok(),
                servers,
            });
        });
    }

    fn find(&self, client: u64, folder: String, words: String) {
        let files = self.files.clone();
        self.aside(client, move |tell| {
            let files = files.find(Path::new(&folder), &words, FOUND);
            tell(News::Found {
                folder,
                words,
                files,
            });
        });
    }

    fn grep(&mut self, client: u64, folder: String, words: String) {
        let ends = Arc::new(AtomicBool::new(false));
        if let Some(before) = self.greps.insert(client, ends.clone()) {
            before.store(true, Ordering::Relaxed);
        }
        self.aside(client, move |tell| {
            let (lines, more) = crate::files::grep(Path::new(&folder), &words, &ends);
            if !ends.load(Ordering::Relaxed) {
                tell(News::Lines {
                    folder,
                    words,
                    lines,
                    more,
                });
            }
        });
    }

    /// Works out what a client asked for beside the loop. `make` may tell more than once.
    fn aside(&self, client: u64, make: impl FnOnce(&dyn Fn(News)) + Send + 'static) {
        let to_me = self.to_me.clone();
        thread::spawn(move || make(&|news| _ = to_me.send(In::Ready(client, news))));
    }

    /// However many ask, the agents are asked once and not again too soon.
    fn ask_plans(&mut self, client: u64) {
        let asked = self.plans_asked.map(|at| at.elapsed());
        if self.asks_plans || asked.is_some_and(|age| age < self.limits.plans) {
            return self.known_plans(client);
        }
        (self.asks_plans, self.plans_asked) = (true, Some(Instant::now()));
        self.show_plans();
        let (to_me, old) = (self.to_me.clone(), self.plans.clone());
        let reads = self.codex_reads.clone();
        let home = self.home.clone();
        thread::spawn(move || _ = to_me.send(In::Plans(plans::ask(old, reads, &home))));
    }

    fn start_count(&mut self) {
        if let Some(days) = self.token_reads.start(Instant::now()) {
            let to_me = self.to_me.clone();
            thread::spawn(move || {
                let used = tokens::used(&days);
                let _ = to_me.send(In::Tokens(days, used));
            });
        }
    }

    fn agent(&self, agent: Agent) -> AgentRow {
        let (_, bridge) = agent.begin(
            &agents::Begin::New(String::new()),
            &Default::default(),
            "",
            vec![],
        );
        AgentRow {
            agent: agent.id().into(),
            name: agent.name().into(),
            installed: programs::find(agent.id()).is_some(),
            acp: agent.acp().map(|row| {
                let command = |args: &[&str]| {
                    std::iter::once(row.bin)
                        .chain(args.iter().copied())
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                };
                Box::new(talk::wire::AcpInfo {
                    modes: row.allowed(),
                    install: programs::installer(row).unwrap_or_default().into(),
                    site: row.site.into(),
                    minimum: row.from.into(),
                    login: command(row.login),
                    resume: if row.again.is_empty() {
                        vec![]
                    } else {
                        command(row.again)
                    },
                })
            }),
            can: bridge.can(),
            models: programs::models(agent, &self.models[agent.id()]),
            usual: self
                .defaults
                .get(agent.id())
                .cloned()
                .unwrap_or_else(|| agent.usual()),
        }
    }

    /// Ends the agent that was started ahead, unless it is of this chat.
    fn failed_ahead(&mut self) -> Result<()> {
        for c in self.chats.values().filter(|c| c.ahead().is_some()) {
            if let Some(client) = c.ahead_client
                && let Some(Body::Error(problem)) = c.kept.talk.items().last().map(|i| &i.body)
            {
                self.clients.tell(
                    client,
                    &News::StartFailed {
                        chat: c.kept.id.clone(),
                        problem: problem.clone(),
                    },
                );
            }
        }
        self.drop_ahead(None)
    }

    fn drop_ahead(&mut self, but: Option<&str>) -> Result<()> {
        let ahead = self.chats.iter().filter(|(_, c)| c.ahead().is_some());
        let ahead: Vec<String> = ahead.map(|(id, _)| id.clone()).collect();
        for id in ahead.iter().filter(|id| Some(id.as_str()) != but) {
            if let Some(mut chat) = self.remove_chat(id) {
                chat.close(&self.home);
            }
            self.touched.remove(id);
            self.journal.remove(id)?;
        }
        Ok(())
    }

    /// The end of what a job of a chat has printed.
    fn printed(&self, client: u64, chat: &str, job: &str) -> Option<Refusal> {
        let Some(c) = self.chats.get(chat) else {
            return Some(Refusal::NoChat);
        };
        let jobs = &c.kept.talk.head().jobs;
        // One that ended just now is no trouble: nobody pressed anything.
        let log = jobs.iter().find(|j| j.id == job)?.log.clone();
        let (chat, job) = (chat.to_owned(), job.to_owned());
        self.aside(client, move |tell| {
            let text = log.map(|log| crate::files::end_of(Path::new(&log), PRINTED));
            tell(News::Job { chat, job, text });
        });
        None
    }

    fn finish_close(&mut self, id: &str) -> Result<()> {
        if let Some((_, mut chat)) = self.closing.remove(id) {
            chat.let_go();
            self.journal.save(|to| chat.save(to))?;
        }
        Ok(())
    }

    /// Brings a closed chat back; one that is open stays as it is.
    fn reopen(&mut self, id: &str) -> Result<()> {
        if self
            .closing
            .get(id)
            .is_some_and(|(until, _)| *until <= Instant::now())
        {
            self.finish_close(id)?;
        }
        if self.closed.contains_key(id)
            && !self.chats.contains_key(id)
            && let Some(kept) = self.journal.reopen::<Kept>(id)?
            && let Some(mut chat) = self
                .closing
                .remove(id)
                .map(|p| p.1)
                .or_else(|| Chat::load(kept))
        {
            self.closed.remove(id);
            chat.reopened();
            // The caller can send the restored row in the same inbox batch.
            self.save_now = true;
            if chat
                .kept
                .family
                .parent
                .as_ref()
                .is_some_and(|p| !self.chats.contains_key(p))
            {
                chat.family().parent = None;
                chat.family().owes = false;
            }
            chat.family().closed_with = None;
            self.chats.insert(id.to_owned(), chat);
            self.touched.insert(id.to_owned());
            let children = self
                .closed
                .iter()
                .filter(|(_, c)| c.closed_with.as_deref() == Some(id))
                .map(|(key, _)| key.clone())
                .collect::<Vec<_>>();
            for child in children {
                self.reopen(&child)?;
            }
        }
        Ok(())
    }

    /// Leave both tables untouched. A later write with only part
    /// of this history could replace rows that are recoverable.
    fn unreadable(&mut self, id: &str) {
        self.remove_chat(id);
        self.touched.remove(id);
        self.tell_rows(None, vec![], vec![id.to_owned()]);
    }

    /// The items of a chat are read when they are needed.
    fn fill(&mut self, id: &str) -> Result<bool> {
        let Some(chat) = self.chats.get_mut(id) else {
            return Ok(false);
        };
        if !chat.is_loaded() {
            let Some(items) = self.journal.items(id)? else {
                self.unreadable(id);
                return Ok(false);
            };
            chat.fill(items);
        }
        Ok(true)
    }

    fn asked(&mut self, client: u64, request: Request) -> Result<Option<Refusal>> {
        self.asked_checked(
            client,
            WindowCall {
                id: 0,
                request,
                mark: None,
                target_opening: None,
            },
            vec![],
        )
    }

    fn asked_checked(
        &mut self,
        client: u64,
        call: WindowCall,
        stamps: Vec<crate::chat::attachments::Stamp>,
    ) -> Result<Option<Refusal>> {
        let WindowCall {
            id: to,
            mark,
            request,
            ..
        } = call;
        if let Request::Hello { version } = request {
            if let Some(client) = self.clients.get(client) {
                client.known = version == VERSION;
            }
            if version != VERSION {
                return Ok(Some(Refusal::Version));
            }
            for agent in Agent::ALL {
                self.clients.tell(client, &News::Agent(self.agent(agent)));
            }
            self.known_plans(client);
            self.clients.tell(client, &self.work.news());
            let projects = News::Projects(self.projects.clone());
            self.clients.tell(client, &projects);
            // A first trial window can show imported projects without
            // starting Codex. The search request still scans all profiles.
            if !client::defer_probes() || !self.past_asked.is_empty() {
                self.look_for_past(None);
            }
            let rows = self.chats.values().filter(|c| c.visible());
            let rows = rows.map(Chat::row).collect();
            self.tell_rows(Some(client), rows, vec![]);
            return Ok(None);
        }
        // The remote view may be behind. Validate against the same snapshot
        // that performs the action, before the ordinary auto-reopen path.
        let request = if let Request::PhoneDo {
            chat,
            agent,
            expected,
            watch,
            action,
        } = request
        {
            use talk::wire::PhoneAction;
            let Some(current) = self.chats.get(&chat).filter(|c| c.visible()) else {
                return Ok(Some(Refusal::NoChat));
            };
            if current.kept.agent != agent
                || current.kept.settings != expected
                || current.kept.terminal.is_some()
                || watch.is_some_and(|watch| {
                    let talk = &current.kept.talk;
                    current.live.is_some()
                        || current.kept.folder != watch.folder
                        || talk.session != watch.session
                        || current.list_turn() != watch.turn
                        || current.public_questions().first() != watch.ask.as_ref()
                })
            {
                return Ok(Some(Refusal::Over));
            }
            match action {
                PhoneAction::New(next) => Request::New {
                    chat: next,
                    agent,
                    folder: current.kept.folder.clone(),
                    settings: talk::Settings {
                        model: expected.model,
                        ..Default::default()
                    },
                },
                PhoneAction::Send(message) => Request::Send {
                    chat,
                    message,
                    now: false,
                },
                PhoneAction::Stop(turn) => Request::Stop { chat, turn },
                PhoneAction::Answer { ask, answer } => Request::Answer { chat, ask, answer },
                PhoneAction::Set(settings) => Request::Set { chat, settings },
            }
        } else {
            request
        };
        if let Some(guest) = client::wsl::current()
            && !crate::wsl::accepts(&guest.paths, &request)
        {
            return Ok(Some(Refusal::Unknown));
        }
        if matches!(
            request,
            Request::Schedule {
                when: talk::dispatch::When::After(_),
                ..
            }
        ) && !self.clients.get(client).is_some_and(|c| c.known)
        {
            return Ok(Some(Refusal::Unknown));
        }
        let id = match &request {
            // These names belong to private, read-only window archives.
            Request::New { chat, .. }
            | Request::Ahead { chat, .. }
            | Request::Copy { chat, .. }
            | Request::Open { chat, .. }
                if talk::snapshot::is_view(chat) || self.reviews.reserved(chat) =>
            {
                return Ok(Some(Refusal::Exists));
            }
            Request::Receipt { of } => return Ok(self.receipt(client, to, *of)),
            Request::PhoneDo { .. } => unreachable!(),
            Request::PhoneTheme { .. } | Request::Phone { .. } => return Ok(Some(Refusal::Unknown)),
            Request::Terminal { chat, .. } if self.reviews.locked(chat) => {
                return Ok(Some(Refusal::InUse));
            }
            Request::Terminal {
                version,
                chat,
                agent,
                session,
                lease,
            } => {
                if *version != VERSION {
                    return Ok(Some(Refusal::Version));
                }
                let Ok(id) = uuid::Uuid::parse_str(lease) else {
                    return Ok(Some(Refusal::Unknown));
                };
                if !crate::terminal::held(&self.home, id).unwrap_or(false) {
                    return Ok(Some(Refusal::Unknown));
                }
                self.fill(chat)?;
                let Some(c) = self.chats.get_mut(chat) else {
                    return Ok(Some(Refusal::NoChat));
                };
                if c.kept.run.is_none() && Self::other(&past::opened(), c).is_some() {
                    return Ok(Some(Refusal::InUse));
                }
                if let Err(no) = c.release(agent, session, lease) {
                    return Ok(Some(no));
                }
                self.touched.insert(chat.clone());
                self.save_now = true;
                return Ok(None);
            }
            Request::Language {
                version,
                choice,
                initial,
            } => {
                if *version != VERSION {
                    return Ok(Some(Refusal::Version));
                }
                match crate::language::apply(&self.journal, *choice, *initial) {
                    Ok((choice, changed)) => {
                        let mut ids = if changed {
                            self.clients.everyone()
                        } else {
                            Vec::new()
                        };
                        if !ids.contains(&client) {
                            ids.push(client);
                        }
                        self.clients.tell_all(&ids, &News::Language { choice });
                        return Ok(None);
                    }
                    Err(e) => {
                        eprintln!("language: {e:#}");
                        return Ok(Some(Refusal::LanguageUnavailable));
                    }
                }
            }
            Request::Agents => {
                let changed = programs::reload(&self.home);
                if changed.contains("codex") {
                    self.codex_profile_changed();
                }
                self.cancel_changed(&changed);
                self.catalogues.retain(|agent, _| !changed.contains(agent));
                if let Some(guest) = client::wsl::current() {
                    let reply = self.to_me.clone();
                    thread::spawn(move || {
                        if let Ok(true) = guest.refresh(&crate::wsl::names()) {
                            let _ = reply.send(In::ProgramsChanged);
                        }
                    });
                }
                for agent in Agent::ALL {
                    let news = News::Agent(self.agent(agent));
                    if changed.contains(agent.id()) {
                        self.clients.tell_all(&self.clients.everyone(), &news);
                    } else {
                        self.clients.tell(client, &news);
                    }
                }
                return Ok(None);
            }
            Request::Branches { folder } => {
                let folder = folder.clone();
                self.aside(client, move |tell| {
                    let (trees, branches) = repo::branches(Path::new(&folder)).unwrap_or_default();
                    tell(News::Branches {
                        folder,
                        trees,
                        branches,
                    });
                });
                return Ok(None);
            }
            Request::Secret { ticket, step } => return Ok(self.secret_step(client, ticket, *step)),
            Request::Viewing { chat } => {
                if let Some(window) = self.clients.get(client) {
                    window.viewing.clone_from(chat);
                }
                self.secret_deadline(Instant::now());
                return Ok(None);
            }
            Request::Kit { version, .. } if *version != VERSION => {
                return Ok(Some(Refusal::Version));
            }
            Request::Kit { .. } => {
                if let Request::Kit {
                    caller,
                    folder,
                    command,
                    ..
                } = request
                {
                    self.kit(client, caller, folder, command);
                }
                return Ok(None);
            }
            Request::Maintenance { transition } => {
                let busy: Vec<_> = self
                    .chats
                    .values()
                    .filter(|chat| chat.busy_for_update())
                    .map(Chat::row)
                    .map(|r| {
                        let name: String = r
                            .title
                            .words()
                            .unwrap_or(&r.agent)
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(100)
                            .collect();
                        format!("{} · {name}", r.chat)
                    })
                    .collect();
                let windows = self.clients.everyone().len();
                let preparing = self.opening_trees != 0
                    || self.using_reset()
                    || !self.briefing.is_empty()
                    || !self.earlier.is_empty()
                    || !self.starters.is_empty()
                    || !self.closing.is_empty();
                let leaving = transition.is_some_and(|t| {
                    let compatible = t.next == Some(VERSION);
                    !preparing
                        && (compatible || windows == 0)
                        && (busy.is_empty() || !t.idle && (compatible || t.next.is_none()))
                });
                if leaving {
                    for chat in self.chats.values_mut() {
                        chat.retire_after_update();
                    }
                    self.save_now = true;
                    self.leaves = true;
                }
                self.replies.push((
                    client,
                    News::Maintenance(talk::wire::Maintenance {
                        version: VERSION,
                        busy,
                        windows,
                        preparing,
                        leaving,
                    }),
                ));
                return Ok(None);
            }
            Request::Shutdown { version } => {
                if *version != VERSION {
                    return Ok(Some(Refusal::Version));
                }
                self.stopping = true;
                self.leaves = true;
                return Ok(None);
            }
            Request::Leave => {
                self.leaves = true;
                return Ok(None);
            }
            Request::Commands {
                agent,
                folder,
                model,
            } => {
                let Some(agent) = Agent::find(agent) else {
                    return Ok(Some(Refusal::NoAgent));
                };
                if agent.acp().is_some() {
                    let worker = self.catalogue(agent);
                    if !worker.request(client, folder.clone(), model.clone()) {
                        self.clients.tell(
                            client,
                            &News::Commands {
                                agent: agent.id().into(),
                                folder: folder.clone(),
                                commands: None,
                            },
                        );
                    }
                } else {
                    self.commands(client, agent, folder.clone());
                }
                return Ok(None);
            }
            Request::Tools { folder, tag } => {
                self.clients.tell(
                    client,
                    &News::Tools(tools::list(&self.shelves, folder, *tag)),
                );
                return Ok(None);
            }
            Request::WorkSettings { before, after } => return self.work_settings(*before, *after),
            Request::Ports { chat, turn, tag } => {
                self.read_ports(client, chat, *turn, *tag);
                return Ok(None);
            }
            Request::StopLarge { chat, token } => return Ok(self.stop_large(chat, token)),
            Request::ContinueAfterLimit {
                chat,
                expected,
                until,
                russian,
            } => {
                return self.arm_limit(chat, expected, *until, *russian);
            }
            Request::UseReset { offer } => return self.use_reset(client, *offer),
            Request::Plans => {
                self.ask_plans(client);
                return Ok(None);
            }
            Request::Tokens { days } => {
                if !tokens::valid(days) {
                    return Ok(Some(Refusal::Unknown));
                }
                if let Some(used) = self.token_reads.request(client, days, Instant::now()) {
                    self.clients.tell(
                        client,
                        &News::Tokens {
                            days: days.clone(),
                            used: used.used,
                            models: used.models,
                        },
                    );
                } else {
                    self.start_count();
                }
                return Ok(None);
            }
            Request::Past { words } => {
                self.find_past(client, words.clone());
                return Ok(None);
            }
            Request::Remember { past, change } => return self.remember_session(past, change),
            Request::TerminalSessions { probes, generation } => {
                self.terminal_waits.remove(&client);
                if probes.is_empty() {
                    return Ok(None);
                }
                self.look_for_past(Some(probes));
                self.acp_past(Some(probes));
                let opened = past::opened();
                let all = self.all_past(&opened);
                let sessions = past::terminals::sessions(probes, &all, &opened);
                self.clients.tell(
                    client,
                    &News::TerminalSessions {
                        generation: *generation,
                        sessions,
                    },
                );
                if probes
                    .iter()
                    .any(|p| self.past_asks.contains(p.agent.as_str()))
                {
                    self.terminal_waits
                        .insert(client, (*generation, probes.clone()));
                }
                return Ok(None);
            }
            Request::Project { path, turn } => {
                #[cfg(windows)]
                let path = &client::place::wire(Path::new(path));
                self.projects.turn(path, *turn);
                self.tell_projects()?;
                return Ok(None);
            }
            Request::Recover { past } => return self.recover(client, past),
            Request::Open {
                chat,
                agent,
                session,
                folder,
                title,
                terminal_opened,
            } => {
                let Some(known) = Agent::find(agent) else {
                    return Ok(Some(Refusal::NoAgent));
                };
                if let Some(is) = self.chat_of(agent, session) {
                    let closed = self.closed.contains_key(&is);
                    self.reopen(&is)?;
                    if closed
                        && let Some(at) = terminal_opened
                        && let Some(chat) = self.chats.get_mut(&is)
                    {
                        chat.shown_at((*at).min(now()));
                    }
                    self.touched.insert(is.clone());
                    self.tell(&is)?;
                    let asked = chat.clone();
                    self.clients.tell(client, &News::Is { asked, chat: is });
                    return Ok(None);
                }
                if self.chats.contains_key(chat) || self.journal.contains(chat)? {
                    return Ok(Some(Refusal::Exists));
                }
                let [folder, session, title] = [folder, session, title].map(String::clone);
                let mut new = Chat::found(chat.clone(), known, folder, session, title);
                if let Some(at) = terminal_opened {
                    new.shown_at((*at).min(now()));
                }
                self.chats.insert(chat.clone(), new);
                chat
            }
            Request::Follow { folder } => {
                let to_me = self.to_me.clone();
                self.watches.follow(client, folder.clone(), move |folder| {
                    let _ = to_me.send(In::Moved(folder));
                });
                return Ok(None);
            }
            Request::Changes { folder } => {
                let folder = folder.clone();
                self.aside(client, move |tell| {
                    let changes = repo::changes(Path::new(&folder)).map(Box::new);
                    tell(News::Changes { folder, changes });
                });
                return Ok(None);
            }
            Request::Merge { folder, path, tag } => {
                let (folder, path, tag) = (folder.clone(), path.clone(), *tag);
                self.aside(client, move |tell| {
                    let sides = repo::merge(Path::new(&folder), &path).map(Box::new);
                    tell(News::Merge { tag, sides });
                });
                return Ok(None);
            }
            Request::Commit { folder, commit } => {
                let (folder, commit) = (folder.clone(), commit.clone());
                self.aside(client, move |tell| {
                    let files = repo::commit(Path::new(&folder), &commit);
                    tell(News::Commit {
                        folder,
                        commit,
                        files,
                    });
                });
                return Ok(None);
            }
            Request::Review { chat, tag, action } => {
                self.review(client, chat, *tag, action);
                return Ok(None);
            }
            Request::Diffs {
                folder,
                scope,
                files,
            } => {
                if matches!(scope, talk::Scope::Turn { .. }) {
                    self.turn_diffs(client, folder, scope, files);
                    return Ok(None);
                }
                let (folder, scope, files) = (folder.clone(), scope.clone(), files.clone());
                self.aside(client, move |tell| {
                    repo::diffs(Path::new(&folder), &scope, files, |diffs| {
                        tell(News::Diffs {
                            folder: folder.clone(),
                            scope: scope.clone(),
                            diffs,
                        });
                    });
                });
                return Ok(None);
            }
            Request::Find { folder, words } => {
                self.find(client, folder.clone(), words.clone());
                return Ok(None);
            }
            Request::Recall { ticket, query } => {
                self.recall(client, *ticket, query.clone());
                return Ok(None);
            }
            Request::SuggestTitle { ticket, proposal } => {
                self.suggest_title(client, *ticket, proposal);
                return Ok(None);
            }
            Request::RenameIf { expected, name } => {
                return Ok(self.apply_title(client, expected, name));
            }
            Request::Grep { folder, words } => {
                self.grep(client, folder.clone(), words.clone());
                return Ok(None);
            }
            Request::Job { chat, job } => return Ok(self.printed(client, chat, job)),
            Request::Ahead {
                chat,
                agent,
                folder,
                settings,
            } => {
                let Some(agent) = Agent::find(agent) else {
                    return Ok(Some(Refusal::NoAgent));
                };
                self.drop_ahead(Some(chat))?;
                if !self.turn_room() {
                    return Ok(None);
                }
                if agent == Agent::Codex && self.codex_retry.is_some_and(|at| Instant::now() < at) {
                    self.clients.tell(
                        client,
                        &News::StartFailed {
                            chat: chat.clone(),
                            problem: talk::Problem {
                                why: talk::Why::Other,
                                text: "Codex didn't answer".into(),
                            },
                        },
                    );
                    return Ok(None);
                }
                if !self.chats.contains_key(chat) {
                    if self.journal.contains(chat)? {
                        return Ok(Some(Refusal::Exists));
                    }
                    let new = Chat::new(chat.clone(), agent, folder.clone(), settings.clone());
                    self.chats.insert(chat.clone(), new.started_ahead(client));
                    self.touched.insert(chat.clone());
                }
                return Ok(None);
            }
            Request::New {
                chat,
                agent,
                folder,
                settings,
            } if self
                .chats
                .get_mut(chat)
                .is_some_and(|c| c.takes_over(agent, folder, settings)) =>
            {
                chat
            }
            Request::New {
                chat,
                agent,
                folder,
                settings,
            } => {
                self.drop_ahead(None)?;
                if self.chats.contains_key(chat) || self.journal.contains(chat)? {
                    return Ok(Some(Refusal::Exists));
                }
                let Some(agent) = Agent::find(agent) else {
                    return Ok(Some(Refusal::NoAgent));
                };
                let new = Chat::new(chat.clone(), agent, folder.clone(), settings.clone());
                self.chats.insert(chat.clone(), new);
                chat
            }
            Request::Copy { chat, of, before } => {
                if self.chats.contains_key(chat) || self.journal.contains(chat)? {
                    return Ok(Some(Refusal::Exists));
                }
                self.fill(of)?;
                let Some(old) = self.chats.get_mut(of) else {
                    return Ok(Some(Refusal::NoChat));
                };
                let mut new = match old.copy(chat.clone(), before.as_deref()) {
                    Ok(new) => new,
                    Err(refusal) => return Ok(Some(refusal)),
                };
                new.update();
                self.chats.insert(chat.clone(), new);
                self.touched.insert(of.clone());
                chat
            }
            Request::Send { chat, .. }
            | Request::JoinQueue { chat, .. }
            | Request::Schedule { chat, .. }
            | Request::SendEarly { chat, .. }
            | Request::Goal { chat, .. }
            | Request::ResumeInterrupted { chat, .. }
            | Request::Pass { chat, .. }
            | Request::Rewrite { chat, .. }
            | Request::Unqueue { chat, .. }
            | Request::EditQueue { chat, .. }
            | Request::Clear { chat, .. }
            | Request::Deliver { chat, .. }
            | Request::Reorder { chat, .. }
            | Request::Answer { chat, .. }
            | Request::AnswerFiles { chat, .. }
            | Request::Stop { chat, .. }
            | Request::StopJob { chat, .. }
            | Request::Set { chat, .. }
            | Request::Watch { chat }
            | Request::WatchFrom { chat, .. }
            | Request::Unwatch { chat }
            | Request::History { chat, .. }
            | Request::Older { chat, .. }
            | Request::Outline { chat, .. }
            | Request::Look { chat, .. }
            | Request::Seen { chat }
            | Request::Rename { chat, .. }
            | Request::Pin { chat, .. }
            | Request::Unread { chat }
            | Request::Reopen { chat }
            | Request::Close { chat }
            | Request::CloseIf { chat, .. }
            | Request::StopAndClose { chat, .. } => chat,
            Request::Hello { .. } => unreachable!("answered above"),
        }
        .clone();
        if self.reviews.locked(&id)
            && !matches!(
                request,
                Request::Watch { .. }
                    | Request::WatchFrom { .. }
                    | Request::Unwatch { .. }
                    | Request::Seen { .. }
                    | Request::History { .. }
                    | Request::Older { .. }
                    | Request::Outline { .. }
                    | Request::Look { .. }
            )
        {
            return Ok(Some(Refusal::InUse));
        }
        if matches!(request, Request::Watch { .. } | Request::WatchFrom { .. }) {
            // What it is told whole must not come once more as a change.
            self.tell(&id)?;
        }
        if matches!(
            request,
            Request::Send { .. } | Request::Pass { .. } | Request::Reopen { .. }
        ) {
            self.reopen(&id)?;
        }
        // Seen and Unwatch often arrive in the same batch as Watch.
        // Neither one needs the body of the chat.
        let paged = matches!(
            request,
            Request::Watch { .. }
                | Request::WatchFrom { .. }
                | Request::Unwatch { .. }
                | Request::History { .. }
                | Request::Older { .. }
                | Request::Outline { .. }
                | Request::Look { .. }
                | Request::Seen { .. }
                | Request::Unread { .. }
                | Request::Reopen { .. }
                | Request::Rename { .. }
                | Request::Pin { .. }
        ) && self.chats.get(&id).is_some_and(Chat::can_page);
        if !paged {
            self.fill(&id)?;
        }
        if let Request::Watch { .. }
        | Request::WatchFrom { .. }
        | Request::Send { .. }
        | Request::JoinQueue { .. }
        | Request::Schedule { .. }
        | Request::SendEarly { .. }
        | Request::Goal { .. }
        | Request::ResumeInterrupted { .. }
        | Request::Pass { .. }
        | Request::Clear { .. }
        | Request::Rewrite { .. } = request
            && let Some(chat) = self.chats.get_mut(&id)
        {
            // Another program may have gone on with it.
            chat.has_more();
            let other = Self::other(&past::opened(), chat);
            chat.is_live(other);
            chat.look_around();
            self.touched.insert(id.clone());
        }
        if request.closing().is_some()
            && let Some(chat) = self.chats.get(&id)
        {
            // Check before touching any children. Another window may have
            // sent a message since the last list update or the first press.
            let current = match request {
                Request::StopAndClose { turn, .. }
                | Request::CloseIf {
                    mode: CloseMode::Stop(turn),
                    ..
                } => turn == chat.list_turn(),
                _ => chat.can_close(),
            };
            if !current {
                self.tell_rows(Some(client), vec![chat.row()], vec![]);
                return Ok(Some(Refusal::StillWorking));
            }
            if let Request::CloseIf {
                expected,
                mode,
                copy,
                ..
            } = request
            {
                let same =
                    expected.matches(self.revision[0], chat.opening, chat.created_by, client);
                let protected = mode == CloseMode::Sweep
                    && (!copy
                        || chat.watchers.iter().any(|id| *id != client)
                        || self.clients.viewers(&id).iter().any(|id| *id != client));
                if !same || copy != chat.is_bare_copy() || protected {
                    self.tell_rows(Some(client), vec![chat.row()], vec![]);
                    return Ok(Some(Refusal::InUse));
                }
            }
            self.close_children(client, &id)?;
        }
        if matches!(&request, Request::Goal { action, .. } if action.starts()) {
            self.admit_turns();
            if !self.turn_room() {
                return Ok(Some(Refusal::PendingWork));
            }
        }
        let mut claim = None;
        if let Request::Schedule {
            when: talk::dispatch::When::After(after),
            message,
            ..
        } = &request
        {
            if !self.accepts_after(&id, &message.id, after) {
                return Ok(Some(Refusal::Over));
            }
            if let Some(source) = self.chats.get(&after.chat).filter(|c| c.running(after)) {
                match source.new_claim(&id, &message.id) {
                    Ok(Some(key)) => claim = Some((after.chat.clone(), key)),
                    Ok(None) => return Ok(None),
                    Err(why) => return Ok(Some(why)),
                }
            }
        }
        let Some(chat) = self.chats.get_mut(&id) else {
            return Ok(Some(Refusal::NoChat));
        };
        if matches!(request, Request::Copy { .. } | Request::New { .. }) {
            chat.created_by = Some((client, to));
            if let Some(mark) = mark {
                let opening = talk::wire::Opening {
                    generation: self.revision[0],
                    opening: chat.opening,
                    creating: None,
                };
                let original = chat.kept.created;
                self.receipts.created.insert(mark, (opening, original));
                self.replies.push((
                    client,
                    News::Created {
                        to,
                        opening,
                        original,
                    },
                ));
            }
        }
        // Check after the folder worker, the latest session read and the
        // other-program probe. Never reopen a closed chat for a batch.
        let request = if let Request::ResumeInterrupted {
            expected,
            ticket,
            russian,
            ..
        } = request
        {
            if !chat.visible() || chat.row().interruption().as_ref() != Some(&expected) {
                return Ok(Some(Refusal::Over));
            }
            let talk = &chat.kept.talk;
            let head = talk.head();
            if !head.queue.is_empty()
                || !head.jobs.is_empty()
                || !head.asks.is_empty()
                || head.hold.is_some()
                || talk.ended() != talk::Ended::Broken
            {
                return Ok(Some(Refusal::PendingWork));
            }
            let last = talk.items().iter().rev().find_map(|i| match &i.body {
                Body::User(s) => Some(s.reached),
                _ => None,
            });
            if last != Some(talk::Reached::Taken)
                || ticket.is_empty()
                || talk.item(&ticket).is_some()
            {
                return Ok(Some(Refusal::Over));
            }
            let text = phrases::lang::using(russian, || {
                phrases::lang::book::GO_ON_FROM_WHERE_YOU_STOPPED.get()
            });
            Request::Send {
                chat: id.clone(),
                message: talk::Message {
                    id: ticket,
                    text: text.into(),
                    ..Default::default()
                },
                now: false,
            }
        } else {
            request
        };
        let starts = matches!(
            request,
            Request::Send { .. } | Request::Pass { .. } | Request::JoinQueue { .. }
        );
        // The parent may reach its agent while a fork is still opening.
        // Mark that boundary before handing either host another line.
        let advancing = match &request {
            Request::Send { message, .. } | Request::Pass { message, .. } => Some(&message.id),
            Request::JoinQueue { ticket, .. } => Some(ticket),
            _ => None,
        }
        .filter(|_| chat.agent().acp().is_some())
        .and_then(|turn| {
            chat.kept
                .talk
                .session
                .clone()
                .map(|session| (chat.agent(), session, turn.clone()))
        });
        let mut late = None;
        match request {
            Request::Pass { message, next, .. } => {
                late = chat.pass(message, next).err();
            }
            Request::Schedule {
                message, to, when, ..
            } => {
                late = chat.schedule(message, *to, when, now(), stamps).err();
                if late.is_none() {
                    self.drafts.arm(&id, chat, &mut self.touched);
                }
            }
            Request::Goal {
                expected, action, ..
            } => {
                late = chat.goal(&expected, &action).err();
            }
            Request::SendEarly { message, .. } => {
                late = chat.send_early(&message, now()).err();
                if late.is_none() {
                    self.drafts.arm(&id, chat, &mut self.touched);
                }
            }
            Request::JoinQueue {
                to,
                turn,
                expected,
                ticket,
                ..
            } => {
                late = chat.join_queue(&to, turn, &expected, ticket).err();
                if late.is_none() && chat.kept.family.following {
                    chat.family().owes = false;
                    chat.family().following = false;
                }
            }
            Request::Send { message, now, .. } => {
                late = chat.send(message, now).err();
                if late.is_none() && chat.kept.family.following {
                    chat.family().owes = false;
                    chat.family().following = false;
                }
            }
            Request::Rewrite {
                instead, message, ..
            } => {
                if let Err(refusal) = chat.rewrite(instead, message) {
                    return Ok(Some(refusal));
                }
            }
            Request::Reorder { message, place, .. } => chat.reorder(&message, place),
            // Each may come when there is nothing left to do it to.
            Request::Deliver {
                message,
                turn,
                target,
                ..
            } => {
                late = chat.deliver(&message, turn, target.as_deref()).err();
            }
            Request::Clear {
                turn,
                session,
                ticket,
                ..
            } => {
                late = chat
                    .clear(turn, session.as_deref(), ticket, &self.home)
                    .err();
            }
            Request::EditQueue {
                message,
                agent,
                ticket,
                ..
            } => {
                late = chat.edit_queued(&message, &agent, ticket).err();
                if late.is_none() && chat.later().is_none() {
                    self.drafts.unwatch(&id, &mut self.touched);
                }
            }
            Request::Unqueue { message, .. } => {
                let taken = chat.unqueue(&message);
                late = taken.is_none().then_some(Refusal::Sent);
            }
            Request::AnswerFiles { reply, .. } => {
                if !self.clients.get(client).is_some_and(|c| c.known) {
                    return Ok(Some(Refusal::Unknown));
                }
                late = chat.answer_files(*reply, stamps.len(), mark).err();
            }
            Request::Answer { ask, answer, .. } => {
                late = (!chat.answer(&ask, answer)).then(|| {
                    if chat.agent().acp().is_some() {
                        Refusal::NotWaiting
                    } else {
                        Refusal::Answered
                    }
                });
            }
            Request::StopJob { job, .. } => {
                if chat.agent().acp().is_some() {
                    return Ok(Some(Refusal::WholeAgent));
                }
                late = (!chat.stop_job(job)).then_some(Refusal::Over);
            }
            Request::Stop { turn, .. } => chat.stop(turn),
            Request::Set { settings, .. } => chat.set(settings),
            Request::Seen { .. } => chat.seen(),
            Request::Unread { .. } => chat.mark_unread(),
            Request::Rename { name, .. } => chat.rename(&name),
            Request::Pin { on, .. } => chat.pin(on),
            Request::Watch { .. } | Request::WatchFrom { .. } => {
                let from = match request {
                    Request::WatchFrom { start, .. } => Some(start),
                    _ => None,
                };
                let mut news = if paged {
                    let Some((start, items)) = self.journal.page(&id, |length| {
                        let start = reconnect_from(length.saturating_sub(TAIL), from);
                        start..length
                    })?
                    else {
                        self.unreadable(&id);
                        return Ok(Some(Refusal::NoChat));
                    };
                    News::Chat {
                        chat: id.clone(),
                        start,
                        items,
                        head: Box::new(chat.head()),
                    }
                } else {
                    whole(&id, chat, from)
                };
                if let News::Chat { head, .. } = &mut news {
                    head.watch = (to != 0).then_some(to);
                }
                self.clients.tell(client, &news);
                chat.watchers.retain(|w| *w != client);
                chat.watchers.push(client);
                return Ok(None);
            }
            Request::Unwatch { .. } => {
                chat.watchers.retain(|w| *w != client);
                chat.rest();
                return Ok(None);
            }
            Request::History { read, .. } => {
                let page = if paged {
                    match self.journal.history(&id, &read)? {
                        crate::journal::History::Page(page) => Some(page),
                        crate::journal::History::Gone => None,
                        crate::journal::History::Broken => {
                            self.unreadable(&id);
                            None
                        }
                    }
                } else {
                    let talk = &chat.kept.talk;
                    let all = talk.items();
                    let found = read.anchor().and_then(|key| talk.locate(key));
                    read.range(all.len(), found).map(|range| {
                        read.page(
                            range.start,
                            all[range.clone()].to_vec(),
                            all.len() - range.end,
                        )
                    })
                };
                self.clients.tell(
                    client,
                    &News::History {
                        chat: id,
                        ticket: read.ticket,
                        page,
                    },
                );
                return Ok(None);
            }
            Request::Older { before, count, .. } => {
                let page = |length| {
                    let end = before.min(length);
                    end.saturating_sub(count)..end
                };
                let (start, items) = if paged {
                    let Some(older) = self.journal.page(&id, page)? else {
                        self.unreadable(&id);
                        return Ok(Some(Refusal::NoChat));
                    };
                    older
                } else {
                    let all = chat.kept.talk.items();
                    let range = page(all.len());
                    (range.start, all[range].to_vec())
                };
                let news = News::Older {
                    chat: id,
                    start,
                    items,
                };
                self.clients.tell(client, &news);
                return Ok(None);
            }
            Request::Outline { before, .. } => {
                let mut index = talk::prompts::Outline::default();
                let first = if paged {
                    let Some((_, mut anchor)) = self.journal.page(&id, |length| {
                        before.min(length)..before.saturating_add(1).min(length)
                    })?
                    else {
                        self.unreadable(&id);
                        return Ok(Some(Refusal::NoChat));
                    };
                    let anchor = anchor.pop().map(|item| (item.id, item.at));
                    if anchor.is_some() && !self.journal.outline(&id, before, &mut index)? {
                        self.unreadable(&id);
                        return Ok(Some(Refusal::NoChat));
                    }
                    anchor
                } else {
                    let all = chat.kept.talk.items();
                    all.get(before).map(|anchor| {
                        for (n, item) in all[..before].iter().enumerate() {
                            index.push(n, item);
                        }
                        (anchor.id.clone(), anchor.at)
                    })
                };
                self.clients.tell(
                    client,
                    &News::Outline {
                        chat: id,
                        before,
                        first,
                        prompts: index.prompts,
                    },
                );
                return Ok(None);
            }
            Request::Look { words, .. } => {
                let items = chat.kept.talk.items();
                let places = match Phrase::new(&words) {
                    Some(phrase) if paged => {
                        let Some(places) = self.journal.matches(&id, &phrase)? else {
                            self.unreadable(&id);
                            return Ok(Some(Refusal::NoChat));
                        };
                        places
                    }
                    Some(phrase) => (0..items.len())
                        .filter(|&n| phrase.is_said(&items[n]))
                        .collect(),
                    None => vec![],
                };
                let news = News::Looked {
                    chat: id,
                    words,
                    places,
                };
                self.clients.tell(client, &news);
                return Ok(None);
            }
            Request::Close { .. } | Request::StopAndClose { .. } | Request::CloseIf { .. } => {
                // Even an immediate reopen of a still-running idle host
                // requires fresh confirmation of an outstanding draft.
                chat.pause_later(talk::dispatch::Paused::Interrupted);
                let wait = self.closing.len() < READY
                    && matches!(
                        request,
                        Request::Close { .. }
                            | Request::CloseIf {
                                mode: CloseMode::Close,
                                ..
                            }
                    )
                    && chat.pause_close();
                let spoken = wait || chat.close(&self.home);
                let ours = chat.kept.ours(false);
                self.touched.insert(id.clone());
                let at = now();
                if let Some(mark) = mark {
                    self.receipts.record(mark, None, at);
                }
                self.flush(Flush::Close {
                    id: &id,
                    keep_at: spoken.then_some(at),
                })?;
                let chat = self.remove_chat(&id).expect("the closing chat");
                self.touched.remove(&id);
                if spoken {
                    self.closed.insert(id.clone(), ours);
                    if wait {
                        self.closing
                            .insert(id.clone(), (Instant::now() + UNDO, chat));
                    }
                }
                self.tell_rows(None, vec![], vec![id]);
                return Ok(None);
            }
            _ => {}
        }
        if starts && late.is_none() {
            chat.restored_empty = false;
            if let Some((agent, session, turn)) = advancing {
                self.source_advanced(agent, &session, &turn);
            }
        }
        if late.is_none()
            && let Some((source, key)) = claim
            && let Some(source) = self.chats.get_mut(&source)
        {
            source.remember_claim(key);
        }
        self.save_now = true;
        self.order_turn(&id);
        self.touched.insert(id);
        Ok(late)
    }

    fn source_advanced(&mut self, agent: Agent, session: &str, turn: &str) {
        for chat in self.chats.values_mut().filter(|chat| chat.agent() == agent) {
            chat.went_on(session, turn);
        }
    }

    /// Tells the views, saves, and only then gives the agents their lines: a
    /// message is on the disk before the agent hears it.
    fn settle(&mut self) -> Result<()> {
        self.withdraw_files();
        self.check_starts()?;
        self.check_after();
        self.admit_turns();
        let mut withdrawn = false;
        for id in &self.touched {
            if self.chats.get_mut(id).is_some_and(Chat::review_delivery) {
                withdrawn = true;
            }
        }
        if withdrawn {
            self.save_now = true;
            self.admit_turns();
        }
        let now = Instant::now();
        let changed = self.touched.iter().filter_map(|id| self.chats.get(id));
        if changed.into_iter().any(Chat::is_unsaved) {
            self.unsaved.get_or_insert(now);
        }
        let late = self.unsaved.is_some_and(|t| now >= t + SAVE);
        if self.save_now || self.receipts.changed || late {
            self.save()?;
        }
        for (client, news) in std::mem::take(&mut self.replies) {
            self.clients.tell(client, &news);
        }
        for id in self.touched.clone() {
            let needed = self.chats.get(&id);
            let needed = needed.is_some_and(|c| c.is_needed(&self.chats));
            let Some(chat) = self.chats.get_mut(&id) else {
                continue;
            };
            chat.prepare_agent();
            if chat.begins() {
                let other = Self::other(&past::opened(), chat);
                if chat.wait_for(other, self.limits.waits, &self.home) {
                    continue;
                }
                chat.has_more();
            }
            if chat.reads() {
                self.read(&id);
                continue;
            }
            if let Some(large) = chat.shrinks() {
                let (to_me, chat) = (self.to_me.clone(), id.clone());
                thread::spawn(move || {
                    let small = |path: String| {
                        let picture = shrink::small(&path);
                        (path, picture)
                    };
                    let small = large.into_iter().map(small).collect();
                    let _ = to_me.send(In::Shrunk { chat, small });
                });
            }
            if chat.begins()
                && chat.agent() == Agent::Codex
                && self.codex_retry.is_some_and(|at| Instant::now() < at)
            {
                chat.setup_failed(&self.home);
                self.save_now = true;
                continue;
            }
            if self.preparing(&id, needed) {
                continue;
            }
            let Some(chat) = self.chats.get_mut(&id) else {
                continue;
            };
            let check_delivery = |delivery: crate::chat::Delivery<'_>| {
                self.drafts
                    .may_write(&id, delivery, &self.to_me, &self.home)
            };
            if let Some((host, spec)) = chat.drive(&self.home, check_delivery) {
                // Whoever comes after a crash has to know of the host.
                self.save()?;
                let tell = self.teller(&id, &host);
                link::start(&self.home, &host, spec, tell);
            } else if chat.ahead().is_some() && chat.kept.run.is_none() {
                self.failed_ahead()?;
            }
        }
        if self.save_now {
            self.save()?;
        }
        if now >= self.told + FRAME {
            self.flush(Flush::Frame)?;
            self.told = now;
            self.failed_starts();
        }
        Ok(())
    }

    fn tell_rows(&mut self, only: Option<u64>, mut rows: Vec<Row>, gone: Vec<String>) {
        for row in &mut rows {
            self.drafts.hide_claimed(row);
        }
        self.revision[1] += 1;
        let news = News::Rows {
            revision: self.revision,
            rows,
            gone,
        };
        match only {
            Some(client) => self.clients.tell(client, &news),
            None => self.clients.tell_list(&news, |id, chat| {
                self.chats
                    .get(chat)
                    .is_some_and(|c| c.watchers.contains(&id))
            }),
        }
    }

    fn tell(&mut self, id: &str) -> Result<()> {
        // A Watch can arrive in the same inbox batch as a permission.
        // Its initial snapshot has the same durability as a feed update.
        if self.save_now {
            self.save()?;
        }
        if let Some(chat) = self.chats.get_mut(id) {
            let update = chat.update();
            if let Some(row) = self.change(id, update) {
                self.tell_rows(None, vec![row], vec![]);
            }
        }
        Ok(())
    }

    /// Chat::update records the changed item positions for the journal.
    /// On a state transition commit those positions and the bridge together
    /// before a window sees the question, answer or end of turn. Ordinary
    /// streaming frames still share one periodic write.
    fn flush(&mut self, how: Flush<'_>) -> Result<()> {
        let touched = std::mem::take(&mut self.touched);
        let pending: Vec<_> = touched
            .iter()
            .filter_map(|id| self.chats.get_mut(id).map(|chat| (id, chat.update())))
            .collect();
        match how {
            Flush::Frame => {}
            Flush::Save => self.commit_changes(None)?,
            Flush::Whole { id, page } => {
                self.commit_changes(None)?;
                // The first row back from a terminal must already have
                // its full history, just like rows following a delta.
                self.clients.tell_all(&self.chats[id].watchers, page);
            }
            Flush::Close { id, keep_at } => self.commit_changes(Some((id, keep_at)))?,
        }
        let rows: Vec<_> = pending
            .into_iter()
            .filter_map(|(id, update)| self.change(id, update))
            .collect();
        // An early save still leaves the chats to be driven by settle.
        if !matches!(how, Flush::Frame) {
            self.touched = touched;
        }
        if !rows.is_empty() {
            self.tell_rows(None, rows, vec![]);
        }
        Ok(())
    }

    fn change(&mut self, id: &str, update: talk::Update) -> Option<Row> {
        let chat = self.chats.get_mut(id)?;
        if update.cut == Some(0)
            && update
                .items
                .iter()
                .any(|(_, item)| matches!(item.body, talk::Body::Note(talk::Note::Cleared)))
        {
            self.past_asked.remove(chat.kept.agent.as_str());
            if let Some(list) = self.acp_lists.get_mut(chat.kept.agent.as_str()) {
                list.asked = None;
            }
        }
        if !update.is_empty() && !chat.watchers.is_empty() {
            let news = News::Update {
                chat: id.to_owned(),
                update: Box::new(update),
            };
            self.clients.tell_all(&chat.watchers, &news);
        }
        let mut row = chat.row();
        self.drafts.hide_claimed(&mut row);
        let changed = chat.visible() && chat.told.as_ref() != Some(&row);
        if changed {
            if row.status == talk::Status::Idle
                && chat.told.as_ref().is_some_and(|old| {
                    old.status != row.status
                        || old.updated != row.updated
                        || old.background != row.background
                })
            {
                self.token_reads.changed();
            }
            chat.told = Some(row.clone());
        }
        if chat.is_unsaved() {
            self.unsaved.get_or_insert_with(Instant::now);
        }
        chat.rest();
        changed.then_some(row)
    }

    fn save(&mut self) -> Result<()> {
        self.flush(Flush::Save)
    }

    fn commit_changes(&mut self, closing: Option<(&str, Option<Time>)>) -> Result<()> {
        let mut chats: Vec<&mut Chat> =
            self.chats.values_mut().filter(|c| c.is_unsaved()).collect();
        if !chats.is_empty() || self.receipts.changed || closing.is_some() {
            self.journal.save(|to| {
                self.receipts.save(to)?;
                chats.iter_mut().try_for_each(|c| c.save(to))?;
                if let Some((id, keep_at)) = closing {
                    to.close(id, keep_at)?;
                }
                Ok(())
            })?;
            self.receipts.changed = false;
            chats.iter_mut().for_each(|c| c.saved());
        }
        (self.unsaved, self.save_now) = (None, false);
        Ok(())
    }

    /// Does what is due by the clock, and says when to look again.
    fn clock(&mut self) -> Result<Option<Instant>> {
        let mut next = vec![];
        let now_ = Instant::now();
        next.extend(self.review_deadline(now_));
        next.extend(self.secret_deadline(now_));
        let mut due = vec![];
        for (id, (at, _)) in &self.closing {
            if *at <= now_ {
                due.push(id.clone());
            } else {
                next.push(*at);
            }
        }
        for id in due {
            self.finish_close(&id)?;
        }
        next.extend(self.clients.expire(Instant::now()));
        next.extend(self.report_due()?);
        let wall = now();
        if let Some(at) = self.receipts.expires() {
            if at <= wall {
                self.receipts.trim(wall);
                next.push(now_);
            } else {
                next.push(now_ + Duration::from_millis((at - wall).min(120_000)));
            }
        }
        self.work_clock(&mut next, now_, wall);
        let draft_due = self.draft_clock(&mut next, now_, wall);
        let mut retries = Vec::new();
        let mut returned = Vec::new();
        let check = self.check_terminals <= Instant::now();
        if check {
            self.check_terminals = Instant::now() + Duration::from_millis(500);
        }
        for (chat, c) in &self.chats {
            if let Some(lease) = &c.kept.terminal {
                next.push(self.check_terminals);
                if check
                    && !self.reading.contains(chat)
                    && let Ok(id) = uuid::Uuid::parse_str(lease)
                    && matches!(crate::terminal::held(&self.home, id), Ok(false))
                {
                    returned.push(chat.clone());
                }
            }
            if let Some(at) = c.retry_at() {
                if at <= wall {
                    retries.push(chat.clone());
                } else {
                    next.push(Instant::now() + Duration::from_millis((at - wall).min(300_000)));
                }
            }
        }
        for chat in returned {
            if !self.fill(&chat)? {
                continue;
            }
            self.chats.get_mut(&chat).unwrap().returned();
            self.touched.insert(chat);
            self.save_now = true;
            next.push(Instant::now());
        }
        for chat in retries {
            if !self.fill(&chat)? {
                continue;
            }
            self.chats.get_mut(&chat).unwrap().retry_delivery();
            self.touched.insert(chat);
            self.save_now = true;
        }
        let waits = self.limits.waits;
        let ahead = self.chats.values().find_map(Chat::ahead);
        match ahead.map(|since| since + waits.ahead) {
            Some(till) if till <= Instant::now() => self.drop_ahead(None)?,
            till => next.extend(till),
        }
        let mut ready = Vec::new();
        let mut expired_ahead = false;
        for (id, chat) in &mut self.chats {
            // The final save or the loss of a client may have been the last
            // thing preventing the transcript from going back to disk.
            if chat.is_loaded()
                && chat.watchers.is_empty()
                && !self.touched.contains(id)
                && !self.reading.contains(id)
            {
                chat.rest();
            }
            if let Some(deadline) = chat.host_deadline(self.limits.setup) {
                if deadline <= Instant::now() {
                    chat.abandon_start(&self.home);
                    expired_ahead |= chat.ahead().is_some();
                    self.touched.insert(id.clone());
                    self.save_now = true;
                    continue;
                }
                next.push(deadline);
            }
            if let Some((phase, left)) = chat.setup_left(self.limits.setup) {
                if left.is_zero() {
                    if phase == agents::Setup::Greeting && chat.agent() == Agent::Codex {
                        self.codex_retry = Some(Instant::now() + Duration::from_secs(20));
                    }
                    chat.setup_failed(&self.home);
                    expired_ahead |= chat.ahead().is_some();
                    self.touched.insert(id.clone());
                    self.save_now = true;
                    continue;
                }
                next.push(Instant::now() + left);
            }
            if let Some(left) = chat.reply_left() {
                if left.is_zero() {
                    chat.expire_replies(&self.home);
                    self.touched.insert(id.clone());
                    self.save_now = true;
                } else {
                    next.push(Instant::now() + left);
                }
            }
            next.extend(chat.clock(waits));
            match chat.silent_at(waits) {
                Some(till) if till <= Instant::now() => {
                    chat.is_silent();
                    self.touched.insert(id.clone());
                }
                till => next.extend(till),
            }
            if chat.look() {
                self.touched.insert(id.clone());
            }
            next.extend(chat.looks_at());
            match chat.waits_till() {
                Some(till) if till <= Instant::now() => _ = self.touched.insert(id.clone()),
                till => next.extend(till),
            }
            if let Some(since) = chat.ready_since() {
                ready.push((since, chat));
            }
        }
        let slots = READY - self.closing.len();
        if ready.len() > slots {
            ready.select_nth_unstable_by_key(slots, |(since, _)| std::cmp::Reverse(*since));
            for (_, chat) in &mut ready[slots..] {
                chat.release_idle_agent();
            }
        }
        if expired_ahead {
            self.failed_ahead()?;
        }
        next.extend(self.unsaved.map(|t| t + SAVE));
        next.extend(self.files.rest());
        if !self.touched.is_empty() {
            next.push(self.told + FRAME);
        }
        if !self.clients.is_empty()
            || self.using_reset()
            || self.reviews.working()
            || draft_due
            || self.work.awaiting_limit()
            || !self.closing.is_empty()
            || !self.chats.values().all(Chat::is_quiet)
        {
            self.alone = None;
        } else {
            let till = *self.alone.get_or_insert_with(Instant::now) + self.limits.alone;
            if till <= Instant::now() {
                self.chats.values_mut().for_each(Chat::let_go);
                self.leaves = true;
            }
            next.push(till);
        }
        Ok(next.into_iter().min())
    }
}

fn reconnect_from(tail: usize, from: Option<usize>) -> usize {
    // A reconnect stays bounded even if the whole journal was open.
    from.filter(|&n| n <= tail && tail - n <= 4 * TAIL)
        .unwrap_or(tail)
}

fn whole(id: &str, chat: &Chat, from: Option<usize>) -> News {
    let talk = &chat.kept.talk;
    let items = talk.items();
    let start = reconnect_from(begins(items), from);
    News::Chat {
        chat: id.to_owned(),
        start,
        items: items[start..].to_vec(),
        head: Box::new(chat.head()),
    }
}

/// Bound the first watch even when one turn has thousands of steps.
pub(crate) fn begins(items: &[Item]) -> usize {
    items.len().saturating_sub(TAIL)
}

/// Keep the log and the set of names bounded even for a broken adapter.
fn first_unknown<'a>(seen: &'a mut BTreeSet<String>, agent: Agent, kind: &str) -> Option<&'a str> {
    if seen.len() >= 512 {
        return None;
    }
    let kind = if kind.is_empty()
        || kind.len() > 128
        || !kind
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" _./-:$".contains(&b))
    {
        "malformed message"
    } else {
        kind
    };
    let name = format!("{}: {kind}", agent.id());
    if !seen.insert(name.clone()) {
        return None;
    }
    seen.get(&name).map(String::as_str)
}

#[test]
fn a_new_name_is_logged_once_per_agent_and_never_as_a_second_line() {
    let mut seen = BTreeSet::new();
    assert_eq!(
        first_unknown(&mut seen, Agent::Codex, "request x/y"),
        Some("codex: request x/y")
    );
    assert_eq!(first_unknown(&mut seen, Agent::Codex, "request x/y"), None);
    assert_eq!(
        first_unknown(&mut seen, Agent::Claude, "request x/y"),
        Some("claude: request x/y")
    );
    assert_eq!(
        first_unknown(&mut seen, Agent::Claude, "bad\nprivate"),
        Some("claude: malformed message")
    );
    assert_eq!(
        first_unknown(&mut seen, Agent::Claude, &"a".repeat(150)),
        None
    );
    for n in 0..600 {
        first_unknown(&mut seen, Agent::Codex, &format!("update {n}"));
    }
    assert_eq!(seen.len(), 512);
}

#[test]
fn a_failed_offer_waits_three_seconds_and_a_success_thirty() {
    let now = Instant::now();
    let mut shelf = Shelf::default();
    assert!(shelf.due(now));
    shelf.asking = Some(vec![1, 2]);
    // The failed request itself may already have taken more than three seconds.
    let failed = now + Duration::from_secs(8);
    assert_eq!(shelf.finish(None, failed), [1, 2]);
    assert!(!shelf.due(failed + Duration::from_millis(2999)));
    assert!(shelf.due(failed + Duration::from_secs(3)));
    let success = failed + Duration::from_secs(4);
    shelf.finish(Some(vec![]), success);
    assert!(!shelf.due(success + Duration::from_millis(29999)));
    let again = success + Duration::from_secs(30);
    assert!(shelf.due(again));
    shelf.finish(None, again);
    assert!(shelf.commands.is_some());
    assert!(!shelf.due(again + Duration::from_secs(3)));
}
