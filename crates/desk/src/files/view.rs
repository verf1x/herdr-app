//! The panel with the files: the tree with its search, and the open file beside
//! it or in its place.

use super::doc::{Doc, Kind};
use super::edits::{Edits, Offer};
use super::paper::{Paper, Told};
use super::tree::{Leaf, Tree, Trees, parent};
use super::{Ask, NAMES, ROW};
use crate::changes::{WIDE, empty, mark, over, send_button, tree_lines};
use crate::menu::{self, beside_button};
use crate::model::{Happened, Model};
use crate::panel::{Tab, Wheel};
use crate::words::{file_name, name};
use feed::icons::icon;
use feed::lang::book as tr;
use feed::look::{Look, SMALL, mono};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Empty, Entity, ExternalDragPayload, ExternalPaths, FileDragPaths,
    FocusHandle, Focusable, KeyBinding, MouseButton, MouseDownEvent, Task, Window, actions, div,
    px, size,
};
use gpui_base::input::{Input, InputEvent, InputState};
use gpui_base::{Scrollbar, VirtualListScrollHandle, v_virtual_list};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use talk::How;
use talk::wire::{Hit, Request};
mod actions;
mod drafts;

actions!(
    files,
    [
        Up,
        Down,
        Take,
        EndSearch,
        DraftTab,
        LeaveDrafts,
        EarlierPage,
        LaterPage,
        AllPages
    ]
);

/// Checkouts whose open file stays ready.
const READY: usize = 4;
/// How long what was on the screen may stay after a press.
const PATIENCE: Duration = Duration::from_millis(350);
/// How old an open file may be on the screen: what lies outside of the checkout,
/// or is ignored by Git, changes without a word.
const FRESH: Duration = Duration::from_millis(1500);
/// What comes in a moment needs no word about waiting.
const SLOW: Duration = Duration::from_millis(300);
/// Names come first: words are looked for a little later, and from so many letters.
const REST: Duration = Duration::from_millis(150);
const LETTERS: usize = 3;
const MOST: usize = 40;

pub fn keys(cx: &mut App) {
    let within = Some("FilesSearch > Input");
    cx.bind_keys([
        KeyBinding::new("up", Up, within),
        KeyBinding::new("down", Down, within),
        KeyBinding::new("enter", Take, within),
        KeyBinding::new("escape", EndSearch, within),
        KeyBinding::new("tab", DraftTab, within),
        KeyBinding::new("escape", LeaveDrafts, Some("DraftRecovery")),
        KeyBinding::new("left", EarlierPage, Some("Pdf")),
        KeyBinding::new("right", LaterPage, Some("Pdf")),
        KeyBinding::new("escape", AllPages, Some("Pdf")),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-c"
            } else {
                "ctrl-c"
            },
            gpui_base::input::Copy,
            Some("Files"),
        ),
    ]);
}

/// A line of what was found, or of the tree.
#[derive(Clone, Debug, PartialEq)]
enum Line {
    Leaf(Leaf),
    Name(String),
    Hit(Hit),
    More,
}

#[derive(Default)]
struct Found {
    /// The checkout and the words that were asked for last.
    root: String,
    words: String,
    names: Vec<String>,
    hits: Vec<Hit>,
    more: bool,
    /// Answers to the words of now: about the names, about the text.
    told: (bool, bool),
    /// There was an answer since the field was empty: until then the tree stays.
    any: bool,
}

impl Found {
    /// The notice at the bottom cannot be opened.
    fn choices(&self) -> usize {
        self.names.len() + self.hits.len()
    }
}

/// The lines of the tree, and what they were made for.
type Laid = ((String, u64, u64, u64), Rc<Vec<Line>>);

fn folder_error(error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        return tr::FOLDER_NO_LONGER_EXISTS.get().into();
    }
    let words = tr::FOLDER_COULD_NOT_BE_READ.get();
    format!("{words}: {error}")
}

#[derive(Default)]
struct Editors(Vec<gpui::WeakEntity<FilesView>>);
impl gpui::Global for Editors {}

/// Only the last requested link is relevant when saved edits arrive.
struct DelayedOpen {
    ask: Ask,
    via: Option<Entity<Paper>>,
    root: String,
    epoch: u64,
}

pub struct FilesView {
    model: Entity<Model>,
    remote: crate::remote::Slot,
    previews: super::live::Previews,
    focus: FocusHandle,
    edits: Rc<RefCell<Edits>>,
    delayed: Option<DelayedOpen>,
    show_drafts: bool,
    navigation: drafts::Navigation,
    _close: gpui::Subscription,
    /// Those looked at last are at the end.
    trees: Trees,
    /// Moves on with the trees and what is found.
    stamp: u64,
    action: Option<actions::Form>,
    search: Entity<InputState>,
    found: Found,
    grep: Option<Task<()>>,
    wheel: Wheel,
    /// The line of the search that the keyboard is on.
    at: usize,
    papers: HashMap<PathBuf, Entity<Paper>>,
    /// The open file of each checkout, the last looked at is at the end.
    shown: Vec<(String, Entity<Paper>)>,
    /// A link can resolve to a file or a directory. Only the most recent
    /// request may act when metadata arrives from a slow disk.
    finding: Option<Task<()>>,
    /// It is on its way to the screen, and the one before stays until then.
    comes: Option<(Entity<Paper>, Option<String>, Task<()>)>,
    /// A folder that was asked for.
    aim: Option<String>,
    /// The checkout that is on the screen now, while it is.
    seen: Option<String>,
    list: VirtualListScrollHandle,
    laid: Option<Laid>,
    fresh: Option<Task<()>>,
    slow: Option<Task<()>>,
    is_slow: bool,
}

