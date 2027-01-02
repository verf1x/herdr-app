//! What stands beside the conversation: which folder it shows and what the
//! engine told of it.

mod find;
mod guide;
mod review;

use crate::desk::{Engine, Page};
use crate::diffs::{Key, Section, Shown, View, chosen, is_folded, sections};
use crate::model::{Happened, Model};
use crate::notes::Note;
use crate::words::trouble;
use gpui::Context;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};
use talk::wire::Request;
use talk::{Changed, Changes, Diff, Scope, Trouble, Wanted};

/// Keep a single timer per moving list. Clicks and selection stay available
/// while the pointer passes over rows on the way to its destination.
#[derive(Default)]
pub(crate) struct Wheel(Option<Instant>);

impl Wheel {
    pub fn still(&self) -> bool {
        self.0.is_none()
    }

    pub fn turn<V: 'static>(view: &mut V, cx: &mut Context<V>, wheel: fn(&mut V) -> &mut Self) {
        const PAUSE: Duration = Duration::from_millis(120);
        let until = cx.background_executor().now() + PAUSE;
        if wheel(view).0.replace(until).is_some() {
            return;
        }
        cx.notify();
        cx.spawn(async move |view, cx| {
            let mut wait = PAUSE;
            loop {
                cx.background_executor().timer(wait).await;
                let next = view.update(cx, |v, cx| {
                    let end = &mut wheel(v).0;
                    let now = cx.background_executor().now();
                    if let Some(at) = *end
                        && at > now
                    {
                        return Some(at - now);
                    }
                    *end = None;
                    cx.notify();
                    None
                });
                let Ok(Some(left)) = next else { break };
                wait = left;
            }
        })
        .detach();
    }
}

/// Checkouts that are remembered with their diffs and folds.
const READY: usize = 6;
/// The same number of folder summaries as directory trees.
const FOLDERS: usize = 24;
/// So long a thread stands on the screen before its folder is read ahead.
const AHEAD: Duration = Duration::from_millis(300);
/// The narrowest the panel gets, and what it leaves to the conversation.
pub const LEAST: f32 = 300.;
pub const TALK: f32 = 340.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    Files,
    Changes,
    Guest,
}

fn guest(tab: &Option<Tab>) -> bool {
    *tab == Some(Tab::Guest)
}

/// What the person chose for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Panel {
    #[serde(skip_serializing_if = "guest")]
    pub tab: Option<Tab>,
    pub widths: BTreeMap<String, f32>,
    /// Its width with a list of names in it, and with code.
    pub names: f32,
    pub code: f32,
    // At 560 a deliberate drag would otherwise look like the initial size.
    pub(crate) code_dragged: bool,
    /// Changed files as a tree, all diffs in a row.
    pub tree: bool,
    pub row: bool,
    /// How high the list of files stands over a diff. 0: as it is best.
    pub split: f32,
    /// Markdown stands as its text.
    pub source: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    viewed: Vec<(String, Key, String)>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            tab: None,
            names: 300.,
            code: 560.,
            code_dragged: false,
            widths: BTreeMap::new(),
            tree: false,
            row: false,
            split: 0.,
            source: false,
            viewed: Vec::new(),
        }
    }
}

impl Panel {
    /// `room`: of the conversation and the panel together.
    pub fn width(&self, code: bool, room: f32) -> f32 {
        let (width, chosen) = if code {
            (
                self.code,
                self.code_dragged || self.code != Self::default().code,
            )
        } else {
            (self.names, self.names != Self::default().names)
        };
        Self::fit(width, room, chosen)
    }

    pub(crate) fn guest_width(&self, id: &str, initial: f32, room: f32) -> f32 {
        let saved = self.widths.get(id).copied();
        Self::fit(saved.unwrap_or(initial), room, saved.is_some())
    }

    fn fit(width: f32, room: f32, chosen: bool) -> f32 {
        let most = if chosen { room - TALK } else { room * 0.55 };
        width.min(most).max(LEAST).round()
    }
}

