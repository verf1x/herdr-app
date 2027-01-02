//! What the window knows and what the person chose, without a pixel of it.

mod index;
mod preferences;

use crate::list::{Drawn, Keep, Passing, Source};
use crate::notes::Notes;
use crate::panel::Panel;
use crate::projects::{Project, Which, of, projects};
use feed::now;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use talk::wire::{AgentRow, NextAgent, Projects, Request, Row, Turn};
use talk::*;

/// Messages begun and not sent that are kept.
pub(crate) const DRAFTS: usize = 30;
/// Closed threads that can be brought back, one after another.
const CLOSED: usize = 20;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Engine {
    #[default]
    Connecting,
    Here,
    Away(String),
}

/// Durable identity for a field or file. A thread keeps its creation time
/// across Reopen. A new thread can reuse its name, even in the same folder.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Thread {
    pub chat: String,
    pub opened: Time,
    // Preserve the digest of profiles from before the folder was recorded.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
}

impl Thread {
    pub fn of(row: &Row) -> Self {
        Self {
            chat: row.chat.clone(),
            opened: row.first_opened(),
            folder: row.folder.clone(),
        }
    }

    pub fn owns(&self, row: &Row) -> bool {
        self.chat == row.chat && self.opened == row.first_opened() && self.folder == row.folder
    }
}

/// What is in the middle of the window.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Page {
    /// Of a thread that does not exist yet.
    #[default]
    New,
    Chat(String),
    Terminal(String),
}

impl Page {
    pub fn terminal(&self) -> Option<&str> {
        match self {
            Page::Terminal(key) => Some(key),
            _ => None,
        }
    }
    pub(crate) fn selected(&self) -> Option<&str> {
        self.chat().or_else(|| self.terminal())
    }

    pub fn chat(&self) -> Option<&str> {
        match self {
            Page::Chat(chat) => Some(chat),
            Page::New | Page::Terminal(_) => None,
        }
    }
}

/// What a row says without words, the most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    Asks,
    Works,
    Failed,
    Done,
    /// It rests, something it began goes on.
    Waits,
}

pub fn mark(row: &Row) -> Option<Mark> {
    match (row.status, row.ended) {
        (Status::Blocked, _) => Some(Mark::Asks),
        (Status::Working, _) => Some(Mark::Works),
        (_, _) if row.live.as_ref().is_some_and(|live| live.busy) => Some(Mark::Works),
        (_, Ended::Broken) if row.unread && row.parent.is_none() => Some(Mark::Failed),
        // Also of one that the person marked.
        _ if row.unread && row.parent.is_none() => Some(Mark::Done),
        _ if row.going.is_some() => Some(Mark::Waits),
        _ => None,
    }
}

pub(crate) fn can_mark(row: &Row) -> bool {
    row.status == Status::Idle
        && row.parent.is_none()
        && row.session.as_ref().is_some_and(|s| !s.is_empty())
        && matches!(mark(row), None | Some(Mark::Waits))
}

pub(crate) fn can_pin(row: &Row) -> bool {
    row.pinned > 0
        || talk::snapshot::is_view(&row.chat)
        || row.session.as_ref().is_some_and(|s| !s.is_empty())
}

/// Whether it can be closed at once: an agent in the middle of something is
/// stopped first.
pub fn closable(row: &Row) -> bool {
    row.status == Status::Idle && row.background.is_none()
}

/// A message that is not sent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    pub text: String,
    pub files: Vec<String>,
}

impl Draft {
    /// These words, and then what was written after them.
    pub fn before(mut self, later: Draft) -> Draft {
        self.append(later);
        self
    }

    pub(crate) fn append(&mut self, later: Draft) {
        if !later.text.trim().is_empty() {
            if self.text.is_empty() {
                self.text = later.text;
            } else {
                self.text.push_str("\n\n");
                self.text.push_str(&later.text);
            }
        }
        self.attach(later.files);
    }

    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty()
    }

    /// The same file goes once.
    pub fn attach(&mut self, files: impl IntoIterator<Item = String>) {
        for file in files {
            if !self.files.contains(&file) {
                self.files.push(file);
            }
        }
    }
}

/// What the window finds again after a restart.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    #[serde(skip_serializing_if = "crate::launch::WindowTheme::system")]
    pub(crate) window_theme: crate::launch::WindowTheme,
    pub open: Option<String>,
    #[serde(skip_serializing_if = "crate::shell::thread_tabs::Tabs::empty")]
    pub(crate) thread_tabs: crate::shell::thread_tabs::Tabs,
    /// Only the selected live chat. No snapshot or terminal can turn into a live chat.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_session: Option<Past>,
    /// Local opening and pin times for Kit conversations. Zero hides or unpins one.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub views: BTreeMap<String, (Time, Time)>,
    /// Only the list label and date. The text is a private file read on demand.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) imported: BTreeMap<String, crate::model::library::Stored>,
    /// Of the next new thread.
    pub agent: String,
    /// Absent follows the system locale.
    pub language: Option<String>,
    pub folder: String,
    /// Last linked checkout and its main folder, for a checkout removed while away.
    pub linked: Option<(String, String)>,
    /// Local commands are never taken from the repository or a transcript.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub project_actions: BTreeMap<String, Vec<client::place::worktree::Action>>,
    pub list: Keep,
    /// What was chosen last, by the agent.
    pub choices: BTreeMap<String, Settings>,
    /// By the chat, the last changed at the end. Of a new thread: under no name.
    pub drafts: Vec<(String, Draft)>,
    /// Only fields with text or attachments need an identity across restarts.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) draft_owners: BTreeMap<String, crate::shell::popout::DraftOwner>,
    /// Ordered sends for a thread that may never reach the journal.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) first_drafts: BTreeMap<String, crate::model::first::FirstDrafts>,
    /// Once the field owns a returned first message, its edits still
    /// belong to the recipient of the submission.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) first_for: BTreeMap<String, crate::composer::parked::Recipient>,
    /// The field belongs to a refused answer. Only the destination
    /// survives a restart. The question and other answers never do.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) answer_for: BTreeMap<String, crate::composer::parked::Recipient>,
    /// A separate editor, keyed by thread, never replacing the main draft.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) window_drafts: BTreeMap<String, crate::shell::popout::WindowDraft>,
    /// Optional inline presentation of the exact words in each draft.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) chips: BTreeMap<String, Vec<crate::composer::chips::Chip>>,
    /// Only an explicit exchange removes one of these.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) parked: Vec<crate::composer::parked::Parked>,
    /// Keep Enter to send on profiles made before the option existed.
    pub send_with_modifier: bool,
    /// Five seconds to undo an ordinary local send, only when requested.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undo_send: bool,
    /// Begin reading the next long final answer at its first paragraph.
    pub hold_long_answers: bool,
    pub render_math: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) disable_web_preview: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) disable_terminal_resume: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) ignore_panel_files: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) ignore_viewer_commands: bool,
    #[serde(skip_serializing_if = "crate::menu::links::editor::Editor::system")]
    pub(crate) editor: crate::menu::links::editor::Editor,
    /// Style Markdown in place without replacing its source characters.
    pub markdown_drafts: bool,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) per_project: BTreeMap<String, preferences::Preferences>,
    /// A queue edit returned after the field changed to a different agent.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub recovered: BTreeMap<String, (NextAgent, Draft)>,
    pub list_hidden: bool,
    pub sidebar: Option<f32>,
    pub panel: Panel,
    /// Project and Core address of its selected terminal, most recent last.
    pub terminals: Vec<(String, String)>,
    /// Live plain shells and the chat each was opened from. Only Core
    /// can confirm a shell is still alive after a window restart.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub consoles: BTreeMap<String, Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visible_console: Option<String>,
    /// Native Herdr layouts for terminal pages that have been split.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub console_layouts: BTreeMap<String, serde_json::Value>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub console_names: BTreeMap<String, String>,
    /// An agent picked in an existing chat. The running turn keeps its owner.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub next: BTreeMap<String, NextAgent>,
    pub notes: Notes,
    /// Ask what is left of the plans once a used-up limit has come back.
    pub limits_again: bool,
    /// Optional local estimates. Engine homes never receive these rates.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) model_prices: Vec<crate::limits::Rate>,
    /// Only silence a specific creation of this chat in this window.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) quiet: BTreeMap<String, Time>,
    /// No override follows the notification preference imported from Herdr.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_notifications: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dock_badge: Option<bool>,
    /// The last closed at the end.
    pub closed: Vec<String>,
    /// Only sessions that had no native chat when their terminal closed.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub past_terminals: BTreeMap<String, Past>,
    /// x, y, width, height.
    pub place: Option<[f32; 4]>,
}

