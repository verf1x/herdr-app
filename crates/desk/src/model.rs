//! The state of the window in motion: hears the engine, asks it, and holds
//! the conversations that were looked at last.

mod attention;
pub use attention::ChatAlert;
mod consoles;
mod edits;
pub(crate) mod first;
mod insertion;
use edits::Edit;
pub(crate) use insertion::DraftRecipient;
pub use insertion::DraftTarget;
pub(crate) mod library;
mod queue;
mod reading;
mod recovery;
mod replies;
pub(crate) mod resume;
pub(crate) mod rewind;
mod secrets;
pub(crate) mod share;
mod workspace;
use crate::composer::parked::Parked;
use crate::desk::*;
use crate::files::Ask;
use crate::limits;
use crate::menu::{self, Do, Menu};
use crate::notes;
use crate::over::{self, Over, Place};
use crate::panel::{Checkouts, Tab};
use crate::rename::Rename;
use crate::seek::Seeks;
use crate::walk::Card;
use client::Word;
pub use consoles::{ReturnConsole, TerminalAgent};
use feed::lang::book as tr;
use feed::{Feed, FeedEvent, Rows, now};
use gpui::{
    AppContext, ClipboardItem, Context, Entity, EventEmitter, PathPromptOptions, Subscription,
    Task, Window,
};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use talk::wire::{CloseMode, Hit, Language, News, Refusal, Request, Row, Turn, VERSION};
use talk::*;

/// Conversations that stay ready when the person goes to another one.
const READY: usize = 8;
/// Items asked for when the person scrolls to the first one here.
const OLDER: usize = talk::history::PAGE;
/// After the last change before it is written down.
const REST: Duration = Duration::from_millis(400);
/// Within this time a second press closes a thread whose agent works.
const SURE: Duration = Duration::from_secs(5);
/// Only debounce a double click. The engine shares its minute across windows.
const COUNTED: Time = 1_000;
/// Answers about files that are kept.
const ANSWERS: usize = 8;

/// A successful Watch reply doesn't contain the conversation itself.
struct Opening {
    ticket: u64,
    deadline: Option<Task<()>>,
    retry: bool,
}

/// A delayed row must not bring a closed chat back or overwrite a later
/// answer. An older batch can still have fresh news of a different chat.
#[derive(Default)]
struct ListRevisions {
    snapshot: bool,
    base: [u64; 2],
    latest: [u64; 2],
    changed: BTreeMap<String, [u64; 2]>,
}

impl ListRevisions {
    fn accept(&mut self, revision: [u64; 2], rows: &mut Vec<Row>, gone: &mut Vec<String>) -> bool {
        // Standalone examples have no journal or connection generations.
        if revision == [0; 2] {
            return self.latest == [0; 2];
        }
        if self.snapshot {
            if revision <= self.latest {
                return false;
            }
            self.snapshot = false;
            self.base = revision;
            self.latest = revision;
            self.changed.clear();
            return true;
        }
        if revision <= self.base {
            return false;
        }
        self.latest = self.latest.max(revision);
        let mut current = |id: &str| {
            if let Some(last) = self.changed.get_mut(id) {
                if revision <= *last {
                    return false;
                }
                *last = revision;
            } else {
                self.changed.insert(id.into(), revision);
            }
            true
        };
        gone.retain(|id| current(id));
        rows.retain(|row| current(&row.chat));
        !(rows.is_empty() && gone.is_empty())
    }
}

fn nothing_to_compact() -> &'static str {
    tr::SEND_BEFORE_COMPACTING.get()
}

pub enum Happened {
    Updates,
    Recall(u64, talk::recall::Answer),
    TitleSuggestion(u64, talk::naming::Outcome),
    TerminalQuote(DraftTarget, String),
    Ports(Option<talk::wire::PortList>),
    Tools(Option<talk::tools::List>),
    Merge(u64, Option<std::rc::Rc<talk::wire::MergeSides>>),
    FocusTerminal,
    Attention(&'static str, ChatAlert),
    EndConsole(String),
    ReturnTerminal(String),
    ReturnConsole(consoles::ReturnConsole),
    UnreadConsole(consoles::ReturnConsole, u64),
    /// Address a resumed CLI by its launch ID. No Enter key is sent.
    PasteAgent {
        lease: String,
        words: String,
        notes: Vec<String>,
    },
    RenameResult(u64, bool),
    Language,
    Themes,
    Fonts,
    Zoom(f32),
    Give(serde_json::Value),
    Given(serde_json::Value),
    Machines,
    Terminal(crate::Launch),
    /// The engine confirmed the last thread of this folder has gone.
    Vacated(String),
    LinkMenu(
        String,
        gpui::Point<gpui::Pixels>,
        feed::places::Leads,
        Option<String>,
    ),
    Picture(String, String, feed::PictureAction),
    FeedMenu(
        String,
        gpui::Point<gpui::Pixels>,
        Vec<(tr::Text, String)>,
        Option<feed::Branch>,
    ),
    Transfer(String, Option<feed::Branch>, Option<String>),
    /// The middle of the window is another one.
    Page,
    /// Words come into the field, in front of what is there.
    Words(Draft),
    ReviewDraft(DraftTarget, String),
    Append(Draft),
    /// A message of the conversation is edited in the field.
    Rewrite,
    /// The field should have the keyboard.
    Field,
    /// The comments on the code of the checkout beside it go to the agent now.
    Notes,
    /// A file is to be shown beside the conversation.
    File(Ask),
    /// The panel is likely to show the files of this checkout next.
    Ahead(String),
    /// Something in this checkout is another now.
    Disk(String),
}

/// A conversation that is followed.
pub struct Open {
    pub chat: String,
    pub head: Head,
    pub feed: Entity<Feed>,
    /// An unfinished form is as short-lived as its watch. Never persist it
    /// or restore its choices into an ask that only shares its ID.
    form: crate::walk::Form,
    /// Only this instance may use the words in the answer field.
    returned_answer: std::rc::Weak<Card>,
    /// One more slot for a child asking on this page. Its own watch has
    /// a separate form, even when both cards show the same question.
    child_form: crate::walk::Form,
    _hears: Subscription,
}

impl Open {
    fn set_head(&mut self, head: Head) {
        self.form.retain(|card| head.asks.contains(&card.ask));
        self.head = head;
    }

    fn check_forms(&mut self, desk: &Desk) {
        self.form.retain(|card| {
            desk.row(&card.chat)
                .is_some_and(|row| row.turn == card.turn)
        });
        self.child_form.retain(|card| {
            desk.row(&card.chat).is_some_and(|row| {
                row.parent.as_ref() == Some(&self.chat)
                    && row.turn == card.turn
                    && row.child_asks.contains(&card.ask)
            })
        });
    }

    pub(crate) fn form(&self, child: bool) -> &crate::walk::Form {
        if child { &self.child_form } else { &self.form }
    }
}

/// Optimistic closes and reconnects do not authorize any shell cleanup.
#[derive(Default)]
struct ThreadFolders(BTreeMap<String, (String, Status)>);

fn attention(before: Status, row: &Row) -> Option<&'static str> {
    if before == row.status {
        return None;
    }
    match row.status {
        Status::Blocked => Some("blocked"),
        Status::Idle if before == Status::Working && row.parent.is_none() => Some("done"),
        _ => None,
    }
}
impl ThreadFolders {
    fn update(
        &mut self,
        rows: &[talk::wire::Row],
        gone: &[String],
    ) -> std::collections::BTreeSet<String> {
        let mut closed = gone
            .iter()
            .filter_map(|chat| self.0.remove(chat).map(|p| p.0))
            .collect::<std::collections::BTreeSet<_>>();
        for row in rows {
            if let Some((folder, status)) = self.0.get_mut(&row.chat) {
                if *folder != row.folder {
                    folder.clone_from(&row.folder)
                }
                *status = row.status;
            } else {
                self.0
                    .insert(row.chat.clone(), (row.folder.clone(), row.status));
            }
        }
        closed.retain(|dir| !dir.is_empty() && !self.0.values().any(|(open, _)| open == dir));
        closed
    }
}

pub(crate) type Transport = dyn Fn(Request, Option<talk::wire::Opening>) -> u64;

pub struct Model {
    pub(crate) windows: crate::shell::popout::Windows,
    pub(crate) updates: crate::updates::Updates,
    pub(crate) terminal: bool,
    pub(crate) opening_folder: bool,
    /// Embedded by the host that owns the installed font catalogue.
    pub font_options: Option<gpui::AnyView>,
    acknowledged: ThreadFolders,
    revisions: ListRevisions,
    /// The side terminal's current directory while its tab is on screen.
    pub terminal_directory: Option<PathBuf>,
    pub(crate) machines: Vec<String>,
    pub desk: Desk,
    sessions: consoles::Sessions,
    library: Option<library::Library>,
    exporting: Option<Box<library::Export>>,
    importing: bool,
    transport: Box<Transport>,
    awaiting_rows: BTreeMap<String, Option<Row>>,
    /// The last looked at is at the end.
    open: Vec<Open>,
    positions: reading::Positions,
    /// Followed, but not told of yet.
    coming: Vec<String>,
    /// Based on the space left after the sidebar and the right panel.
    pub(crate) two_columns: bool,
    opening: BTreeMap<String, Opening>,
    edits: BTreeMap<String, Vec<Edit>>,
    /// The window is the one the person works in.
    pub(crate) front: bool,
    pub(crate) file_edits: Rc<std::cell::RefCell<crate::files::Edits>>,
    file: Option<PathBuf>,
    saves: Option<Task<()>>,
    pub(crate) save_error: Option<String>,
    pub(crate) keyboard: Option<crate::keys::Keyboard>,
    pub menu: Option<Menu>,
    pub(crate) notices: crate::notices::Notices,
    /// Latest send or stop on this page. Draft restoration is independent.
    field_request: Option<u64>,
    pub(crate) field_issue: Option<(String, Option<String>)>,
    /// Late refusals belong to the field in which the action began.
    field_errors: BTreeMap<String, (String, Option<String>)>,
    pub(crate) field_action: u64,
    /// Several file reads can belong to the same draft.
    pub(crate) draft_epoch: u64,
    closing: Option<(Box<Request>, Instant)>,
    /// Only the last requested thread may take focus. An existing row
    /// reported by the engine can also be awaited without a reopen request.
    awaited: Option<(String, Option<u64>)>,
    /// What to undo on refusal, by the request number of the client.
    asked: BTreeMap<u64, Asked>,
    resume: resume::Batch,
    rewind: Option<gpui::WeakEntity<rewind::Dialog>>,
    secrets: secrets::Pending,
    share: share::Batch,
    /// One explicitly selected message, never a request to move the viewport.
    recall: Option<(String, history::Read)>,
    /// Marked by the person while it is on the screen: being there does not read it.
    marked: Option<String>,
    pub over: Option<Over>,
    pub(crate) ssh_drafts: crate::remote::chats::Drafts,
    pub(crate) places: crate::worktrees::Places,
    pub(crate) transfer: Option<crate::transfer::Pending>,
    pub(crate) waiting_handoff: Option<(String, Time)>,
    /// Of an agent in a folder. None: the agent could not tell.
    commands: BTreeMap<(String, String), Option<std::rc::Rc<[Command]>>>,
    /// The last answers about files: the folder, the letters, what has them. An
    /// older question may be answered after a newer one.
    found: VecDeque<(String, String, Vec<String>)>,
    /// Only the Files panel asks for matching lines. An older reply in
    /// the same batch must not displace its answer before the panel draws.
    lines: Option<TextSearch>,
    /// A file is open in the panel: it takes the width of code.
    pub has_file: bool,
    /// The conversations on this computer that were looked for last.
    past: Sought,
    /// What is looked for in the conversation on the screen.
    pub seeks: Option<Seeks>,
    /// The first threads of the list say which digit opens them.
    pub digits: bool,
    /// What is left of the plans, by the agent.
    pub(crate) work: talk::wire::Work,
    plans: Vec<(String, Plan)>,
    pub asks_plans: bool,
    plans_asked: Time,
    alarm: Option<Task<()>>,
    tokens: Option<Tokens>,
    pub(crate) checkouts: Checkouts,
    pub(crate) ahead: Option<Task<()>>,
    /// The agent of the next new thread starts when this is over.
    pub(crate) starts: Option<(Aim, Task<()>)>,
    /// The job of the thread on the screen that was asked about last, and the
    /// end of what it has printed. None: it tells that only at its end.
    pub(crate) printed: Option<(String, Option<String>)>,
    /// Moves on with every change of the comments.
    pub notes_stamp: u64,
    /// One wake-up for all sent comments, none for an empty list.
    reminder: Option<(Time, Task<()>)>,
}

/// What the engine may refuse, and the window has done already.
enum Asked {
    Visit,
    Project(String, Turn),
    Recover(String),
    Watch(String),
    History(String, u64),
    Unwatch,
    Sweep,
    Rename,
    CheckedRename,
    SuggestTitle(u64),
    Close {
        row: Box<Row>,
        field: Option<crate::shell::popout::ClosingField>,
        gone: bool,
    },
    /// The first send follows this request to create its thread.
    New(u64),
    /// Only notes can still need the receipt. The draft's thread was removed.
    Retired,
    /// The words have left the field.
    Send {
        chat: String,
        /// None while a group of provisional sends owns the words.
        draft: Option<Draft>,
        owner: Option<Box<crate::shell::popout::DraftOwner>>,
        scheduled: bool,
    },
    QueueIntent,
    Goal(String),
    /// Retrying this text would perform a local action. Never prefix a newer draft with it.
    Command(String, Option<String>),
    /// The words are in the field again, and the comments that went with them wait.
    Rewrite(String, Edit),
    /// The person is where they were before.
    Copy {
        chat: String,
        of: String,
        question: Option<(String, Box<crate::shell::popout::DraftOwner>)>,
    },
    /// A queue edit waits for the engine to grant it to one window.
    Unqueue(String, Box<talk::wire::NextAgent>, Draft),
    /// The words of an answer are there again.
    Answer {
        /// A child's question can be answered on its parent's page.
        owner: String,
        card: Rc<Card>,
        draft: Option<Box<Parked>>,
        files: Option<Rc<std::cell::Cell<bool>>>,
    },
}

struct TextSearch {
    folder: String,
    words: String,
    result: Option<(Vec<Hit>, bool)>,
}

/// A search among all conversations of this computer.
#[derive(Default)]
pub struct Sought {
    /// What is in the field now, including while the timer is running.
    words: String,
    /// The latest unfiltered sessions also answer a single letter locally.
    pub(crate) recent: Vec<Past>,
    /// Only an answer to the current words, including hits by a former name.
    pub found: Option<Vec<Past>>,
    pub looking: bool,
}

/// What was used in a week.
struct Tokens {
    days: Vec<Time>,
    models: Vec<talk::usage::Series>,
    used: Vec<(String, Vec<u64>)>,
    /// When it was asked for.
    asked: Time,
}

impl EventEmitter<Happened> for Model {}

impl Model {
    /// `ask` tells the engine; `file` is where the choices of the person stay.
    pub fn new(
        ask: impl Fn(Request) -> u64 + 'static,
        file: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_initial(ask, file, Kept::default, cx)
    }

    /// Use the host's initial settings only when no saved profile can be read.
    pub fn with_initial(
        ask: impl Fn(Request) -> u64 + 'static,
        file: Option<PathBuf>,
        initial: impl FnOnce() -> Kept,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_transport(move |request, _| ask(request), file, initial, cx)
    }