/// A checkout that was looked at.
#[derive(Default)]
pub struct Checkout {
    pub root: String,
    pub changes: Option<Changes>,
    pub error: Option<Trouble>,
    pub view: View,
    pub(crate) find: Option<find::Find>,
    pub(crate) guide: Option<guide::Guide>,
    pub(crate) review: review::Review,
    /// The files of the chosen commit.
    commit: Option<Vec<Changed>>,
    pub sections: Rc<Vec<Section>>,
    pub diffs: HashMap<Key, Rc<Shown>>,
    pub folds: HashMap<Key, bool>,
    pub closed: HashSet<(Scope, String)>,
    pub active: Option<Key>,
    /// Stays on the screen until the diff of the active one is here.
    pub before: Option<Key>,
    /// The versions that were asked for last.
    asked: HashMap<Key, String>,
    /// It is being read, and something has changed since.
    reads: bool,
    late: bool,
    /// Moves on with all that is drawn of it.
    pub stamp: u64,
}

impl Checkout {
    fn new(root: &str) -> Self {
        Self {
            root: root.to_owned(),
            late: true,
            ..Self::default()
        }
    }

    /// Asks for what is not known, or not any more.
    fn read(&mut self) -> Option<Request> {
        if self.reads || !self.late {
            return None;
        }
        (self.reads, self.late) = (true, false);
        Some(Request::Changes {
            folder: self.root.clone(),
        })
    }

    fn came(&mut self, changes: Result<Changes, Trouble>, tree: bool) {
        self.reads = false;
        match changes {
            Ok(changes) => (self.changes, self.error) = (Some(changes), None),
            // What was there stays readable, unless there is nothing any more.
            Err(why @ (Trouble::Gone | Trouble::NoRepository)) => {
                (self.changes, self.error) = (None, Some(why));
            }
            Err(why) => self.error = Some(why),
        }
        self.sort(tree);
    }

    /// Lays the files out anew.
    fn sort(&mut self, tree: bool) {
        let none = Changes::default();
        let changes = self.changes.as_ref().unwrap_or(&none);
        let all = sections(changes, &self.view, self.commit.as_deref(), tree);
        if self
            .guide
            .as_ref()
            .is_some_and(|g| !g.matches(self) || *self.sections != all)
        {
            self.guide = None;
        }
        if self.find.is_some() && self.sections.as_ref() != &all {
            self.restart_search();
        }
        let known: HashSet<Key> = all
            .iter()
            .flat_map(|s| (0..s.files.len()).map(|f| s.key(f)))
            .collect();
        self.diffs.retain(|key, _| known.contains(key));
        self.asked.retain(|key, _| known.contains(key));
        self.before.take_if(|key| !known.contains(key));
        self.sections = Rc::new(all);
        self.stamp += 1;
    }

    /// The diffs that are open and new or changed. `row`: all are open.
    fn want(&mut self, row: bool) -> Vec<Request> {
        let one = chosen(&self.sections, self.active.as_ref());
        let mut nth = 0;
        let mut out = vec![];
        for (s, section) in self.sections.iter().enumerate() {
            let mut files = vec![];
            for (f, file) in section.files.iter().enumerate() {
                let key = section.key(f);
                let open = match row {
                    true => !is_folded(&self.folds, &key, file, nth),
                    false => one == Some((s, f)),
                };
                nth += 1;
                let here = self
                    .diffs
                    .get(&key)
                    .is_some_and(|d| d.version == file.version);
                let asked = self.asked.get(&key) == Some(&file.version);
                if open && !here && !asked {
                    self.asked.insert(key, file.version.clone());
                    files.push(Wanted {
                        path: file.path.clone(),
                        new: file.how == talk::How::New,
                        version: file.version.clone(),
                    });
                }
            }
            if !files.is_empty() {
                out.push(Request::Diffs {
                    folder: self.root.clone(),
                    scope: section.scope.clone(),
                    files,
                });
            }
        }
        out
    }