/// The agent, the folder and the settings of the next new thread.
pub(crate) type Aim = (String, String, Settings);

/// A prepared host expires after five minutes. Allow a new request during
/// the last minute, but only if the person is still working on the draft.
const RENEW: Duration = Duration::from_secs(240);

/// A side question belongs to one source session in this window. A copy
/// seen in another window must never offer to write into a guessed source.
pub(crate) struct SideQuestion {
    pub source: String,
    pub session: Option<String>,
    pub agent: String,
    pub folder: String,
    pub opened: Time,
    pub question: String,
}

#[derive(Default)]
pub struct Desk {
    /// The profile that owns local scratch threads. Never imported from JSON.
    pub(crate) profile: Option<String>,
    rows: Vec<Row>,
    index: index::Index,
    pub(crate) consoles: Vec<Row>,
    pub agents: Vec<AgentRow>,
    pub engine: Engine,
    pub page: Page,
    before_new: Option<String>,
    pub kept: Kept,
    /// A temporary view over the same list, independent of the saved layout.
    pub(crate) inbox: bool,
    /// In a very narrow window the list covers the conversation on demand.
    /// None means both fit, so the saved preference applies.
    pub(crate) drawer: Option<bool>,
    /// Two visible conversations, in display order. Only `page` has the field.
    pub(crate) pair: Option<[String; 2]>,
    pub(crate) sides: BTreeMap<String, SideQuestion>,
    pub passing: Passing,
    /// What the engine keeps of the projects.
    pub projects: Projects,
    /// Made here, and the engine has not told of them yet.
    born: Vec<String>,
    /// The next rows are all there are.
    anew: bool,
    /// Projects and rows may arrive in either order on a fresh connection.
    waiting_projects: bool,
    /// The thread whose agent starts before its first message, and with what.
    ahead: Option<(String, Aim, Instant)>,
    ahead_error: Option<Problem>,
}

impl Desk {
    pub fn new(mut kept: Kept) -> Self {
        for (chat, to) in std::mem::take(&mut kept.answer_for) {
            kept.park_draft(chat, to);
        }
        Self {
            page: kept.open.clone().map_or(Page::New, Page::Chat),
            // Until the first catalogue arrives the two primary agents can
            // already accept a draft. The engine replaces these rows by ID.
            agents: [("claude", "Claude"), ("codex", "Codex")]
                .into_iter()
                .map(|(agent, name)| AgentRow {
                    agent: agent.into(),
                    name: name.into(),
                    installed: true,
                    acp: None,
                    models: vec![],
                    usual: Settings::default(),
                    can: Can {
                        mark: '/',
                        ..Default::default()
                    },
                })
                .collect(),
            kept,
            ..Self::default()
        }
    }

    // What the engine says.

    pub(crate) fn selected_session(&self) -> Option<Past> {
        let chat = self.page.chat()?;
        if snapshot::is_view(chat) {
            return None;
        }
        let Some(row) = self.open() else {
            // The profile can be saved before the very first snapshot.
            return self
                .kept
                .selected_session
                .as_ref()
                .filter(|p| p.chat.as_deref() == Some(chat))
                .cloned();
        };
        if row.copy || row.terminal.is_some() {
            return None;
        }
        Some(Past {
            chat: Some(chat.into()),
            agent: row.agent.clone(),
            folder: row.folder.clone(),
            project: row.project.clone(),
            session: row.session.as_ref().filter(|id| !id.is_empty())?.clone(),
            title: row.title.words().unwrap_or_default().into(),
            created: row.opened,
            updated: row.updated,
            ..Past::default()
        })
    }

    /// A session id or a name may arrive well after the draft was saved.
    /// Ignore activity timestamps so a stream does not keep writing the file.
    pub(crate) fn selection_changed(&self) -> bool {
        let Some(row) = self.open() else { return false };
        let known = self.kept.selected_session.as_ref();
        let Some(session) = row.session.as_ref().filter(|s| {
            !s.is_empty() && !row.copy && row.terminal.is_none() && !snapshot::is_view(&row.chat)
        }) else {
            return known.is_some();
        };
        known.is_none_or(|p| {
            p.chat.as_deref() != Some(&row.chat)
                || &p.session != session
                || p.agent != row.agent
                || p.folder != row.folder
                || p.project != row.project
                || p.created != row.opened
                || p.title != row.title.words().unwrap_or_default()
        })
    }

    /// Missing from a complete new list, never a normal close notification.
    pub(crate) fn missing_selection(&self, rows: &[Row], gone: &[String]) -> Option<Past> {
        if !self.anew {
            return None;
        }
        let id = self.page.chat()?;
        if self.provisional(id) || rows.iter().any(|r| r.chat == id) || gone.iter().any(|c| c == id)
        {
            return None;
        }
        self.selected_session()
    }

    pub fn here(&mut self) {
        for group in self.kept.first_drafts.values_mut() {
            group.reconnect();
        }
        self.ahead = None;
        self.ahead_error = None;
        self.waiting_projects = true;
        (self.engine, self.anew) = (Engine::Here, true);
    }

    pub fn rows_came(&mut self, rows: Vec<Row>, gone: &[String]) {
        self.rows_came_keeping(rows, gone, |_| false);
    }

    pub(crate) fn rows_came_keeping(
        &mut self,
        mut rows: Vec<Row>,
        gone: &[String],
        mut keep: impl FnMut(&Row) -> bool,
    ) {
        for row in &rows {
            self.kept.check_draft_owner(row);
        }
        // One left behind by a window that ended is nobody's.
        rows.retain(|r| !self.is_needless(r) || self.row(&r.chat).is_some() || keep(r));
        let snapshot = std::mem::take(&mut self.anew);
        if snapshot {
            let seen: std::collections::HashSet<_> = rows.iter().map(|r| &r.chat).collect();
            self.kept
                .unlisted_first_returns(|chat| !seen.contains(chat) && !gone.contains(chat));
            self.born.retain(|b| !seen.contains(b));
            let lost = self.rows.iter().map(|r| &r.chat);
            let lost = lost.filter(|c| !seen.contains(c) && !self.born.contains(c));
            let lost: Vec<String> = lost.cloned().collect();
            for chat in lost {
                if self.page.chat() == Some(&chat) && self.kept.first_drafts.contains_key(&chat) {
                    // This is the same empty row a cold launch would miss.
                    // Do not select a neighbour and inherit its project.
                    self.go(Page::New);
                }
                self.take_out(&chat);
            }
        } else {
            self.born.retain(|b| !rows.iter().any(|r| r.chat == *b));
        }
        gone.iter().for_each(|chat| self.closed(chat));
        let single = rows.len() == 1;
        let shape = self.kept.list.shape.sound();
        let mut reorder = false;
        let mut refresh_tabs = snapshot || !gone.is_empty();
        for row in rows {
            if self
                .kept
                .next
                .get(&row.chat)
                .is_some_and(|next| next.agent == row.agent)
            {
                self.kept.next.remove(&row.chat);
            }
            self.begin_in(of(&row));
            let at = self.index.position(&row.chat);
            if !refresh_tabs {
                use crate::shell::thread_tabs::checkout;
                refresh_tabs = at.map_or_else(
                    || self.page.chat() == Some(&row.chat),
                    |i| checkout(&self.rows[i]) != checkout(&row),
                );
            }
            let moved = at.is_none_or(|i| Self::rank(&self.rows[i]) != Self::rank(&row));
            if single && moved {
                self.place(row, at);
                continue;
            }
            reorder |= moved;
            if let Some(i) = at {
                self.index
                    .replace(&self.rows[i], &row, shape.words && shape.tall(), self.inbox);
                self.rows[i] = row;
            } else {
                self.index.enter(&row, self.rows.len());
                self.rows.push(row);
            }
        }
        if reorder {
            self.sort();
        }
        if snapshot || !gone.is_empty() {
            self.forget_missing_project();
        }
        let held = self.passing.held.as_ref().and_then(|h| self.row(&h.0));
        if held.is_none_or(|r| matches!(mark(r), Some(Mark::Works | Mark::Asks))) {
            self.passing.held = None;
        }
        if refresh_tabs {
            self.prune_tabs();
        }
        // The one that was open when the window closed may be gone.
        if self.engine == Engine::Here
            && let Page::Chat(chat) = &self.page
            && self.row(chat).is_none()
        {
            self.go(self
                .rows
                .first()
                .filter(|_| !self.kept.first_drafts.contains_key(chat))
                .map_or(Page::New, |r| Page::Chat(r.chat.clone())));
        }
    }