    pub(crate) fn with_transport(
        transport: impl Fn(Request, Option<talk::wire::Opening>) -> u64 + 'static,
        file: Option<PathBuf>,
        initial: impl FnOnce() -> Kept,
        cx: &mut Context<Self>,
    ) -> Self {
        let kept = file.as_ref().and_then(|f| std::fs::read(f).ok());
        let first = kept.is_none();
        let kept = kept.and_then(|k| serde_json::from_slice(&k).ok());
        let mut desk = Desk::new(kept.unwrap_or_else(initial));
        desk.kept.identify_window_messages();
        desk.profile = file
            .as_deref()
            .and_then(Path::parent)
            .map(client::place::wire);
        let library = file
            .as_deref()
            .and_then(|f| library::Library::load(f, &mut desk, first));
        if desk.page.chat().is_some_and(snapshot::is_view) && desk.open().is_none() {
            desk.go(Page::New);
        }
        let mut model = Self {
            windows: Default::default(),
            updates: Default::default(),
            terminal: false,
            opening_folder: false,
            font_options: None,
            acknowledged: ThreadFolders::default(),
            revisions: ListRevisions::default(),
            terminal_directory: None,
            machines: Vec::new(),
            desk,
            sessions: Default::default(),
            library,
            exporting: None,
            importing: false,
            transport: Box::new(transport),
            awaiting_rows: BTreeMap::new(),
            open: vec![],
            positions: Default::default(),
            coming: vec![],
            two_columns: true,
            opening: BTreeMap::new(),
            edits: BTreeMap::new(),
            front: true,
            file_edits: Rc::new(std::cell::RefCell::new(crate::files::Edits::pending(
                file.as_deref()
                    .and_then(Path::parent)
                    .map(|p| p.join("edits")),
            ))),
            file,
            saves: None,
            save_error: None,
            keyboard: None,
            menu: None,
            notices: Default::default(),
            field_request: None,
            field_issue: None,
            field_errors: BTreeMap::new(),
            field_action: 0,
            draft_epoch: 0,
            closing: None,
            awaited: None,
            asked: BTreeMap::new(),
            resume: resume::Batch::default(),
            rewind: None,
            secrets: secrets::Pending::default(),
            share: share::Batch::default(),
            recall: None,
            marked: None,
            over: None,
            ssh_drafts: Default::default(),
            transfer: None,
            waiting_handoff: None,
            places: Default::default(),
            commands: BTreeMap::new(),
            found: VecDeque::new(),
            lines: None,
            has_file: false,
            past: Sought::default(),
            seeks: None,
            digits: false,
            work: Default::default(),
            plans: vec![],
            asks_plans: false,
            plans_asked: 0,
            alarm: None,
            tokens: None,
            checkouts: Checkouts::default(),
            ahead: None,
            starts: None,
            printed: None,
            notes_stamp: 0,
            reminder: None,
        };
        model.load_file_edits(cx);
        if model.reminders(cx) {
            model.save(cx);
        }
        cx.observe_self(Self::retire_chat_notices).detach();
        model.follow(cx);
        model
    }