    fn diffs_came(&mut self, scope: &Scope, diffs: Vec<(String, String, Diff)>) {
        for (path, version, diff) in diffs {
            let key = (scope.clone(), path);
            // A delayed reply must never replace a newer visible diff.
            if self.file(&key).is_none_or(|file| file.version != version) {
                continue;
            }
            self.scanned(&key, &version, &diff);
            if let Some(guide) = &mut self.guide {
                guide.collect(&key, &diff);
            }
            // A closed file may have been requested only for the search.
            if self.asked.get(&key) == Some(&version) || self.active.as_ref() == Some(&key) {
                let shown = Shown::new(&key.1, version, diff);
                self.diffs.insert(key, Rc::new(shown));
            }
        }
        if self
            .active
            .as_ref()
            .is_some_and(|a| self.diffs.contains_key(a))
        {
            self.before = None;
        }
        self.stamp += 1;
    }

    /// More diffs are on their way.
    pub fn comes(&self) -> bool {
        let here = |(key, version): (&Key, &String)| {
            self.diffs.get(key).is_some_and(|d| d.version == *version)
        };
        !self.asked.iter().all(here)
    }

    /// The one that is drawn now.
    pub fn shown(&self) -> Option<Key> {
        if let Some(before) = &self.before {
            return Some(before.clone());
        }
        let (s, f) = chosen(&self.sections, self.active.as_ref())?;
        Some(self.sections[s].key(f))
    }

    pub fn file(&self, key: &Key) -> Option<&Changed> {
        let section = self.sections.iter().find(|s| s.scope == key.0)?;
        section.files.iter().find(|f| f.path == key.1)
    }

    /// Why there is nothing to see.
    pub fn error(&self) -> Option<String> {
        self.error.as_ref().map(trouble)
    }

    /// The files are known, whatever there is of them.
    pub fn is_read(&self) -> bool {
        match &self.view {
            View::Commit(..) => self.commit.is_some(),
            View::Turn { .. } => self.turn_read(),
            _ => self.changes.is_some(),
        }
    }
}

/// All that were looked at, the last one at the end.
#[derive(Default)]
pub struct Checkouts {
    tag: u64,
    all: Vec<Checkout>,
    /// Older visits keep the repository listing without rendered sections,
    /// diffs or selections. A missing reply still occupies one visit.
    earlier: Vec<(String, Option<Changes>)>,
    /// The folder the engine follows for this window.
    follows: Option<String>,
    /// Another checkout that is shown in place of this one.
    trees: BTreeMap<String, String>,
    /// Validated linked checkouts of just the active multi-repository thread.
    members: Option<Members>,
    /// A file whose change is to be shown once the files are known.
    aim: Option<String>,
}

struct Members {
    home: String,
    roots: Vec<String>,
    _reader: gpui::Task<()>,
}

impl Model {
    /// The checkout the thread on the screen, or the next one, works in.
    pub fn home(&self) -> Option<String> {
        if self.remote_machine().is_some() {
            return None;
        }
        if let Some(row) = self.desk.open().or_else(|| self.desk.console()) {
            if self.desk.workspace(&row.folder) {
                return Some(row.folder.clone());
            }
            return Some(match row.checkout.is_empty() {
                true if self.desk.engine == Engine::Here => client::place::checkout(&row.folder),
                true => row.folder.clone(),
                false => row.checkout.clone(),
            });
        }
        let folder = &self.desk.kept.folder;
        (self.desk.page == Page::New && !folder.is_empty()).then(|| folder.clone())
    }

    /// The checkout that is shown beside it.
    pub fn root(&self) -> Option<String> {
        let home = self.home()?;
        if self.desk.workspace(&home) {
            let members = self.members()?;
            let selected = self
                .checkouts
                .trees
                .get(&home)
                .filter(|path| members.contains(path));
            return selected.or_else(|| members.first()).cloned();
        }
        Some(self.checkouts.trees.get(&home).cloned().unwrap_or(home))
    }

    pub(crate) fn members(&self) -> Option<&[String]> {
        let members = self.checkouts.members.as_ref()?;
        (!members.roots.is_empty() && members.home == self.home()?).then_some(&members.roots)
    }