    /// A copy where nothing was said, that nobody looks at or writes in.
    fn is_needless(&self, row: &Row) -> bool {
        let on_screen = self.page.chat() == Some(&row.chat) || self.paired(&row.chat);
        row.copy
            && !on_screen
            && !self.sides.contains_key(&row.chat)
            && self
                .kept
                .first_drafts
                .get(&row.chat)
                .is_none_or(|group| group.is_empty())
            && !self.kept.drafts.iter().any(|d| d.0 == row.chat)
            && !self
                .kept
                .parked
                .iter()
                .any(|p| p.chat == row.chat && p.owner.as_ref().is_none_or(|o| o.owns(row)))
            && !self.kept.recovered.contains_key(&row.chat)
            && self.kept.window_slot(row).is_none()
    }

    pub(crate) fn unused_copies(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|r| self.is_needless(r))
    }

    /// A copy of a thread, in the list before the engine tells of it.
    pub fn copy(&mut self, of: &str, chat: String, at: Time) -> bool {
        if talk::snapshot::is_view(of) {
            return false;
        }
        let Some(row) = self.row(of).cloned() else {
            return false;
        };
        self.born(Row {
            chat,
            title: row.title,
            agent: row.agent,
            folder: row.folder,
            project: row.project,
            checkout: row.checkout,
            branch: row.branch,
            settings: row.settings,
            copy: true,
            opened: at,
            updated: at,
            ..Row::default()
        });
        true
    }

    /// The pinned first, as they were pinned; the others by the time they came
    /// into the list alone: nothing that happens to a thread moves its row.
    fn rank(r: &Row) -> (bool, Time, Reverse<Time>, &str) {
        (r.pinned == 0, r.pinned, Reverse(r.opened), &r.chat)
    }
    fn sort(&mut self) {
        self.rows
            .sort_unstable_by(|a, b| Self::rank(a).cmp(&Self::rank(b)));
        self.index.remap(&self.rows, 0);
    }

    /// A single new, pinned or reopened thread does not reorder the others.
    fn place(&mut self, row: Row, old: Option<usize>) {
        if let Some(i) = old {
            self.rows.remove(i);
        }
        let at = self
            .rows
            .partition_point(|r| Self::rank(r) < Self::rank(&row));
        self.rows.insert(at, row);
        let from = old.map_or(at, |i| i.min(at));
        let end = old.map_or(self.rows.len(), |i| i.max(at) + 1);
        self.index.remap(&self.rows[..end], from);
    }

    /// A thread made here is in the list at once; the engine tells of it a
    /// moment later.
    pub(crate) fn pin_view(&mut self, chat: String, on: bool, at: Time) {
        if let Some(row) = self.rows.iter_mut().find(|r| r.chat == chat) {
            row.pinned = if on { at } else { 0 };
            self.kept.views.insert(chat, (row.opened, row.pinned));
            self.sort();
        }
    }

    pub fn born(&mut self, row: Row) {
        self.kept.check_draft_owner(&row);
        let old = self.index.position(&row.chat);
        self.born.push(row.chat.clone());
        self.place(row, old);
    }

    pub(crate) fn provisional(&self, chat: &str) -> bool {
        self.born.iter().any(|id| id == chat)
    }

    pub(crate) fn has_list(&self) -> bool {
        self.engine == Engine::Here && !self.anew
    }

    /// The engine already announced this copy. It need not survive a
    /// missing row in a future snapshot as an unacknowledged creation.
    pub(crate) fn received_copy(&mut self, row: Row) {
        debug_assert!(self.row(&row.chat).is_none());
        self.kept.check_draft_owner(&row);
        self.place(row, None);
    }

    pub fn agent_came(&mut self, mut agent: AgentRow) {
        // The installed program is Claude Code. The speaker in Kit is Claude.
        if agent.agent == "claude" && agent.name == "Claude Code" {
            agent.name.truncate("Claude".len());
        }
        match self.agents.iter_mut().find(|a| a.agent == agent.agent) {
            Some(old) => *old = agent,
            None => self.agents.push(agent),
        }
    }

    // The list.

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub(crate) fn list_hidden(&self) -> bool {
        !self.inbox && !self.drawer.unwrap_or(!self.kept.list_hidden)
    }

    pub(crate) fn drawer_open(&self) -> bool {
        self.drawer.is_some() && !self.list_hidden()
    }

    /// The list as it is drawn.
    pub fn list(&self) -> Drawn {
        if self.inbox {
            return crate::list::Entries(&self.rows, &self.consoles).inbox();
        }
        let source = Source {
            rows: crate::list::Entries(&self.rows, &self.consoles),
            told: &self.projects,
            keep: &self.kept.list,
            passing: &self.passing,
            here: self.page.selected(),
            chosen: &self.kept.folder,
            now: now(),
        };
        if self.profile.is_none() {
            return source.draw();
        }
        source.draw_with(|project| {
            if !self.scratch(&project.path) {
                return true;
            }
            project.name = feed::lang::book::NO_PROJECT.get().into();
            project.hint = Some(crate::words::name(&project.path).into());
            project.open
        })
    }

    /// The threads as the keys go through them: those that are drawn, from top
    /// to bottom, or all while the list is hidden.
    pub fn order(&self) -> Vec<usize> {
        match self.list_hidden() {
            true => crate::list::Entries(&self.rows, &self.consoles)
                .indexed()
                .map(|(i, _)| i)
                .collect(),
            false => self.list().order(),
        }
    }

    pub fn console(&self) -> Option<&Row> {
        let id = self.page.terminal()?;
        self.consoles.iter().find(|r| r.chat == id)
    }
    pub fn shown_row(&self) -> Option<&Row> {
        self.console().or_else(|| self.open())
    }

    pub fn console_title(&self, row: &Row) -> String {
        self.kept
            .console_names
            .get(&row.chat)
            .cloned()
            .or_else(|| match &row.title {
                Title::Words(name) => Some(name.clone()),
                _ => None,
            })
            .unwrap_or_else(|| {
                if row.agent.is_empty() {
                    feed::lang::book::TERMINAL.get()
                } else {
                    feed::lang::book::NEW_THREAD.get()
                }
                .to_string()
            })
    }

    pub fn console_at(&self, at: usize) -> Option<&Row> {
        self.consoles.get(at.checked_sub(self.rows.len())?)
    }
    pub(crate) fn page_at(&self, at: usize) -> Option<Page> {
        if let Some(row) = self.rows.get(at) {
            Some(Page::Chat(row.chat.clone()))
        } else {
            self.console_at(at)
                .map(|row| Page::Terminal(row.chat.clone()))
        }
    }

    pub fn row(&self, chat: &str) -> Option<&Row> {
        self.rows.get(self.index.position(chat)?)
    }

    /// The thread in the middle of the window.
    pub fn open(&self) -> Option<&Row> {
        self.row(self.page.chat()?)
    }

    pub(crate) fn leave_new(&self) -> Option<Page> {
        self.before_new
            .as_deref()
            .and_then(|id| self.row(id))
            .map(|r| Page::Chat(r.chat.clone()))
            .or_else(|| self.step(1))
    }

    pub(crate) fn paired(&self, chat: &str) -> bool {
        self.pair
            .as_ref()
            .is_some_and(|pair| pair.iter().any(|id| id == chat))
    }

    /// The other conversation and whether it is on the left.
    pub(crate) fn beside(&self) -> Option<(&Row, bool)> {
        let [left, right] = self.pair.as_ref()?;
        let here = self.page.chat()?;
        if here == left {
            Some((self.row(right)?, false))
        } else if here == right {
            Some((self.row(left)?, true))
        } else {
            None
        }
    }

    pub fn go(&mut self, page: Page) {
        if !page.chat().is_some_and(|id| self.paired(id)) {
            self.pair = None;
        }
        if page == Page::New && self.page != page {
            self.before_new = self.page.chat().map(str::to_owned);
            if self.scratch(&self.kept.folder) {
                self.kept.folder.clear();
            }
        }
        self.kept.visible_console = page.terminal().map(str::to_owned);
        if let Some(key) = page.terminal()
            && !key.contains('/')
            && let Some(row) = self.consoles.iter().find(|r| r.chat == key)
        {
            self.kept.folder = row.folder.clone();
        }
        self.kept.open = page.chat().map(str::to_owned);
        if let Some(row) = page.chat().and_then(|c| self.row(c)) {
            let held = mark(row).filter(|m| matches!(m, Mark::Failed | Mark::Done));
            let held = held.map(|mark| (row.chat.clone(), mark));
            // The next new thread begins where the person is.
            self.kept.folder = of(row).to_owned();
            self.passing.held = held;
        }
        self.page = page;
        self.record_tab();
    }

    /// The next thread down, or up; around the ends.
    pub fn step(&self, by: isize) -> Option<Page> {
        let order = self.order();
        let here = |at: &usize| {
            self.rows
                .get(*at)
                .or_else(|| self.console_at(*at))
                .is_some_and(|r| Some(r.chat.as_str()) == self.page.selected())
        };
        let next = match order.iter().position(here) {
            Some(at) => (at as isize + by).rem_euclid(order.len() as isize) as usize,
            None if by > 0 => 0,
            None => order.len().checked_sub(1)?,
        };
        self.nth(&order, next)
    }

    fn nth(&self, order: &[usize], n: usize) -> Option<Page> {
        self.page_at(*order.get(n)?)
    }

    /// The thread at this place of the list, from 0.
    pub fn at(&self, n: usize) -> Option<Page> {
        self.nth(&self.order(), n)
    }

    /// The next thread that needs the person: asks, failed, done.
    pub fn needs(&self) -> Option<Page> {
        if self.inbox {
            return self.step(1);
        }
        let mut all = crate::list::Entries(&self.rows, &self.consoles)
            .indexed()
            .filter_map(|(at, row)| Some((mark(row)?, at)))
            .filter(|m| !matches!(m.0, Mark::Works | Mark::Waits))
            .collect::<Vec<_>>();
        all.sort_by_key(|m| m.0);
        let at = all
            .iter()
            .position(|m| self.page_at(m.1).as_ref() == Some(&self.page));
        let next = all.get(at.map_or(0, |at| (at + 1) % all.len()))?;
        self.page_at(next.1)
    }

    /// Takes a thread out of the list. Its place on the screen goes to the one
    /// drawn below, else to the one above.
    pub fn take_out(&mut self, chat: &str) {
        self.sides
            .retain(|id, side| id != chat && side.source != chat);
        self.born.retain(|b| b != chat);
        let Some(at) = self.index.position(chat) else {
            return;
        };
        let next = (self.page.chat() == Some(chat)).then(|| {
            if let Some((other, _)) = self.beside()
                && other.parent.as_deref() != Some(chat)
            {
                return Some(Page::Chat(other.chat.clone()));
            }
            let order = self.order();
            let at = order.iter().position(|n| *n == at)?;
            order[at + 1..]
                .iter()
                .chain(order[..at].iter().rev())
                .copied()
                .find(|&n| {
                    self.rows
                        .get(n)
                        .is_none_or(|r| r.parent.as_deref() != Some(chat))
                })
                .and_then(|n| self.page_at(n))
        });
        if self.paired(chat) {
            self.pair = None;
        }
        self.rows.remove(at);
        self.index.remove(chat, at, &self.rows);
        if let Some(next) = next {
            self.go(next.unwrap_or_default());
        }
    }

    /// It is closed, here or elsewhere, and can be brought back.
    pub fn closed(&mut self, chat: &str) {
        self.kept.close_first_returns(chat);
        let row = self.row(chat);
        if let Some(row) = row.filter(|r| r.copy || r.temporary) {
            let owner = crate::shell::popout::DraftOwner::new(row, self.kept.next.get(chat));
            let copy = row.copy;
            if self.draft_for(chat).is_some() {
                self.kept.draft_owners.insert(chat.into(), owner);
            }
            if copy {
                self.kept.recovered.remove(chat);
            }
        } else if row.is_some_and(|r| {
            // A parent is removed immediately. Its closed children arrive
            // later and come back with it on a single undo.
            r.title != Title::None
                && r.parent
                    .as_deref()
                    .is_none_or(|parent| self.row(parent).is_some())
        }) {
            self.remember_close(chat.into());
        }
        self.take_out(chat);
    }

    pub(crate) fn remember_close(&mut self, chat: String) {
        let closed = &mut self.kept.closed;
        closed.retain(|c| c != &chat);
        closed.push(chat);
        let old = closed.len().saturating_sub(CLOSED);
        for id in closed.drain(..old) {
            self.kept.past_terminals.remove(&id);
        }
    }

    /// The thread that was closed last. It is asked for once.
    pub fn last_closed(&mut self) -> Option<String> {
        let chat = std::iter::from_fn(|| self.kept.closed.pop());
        let here = |c: &String| self.index.position(c).is_some();
        chat.into_iter().find(|c| !here(c))
    }

    // Agents and what is chosen of them.

    pub fn agent(&self, agent: &str) -> Option<&AgentRow> {
        self.agents.iter().find(|a| a.agent == agent)
    }

    pub(crate) fn reset_agent(&self) -> Option<&AgentRow> {
        self.agents
            .iter()
            .find(|a| a.plan_reset() == Some(PlanReset::Confirm))
    }

    pub fn next_agent(&self) -> Option<&NextAgent> {
        self.kept.next.get(self.page.chat()?)
    }

    pub fn select_agent(&mut self, agent: String) {
        let Some(row) = self.open() else {
            self.kept.agent = agent;
            return;
        };
        let chat = row.chat.clone();
        if agent == row.agent {
            self.kept.next.remove(&chat);
        } else if self.next_agent().is_some_and(|next| next.agent == agent) {
            // Rebuilding this handover could widen access back to the current agent's.
            return;
        } else {
            let mut settings = row
                .others
                .get(&agent)
                .or_else(|| self.kept.choices.get(&agent))
                .cloned()
                .unwrap_or_default();
            settings.access = Some(row.settings.allows());
            settings.usual = None;
            self.kept
                .next
                .insert(chat.clone(), NextAgent { agent, settings });
        }
        if self.draft_for(&chat).is_some() && !self.kept.first_for.contains_key(&chat) {
            self.record_recipient(&chat);
        }
    }

    /// The agent of the page: the thread's own, or the one chosen for a new one.
    pub fn agent_here(&self) -> Option<&AgentRow> {
        if let Some(next) = self.next_agent() {
            return self.agent(&next.agent);
        }
        if let Some(row) = self.open() {
            return self.agent(&row.agent);
        }
        self.new_agent()
    }

    pub(crate) fn new_agent(&self) -> Option<&AgentRow> {
        let chosen = self.agent(&self.kept.agent).filter(|a| a.installed);
        chosen.or_else(|| self.agents.iter().find(|a| a.installed))
    }

    pub fn settings(&self) -> Settings {
        if let Some(next) = self.next_agent() {
            return next.settings.clone();
        }
        if let Some(row) = self.open() {
            return row.settings.clone();
        }
        let agent = self.agent_here().map(|a| a.agent.as_str()).unwrap_or("");
        self.kept.choices.get(agent).cloned().unwrap_or_default()
    }

    /// What is in force: chosen here, else in the agent's own settings.
    pub fn in_force(&self) -> Settings {
        let own = self.agent_here().map(|a| a.usual.clone());
        let (chosen, own) = (self.settings(), own.unwrap_or_default());
        Settings {
            model: chosen.model.or(own.model),
            effort: chosen.effort.or(own.effort),
            speed: chosen.speed.or(own.speed),
            access: chosen.access.or(own.access),
            ..chosen
        }
    }

    /// Keep a configured or selected model visible before the catalogue arrives.
    /// A pending handoff still has the outgoing agent's transcript on screen.
    pub(crate) fn model_id(&self, told: Option<&str>) -> Option<String> {
        let reported = told.filter(|_| self.next_agent().is_none());
        self.settings()
            .model
            .or_else(|| reported.map(str::to_owned))
            .or_else(|| self.agent_here()?.usual.model.clone())
    }

    pub fn model(&self, told: Option<&str>) -> Option<&Model> {
        Self::known(self.agent_here()?, self.model_id(told).as_deref())
    }

    pub(crate) fn known<'a>(agent: &'a AgentRow, id: Option<&str>) -> Option<&'a Model> {
        let models = &agent.models;
        let id = id.or(agent.usual.model.as_deref())?;
        let same = |m: &&Model| m.id == id;
        let alike =
            |m: &&Model| m.id != "default" && feed::acts::model_label(m) == feed::acts::model(id);
        models
            .iter()
            .find(same)
            .or_else(|| models.iter().find(alike))
    }

    /// Changes what is chosen on the page; the next new thread has it, too.
    pub fn choose(&mut self, change: impl FnOnce(&mut Settings)) -> Option<Request> {
        if self.page.chat().is_some_and(talk::snapshot::is_view) {
            return None;
        }
        let agent = self.agent_here()?.clone();
        let mut settings = self.settings();
        change(&mut settings);
        // Clear unsupported effort. An unsupported speed must not fall
        // back to a configured fast tier that the model cannot use.
        let model = settings.model.as_ref();
        let model = model.and_then(|id| agent.models.iter().find(|m| m.id == *id));
        if let Some(model) = model {
            settings.effort = settings.effort.filter(|e| model.efforts.contains(e));
            if let Some(speed) = settings.speed.as_ref().or(agent.usual.speed.as_ref())
                && speed != "default"
                && !model.speeds.iter().any(|(id, _)| id == speed)
            {
                settings.speed = agent.can.reset_speed.then(|| "default".into());
            }
        }
        if let Some(id) = self.page.chat()
            && let Some(next) = self.kept.next.get_mut(id)
        {
            next.settings = settings;
            return None;
        }
        self.kept.choices.insert(agent.agent, settings.clone());
        let chat = self.page.chat()?.to_owned();
        let row = self.rows.iter_mut().find(|r| r.chat == chat)?;
        row.settings = settings.clone();
        Some(Request::Set { chat, settings })
    }

    /// Until a project is chosen, a new thread goes where the others are.
    fn begin_in(&mut self, project: &str) {
        if self.kept.folder.is_empty()
            && !self.scratch(project)
            && !self.projects.hidden.iter().any(|p| p == project)
        {
            self.kept.folder = project.to_owned();
        }
    }

    // Projects.

    /// What the engine keeps of them.
    pub fn projects_came(&mut self, projects: Projects) {
        let removed = |p: &String| projects.hidden.contains(p) && !self.projects.hidden.contains(p);
        // Taken out elsewhere: nothing new begins there by itself.
        if removed(&self.kept.folder) {
            self.kept.folder.clear();
        }
        if self.kept.list.only.as_ref().is_some_and(removed) {
            self.kept.list.only = None;
        }
        self.waiting_projects = false;
        self.projects = projects;
        self.forget_missing_project();
    }

    fn forget_missing_project(&mut self) {
        // An empty recent list is also the state before history has loaded.
        if self.anew || self.waiting_projects || self.projects.used.is_empty() {
            return;
        }
        let known = |path: &String| {
            self.projects.pinned.contains(path)
                || self.projects.added.contains(path)
                || self.projects.used.iter().any(|(p, _)| p == path)
                || self
                    .rows
                    .iter()
                    .chain(&self.consoles)
                    .any(|r| of(r) == path || r.folder == *path)
        };
        let linked = self
            .kept
            .linked
            .as_ref()
            .is_some_and(|(path, main)| *path == self.kept.folder && known(main));
        if !self.kept.folder.is_empty()
            && !known(&self.kept.folder)
            && !linked
            && self.area(&self.kept.folder).is_none()
        {
            self.kept.folder.clear();
        }
        if self.kept.list.only.as_ref().is_some_and(|p| !known(p)) {
            self.kept.list.only = None;
        }
    }

    /// All that can be chosen for a new thread.
    pub fn projects(&self) -> Vec<Project> {
        let mut all = projects(
            self.rows
                .iter()
                .chain(self.consoles.iter().filter(|r| !r.chat.contains('/'))),
            &self.projects,
            now(),
            Which::default(),
        );
        all.retain(|p| !self.scratch(&p.path));
        all
    }

    /// Puts a project into the list or takes it out; the engine is told of it.
    pub fn turn(&mut self, path: String, turn: Turn) -> Request {
        self.projects.turn(&path, turn);
        if turn == Turn::Hide {
            if self.kept.folder == path {
                self.kept.folder.clear();
            }
            if self.kept.list.only.as_ref() == Some(&path) {
                self.kept.list.only = None;
            }
        }
        Request::Project { path, turn }
    }

    /// The project of a folder: as a thread there says, else as the disk does.
    fn project_of(&self, folder: &str) -> String {
        let known = self.rows.iter().find(|r| r.folder == folder);
        let known = known.map(|r| r.project.clone()).filter(|p| !p.is_empty());
        known.unwrap_or_else(|| match self.engine {
            Engine::Here => client::place::project(folder),
            _ => folder.to_owned(),
        })
    }

    // Messages.

    pub(crate) fn aim(&self) -> Option<Aim> {
        let agent = self.agent_here()?.agent.clone();
        let folder = self.kept.folder.clone();
        (!folder.is_empty()).then(|| (agent, folder, self.settings()))
    }

    pub(crate) fn to_prepare(&self, now: Instant) -> Option<Aim> {
        if self.page != Page::New
            || self.area(&self.kept.folder).is_some()
            || !self
                .kept
                .drafts
                .iter()
                .any(|(of, d)| of.is_empty() && !d.is_empty())
            || !self.agent_here()?.installed
        {
            return None;
        }
        let aim = self.aim()?;
        if self.ahead.as_ref().is_some_and(|(_, prepared, since)| {
            *prepared == aim && now.saturating_duration_since(*since) < RENEW
        }) {
            return None;
        }
        Some(aim)
    }

    pub(crate) fn ahead(&mut self, chat: String, aim: Aim, now: Instant) -> Request {
        self.ahead_error = None;
        self.ahead = Some((chat.clone(), aim.clone(), now));
        let (agent, folder, settings) = aim;
        Request::Ahead {
            chat,
            agent,
            folder,
            settings,
        }
    }

    pub(crate) fn start_failed(&mut self, chat: &str, problem: Problem) {
        if self.ahead.as_ref().is_some_and(|(id, ..)| id == chat) {
            self.ahead_error = Some(problem);
        }
    }

    pub(crate) fn start_problem(&self) -> Option<&Problem> {
        let problem = self.ahead_error.as_ref()?;
        let (_, expected, _) = self.ahead.as_ref()?;
        (self.page == Page::New
            && self.aim().as_ref() == Some(expected)
            && self
                .kept
                .drafts
                .iter()
                .any(|(of, d)| of.is_empty() && !d.is_empty()))
        .then_some(problem)
    }

    pub fn draft(&self) -> Draft {
        if self.page.terminal().is_some() {
            return Draft::default();
        }
        let of = self.page.chat().unwrap_or("");
        self.draft_for(of).cloned().unwrap_or_default()
    }

    pub(crate) fn draft_for(&self, chat: &str) -> Option<&Draft> {
        self.kept.drafts.iter().find(|d| d.0 == chat).map(|d| &d.1)
    }

    fn record_recipient(&mut self, chat: &str) {
        if let Some(row) = self
            .row(chat)
            .filter(|_| !self.provisional(chat) && !snapshot::is_view(chat))
        {
            let owner = crate::shell::popout::DraftOwner::new(row, self.kept.next.get(chat));
            self.kept.draft_owners.insert(chat.into(), owner);
        }
    }

    pub fn keep_draft(&mut self, draft: Draft) {
        if self.page.terminal().is_some() {
            return;
        }
        let of = self.page.chat().unwrap_or("").to_owned();
        if !draft.is_empty() {
            self.record_recipient(&of);
        }
        let drafts = &mut self.kept.drafts;
        drafts.retain(|d| d.0 != of);
        if !draft.is_empty() {
            drafts.push((of, draft));
        }
        let old = drafts.len().saturating_sub(DRAFTS);
        drafts.drain(..old);
        self.kept
            .draft_owners
            .retain(|chat, _| drafts.iter().any(|(id, _)| id == chat));
        self.kept
            .first_for
            .retain(|chat, _| drafts.iter().any(|(id, _)| id == chat));
        self.kept.answer_for.retain(|chat, _| {
            drafts
                .iter()
                .any(|(id, d)| id == chat && !d.text.is_empty())
        });
        self.kept
            .chips
            .retain(|chat, _| drafts.iter().any(|d| &d.0 == chat));
    }

    /// Gives words back to a thread, or to the page of a new one, that is not on
    /// the screen.
    pub fn put_back(&mut self, chat: Option<&String>, draft: Draft) {
        let of = chat.cloned().unwrap_or_default();
        self.record_recipient(&of);
        let drafts = &mut self.kept.drafts;
        let at = drafts.iter().position(|d| d.0 == of);
        let later = at.map(|at| drafts.remove(at).1).unwrap_or_default();
        drafts.push((of, draft.before(later)));
    }

    /// Sends a message from the page: a new thread is made for it when there is
    /// none. None: there is nobody or nowhere to send it to.
    pub fn send(
        &mut self,
        draft: Draft,
        now: bool,
        id: impl Fn() -> String,
        at: Time,
    ) -> Option<Vec<Request>> {
        if self.page.terminal().is_some() || self.page.chat().is_some_and(talk::snapshot::is_view) {
            return None;
        }
        let message = Message {
            id: id(),
            text: draft.text.trim().to_owned(),
            files: draft.files,
            now,
        };
        if let Some(chat) = self.page.chat() {
            let chat = chat.to_owned();
            if let Some(next) = self.next_agent().cloned() {
                return Some(vec![Request::Pass {
                    chat,
                    message,
                    next,
                }]);
            }
            return Some(vec![Request::Send { chat, message, now }]);
        }
        let aim = self.aim()?;
        self.ahead_error = None;
        let ahead = self.ahead.take().filter(|a| a.1 == aim);
        let chat = ahead.map_or_else(&id, |a| a.0);
        let (agent, folder, settings) = aim;
        self.born(Row {
            chat: chat.clone(),
            agent: agent.clone(),
            project: self.project_of(&folder),
            folder: folder.clone(),
            settings: settings.clone(),
            title: Title::of(&message),
            status: Status::Working,
            since: at,
            opened: at,
            updated: at,
            ..Row::default()
        });
        self.kept.agent = agent.clone();
        self.go(Page::Chat(chat.clone()));
        let new = Request::New {
            chat: chat.clone(),
            agent,
            folder,
            settings,
        };
        Some(vec![new, Request::Send { chat, message, now }])
    }
}