impl FilesView {
    /// Include a document still in an editor in any window, even before
    /// the next draft write, and saved drafts whose editor is closed.
    pub(crate) fn review_conflict(
        desk: &crate::Desk,
        root: &str,
        files: &[talk::Changed],
        cx: &App,
    ) -> Option<String> {
        let editors = cx.try_global::<Editors>()?;
        let root = std::path::Path::new(root);
        for view in editors.0.iter().filter_map(|view| view.upgrade()) {
            let view = view.read(cx);
            let edits = view.edits.borrow();
            if !files.is_empty()
                && let Some(reason) = edits.unavailable()
            {
                return Some(reason);
            }
            for file in files {
                let full = root.join(&file.path);
                let paper = view.papers.get(&full).map(|p| &p.read(cx).doc);
                let dirty = match paper {
                    Some(doc) if doc.kind != Kind::Loading => doc.dirty,
                    _ => edits.of(&full).is_some(),
                };
                if dirty {
                    return Some(edits.warning(desk, &file.path));
                }
                if let Some(warning) = edits.separate_conflict(&full, desk, &file.path) {
                    return Some(warning);
                }
            }
        }
        None
    }

    fn flush(&self, cx: &App) -> Task<()> {
        let disk = self.edits.borrow().disk();
        for paper in self.papers.values() {
            paper.read(cx).put_edit(cx);
        }
        cx.background_spawn(async move { disk.write() })
    }