    /// Load only the private index of this workspace. Switching a checkout
    /// rechecks both directions of the Git link before following its files.
    fn read_members(&mut self, cx: &mut Context<Self>) {
        let showing = self.desk.engine == Engine::Here
            && self.front
            && matches!(self.desk.kept.panel.tab, Some(Tab::Changes | Tab::Files));
        let folder = self
            .desk
            .shown_row()
            .map_or_else(|| self.desk.kept.folder.as_str(), |r| r.folder.as_str());
        if !showing || !self.desk.workspace(folder) || self.remote_machine().is_some() {
            self.checkouts.members = None;
            return;
        }
        if self
            .checkouts
            .members
            .as_ref()
            .is_some_and(|group| group.home == folder)
        {
            return;
        }
        let Some(profile) = self.desk.profile.as_deref().map(std::path::PathBuf::from) else {
            return;
        };
        let home = folder.to_owned();
        let path = home.clone();
        let reader = cx.spawn(async move |model, cx| {
            let expected = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move { client::place::worktree::group::members(&profile, &path) })
                .await;
            let _ = model.update(cx, |m, cx| {
                let Some(group) = m.checkouts.members.as_mut().filter(|g| g.home == expected)
                else {
                    return;
                };
                match result {
                    Ok(roots) => group.roots = roots,
                    Err(_) => m.failure(feed::lang::book::GROUP_MISSING.get().into(), cx),
                }
                m.look_beside(cx);
                cx.notify();
            });
        });
        self.checkouts.members = Some(Members {
            home,
            roots: Vec::new(),
            _reader: reader,
        });
    }

    pub(crate) fn choose_member(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.members().is_some_and(|roots| roots.contains(&path)) {
            return;
        }
        let Some(group) = self.checkouts.members.take() else {
            return;
        };
        self.checkouts.trees.insert(group.home, path);
        self.look_beside(cx);
        cx.notify();
    }

    pub fn checkout(&self) -> Option<&Checkout> {
        let root = self.root()?;
        self.checkouts.all.iter().find(|c| c.root == root)
    }

    fn checkout_mut(&mut self) -> Option<&mut Checkout> {
        let root = self.root()?;
        self.checkouts.all.iter_mut().find(|c| c.root == root)
    }

    /// Opens the panel on this, or closes it when it is there already.
    pub fn turn_panel(&mut self, tab: Tab, cx: &mut Context<Self>) {
        let panel = &mut self.desk.kept.panel;
        panel.tab = (panel.tab != Some(tab)).then_some(tab);
        self.look_beside(cx);
        self.save(cx);
        cx.notify();
    }

    pub fn show_panel(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.desk.kept.panel.tab != Some(tab) {
            self.turn_panel(tab, cx);
        }
    }

    /// Follows the folder that is shown now, and reads what is not known of it.
    pub fn look_beside(&mut self, cx: &mut Context<Self>) {
        self.read_members(cx);
        self.follow_review();
        let visible = (self.desk.engine == Engine::Here
            && self.front
            && self.desk.kept.panel.tab == Some(Tab::Changes))
        .then(|| self.root())
        .flatten();
        for checkout in &mut self.checkouts.all {
            if Some(&checkout.root) != visible.as_ref() {
                checkout.find = None;
                checkout.guide = None;
            }
        }
        if self.desk.engine != Engine::Here {
            // It knows nothing of what the one before was asked.
            self.checkouts.follows = None;
            for checkout in &mut self.checkouts.all {
                (checkout.reads, checkout.late) = (false, true);
                checkout.asked.clear();
            }
            return;
        }
        let root = match self.desk.kept.panel.tab {
            Some(Tab::Changes | Tab::Files) if self.front => self.root(),
            _ => None,
        };
        if self.checkouts.follows != root {
            self.checkouts.follows = root.clone();
            self.ask(Request::Follow {
                folder: root.clone(),
            });
            // What happened while nobody followed it is not known.
            if let Some(old) = self.checkout_mut() {
                old.late = true;
            }
        }
        let Some(root) = root else { return };
        self.read_checkout(root);
        self.want_diffs();
        cx.notify();
    }

    /// The panel beside a thread that stands on the screen opens at once: what
    /// it shows first is read before it is asked for.
    pub(crate) fn read_ahead(&mut self, cx: &mut Context<Self>) {
        if !self.front || self.in_snapshot() || self.desk.kept.panel.tab.is_some() {
            self.ahead = None;
            return;
        }
        self.ahead = Some(cx.spawn(async move |model, cx| {
            cx.background_executor().timer(AHEAD).await;
            let _ = model.update(cx, |model, cx| {
                let closed = model.desk.kept.panel.tab.is_none();
                let is_here = model.desk.engine == Engine::Here && closed && model.front;
                if let Some(root) = model.root().filter(|_| is_here) {
                    model.read_checkout(root.clone());
                    cx.emit(Happened::Ahead(root));
                }
            });
        }));
    }

    fn read_checkout(&mut self, root: String) {
        let Checkouts { all, earlier, .. } = &mut self.checkouts;
        let checkout = match all.iter().position(|c| c.root == root) {
            Some(at) => all.remove(at),
            None => {
                let mut checkout = Checkout::new(&root);
                if let Some(at) = earlier.iter().position(|(key, _)| *key == root)
                    && let Some(changes) = earlier.remove(at).1
                {
                    checkout.came(Ok(changes), self.desk.kept.panel.tree);
                }
                checkout
            }
        };
        all.push(checkout);
        if all.len() > READY {
            let old = all.remove(0);
            earlier.push((old.root, old.changes));
            if earlier.len() > FOLDERS - READY {
                earlier.remove(0);
            }
        }
        let read = all.last_mut().and_then(Checkout::read);
        read.into_iter().for_each(|r| self.ask(r));
    }

    fn want_diffs(&mut self) {
        let panel = &self.desk.kept.panel;
        let (row, on) = (
            self.desk.all_diffs(),
            self.front && panel.tab == Some(Tab::Changes),
        );
        let wanted = self.checkout_mut().filter(|_| on).map(|c| c.want(row));
        wanted.into_iter().flatten().for_each(|r| self.ask(r));
        if on && let Some(request) = self.checkout_mut().and_then(Checkout::advance_search) {
            self.ask(request);
        }
        if on
            && self.guide().is_some_and(|g| !g.ready())
            && let Some(request) = self.checkout_mut().and_then(Checkout::guide_request)
        {
            self.ask(request);
        }
    }

    // What the engine says.

    pub(crate) fn moved(&mut self, folder: &str, cx: &mut Context<Self>) {
        cx.emit(Happened::Disk(folder.to_owned()));
        let mut all = self.checkouts.all.iter_mut();
        if let Some(checkout) = all.find(|c| c.root == folder) {
            checkout.late = true;
            self.look_beside(cx);
        }
    }

    pub(crate) fn changes_came(
        &mut self,
        folder: &str,
        changes: Result<Changes, Trouble>,
        cx: &mut Context<Self>,
    ) {
        let tree = self.desk.kept.panel.tree;
        let gone = changes == Err(Trouble::Gone);
        let mut all = self.checkouts.all.iter_mut();
        let Some(checkout) = all.find(|c| c.root == folder) else {
            if let Some((_, listing)) = self
                .checkouts
                .earlier
                .iter_mut()
                .find(|(key, _)| key == folder)
            {
                match changes {
                    Ok(changes) => *listing = Some(changes),
                    Err(Trouble::Gone | Trouble::NoRepository) => *listing = None,
                    Err(_) => {}
                }
            }
            return;
        };
        checkout.came(changes, tree);
        // A worktree that was removed: back to the one of the thread.
        if gone {
            self.checkouts.trees.retain(|_, to| to != folder);
        }
        self.take_aim();
        self.look_beside(cx);
    }

    pub(crate) fn commit_came(
        &mut self,
        folder: &str,
        commit: &str,
        files: Result<Vec<Changed>, Trouble>,
    ) {
        let tree = self.desk.kept.panel.tree;
        let mut all = self.checkouts.all.iter_mut();
        let checkout = all.find(|c| c.root == folder);
        let is = |c: &&mut Checkout| matches!(&c.view, View::Commit(id, _) if id == commit);
        if let Some(checkout) = checkout.filter(is) {
            match files {
                Ok(files) => checkout.commit = Some(files),
                Err(why) => checkout.error = Some(why),
            }
            checkout.sort(tree);
            self.want_diffs();
        }
    }

    pub(crate) fn diffs_came(
        &mut self,
        folder: &str,
        scope: &Scope,
        diffs: Vec<(String, String, Diff)>,
    ) {
        let mut all = self.checkouts.all.iter_mut();
        if let Some(checkout) = all.find(|c| c.root == folder) {
            checkout.diffs_came(scope, diffs);
            if checkout.find.is_some() || checkout.guide.is_some() {
                self.want_diffs();
            }
        }
    }

    // What the person does.

    fn change_checkout(&mut self, change: impl FnOnce(&mut Checkout), cx: &mut Context<Self>) {
        if let Some(checkout) = self.checkout_mut() {
            change(checkout);
            checkout.stamp += 1;
        }
        self.want_diffs();
        cx.notify();
    }

    /// Shows the diff of a file.
    pub fn pick(&mut self, key: Key, cx: &mut Context<Self>) {
        self.change_checkout(
            |c| {
                let before = c.shown().filter(|b| *b != key);
                let here = c.diffs.contains_key(&key);
                c.folds.insert(key.clone(), false);
                c.active = Some(key);
                c.before = before.filter(|_| !here);
            },
            cx,
        );
    }

    /// The new diff has taken too long: its place is shown empty.
    pub fn end_patience(&mut self, cx: &mut Context<Self>) {
        self.change_checkout(|c| c.before = None, cx);
    }

    pub fn fold(&mut self, key: Key, folded: bool, cx: &mut Context<Self>) {
        self.change_checkout(|c| _ = c.folds.insert(key, folded), cx);
    }

    pub fn fold_folder(&mut self, key: (Scope, String), cx: &mut Context<Self>) {
        self.change_checkout(
            |c| {
                if !c.closed.remove(&key) {
                    c.closed.insert(key);
                }
            },
            cx,
        );
    }

    /// Changes how the files stand.
    pub fn change_panel(&mut self, change: impl FnOnce(&mut Panel), cx: &mut Context<Self>) {
        let was = self.desk.kept.panel.tree;
        change(&mut self.desk.kept.panel);
        let tree = self.desk.kept.panel.tree;
        if tree != was {
            self.checkouts.all.iter_mut().for_each(|c| c.sort(tree));
        }
        self.change_checkout(|_| {}, cx);
        self.save(cx);
    }

    pub fn choose_view(&mut self, view: View, cx: &mut Context<Self>) {
        let tree = self.desk.kept.panel.tree;
        if let View::Turn { chat, .. } = &view
            && self.review_chat().as_ref() != Some(chat)
        {
            return;
        }
        let Some(checkout) = self.checkout_mut() else {
            return;
        };
        if checkout.view != view {
            checkout.review.warning = None;
        }
        let review = if let View::Turn { chat, id } = &view {
            let known = matches!(&checkout.view,View::Turn{chat:old,..} if old==chat);
            if !known {
                checkout.review = Default::default();
            }
            Some(match id {
                Some(id)
                    if checkout
                        .review
                        .turns
                        .iter()
                        .any(|t| t.id == *id && t.state != talk::review::State::Running) =>
                {
                    talk::review::Action::Files { id: id.clone() }
                }
                _ => talk::review::Action::List,
            })
        } else {
            checkout.review = Default::default();
            None
        };
        checkout.find = None;
        (checkout.view, checkout.commit) = (view.clone(), None);
        (checkout.active, checkout.before) = (None, None);
        checkout.sort(tree);
        let folder = checkout.root.clone();
        if let View::Commit(commit, _) = view {
            self.ask(Request::Commit { folder, commit });
        }
        if let Some(action) = review {
            self.ask_review(action)
        }
        self.want_diffs();
        cx.notify();
    }

    /// Shows another checkout of the repository, for the files and the changes together.
    pub fn choose_tree(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(home) = self.home() else { return };
        if self.desk.workspace(&home) {
            return;
        }
        let trees = &mut self.checkouts.trees;
        match path == home {
            true => trees.remove(&home),
            false => trees.insert(home, path),
        };
        self.look_beside(cx);
    }

    /// Shows what changed in a file, whatever was looked at before.
    pub fn show_change(&mut self, path: String, cx: &mut Context<Self>) {
        self.checkouts.aim = Some(path);
        self.show_panel(Tab::Changes, cx);
        if self.checkout().is_some_and(|c| c.view != View::All) {
            self.choose_view(View::All, cx);
        }
        self.take_aim();
        self.want_diffs();
        cx.notify();
    }

    fn take_aim(&mut self) {
        let Some(path) = self.checkouts.aim.clone() else {
            return;
        };
        let Some(checkout) = self.checkout_mut().filter(|c| c.is_read()) else {
            return;
        };
        let mut sections = checkout.sections.iter();
        let section = sections.find(|s| s.files.iter().any(|f| f.path == path));
        if let Some(scope) = section.map(|s| s.scope.clone()) {
            checkout.active = Some((scope, path));
            checkout.before = None;
            checkout.stamp += 1;
        }
        self.checkouts.aim = None;
    }

    // Comments.

    /// Puts a comment beside its code; it waits there for a message.
    pub fn put_note(&mut self, mut note: Note, cx: &mut Context<Self>) {
        note.text = note.text.trim().to_owned();
        if note.text.is_empty() {
            return;
        }
        if note.id.is_empty() {
            note.id = uuid::Uuid::new_v4().to_string();
        }
        note.sent = 0;
        self.desk.kept.notes.put(note, feed::now());
        self.notes_changed(cx);
    }

    pub fn remove_note(&mut self, id: &str, cx: &mut Context<Self>) {
        self.desk.kept.notes.remove(id);
        self.notes_changed(cx);
    }

    /// Keeps a comment that is not finished, or forgets it when it has no words.
    pub fn leave_note(&mut self, note: Note, cx: &mut Context<Self>) {
        let notes = &mut self.desk.kept.notes;
        match note.text.trim().is_empty() {
            true => _ = notes.take_begun(&note.root, &note.path),
            false => notes.leave(note),
        }
        self.save(cx);
    }

    /// The one that was being written is written no more.
    pub fn forget_begun(&mut self, note: &Note, cx: &mut Context<Self>) {
        self.desk.kept.notes.take_begun(&note.root, &note.path);
        if !note.waits() && self.reminders(cx) {
            self.notes_stamp += 1;
            cx.notify();
        }
        self.save(cx);
    }

    /// Comments that go with the next message here: of the checkout the agent
    /// works in, and of the one that is shown in its place.
    pub fn notes_here(&self) -> Vec<Note> {
        let (Some(home), Some(root)) = (self.home(), self.root()) else {
            return vec![];
        };
        let notes = &self.desk.kept.notes;
        let other = (root != home).then(|| notes.waiting(&root));
        let all = notes.waiting(&home).chain(other.into_iter().flatten());
        all.cloned().collect()
    }

    /// They went to an agent.
    pub fn notes_sent(&mut self, ids: &[String], cx: &mut Context<Self>) {
        self.desk.kept.notes.sent(ids, feed::now());
        self.notes_changed(cx);
    }

    /// Changes only where things stand: nothing is laid out anew for it.
    pub fn fit_panel(&mut self, change: impl FnOnce(&mut Panel), cx: &mut Context<Self>) {
        change(&mut self.desk.kept.panel);
        self.save(cx);
        cx.notify();
    }

    pub(crate) fn notes_changed(&mut self, cx: &mut Context<Self>) {
        self.reminders(cx);
        self.notes_stamp += 1;
        self.save(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_leaves_room_for_the_conversation() {
        let mut panel = Panel::default();
        assert_eq!(panel.width(true, 1_400.), 560.);
        assert_eq!(panel.width(true, 900.), 495.);
        assert_eq!(panel.width(false, 900.), 300.);
        // Chosen by hand it may take more, but not all.
        panel.code = 700.;
        assert_eq!(panel.width(true, 1_200.), 700.);
        assert_eq!(panel.width(true, 900.), 560.);
        assert_eq!(panel.width(true, 500.), 300.);
    }
}