    /// Discard expired reminders at startup and when the oldest one is due.
    pub(crate) fn reminders(&mut self, cx: &mut Context<Self>) -> bool {
        let notes = &mut self.desk.kept.notes;
        let before = notes.all.len();
        let now = now();
        let next = notes.reminders(now);
        let removed = before != notes.all.len();
        if self.reminder.as_ref().map(|r| r.0) != next {
            self.reminder = next.map(|at| {
                let due = at.min(now.saturating_add(notes::KEPT));
                let wait = Duration::from_millis(due.saturating_sub(now));
                let timer = cx.spawn(async move |model, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = model.update(cx, |model, cx| {
                        model.reminder = None;
                        // The timer is monotonic. A wall clock adjustment must
                        // not keep the same expired card alive indefinitely.
                        model.desk.kept.notes.reminders(due);
                        model.notes_changed(cx);
                    });
                });
                (at, timer)
            });
        }
        removed
    }

    /// Nothing is open over the window.
    pub fn is_bare(&self) -> bool {
        self.menu.is_none() && self.over.is_none()
    }

    fn request(&self, request: Request) -> u64 {
        // A missing address fails closed. Only programmatic clients can
        // ask the engine to send to a chat by its name alone.
        let target = request
            .submission_target()
            .map(|chat| self.target_opening(chat));
        (self.transport)(request, target)
    }

    pub fn ask(&self, request: Request) {
        self.request(request);
    }

    pub(crate) fn ask_with_notes(
        &mut self,
        request: Request,
        notes: &[String],
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.request(request);
        if !notes.is_empty() {
            self.desk.kept.notes.hold(id, notes);
            self.notes_changed(cx);
        }
        id
    }

    pub(crate) fn finish_notes(&mut self, request: u64, sent: bool, cx: &mut Context<Self>) {
        if self.desk.kept.notes.finish(request, sent.then(now)) {
            self.notes_changed(cx);
        }
    }

    pub(crate) fn sync_language(&self, initial: bool) {
        let choice = self
            .desk
            .kept
            .language
            .as_deref()
            .and_then(Language::parse)
            .unwrap_or_default();
        self.ask(Request::Language {
            version: VERSION,
            choice: Some(choice),
            initial,
        });
    }

    /// The window can still change its language when the engine is down.
    pub(crate) fn set_language(&mut self, lang: Option<&str>, cx: &mut Context<Self>) {
        crate::launch::speak(lang);
        self.desk.kept.language = lang.map(String::from);
        self.save(cx);
        self.language_changed(cx);
    }

    pub(crate) fn language_changed(&mut self, cx: &mut Context<Self>) {
        menu::refresh(self, false, cx);
        cx.emit(Happened::Language);
        cx.notify();
        cx.refresh_windows();
    }

    /// Writes down what is kept, once the person pauses.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if self.windows.single() {
            return self.save_window_draft(cx);
        }
        if self.file.is_none() {
            return;
        }
        self.saves = Some(cx.spawn(async move |model, cx| {
            cx.background_executor().timer(REST).await;
            let _ = model.update(cx, |model, cx| {
                let previous = model.save_error.take();
                model.save_now();
                if previous != model.save_error {
                    if let Some(reason) = model.save_error.clone() {
                        model.diagnostic(tr::SAVE_WINDOW_FAILED.get(), reason, cx);
                    } else if let Some(previous) = previous {
                        model.unsay(&previous);
                    }
                    cx.notify();
                }
            });
        }));
    }

    pub fn save_now(&mut self) {
        self.saves = None;
        let Some(file) = &self.file else { return };
        self.desk.kept.selected_session = self.desk.selected_session();
        let kept = serde_json::to_vec(&self.desk.kept).expect("plain data");
        let done = client::replace_private(file, &kept);
        self.save_error = done.err().map(|error| {
            eprintln!("{}: {error}", file.display());
            feed::acts::detail(&error.to_string())
        });
    }

    // What the engine says.

    fn interrupted(&mut self, cx: &mut Context<Self>) {
        self.secrets = secrets::Pending::default();
        self.share_interrupted();
        if self.over.as_ref().is_some_and(|o| o.of == "agent-tools") {
            cx.emit(Happened::Tools(None));
        }
        if self.over.as_ref().is_some_and(|o| o.of == "thread-ports") {
            cx.emit(Happened::Ports(None));
        }
        self.recall = None;
        if self.transfer.take().is_some() {
            self.say(tr::CHECK_THREADS_BEFORE_RETRY.get().into(), cx);
        }
        if self.places.starting() {
            self.tree_ready(Err(tr::CHECK_LIST_BEFORE_RESENDING.get().into()), cx);
        }
    }

    pub fn hear(&mut self, words: impl IntoIterator<Item = Word>, cx: &mut Context<Self>) {
        let _cost = feed::perf::sample("messages", cx);
        let had_folder = !self.desk.kept.folder.is_empty();
        let filtered = self.desk.kept.list.only.is_some();
        let mut changed = false;
        for word in words {
            changed |= match &word {
                // Words of an answer are the feed's own affair, and those of a
                // thread that is not on the screen are nobody's: no frame for them.
                Word::News(News::Update { chat, update }) => {
                    update.head.is_some() && self.visible_chat(chat)
                }
                Word::News(
                    News::Reply { error: None, .. }
                    | News::Phone { .. }
                    | News::Ports(_)
                    | News::Tools(_),
                ) => false,
                _ => true,
            };
            match word {
                Word::Here => {
                    self.connected();
                    // Here can arrive on either side of the initial Watch.
                    // The keeper resumes the same ticket on any connection.
                    self.asked.retain(|ticket, a| match a {
                        Asked::Watch(chat) => {
                            self.opening.get(chat).is_some_and(|o| o.ticket == *ticket)
                        }
                        Asked::History(..) => false,
                        _ => true,
                    });
                    for (chat, opening) in std::mem::take(&mut self.opening) {
                        self.wait_for_snapshot(chat, opening.ticket, cx);
                    }
                    self.find_consoles(true, cx);
                    // A replacement connection alone also ends any outstanding
                    // command from the previous engine.
                    self.interrupted(cx);
                    self.acknowledged.0.clear();
                    if matches!(self.desk.engine, Engine::Away(_)) {
                        // The keeper discards packets from the old socket.
                        // A rebuilt journal may count from one again.
                        self.revisions = ListRevisions::default();
                    }
                    self.revisions.snapshot = true;
                    self.desk.here();
                    if self.file.is_some() {
                        self.sync_language(true);
                    }
                    self.branches(true, cx);
                    self.announce_page();
                    // What was asked of the one before got no answer.
                    self.asks_plans = false;
                    self.set_alarm(cx);
                    self.look_beside(cx);
                }
                Word::Away(why) => {
                    self.awaiting_rows.clear();
                    self.failed_rewind(None, cx);
                    self.cancel_export(cx);
                    self.work = Default::default();
                    self.desk.engine = Engine::Away(why);
                    self.interrupted(cx);
                    self.alarm = None;
                    self.look_beside(cx);
                }
                Word::News(news) => {
                    let received = matches!(&news,News::Reply{to,..} if self.windows.receipt(*to));
                    self.news(news, cx);
                    if received {
                        self.save_window_draft(cx);
                    }
                }
            }
        }
        if had_folder && self.desk.kept.folder.is_empty() {
            self.project_changed(true, cx);
        } else if filtered && self.desk.kept.list.only.is_none() {
            self.save(cx);
        }
        self.reconcile_first_drafts(cx);
        self.release_rows(cx);
        self.keep_few(cx);
        self.check_returned_drafts(cx);
        self.look();
        if changed {
            menu::refresh(self, false, cx);
            cx.notify();
        }
    }

    fn news(&mut self, news: News, cx: &mut Context<Self>) {
        match news {
            News::Secret(notice) => self.secret_notice(notice),
            News::Reply { to, error } if self.claiming(to) => {
                self.secret_reply(error.is_none());
                // An ordinary positive receipt is silent. The private form
                // must wake up before it can create the confirmed file.
                cx.notify();
            }
            News::Reply { to, error: Some(_) }
                if self.exporting.as_ref().is_some_and(|out| out.rejected(to)) =>
            {
                self.cancel_export(cx);
            }
            News::Chat { ref chat, .. }
            | News::Update { ref chat, .. }
            | News::Older { ref chat, .. }
            | News::History { ref chat, .. }
            | News::Counted { ref chat, .. }
            | News::Outline { ref chat, .. }
                if snapshot::is_view(chat) => {}
            News::Maintenance(_) => {}
            News::Created {
                to,
                opening,
                original,
            } => self.created(to, opening, original, cx),
            News::Language { choice } => {
                let lang = (choice != Language::Auto).then(|| choice.code());
                if self.desk.kept.language.as_deref() != lang {
                    self.set_language(lang, cx);
                }
            }
            News::Show { chat, path, line } => {
                if self.desk.page.chat() == Some(&chat) && self.root().is_some() {
                    self.show_panel(Tab::Files, cx);
                    cx.emit(Happened::File(Ask {
                        place: feed::places::Place::file(path, line.map(|n| (n, n))),
                        from: None,
                        source: Some(chat),
                    }));
                }
            }
            News::Branches {
                folder,
                trees,
                branches,
            } => self.know_branches(folder, trees, branches),
            News::Printed { result } => {
                if self.places.starting() {
                    self.tree_ready(result, cx);
                } else if let Some(pending) = self.transfer.take() {
                    pending.finish(self, result, cx);
                }
            }
            News::Rows {
                revision,
                mut rows,
                mut gone,
            } => {
                if !self.revisions.accept(revision, &mut rows, &mut gone) {
                    return;
                }
                self.wait_for_creations(&mut rows, &mut gone);
                self.apply_rows(rows, gone, cx);
            }
            News::Moved { folder } => self.moved(&folder, cx),
            News::Changes { folder, changes } => {
                self.changes_came(&folder, changes.map(|c| *c), cx)
            }
            News::Commit {
                folder,
                commit,
                files,
            } => self.commit_came(&folder, &commit, files),
            News::Review { chat, tag, answer } if self.expects_rewind(&chat, tag, cx) => {
                self.rewind_came(answer, cx)
            }
            News::Review { chat, tag, answer } => self.review_came(&chat, tag, answer, cx),
            News::Diffs {
                folder,
                scope,
                diffs,
            } => self.diffs_came(&folder, &scope, diffs),
            News::Phone { .. } => {},
            News::Ports(answer) => cx.emit(Happened::Ports(Some(answer))),
            News::Tools(answer) => cx.emit(Happened::Tools(Some(answer))),
            News::Merge { tag, sides } => cx.emit(Happened::Merge(tag, sides.map(Into::into))),
            News::StartFailed { chat, problem } => self.desk.start_failed(&chat, problem),
            News::Agent(agent) => {
                self.desk.agent_came(agent);
                self.speakers(cx);
            }
            News::Chat {
                chat,
                start,
                items,
                mut head,
            } => {
                if let Some(ticket) = head.watch.take() {
                    if self.opening.get(&chat).is_none_or(|o| o.ticket != ticket) {
                        return;
                    }
                    // A subscription resumed by the keeper can deliver a
                    // page without a separate reply to the original call.
                    self.asked.remove(&ticket);
                }
                // Pause and reconnect also renew a cached page. A retry or
                // an explicit unwatch alone retires this ticket.
                if let Some(opening) = self.opening.get_mut(&chat) {
                    opening.deadline = None;
                    opening.retry = false;
                }
                self.cancel_recall(&chat);
                self.opened(chat, start, items, *head, cx)
            }
            News::Update { chat, update } => {
                if update.cut.is_some() {
                    self.cancel_recall(&chat);
                }
                if let Some(open) = self.open.iter_mut().find(|o| o.chat == chat) {
                    if let Some(head) = &update.head {
                        open.set_head(head.clone());
                    }
                    open.feed.update(cx, |feed, cx| feed.hear(*update, cx));
                }
            }
            News::Counted { chat, added } => {
                if let Some(open) = self.open.iter_mut().find(|o| o.chat == chat) {
                    open.head.earlier = false;
                    open.feed.update(cx, |feed, cx| feed.counted(added, cx));
                }
            }
            News::Recall { ticket, answer } => cx.emit(Happened::Recall(ticket, answer)),
            News::TitleSuggestion { ticket, result } => {
                cx.emit(Happened::TitleSuggestion(ticket, result))
            }
            News::Outline {
                chat,
                before,
                first,
                prompts,
            } => {
                if let Some(open) = self.open.iter().find(|o| o.chat == chat) {
                    open.feed
                        .update(cx, |feed, cx| feed.outline(before, first, prompts, cx));
                }
            }
            News::History { chat, ticket, page } => {
                if self
                    .exporting
                    .as_ref()
                    .is_some_and(|out| out.matches(&chat, ticket))
                {
                    return self.export_page(page, cx);
                }
                if let Some((_, read)) = self.take_recall(&chat, ticket) {
                    let item = page.as_ref().and_then(|p| p.items.first());
                    self.prompt_text(&chat, &read, item, cx);
                    return;
                }
                if let Some(open) = self.open.iter().find(|o| o.chat == chat) {
                    open.feed
                        .update(cx, |feed, cx| feed.history_page(ticket, page, cx));
                }
            }
            News::Older { chat, start, items } => {
                if let Some(open) = self.open.iter().find(|o| o.chat == chat)
                    && open
                        .feed
                        .update(cx, |feed, cx| feed.older(start, items, cx))
                {
                    self.go_on_seeking(&chat, cx);
                }
            }
            News::Job { chat, job, text } => {
                if self.desk.page.chat() == Some(&chat) {
                    self.printed = Some((job, text));
                }
            }
            News::Looked {
                chat,
                words,
                places,
            } => self.looked(&chat, &words, places, cx),
            News::Commands {
                agent,
                folder,
                commands,
            } => {
                _ = self
                    .commands
                    .insert((agent, folder), commands.map(Into::into))
            }
            News::Found {
                folder,
                words,
                files,
            } => {
                self.found.retain(|f| (&f.0, &f.1) != (&folder, &words));
                self.found.push_front((folder, words, files));
                self.found.truncate(ANSWERS);
            }
            News::Lines {
                folder,
                words,
                lines,
                more,
            } => {
                if let Some(search) = &mut self.lines
                    && search.folder == folder
                    && search.words == words
                {
                    search.result = Some((lines, more));
                }
            }
            News::TerminalSessions {
                generation,
                sessions,
            } => self.console_matches(generation, sessions),
            News::Past {
                words,
                found,
                looking,
            } => {
                if words.is_empty() {
                    // The initial reply may arrive after the first keystroke.
                    self.past.recent = found;
                } else if words == self.past.words {
                    self.past.found = Some(found);
                }
                if words == self.past.words {
                    // Background refreshes should not flash the spinner on every scan.
                    self.past.looking &= looking;
                }
            }
            News::Is { asked, chat } => self.is_already(&asked, chat, cx),
            News::Projects(mut projects) => {
                // The engine broadcasts the list before acknowledging each
                // edit. Keep later presses over that snapshot in request order,
                // including the initial snapshot before a reconnect replay.
                for asked in self.asked.values() {
                    if let Asked::Project(path, turn) = asked {
                        projects.turn(path, *turn);
                    }
                }
                self.desk.projects_came(projects);
            }
            News::Work(work) => self.work = *work,
            News::Plans { plans, asking } => {
                (self.plans, self.asks_plans) = (plans, asking);
                self.set_alarm(cx);
            }
            News::Tokens { days, used, models } => {
                if let Some(tokens) = self.tokens.as_mut().filter(|t| t.days == days) {
                    tokens.used = used;
                    tokens.models = models;
                }
            }
            News::Reply { to, error } if self.resume.pending.contains_key(&to) => {
                self.resumed(to, error, cx);
            }
            News::Reply { to, error: Some(_) } if self.failed_rewind(Some(to), cx) => {}
            News::Reply { to, error } if self.share.pending.contains_key(&to) => {
                self.share_reply(to, error, cx);
            }
            News::Reply { to, .. } if matches!(self.asked.get(&to), Some(Asked::Sweep)) => {
                // A concurrent watcher or a first message can keep this
                // copy. Any changed row comes in the normal list stream.
                self.asked.remove(&to);
            }
            News::Reply { to, error } if matches!(self.asked.get(&to), Some(Asked::Retired)) => {
                self.asked.remove(&to);
                self.field_request.take_if(|request| *request == to);
                self.finish_notes(to, error.is_none(), cx);
            }
            News::Reply {
                error: Some(error),
                to,
            } => {
                // Losing New's acknowledgement does not settle a guarded
                // Send. Its own receipt can still confirm those words.
                if let Some(Asked::New(send)) = self.asked.get(&to)
                    && (error == Refusal::Unconfirmed
                        || matches!(self.asked.get(send), None | Some(Asked::Retired)))
                {
                    self.asked.remove(&to);
                    return;
                }
                if matches!(
                    self.asked.get(&to),
                    Some(Asked::CheckedRename | Asked::SuggestTitle(_))
                ) {
                    match self.asked.remove(&to) {
                        Some(Asked::SuggestTitle(ticket)) => cx.emit(Happened::TitleSuggestion(
                            ticket,
                            talk::naming::Outcome::Unavailable,
                        )),
                        Some(Asked::CheckedRename) => {
                            cx.emit(Happened::RenameResult(to, false));
                            if error == Refusal::Unconfirmed {
                                return self.say(tr::ACTION_NOT_CONFIRMED.get().into(), cx);
                            }
                            let hint = match error {
                                Refusal::Restarting => tr::CHECK_THREADS_BEFORE_RETRY,
                                Refusal::NotReceived => tr::REQUEST_NOT_RECEIVED,
                                _ => tr::TITLE_CHANGED,
                            };
                            self.warn(tr::COULDNT_RENAME_IT.get(), hint.get().into(), cx);
                        }
                        _ => unreachable!(),
                    }
                    return;
                }
                let goal = matches!(self.asked.get(&to), Some(Asked::Goal(_)));
                let queue_intent = matches!(self.asked.get(&to), Some(Asked::QueueIntent));
                let file_answer = if let Some(Asked::Answer {
                    files: Some(uncertain),
                    ..
                }) = self.asked.get(&to)
                {
                    if error == Refusal::Unconfirmed {
                        uncertain.set(true);
                    }
                    true
                } else {
                    false
                };
                let scheduled = matches!(
                    self.asked.get(&to),
                    Some(Asked::Send {
                        scheduled: true,
                        ..
                    })
                );
                let words = match error {
                    Refusal::Restarting
                        if matches!(self.asked.get(&to), Some(Asked::Close { .. })) =>
                    {
                        tr::CHECK_THREADS_BEFORE_RETRY.get()
                    }
                    Refusal::Restarting if file_answer => {
                        self.refused(to, cx);
                        self.say(tr::CHECK_THREADS_BEFORE_RETRY.get().into(), cx);
                        return;
                    }
                    Refusal::Restarting => {
                        if queue_intent || goal {
                            self.asked.remove(&to);
                        }
                        return self.interrupted(cx);
                    }
                    Refusal::PendingWork | Refusal::Over if goal => tr::GOAL_CHANGED.get(),
                    Refusal::PendingWork | Refusal::Over if scheduled || queue_intent => {
                        tr::QUEUE_CHANGED.get()
                    }
                    Refusal::LanguageUnavailable => tr::ENGINE_COULD_NOT_SAVE_LANGUAGE.get(),
                    Refusal::NoChat => tr::THERE_IS_NO_SUCH_THREAD_ANY.get(),
                    Refusal::NoAgent => tr::THERE_IS_NO_SUCH_AGENT.get(),
                    Refusal::MissingFolder => tr::FOLDER_IS_GONE.get(),
                    Refusal::FolderUnavailable if file_answer => tr::ANSWER_PATH_LOST.get(),
                    Refusal::FolderUnavailable => tr::FOLDER_UNAVAILABLE.get(),
                    Refusal::Midway => tr::CANNOT_REWIND_MID_TURN.get(),
                    Refusal::NoMessage => tr::THAT_MESSAGE_IS_ALREADY_GONE.get(),
                    Refusal::NoReturn => tr::EARLIER_TURN_MISSING.get(),
                    Refusal::StillWorking => tr::STOP_BUSY_THREAD.get(),
                    Refusal::InTerminal => tr::OPEN_IN_TERMINAL_HINT.get(),
                    Refusal::InUse => tr::OPEN_IN_ANOTHER_PROGRAM.get(),
                    Refusal::NothingToCompact => nothing_to_compact(),
                    Refusal::PendingWork => tr::PENDING_BEFORE_CLEAR.get(),
                    Refusal::EmptyConversation => tr::CHAT_STILL_EMPTY.get(),
                    Refusal::Sent => tr::ALREADY_SENT.get(),
                    Refusal::NotWaiting => tr::AGENT_NO_LONGER_WAITS_FOR_ANSWER.get(),
                    Refusal::WholeAgent => tr::THIS_AGENT_CAN_ONLY_BE_STOPPED.get(),
                    Refusal::Answered => tr::THIS_QUESTION_HAS_BEEN_ANSWERED.get(),
                    Refusal::Over => tr::IT_HAS_ENDED_ALREADY.get(),
                    Refusal::Exists => tr::THREAD_ALREADY_EXISTS.get(),
                    Refusal::Version => tr::RESTART_TRY_AGAIN.get(),
                    Refusal::Unconfirmed => tr::ACTION_NOT_CONFIRMED.get(),
                    Refusal::NotReceived => tr::REQUEST_NOT_RECEIVED.get(),
                    Refusal::Unknown => tr::ENGINE_DID_NOT_UNDERSTAND_THIS.get(),
                };
                if matches!(self.asked.get(&to), Some(Asked::Visit)) {
                    self.asked.remove(&to);
                    if self
                        .awaited
                        .take_if(|(_, request)| *request == Some(to))
                        .is_some()
                    {
                        if matches!(error, Refusal::NoChat) {
                            self.say(tr::THREAD_IS_GONE.get().into(), cx);
                        } else {
                            self.failure(words.into(), cx);
                        }
                    }
                    return;
                }
                match self.asked.get(&to) {
                    Some(Asked::Unqueue(..)) if error == Refusal::Unconfirmed => {
                        if let Some(Asked::Unqueue(chat, next, draft)) = self.asked.remove(&to) {
                            // The engine may have taken it out of the queue.
                            // Only its owner can decide whether to reuse it.
                            self.desk.kept.recovered.insert(chat, (*next, draft));
                            self.save(cx);
                            self.say(words.into(), cx);
                        }
                    }
                    Some(Asked::Recover(_)) => {
                        if let Some(Asked::Recover(old)) = self.asked.remove(&to) {
                            self.recovery_failed(old, error, cx);
                        }
                    }
                    Some(Asked::History(..)) => {
                        if let Some(Asked::History(chat, ticket)) = self.asked.remove(&to) {
                            if self.take_recall(&chat, ticket).is_some() {
                                self.failure(words.into(), cx);
                            } else if let Some(open) = self.open.iter().find(|o| o.chat == chat) {
                                open.feed
                                    .update(cx, |feed, cx| feed.history_page(ticket, None, cx));
                            }
                        }
                    }
                    Some(Asked::Watch(_) | Asked::Unwatch) => {
                        if let Some(Asked::Watch(chat)) = self.asked.remove(&to)
                            && let Some(opening) = self.opening.get_mut(&chat)
                            && opening.ticket == to
                        {
                            opening.deadline = None;
                            opening.retry = true;
                            if self.desk.page.chat() == Some(&chat) {
                                self.failure(words.into(), cx);
                            }
                        }
                    }
                    Some(Asked::Rename) => {
                        self.asked.remove(&to);
                        cx.emit(Happened::RenameResult(to, false));
                        if error == Refusal::Unconfirmed {
                            return self.say(words.into(), cx);
                        }
                        self.warn(tr::COULDNT_RENAME_IT.get(), words.into(), cx);
                    }
                    Some(Asked::Close { .. }) => {
                        if let Some(Asked::Close {
                            row, gone: false, ..
                        }) = self.asked.remove(&to)
                        {
                            self.desk.kept.closed.retain(|id| id != &row.chat);
                            if error != Refusal::NoChat && self.desk.row(&row.chat).is_none() {
                                self.desk.rows_came(vec![*row], &[]);
                            }
                            self.save(cx);
                        }
                        self.warn(tr::COULDNT_CLOSE_IT.get(), words.into(), cx);
                    }
                    _ => {
                        let send = match self.asked.get(&to) {
                            Some(Asked::New(send)) => *send,
                            _ => to,
                        };
                        let current = self.field_request == Some(send);
                        let origin = match self.asked.get(&send) {
                            Some(Asked::Command(chat, _) | Asked::Send { chat, .. })
                                if !current =>
                            {
                                Some(chat.clone())
                            }
                            _ => None,
                        };
                        let stale_send = matches!(
                            self.asked.get(&to),
                            Some(
                                Asked::New(_)
                                    | Asked::Send { .. }
                                    | Asked::Command(..)
                                    | Asked::Answer { .. }
                            )
                        );
                        let stale_send = stale_send
                            || matches!(self.asked.get(&to),Some(Asked::Rewrite(chat,_)) if self.desk.page.chat()!=Some(chat));
                        let elsewhere = matches!(error, Refusal::InUse | Refusal::InTerminal)
                            && self.desk.open().is_some_and(|row| row.live.is_some());
                        let failed = match self.asked.get(&to) {
                            Some(Asked::Answer { .. }) => Some(tr::ANSWER_WASNT_SENT.get()),
                            Some(Asked::Send { .. }) => Some(tr::MESSAGE_WASNT_SENT.get()),
                            _ => None,
                        };
                        let folder = match (error, self.asked.get(&send)) {
                            (
                                Refusal::MissingFolder | Refusal::FolderUnavailable,
                                Some(Asked::Send { chat, .. }),
                            ) => self.desk.row(chat).map(|row| row.folder.clone()),
                            _ => None,
                        };
                        self.refused(to, cx);
                        if send != to
                            && matches!(
                                error,
                                Refusal::NoAgent
                                    | Refusal::MissingFolder
                                    | Refusal::FolderUnavailable
                            )
                        {
                            // The agent or folder failed validation before
                            // creation. A Send bound to that creation cannot
                            // succeed, so the first draft is editable now.
                            self.refused(send, cx);
                            self.asked.insert(send, Asked::Retired);
                        }
                        // The composer may be on another page or showing the
                        // offline banner. A failure title would imply non-delivery.
                        if error == Refusal::Unconfirmed && (!current || self.restarting()) {
                            self.say(words.into(), cx);
                        }
                        if current {
                            self.field_request = None;
                            if matches!(error, Refusal::Answered | Refusal::NotWaiting) {
                                self.say(words.into(), cx);
                            } else if let Some(message) = failed.filter(|_| elsewhere) {
                                // The adjacent banner already names the program and the remedy.
                                self.field_issue = Some((message.into(), Some(words.into())));
                            } else {
                                self.field_issue = Some((words.to_owned(), folder));
                            }
                        } else if let Some(origin) =
                            origin.filter(|_| error != Refusal::Unconfirmed)
                        {
                            let issue = (words.to_owned(), folder);
                            if self.desk.page.chat() == Some(&origin) {
                                self.field_issue.get_or_insert(issue);
                            } else if self.desk.row(&origin).is_some() {
                                self.field_errors.insert(origin, issue);
                            }
                        } else if !stale_send && error != Refusal::Unconfirmed {
                            self.failure(words.into(), cx);
                        }
                    }
                }
            }
            News::Reply { to, .. } => {
                if self.field_request == Some(to) {
                    self.field_request = None;
                }
                if let Some(Asked::Copy {
                    chat,
                    question: Some(_),
                    ..
                }) = self.asked.get(&to)
                    && self.desk.sides.contains_key(chat)
                    && !self.verified_copy(chat, to)
                {
                    self.refused(to, cx);
                    return self.say(tr::ACTION_NOT_CONFIRMED.get().into(), cx);
                }
                let accepted = self.asked.remove(&to);
                if matches!(&accepted, Some(Asked::New(_) | Asked::Copy { .. })) {
                    self.creation_received(to, cx);
                }
                if let Some(Asked::Send {
                    chat, draft: None, ..
                }) = &accepted
                {
                    self.first_receipt(chat, to, true, cx);
                }
                match accepted {
                    Some(Asked::Close {
                        row,
                        field: Some(field),
                        ..
                    }) => {
                        field.accepted(&row.chat, &mut self.desk.kept);
                        self.save(cx);
                        cx.notify();
                    }
                    Some(Asked::Rename | Asked::CheckedRename) => {
                        self.find_consoles(true, cx);
                        cx.emit(Happened::RenameResult(to, true));
                    }
                    Some(Asked::Copy {
                        chat,
                        question: Some((text, _)),
                        ..
                    }) => {
                        // Only the confirmed copy may receive a side question.
                        // It might already have been explicitly closed.
                        let Some(side) = self.desk.sides.get(&chat) else {
                            return;
                        };
                        let question = side.question.clone();
                        self.ask(Request::Rename {
                            chat: chat.clone(),
                            name: text.chars().take(60).collect(),
                        });
                        let send = Request::Send {
                            chat: chat.clone(),
                            now: false,
                            message: Message {
                                id: question,
                                text: text.clone(),
                                ..Default::default()
                            },
                        };
                        let id = self.request(send);
                        if self.desk.page.chat() == Some(&chat) && self.field_request.is_none() {
                            self.field_request = Some(id);
                        }
                        let draft = Draft {
                            text,
                            ..Default::default()
                        };
                        let draft = self.first_draft(&chat, id, draft);
                        self.asked.insert(
                            id,
                            Asked::Send {
                                chat,
                                draft,
                                owner: None,
                                scheduled: false,
                            },
                        );
                    }
                    Some(Asked::Unqueue(chat, target, draft)) => {
                        self.queue_taken(chat, *target, draft, cx);
                    }
                    Some(Asked::Send { .. } | Asked::Rewrite(..) | Asked::Answer { .. }) => {
                        self.finish_notes(to, true, cx);
                        cx.notify();
                    }
                    _ => {}
                }
            }
        }
    }

    fn apply_rows(&mut self, mut rows: Vec<Row>, mut gone: Vec<String>, cx: &mut Context<Self>) {
        rows.retain(|row| !snapshot::is_view(&row.chat));
        gone.retain(|chat| !snapshot::is_view(chat));
        if !gone.is_empty() {
            self.positions.remove(&gone);
            self.asked.retain(|_, a| match a {
                Asked::Close {
                    row, gone: removed, ..
                } => {
                    // The broadcast can precede our own reply, or
                    // another client may have closed this copy.
                    *removed |= gone.contains(&row.chat);
                    row.copy || !*removed
                }
                // Keep the receipt and its notes, but never restore
                // text into a new conversation that reuses the ID.
                // A queue edit is the only copy once the engine lets go of
                // it: its reply still returns the words to their thread.
                Asked::Command(chat, _)
                | Asked::Send {
                    chat,
                    draft: Some(_),
                    owner: None,
                    ..
                } if gone.contains(chat) => {
                    *a = Asked::Retired;
                    true
                }
                Asked::Answer { card, .. } if gone.contains(&card.chat) => {
                    *a = Asked::Retired;
                    true
                }
                _ => true,
            });
        }
        if self.terminal {
            // Only a transition between two confirmed states can make
            // a sound. A reconnect drops the previous snapshot.
            for row in &rows {
                if let Some((_, was)) = self.acknowledged.0.get(&row.chat)
                    && let Some(sound) = attention(*was, row)
                    && !self.quiet_or_visible(row)
                {
                    cx.emit(Happened::Attention(sound, ChatAlert::from_row(row)));
                }
            }
            for folder in self.acknowledged.update(&rows, &gone) {
                cx.emit(Happened::Vacated(folder));
            }
        }
        let page = self.desk.page.clone();
        let paired = self.desk.pair.is_some();
        self.open.retain(|o| !gone.contains(&o.chat));
        self.coming.retain(|c| !gone.contains(c));
        // Leave subscriptions in place until follow can retire
        // them in the keeper as well as in this window.
        self.edits.retain(|chat, _| !gone.contains(chat));
        let successor = self.waiting_handoff.as_ref().and_then(|(source, at)| {
            rows.iter()
                .find(|r| {
                    r.handoff_from.as_ref() == Some(source)
                        && r.opened >= *at
                        && self.desk.row(&r.chat).is_none()
                })
                .map(|r| r.chat.clone())
        });
        self.recover_missing(&mut rows, &gone);
        self.rewind_rows(&rows, &gone, cx);
        let active = rows.iter().find(|row| page.chat() == Some(&row.chat));
        let replaced = active.is_some_and(|row| {
            self.desk
                .kept
                .draft_owners
                .get(&row.chat)
                .is_some_and(|owner| !owner.owns(row))
                || !self.desk.provisional(&row.chat)
                    && self.desk.row(&row.chat).is_some_and(|old| {
                        old.first_opened() != row.first_opened()
                            || old.opened != row.opened
                            || old.folder != row.folder
                    })
        });
        // A handover elsewhere can keep the same thread. Preserve its
        // field, but don't deliver a pending read to a different agent.
        let redirected = active.is_some_and(|row| {
            self.desk.next_agent().is_none()
                && self.desk.row(&row.chat).is_some_and(|old| {
                    old.agent != row.agent || old.session.is_some() && old.session != row.session
                })
        });
        let mut first = false;
        if self.desk.kept.has_first_submissions() {
            for row in &rows {
                let provisional = self.desk.provisional(&row.chat);
                first |= self.desk.kept.observe_first(row, provisional);
            }
        }
        {
            let mut edits = self.file_edits.borrow_mut();
            let mut with_files = edits.keep_copies(!self.desk.has_list(), &rows, &gone);
            self.desk.rows_came_keeping(rows, &gone, |row| {
                self.windows.showing(row) || with_files(row)
            });
        }
        if first {
            self.save(cx);
        }
        if replaced {
            self.new_target(cx);
            cx.emit(Happened::Rewrite);
            self.save(cx);
        } else if redirected {
            self.retire_draft();
        }
        self.field_errors
            .retain(|chat, _| !gone.contains(chat) && self.desk.row(chat).is_some());
        for open in &mut self.open {
            open.check_forms(&self.desk);
        }
        if self.file.is_some() && self.saves.is_none() && self.desk.selection_changed() {
            self.save(cx);
        }
        self.sync_consoles();
        self.speakers(cx);
        if let Some(next) = successor
            && let Some((source, _)) = self.waiting_handoff.take()
            && self.desk.page.chat() == Some(&source)
            && self.desk.row(&next).is_some()
        {
            return self.go(Page::Chat(next), cx);
        }
        let back = self
            .awaited
            .take_if(|(chat, _)| self.desk.row(chat).is_some());
        if let Some((chat, _)) = back {
            return self.go(Page::Chat(chat), cx);
        }
        match self.desk.page != page {
            true => self.turned(cx),
            false => {
                // A remote close or the new list after reconnect can
                // remove just the inactive column.
                if paired && self.desk.pair.is_none() {
                    self.follow(cx);
                }
                // The checkout of the thread may have become known.
                self.look_beside(cx);
            }
        }
        self.follow_rewind(cx);
    }

    fn check_returned_drafts(&mut self, cx: &mut Context<Self>) {
        self.check_first_field(cx);
        let retired: Vec<_> = self
            .desk
            .kept
            .answer_for
            .iter()
            .filter_map(|(chat, to)| {
                let current = self.open.iter().any(|o| {
                    &o.chat == chat
                        && o.returned_answer
                            .upgrade()
                            .is_some_and(|card| o.form.current(&card))
                });
                (!current || !self.desk.same_recipient(chat, to)).then(|| chat.clone())
            })
            .collect();
        for chat in retired {
            let to = self
                .desk
                .kept
                .answer_for
                .remove(&chat)
                .expect("retired answer");
            if self.desk.page.chat() == Some(&chat) {
                self.restore_field(cx);
            }
            self.desk.kept.park_draft(chat, to);
            self.save(cx);
            self.say(tr::ANSWER_SAVED_APART.get().into(), cx);
        }
    }

    /// Only the request that was refused can put words back, and only in
    /// the thread they came from. Several messages may be in flight.
    fn refused(&mut self, to: u64, cx: &mut Context<Self>) {
        let asked = self.asked.remove(&to);
        // The New error supplies the field diagnostic. The subsequent
        // Send has its own receipt, including when that reply comes first.
        if matches!(asked, Some(Asked::New(_))) {
            return;
        }
        self.finish_notes(to, false, cx);
        let restore = match asked {
            Some(Asked::Rewrite(chat, edit)) => return self.restore_edit(chat, edit, cx),
            Some(Asked::Answer {
                card,
                draft: Some(mut saved),
                ..
            }) => {
                // A denial and its continuation on the very same permission
                // card are one explanation. Never merge a new answer to a
                // questionnaire, or a draft from another visit or recipient.
                let revised = self.desk.draft_for(&card.chat).is_some_and(|d| {
                    !d.files.is_empty()
                        || self.field_request != Some(to)
                        || !matches!(card.ask.what, AskWhat::Leave { .. })
                });
                let to = saved.recipient();
                let active = self
                    .open
                    .iter_mut()
                    .find(|o| o.chat == card.chat && o.form.current(&card));
                let Some(open) = active.filter(|_| {
                    saved.chat == card.chat
                        && !revised
                        && !self.edits.contains_key(&card.chat)
                        && self.desk.same_recipient(&card.chat, &to)
                }) else {
                    // Queue behind any draft that was explicitly set aside.
                    self.desk.kept.parked.push(*saved);
                    self.save(cx);
                    self.say(tr::ANSWER_SAVED_APART.get().into(), cx);
                    return;
                };
                open.returned_answer = Rc::downgrade(&card);
                self.desk
                    .put_back(Some(&card.chat), std::mem::take(&mut saved.draft));
                self.desk.kept.answer_for.insert(card.chat.clone(), to);
                self.save(cx);
                if self.desk.page.chat() == Some(&card.chat) {
                    self.restore_field(cx);
                }
                return;
            }
            Some(Asked::Command(chat, Some(text))) => {
                // The visible field changes on navigation. Check the original
                // chat before putting an executable command in its draft.
                if self.desk.row(&chat).is_none()
                    || self.edits.contains_key(&chat)
                    || self
                        .desk
                        .draft_for(&chat)
                        .is_some_and(|d| !d.text.is_empty())
                {
                    return;
                }
                (
                    Some(chat),
                    Draft {
                        text,
                        ..Default::default()
                    },
                )
            }
            Some(Asked::Copy { chat, of, question }) => {
                if self.desk.provisional(&chat) {
                    self.coming.retain(|c| *c != chat);
                    if self.opening.contains_key(&chat) {
                        self.unwatch(chat.clone());
                    }
                    if self.desk.page.chat() == Some(&chat) {
                        self.go(Page::Chat(of.clone()), cx);
                    }
                    self.desk.take_out(&chat);
                }
                let Some((question, owner)) = question else {
                    return;
                };
                let draft = Draft {
                    text: format!("/side {question}"),
                    ..Default::default()
                };
                if self.desk.draft_for(&of).is_some_and(|d| !d.text.is_empty())
                    || self
                        .desk
                        .row(&of)
                        .is_none_or(|r| !owner.matches(r, self.desk.kept.next.get(&of)))
                {
                    self.desk.kept.parked.push(owner.private().park(draft));
                    self.save(cx);
                    return;
                }
                (Some(of), draft)
            }
            Some(Asked::Send {
                chat,
                draft: Some(draft),
                owner,
                ..
            }) => {
                if let Some(owner) = owner
                    && self
                        .desk
                        .row(&chat)
                        .is_none_or(|r| !owner.matches(r, self.desk.kept.next.get(&chat)))
                {
                    self.desk.kept.parked.push(owner.park(draft));
                    self.save(cx);
                    return;
                }
                (Some(chat), draft)
            }
            Some(Asked::Send {
                chat, draft: None, ..
            }) => return self.first_receipt(&chat, to, false, cx),
            _ => return,
        };
        let (chat, draft) = restore;
        if draft.is_empty() {
            return;
        }
        if self.desk.page.chat() == chat.as_deref() && self.edit().is_none() {
            self.restore_words(draft, cx);
        } else {
            self.desk.put_back(chat.as_ref(), draft);
        }
        self.save(cx);
    }

    /// Goes on in a copy of a thread, whole or up to a message. It is one of
    /// its own once something is said there.
    pub fn copy(&mut self, of: &str, before: Option<String>, cx: &mut Context<Self>) {
        self.copy_with_question(of, before, None, cx);
    }

    pub(crate) fn copy_with_question(
        &mut self,
        of: &str,
        before: Option<String>,
        question: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.windows.single() {
            if !self
                .windows
                .copy(of, self.target_opening(of), before, question.as_deref(), cx)
            {
                if let Some(text) = question {
                    self.restore_words(
                        Draft {
                            text: format!("/side {text}"),
                            ..Draft::default()
                        },
                        cx,
                    );
                }
                self.say(tr::ACTION_NOT_CONFIRMED.get().into(), cx);
            }
            return;
        }
        if self.wait_for_engine(cx) {
            return;
        }
        let chat = new_id();
        if !self.desk.copy(of, chat.clone(), now()) {
            return;
        }
        let question = question.map(|text| {
            let row = self.desk.row(of).expect("a copy has a source");
            let owner = crate::shell::popout::DraftOwner::new(row, self.desk.kept.next.get(of));
            self.note_side(of, &chat);
            (text, Box::new(owner))
        });
        let of = of.to_owned();
        let id = self.request(Request::Copy {
            chat: chat.clone(),
            of: of.clone(),
            before,
        });
        self.creating(&chat, id);
        self.go(Page::Chat(chat.clone()), cx);
        self.asked.insert(id, Asked::Copy { chat, of, question });
    }

    /// Restore the command on refusal, without attaching the files and
    /// code comments that are still waiting in the original field.
    pub(crate) fn command_request(&mut self, chat: String, request: Request, text: String) {
        let id = self.request(request);
        if self.desk.page.chat() == Some(&chat) {
            self.field_request = Some(id);
        }
        self.asked.insert(id, Asked::Command(chat, Some(text)));
    }

    /// Once the field has been used again, even sending or erasing the
    /// newer words must not make it a destination for an older command.
    pub(crate) fn supersede_command(&mut self) {
        if let Some(Asked::Command(chat, text)) =
            self.field_request.and_then(|id| self.asked.get_mut(&id))
            && self.desk.page.chat() == Some(chat)
        {
            *text = None;
            self.field_request = None;
        }
    }

    /// Says this instead of a message of the conversation on the screen. `said`:
    /// the words of the draft with these comments.
    pub fn rewrite(
        &mut self,
        instead: String,
        draft: Draft,
        said: String,
        notes: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.desk.page.chat().map(str::to_owned) else {
            return;
        };
        let message = Message {
            id: new_id(),
            text: said,
            files: draft.files.clone(),
            now: true,
        };
        let id = self.ask_with_notes(
            Request::Rewrite {
                chat: chat.clone(),
                instead: instead.clone(),
                message,
            },
            &notes,
            cx,
        );
        self.asked
            .insert(id, Asked::Rewrite(chat, Edit { instead, draft }));
        if let Some(open) = self.here() {
            open.feed.clone().update(cx, |feed, cx| feed.to_end(cx));
        }
        cx.notify();
    }

    fn opened(
        &mut self,
        chat: String,
        start: usize,
        items: Vec<Item>,
        head: Head,
        cx: &mut Context<Self>,
    ) {
        if self.desk.page.chat() != Some(&chat)
            && !self.coming.contains(&chat)
            && !self.open.iter().any(|o| o.chat == chat)
        {
            return;
        }
        self.coming.retain(|c| *c != chat);
        let visible = self.visible_chat(&chat);

        if let Some(old) = self.open.iter_mut().find(|o| o.chat == chat) {
            let rows = old.feed.read(cx).latest();
            // The same local ID can be reused after a clear or a history
            // import. Match both the ID and the original timestamp.
            let same = (rows.start() == start
                || head.paged && rows.start() < start && start < rows.end())
                && items.iter().enumerate().all(|(n, item)| {
                    rows.item(start + n)
                        .is_none_or(|old| old.id == item.id && old.at == item.at)
                });
            if same || head.paged {
                old.feed.update(cx, |feed, cx| {
                    if same {
                        feed.refresh_tail(start, items, &head, cx);
                    } else {
                        feed.rewatch(start, items, &head, cx);
                    }
                });
                old.set_head(head);
                if visible {
                    old.feed.update(cx, |feed, cx| feed.ready_prompts(cx));
                }
                self.speakers(cx);
                return;
            }
        }
        let rows = Rows::new(start, items, &head);
        self.display(chat, rows, head, cx);
    }

    fn display(&mut self, chat: String, rows: Rows, head: Head, cx: &mut Context<Self>) {
        let row = self.desk.row(&chat);
        let folder = row
            .filter(|r| !snapshot::is_view(&r.chat))
            .map(|r| r.folder.clone())
            .unwrap_or_default();
        let agent = row.and_then(|r| self.desk.agent(&r.agent));
        let goes_back = !snapshot::is_view(&chat) && agent.is_some_and(|a| a.can.go_back);
        let agent = agent.map_or(tr::THE_AGENT.get().to_owned(), |a| a.name.clone());
        let feed = cx.new(|cx| {
            let mut feed = Feed::new(rows, head.clone(), &folder, &agent, cx)
                .thread()
                .goes_back(goes_back);
            feed.hold_long_answers(self.desk.kept.hold_long_answers);
            feed.render_math(self.desk.kept.render_math, cx);
            feed
        });
        let of = chat.clone();
        let hears = cx.subscribe(&feed, move |model, _, event, cx| {
            model.pressed(&of, event, cx)
        });
        if let Some(mark) = self.positions.take(row) {
            feed.update(cx, |feed, cx| feed.restore_reading(mark, cx));
        }
        let visible = self.visible_chat(&chat);
        feed.update(cx, |feed, cx| feed.on_screen(visible, cx));
        let open = Open {
            chat,
            head,
            feed,
            form: Default::default(),
            returned_answer: Default::default(),
            child_form: Default::default(),
            _hears: hears,
        };
        // No matching view, or a different window of history.
        match self.open.iter_mut().find(|o| o.chat == open.chat) {
            Some(old) => *old = open,
            None => self.open.push(open),
        }
        self.keep_few(cx);
        self.speakers(cx);
    }

    pub(crate) fn toggle_math(&mut self, cx: &mut Context<Self>) {
        let render = !self.desk.kept.render_math;
        self.desk.kept.render_math = render;
        for open in &self.open {
            open.feed
                .update(cx, |feed, cx| feed.render_math(render, cx));
        }
        self.save(cx);
        cx.notify();
    }

    pub(crate) fn toggle_long_answers(&mut self, cx: &mut Context<Self>) {
        let hold = !self.desk.kept.hold_long_answers;
        self.desk.kept.hold_long_answers = hold;
        for open in &self.open {
            open.feed.update(cx, |feed, _| feed.hold_long_answers(hold));
        }
        self.save(cx);
        cx.notify();
    }

    fn speakers(&self, cx: &mut Context<Self>) {
        for open in &self.open {
            if snapshot::is_view(&open.chat) {
                continue;
            }
            let Some(row) = self.desk.row(&open.chat) else {
                continue;
            };
            let Some(active) = self.desk.agent(&row.agent) else {
                continue;
            };
            let other = self.desk.agents.iter().find(|a| {
                a.installed
                    && a.agent != row.agent
                    && a.acp
                        .as_ref()
                        .is_none_or(|p| p.modes.contains(&row.settings.allows()))
            });
            open.feed.update(cx, |feed, cx| {
                feed.speakers(
                    &active.name,
                    active.can.go_back,
                    self.terminal,
                    talk::kit::can_branch(row),
                    other.map(|a| (a.agent.as_str(), a.name.as_str())),
                    cx,
                )
            });
        }
    }

    fn pressed(&mut self, chat: &str, event: &FeedEvent, cx: &mut Context<Self>) {
        // A visible second column can read and scroll, but only the selected
        // column can change the field, clipboard or active conversation.
        if self.desk.page.chat() != Some(chat)
            && !(self.visible_chat(chat)
                && matches!(
                    event,
                    FeedEvent::History(_) | FeedEvent::Outline(_) | FeedEvent::Older
                ))
        {
            return;
        }
        if snapshot::is_view(chat)
            && !matches!(
                event,
                FeedEvent::Menu(..)
                    | FeedEvent::Selected(_)
                    | FeedEvent::Field
                    | FeedEvent::FindPrompts
            )
        {
            return;
        }
        match event {
            FeedEvent::Draft(text) => {
                if self.desk.page.chat() == Some(chat) {
                    cx.emit(Happened::Append(Draft {
                        text: text.clone(),
                        files: vec![],
                    }));
                }
            }
            FeedEvent::Link(url) => cx.open_url(url),
            FeedEvent::Picture(path, action) => {
                cx.emit(Happened::Picture(chat.to_owned(), path.clone(), *action));
            }
            FeedEvent::LinkMenu(at, target, link) => {
                if self.desk.page.chat() == Some(chat) {
                    cx.emit(Happened::LinkMenu(
                        chat.to_owned(),
                        *at,
                        target.clone(),
                        link.clone(),
                    ));
                }
            }
            FeedEvent::Menu(at, copies, branch) => {
                cx.emit(Happened::FeedMenu(
                    chat.to_owned(),
                    *at,
                    copies.clone(),
                    branch.clone(),
                ));
            }
            FeedEvent::Branch(cut) => {
                cx.emit(Happened::Transfer(chat.to_owned(), Some(cut.clone()), None))
            }
            FeedEvent::Handoff(agent) => {
                cx.emit(Happened::Transfer(chat.to_owned(), None, agent.clone()))
            }
            FeedEvent::Thread(id) => {
                if self.desk.row(id).is_some() {
                    self.go(Page::Chat(id.clone()), cx);
                } else {
                    self.say(tr::THREAD_CLOSED.get().into(), cx);
                }
            }
            FeedEvent::Open(place) => self.open_place(place.clone(), None, cx),
            FeedEvent::Field => {
                self.stop_seeking(cx);
                cx.emit(Happened::Field);
            }
            FeedEvent::FindPrompts => {
                self.recall = None;
                self.stop_seeking(cx)
            }
            FeedEvent::ReusePrompt(read) => self.reuse_prompt(chat, read, cx),
            FeedEvent::Outline(before) => {
                self.ask(Request::Outline {
                    chat: chat.into(),
                    before: *before,
                });
            }
            FeedEvent::History(read) => {
                let id = self.request(Request::History {
                    chat: chat.into(),
                    read: read.clone(),
                });
                self.asked
                    .insert(id, Asked::History(chat.into(), read.ticket));
            }
            FeedEvent::Jump { before, count } => {
                self.ask(Request::Older {
                    chat: chat.into(),
                    before: *before,
                    count: *count,
                });
            }
            FeedEvent::Older => {
                let open = self.open.iter().find(|o| o.chat == chat);
                let before = open.map_or(0, |o| o.feed.read(cx).rows().start());
                self.ask(Request::Older {
                    chat: chat.to_owned(),
                    before,
                    count: OLDER,
                });
            }
            FeedEvent::Login(id) => {
                if self.terminal && self.desk.page.chat() == Some(chat) {
                    if let Some(command) = self.desk.agent(id).and_then(|row| row.login()) {
                        cx.emit(Happened::Terminal(crate::Launch::Login(command)));
                    } else {
                        self.say(tr::AGENT_UNAVAILABLE.get().into(), cx);
                    }
                }
            }
            FeedEvent::ContinueWith { agent, text, files } => {
                if self.desk.page.chat() == Some(chat)
                    && self.desk.agent(agent).is_some_and(|a| a.installed)
                {
                    self.select_agent(agent.clone(), cx);
                    self.send(
                        Draft {
                            text: text.clone(),
                            files: files.clone(),
                        },
                        false,
                        cx,
                    );
                }
            }
            FeedEvent::Again {
                instead,
                text,
                files,
            } => {
                let draft = Draft {
                    text: text.clone(),
                    files: files.clone(),
                };
                match instead.clone() {
                    // It takes the place of the one that nothing came of.
                    Some(id) => self.rewrite(id, draft, text.clone(), vec![], cx),
                    None => _ = self.send(draft, false, cx),
                }
            }
            FeedEvent::Change(path) => {
                let root = self.root().map(|r| r + "/").unwrap_or_default();
                match path.strip_prefix(&root).filter(|_| !root.is_empty()) {
                    Some(path) => self.show_change(path.to_owned(), cx),
                    None => self.open_file(path, None, None, cx),
                }
            }
            FeedEvent::StopJob(job) => self.stop_job(job.clone(), cx),
            FeedEvent::Rewrite(message) => self.start_edit(chat, message, cx),
            FeedEvent::Copy { before } => self.copy(chat, before.clone(), cx),
            // Of a page, which a conversation is not.
            FeedEvent::Selected(_) | FeedEvent::Note(_) => {}
        }
    }

    // What the field offers.

    /// The agent and the folder the words in the field are for.
    fn aim(&self) -> Option<(String, String)> {
        let agent = self.desk.agent_here()?.agent.clone();
        let folder = match self.desk.open() {
            Some(row) => row.folder.clone(),
            None => self.desk.kept.folder.clone(),
        };
        Some((agent, folder))
    }

    /// None: not told yet, `Some(None)`: the agent could not tell.
    pub(crate) fn commands(&self) -> Option<Option<&std::rc::Rc<[Command]>>> {
        let told = self.commands.get(&self.aim()?)?;
        Some(told.as_ref())
    }

    pub fn ask_commands(&mut self) {
        if let Some((agent, folder)) = self.aim() {
            // One that failed is waited for anew.
            let key = (agent.clone(), folder.clone());
            if self.commands.get(&key).is_some_and(Option::is_none) {
                self.commands.remove(&key);
            }
            let model = self
                .desk
                .agent_here()
                .filter(|a| a.acp.is_some())
                .and_then(|_| self.desk.settings().model);
            self.ask(Request::Commands {
                agent,
                folder,
                model,
            });
        }
    }

    pub fn files(&self, words: &str) -> Option<&[String]> {
        self.names(&self.aim()?.1, words)
    }

    /// The files of a checkout with these letters, once they are found.
    pub fn names(&self, root: &str, words: &str) -> Option<&[String]> {
        let mut found = self.found.iter();
        let found = found.find(|f| f.0 == root && f.1 == words)?;
        Some(&found.2)
    }

    pub(crate) fn grep(&mut self, folder: String, words: String) {
        self.lines = Some(TextSearch {
            folder: folder.clone(),
            words: words.clone(),
            result: None,
        });
        self.ask(Request::Grep { folder, words });
    }

    /// Its lines with these words, and whether there are more.
    pub fn hits(&self, root: &str, words: &str) -> Option<(&[Hit], bool)> {
        let search = self
            .lines
            .as_ref()
            .filter(|s| s.folder == root && s.words == words)?;
        let (lines, more) = search.result.as_ref()?;
        Some((lines, *more))
    }

    /// Where what the window keeps is.
    pub fn home_folder(&self) -> Option<&Path> {
        self.file.as_deref()?.parent()
    }

    /// False: there is no folder to look in.
    pub fn ask_files(&self, words: &str) -> bool {
        let Some((_, folder)) = self.aim().filter(|a| !a.1.is_empty()) else {
            return false;
        };
        let words = words.to_owned();
        self.ask(Request::Find { folder, words });
        true
    }

    // Conversations of this computer, whoever began them.

    pub fn past(&self) -> &Sought {
        &self.past
    }

    /// Stop accepting replies for the previous words as soon as the field changes.
    pub(crate) fn seek_past(&mut self, words: &str, looking: bool) {
        if self.past.words != words {
            self.past.found = None;
            self.past.words = words.to_owned();
        }
        self.past.looking = looking;
    }

    /// Shows it as a thread, which it becomes when it is none yet.
    pub fn open_past(&mut self, past: Past, cx: &mut Context<Self>) {
        self.show_past(past, None, cx)
    }

    fn show_past(&mut self, past: Past, terminal_opened: Option<Time>, cx: &mut Context<Self>) {
        if !past.session.is_empty()
            && let Some(page) = self
                .desk
                .consoles
                .iter()
                .find(|r| r.agent == past.agent && r.session.as_deref() == Some(&past.session))
        {
            return self.go(Page::Terminal(page.chat.clone()), cx);
        }
        if terminal_opened.is_none()
            && let Some(chat) = past.chat
        {
            if snapshot::is_view(&chat) {
                return self.show_view(chat, cx);
            }
            if self.desk.row(&chat).is_none() {
                self.request_reopen(chat);
                return;
            }
            return self.go(Page::Chat(chat), cx);
        }
        let chat = new_id();
        self.desk.born(Row {
            chat: chat.clone(),
            agent: past.agent.clone(),
            folder: past.folder.clone(),
            project: past.project,
            branch: past.branch,
            live: past.live,
            reading: true,
            title: Title::Words(past.title.clone()),
            opened: terminal_opened.unwrap_or_else(now),
            updated: past.updated,
            ..Row::default()
        });
        self.ask(Request::Open {
            terminal_opened,
            chat: chat.clone(),
            agent: past.agent,
            session: past.session,
            folder: past.folder,
            title: past.title,
        });
        self.go(Page::Chat(chat), cx);
    }

    /// What was opened as a new thread is one already.
    fn is_already(&mut self, asked: &str, chat: String, cx: &mut Context<Self>) {
        if asked == chat {
            return;
        }
        let reading_target = self.desk.page.chat() == Some(&chat) && self.edit().is_none();
        self.move_draft(asked, &chat);
        if reading_target {
            self.new_target(cx);
            cx.emit(Happened::Rewrite);
        }
        self.save(cx);
        self.coming.retain(|c| c != asked);
        if self.desk.page.chat() == Some(asked) {
            match self.desk.row(&chat).is_some() {
                true => self.go(Page::Chat(chat), cx),
                false => self.awaited = Some((chat, None)),
            }
        }
        let page = self.desk.page.clone();
        self.desk.take_out(asked);
        if self.desk.page != page {
            self.turned(cx);
        }
    }

    // Projects.

    pub fn turn_project(&mut self, path: String, turn: Turn, cx: &mut Context<Self>) {
        let open = self
            .desk
            .projects()
            .iter()
            .any(|p| p.path == path && p.open);
        if turn == Turn::Hide && open {
            self.say(tr::PROJECT_REMOVED.with(crate::words::name(&path)), cx);
        }
        let removed = turn == Turn::Hide && self.desk.kept.folder == path;
        let request = self.desk.turn(path.clone(), turn);
        let id = self.request(request);
        self.asked.insert(id, Asked::Project(path, turn));
        if removed {
            return self.project_changed(true, cx);
        }
        self.save(cx);
        cx.notify();
    }

    /// The next new thread begins there.
    pub fn choose_project(&mut self, path: String, cx: &mut Context<Self>) {
        let changed = self.desk.kept.folder != path;
        self.desk.kept.folder = path;
        self.project_changed(changed, cx);
    }

    fn project_changed(&mut self, changed: bool, cx: &mut Context<Self>) {
        if changed && self.desk.page == Page::New {
            self.new_target(cx);
        }
        self.check_first_field(cx);
        self.branches(false, cx);
        self.start_ahead(cx);
        self.look_beside(cx);
        self.save(cx);
        cx.notify();
    }

    /// Changes what the person sees of the list.
    pub fn change_list(&mut self, change: impl FnOnce(&mut Desk), cx: &mut Context<Self>) {
        let before = self.desk.kept.list.shape.group;
        change(&mut self.desk);
        let list = &mut self.desk.kept.list;
        if list.shape.group == crate::shape::Group::Manual && before != list.shape.group {
            list.sections.previous = before;
        }
        self.save(cx);
        cx.notify();
    }

    // Limits and tokens.

    pub fn plan(&self, agent: &str) -> Option<&Plan> {
        self.plans.iter().find(|p| p.0 == agent).map(|p| &p.1)
    }

    pub fn use_reset(&mut self, offer: [u8; 16], cx: &mut Context<Self>) -> bool {
        if self.asks_plans || self.wait_for_engine(cx) {
            return false;
        }
        let Some(agent) = self.desk.reset_agent() else {
            return false;
        };
        let Some(reset) = self
            .plans
            .iter_mut()
            .find(|p| p.0 == agent.agent)
            .and_then(|p| p.1.resets.as_mut())
            .filter(|r| r.offer == Some(offer) && r.can_confirm())
        else {
            return false;
        };
        reset.offer = None;
        reset.state = talk::ResetState::Running;
        self.asks_plans = true;
        self.ask(Request::UseReset { offer });
        cx.notify();
        true
    }

    pub fn ask_plans(&mut self) {
        if !self.asks_plans {
            (self.asks_plans, self.plans_asked) = (true, now());
            self.ask(Request::Plans);
        }
    }

    /// Asks for the limits when it is time to, and else waits for that time.
    pub fn set_alarm(&mut self, cx: &mut Context<Self>) {
        self.alarm = None;
        if self.asks_plans
            || self.desk.engine != Engine::Here
            || (self.plans_asked == 0 && client::defer_probes())
        {
            return;
        }
        let plans: Vec<Plan> = self.plans.iter().map(|p| p.1.clone()).collect();
        let again = self.desk.kept.limits_again;
        let Some(due) = limits::due(&plans, self.plans_asked, self.front, again) else {
            return;
        };
        match due.checked_sub(now()).filter(|left| *left > 0) {
            None => self.ask_plans(),
            Some(left) => {
                self.alarm = Some(cx.spawn(async move |model, cx| {
                    let left = Duration::from_millis(left);
                    cx.background_executor().timer(left).await;
                    let _ = model.update(cx, |model, cx| {
                        model.set_alarm(cx);
                        cx.notify();
                    });
                }));
            }
        }
    }

    /// Keep a previous snapshot on screen while the engine checks its age.
    pub fn ask_tokens(&mut self) {
        let days = limits::week(&jiff::ZonedDateTime::now());
        let old = self.tokens.as_ref().filter(|t| t.days == days);
        if old.is_some_and(|t| now() < t.asked + COUNTED) {
            return;
        }
        self.tokens = Some(Tokens {
            used: old.map(|t| t.used.clone()).unwrap_or_default(),
            models: old.map(|t| t.models.clone()).unwrap_or_default(),
            days: days.clone(),
            asked: now(),
        });
        self.ask(Request::Tokens { days });
    }

    /// The midnights the numbers of [`Model::tokens`] begin at.
    pub fn week(&self) -> &[Time] {
        self.tokens.as_ref().map_or(&[], |t| &t.days)
    }

    /// None: they are being counted. Empty: they cannot be.
    pub fn tokens(&self, agent: &str) -> Option<&[u64]> {
        let used = &self.tokens.as_ref()?.used;
        used.iter().find(|u| u.0 == agent).map(|u| &u.1[..])
    }

    pub(crate) fn model_tokens(&self) -> &[talk::usage::Series] {
        self.tokens.as_ref().map_or(&[], |t| &t.models)
    }

    /// Of one day, whichever agent used them.
    pub fn most_tokens(&self) -> u64 {
        let used = self.tokens.iter().flat_map(|t| &t.used);
        used.flat_map(|u| &u.1).copied().max().unwrap_or(0)
    }

    // Where the person is.

    /// The conversation on the screen, once the engine told of it.
    pub fn here(&self) -> Option<&Open> {
        let chat = self.desk.page.chat()?;
        self.open.iter().find(|o| o.chat == chat)
    }

    pub(crate) fn other(&self) -> Option<&Open> {
        let (row, _) = self.desk.beside()?;
        self.open.iter().find(|o| o.chat == row.chat)
    }

    pub(crate) fn keep_form(&self, parent: Option<&str>, walk: crate::walk::Walk) {
        let owner = parent.unwrap_or(&walk.card.chat);
        if (walk.at > 0
            || !walk.ticked.is_empty()
            || walk.files.is_some()
            || self.desk.kept.answer_for.contains_key(owner)
            || self.answering(&walk.card.chat, &walk.card.ask.id))
            && let Some(open) = self.open.iter().find(|o| o.chat == owner)
        {
            open.form(parent.is_some()).leave(walk);
        }
    }

    pub(crate) fn can_pair(&self, chat: &str) -> bool {
        !self.windows.single()
            && !snapshot::is_view(chat)
            && self
                .here()
                .is_some_and(|o| o.chat != chat && !snapshot::is_view(&o.chat))
            && self.desk.row(chat).is_some()
    }

    pub(crate) fn previous_for_pair(&self) -> Option<&str> {
        self.open
            .iter()
            .rev()
            .find(|o| self.can_pair(&o.chat))
            .map(|o| o.chat.as_str())
    }

    pub(crate) fn show_beside(&mut self, chat: String, cx: &mut Context<Self>) {
        if !self.can_pair(&chat) {
            return;
        }
        let current = self.desk.page.chat().unwrap().to_owned();
        self.desk.pair = Some([current, chat.clone()]);
        self.go(Page::Chat(chat), cx);
    }

    pub(crate) fn focus_other(&mut self, cx: &mut Context<Self>) {
        if let Some((row, _)) = self.desk.beside() {
            self.go(Page::Chat(row.chat.clone()), cx);
        }
    }

    pub(crate) fn single(&mut self, cx: &mut Context<Self>) {
        if self.desk.pair.take().is_some() {
            self.follow(cx);
            cx.emit(Happened::Field);
            cx.notify();
        }
    }

    pub(crate) fn fit_columns(&mut self, both: bool, cx: &mut Context<Self>) {
        if self.two_columns != both {
            self.two_columns = both;
            if self.desk.pair.is_some() {
                // This change can happen inside the frame that draws the
                // cards, before another observer can run.
                self.retire_chat_notices(cx);
                self.follow(cx);
                cx.notify();
            }
        }
    }

    fn visible_chat(&self, chat: &str) -> bool {
        self.desk.page.chat() == Some(chat)
            || self.two_columns && self.desk.beside().is_some_and(|(r, _)| r.chat == chat)
    }

    /// The conversations that are held ready.
    pub(crate) fn feeds(&self) -> Vec<Entity<Feed>> {
        self.open.iter().map(|o| o.feed.clone()).collect()
    }

    pub fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.windows.redirect(&page, cx) {
            return;
        }
        self.awaited = None;
        if self.desk.page != page {
            self.desk.go(page);
            self.turned(cx);
        } else {
            self.marked = None;
            self.look();
        }
        cx.emit(Happened::Field);
    }

    pub fn attach_console(
        &mut self,
        console: crate::Console,
        from: Option<String>,
        show: bool,
        cx: &mut Context<Self>,
    ) {
        let key = console.0.chat.clone();
        if self.desk.consoles.iter().any(|r| r.chat == key) {
            return;
        }
        self.desk.kept.consoles.insert(key.clone(), from);
        self.desk.consoles.push(console.0);
        self.desk.reset_badge();
        if show {
            let path = crate::projects::of(self.desk.consoles.last().unwrap()).to_owned();
            self.desk.kept.list.fold(&path, true);
            if self.desk.kept.list.shape.one {
                self.desk.kept.list.one = Some(path);
            }
            self.go(Page::Terminal(key), cx);
        } else {
            self.save(cx);
            cx.notify();
        }
    }

    pub fn console_activity(
        &mut self,
        key: &str,
        program: Option<String>,
        path: Option<&std::path::Path>,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.desk.consoles.iter_mut().find(|r| r.chat == key) else {
            return;
        };
        let path = path
            .and_then(std::path::Path::to_str)
            .unwrap_or(&row.folder);
        if row.agent.is_empty() {
            row.title = program.map_or(Title::None, Title::Words);
        }
        if row.line != path {
            row.line = path.to_owned();
            row.branch = None;
            if key.contains('/') {
                cx.notify();
                return;
            }
            let path = row.line.clone();
            let key = key.to_owned();
            let read = cx.background_executor().spawn(async move {
                let place = client::place::locate(&path);
                let branch = place.branch();
                (path, branch, place.checkout)
            });
            cx.spawn(async move |model, cx| {
                let (path, branch, checkout) = read.await;
                let _ = model.update(cx, |m, cx| {
                    if let Some(row) = m
                        .desk
                        .consoles
                        .iter_mut()
                        .find(|r| r.chat == key && r.line == path)
                    {
                        row.branch = branch;
                        // The terminal keeps its launch project and session.
                        // Files and Changes follow the selected pane's cwd.
                        if row.checkout != checkout {
                            row.checkout = checkout;
                            if m.desk.page.terminal() == Some(&key) {
                                m.look_beside(cx);
                            }
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub fn console_ended(&mut self, key: &str, cx: &mut Context<Self>) {
        self.forget_agent(key);
        self.desk.kept.console_layouts.remove(key);
        self.desk.kept.console_names.remove(key);
        let from = self.desk.kept.consoles.remove(key).flatten();
        self.desk.consoles.retain(|r| r.chat != key);
        self.desk.reset_badge();
        if self.desk.page.terminal() == Some(key) {
            let next = from
                .filter(|id| self.desk.row(id).is_some())
                .map(Page::Chat)
                .or_else(|| {
                    self.desk
                        .consoles
                        .last()
                        .map(|r| Page::Terminal(r.chat.clone()))
                })
                .or_else(|| self.desk.rows().first().map(|r| Page::Chat(r.chat.clone())))
                .unwrap_or_default();
            self.go(next, cx);
        } else {
            if self.desk.kept.visible_console.as_deref() == Some(key) {
                self.desk.kept.visible_console = None;
            }
            self.save(cx);
            cx.notify();
        }
    }

    fn announce_page(&self) {
        self.ask(Request::Viewing {
            chat: self
                .desk
                .page
                .chat()
                .filter(|id| !snapshot::is_view(id))
                .map(str::to_owned),
        });
    }

    fn clear_action(&mut self, cx: &mut Context<Self>) {
        self.supersede_command();
        self.field_request = None;
        if self.field_issue.take().is_some() {
            cx.notify();
        }
    }

    fn next_action(&mut self) -> u64 {
        self.field_action = self.field_action.wrapping_add(1);
        self.field_action
    }

    pub(crate) fn begin_action(&mut self, cx: &mut Context<Self>) -> u64 {
        self.clear_action(cx);
        self.next_action()
    }

    fn select_agent(&mut self, agent: String, cx: &mut Context<Self>) {
        if self.desk.agent_here().is_none_or(|a| a.agent != agent) {
            self.new_target(cx);
        }
        self.desk.select_agent(agent);
        self.check_returned_drafts(cx);
    }

    fn retire_draft(&mut self) {
        self.recall = None;
        self.draft_epoch = self.draft_epoch.wrapping_add(1);
        self.next_action();
    }

    pub(crate) fn new_target(&mut self, cx: &mut Context<Self>) {
        self.clear_action(cx);
        self.retire_draft();
    }

    // A restoration also invalidates pending reads but must preserve
    // the request and its explanation for returning the previous draft.
    pub(crate) fn restore_field(&mut self, cx: &mut Context<Self>) {
        self.retire_draft();
        cx.emit(Happened::Rewrite);
    }

    pub(crate) fn restore_words(&mut self, draft: Draft, cx: &mut Context<Self>) {
        self.retire_draft();
        cx.emit(Happened::Words(draft));
    }

    fn turned(&mut self, cx: &mut Context<Self>) {
        self.check_returned_drafts(cx);
        self.new_target(cx);
        // A pending command may still report its refusal after the user
        // comes back. Never associate it with the field on another page.
        if let Some(here) = self.desk.page.chat() {
            self.field_issue = self.field_errors.remove(here);
            self.field_request = self.asked.iter().rev().find_map(|(&to, request)| {
                matches!(request, Asked::Command(chat, Some(_)) if chat == here).then_some(to)
            });
        }
        self.waiting_handoff = None;
        self.announce_page();
        self.branches(false, cx);
        self.stop_seeking(cx);
        // F6 leaves the previous feed on screen, but its floating search
        // belongs only to the column that owns the keyboard.
        if let Some(other) = self.other() {
            other.feed.update(cx, |feed, cx| feed.dismiss_prompts(cx));
        }
        self.sweep();
        (self.menu, self.over, self.marked) = (None, None, None);
        self.follow(cx);
        self.look();
        self.look_beside(cx);
        self.read_ahead(cx);
        self.save(cx);
        cx.emit(Happened::Page);
        cx.notify();
    }

    fn sweep(&mut self) {
        if self.windows.single() || !self.desk.has_list() || !self.file_edits.borrow().ready() {
            return;
        }
        let copies: Vec<_> = self
            .desk
            .unused_copies()
            .filter(|row| {
                !self.editing(&row.chat)
                    && !self.windows.showing(row)
                    && !self.file_edits.borrow().has_separate(row)
            })
            .map(|r| (r.chat.clone(), self.close_request(r, CloseMode::Sweep)))
            .collect();
        for (chat, request) in copies {
            self.forget(&chat);
            self.desk.take_out(&chat);
            let id = self.request(request);
            self.asked.insert(id, Asked::Sweep);
        }
    }

    /// Keep a measured feed when hiding it, but only subscribe to the
    /// conversations we can actually draw. Changing focus alone does neither.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let hidden: Vec<_> = self
            .opening
            .keys()
            .filter(|chat| !self.visible_chat(chat))
            .cloned()
            .collect();
        for chat in hidden {
            self.unwatch(chat);
        }
        for open in &self.open {
            let visible = self.visible_chat(&open.chat);
            open.feed.update(cx, |feed, cx| feed.on_screen(visible, cx));
        }
        let here = self.desk.page.chat();
        self.coming
            .retain(|c| here == Some(c) || self.two_columns && self.desk.paired(c));
        if self.two_columns
            && let Some((other, _)) = self.desk.beside()
        {
            self.follow_chat(other.chat.clone(), cx);
        }
        let Some(chat) = self.desk.page.chat().map(str::to_owned) else {
            return;
        };
        if self.recovering() {
            return;
        }
        if let Some(at) = self.open.iter().position(|o| o.chat == chat) {
            let open = self.open.remove(at);
            // Keep the measured list and its exact reading position in
            // the eight most recently used conversations.
            self.open.push(open);
        }
        self.follow_chat(chat, cx);
    }

    fn follow_chat(&mut self, chat: String, cx: &mut Context<Self>) {
        let cached = self.open.iter().any(|o| o.chat == chat);
        if !cached && !self.coming.contains(&chat) {
            self.coming.push(chat.clone());
            if snapshot::is_view(&chat) {
                return self.load_view(chat, cx);
            }
        }
        if !snapshot::is_view(&chat) && !self.opening.contains_key(&chat) {
            self.watch(chat, cx);
        }
    }

    fn watch(&mut self, chat: String, cx: &mut Context<Self>) {
        let ticket = self.request(match self.open.iter().find(|o| o.chat == chat) {
            Some(open) => Request::WatchFrom {
                chat: chat.clone(),
                start: open.feed.read(cx).latest().start(),
            },
            None => Request::Watch { chat: chat.clone() },
        });
        self.asked.insert(ticket, Asked::Watch(chat.clone()));
        self.wait_for_snapshot(chat, ticket, cx);
    }

    fn wait_for_snapshot(&mut self, chat: String, ticket: u64, cx: &mut Context<Self>) {
        let name = chat.clone();
        let deadline = cx.spawn(async move |model, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(10))
                .await;
            let _ = model.update(cx, |model, cx| {
                if let Some(opening) = model.opening.get_mut(&name)
                    && opening.ticket == ticket
                {
                    opening.deadline = None;
                    opening.retry = true;
                    cx.notify();
                }
            });
        });
        self.opening.insert(
            chat,
            Opening {
                ticket,
                deadline: Some(deadline),
                retry: false,
            },
        );
    }

    pub(crate) fn retry_opening(&self, chat: &str) -> bool {
        self.desk.engine == Engine::Here && self.opening.get(chat).is_some_and(|o| o.retry)
    }

    pub(crate) fn retry_watch(&mut self, chat: &str, cx: &mut Context<Self>) {
        if !self.retry_opening(chat) {
            return;
        }
        // A late refusal still belongs to the old Watch. Only the
        // current ticket can change the page or its retry control.
        self.watch(chat.into(), cx);
        cx.notify();
    }

    fn unwatch(&mut self, chat: String) {
        self.opening.remove(&chat);
        if !snapshot::is_view(&chat) {
            let id = self.request(Request::Unwatch { chat });
            self.asked.insert(id, Asked::Unwatch);
        }
    }

    fn keep(&self, id: &str) -> bool {
        self.desk.paired(id) || self.editing(id)
    }

    fn editing(&self, id: &str) -> bool {
        self.edits.contains_key(id)
            || self.asked.values().any(|a| match a {
                Asked::Send { chat, .. }
                | Asked::Command(chat, ..)
                | Asked::Rewrite(chat, ..)
                | Asked::Unqueue(chat, ..)
                | Asked::Answer { owner: chat, .. } => chat == id,
                _ => false,
            })
    }

    fn keep_few(&mut self, cx: &gpui::App) {
        while self.open.len() > READY {
            let here = self.desk.page.chat();
            let Some(at) = self
                .open
                .iter()
                .position(|o| Some(o.chat.as_str()) != here && !self.keep(&o.chat))
            else {
                return;
            };
            let old = self.open.remove(at);
            if let Some(row) = self.desk.row(&old.chat)
                && let Some(mark) = old.feed.read(cx).reading_mark()
            {
                self.positions.save(row, mark);
            }
        }
    }

    pub fn in_front(&mut self, front: bool, cx: &mut Context<Self>) {
        self.windows.activation(front, cx);
        if self.front != front {
            self.front = front;
            self.look_beside(cx);
            self.read_ahead(cx);
        }
        self.set_alarm(cx);
        self.look();
        cx.notify();
    }

    /// What ended before the person's eyes is read.
    fn look(&mut self) {
        self.read_console();
        if self
            .desk
            .shown_row()
            .is_some_and(|r| r.status != Status::Idle)
        {
            self.marked = None;
        }
        let row = self
            .desk
            .page
            .terminal()
            .and_then(|key| self.original_chat(key))
            .or_else(|| self.desk.open());
        if self.front
            && let Some(row) = row.filter(|r| r.unread)
            && self.marked.as_ref() != Some(&row.chat)
        {
            self.ask(Request::Seen {
                chat: row.chat.clone(),
            });
        }
    }

    // What the person does.

    pub(crate) fn restarting(&self) -> bool {
        self.waiting_to_send().is_some()
    }

    pub(crate) fn waiting_to_send(&self) -> Option<&'static str> {
        match self.desk.engine {
            Engine::Connecting => Some(tr::CONNECTING.get()),
            Engine::Away(_) => Some(tr::ENGINE_RESTARTING.get()),
            Engine::Here => self.recovering().then(|| tr::READING_CONVERSATION.get()),
        }
    }

    /// Only the request still belonging to this field can show as pending.
    pub(crate) fn sending(&self) -> bool {
        matches!(
            self.field_request.and_then(|id| self.asked.get(&id)),
            Some(Asked::Send { .. } | Asked::Answer { .. } | Asked::Rewrite(..))
        ) || self.places.starting()
    }

    pub(crate) fn field_problem(&self) -> Option<(String, Option<String>)> {
        if let Engine::Away(why) = &self.desk.engine {
            return Some((tr::ENGINE_RESTARTING.get().into(), Some(why.clone())));
        }
        self.field_issue.clone()
    }

    /// Whether the message went.
    pub fn send(&mut self, draft: Draft, now_: bool, cx: &mut Context<Self>) -> bool {
        let text = draft.text.clone();
        self.send_with_notes(draft, text, vec![], now_, cx)
    }

    /// Keep the editable draft separate from the message with quoted source.
    pub(crate) fn send_with_notes(
        &mut self,
        draft: Draft,
        text: String,
        notes: Vec<String>,
        now_: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.send_choice(draft, text, notes, now_, None, cx)
    }

    fn send_choice(
        &mut self,
        draft: Draft,
        text: String,
        notes: Vec<String>,
        now_: bool,
        later: Option<(dispatch::When, dispatch::Destination)>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.in_snapshot()
            || self.restarting()
            || self.opening_folder && self.desk.page == Page::New
            || (text.trim().is_empty() && draft.files.is_empty())
        {
            return false;
        }
        self.new_target(cx);
        let page = self.desk.page.clone();
        if page == Page::New && compacts(&text) {
            self.say(nothing_to_compact().into(), cx);
            return false;
        }
        if page == Page::New {
            self.branches(false, cx);
            if self.places.starting() {
                return false;
            }
            if self.places.new {
                return self.begin_tree(draft, text, notes, cx);
            }
        }
        let outgoing = Draft {
            text,
            files: draft.files.clone(),
        };
        let Some(requests) = self.desk.send(outgoing, now_, new_id, now()) else {
            let words = match self.desk.agent_here() {
                None => tr::INSTALL_AGENT_FIRST.get(),
                Some(_) => tr::CHOOSE_PROJECT_FIRST.get(),
            };
            self.say(words.into(), cx);
            return false;
        };
        let mut create = None;
        let mut sent = None;
        let mut first = None;
        for request in requests {
            match &request {
                Request::New { chat, .. } => {
                    let chat = chat.clone();
                    let id = self.request(request);
                    self.creating(&chat, id);
                    create = Some(id);
                }
                Request::Pass { chat, message, .. } | Request::Send { chat, message, .. } => {
                    let chat = chat.clone();
                    if create.is_some() && later.is_none() {
                        first = Some((
                            chat.clone(),
                            Message {
                                now: true,
                                ..message.clone()
                            },
                        ));
                    }
                    let scheduled = later.is_some();
                    let request = match later {
                        Some((when, to)) => Request::Schedule {
                            chat: chat.clone(),
                            message: message.clone(),
                            to: Box::new(to),
                            when,
                        },
                        None => request,
                    };
                    let id = self.ask_with_notes(request, &notes, cx);
                    if let Some(new) = create {
                        self.asked.insert(new, Asked::New(id));
                    }
                    sent = Some(id);
                    let pending =
                        if compacts(&draft.text) && draft.files.is_empty() && notes.is_empty() {
                            Asked::Command(chat, Some(draft.text))
                        } else {
                            let draft = self.first_draft(&chat, id, draft);
                            if let Some(draft) = &draft {
                                self.windows.pending(id, &chat, draft, &self.desk);
                            }
                            let owner = draft
                                .as_ref()
                                .and_then(|_| self.desk.row(&chat))
                                .filter(|_| !self.desk.provisional(&chat))
                                .map(|r| {
                                    Box::new(crate::shell::popout::DraftOwner::new(
                                        r,
                                        self.desk.kept.next.get(&chat),
                                    ))
                                });
                            Asked::Send {
                                chat,
                                draft,
                                owner,
                                scheduled,
                            }
                        };
                    self.asked.insert(id, pending);
                    break;
                }
                _ => self.ask(request),
            }
        }
        if self.desk.page != page {
            self.turned(cx);
        }
        self.field_request = sent;
        // A send also chooses the live tail if the watch of the selected
        // chat has not delivered its first snapshot yet.
        if let Some(chat) = self.desk.page.chat() {
            self.positions.forget(chat);
        }
        if let Some((chat, message)) = first {
            // Watch is on its way. Its first snapshot reconciles the
            // pending row with the queue in the engine.
            self.opened(
                chat,
                0,
                vec![],
                Head {
                    queue: vec![message],
                    ..Default::default()
                },
                cx,
            );
        }
        if let Some(open) = self.here() {
            open.feed.clone().update(cx, |feed, cx| feed.to_end(cx));
        }
        self.save(cx);
        cx.notify();
        true
    }

    pub(crate) fn answering(&self, chat: &str, ask: &str) -> bool {
        self.asked.values().any(|request| {
            matches!(request,
                Asked::Answer { card, .. } if card.chat == chat && card.ask.id == ask
            )
        })
    }

    /// Keep a retry tied to the exact question, including a child's card.
    pub(crate) fn answer(
        &mut self,
        walk: &crate::walk::Walk,
        answer: Answer,
        draft: Draft,
        notes: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let chat = &walk.card.chat;
        let request = if let Some(files) = &walk.files {
            let Answer::Chosen(answers) = answer else {
                return;
            };
            Request::AnswerFiles {
                chat: chat.clone(),
                reply: Box::new(files.checked(answers)),
            }
        } else {
            Request::Answer {
                chat: chat.clone(),
                ask: walk.card.ask.id.clone(),
                answer,
            }
        };
        self.new_target(cx);
        let id = self.ask_with_notes(request, &notes, cx);
        // A button sends no draft. Only consuming or clearing the field
        // releases words that still belong to the same question.
        self.field_request = Some(id);
        self.asked.insert(
            id,
            Asked::Answer {
                owner: self.desk.page.chat().unwrap_or(chat).to_owned(),
                card: walk.card.clone(),
                draft: self.answer_draft(draft),
                files: walk.files.as_ref().map(|f| f.uncertain.clone()),
            },
        );
        cx.emit(Happened::Field);
        cx.notify();
    }

    /// Whether there was something to stop.
    pub fn stop(&mut self, cx: &mut Context<Self>) -> bool {
        if self.wait_for_engine(cx) {
            return false;
        }
        let Some(row) = self.desk.open().filter(|r| r.status != Status::Idle) else {
            return false;
        };
        let id = self.request(Request::Stop {
            chat: row.chat.clone(),
            turn: row.turn,
        });
        self.begin_action(cx);
        self.field_request = Some(id);
        true
    }

    pub(crate) fn closing_chat(&self, chat: &str) -> bool {
        self.asked
            .values()
            .any(|ask| matches!(ask, Asked::Close { row,.. } if row.chat == chat))
    }

    fn close_request(&self, row: &Row, mode: CloseMode) -> Request {
        Request::CloseIf {
            chat: row.chat.clone(),
            expected: self.target_opening(&row.chat),
            copy: row.copy,
            mode,
        }
    }

    pub fn close(&mut self, chat: &str, cx: &mut Context<Self>) {
        let Some(row) = self.desk.row(chat) else {
            return;
        };
        if snapshot::is_view(chat) {
            self.desk.kept.views.insert(chat.to_owned(), (0, 0));
            self.take_out(chat, cx);
            return;
        }
        if self.restarting() {
            self.closing = None;
            self.wait_for_engine(cx);
            return;
        }
        let mode = if closable(row) {
            CloseMode::Close
        } else {
            CloseMode::Stop(row.turn)
        };
        let request = self.close_request(row, mode);
        let previous = self
            .closing
            .take()
            .filter(|(_, when)| when.elapsed() < SURE);
        if matches!(mode, CloseMode::Close)
            && let Some((previous, _)) = &previous
            && let Request::CloseIf {
                chat: prior,
                expected,
                ..
            } = previous.as_ref()
            && prior == chat
            && *expected != self.target_opening(chat)
        {
            // A second press was meant for the warning's opening. Even an
            // idle replacement needs a fresh action of its own.
            return;
        }
        let sure = previous.is_some_and(|(prior, _)| *prior == request);
        if matches!(mode, CloseMode::Stop(_)) && !sure {
            self.closing = Some((Box::new(request), Instant::now()));
            let words = tr::AGENT_IS_STILL_WORKING_ONCE_MORE.get();
            return self.say(words.into(), cx);
        }
        let row = Box::new(row.clone());
        if row.copy && self.windows.single() {
            if self.windows.close_copy(row, request, cx) {
                self.take_out(chat, cx);
            }
        } else {
            self.request_close(row, request, None, cx);
        }
    }

    pub(crate) fn request_close(
        &mut self,
        row: Box<Row>,
        request: Request,
        slot: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let id = self.request(request);
        if slot.is_none() {
            self.take_out(&row.chat, cx);
        }
        let field = self.desk.kept.closing_field(&row, slot);
        self.asked.insert(
            id,
            Asked::Close {
                row,
                field,
                gone: false,
            },
        );
    }

    fn forget(&mut self, chat: &str) {
        self.positions.forget(chat);
        if self.opening.contains_key(chat) {
            self.unwatch(chat.into());
        }
        self.edits.remove(chat);
        self.open.retain(|o| o.chat != chat);
        self.coming.retain(|c| c != chat);
    }

    fn take_out(&mut self, chat: &str, cx: &mut Context<Self>) {
        self.forget(chat);
        let page = self.desk.page.clone();
        self.desk.closed(chat);
        if self.desk.page != page {
            self.turned(cx);
        }
        self.save(cx);
        cx.notify();
    }

    fn request_reopen(&mut self, chat: String) {
        let id = self.request(Request::Reopen { chat: chat.clone() });
        self.asked.insert(id, Asked::Visit);
        self.awaited = Some((chat, Some(id)));
    }

    pub(crate) fn visit_thread(&mut self, chat: &str, cx: &mut Context<Self>) {
        if snapshot::is_view(chat) {
            return self.show_view(chat.to_owned(), cx);
        }
        if self.desk.row(chat).is_some() {
            self.go(Page::Chat(chat.to_string()), cx);
        } else if !self.wait_for_engine(cx) {
            self.request_reopen(chat.into());
        }
    }

    /// Brings back the thread that was closed last.
    pub fn reopen(&mut self, cx: &mut Context<Self>) {
        match self.desk.last_closed() {
            Some(chat) if snapshot::is_view(&chat) => self.show_view(chat, cx),
            Some(_) if self.wait_for_engine(cx) => {}
            Some(id) if self.desk.kept.past_terminals.contains_key(&id) => {
                let past = self.desk.kept.past_terminals.remove(&id).unwrap();
                self.open_past(past, cx);
                self.save(cx);
            }
            Some(chat) => {
                self.request_reopen(chat);
                self.save(cx);
            }
            None => self.say(tr::NO_THREAD_WAS_CLOSED.get().into(), cx),
        }
    }

    pub fn suggest_title(&mut self, ticket: u64, proposal: talk::naming::Proposal) {
        let id = self.request(Request::SuggestTitle {
            ticket,
            proposal: Box::new(proposal),
        });
        self.asked.insert(id, Asked::SuggestTitle(ticket));
    }

    pub fn rename_if(&mut self, expected: talk::naming::Target, name: String) -> u64 {
        let id = self.request(Request::RenameIf {
            expected: Box::new(expected),
            name,
        });
        self.asked.insert(id, Asked::CheckedRename);
        id
    }

    pub(crate) fn rename_request(
        &mut self,
        chat: String,
        past: Option<Box<Past>>,
        name: String,
    ) -> u64 {
        let id = self.request(match past {
            Some(past) => Request::Remember {
                past,
                change: talk::wire::Bookmark::Name(name),
            },
            None => Request::Rename { chat, name },
        });
        self.asked.insert(id, Asked::Rename);
        id
    }

    pub fn rename(&mut self, chat: String, window: &mut Window, cx: &mut Context<Self>) {
        if snapshot::is_view(&chat) {
            return;
        }
        let chat = self
            .original_chat(&chat)
            .map(|row| row.chat.clone())
            .unwrap_or(chat);
        let past = self.console_past(&chat).cloned().map(Box::new);
        self.rename_field(chat, past, window, cx);
    }

    fn rename_field(
        &mut self,
        chat: String,
        past: Option<Box<Past>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Its field reads this model: it is made when nobody holds it.
        let model = cx.entity();
        window.defer(cx, move |window, cx| {
            let of = model.clone();
            over::open(
                &model,
                "rename",
                Place::Top(140.),
                window,
                cx,
                |window, cx| Rename::new(of, chat, past, window, cx),
            );
        });
    }

    pub fn pin(&mut self, chat: String, on: bool, cx: &mut Context<Self>) {
        if snapshot::is_view(&chat) {
            self.desk.pin_view(chat, on, now());
            self.save(cx);
            cx.notify();
            return;
        }
        if self.wait_for_engine(cx) {
            return;
        }
        if let Some(past) = self.console_past(&chat) {
            if on {
                self.ask(Request::Remember {
                    past: Box::new(past.clone()),
                    change: talk::wire::Bookmark::Pin,
                });
            }
        } else if self
            .desk
            .row(&chat)
            .is_some_and(|r| r.session.as_ref().is_some_and(|id| !id.is_empty()) || r.pinned > 0)
        {
            self.ask(Request::Pin { chat, on });
        }
    }

    pub(crate) fn send_queued(
        &mut self,
        message: String,
        target: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.wait_for_engine(cx) {
            return;
        }
        if let Some(row) = self.desk.open()
            && row.recipients.get(&message).map(|a| &a.agent) == target.as_ref()
        {
            self.ask(Request::Deliver {
                chat: row.chat.clone(),
                turn: row.turn,
                message,
                target,
            });
        }
    }

    pub fn stop_job(&mut self, job: String, cx: &mut Context<Self>) {
        if self.wait_for_engine(cx) {
            return;
        }
        if let Some(chat) = self.desk.page.chat() {
            self.ask(Request::StopJob {
                chat: chat.to_owned(),
                job,
            });
        }
    }

    pub fn choose(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        if let Some(set) = self.desk.choose(change) {
            self.ask(set);
        }
        self.start_ahead(cx);
        self.save(cx);
        cx.notify();
    }

    /// A checkout choice belongs to the next terminal or message, once.
    fn take_worktree(&mut self, cx: &mut Context<Self>) -> Option<Option<String>> {
        if self.desk.page != Page::New || !self.places.new {
            return None;
        }
        self.places.new = false;
        cx.notify();
        Some(self.places.base.take())
    }

    pub(crate) fn launch(&mut self, command: crate::Launch, cx: &mut Context<Self>) {
        let command = match command {
            crate::Launch::In(folder) if folder == std::path::Path::new(&self.desk.kept.folder) => {
                match self.take_worktree(cx) {
                    Some(base) => crate::Launch::Worktree { folder, base },
                    None => crate::Launch::In(folder),
                }
            }
            other => other,
        };
        cx.emit(Happened::Terminal(command));
    }

    /// Does what a line of a menu says.
    pub fn run(&mut self, act: Do, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            Do::Separate(on) => self.separate(on, cx),
            Do::Base(branch) => self.pick_branch(branch, cx),
            Do::Launch(command) => self.launch(command, cx),
            Do::ProjectActions(folder) => {
                crate::worktrees::actions::open(cx.entity(), folder, window, cx)
            }
            Do::ProjectTerminal { folder, agent } => {
                if !self.terminal {
                    return;
                }
                // This menu belongs to the project, even when the current
                // draft has a separate checkout or different permissions.
                let command = if let Some(agent) = agent {
                    if !self.desk.agent(&agent).is_some_and(|a| a.installed) {
                        let why = tr::NOT_INSTALLED_HERE.get();
                        return self.say(format!("{agent} {why}"), cx);
                    }
                    crate::Launch::Agent(Box::new(crate::AgentTerminal {
                        agent,
                        settings: Default::default(),
                        folder,
                        resume: None,
                        tree: None,
                    }))
                } else {
                    crate::Launch::In(folder.into())
                };
                cx.emit(Happened::Terminal(command));
            }
            Do::NewTerminal => {
                let Some(agent) = self.desk.agent_here().filter(|a| a.installed) else {
                    return;
                };
                let row = self.desk.open();
                let new = crate::AgentTerminal {
                    agent: agent.agent.clone(),
                    settings: self.desk.settings(),
                    folder: row.map_or(&self.desk.kept.folder, |r| &r.folder).clone(),
                    resume: None,
                    tree: self.take_worktree(cx),
                };
                cx.emit(Happened::Terminal(crate::Launch::Agent(Box::new(new))));
            }
            Do::ResumeTerminal(chat) => {
                let Some(row) = self.desk.row(&chat) else {
                    return;
                };
                let Some(agent) = self.desk.agent(&row.agent) else {
                    return;
                };
                if agent.acp.as_ref().is_some_and(|a| a.resume.is_empty()) {
                    let why = tr::NO_TERMINAL_RESUME.get();
                    return self.say(format!("{} {why}", agent.name), cx);
                }
                if row.status != Status::Idle || row.going.is_some() {
                    return self.say(tr::STOP_BUSY_AGENT.get().into(), cx);
                }
                let session = row.session.clone().filter(|s| !s.is_empty());
                if session.is_none() && (row.turn > 0 || row.title != Title::None) {
                    return self.say(tr::SESSION_NOT_SAVED_YET.get().into(), cx);
                }
                if !agent.installed || row.live.is_some() || row.copy || row.reading {
                    return self.say(tr::CONVERSATION_UNAVAILABLE.get().into(), cx);
                }
                let terminal = crate::AgentTerminal {
                    agent: row.agent.clone(),
                    settings: row.settings.clone(),
                    folder: row.folder.clone(),
                    resume: session.map(|id| (chat.clone(), id)),
                    tree: None,
                };
                if self.desk.open().is_none_or(|r| r.chat != chat) {
                    self.go(Page::Chat(chat), cx);
                }
                cx.emit(Happened::Terminal(crate::Launch::Agent(Box::new(terminal))));
            }
            Do::ConfigureAgent => crate::agent_profile::open(cx.entity(), window, cx),
            Do::Agent(agent) => {
                self.select_agent(agent, cx);
                if self
                    .desk
                    .agent_here()
                    .is_some_and(|a| a.acp.is_some() && a.installed)
                {
                    self.ask_commands();
                }
                cx.notify();
                self.save(cx);
                self.start_ahead(cx);
            }
            Do::Compact => {
                let compact = Draft {
                    text: COMPACT.into(),
                    files: vec![],
                };
                self.send(compact, false, cx);
            }
            // The menu does this one itself.
            Do::Whole | Do::Installers | Do::Give => {}
            Do::Model(model) => {
                self.choose(|s| s.model = model, cx);
                if self
                    .desk
                    .agent_here()
                    .is_some_and(|a| a.acp.is_some() && a.installed)
                {
                    self.ask_commands();
                }
            }
            Do::Effort(effort) => self.choose(|s| s.effort = effort, cx),
            Do::Speed(speed) => self.choose(|s| s.speed = speed, cx),
            Do::Access(access) => self.choose(|s| s.access = access, cx),
            Do::Folder(folder) => self.choose_project(folder, cx),
            Do::NewIn(project) => {
                self.choose_project(project, cx);
                self.go(Page::New, cx);
            }
            Do::Project(path, turn) => self.turn_project(path, turn, cx),
            Do::TakeBack(path) => {
                self.turn_project(path.clone(), Turn::Add, cx);
                self.choose_project(path, cx);
            }
            Do::AddFolder => self.add_folder(window, cx),
            Do::Scratch => self.scratch_thread(cx),
            Do::Repositories => self.choose_repositories(window, cx),
            Do::MakeProject(chat) => self.promote_scratch(&chat, cx),
            Do::PickTerminalFolder => Self::pick_folder(window, cx, |_, path, cx| {
                cx.emit(Happened::Terminal(crate::Launch::In(path)));
            }),
            Do::CloseConsole(key) => {
                if self.desk.kept.consoles.contains_key(&key) {
                    cx.emit(Happened::EndConsole(key))
                }
            }
            Do::UnreadConsole(choice, turn) => {
                if self
                    .unread_target(&choice.key)
                    .is_some_and(|(current, n)| current == *choice && n == turn)
                {
                    cx.emit(Happened::UnreadConsole(*choice, turn))
                }
            }
            Do::ReturnConsole(choice) => {
                if self.can_return(&choice) {
                    cx.emit(Happened::ReturnConsole(*choice))
                }
            }
            Do::Close(chat, expected) => {
                if self.target_opening(&chat) == expected {
                    self.close(&chat, cx);
                }
            }
            Do::Quote(chat, selection) => self.quote(&chat, &selection, cx),
            Do::Branch(chat, cut) => {
                crate::transfer::show(cx.entity(), chat, Some(*cut), None, window, cx)
            }
            Do::Rewind(source) => self.rewind(*source, window, cx),
            Do::Transfer(chat) => crate::transfer::open(cx.entity(), chat, window, cx),
            Do::Rename(chat) => self.rename(chat, window, cx),
            Do::ThreadWindow(chat) => self.thread_window(chat, window, cx),
            Do::ExportThread(chat) => self.export_thread(chat, window, cx),
            Do::RemoveCopy(chat) => self.remove_copy(chat, window, cx),
            Do::Arrange(edit) => self.arrange(*edit, window, cx),
            Do::Ports(chat) => crate::ports::open(cx.entity(), chat, window, cx),
            Do::Beside(current, next) => {
                if self.desk.page.chat() == Some(&current) {
                    self.show_beside(next, cx);
                }
            }
            Do::Pin(chat, on) => self.pin(chat, on, cx),
            Do::PinPast(past) => self.ask(Request::Remember {
                past,
                change: talk::wire::Bookmark::Pin,
            }),
            Do::RenamePast(past) => self.rename_field(String::new(), Some(past), window, cx),
            Do::Quiet(chat, opened, mute) => self.quiet(chat, opened, mute, cx),
            Do::Unread(chat) => {
                if snapshot::is_view(&chat) || !self.desk.row(&chat).is_some_and(crate::can_mark) {
                    return;
                }
                self.marked = Some(chat.clone());
                self.ask(Request::Unread { chat });
            }
            Do::Copy(chat) => self.copy(&chat, None, cx),
            Do::Clipboard(path) => cx.write_to_clipboard(ClipboardItem::new_string(path)),
            Do::Asset(action) => action.run(self, window, cx),
            Do::View(view) => self.choose_view(view, cx),
            Do::Tree(path) => self.choose_tree(path, cx),
            Do::Member(path) => self.choose_member(path, cx),
            Do::NotesTo(agent) => {
                if let Some(root) = self.root() {
                    self.desk.kept.agent = agent;
                    self.choose_project(root, cx);
                    self.go(Page::New, cx);
                }
            }
            Do::CopyNotes => {
                let root = self.root().unwrap_or_default();
                let notes = self.desk.kept.notes.waiting(&root).cloned().collect();
                let action = self.field_action;
                let read = notes::as_now(notes, cx.background_executor());
                cx.spawn(async move |model, cx| {
                    let located = read.await;
                    let _ = model.update(cx, |model, cx| {
                        if model.field_action == action {
                            let text = notes::told(&located, "");
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                        }
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    /// Shows a file beside the conversation, at these lines. `from`: where
    /// “back” leads.
    pub fn open_file(
        &mut self,
        path: &str,
        lines: Option<(u32, u32)>,
        from: Option<Tab>,
        cx: &mut Context<Self>,
    ) {
        self.open_place(feed::places::Place::file(path.to_owned(), lines), from, cx)
    }

    pub fn open_place(
        &mut self,
        mut place: feed::places::Place,
        from: Option<Tab>,
        cx: &mut Context<Self>,
    ) {
        if self.remote_machine().is_some() {
            self.say(tr::REMOTE_FILES_UNAVAILABLE.get().into(), cx);
            return;
        }
        if let Some(guest) = client::wsl::current() {
            let Some(name) = guest.paths.in_window(&place.path) else {
                self.say(tr::REMOTE_FILES_UNAVAILABLE.get().into(), cx);
                return;
            };
            place.path = name;
        }
        if self.root().is_none() {
            if !place.suffix.is_empty() {
                return cx.open_url(&feed::places::file_url(&place.path, &place.suffix));
            }
            return cx.open_with_system(Path::new(&place.path));
        }
        self.show_panel(Tab::Files, cx);
        cx.emit(Happened::File(Ask {
            place,
            from,
            source: None,
        }));
    }

    pub fn add_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        Self::pick_folder(window, cx, |model, path, cx| {
            // A folder inside a repository is the repository.
            let project = client::place::project(&path.to_string_lossy());
            model.turn_project(project.clone(), Turn::Add, cx);
            model.choose_project(project, cx);
            cx.emit(Happened::Field);
        });
    }

    fn pick_folder(
        window: &mut Window,
        cx: &mut Context<Self>,
        take: impl FnOnce(&mut Self, PathBuf, &mut Context<Self>) + 'static,
    ) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |model, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next() {
                let _ = model.update(cx, |model, cx| {
                    if let Some(guest) = client::wsl::current()
                        && path
                            .to_str()
                            .and_then(|p| guest.paths.from_windows(p))
                            .is_none()
                    {
                        model.say(tr::REMOTE_FILES_UNAVAILABLE.get().into(), cx);
                        return;
                    }
                    take(model, path, cx)
                });
            }
        })
        .detach();
    }
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[test]
fn only_confirmed_last_closes_vacate_a_folder() {
    let mut map = ThreadFolders::default();
    let row = |chat: &str, folder: &str| talk::wire::Row {
        chat: chat.into(),
        folder: folder.into(),
        ..Default::default()
    };
    assert!(
        map.update(
            &[row("a", "/shop"), row("b", "/shop"), row("c", "/site")],
            &[]
        )
        .is_empty()
    );
    assert!(map.update(&[], &["a".into()]).is_empty());
    assert!(map.update(&[row("d", "/shop")], &["b".into()]).is_empty());
    assert_eq!(map.update(&[], &["d".into()]), ["/shop".to_owned()].into());
    assert!(map.update(&[], &["d".into()]).is_empty());
    map.0.clear();
    assert!(map.update(&[], &["c".into()]).is_empty());
}

#[gpui::test]
fn sent_cards_expire_at_startup_and_while_the_window_stays_open(cx: &mut gpui::TestAppContext) {
    let source = || {
        let mut kept = Kept::default();
        for (id, sent) in [("expired", 1), ("recent", now()), ("waiting", 0)] {
            kept.notes.all.push(notes::Note {
                id: id.into(),
                sent,
                ..Default::default()
            });
        }
        kept
    };
    let model = cx.new(|cx| Model::with_initial(|_| 1, None, source, cx));
    cx.run_until_parked();
    let ids = || {
        model.read_with(cx, |m, _| {
            m.desk
                .kept
                .notes
                .all
                .iter()
                .map(|n| n.id.clone())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(ids(), ["recent", "waiting"]);
    cx.executor()
        .advance_clock(Duration::from_millis(notes::KEPT));
    cx.run_until_parked();
    assert_eq!(ids(), ["waiting"]);
    assert!(model.read_with(cx, |m, _| m.reminder.is_none()));
}

#[gpui::test]
fn attention_follows_confirmed_transitions_in_background(cx: &mut gpui::TestAppContext) {
    use Status::{Blocked, Idle, Working};
    use std::{cell::RefCell, rc::Rc};
    let model = cx.new(|cx| Model::new(|_| 1, None, cx));
    let heard = Rc::new(RefCell::new(Vec::new()));
    let record = heard.clone();
    cx.update(|cx| {
        cx.subscribe(&model, move |_, e, _| {
            if let Happened::Attention(sound, _) = e {
                record.borrow_mut().push(*sound)
            }
        })
        .detach();
    });
    let mut tell = |status, front: bool, here: &str, parent: Option<&str>, restart: bool| {
        model.update(cx, |m, cx| {
            m.terminal = true;
            m.front = front;
            m.desk.page = Page::Chat(here.into());
            let mut messages = vec![];
            if restart {
                messages.push(Word::Here)
            }
            messages.push(Word::News(News::Rows {
                revision: [0; 2],
                rows: vec![Row {
                    chat: "a".into(),
                    status,
                    parent: parent.map(str::to_owned),
                    folder: "/shop".into(),
                    ..Default::default()
                }],
                gone: vec![],
            }));
            m.hear(messages, cx);
        });
        std::mem::take(&mut *heard.borrow_mut())
    };
    assert!(tell(Blocked, false, "a", None, true).is_empty());
    assert!(tell(Working, true, "a", None, false).is_empty());
    assert!(tell(Idle, true, "a", None, false).is_empty());
    assert_eq!(tell(Blocked, false, "a", None, false), ["blocked"]);
    assert!(tell(Blocked, false, "a", None, false).is_empty());
    assert!(tell(Idle, false, "a", None, false).is_empty());
    assert!(tell(Working, true, "b", None, false).is_empty());
    assert_eq!(tell(Idle, true, "b", None, false), ["done"]);
    assert!(tell(Idle, true, "b", None, false).is_empty());
    assert!(tell(Working, false, "b", None, false).is_empty());
    assert!(tell(Idle, false, "b", None, true).is_empty());
    assert!(tell(Blocked, true, "b", Some("b"), false).is_empty());
    assert!(tell(Working, true, "b", Some("b"), false).is_empty());
    assert!(tell(Idle, false, "b", Some("b"), false).is_empty());
    assert_eq!(tell(Blocked, true, "c", Some("b"), false), ["blocked"]);
}