/// What the round button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Nothing,
    Send,
    /// Behind the turn that goes on.
    Later,
    /// The words are an answer to what is asked.
    Reply,
    Stop,
}

pub fn press(empty: bool, status: Status, asks: bool) -> Press {
    match (empty, status) {
        (false, _) if asks => Press::Reply,
        (false, Status::Idle) => Press::Send,
        (false, _) => Press::Later,
        (true, Status::Idle) => Press::Nothing,
        (true, _) => Press::Stop,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(chat: &str, opened: Time) -> Row {
        Row {
            chat: chat.into(),
            agent: "claude".into(),
            folder: format!("/w/{chat}"),
            project: format!("/w/{chat}"),
            title: Title::Words(chat.into()),
            opened,
            ..Row::default()
        }
    }

    fn agent(id: &str, models: Vec<Model>) -> AgentRow {
        AgentRow {
            agent: id.into(),
            acp: None,
            name: id.into(),
            installed: true,
            can: Can::default(),
            models,
            usual: Settings::default(),
        }
    }

    fn desk(chats: &[(&str, Time)]) -> Desk {
        let mut desk = Desk::default();
        desk.here();
        desk.rows_came(chats.iter().map(|c| row(c.0, c.1)).collect(), &[]);
        desk.agent_came(agent("claude", vec![]));
        desk
    }

    #[test]
    fn a_disconnected_draft_uses_only_the_project_it_already_knows() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".git")).unwrap();
        let folder = root.path().join("src");
        std::fs::create_dir(&folder).unwrap();
        let folder = folder.to_str().unwrap();
        let mut desk = Desk::default();
        assert_eq!(desk.project_of(folder), folder);
        desk.here();
        assert_eq!(desk.project_of(folder), root.path().to_str().unwrap());
        let mut known = row("shop", 1);
        known.project = "site".into();
        known.folder = folder.into();
        desk.rows_came(vec![known], &[]);
        desk.engine = Engine::Away("offline".into());
        assert_eq!(desk.project_of(folder), "site");
    }

    fn list(desk: &Desk) -> String {
        desk.rows().iter().map(|r| r.chat.as_str()).collect()
    }

    fn chat(id: &str) -> Page {
        Page::Chat(id.into())
    }

    #[test]
    fn a_single_change_agrees_with_a_fresh_list_and_a_snapshot_removes_absent_rows() {
        let mut d = desk(&[("a", 1), ("b", 2), ("c", 3)]);
        for (chat, opened, pinned, want) in [
            ("d", 2, 0, "cbda"),
            ("a", 4, 0, "acbd"),
            ("b", 2, 1, "bacd"),
            ("c", 3, 2, "bcad"),
            ("b", 2, 0, "cabd"),
        ] {
            let mut r = row(chat, opened);
            r.pinned = pinned;
            d.rows_came(vec![r], &[]);
            assert_eq!(list(&d), want);
            let mut full = Desk::default();
            full.rows_came(d.rows.iter().rev().cloned().collect(), &[]);
            assert_eq!(d.rows, full.rows);
        }
        d.here();
        d.rows_came(vec![row("a", 1)], &[]);
        assert_eq!(list(&d), "a");
    }
    #[test]
    fn configured_settings_are_shown_without_overriding_the_agent() {
        let mut desk = desk(&[]);
        let mut codex = agent("codex", vec![]);
        codex.usual = Settings {
            model: Some("small".into()),
            effort: Some("low".into()),
            speed: Some("priority".into()),
            access: Some(Access::Full),
            usual: None,
        };
        let configured = codex.usual.clone();
        desk.agent_came(codex);
        desk.select_agent("codex".into());
        assert_eq!(desk.in_force(), configured);
        assert_eq!(desk.model_id(None).as_deref(), Some("small"));
        assert_eq!(desk.model_id(Some("auto")).as_deref(), Some("auto"));
        assert_eq!(desk.settings(), Settings::default());
        desk.choose(|s| {
            s.access = Some(Access::Plan);
            s.speed = Some("flex".into());
        });
        assert_eq!(desk.in_force().speed.as_deref(), Some("flex"));
        assert_eq!(desk.in_force().access, Some(Access::Plan));
        assert_eq!(desk.settings().model, None);
    }

    #[test]
    fn changing_agent_remembers_each_model_without_raising_access() {
        let mut desk = desk(&[("a", 1)]);
        desk.agent_came(agent("codex", vec![]));
        let mut here = row("a", 1);
        here.settings.access = Some(Access::Plan);
        here.others.insert(
            "codex".into(),
            Settings {
                model: Some("small".into()),
                access: Some(Access::Full),
                effort: Some("high".into()),
                speed: Some("fast".into()),
                ..Default::default()
            },
        );
        desk.rows_came(vec![here], &[]);
        desk.go(chat("a"));
        desk.select_agent("codex".into());
        let next = desk.settings();
        assert_eq!(next.model.as_deref(), Some("small"));
        assert_eq!(desk.model_id(Some("previous")).as_deref(), Some("small"));
        desk.choose(|s| s.model = None);
        assert_eq!(desk.model_id(Some("previous")), None);
        assert_eq!(next.effort.as_deref(), Some("high"));
        assert_eq!(next.speed.as_deref(), Some("fast"));
        assert_eq!(next.access, Some(Access::Plan));
        assert!(desk.choose(|s| s.model = Some("large".into())).is_none());
        assert_eq!(desk.settings().model.as_deref(), Some("large"));
        desk.select_agent("claude".into());
        assert_eq!(desk.settings().model, None);
        assert!(
            matches!(desk.choose(|s|s.model=Some("large".into())),Some(Request::Set{chat,..}) if chat=="a")
        );
    }

    #[test]
    fn a_row_keeps_its_place_whatever_happens_to_it() {
        let mut desk = desk(&[("a", 1), ("c", 3), ("b", 2)]);
        assert_eq!(list(&desk), "cba");
        let busy = Row {
            status: Status::Working,
            updated: 99,
            ..row("a", 1)
        };
        desk.rows_came(vec![busy], &[]);
        assert_eq!(
            (list(&desk).as_str(), mark(&desk.rows()[2])),
            ("cba", Some(Mark::Works))
        );
        let mut terminal = row("a", 1);
        terminal.terminal = Some("shop-1".into());
        terminal.live = Some(talk::Live {
            app: "cli".into(),
            busy: false,
        });
        desk.rows_came(vec![terminal], &[]);
        assert_eq!(list(&desk), "cba");
        desk.go(Page::Chat("b".into()));
        desk.go(Page::New);
        assert_eq!(desk.leave_new(), Some(Page::Chat("b".into())));
        desk.rows_came(vec![row("d", 4)], &["c".into()]);
        assert_eq!(list(&desk), "dba");
    }

    #[test]
    fn after_a_lost_connection_only_what_the_engine_names_is_left() {
        let mut desk = desk(&[("a", 1), ("b", 2)]);
        desk.kept.folder = "/w/a".into();
        desk.send(
            Draft {
                text: "hi".into(),
                files: vec![],
            },
            false,
            || "n".into(),
            5,
        )
        .unwrap();
        desk.here();
        desk.rows_came(vec![row("b", 2)], &[]);
        // One that the engine is only about to hear of stays.
        assert_eq!((list(&desk).as_str(), &desk.page), ("nb", &chat("n")));
        desk.rows_came(vec![row("n", 5)], &[]);
        desk.here();
        desk.rows_came(vec![row("b", 2)], &[]);
        assert_eq!((list(&desk).as_str(), &desk.page), ("b", &chat("b")));
    }

    #[test]
    fn the_thread_that_was_open_is_open_again_if_it_is_still_there() {
        let kept = |open: &str| Kept {
            open: Some(open.into()),
            ..Kept::default()
        };
        for (open, page) in [("a", "a"), ("gone", "b")] {
            let mut desk = Desk::new(kept(open));
            assert_eq!(desk.page, chat(open));
            desk.here();
            desk.rows_came(vec![row("a", 1), row("b", 2)], &[]);
            assert_eq!(desk.page, chat(page));
        }
    }

    #[test]
    fn a_closed_thread_gives_its_place_to_a_neighbour() {
        let mut desk = desk(&[("a", 1), ("b", 2), ("c", 3)]);
        desk.go(chat("b"));
        desk.take_out("c");
        assert_eq!(desk.page, chat("b"));
        desk.take_out("b");
        assert_eq!(desk.page, chat("a"));
        desk.take_out("a");
        assert_eq!(desk.page, Page::New);
        // With nobody below it is the one above.
        desk.rows_came(vec![row("a", 1), row("b", 2)], &[]);
        desk.go(chat("a"));
        desk.take_out("a");
        assert_eq!(desk.page, chat("b"));
    }

    #[test]
    fn the_pinned_stand_above_in_the_order_they_were_pinned() {
        let mut desk = desk(&[("a", 1), ("b", 2), ("c", 3), ("d", 4)]);
        let pin = |chat, opened, pinned| Row {
            pinned,
            ..row(chat, opened)
        };
        desk.rows_came(vec![pin("c", 3, 50), pin("a", 1, 40)], &[]);
        assert_eq!(list(&desk), "acdb");
        // The keys follow what is drawn, and a new one comes below the pinned.
        desk.go(chat("c"));
        assert_eq!(desk.step(1), Some(chat("d")));
        desk.rows_came(vec![row("e", 9)], &[]);
        assert_eq!(list(&desk), "acedb");
        desk.rows_came(vec![pin("a", 1, 0)], &["b".into(), "d".into(), "e".into()]);
        assert_eq!(list(&desk), "ca");
    }

    #[test]
    fn the_keys_go_through_what_is_drawn() {
        let mut desk = desk(&[("a", 1), ("b", 2), ("c", 3)]);
        let on = |chat, opened, project: &str| Row {
            project: project.into(),
            ..row(chat, opened)
        };
        desk.rows_came(
            vec![on("a", 1, "/w/x"), on("b", 2, "/w/y"), on("c", 3, "/w/x")],
            &[],
        );
        desk.kept.list.shape.list = crate::shape::List::Projects;
        desk.go(chat("c"));
        assert_eq!(desk.step(1), Some(chat("a")));
        assert_eq!(desk.step(-1), Some(chat("b")));
        assert_eq!(desk.at(2), Some(chat("b")));
        // Its neighbour is the one drawn below it, not the next by age.
        desk.take_out("c");
        assert_eq!(desk.page, chat("a"));
        desk.kept.list.folds.insert("/w/x".into(), false);
        assert_eq!((desk.step(1), desk.at(1)), (Some(chat("b")), None));
        // With the list hidden there is nothing to leave out.
        desk.kept.list_hidden = true;
        assert_eq!(desk.at(1), Some(chat("a")));
    }

    #[test]
    fn a_thread_just_opened_stays_where_it_was_pressed() {
        let mut desk = desk(&[("a", 1), ("b", 2)]);
        desk.kept.list.shape.group = crate::shape::Group::Status;
        let done = Row {
            ended: Ended::Done,
            unread: true,
            ..row("a", 1)
        };
        desk.rows_came(vec![done], &[]);
        let order = |desk: &Desk| (desk.at(0), desk.at(1));
        assert_eq!(order(&desk), (Some(chat("a")), Some(chat("b"))));
        desk.go(chat("a"));
        desk.rows_came(
            vec![Row {
                ended: Ended::Done,
                ..row("a", 1)
            }],
            &[],
        );
        assert_eq!(order(&desk), (Some(chat("a")), Some(chat("b"))));
        desk.go(chat("b"));
        assert_eq!(order(&desk), (Some(chat("b")), Some(chat("a"))));
    }

    #[test]
    fn a_chosen_project_waits_for_both_lists_and_stays_while_a_thread_or_terminal_is_open() {
        let project = "/w/shop";
        let used = Projects {
            used: vec![("/w/site".into(), now())],
            ..Default::default()
        };
        let mut desk = desk(&[]);
        desk.kept.folder = project.into();
        desk.kept.list.only = Some(project.into());
        desk.here();
        desk.projects_came(used.clone());
        assert_eq!(desk.kept.folder, project);
        let mut shop = row("a", 9);
        shop.project = project.into();
        desk.rows_came(vec![shop], &[]);
        assert_eq!(desk.kept.folder, project);
        desk.consoles
            .push(crate::Console::new("one".into(), project.into(), 9).0);
        desk.rows_came(vec![], &["a".into()]);
        assert_eq!(desk.kept.folder, project);
        desk.consoles.clear();
        desk.here();
        desk.rows_came(vec![], &[]);
        assert_eq!(desk.kept.folder, project);
        desk.projects_came(Projects::default());
        assert_eq!(desk.kept.folder, project);
        desk.projects_came(used.clone());
        assert!(desk.kept.folder.is_empty());
        assert!(desk.kept.list.only.is_none());
        desk.kept.folder = "/w/fix".into();
        desk.kept.linked = Some(("/w/fix".into(), "/w/site".into()));
        desk.projects_came(used);
        assert_eq!(desk.kept.folder, "/w/fix");
    }

    #[test]
    fn removing_an_added_and_pinned_project_keeps_its_thread_and_readding_or_pinning_restores_it() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("index.md");
        std::fs::write(&file, "draft").unwrap();
        let project = client::place::wire(folder.path());
        let thread = Row {
            session: Some("basket".into()),
            project: project.clone(),
            folder: project.clone(),
            ..row("a", 9)
        };
        let mut desk = desk(&[]);
        desk.rows_came(vec![thread.clone()], &[]);
        for how in [Turn::Pin, Turn::Add] {
            desk.turn(project.clone(), Turn::Add);
            desk.turn(project.clone(), Turn::Pin);
            desk.kept.folder = project.clone();
            desk.kept.list.only = Some(project.clone());
            desk.turn(project.clone(), Turn::Hide);
            assert!(desk.projects.pinned.is_empty() && desk.projects.added.is_empty());
            assert!(desk.kept.folder.is_empty() && desk.kept.list.only.is_none());
            assert_eq!(desk.row("a"), Some(&thread));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "draft");
            desk.turn(project.clone(), how);
            assert!(desk.projects.hidden.is_empty());
            assert_eq!(desk.projects()[0].path, project);
        }
    }

    #[test]
    fn a_project_taken_out_is_not_where_the_next_thread_begins() {
        let mut desk = desk(&[("a", 1)]);
        desk.go(chat("a"));
        assert_eq!(desk.kept.folder, "/w/a");
        let asked = desk.turn("/w/a".into(), Turn::Hide);
        assert!(matches!(asked, Request::Project { path, turn: Turn::Hide } if path == "/w/a"));
        assert_eq!(
            (desk.kept.folder.as_str(), desk.projects.hidden.len()),
            ("", 1)
        );
        // By an agent, too.
        desk.kept.folder = "/w/b".into();
        let mut told = desk.projects.clone();
        told.turn("/w/b", Turn::Hide);
        desk.projects_came(told.clone());
        assert_eq!(desk.kept.folder, "");
        desk.kept.folder = "/w/b".into();
        desk.projects_came(told);
        assert_eq!(desk.kept.folder, "/w/b");
    }

    #[test]
    fn closed_threads_come_back_the_last_one_first() {
        let mut desk = desk(&[("a", 1), ("b", 2), ("c", 3)]);
        let blank = Row {
            title: Title::None,
            ..row("d", 4)
        };
        desk.rows_came(vec![blank], &[]);
        for chat in ["a", "d", "b"] {
            desk.closed(chat);
        }
        desk.rows_came(vec![], &["c".into()]);
        let kept = serde_json::to_string(&desk.kept).unwrap();
        let mut desk = Desk::new(serde_json::from_str(&kept).unwrap());
        // One that somebody else has opened is here already.
        desk.rows_came(vec![row("b", 2)], &[]);
        let back: Vec<_> = std::iter::from_fn(|| desk.last_closed()).collect();
        assert_eq!(back, ["c", "a"]);
    }

    #[test]
    fn keys_go_around_the_list_and_to_what_needs_the_person() {
        let mut desk = desk(&[("a", 1), ("b", 2), ("c", 3), ("d", 4)]);
        assert_eq!(
            (desk.step(1), desk.step(-1)),
            (Some(chat("d")), Some(chat("a")))
        );
        desk.go(chat("a"));
        assert_eq!(
            (desk.step(1), desk.step(-1)),
            (Some(chat("d")), Some(chat("b")))
        );
        assert_eq!(desk.needs(), None);
        let with = |chat, opened, status, ended| Row {
            status,
            ended,
            unread: status == Status::Idle,
            ..row(chat, opened)
        };
        desk.rows_came(
            vec![
                with("a", 1, Status::Working, Ended::No),
                with("b", 2, Status::Blocked, Ended::No),
                with("c", 3, Status::Idle, Ended::Done),
                with("d", 4, Status::Idle, Ended::Broken),
            ],
            &[],
        );
        let mut order = String::new();
        for _ in 0..4 {
            let page = desk.needs().unwrap();
            order.push_str(page.chat().unwrap());
            desk.go(page);
        }
        assert_eq!(order, "bdcb");
        assert_eq!(Desk::default().step(1), None);
    }

    #[test]
    fn a_mark_is_the_most_urgent_of_all_that_fit() {
        let of = |status, ended, unread, back: bool| {
            mark(&Row {
                status,
                ended,
                unread,
                going: back.then(|| "tests".into()),
                ..row("a", 1)
            })
        };
        let idle = Status::Idle;
        assert_eq!(
            of(Status::Blocked, Ended::No, false, true),
            Some(Mark::Asks)
        );
        assert_eq!(of(idle, Ended::Broken, true, true), Some(Mark::Failed));
        assert_eq!(of(idle, Ended::Done, true, true), Some(Mark::Done));
        assert_eq!(of(idle, Ended::Done, false, true), Some(Mark::Waits));
        assert_eq!(of(idle, Ended::Stopped, true, false), Some(Mark::Done));
        assert_eq!(of(idle, Ended::Broken, false, false), None);
    }

    #[test]
    fn work_elsewhere_hides_old_ticks_but_leaves_the_local_row_closable() {
        let mut row = Row {
            session: Some("one".into()),
            live: Some(talk::Live {
                app: "orca".into(),
                busy: true,
            }),
            unread: true,
            ended: Ended::Broken,
            going: Some("build".into()),
            ..row("a", 1)
        };
        assert_eq!(mark(&row), Some(Mark::Works));
        assert!(closable(&row));
        assert!(!can_mark(&row));
        row.status = Status::Blocked;
        assert_eq!(mark(&row), Some(Mark::Asks));
        row.status = Status::Idle;
        row.live.as_mut().unwrap().busy = false;
        assert_eq!(mark(&row), Some(Mark::Failed));
        row.unread = false;
        assert_eq!(mark(&row), Some(Mark::Waits));
        assert!(can_mark(&row));
    }

    #[test]
    fn a_new_thread_begins_with_what_was_chosen_last() {
        let big = Model {
            id: "big".into(),
            name: "Big".into(),
            efforts: vec!["low".into(), "high".into()],
            speeds: vec![("fast".into(), "Fast".into())],
            ..Model::default()
        };
        let small = Model {
            id: "small".into(),
            name: "Small".into(),
            efforts: vec!["low".into()],
            ..Model::default()
        };
        let mut desk = desk(&[("a", 1)]);
        desk.agent_came(agent("claude", vec![big, small]));
        desk.go(chat("a"));
        let set = desk.choose(|s| {
            (s.model, s.effort, s.speed) =
                (Some("big".into()), Some("high".into()), Some("fast".into()))
        });
        assert!(matches!(set, Some(Request::Set { chat, .. }) if chat == "a"));
        // What the other model has no word for is not carried over.
        desk.choose(|s| s.model = Some("small".into()));
        assert_eq!(
            (desk.settings().effort, desk.settings().speed),
            (None, None)
        );
        desk.go(Page::New);
        assert_eq!(desk.settings().model.as_deref(), Some("small"));
        assert_eq!(desk.model(None).unwrap().name, "Small");
        assert_eq!(desk.choose(|s| s.access = Some(Access::Full)), None);
        let sent = desk
            .send(
                Draft {
                    text: " hi \n".into(),
                    files: vec![],
                },
                false,
                || "n".into(),
                5,
            )
            .unwrap();
        assert!(
            matches!(&sent[0], Request::New { folder, settings, .. } if folder == "/w/a" && settings.access == Some(Access::Full))
        );
        assert!(matches!(&sent[1], Request::Send { message, .. } if message.text == "hi"));
        assert_eq!(
            (desk.page.clone(), desk.rows()[0].title.words()),
            (chat("n"), Some("hi"))
        );
    }

    #[test]
    fn the_first_catalogue_replaces_the_two_early_choices() {
        let mut desk = Desk::new(Kept::default());
        desk.kept.folder = "/w/shop".into();
        assert_eq!(
            desk.agents
                .iter()
                .map(|a| a.agent.as_str())
                .collect::<Vec<_>>(),
            ["claude", "codex"]
        );
        desk.select_agent("codex".into());
        let requests = desk
            .send(
                Draft {
                    text: "hello".into(),
                    files: vec![],
                },
                false,
                || "first".into(),
                1,
            )
            .unwrap();
        assert!(matches!(&requests[0],Request::New{agent,..} if agent=="codex"));
        desk.go(Page::New);
        for id in ["codex", "claude"] {
            desk.agent_came(AgentRow {
                installed: false,
                ..agent(id, vec![])
            });
        }
        assert_eq!(desk.agents.len(), 2);
        assert!(desk.agent_here().is_none());
    }

    #[test]
    fn a_message_needs_a_folder_and_an_agent() {
        let draft = || Draft {
            text: "hi".into(),
            files: vec![],
        };
        let id = || "n".to_owned();
        assert!(desk(&[]).send(draft(), false, id, 1).is_none());
        let mut nobody = Desk::default();
        nobody.kept.folder = "/w/shop".into();
        assert!(nobody.send(draft(), false, id, 1).is_none());
        nobody.agent_came(AgentRow {
            installed: false,
            ..agent("claude", vec![])
        });
        assert!(nobody.agent_here().is_none());
        nobody.agent_came(agent("codex", vec![]));
        nobody.kept.agent = "claude".into();
        assert_eq!(nobody.agent_here().unwrap().agent, "codex");
    }

    #[test]
    fn a_draft_waits_in_its_own_thread() {
        let mut desk = desk(&[("a", 1), ("b", 2)]);
        let draft = |text: &str| Draft {
            text: text.into(),
            files: vec!["/w/x".into()],
        };
        desk.keep_draft(draft("new"));
        desk.go(chat("a"));
        assert!(desk.draft().is_empty());
        desk.keep_draft(draft("old"));
        desk.go(Page::New);
        assert_eq!(desk.draft(), draft("new"));
        let kept = serde_json::to_string(&desk.kept).unwrap();
        let mut desk = Desk::new(serde_json::from_str(&kept).unwrap());
        assert_eq!(desk.draft(), draft("new"));
        desk.go(chat("a"));
        assert_eq!(desk.draft(), draft("old"));
        desk.keep_draft(Draft::default());
        assert_eq!(desk.kept.drafts.len(), 1);
        for n in 0..40 {
            desk.go(chat(&n.to_string()));
            desk.keep_draft(draft("x"));
        }
        assert_eq!(
            (desk.kept.drafts.len(), desk.kept.drafts[0].0.as_str()),
            (DRAFTS, "10")
        );
        let mut twice = Draft::default();
        twice.attach(["a".to_owned(), "a".to_owned()]);
        twice.attach(["a".to_owned()]);
        assert_eq!(twice.files, ["a"]);
    }

    #[test]
    fn the_button_says_what_enter_does() {
        use Status::*;
        assert_eq!(
            [true, false].map(|e| press(e, Idle, false)),
            [Press::Nothing, Press::Send]
        );
        assert_eq!(
            [true, false].map(|e| press(e, Working, false)),
            [Press::Stop, Press::Later]
        );
        assert_eq!(
            [true, false].map(|e| press(e, Blocked, true)),
            [Press::Stop, Press::Reply]
        );
    }
}