    pub(crate) fn hide(&self, window: &Window, cx: &mut App) {
        self.previews.look_at(None, window, cx);
    }

    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let editors = cx.default_global::<Editors>();
        editors.0.retain(|v| v.upgrade().is_some());
        editors.0.push(this);
        let search = crate::words::search_field(&model, tr::FIND_FILE_OR_TEXT, window, cx);
        cx.subscribe(&search, |view: &mut Self, _, event, cx| {
            if let InputEvent::Change = event {
                view.show_drafts = false;
                view.at = 0;
                view.list.scroll_to_item(0, gpui::ScrollStrategy::Top);
                view.look_for(cx);
            }
        })
        .detach();
        cx.observe_in(&model, window, |view, _, window, cx| {
            if view.model.read(cx).desk.kept.disable_web_preview {
                view.previews.close_pages(cx);
            }
            view.follow(window, cx);
        })
        .detach();
        cx.subscribe_in(&model, window, |view, _, event, window, cx| match event {
            Happened::File(ask) => {
                let mut ask = ask.clone();
                let via = if ask.from == Some(Tab::Files) {
                    ask.from = None;
                    view.paper().cloned()
                } else {
                    None
                };
                view.come(ask, via, window, cx)
            }
            Happened::Ahead(root) if view.edits.borrow().ready() && !view.tree(root).is_read() => {
                let folders = view.tree(root).folders();
                view.read(root.clone(), folders, cx);
            }
            Happened::Disk(root) if view.visible(cx) && view.seen.as_ref() == Some(root) => {
                view.renew(window, cx)
            }
            _ => {}
        })
        .detach();
        let home = model.read(cx).home_folder().map(std::path::Path::to_owned);
        if let Some(home) = &home {
            feed::drawings::Drawings::keep_in(home.join("drawings"), cx);
        }
        let edits = model.read(cx).file_edits.clone();
        // Removing the window and releasing the last reference to the view
        // are separate events. Flush while the editor is still available.
        let own = window.window_handle().window_id();
        let view = cx.weak_entity();
        let close = cx.on_window_closed(move |cx, id| {
            if id == own
                && let Ok(write) = view.read_with(cx, Self::flush)
            {
                write.detach();
            }
        });
        cx.on_app_quit(|view, cx| view.flush(cx)).detach();
        Self {
            model,
            remote: Default::default(),
            previews: Default::default(),
            focus: cx.focus_handle(),
            edits,
            delayed: None,
            show_drafts: false,
            navigation: drafts::Navigation::new(cx),
            _close: close,
            trees: Trees::default(),
            stamp: 0,
            action: None,
            search,
            found: Found::default(),
            grep: None,
            wheel: Wheel::default(),
            at: 0,
            papers: HashMap::new(),
            shown: vec![],
            finding: None,
            comes: None,
            aim: None,
            seen: None,
            list: VirtualListScrollHandle::new(),
            laid: None,
            fresh: None,
            slow: None,
            is_slow: false,
        }
    }

    /// The open file of the checkout on the screen.
    pub fn paper(&self) -> Option<&Entity<Paper>> {
        let root = self.seen.as_ref()?;
        self.shown.iter().find(|s| s.0 == *root).map(|s| &s.1)
    }

    /// Browsing the tree alone leaves the keyboard in the composer.
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.remote.focused(window, cx)
            || self
                .action
                .as_ref()
                .is_some_and(|a| a.target.focus_handle(cx).is_focused(window))
            || self.search.focus_handle(cx).is_focused(window)
            || self.navigation.focused(window)
            || self.paper().is_some() && self.focus.contains_focused(window, cx)
    }

    fn words(&self, cx: &App) -> String {
        self.search.read(cx).value().trim().to_owned()
    }

    fn tree(&mut self, root: &str) -> &mut Tree {
        self.trees.visit(root)
    }

    // What the window and the disk say.

    /// Goes along with the checkout on the screen.
    fn visible(&self, cx: &App) -> bool {
        let model = self.model.read(cx);
        model.front && model.desk.kept.panel.tab == Some(Tab::Files)
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        self.remote.follow(model, cx);
        let on = model.desk.kept.panel.tab == Some(Tab::Files);
        if !on || !model.front {
            self.grep = None;
            self.fresh = None;
        }
        // Keep the open paper and the selection through a window switch.
        // On return we need one fresh read even if no watcher was left.
        if !model.front {
            return;
        }
        let root = model.root().filter(|_| on);
        if !self.edits.borrow().ready() {
            return;
        }
        let delayed = self.delayed.take().filter(|request| {
            request.epoch == model.draft_epoch && Some(&request.root) == root.as_ref()
        });
        if self.seen != root {
            // Keep the last checkout only while the row itself is missing.
            // A present row with an unverified workspace must release it.
            if root.is_none()
                && on
                && model.desk.page.chat().is_some()
                && model.desk.open().is_none()
            {
                return;
            }
            if let Some(paper) = self.paper().cloned() {
                paper.update(cx, |paper, cx| paper.leave(cx));
            }
            self.cancel_pending(cx);
            let (was, is_on) = (self.seen.take(), root.is_some());
            (self.slow, self.is_slow) = (None, false);
            self.action = None;
            self.seen = root;
            self.show_drafts = false;
            if on && !is_on {
                self.grep = None;
                self.tell_open(cx);
            }
            if is_on {
                if was != self.seen {
                    self.aim = None;
                    if !self.words(cx).is_empty() {
                        self.end_search(window, cx);
                    }
                }
                self.tell_open(cx);
                self.renew(window, cx);
            }
            self.fresh = is_on.then(|| self.keep_fresh(window, cx));
        } else if root.is_some() && self.fresh.is_none() {
            self.renew(window, cx);
            self.fresh = Some(self.keep_fresh(window, cx));
        }
        if on && self.navigation.retry.is_focused(window) {
            self.search.focus_handle(cx).focus(window, cx);
        }
        self.take_found(cx);
        if let Some(request) = delayed {
            self.come(request.ask, request.via, window, cx);
        }
        cx.notify();
    }

    /// The panel has another width with a file in it.
    fn tell_open(&self, cx: &mut Context<Self>) {
        let open = self.paper().is_some();
        self.model.update(cx, |model, cx| {
            if model.has_file != open {
                model.has_file = open;
                cx.notify();
            }
        });
    }

    fn keep_fresh(&self, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor().timer(FRESH).await;
                let done = view.update_in(cx, |view, window, cx| {
                    if let Some(paper) = view.paper().filter(|_| window.is_window_active()) {
                        paper.clone().update(cx, |paper, cx| paper.read(window, cx));
                    }
                });
                if done.is_err() {
                    return;
                }
            }
        })
    }

    /// Something in the checkout has changed.
    fn renew(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.seen.clone() else {
            return;
        };
        let folders = self.tree(&root).folders();
        self.read(root, folders, cx);
        if let Some(paper) = self.paper().cloned() {
            paper.update(cx, |paper, cx| paper.read(window, cx));
        }
        if !self.words(cx).is_empty() {
            self.look_for(cx);
        }
    }

    fn read(&mut self, root: String, folders: Vec<String>, cx: &mut Context<Self>) {
        let serial = self.trees.begin(&root, &folders);
        let top = folders.iter().any(String::is_empty);
        let read = {
            let root = PathBuf::from(&root);
            cx.background_spawn(async move {
                let one = |folder: String| {
                    let entries = papers::folder(&root, &folder);
                    (folder, entries)
                };
                folders.into_iter().map(one).collect::<Vec<_>>()
            })
        };
        self.listing(root, serial, top, read, cx);
    }

    /// The delay belongs to this visit, also when the first reply is an error.
    fn listing(
        &mut self,
        root: String,
        serial: u64,
        top: bool,
        read: Task<Vec<super::tree::Entries>>,
        cx: &mut Context<Self>,
    ) {
        if top && self.seen.as_ref() == Some(&root) && !self.tree(&root).is_read() {
            self.slow = Some(cx.spawn(async move |view, cx| {
                cx.background_executor().timer(SLOW).await;
                let _ = view.update(cx, |view: &mut Self, cx| {
                    view.is_slow = true;
                    cx.notify();
                });
            }));
        }
        cx.spawn(async move |view, cx| {
            let read = read.await;
            let _ = view.update(cx, |view, cx| {
                let Some(top) = view.trees.finish(&root, serial, read) else {
                    return;
                };
                // Invalidate a cached layout even if the panel is now hidden.
                view.stamp += 1;
                if view.seen.as_ref() == Some(&root) {
                    if top {
                        (view.slow, view.is_slow) = (None, false);
                    }
                    view.reveal(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Brings the folder that was asked for before the eyes, once it is there.
    fn reveal(&mut self, cx: &mut Context<Self>) {
        let Some(aim) = &self.aim else { return };
        let aim = aim.clone();
        let is = |l: &Line| matches!(l, Line::Leaf(leaf) if leaf.path == aim);
        if let Some(at) = self.lines(cx).iter().position(is) {
            self.list.scroll_to_item(at, gpui::ScrollStrategy::Center);
        }
    }

    // The search.

    fn look_for(&mut self, cx: &mut Context<Self>) {
        let (words, root) = (self.words(cx), self.seen.clone().unwrap_or_default());
        self.grep = None;
        if words.is_empty() || root.is_empty() {
            self.found = Found::default();
            self.stamp += 1;
            return cx.notify();
        }
        if !self.visible(cx) {
            return;
        }
        // What was found before stays until there is an answer.
        let long = words.chars().count() >= LETTERS;
        if (&self.found.root, &self.found.words) != (&root, &words) {
            (self.found.root, self.found.words) = (root.clone(), words.clone());
            self.found.told = (false, !long);
        }
        if !long && (!self.found.hits.is_empty() || self.found.more) {
            (self.found.hits, self.found.more) = (vec![], false);
            self.stamp += 1;
        }
        let (folder, find) = (root.clone(), words.clone());
        self.model.read(cx).ask(Request::Find {
            folder,
            words: find,
        });
        self.grep = long.then(|| {
            cx.spawn(async move |view, cx| {
                cx.background_executor().timer(REST).await;
                let _ = view.update(cx, |view: &mut Self, cx| {
                    view.model.update(cx, |model, _| model.grep(root, words));
                });
            })
        });
        cx.notify();
    }

    /// Takes the answers to what was asked last.
    fn take_found(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let (root, words) = (&self.found.root, &self.found.words);
        if words.is_empty() {
            return;
        }
        if let Some(names) = model.names(root, words) {
            let names = &names[..names.len().min(MOST)];
            if self.found.names != names || !self.found.told.0 {
                self.found.names = names.to_vec();
                (self.found.told.0, self.found.any) = (true, true);
                self.stamp += 1;
            }
        }
        let long = words.chars().count() >= LETTERS;
        if let Some((hits, more)) = model.hits(root, words).filter(|_| long) {
            let same = (&self.found.hits[..], self.found.more) == (hits, more);
            if !same || !self.found.told.1 {
                (self.found.hits, self.found.more) = (hits.to_vec(), more);
                self.found.told.1 = true;
                self.stamp += 1;
            }
        }
    }

    fn searches(&self) -> bool {
        self.found.any
    }

    fn end_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.grep = None;
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        (self.found, self.at) = (Found::default(), 0);
        self.stamp += 1;
        cx.notify();
    }

    /// An empty field with the keyboard in it; an open file is put away.
    pub fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).remote_machine().is_some() {
            return self.remote.find(window, cx);
        }
        self.close(cx);
        self.show_drafts = false;
        self.end_search(window, cx);
        if self.edits.borrow().failed() {
            self.navigation.retry.focus(window, cx);
        } else {
            self.search.focus_handle(cx).focus(window, cx);
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.found.choices() as isize;
        if count > 0 && self.searches() {
            self.at = (self.at as isize + by).rem_euclid(count) as usize;
            self.list.scroll_to_item(self.at, gpui::ScrollStrategy::Top);
            cx.notify();
        }
    }

    // What is open.

    fn take(&mut self, line: &Line, window: &mut Window, cx: &mut Context<Self>) {
        let ask = |path: &str, lines| Ask {
            place: feed::places::Place::file(path.to_owned(), lines),
            from: None,
            source: None,
        };
        match line {
            Line::More => {}
            Line::Leaf(leaf) if leaf.is_folder => {
                let Some(root) = self.seen.clone() else {
                    return;
                };
                let path = leaf.path.clone();
                self.stamp += 1;
                if self.tree(&root).turn(&path) {
                    self.read(root, vec![path], cx);
                }
                cx.notify();
            }
            Line::Leaf(leaf) => self.show(ask(&leaf.path, None), None, false, window, cx),
            Line::Name(path) => self.show(ask(path, None), None, false, window, cx),
            Line::Hit(hit) => {
                let lines = Some((hit.line, hit.line));
                self.show(ask(&hit.path, lines), None, false, window, cx);
            }
        }
    }

    fn cancel_pending(&mut self, cx: &mut Context<Self>) {
        self.finding = None;
        let Some((paper, ..)) = self.comes.take() else {
            return;
        };
        if let Some(page) = paper.read(cx).live(cx) {
            let _ = page.update(cx, |page, _| page.cancel_opening());
        }
        // A step back can be waiting on an evicted view. Its source is
        // still in the open chain and must remain there.
        if self
            .shown
            .iter()
            .any(|(_, p)| chain(p, cx).contains(&paper))
        {
            return;
        }
        self.drop(&[paper], &[], cx);
    }

    /// Opens what was asked for from elsewhere. A folder of the checkout is
    /// unfolded in the tree.
    fn come(
        &mut self,
        ask: Ask,
        via: Option<Entity<Paper>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The panel may have been opened just for it.
        if !self.edits.borrow().ready() {
            let model = self.model.read(cx);
            self.delayed = model.root().map(|root| DelayedOpen {
                ask,
                via,
                root,
                epoch: model.draft_epoch,
            });
            return;
        }
        self.cancel_pending(cx);
        self.follow(window, cx);
        let Some(root) = self.seen.clone() else {
            return;
        };
        let doc = Doc::new(&root, &ask.place.path);
        let (full, path) = (doc.full.clone(), doc.path);
        let stands = cx.background_spawn(async move { papers::stands(&full) });
        self.finding = Some(cx.spawn_in(window, async move |view, cx| {
            let is_folder = stands.await == Some(true);
            let _ = view.update_in(cx, |view, window, cx| {
                if view.seen.as_ref() != Some(&root) || !view.still_here(ask.source.as_deref(), cx)
                {
                    return;
                }
                let is_inside = !feed::places::absolute(&path);
                if !(is_folder && is_inside) {
                    return view.show(ask, via, false, window, cx);
                }
                view.put_away(window, cx);
                view.end_search(window, cx);
                let path = path.trim_end_matches('/').to_owned();
                view.tree(&root).unfold(&path);
                view.aim = Some(path);
                let folders = view.tree(&root).folders();
                view.read(root, folders, cx);
            });
        }));
    }

    /// `back`: it is a step back to a page, and not one more step.
    fn show(
        &mut self,
        ask: Ask,
        via: Option<Entity<Paper>>,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.seen.clone() else {
            return;
        };
        if let Some(paper) = self.paper().cloned() {
            paper.update(cx, |paper, cx| paper.leave(cx));
        }
        self.cancel_pending(cx);
        let full = Doc::new(&root, &ask.place.path).full;
        let paper = match self.papers.get(&full) {
            Some(paper) => paper.clone(),
            None => {
                let (model, edits) = (self.model.clone(), self.edits.clone());
                let focus = self.focus.clone();
                let view = cx.weak_entity();
                let paper = cx.new(|cx| {
                    Paper::new(
                        view,
                        model,
                        edits,
                        self.previews.clone(),
                        focus,
                        (&root, &ask.place.path),
                        cx,
                    )
                });
                let hears = |view: &mut Self,
                             paper: &Entity<Paper>,
                             event: &Told,
                             window: &mut Window,
                             cx: &mut Context<Self>| {
                    view.told(paper, event, window, cx);
                };
                cx.subscribe_in(&paper, window, hears).detach();
                cx.observe(&paper, |_, _, cx| cx.notify()).detach();
                self.papers.insert(full, paper.clone());
                paper
            }
        };
        if !back {
            let round = via.as_ref().is_some_and(|v| chain(v, cx).contains(&paper));
            paper.update(cx, |paper, _| {
                (paper.via, paper.from) = (via.filter(|_| !round), ask.from);
            });
        }
        let wait = paper.update(cx, |paper, cx| {
            if !back {
                paper.go_to(&ask.place, window, cx);
            }
            paper.read(window, cx);
            paper.prepare(window, cx)
        });
        if !wait {
            return self.place(paper, ask.source.is_none(), window, cx);
        }
        let late = cx.spawn_in(window, async move |view, cx| {
            cx.background_executor().timer(PATIENCE).await;
            let _ = view.update_in(cx, |view, window, cx| view.arrive(window, cx));
        });
        self.comes = Some((paper, ask.source, late));
    }

    /// The one that was waited for is read, or has taken too long.
    fn arrive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((paper, source, _)) = self.comes.take()
            && self.still_here(source.as_deref(), cx)
        {
            self.place(paper, source.is_none(), window, cx);
        }
    }

    fn still_here(&self, source: Option<&str>, cx: &App) -> bool {
        source.is_none_or(|chat| self.model.read(cx).desk.page.chat() == Some(chat))
    }

    fn place(
        &mut self,
        paper: Entity<Paper>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.seen.clone() else {
            return;
        };
        (self.comes, self.aim) = (None, None);
        if self.paper() != Some(&paper) {
            self.let_go(Some(&paper), cx);
            self.shown.push((root, paper));
        }
        // One left long ago is read anew when it is needed, unless it has edits.
        let many = self.shown.len().saturating_sub(READY);
        let (old, _) = self.shown.split_at(many);
        let old = old.iter().map(|s| s.1.clone());
        let old: Vec<_> = old.filter(|p| !p.read(cx).is_kept()).collect();
        for old in old {
            self.shown.retain(|s| s.1 != old);
            self.drop(&chain(&old, cx), &[], cx);
        }
        // The file has the keyboard, not its text: the key that closes closes it,
        // and a stray letter changes nothing.
        if focus && !self.paper().is_some_and(|p| p.read(cx).selecting_draft()) {
            self.focus.focus(window, cx);
        }
        self.tell_open(cx);
        cx.notify();
    }

    /// Takes the file off the screen, and forgets it with the pages it was opened
    /// from, but for those that `next` was opened from.
    fn let_go(&mut self, next: Option<&Entity<Paper>>, cx: &mut Context<Self>) {
        let Some(root) = self.seen.clone() else {
            return;
        };
        let Some(at) = self.shown.iter().position(|s| s.0 == root) else {
            return;
        };
        let (_, paper) = self.shown.remove(at);
        let stay = next.map(|n| chain(n, cx)).unwrap_or_default();
        self.drop(&chain(&paper, cx), &stay, cx);
    }

    /// One with edits waits to be opened again.
    fn drop(&mut self, all: &[Entity<Paper>], stay: &[Entity<Paper>], cx: &mut Context<Self>) {
        for paper in all.iter().filter(|p| !stay.contains(p)) {
            let kept = paper.read(cx).is_kept();
            let shown = self.shown.iter().any(|s| s.1 == *paper);
            if !kept && !shown {
                self.papers.retain(|_, p| p != paper);
            }
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.cancel_pending(cx);
        if let Some(paper) = self.paper().cloned() {
            paper.update(cx, |paper, cx| paper.leave(cx));
        }
        self.let_go(None, cx);
        self.tell_open(cx);
        cx.notify();
    }

    /// The same, and the keyboard goes from it to the message.
    fn put_away(&mut self, window: &Window, cx: &mut Context<Self>) {
        let had = self.focus.contains_focused(window, cx);
        self.close(cx);
        if had {
            self.model.update(cx, |_, cx| cx.emit(Happened::Field));
        }
    }

    fn turn_leaf(&self, step: i32, cx: &mut App) -> bool {
        self.paper()
            .is_some_and(|paper| paper.update(cx, |p, cx| p.turn_leaf(step, cx)))
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.turn_leaf(0, cx) {
            return;
        }
        let Some(paper) = self.paper().cloned() else {
            return;
        };
        let (via, from) = (paper.read(cx).via.clone(), paper.read(cx).from);
        if let Some(via) = via {
            let path = via.read(cx).doc.path.clone();
            let ask = Ask {
                place: feed::places::Place::file(path, None),
                from: None,
                source: None,
            };
            return self.show(ask, None, true, window, cx);
        }
        self.put_away(window, cx);
        if let Some(tab) = from {
            self.model.update(cx, |model, cx| model.show_panel(tab, cx));
        }
    }

    /// The key that closes: the open file first. False: there was none.
    pub fn close_top(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.model.read(cx).remote_machine().is_some() {
            return self.remote.back(cx);
        }
        if self.turn_leaf(0, cx) {
            return true;
        }
        let is_open = self.paper().is_some();
        if is_open {
            // Whatever it was opened from.
            let from = self.paper().and_then(|p| p.read(cx).from);
            match from {
                Some(_) => self.back(window, cx),
                None => self.put_away(window, cx),
            }
        }
        is_open
    }

    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).remote_machine().is_some() {
            return;
        }
        if let Some(paper) = self.paper().cloned() {
            paper.update(cx, |paper, cx| paper.save(window, cx));
        }
    }

    pub fn comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).remote_machine().is_some() {
            return;
        }
        if let Some(paper) = self.paper().cloned() {
            paper.update(cx, |paper, cx| paper.comment_here(window, cx));
        }
    }

    fn told(
        &mut self,
        paper: &Entity<Paper>,
        event: &Told,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            Told::Ready => {
                if self.comes.as_ref().is_some_and(|c| c.0 == *paper) {
                    self.arrive(window, cx);
                }
            }
            Told::Back => self.back(window, cx),
            Told::Drafts => {
                if self.paper() == Some(paper) {
                    self.close(cx);
                    self.show_drafts = true;
                    self.move_draft("return", window, cx);
                }
            }
            Told::Open(place) => {
                if self.paper() != Some(paper) {
                    return;
                }
                let ask = Ask {
                    place: place.clone(),
                    from: None,
                    source: None,
                };
                self.come(ask, Some(paper.clone()), window, cx);
            }
            Told::Edits => {
                self.stamp += 1;
                cx.notify();
            }
            Told::Written => self.focus.focus(window, cx),
        }
    }

    // What is drawn.

    fn lines(&mut self, cx: &App) -> Rc<Vec<Line>> {
        let root = self.seen.clone().unwrap_or_default();
        let checkout = self.model.read(cx).checkout();
        let stamp = checkout.map_or(0, |c| c.stamp);
        let of = (root, stamp, self.stamp, u64::from(self.searches()));
        if let Some((for_, lines)) = self.laid.as_ref()
            && *for_ == of
        {
            return lines.clone();
        }
        let lines: Vec<Line> = match !self.searches() {
            true => {
                let work = checkout.and_then(|c| c.changes.as_ref());
                let work = work.iter().flat_map(|c| &c.work);
                let changed: HashMap<&str, How> = work.map(|f| (f.path.as_str(), f.how)).collect();
                let tree = self.trees.get(&of.0);
                let leaves = tree.map(|t| t.leaves(&changed)).unwrap_or_default();
                leaves.into_iter().map(Line::Leaf).collect()
            }
            false => {
                let names = self.found.names.iter().cloned().map(Line::Name);
                let hits = self.found.hits.iter().cloned().map(Line::Hit);
                let more = self.found.more.then_some(Line::More);
                names.chain(hits).chain(more).collect()
            }
        };
        let lines = Rc::new(lines);
        self.laid = Some((of, lines.clone()));
        lines
    }

    fn unsaved(&self, cx: &App) -> HashSet<String> {
        let Some(root) = &self.seen else {
            return HashSet::new();
        };
        self.unsaved_in(root, cx)
    }

    fn unsaved_in(&self, root: &str, cx: &App) -> HashSet<String> {
        let open = self.papers.values().map(|p| &p.read(cx).doc);
        let open = open.filter(|d| d.root == root && d.kind != Kind::Loading);
        // An open one knows better than what was written down.
        let (dirty, clean): (Vec<_>, Vec<_>) = open.partition(|d| d.dirty);
        let clean: HashSet<&str> = clean.iter().map(|d| d.path.as_str()).collect();
        let edits = self.edits.borrow();
        let left = edits.paths(root).filter(|p| !clean.contains(p));
        let dirty = dirty.iter().map(|d| d.path.as_str());
        let mut paths = left.chain(dirty).map(str::to_owned).collect();
        edits.closed_paths(root, self.model.read(cx), &mut paths);
        paths
    }

    fn line(
        &self,
        n: usize,
        line: &Line,
        unsaved: &HashSet<String>,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let searches = self.searches();
        let row = div()
            .id(("leaf", n))
            .debug_selector(|| format!("leaf-{n}"))
            .flex()
            .items_center()
            .gap(px(7.))
            .w_full()
            .h(px(ROW))
            .pl(px(8.))
            .pr(px(8.))
            .rounded(px(7.));
        let (path, is_folder) = match line {
            Line::More => {
                let words = tr::MORE_MATCHES.get();
                return row
                    .text_size(px(SMALL))
                    .text_color(look.dim)
                    .child(words)
                    .into_any_element();
            }
            Line::Leaf(leaf) => (&leaf.path, leaf.is_folder),
            Line::Name(path) => (path, false),
            Line::Hit(hit) => (&hit.path, false),
        };
        let open = self.paper().map(|p| p.read(cx).doc.path.clone());
        let on = match searches {
            true => n == self.at,
            false => open.as_ref().or(self.aim.as_ref()) == Some(path),
        };
        let root = self.seen.clone().unwrap_or_default();
        let whole = format!("{root}/{path}");
        let row = row
            .role(gpui::Role::TreeItem)
            .aria_label(match line {
                Line::Hit(hit) => format!("{path}:{}", hit.line),
                _ => path.to_owned(),
            })
            .aria_selected(on)
            .cursor_pointer()
            .when(on, |d| d.bg(look.selected))
            .when(self.wheel.still(), |d| d.hover(|s| s.bg(look.hover)));
        let row = match line {
            Line::More => row,
            Line::Hit(hit) => row
                .child(
                    div()
                        .flex_none()
                        .max_w(px(150.))
                        .truncate()
                        .text_color(look.muted)
                        .child(format!("{}:{}", file_name(&hit.path), hit.line)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(mono())
                        .text_size(px(feed::look::code_size()))
                        .child(hit.text.trim_start().to_owned()),
                ),
            Line::Leaf(_) | Line::Name(_) => {
                let (depth, unfolded, ignored, dot, how) = match line {
                    Line::Leaf(l) => (l.depth, l.open, l.ignored, l.dot, l.mark),
                    _ => (0, false, false, false, None),
                };
                let arrow = is_folder.then(|| {
                    let mark = match unfolded {
                        true => "chevron-down",
                        false => "chevron-right",
                    };
                    icon(mark, 12., look.dim)
                });
                let sign = how.map(|how| mark(how, look));
                let color = match (ignored, &sign) {
                    (true, _) => look.dim,
                    (_, Some((.., color))) => *color,
                    _ => look.text,
                };
                let about = if searches { parent(path) } else { "" };
                let edited = unsaved.contains(path).then(|| {
                    div()
                        .debug_selector(|| format!("unsaved-{n}"))
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(look.works)
                        .child(tr::NOT_SAVED.get())
                });
                let dot = dot.then(|| {
                    div()
                        .debug_selector(|| format!("dot-{n}"))
                        .flex_none()
                        .size(px(5.))
                        .rounded_full()
                        .bg(look.works)
                });
                let sign = sign.map(|(letter, words, color)| {
                    div()
                        .id(("mark", n))
                        .role(gpui::Role::Image)
                        .aria_label(words)
                        .debug_selector(|| format!("mark-{n}-{letter}"))
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(color)
                        .child(letter)
                        .when(self.wheel.still(), |d| {
                            d.tooltip(feed::says(words.to_owned()))
                        })
                });
                row.when(is_folder, |d| d.aria_expanded(unfolded))
                    .pl(px(8. + depth as f32 * 14.))
                    .when(!searches, |d| {
                        d.child(div().w(px(12.)).flex_none().children(arrow))
                    })
                    .child(icon(
                        if is_folder { "folder" } else { "file-text" },
                        13.,
                        look.dim,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(7.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(color)
                                    .when(on, |d| d.debug_selector(|| "leaf-on".into()))
                                    .child(file_name(path).to_owned()),
                            )
                            .when(!about.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.5))
                                        .text_color(look.dim)
                                        .child(about.to_owned()),
                                )
                            }),
                    )
                    .children(edited)
                    .children(dot)
                    .children(sign)
            }
        };
        let dragged = PathBuf::from(&whole);
        let drags = ExternalPaths([dragged.clone()].into_iter().collect());
        let pressed = line.clone();
        row.when(matches!(line, Line::Leaf(_)), |row| {
            row.child(self.manage_button(n, path.clone(), look, cx))
        })
            .on_drag(drags, |_, _, _, cx| cx.new(|_| Empty))
            .external_drag_payload(move |_: &ExternalPaths, _, _| {
                let files = FileDragPaths::new([(dragged.clone(), is_folder)]);
                Some(ExternalDragPayload::Files(files))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    let mut asset = menu::links::Asset::new(&whole);
                    asset.folder = is_folder;
                    asset.menu(&view.model, event.position, window, cx);
                }),
            )
            .on_click(cx.listener(move |view, _, window, cx| {
                view.take(&pressed, window, cx);
            }))
            .into_any_element()
    }

    /// Which checkout it is, to be changed for another one.
    fn title(&self, look: Look, cx: &mut Context<Self>) -> gpui::Div {
        let model = self.model.read(cx);
        let root = model.root().unwrap_or_default();
        let changes = model.checkout().and_then(|c| c.changes.as_ref());
        let group = model.members().is_some();
        let many = group || changes.is_some_and(|c| c.trees.len() > 1);
        let pick = if group {
            tr::GROUP_CHOOSE.get()
        } else {
            tr::CHOOSE_WORK_TREE.get()
        };
        let branch = changes.and_then(|c| c.branch.clone());
        let words =
            |words: String, color| div().min_w_0().truncate().text_color(color).child(words);
        let named = div()
            .id("tree-name")
            .debug_selector(|| "tree-name".into())
            .flex()
            .items_center()
            .min_w_0()
            .gap(px(7.))
            .h(px(28.))
            .px(px(7.))
            .rounded(px(7.))
            .child(words(name(&root).to_owned(), look.text))
            .children(branch.map(|b| words(b, look.dim)));
        let named = match many {
            false => named.into_any_element(),
            true => {
                let named = named
                    .role(gpui::Role::Button)
                    .aria_label(pick)
                    .aria_description(root.clone())
                    .cursor_pointer()
                    .hover(|s| s.bg(look.hover))
                    .child(icon("chevron-down", 12., look.dim))
                    .tooltip(feed::says(pick.into()));
                let lines = |m: &Model, _: &str| tree_lines(m).into();
                let under = menu::Side::Under;
                beside_button(
                    named,
                    "tree-name",
                    under,
                    Some(&self.focus),
                    &self.model,
                    lines,
                    cx,
                )
                .into_any_element()
            }
        };
        let send = self.paper().is_none();
        let send = send
            .then(|| send_button(&self.model, &self.focus, look, cx))
            .flatten();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(super::paper::HEAD))
            .pl(px(8.))
            .pr(px(10.))
            .child(named)
            .child(div().flex_1())
            .children(send)
    }

    fn browser(&mut self, look: Look, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let short = window.viewport_size().height < px(300.);
        let drafts = self.drafts(look, short, cx);
        if short && self.show_drafts {
            return div().size_full().flex().flex_col().children(drafts);
        }
        let lines = self.lines(cx);
        self.at = self.at.min(self.found.choices().saturating_sub(1));
        let title = self.title(look, cx);
        let field =
            div()
                .id("files-search")
                .debug_selector(|| "files-search".into())
                .key_context("FilesSearch")
                .on_action(cx.listener(|view, _: &DraftTab, window, cx| {
                    if view.seen.as_ref().is_some_and(|root| {
                        view.edits.borrow().has_closed(root, view.model.read(cx))
                    }) {
                        view.navigation.toggle.focus(window, cx);
                    } else {
                        cx.propagate();
                    }
                }))
                .on_action(cx.listener(|view, _: &Up, _, cx| view.step(-1, cx)))
                .on_action(cx.listener(|view, _: &Down, _, cx| view.step(1, cx)))
                .on_action(cx.listener(|view, _: &Take, window, cx| {
                    let line = view.lines(cx).get(view.at).cloned();
                    if let Some(line) = line.filter(|_| view.searches()) {
                        view.take(&line, window, cx);
                    }
                }))
                .on_action(cx.listener(|view, _: &EndSearch, window, cx| {
                    view.end_search(window, cx);
                    match view.paper() {
                        Some(_) => view.focus.focus(window, cx),
                        None => view.model.update(cx, |_, cx| cx.emit(Happened::Field)),
                    }
                }))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .h(px(30.))
                .mx(px(8.))
                .mb(px(6.))
                .px(px(8.))
                .rounded(px(7.))
                .bg(look.hover)
                .text_size(px(12.5))
                .child(icon("search", 13., look.dim))
                .child(div().flex_1().min_w_0().child(Input::new(&self.search)));
        let body = match lines.is_empty() {
            true => {
                let tree = self.seen.as_ref().and_then(|root| self.trees.get(root));
                let error = tree.and_then(|t| t.error.as_ref()).map(folder_error);
                let error_present = error.is_some();
                let read = tree.is_some_and(Tree::is_read);
                let searches = self.searches();
                let words = match () {
                    _ if searches && self.found.told == (true, true) => {
                        tr::NOTHING_FOUND.get().to_owned()
                    }
                    _ if searches => String::new(),
                    _ if error.is_some() => error.unwrap_or_default(),
                    _ if read => tr::FOLDER_IS_EMPTY.get().into(),
                    _ if self.is_slow => tr::LOADING.get().into(),
                    _ => String::new(),
                };
                empty(words, look)
                    .when(!searches && error_present, |d| {
                        d.debug_selector(|| "folder-error".into())
                    })
                    .when(!searches && !error_present && !read && self.is_slow, |d| {
                        d.debug_selector(|| "folder-loading".into())
                    })
            }
            false => {
                let unsaved = Rc::new(self.unsaved(cx));
                let sizes = Rc::new(vec![size(px(0.), px(ROW)); lines.len()]);
                let list = v_virtual_list(
                    cx.entity(),
                    "leaves",
                    sizes,
                    move |view: &mut Self, range, _, cx| {
                        let shown = lines.get(range.clone()).unwrap_or_default();
                        let shown = range.zip(shown);
                        let one = |(n, l): (usize, &Line)| view.line(n, l, &unsaved, look, cx);
                        shown.map(one).collect::<Vec<_>>()
                    },
                );
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .px(px(6.))
                    .when(self.wheel.still(), |d| {
                        d.debug_selector(|| "leaves-ready".into())
                    })
                    .on_scroll(
                        cx.listener(|view, _, _, cx| Wheel::turn(view, cx, |v| &mut v.wheel)),
                    )
                    .child(list.track_scroll(&self.list).size_full())
                    .child(over(Scrollbar::vertical(&self.list)))
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .when(!short || drafts.is_none(), |d| d.child(title))
            .child(field)
            .children(self.form(look, cx))
            .children(drafts)
            .child(body)
    }
}

/// A file and the pages it was opened from, one from another.
fn chain(paper: &Entity<Paper>, cx: &App) -> Vec<Entity<Paper>> {
    let next = |p: &Entity<Paper>| p.read(cx).via.clone();
    std::iter::successors(Some(paper.clone()), next).collect()
}

impl Render for FilesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _cost = feed::perf::sample("files", cx);
        let look = Look::of(cx);
        let noise = self.paper().and_then(|p| p.read(cx).noise());
        super::hush_all_but(noise.as_ref(), cx);
        let live = self.paper().and_then(|p| p.read(cx).live(cx));
        self.previews.look_at(live, window, cx);
        let model = self.model.read(cx);
        let room = crate::shell::room(model, window, look);
        let width = model.desk.kept.panel.width(self.paper().is_some(), room);
        let paper = self.paper().cloned();
        let view = div()
            .id("files")
            .debug_selector(|| "files".into())
            .key_context(
                if paper.as_ref().is_some_and(|p| p.read(cx).has_leaves(cx)) {
                    "Files Pdf"
                } else {
                    "Files"
                },
            )
            .size_full()
            .max_w(px(room.max(0.)))
            .text_size(px(13.))
            .text_color(look.text)
            .on_drop(|_: &ExternalPaths, _, _| {});
        if model.remote_machine().is_some() {
            let body = self
                .remote
                .show(&self.model, Tab::Files, window, cx)
                .unwrap_or_else(|| {
                    empty(tr::REMOTE_FILES_UNAVAILABLE.get().into(), look).into_any_element()
                });
            return view.debug_selector(|| "remote-files".into()).child(body);
        }
        if let Some(reason) = self.edits.borrow().unavailable() {
            let retry = self.edits.borrow().failed().then(|| {
                super::paper::draft_button(
                    "retry-file-drafts",
                    tr::TRY_AGAIN.get(),
                    true,
                    look,
                    &self.navigation.retry,
                    None,
                )
                .key_context("DraftRecovery")
                .on_action(cx.listener(|view, _: &LeaveDrafts, _, cx| {
                    view.model.update(cx, |_, cx| cx.emit(Happened::Field))
                }))
                .on_click(cx.listener(|view, _, _, cx| {
                    if view.edits.borrow().failed() {
                        view.model.update(cx, |m, cx| m.load_file_edits(cx));
                    }
                }))
            });
            return view.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .p(px(12.))
                    .gap(px(8.))
                    .child(
                        div()
                            .id("scan-failure")
                            .max_w_full()
                            .when(window.viewport_size().height < px(240.), |d| {
                                d.truncate().tooltip(feed::says(reason.clone()))
                            })
                            .child(reason),
                    )
                    .children(retry),
            );
        }
        if self.seen.is_none() {
            let words = tr::OPEN_THREAD_TO_SEE_ITS_FILES.get();
            return view.child(empty(words.into(), look));
        }
        let Some(paper) = paper else {
            return view.child(self.browser(look, window, cx));
        };
        let wide = width >= WIDE;
        let file = paper.update(cx, |paper, cx| {
            paper.draw(wide, if wide { width - NAMES } else { width }, window, cx)
        });
        let view = view
            .track_focus(&self.focus)
            .on_action(cx.listener(|view, _: &AllPages, _, cx| {
                if !view.turn_leaf(0, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|view, _: &EarlierPage, _, cx| {
                if !view.turn_leaf(-1, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|view, _: &LaterPage, _, cx| {
                if !view.turn_leaf(1, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|view, _: &super::live::LoadAgain, window, cx| {
                let taken = view
                    .paper()
                    .is_some_and(|paper| paper.update(cx, |p, cx| p.reload(window, cx)));
                if !taken {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|view, _: &gpui_base::input::Copy, window, cx| {
                let taken = view
                    .paper()
                    .is_some_and(|paper| paper.update(cx, |p, cx| p.copy_media(window, cx)));
                if !taken {
                    cx.propagate();
                }
            }));
        if !wide {
            return view.child(file);
        }
        view.flex()
            .child(div().flex_1().min_w_0().h_full().child(file))
            .child(
                div()
                    .w(px(NAMES))
                    .h_full()
                    .flex_none()
                    .border_l_1()
                    .border_color(look.border)
                    .child(self.browser(look, window, cx)),
            )
    }
}

#[gpui::test]
fn the_folder_reports_a_slow_read_only_after_three_hundred_milliseconds(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        gpui_base::init(cx);
        if std::env::var_os("HERDR_TEST_DARK").is_some() {
            Look::dark()
        } else {
            Look::light()
        }
        .install(cx);
    });
    let model = cx.new(|cx| Model::new(|_| 1, None, cx));
    let (view, cx) = cx.add_window_view(|window, cx| FilesView::new(model, window, cx));
    cx.run_until_parked();
    let start = |cx: &mut gpui::VisualTestContext, delay: u64| {
        view.update(cx, |view, cx| {
            let root = "shop".to_owned();
            view.seen = Some(root.clone());
            let serial = view.trees.begin(&root, &[String::new()]);
            let wait = cx.background_executor().timer(Duration::from_millis(delay));
            let read = cx.background_spawn(async move {
                wait.await;
                vec![(String::new(), Ok(vec![]))]
            });
            view.listing(root, serial, true, read, cx);
            cx.notify();
        });
        cx.run_until_parked();
    };
    let advance = |cx: &mut gpui::VisualTestContext, ms| {
        cx.executor().advance_clock(Duration::from_millis(ms));
        cx.run_until_parked();
        cx.debug_bounds("folder-loading").is_some()
    };
    start(cx, 420);
    assert!(!advance(cx, 299));
    assert!(advance(cx, 1));
    assert!(!advance(cx, 120));
    assert!(cx.debug_bounds("why").is_some());
    // An update keeps a list already received, even an empty one.
    start(cx, 400);
    assert!(!advance(cx, 399));
    assert!(!advance(cx, 1));
}
