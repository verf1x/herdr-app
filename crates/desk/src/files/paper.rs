//! One open file: read again while it is on the screen, edited, saved, and
//! commented on, as its text, as a page or as a picture.

mod merge;
mod recovery;

use super::doc::{Came, Doc, Kind};
use super::edits::{Edits, Offer};
use super::grid::{Grid, Sheet as TableSheet, sheets};
use super::leaves::Leaves;
use super::live::{Live, Previews, Said};
use super::noise::Noise;
use super::paint::{Inks, Paint};
use super::tree::parent;
use super::{foot, opening, why};
use crate::jot::{self, Jot, Jotted};
use crate::keys;
use crate::menu::links;
use crate::model::Model;
use crate::notes::{Note, Spot};
use crate::panel::Tab;
use crate::words::file_name;
use feed::button;
use feed::icons::{icon, spinner};
use feed::lang::book as tr;
use feed::look::{Look, SMALL, mono};
use feed::places::{Place, is_markdown, is_page, is_picture};
use feed::prints::{Print, Prints, Room, Seen};
use feed::{Feed, FeedEvent, PageMark, Picked, Sheet};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, Entity, EventEmitter, FocusHandle, FontWeight, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Subscription, Task,
    Window, canvas, div, img, point, px, size,
};
use gpui_base::ElementExt as _;
use gpui_base::input::{
    Editor, EditorState, InputEditorStyle, InputEvent, InputHighlighter, Rope, RopeExt, TabSize,
};
use papers::{Film, Found, Made, NotSaved, Pages, Stamp, Why};
use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// The line with the name of the file.
pub const HEAD: f32 = 42.;
/// The size of code, and its line.
fn code_line() -> f32 {
    feed::look::code_size() + 7.
}
/// After the last letter before the text is written down.
const REST: Duration = Duration::from_millis(700);
/// What takes longer to open says so.
const SLOW: Duration = Duration::from_millis(350);

pub enum Told {
    /// The disk has answered for the first time.
    Ready,
    Back,
    Drafts,
    /// Another file, and the lines in it.
    Open(Place),
    /// It has edits now, or has none any more.
    Edits,
    /// The comment is written: the keyboard is free.
    Written,
}

/// How the file is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Page,
    Picture,
    Text,
    Folder,
    /// What was made of it: a table, a document, pages, a sound.
    Made,
    /// It is itself: a page or a film.
    Live,
    /// Only words about it.
    Words,
}

/// What was made of the file, as it stands on the screen.
enum Drawn {
    Grid(Entity<Grid>),
    /// Of a document; it is in `page`.
    Page,
    Leaves(Entity<Leaves>),
    Picture(PathBuf),
    Noise(Entity<Noise>),
    Film(Film),
}

/// The same on its way from the background.
enum Ready {
    Tables(Vec<TableSheet>),
    Page(Sheet),
    Pages(Pages),
    Picture(PathBuf),
    Sound(Option<f64>),
    Film(Film),
}

/// The comment that is being written, and where over the text it stands.
struct Field {
    jot: Entity<Jot>,
    _hears: Subscription,
}

pub struct Paper {
    view: gpui::WeakEntity<super::FilesView>,
    model: Entity<Model>,
    edits: Rc<RefCell<Edits>>,
    /// Of the whole panel: while it is there the selected lines are seen.
    focus: FocusHandle,
    pub doc: Doc,
    choice: Option<Offer>,
    discard: Option<(Offer, u64)>,
    controls: recovery::Controls,
    /// The page whose link led here, and where “back” goes without one.
    pub via: Option<Entity<Paper>>,
    pub from: Option<Tab>,
    /// Its text is shown, though it can be drawn.
    as_text: bool,
    /// The text while there is no editor for it.
    text: String,
    editor: Option<(Entity<EditorState>, Subscription, Subscription)>,
    /// What the editor was dressed for.
    dark: Option<bool>,
    page: Option<(Entity<Feed>, Subscription)>,
    /// Moves on with the text; the page is drawn from the text of this number.
    turn: u64,
    drawn: Option<u64>,
    draws: Option<Task<()>>,
    /// Lines to be selected once there is an editor.
    goto: Option<(u32, u32)>,
    suffix: String,
    /// Pending only until the addressed Markdown page has been prepared.
    heading: Option<String>,
    selected: Range<usize>,
    merge: Option<merge::Comparison>,
    reads: bool,
    late: bool,
    keeps: Option<Task<()>>,
    field: Option<Field>,
    /// The cards over the text are open.
    cards: bool,
    /// Where the offer to comment on the selection stands.
    bubble: Option<Point<Pixels>>,
    /// The line under the pointer, from 0.
    hover: Option<usize>,
    place: Bounds<Pixels>,
    print: Option<Print>,
    zoom: feed::zoom::Zoom,
    /// Where the comments are in the text of this number.
    placed: Option<(u64, u64, Placed)>,
    drawn_of: Option<Drawn>,
    previews: Previews,
    live: Option<(gpui::WeakEntity<Live>, [Subscription; 2])>,
    /// The browser can't play this film.
    mute: bool,
    /// Of which version it was made, or why it was not.
    made: Option<(u64, Option<Why>)>,
    makes: Option<Task<()>>,
    /// It is not here for so long that it has to be said.
    slow: bool,
    /// Nobody was told that the file is open.
    awaited: bool,
}

type Placed = Rc<Vec<(Note, Spot)>>;

impl EventEmitter<Told> for Paper {}

/// Sheets are decoded entirely in memory. They need no extracted files and
/// opening one should not walk every cached document on disk.
fn preview_parts(
    all: PathBuf,
    path: &Path,
    stamp: papers::Stamp,
    kind: papers::Kind,
    edit: Option<&str>,
) -> io::Result<PathBuf> {
    if kind == papers::Kind::Sheet {
        Ok(all)
    } else {
        papers::parts_for(&all, path, stamp, edit)
    }
}

fn is_drawing(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".svg")
}

fn is_diagram(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    path.ends_with(".mmd") || path.ends_with(".mermaid")
}

/// How the lines of a text begin.
fn tabs(text: &str) -> TabSize {
    let hard_tabs = text.lines().any(|l| l.starts_with('\t'));
    let by = |n: usize| {
        let first = |l: &str| l.len() - l.trim_start_matches(' ').len() == n;
        text.lines().any(|l| first(l) && l.len() > n)
    };
    let tab_size = if hard_tabs || by(4) && !by(2) { 4 } else { 2 };
    TabSize {
        tab_size,
        hard_tabs,
    }
}

/// The lines a selection covers, from 1, and its words when they are a part of
/// one. A bare cursor means its line; one that ends where a line begins does not
/// take that line.
fn picked(text: &Rope, range: &Range<usize>) -> Picked {
    let from = text.offset_to_point(range.start).row;
    let mut to = text.offset_to_point(range.end).row;
    if to > from && range.end == text.line_start_offset(to) {
        to -= 1;
    }
    let words = (from == to && !range.is_empty()).then(|| {
        let words = text.slice(range.clone()).to_string();
        words.trim_end_matches(['\n', '\r']).to_owned()
    });
    Picked {
        from: from as u32 + 1,
        to: to as u32 + 1,
        words: words.filter(|w| !w.trim().is_empty()),
    }
}

fn quote(editor: Option<&Rope>, text: &str, picked: &Picked) -> String {
    if let Some(words) = &picked.words {
        return words.clone();
    }
    let rows = picked.from.saturating_sub(1) as usize..picked.to as usize;
    if let Some(editor) = editor {
        let end = rows.end.min(editor.lines_len());
        if rows.start >= end {
            return String::new();
        }
        let mut words = editor.slice_lines(rows.start..end).to_string();
        if words.ends_with('\r') {
            words.pop();
        }
        return if words.contains('\r') {
            words.replace("\r\n", "\n")
        } else {
            words
        };
    }
    let lines = text.lines().skip(rows.start).take(rows.len());
    lines.collect::<Vec<_>>().join("\n")
}

impl Paper {
    pub(super) fn new(
        view: gpui::WeakEntity<super::FilesView>,
        model: Entity<Model>,
        edits: Rc<RefCell<Edits>>,
        previews: Previews,
        focus: FocusHandle,
        (root, path): (&str, &str),
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        let prints = Prints::of(cx);
        cx.observe(&prints, |_, _, cx| cx.notify()).detach();
        Self {
            view,
            model,
            edits,
            focus,
            doc: Doc::new(root, path),
            choice: None,
            discard: None,
            controls: recovery::Controls::new(cx),
            via: None,
            from: None,
            as_text: false,
            text: String::new(),
            editor: None,
            dark: None,
            page: None,
            turn: 0,
            drawn: None,
            draws: None,
            goto: None,
            suffix: String::new(),
            heading: None,
            selected: 0..0,
            merge: None,
            reads: false,
            late: false,
            keeps: None,
            field: None,
            cards: false,
            bubble: None,
            hover: None,
            place: Bounds::default(),
            print: None,
            zoom: Default::default(),
            placed: None,
            drawn_of: None,
            previews,
            live: None,
            mute: false,
            made: None,
            makes: None,
            slow: false,
            awaited: true,
        }
    }

    fn preview_page(&self, cx: &App) -> bool {
        is_page(&self.doc.path) && !self.model.read(cx).desk.kept.disable_web_preview
    }

    fn form(&self, cx: &App) -> Form {
        let source = self.model.read(cx).desk.markdown_source();
        let path = &self.doc.path;
        match &self.doc.kind {
            Kind::Folder(_) => Form::Folder,
            Kind::Text if self.as_text => Form::Text,
            Kind::Text if is_markdown(path) && !source => Form::Page,
            Kind::Text | Kind::Other if is_drawing(path) => Form::Picture,
            Kind::Text if self.preview_page(cx) => Form::Live,
            Kind::Text if papers::look(&self.doc.full).is_some() => Form::Made,
            Kind::Text => Form::Text,
            Kind::Other if is_picture(path) => Form::Picture,
            Kind::Other if self.preview_page(cx) => Form::Live,
            Kind::Other => match papers::kind(&self.doc.full) {
                Some(papers::Kind::Video) if !self.mute => Form::Live,
                Some(_) => Form::Made,
                None => Form::Words,
            },
            _ => Form::Words,
        }
    }

    /// The text as it is on the screen.
    fn text(&self, cx: &App) -> String {
        match &self.editor {
            Some((editor, ..)) => editor.read(cx).text().to_string(),
            None => self.text.clone(),
        }
    }

    // Reading the draft for a quote should allocate only the requested lines.
    fn quote(&self, picked: &Picked, cx: &App) -> String {
        let editor = self
            .editor
            .as_ref()
            .map(|(editor, ..)| editor.read(cx).text());
        quote(editor, &self.text, picked)
    }

    /// Something in it would be lost with it.
    pub fn is_kept(&self) -> bool {
        self.doc.dirty
    }

    // The disk.

    /// Reads it again, whatever there is of it.
    pub fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reads {
            self.late = true;
            return;
        }
        (self.reads, self.late) = (true, false);
        let (path, had) = (self.doc.full.clone(), self.doc.revision());
        let source = self.model.read(cx).desk.markdown_source() || self.as_text;
        // Its page is made in the same go: it is what the person waits for.
        let draws = is_markdown(&self.doc.path) && !source;
        let read = cx.background_spawn(async move {
            let found = papers::read(&path, had.as_ref());
            let entries = match &found {
                Ok(Found::Folder) => papers::folder(&path, "").unwrap_or_default(),
                _ => vec![],
            };
            let sheet = match &found {
                Ok(Found::Text(text)) if draws => {
                    Some(super::timing::prepare(|| Sheet::new(&text.text)))
                }
                _ => None,
            };
            (found, entries, sheet, had)
        });
        cx.spawn_in(window, async move |paper, cx| {
            let (found, entries, sheet, had) = read.await;
            let _ = paper.update_in(cx, |paper, window, cx| {
                paper.reads = false;
                // A save or a choice between conflicting versions may have
                // finished while the previous file was being read.
                if paper.doc.revision() != had {
                    return paper.read(window, cx);
                }
                paper.came(found, sheet, window, cx);
                if let Kind::Folder(old) = &mut paper.doc.kind
                    && *old != entries
                {
                    *old = entries;
                    cx.notify();
                }
                match paper.form(cx) {
                    Form::Made => paper.make(window, cx),
                    Form::Live => paper.live_now(window, cx),
                    _ => paper.is_ready(cx),
                }
                if paper.late {
                    paper.read(window, cx);
                }
            });
        })
        .detach();
    }

    fn came(
        &mut self,
        found: io::Result<Found>,
        sheet: Option<Sheet>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let left = match self.doc.kind {
            Kind::Loading => self.edits.borrow().of(&self.doc.full).cloned(),
            _ => None,
        };
        let had = left.is_some();
        let came = self.doc.came(found, left);
        if had && !self.doc.dirty {
            self.jot(cx);
        }
        match came {
            Came::Nothing => return,
            Came::News => {}
            Came::Text(text) => {
                self.show(text, window, cx);
                if let Some(sheet) = sheet.filter(|_| !self.doc.dirty) {
                    self.turn_page(sheet, self.turn, window, cx);
                }
            }
        }
        cx.notify();
    }

    fn is_ready(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.awaited) {
            cx.emit(Told::Ready);
        }
    }

    /// Makes what is to be seen of the file as it is now. The last one stands
    /// until this one is ready.
    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.doc.full.clone();
        let Some(kind) = papers::kind(&path).or(papers::look(&path)) else {
            return;
        };
        let look = Look::of(cx);
        let mut of = DefaultHasher::new();
        self.doc.revision().hash(&mut of);
        self.doc.dirty.then_some(self.turn).hash(&mut of);
        let is_font = kind == papers::Kind::Font;
        is_font.then_some(look.dark).hash(&mut of);
        let of = of.finish();
        if self.makes.is_some() || self.made.as_ref().is_some_and(|m| m.0 == of) {
            return;
        }
        let Some(stamp) = self.doc.stamp else {
            return;
        };
        let all = self.parts(cx);
        // What is typed and not saved is seen, too.
        let text = self.doc.dirty.then(|| self.text(cx));
        let ink = gpui::Rgba::from(look.text);
        let ink = [ink.r, ink.g, ink.b].map(|c| format!("{:02x}", (c * 255.).round() as u8));
        let slots = crate::preview_slots(cx);
        let make = cx.background_spawn(async move {
            let _slot = slots.preparing().await;
            let parts = preview_parts(all, &path, stamp, kind, text.as_deref())?;
            if is_font {
                let ink = format!("#{}", ink.concat());
                return papers::specimen(&path, &ink, &parts).map(Ready::Picture);
            }
            super::timing::prepare(|| {
                Ok(match papers::make(&path, kind, text.as_deref(), &parts)? {
                    Made::Tables(tables) => Ready::Tables(sheets(tables)),
                    Made::Page(text) => Ready::Page(Sheet::new(&text)),
                    Made::Pages(pages) => Ready::Pages(pages),
                    Made::Picture(path) => Ready::Picture(path),
                    Made::Sound(seconds) => Ready::Sound(seconds),
                    Made::Film(film) => Ready::Film(film),
                })
            })
        });
        let slow = cx.spawn_in(window, async move |paper, cx| {
            cx.background_executor().timer(SLOW).await;
            let _ = paper.update(cx, |paper, cx| {
                paper.slow = true;
                paper.is_ready(cx);
                cx.notify();
            });
        });
        self.makes = Some(cx.spawn_in(window, async move |paper, cx| {
            let made = make.await;
            drop(slow);
            let _ = paper.update_in(cx, |paper, window, cx| {
                (paper.makes, paper.slow) = (None, false);
                match made {
                    Ok(ready) => {
                        paper.made = Some((of, None));
                        paper.put(ready, window, cx);
                    }
                    Err(why) => {
                        // A failed refresh has no active document to handle a
                        // shortcut or keep its renderer and decoded pages alive.
                        paper.drawn_of = None;
                        paper.made = Some((of, Some(why)));
                    }
                }
                paper.is_ready(cx);
                cx.notify();
            });
        }));
    }

    /// A newer one takes the place of the one before where that stood.
    fn put(&mut self, ready: Ready, window: &mut Window, cx: &mut Context<Self>) {
        let is_list = papers::kind(&self.doc.full) == Some(papers::Kind::Archive);
        self.drawn_of = Some(match (ready, self.drawn_of.take()) {
            (Ready::Tables(sheets), Some(Drawn::Grid(grid))) => {
                grid.update(cx, |grid, cx| grid.take(sheets, cx));
                Drawn::Grid(grid)
            }
            (Ready::Tables(sheets), _) => Drawn::Grid(cx.new(|_| Grid::new(sheets, is_list))),
            (Ready::Pages(pages), Some(Drawn::Leaves(leaves))) => {
                leaves.update(cx, |leaves, cx| leaves.take(pages, cx));
                Drawn::Leaves(leaves)
            }
            (Ready::Pages(pages), _) => Drawn::Leaves(cx.new(|cx| {
                Leaves::new(
                    pages,
                    self.doc.full.clone(),
                    self.model.clone(),
                    self.focus.clone(),
                    cx,
                )
            })),
            (Ready::Sound(long), Some(Drawn::Noise(noise))) => {
                noise.update(cx, |noise, cx| noise.take(long, cx));
                Drawn::Noise(noise)
            }
            (Ready::Sound(long), _) => {
                let path = self.doc.full.clone();
                Drawn::Noise(cx.new(|_| Noise::new(path, long)))
            }
            (Ready::Page(sheet), _) => {
                self.turn_page(sheet, self.turn, window, cx);
                Drawn::Page
            }
            (Ready::Picture(path), _) => Drawn::Picture(path),
            (Ready::Film(film), _) => Drawn::Film(film),
        });
    }

    /// The sound that may go on while this file is on the screen.
    pub fn noise(&self) -> Option<gpui::WeakEntity<Noise>> {
        match &self.drawn_of {
            Some(Drawn::Noise(noise)) => Some(noise.downgrade()),
            _ => None,
        }
    }

    /// The page that may go on while it is on the screen.
    pub fn live(&self, cx: &App) -> Option<gpui::WeakEntity<Live>> {
        let live = self.live.as_ref().filter(|_| self.form(cx) == Form::Live);
        live.map(|l| l.0.clone())
    }

    fn page_view(&self) -> Option<Entity<Live>> {
        self.live.as_ref()?.0.upgrade()
    }

    /// The source can still be in the history after its view has been
    /// evicted. Keep the current document until the page can be shown.
    pub fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.doc.kind == Kind::Loading {
            return true;
        }
        if self.form(cx) != Form::Live {
            return false;
        }
        self.live_now(window, cx);
        self.awaited = !self.page_view().is_some_and(|page| page.read(cx).ready());
        self.awaited
    }

    fn live_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let live = self.page_view();
        let live = live.unwrap_or_else(|| {
            let (path, root) = (self.doc.full.clone(), PathBuf::from(&self.doc.root));
            let film = (papers::kind(&path) == Some(papers::Kind::Video)).then(|| self.parts(cx));
            let live = self.previews.page(path, root, film, cx);
            let hears = cx.subscribe_in(&live, window, |paper, _, said, window, cx| match said {
                Said::Ready => paper.is_ready(cx),
                Said::Menu(hit, at) => {
                    links::page(&paper.model, paper.asset(cx), hit, *at, window, cx)
                }
                Said::Open(place) => cx.emit(Told::Open(place.clone())),
                Said::Download { path, suggested } => {
                    let root = Path::new(&paper.doc.root);
                    let root = if paper.doc.full.starts_with(root) {
                        root
                    } else {
                        paper.doc.full.parent().unwrap_or(&paper.doc.full)
                    };
                    paper.model.update(cx, |_, cx| {
                        links::download(root.to_owned(), path.clone(), suggested.clone(), cx)
                    });
                }
                Said::Saved(path) => paper
                    .model
                    .update(cx, |m, cx| links::saved(path.clone(), m, cx)),
                Said::Browser => {
                    let action = paper.asset(cx).action(links::Verb::Browser);
                    paper
                        .model
                        .update(cx, |model, cx| action.run(model, window, cx));
                }
                Said::Mute => {
                    (paper.mute, paper.live) = (true, None);
                    paper.make(window, cx);
                    cx.notify();
                }
            });
            // Its title stands in the line over it.
            let sees = cx.observe(&live, |_, _, cx| cx.notify());
            self.live = Some((live.downgrade(), [hears, sees]));
            cx.notify();
            live
        });
        let version = self.doc.revision();
        let ready = live.update(cx, |live, cx| {
            live.of(version, &self.suffix, window, cx);
            live.ready()
        });
        if ready {
            self.is_ready(cx);
        }
    }

    /// Where what is made of files lies.
    fn parts(&self, cx: &mut App) -> PathBuf {
        match self.model.read(cx).home_folder() {
            Some(home) => home.join("view"),
            None => crate::preview_slots(cx).temporary().to_owned(),
        }
    }

    /// Another text in place of the one before.
    fn show(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.turn += 1;
        let Some((editor, ..)) = &self.editor else {
            self.text = text;
            return;
        };
        let fixed = self.doc.is_fixed();
        editor.update(cx, |editor, cx| {
            let (at, scroll) = (editor.selected_range(), editor.scroll_offset());
            editor.set_tab_size(tabs(&text), cx);
            editor.set_value(text, window, cx);
            editor.set_readonly(fixed, cx);
            let end = editor.text().len();
            if at.end > 0 {
                editor.set_selected_range(at.start.min(end)..at.end.min(end), cx);
            }
            editor.set_scroll_offset(scroll, cx);
        });
    }

    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((editor, ..)) = &self.editor else {
            return;
        };
        let was = self.doc.dirty;
        let same = *editor.read(cx).text() == *self.doc.saved.as_str();
        self.turn += 1;
        self.bubble = None;
        if let Some(text) = self.doc.typed(same) {
            self.show(text, window, cx);
        }
        if self.doc.dirty {
            self.keeps = Some(cx.spawn(async move |paper, cx| {
                cx.background_executor().timer(REST).await;
                let _ = paper.update(cx, |paper, cx| paper.jot(cx));
            }));
        } else if was {
            // A second window can review the file as soon as Undo returns.
            self.jot(cx);
        }
        if was != self.doc.dirty {
            cx.emit(Told::Edits);
        }
        cx.notify();
    }

    /// Writes down what is not saved.
    fn jot(&mut self, cx: &mut Context<Self>) {
        self.keeps = None;
        if let Some(disk) = self.put_edit(cx) {
            cx.background_spawn(async move { disk.write() }).detach();
        }
    }

    pub fn put_edit(&self, cx: &App) -> Option<super::edits::Disk> {
        // An existing edit is recovered only after the first read completes.
        if self.doc.kind == Kind::Loading {
            return None;
        }
        let edit = self.doc.dirty.then(|| self.doc.edit(self.text(cx)));
        self.edits.borrow_mut().put(&self.doc.full, edit.flatten())
    }

    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(over) = self.doc.start_save() else {
            return;
        };
        let (path, text) = (self.doc.full.clone(), self.text(cx));
        let edits = self.edits.clone();
        let save = cx.background_spawn(async move {
            let done = papers::save(&path, &text, over.as_deref());
            (path, over, text, done)
        });
        cx.spawn_in(window, async move |paper, cx| {
            let (path, over, text, done) = save.await;
            // The window may have closed and flushed its draft while the
            // write was in flight. Its editor can no longer run saved().
            if done.is_ok()
                && let Some(disk) = edits.borrow_mut().saved(&path, over.as_deref(), &text)
            {
                cx.background_executor()
                    .spawn(async move { disk.write() })
                    .detach();
            }
            let _ = paper.update_in(cx, |paper, window, cx| {
                paper.saved(text, done, window, cx);
            });
        })
        .detach();
    }

    fn saved(
        &mut self,
        text: String,
        done: Result<(String, Stamp), NotSaved>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc.end_save(text, done) {
            // Somebody was there first: the bar over the text asks what to do.
            return self.read(window, cx);
        }
        let same = match &self.editor {
            Some((editor, ..)) => *editor.read(cx).text() == *self.doc.saved.as_str(),
            None => self.text == self.doc.saved,
        };
        if self.doc.failed.is_none() {
            self.doc.typed(same);
        }
        self.jot(cx);
        cx.emit(Told::Edits);
        cx.notify();
    }

    /// Which of two texts stays.
    fn choose(&mut self, mine: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.doc.choose(mine) {
            Some(text) => {
                self.show(text, window, cx);
                self.jot(cx);
                cx.emit(Told::Edits);
            }
            None => self.save(window, cx),
        }
        cx.notify();
    }

    fn give_up(&mut self, cx: &mut Context<Self>) {
        self.doc.give_up();
        self.jot(cx);
        cx.emit(Told::Back);
    }

    // How it is shown.

    fn draw_as(&mut self, drawn: bool, cx: &mut Context<Self>) {
        self.merge = None;
        self.leave(cx);
        (self.bubble, self.hover, self.cards) = (None, None, false);
        self.as_text = !drawn && !is_markdown(&self.doc.path);
        if is_markdown(&self.doc.path) {
            // Keep the scope of the preference that selected this view.
            self.model
                .update(cx, |model, cx| model.show_markdown(drawn, cx));
        }
        cx.notify();
    }

    /// Lines of the text to be shown. None: the file as it is best.
    pub fn go_to(&mut self, place: &Place, window: &mut Window, cx: &mut Context<Self>) {
        let lines = place.lines();
        (self.bubble, self.hover, self.cards) = (None, None, false);
        self.suffix.clone_from(&place.suffix);
        // A line is a place in the source, a page has none.
        (self.goto, self.as_text) = (lines, lines.is_some());
        self.heading = self
            .suffix
            .split_once('#')
            .filter(|(_, name)| lines.is_none() && !name.is_empty() && is_markdown(&self.doc.path))
            .map(|(_, name)| name.to_owned());
        self.reveal_heading(cx);
        self.reveal(window, cx);
        cx.notify();
    }

    fn reveal_heading(&mut self, cx: &mut Context<Self>) {
        if self.drawn == Some(self.turn)
            && let Some((page, _)) = &self.page
            && let Some(name) = self.heading.take()
        {
            page.update(cx, |page, cx| page.turn_to_part(&name, cx));
        }
    }

    fn reveal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Kind::Text, Some((from, to))) = (&self.doc.kind, self.goto) else {
            return;
        };
        self.goto = None;
        let editor = self.editor(window, cx);
        editor.update(cx, |editor, cx| {
            let text = editor.text();
            let last = text.lines_len().saturating_sub(1);
            let row = |line: u32| (line.max(1) as usize - 1).min(last);
            let range = text.line_start_offset(row(from))..text.line_end_offset(row(to));
            let height = f32::from(editor.line_height().unwrap_or(px(code_line())));
            // The lines around it are of use too: it stands under the upper third.
            let above = row(from) as f32 * height - f32::from(self.place.size.height) / 3.;
            editor.set_selected_range(range, cx);
            if from as usize > 1 {
                editor.set_scroll_offset(point(px(0.), px(-above.max(0.))), cx);
            }
        });
    }

    fn editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<EditorState> {
        if let Some((editor, ..)) = &self.editor {
            return editor.clone();
        }
        let text = std::mem::take(&mut self.text);
        let (path, fixed) = (self.doc.path.clone(), self.doc.is_fixed());
        let focus = self.focus.clone();
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language(path.clone())
                .tab_size(tabs(&text))
                .soft_wrap(is_markdown(&path))
                .folding(false)
                .indent_guides(false)
                .searchable(false);
            let paint = |path: &str| {
                let paint = Paint::new(path)?;
                Some(Box::new(paint) as Box<dyn InputHighlighter>)
            };
            editor.set_highlighter_factory(Rc::new(paint), cx);
            editor.set_selection_focus(Some(focus), cx);
            editor.set_active_line_only_when_focused(true, window, cx);
            editor.set_value(text, window, cx);
            editor.set_readonly(fixed, cx);
            editor
        });
        let hears = cx.subscribe_in(&editor, window, |paper, _, event, window, cx| {
            if let InputEvent::Change = event {
                paper.typed(window, cx);
            }
        });
        let sees = cx.observe(&editor, |paper, editor, cx| {
            let at = editor.read(cx).selected_range();
            // What stands over the lines goes with them.
            let moves = paper.field.is_some() || paper.hover.is_some();
            if at != paper.selected || moves {
                paper.selected = at;
                cx.notify();
            }
        });
        self.editor = Some((editor.clone(), hears, sees));
        self.dark = None;
        editor
    }

    fn at(&self) -> u64 {
        let mut hash = DefaultHasher::new();
        self.doc.revision().hash(&mut hash);
        hash.finish() >> 1
    }

    fn turn_page(&mut self, sheet: Sheet, turn: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.drawn = Some(turn);
        let at = self.at();
        if let Some((page, _)) = &self.page {
            page.update(cx, |page, cx| page.turn_page(sheet, at, cx));
            self.reveal_heading(cx);
            return;
        }
        let folder = self.doc.full.parent().unwrap_or(&self.doc.full);
        let folder = folder.to_string_lossy().into_owned();
        let root = self.doc.root.clone();
        let view = if matches!(self.form(cx), Form::Made) {
            Feed::document
        } else {
            Feed::page
        };
        let page = cx.new(|cx| view(sheet, (&folder, &root), at, cx));
        let hears = cx.subscribe_in(&page, window, |paper, _, event, window, cx| match event {
            FeedEvent::Link(url) => cx.open_url(url),
            FeedEvent::Picture(path, action) => {
                links::image_action(&paper.model, path, *action, window, cx)
            }
            FeedEvent::LinkMenu(at, target, link) => links::link(
                &paper.model,
                target,
                *at,
                Some(Tab::Files),
                link.clone(),
                window,
                cx,
            ),
            FeedEvent::Open(place) => cx.emit(Told::Open(place.clone())),
            // A document has no lines of a text to write about.
            FeedEvent::Selected(_) | FeedEvent::Note(_) if matches!(paper.form(cx), Form::Made) => {
            }
            FeedEvent::Selected(place) => {
                let origin = paper.place.origin;
                paper.bubble = place.filter(|_| paper.field.is_none()).map(|p| p - origin);
                cx.notify();
            }
            FeedEvent::Note(picked) => paper.comment(picked.clone(), window, cx),
            _ => {}
        });
        self.page = Some((page, hears));
        self.reveal_heading(cx);
    }

    /// Makes the page of the text that is here now.
    fn draw_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drawn == Some(self.turn) || self.draws.is_some() {
            return;
        }
        let (text, turn) = (self.text(cx), self.turn);
        let draw = cx.background_spawn(async move { Sheet::new(&text) });
        self.draws = Some(cx.spawn_in(window, async move |paper, cx| {
            let sheet = draw.await;
            let _ = paper.update_in(cx, |paper, window, cx| {
                paper.draws = None;
                paper.turn_page(sheet, turn, window, cx);
                cx.notify();
            });
        }));
    }
}

/// Comments.
impl Paper {
    /// What a comment would be about: the words selected on a page; in the text
    /// the line of the cursor will do.
    fn about(&self, cx: &App) -> Option<Picked> {
        match (self.form(cx), &self.editor, &self.page) {
            (Form::Page, _, Some((page, _))) => page.read(cx).picked(),
            (Form::Text, Some((editor, ..)), _) => {
                let editor = editor.read(cx);
                Some(picked(editor.text(), &editor.selected_range()))
            }
            _ => None,
        }
    }

    /// The key for it was pressed.
    pub fn comment_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(about) = self.about(cx) {
            self.comment(about, window, cx);
        }
    }

    fn comment(&mut self, about: Picked, window: &mut Window, cx: &mut Context<Self>) {
        let mut note = Note {
            root: self.doc.root.clone(),
            path: self.doc.path.clone(),
            from: about.from,
            to: about.to,
            quote: self.quote(&about, cx),
            ..Note::default()
        };
        // Words that are not added yet go along to the new place.
        if let Some(field) = &self.field {
            let was = &field.jot.read(cx).note;
            if was.id.is_empty() {
                note.text = was.text.clone();
                self.model
                    .update(cx, |model, cx| model.leave_note(note.clone(), cx));
            }
        }
        // The note now owns these words. Leave the links underneath
        // clickable once the field closes.
        if self.form(cx) == Form::Page
            && self
                .page
                .as_ref()
                .is_some_and(|(page, _)| page.read(cx).picked().is_some())
        {
            gpui_base::TextSelection::clear(window, cx);
        }
        self.write(note, window, cx);
    }

    fn write(&mut self, note: Note, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(cx);
        self.open_field(note, window, cx);
        if let Some(field) = &self.field {
            field.jot.update(cx, |jot, cx| jot.focus(window, cx));
        }
    }

    fn open_field(&mut self, note: Note, window: &mut Window, cx: &mut Context<Self>) {
        (self.bubble, self.hover) = (None, None);
        if let Some((page, _)) = &self.page {
            page.update(cx, |page, _| page.unpick());
        }
        let model = self.model.clone();
        let jot = cx.new(|cx| Jot::new(model, note, window, cx));
        let hears = cx.subscribe_in(&jot, window, |paper, _, event, _, cx| {
            if !matches!(event, Jotted::Changed) {
                paper.field = None;
                cx.emit(Told::Written);
            }
            cx.notify();
        });
        self.field = Some(Field { jot, _hears: hears });
        cx.notify();
    }

    /// Its words are kept already; one that changes an old comment is done with it.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.discard = None;
        self.choice = None;
        self.controls.pending = false;
        self.merge = None;
        let Some(field) = self.field.take() else {
            return;
        };
        let note = field.jot.read(cx).note.clone();
        if !note.id.is_empty() {
            self.model.update(cx, |model, cx| {
                let all = &model.desk.kept.notes.all;
                let same = all.iter().any(|n| n.id == note.id && n.text == note.text);
                model.forget_begun(&note, cx);
                if !same {
                    model.put_note(note, cx);
                }
            });
        }
        cx.notify();
    }

    /// One that was begun before comes back with its file, without the keyboard.
    pub fn resume(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.field.is_some() || self.doc.kind != Kind::Text {
            return;
        }
        let notes = &self.model.read(cx).desk.kept.notes;
        let begun = notes.begun(&self.doc.root, &self.doc.path);
        if let Some(note) = begun.filter(|n| !n.old).cloned() {
            self.open_field(note, window, cx);
        }
    }

    /// The comments on the file with the lines they are on now.
    fn placed(&mut self, cx: &App) -> Placed {
        let model = self.model.read(cx);
        let (turn, stamp) = (self.turn, model.notes_stamp);
        if let Some((a, b, placed)) = &self.placed
            && (*a, *b) == (turn, stamp)
        {
            return placed.clone();
        }
        let notes = model.desk.kept.notes.all.iter();
        let mine = |n: &&Note| n.root == self.doc.root && n.path == self.doc.path && !n.old;
        let notes: Vec<Note> = notes.filter(mine).cloned().collect();
        let text = match notes.is_empty() {
            true => String::new(),
            false => self.text(cx),
        };
        let mut all: Vec<_> = notes
            .into_iter()
            .map(|note| {
                let spot = note.locate(&text);
                (note, spot)
            })
            .collect();
        all.sort_by_key(|(_, spot)| spot.from);
        let placed: Placed = Rc::new(all);
        self.placed = Some((turn, stamp, placed.clone()));
        placed
    }

    /// The comment that is being written now, if it is a new one or one of the cards.
    fn written(&self, id: &str, cx: &App) -> Option<Entity<Jot>> {
        let field = self.field.as_ref()?;
        (field.jot.read(cx).note.id == id).then(|| field.jot.clone())
    }

    fn card(
        &self,
        n: usize,
        (note, spot): &(Note, Spot),
        named: bool,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(jot) = self.written(&note.id, cx) {
            return jot.into_any_element();
        }
        let (paper, model) = (cx.entity(), self.model.clone());
        let (edited, id) = (note.clone(), note.id.clone());
        let edit = move |window: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            let note = edited.clone();
            paper.update(cx, |paper, cx| paper.write(note, window, cx));
        };
        let remove = move |_: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            model.update(cx, |model, cx| model.remove_note(&id, cx));
        };
        let card = jot::card(n, note, *spot, named, look, edit, remove);
        let (lines, lost) = ((spot.from, spot.to), spot.lost);
        card.when(named, |d| {
            d.cursor_pointer()
                .on_click(cx.listener(move |paper, _, window, cx| {
                    paper.cards = false;
                    if !lost {
                        paper.goto = Some(lines);
                        paper.reveal(window, cx);
                    }
                    cx.notify();
                }))
        })
        .into_any_element()
    }

    /// What stands under a part of the page: the comments whose last line is in it.
    fn under(&mut self, lines: Range<u32>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let look = Look::of(cx);
        let placed = self.placed(cx);
        let here = placed.iter().enumerate();
        let here = here.filter(|(_, (_, spot))| lines.contains(&spot.to));
        let mut all: Vec<_> = here
            .map(|(n, p)| self.card(n, p, false, look, cx))
            .collect();
        let field = self.field.as_ref().map(|f| f.jot.clone());
        let new = field.filter(|jot| {
            let note = &jot.read(cx).note;
            note.id.is_empty() && lines.contains(&note.to)
        });
        all.extend(new.map(|jot| jot.into_any_element()));
        all
    }

    /// Whole lines are marked only while the comment is written: later its card
    /// shows where it belongs.
    fn marks(&mut self, cx: &App) -> Vec<PageMark> {
        let now = self.field.as_ref().map(|f| &f.jot.read(cx).note);
        let now = now.map(|note| (note.clone(), note.spot()));
        let placed = self.placed(cx);
        let waits = placed.iter().filter(|(n, spot)| n.waits() && !spot.lost);
        let waits = waits.filter(|(n, spot)| {
            // The quote of whole lines says nothing the card does not.
            if spot.from != spot.to {
                return false;
            }
            let whole = self.quote(
                &Picked {
                    from: spot.from,
                    to: spot.to,
                    words: None,
                },
                cx,
            );
            n.quote != whole
        });
        let waits = waits.cloned();
        let mark = |(note, spot): (Note, Spot)| PageMark {
            from: spot.from,
            to: spot.to,
            words: (spot.from == spot.to).then_some(note.quote),
        };
        waits.chain(now).map(mark).collect()
    }
}

/// What is drawn.
impl Paper {
    fn bar(words: String, look: Look, buttons: Vec<AnyElement>) -> gpui::Div {
        div()
            .debug_selector(|| "paper-bar".into())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .min_h(px(38.))
            .mx(px(8.))
            .mb(px(6.))
            .pl(px(12.))
            .pr(px(6.))
            .py(px(5.))
            .rounded(px(9.))
            .bg(look.raised)
            .text_size(px(12.5))
            .child(div().flex_1().min_w_0().child(words))
            .children(buttons)
    }

    /// What has to be decided, or known, before the text is worked on.
    fn bars(&self, form: Form, look: Look, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        let doc = &self.doc;
        let mut out = vec![];
        if doc.newer.is_some() {
            let theirs = act("take-theirs", tr::TAKE_ONE_ON_DISK.get(), false, look)
                .on_click(cx.listener(|paper, _, window, cx| paper.choose(false, window, cx)));
            let mine = act("keep-mine", tr::KEEP_MINE.get(), true, look)
                .on_click(cx.listener(|paper, _, window, cx| paper.choose(true, window, cx)));
            let words = tr::FILE_CHANGED_ON_DISK_WHILE_YOU.get();
            let buttons = vec![theirs.into_any_element(), mine.into_any_element()];
            out.push(Self::bar(words.into(), look, buttons));
        }
        if doc.gone && doc.kind == Kind::Text {
            let drop = doc.dirty.then(|| {
                act("give-up", tr::DISCARD_EDITS.get(), false, look)
                    .on_click(cx.listener(|paper, _, _, cx| paper.give_up(cx)))
                    .into_any_element()
            });
            let again = act("make-again", tr::CREATE_IT_AGAIN.get(), true, look)
                .on_click(cx.listener(|paper, _, window, cx| paper.save(window, cx)));
            let words = tr::FILE_IS_NO_LONGER_ON_DISK.get();
            let buttons = drop.into_iter().chain([again.into_any_element()]);
            out.push(Self::bar(words.into(), look, buttons.collect()));
        }
        let warning = if doc.replaced {
            Some(tr::FILE_REPLACED_NOT_TEXT.get())
        } else {
            doc.failed.as_deref()
        };
        if let Some(warning) = warning {
            let copy = act("copy-edits", tr::COPY.get(), false, look)
                .aria_label(tr::COPY_FILE_CONTENTS.get())
                .on_click(cx.listener(|paper, _, _, cx| {
                    let text = paper.text(cx);
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    paper
                        .model
                        .update(cx, |m, cx| m.say(tr::COPIED.get().into(), cx));
                }));
            out.push(Self::bar(
                warning.into(),
                look,
                vec![copy.into_any_element()],
            ));
        }
        if form == Form::Text && doc.is_part {
            let size = (doc.size as f64 / 1_048_576.).round();
            let words = tr::THIS_IS_BEGINNING_OF_FILE_FIRST.get();
            let words = format!("{words} {size} {}", tr::MB.get());
            out.push(Self::bar(words, look, vec![]));
        } else if let Some(letters) = doc.letters.filter(|_| form == Form::Text) {
            let words = tr::READ_ONLY_ENCODING.with(letters);
            out.push(Self::bar(words, look, vec![]));
        }
        out
    }

    fn head(
        &mut self,
        form: Form,
        wide: bool,
        width: f32,
        look: Look,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let goes_back = !wide || self.from.is_some() || self.via.is_some();
        let back = goes_back.then(|| {
            let words = match (&self.via, self.from) {
                (Some(via), _) => {
                    let name = file_name(&via.read(cx).doc.path).to_owned();
                    format!("{}: {name}", tr::BACK.get())
                }
                (_, Some(_)) => tr::BACK_TO_CHANGES.get().into(),
                _ => tr::BACK_TO_FILES.get().into(),
            };
            button("paper-back".into(), "chevron-left", &words, look)
                .debug_selector(|| "paper-back".into())
                .on_click(cx.listener(|_, _, _, cx| cx.emit(Told::Back)))
        });
        let placed = self.placed(cx);
        let cards = form == Form::Text && !placed.is_empty();
        let cards = cards.then(|| {
            div()
                .id("paper-cards")
                .role(gpui::Role::Button)
                .aria_label(tr::COMMENTS_ON_FILE.get())
                .aria_expanded(self.cards)
                .debug_selector(|| "paper-cards".into())
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .h(px(24.))
                .px(px(6.))
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(SMALL))
                .text_color(look.works)
                .when(self.cards, |d| d.bg(look.selected))
                .hover(|s| s.bg(look.hover))
                .tooltip(feed::says(tr::COMMENTS_ON_FILE.get().into()))
                .on_click(cx.listener(|paper, _, _, cx| {
                    paper.bubble = None;
                    paper.cards ^= true;
                    cx.notify();
                }))
                .child(icon("message-square", 13., look.works))
                .child(placed.len().to_string())
        });
        let about = self
            .about(cx)
            .filter(|_| cards.is_none() && self.field.is_none());
        let comment = about.map(|about| {
            let note = Note {
                from: about.from,
                to: about.to,
                ..Note::default()
            };
            let words = format!(
                "{}: {}",
                tr::COMMENT_VERB.get(),
                note.lines(note.spot()).to_lowercase()
            );
            button(
                "paper-comment".into(),
                "message-square",
                &keys::tip(&words, "comment"),
                look,
            )
            .debug_selector(|| "paper-comment".into())
            .on_click(cx.listener(|paper, _, window, cx| paper.comment_here(window, cx)))
        });
        let views = self.views(form, look, cx);
        let send = crate::changes::send_button(&self.model, &self.focus, look, cx);
        let room = width
            - 122.
            - if views.is_some() { 90. } else { 0. }
            - if self.doc.dirty { 96. } else { 0. }
            - if cards.is_some() || comment.is_some() {
                44.
            } else {
                0.
            }
            - if send.is_some() { 95. } else { 0. };
        let tools = (!self.doc.gone && !matches!(self.doc.kind, Kind::Loading | Kind::Gone))
            .then(|| self.tools(room, form == Form::Live, look, cx));
        let save = (self.doc.dirty && !self.doc.gone && !self.doc.replaced).then(|| {
            let words = keys::tip(tr::SAVE.get(), "save");
            act("paper-save", &words, self.doc.newer.is_none(), look)
                .on_click(cx.listener(|paper, _, window, cx| paper.save(window, cx)))
        });
        let name = file_name(&self.doc.path).to_owned();
        let live = self.page_view().filter(|_| form == Form::Live);
        let (title, loads) = live.map_or((String::new(), false), |live| {
            let live = live.read(cx);
            (live.title.clone(), live.loads)
        });
        let about = match title.is_empty() {
            true => parent(&self.doc.path).to_owned(),
            false => title,
        };
        let whole: SharedString = self.doc.full.to_string_lossy().into_owned().into();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(HEAD))
            .pl(px(if goes_back { 8. } else { 14. }))
            .pr(px(10.))
            .children(back)
            .child(
                div()
                    .id("paper-name")
                    .debug_selector(|| "paper-name".into())
                    .when(
                        !self.doc.gone && !matches!(self.doc.kind, Kind::Gone | Kind::Loading),
                        |title| {
                            let path = self.doc.full.clone();
                            let folder = matches!(self.doc.kind, Kind::Folder(_));
                            let files = gpui::ExternalPaths([path.clone()].into_iter().collect());
                            title
                                .on_drag(files, |_, _, _, cx| cx.new(|_| gpui::Empty))
                                .external_drag_payload(move |_: &gpui::ExternalPaths, _, _| {
                                    let files = gpui::FileDragPaths::new([(path.clone(), folder)]);
                                    Some(gpui::ExternalDragPayload::Files(files))
                                })
                        },
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|paper, event: &MouseDownEvent, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            paper
                                .asset(cx)
                                .menu(&paper.model, event.position, window, cx);
                        }),
                    )
                    .flex()
                    .flex_1()
                    .items_center()
                    .min_w_0()
                    .gap(px(8.))
                    .tooltip(feed::says(whole.to_string()))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(name),
                    )
                    .children(loads.then(|| {
                        div()
                            .debug_selector(|| "paper-loading".into())
                            .flex_none()
                            .child(spinner(11., look.dim))
                    }))
                    .child(
                        div()
                            .debug_selector(|| format!("about: {about}"))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(SMALL))
                            .text_color(look.dim)
                            .child(about),
                    ),
            )
            .children(cards)
            .children(comment)
            .children(views)
            .children(tools)
            .children(save)
            .children(send)
    }

    fn tools(&self, room: f32, live: bool, look: Look, cx: &mut Context<Self>) -> gpui::Div {
        let folder = matches!(self.doc.kind, Kind::Folder(_));
        let actions = links::quick(&self.doc.path, folder, room, live);
        let buttons = actions.into_iter().enumerate().map(|(i, verb)| {
            let id = if i == 0 { "out" } else { verb.id() };
            let (glyph, label) = verb.button(folder);
            button(("paper-tool", i).into(), glyph, label, look)
                .debug_selector(move || format!("paper-{id}"))
                .on_click(cx.listener(move |paper, _, window, cx| {
                    let action = paper.asset(cx).action(verb.clone());
                    paper
                        .model
                        .update(cx, |model, cx| action.run(model, window, cx));
                }))
        });
        let more = button("paper-more".into(), "more", tr::FILE_ACTIONS.get(), look)
            .debug_selector(|| "paper-more".into())
            .on_click(cx.listener(|paper, event: &gpui::ClickEvent, window, cx| {
                paper
                    .asset(cx)
                    .menu(&paper.model, event.position(), window, cx);
            }));
        let reload = live.then(|| {
            let changed = self.page_view().is_some_and(|page| page.read(cx).changed());
            let tip = if changed {
                tr::FILE_CHANGED_RELOAD_PREVIEW.get()
            } else {
                tr::RELOAD_PREVIEW.get()
            };
            button(
                "paper-reload".into(),
                "reload",
                &format!("{tip}  {}", keys::plain(super::live::RELOAD)),
                look,
            )
            .when(changed, |d| d.bg(look.selected))
            .debug_selector(move || {
                if changed {
                    "paper-reload-changed"
                } else {
                    "paper-reload"
                }
                .into()
            })
            .on_click(cx.listener(|paper, _, window, cx| {
                if let Some(live) = paper.page_view() {
                    live.update(cx, |l, cx| l.again(window, cx));
                }
            }))
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .children(reload)
            .children(buttons)
            .child(more)
    }

    fn asset(&self, cx: &App) -> links::Asset {
        let doc = &self.doc;
        let mut asset = links::Asset::new(doc.full.to_string_lossy().into_owned());
        asset.current = true;
        asset.place.suffix.clone_from(&self.suffix);
        asset.gone = doc.gone || doc.kind == Kind::Gone;
        asset.folder = matches!(doc.kind, Kind::Folder(_));
        asset.text = doc.kind == Kind::Text && !doc.is_part;
        if asset.text && doc.dirty {
            asset.draft = Some(match &self.editor {
                Some((e, ..)) => e.read(cx).text().clone(),
                None => Rope::from(self.text.as_str()),
            });
        }
        asset
    }

    pub fn reload(&self, window: &mut Window, cx: &mut App) -> bool {
        if self.form(cx) != Form::Live {
            return false;
        }
        let Some(live) = self.page_view() else {
            return false;
        };
        live.update(cx, |page, cx| page.again(window, cx));
        true
    }

    pub fn has_leaves(&self, cx: &App) -> bool {
        matches!(self.drawn_of, Some(Drawn::Leaves(_))) && self.form(cx) == Form::Made
    }

    pub fn turn_leaf(&self, step: i32, cx: &mut App) -> bool {
        if self.form(cx) != Form::Made {
            return false;
        }
        let Some(Drawn::Leaves(pages)) = &self.drawn_of else {
            return false;
        };
        pages.update(cx, |pages, cx| pages.turn(step, cx))
    }

    pub fn copy_media(&self, window: &mut Window, cx: &mut App) -> bool {
        if self.field.is_some()
            || self.doc.gone
            || !matches!(self.form(cx), Form::Picture | Form::Live | Form::Made)
        {
            return false;
        }
        if let Some(Drawn::Leaves(pages)) = &self.drawn_of
            && self.form(cx) == Form::Made
        {
            return pages.update(cx, |pages, cx| pages.copy(window, cx));
        }
        let verb = if links::picture(&self.doc.path) {
            links::Verb::Image
        } else if matches!(
            papers::kind(&self.doc.full),
            Some(papers::Kind::Video | papers::Kind::Sound)
        ) {
            links::Verb::File
        } else {
            return false;
        };
        let action = self.asset(cx).action(verb);
        self.model
            .update(cx, |model, cx| action.run(model, window, cx));
        true
    }

    pub fn open_out(&self, cx: &mut App) {
        match self.doc.kind {
            Kind::Folder(_) => cx.reveal_path(&self.doc.full),
            _ => cx.open_with_system(&self.doc.full),
        }
    }

    /// Page, text, changes: those the file has, when there is a choice.
    fn views(&self, form: Form, look: Look, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let path = &self.doc.path;
        let is_text = self.doc.kind == Kind::Text;
        let checkout = self.model.read(cx).checkout();
        let changes = checkout.and_then(|c| c.changes.as_ref());
        let changes = changes.filter(|_| checkout.is_some_and(|c| c.root == self.doc.root));
        let changed = changes.is_some_and(|c| {
            let mut all = c.work.iter().chain(&c.done);
            all.any(|f| f.path == *path)
        });
        let drawn = match () {
            _ if is_markdown(path) && is_text => Some(("file-text", tr::PAGE.get())),
            _ if is_text && papers::look(&self.doc.full) == Some(papers::Kind::Sheet) => {
                Some(("table-2", tr::TABLE.get()))
            }
            _ if is_text && self.preview_page(cx) => Some(("globe", tr::PAGE.get())),
            _ if is_text && is_diagram(path) => Some(("layers", tr::DIAGRAM.get())),
            _ if is_text && papers::look(&self.doc.full).is_some() => {
                Some(("file-text", tr::DOCUMENT.get()))
            }
            _ if is_picture(path) && (is_text || changed) => Some(("image", tr::PICTURE.get())),
            _ => None,
        };
        let part = |id: &'static str, mark: &'static str, words: &str, on: bool| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .role(gpui::Role::Tab)
                .aria_label(words.to_owned())
                .aria_selected(on)
                .flex()
                .items_center()
                .justify_center()
                .h(px(22.))
                .w(px(28.))
                .rounded(px(6.))
                .cursor_pointer()
                .tooltip(feed::says(words.to_owned()))
                .child(icon(mark, 13., if on { look.text } else { look.dim }))
        };
        let mut all = vec![];
        if let Some((mark, words)) = drawn {
            let on = form != Form::Text;
            all.push(
                part("paper-drawn", mark, words, on)
                    .on_click(cx.listener(|paper, _, _, cx| paper.draw_as(true, cx))),
            );
        }
        if is_text {
            all.push(
                part("paper-text", "code", tr::TEXT.get(), form == Form::Text)
                    .on_click(cx.listener(|paper, _, _, cx| paper.draw_as(false, cx))),
            );
        }
        if changed {
            let path = path.clone();
            all.push(
                part("paper-diff", "git-compare", tr::CHANGES.get(), false).on_click(cx.listener(
                    move |paper, _, _, cx| {
                        let path = path.clone();
                        paper.leave(cx);
                        paper.model.update(cx, |model, cx| {
                            model.show_change(path, cx);
                        });
                    },
                )),
            );
        }
        (all.len() > 1).then(|| {
            let at = usize::from(drawn.is_some() && form == Form::Text);
            crate::pill::track(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(2.))
                    .p(px(2.))
                    .rounded(px(8.))
                    .bg(look.raised)
                    .children(all),
                "paper-views",
                Some(at),
                look.back,
            )
        })
    }

    /// Words in place of the file.
    fn words(&self, look: Look, cx: &mut Context<Self>) -> gpui::Div {
        let full = self.doc.full.display();
        let words = match &self.doc.kind {
            Kind::Loading => String::new(),
            Kind::Gone => format!("{}: {full}", tr::THERE_IS_NO_SUCH_FILE.get()),
            Kind::Shut(told) => why(&Why::Shut(told.clone())),
            _ if self.made.is_some() => {
                let told = self.made.as_ref().and_then(|m| m.1.as_ref());
                told.map(why).unwrap_or_default()
            }
            _ => tr::THIS_FORMAT_CANT_BE_SHOWN_HERE.get().into(),
        };
        let open = matches!(self.doc.kind, Kind::Other | Kind::Text).then(|| {
            let words = tr::OPEN_IN_ITS_APP.get();
            div().px(px(14.)).flex().child(
                act("paper-open", words, false, look)
                    .on_click(cx.listener(|paper, _, _, cx| paper.open_out(cx))),
            )
        });
        div()
            .flex_1()
            .child(crate::changes::empty(words, look))
            .children(open)
    }

    fn folder(&self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let Kind::Folder(entries) = &self.doc.kind else {
            return div().into_any_element();
        };
        if entries.is_empty() {
            let words = tr::FOLDER_IS_EMPTY.get();
            return crate::changes::empty(words.into(), look)
                .debug_selector(|| "empty-folder".into())
                .into_any_element();
        }
        let all = entries.iter().enumerate().map(|(n, entry)| {
            let path = self.doc.full.join(&entry.name);
            let mut file = links::Asset::new(path.to_string_lossy().into_owned());
            file.folder = entry.is_folder;
            file.from = Some(Tab::Files);
            let mark = if entry.is_folder {
                "folder"
            } else {
                "file-text"
            };
            div()
                .id(("entry", n))
                .debug_selector(|| format!("entry-{n}"))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .h(px(super::ROW))
                .px(px(8.))
                .rounded(px(7.))
                .cursor_pointer()
                .hover(|s| s.bg(look.hover))
                .child(icon(mark, 13., look.dim))
                .child(div().min_w_0().truncate().child(entry.name.clone()))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |paper, event: &MouseDownEvent, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                        file.clone().menu(&paper.model, event.position, window, cx);
                    }),
                )
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(Told::Open(Place::file(
                        path.to_string_lossy().into_owned(),
                        None,
                    )));
                }))
        });
        let all: Vec<_> = all.collect();
        div()
            .id("entries")
            .size_full()
            .overflow_y_scroll()
            .px(px(6.))
            .children(all)
            .into_any_element()
    }

    /// As large as there is room for; a press shows it as large as it is.
    fn picture(&mut self, path: &Path, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let path = path.to_string_lossy().into_owned();
        let seen = Prints::see(&path, self.at(), Room::Whole, cx);
        if let Seen::Here(print) = &seen {
            self.print = Some(print.clone());
        }
        // A changed one takes the place of the one before when it is read.
        let Some(print) = self.print.clone().filter(|_| !matches!(seen, Seen::None)) else {
            let words = match seen {
                Seen::None => tr::THERE_IS_NO_PICTURE.get(),
                _ => "",
            };
            return crate::changes::empty(words.into(), look).into_any_element();
        };
        let room = size(
            f32::from(self.place.size.width) - 28.,
            f32::from(self.place.size.height) - 72.,
        );
        let lens = self.zoom.view(&print, room);
        let words = format!("{} × {}", print.width.round(), print.height.round());
        let is_specimen = papers::kind(&self.doc.full) == Some(papers::Kind::Font);
        let image = lens.image(print, "paper-picture", cx).on_mouse_up(
            MouseButton::Right,
            cx.listener(|paper, e: &gpui::MouseUpEvent, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                paper.asset(cx).menu(&paper.model, e.position, window, cx);
            }),
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(image),
            )
            .child(
                foot(look)
                    .border_t_0()
                    .justify_center()
                    .gap(px(10.))
                    .when(!is_specimen && room.width >= 310., |d| d.child(words))
                    .child(lens.controls(look, cx)),
            )
            .into_any_element()
    }

    /// Frames of a film that can't be played here.
    fn film(&mut self, film: &Film, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let room = f32::from(self.place.size.width) - 28.;
        let shots = film.shots.iter().map(|path| {
            let path = path.to_string_lossy();
            let Seen::Here(print) = Prints::see(&path, self.at(), Room::Whole, cx) else {
                return div();
            };
            let share = (room.max(40.) / print.width.max(1.)).min(1.);
            let image = img(print.image)
                .w(px(print.width * share))
                .h(px(print.height * share))
                .rounded(px(7.));
            div().debug_selector(|| "film-shot".into()).child(image)
        });
        let shots: Vec<_> = shots.collect();
        let seconds = film.seconds.map(super::noise::clock);
        let out = act("film-out", tr::WATCH_IN_APP.get(), true, look);
        let out = out.on_click(cx.listener(|paper, _, _, cx| paper.open_out(cx)));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("film")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(14.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.))
                    .children(shots),
            )
            .child(
                foot(look)
                    .h(px(40.))
                    .gap(px(10.))
                    .child(out)
                    .children(seconds),
            )
            .into_any_element()
    }

    /// What was made of the file, or why there is nothing.
    fn show_made(
        &mut self,
        look: Look,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.make(window, cx);
        // The reason is of this very version; an older picture of it would lie.
        if self.makes.is_none() && self.made.as_ref().is_some_and(|m| m.1.is_some()) {
            return self.words(look, cx).size_full().into_any_element();
        }
        match &self.drawn_of {
            None if self.slow => opening(look),
            None => div().into_any_element(),
            Some(Drawn::Grid(grid)) => {
                grid.update(cx, |grid, _| grid.fit(width));
                grid.clone().into_any_element()
            }
            Some(Drawn::Leaves(leaves)) => {
                leaves.update(cx, |leaves, _| {
                    leaves.fit(width, f32::from(self.place.size.height))
                });
                leaves.clone().into_any_element()
            }
            Some(Drawn::Noise(noise)) => noise.clone().into_any_element(),
            Some(Drawn::Picture(path)) => {
                let path = path.clone();
                self.picture(&path, look, cx)
            }
            Some(Drawn::Film(film)) => {
                let film = film.clone();
                self.film(&film, look, cx)
            }
            Some(Drawn::Page) => {
                let Some((page, _)) = &self.page else {
                    return div().into_any_element();
                };
                if page.read(cx).is_empty() {
                    let words = tr::DOCUMENT_IS_EMPTY.get();
                    return crate::changes::empty(words.into(), look).into_any_element();
                }
                // Its lines are not those of the file: there is nothing to comment on.
                let none = |_, _: &mut Window, _: &mut App| vec![];
                let math = self.model.read(cx).desk.kept.render_math;
                page.update(cx, |page, cx| {
                    page.render_math(math, cx);
                    page.dress(vec![], Rc::new(none), true)
                });
                page.clone().into_any_element()
            }
        }
    }

    fn sheet(&mut self, look: Look, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.draw_page(window, cx);
        let marks = self.marks(cx);
        let (quiet, paper) = (self.field.is_some(), cx.entity().downgrade());
        let Some((page, _)) = &self.page else {
            return div().into_any_element();
        };
        if self.drawn.is_some() && page.read(cx).is_empty() {
            let words = tr::FILE_IS_EMPTY_SWITCH_TO_TEXT.get();
            return crate::changes::empty(words.into(), look)
                .debug_selector(|| "empty-page".into())
                .into_any_element();
        }
        let under = move |lines, _: &mut Window, cx: &mut App| {
            let under = paper.update(cx, |paper, cx| paper.under(lines, cx));
            under.unwrap_or_default()
        };
        let math = self.model.read(cx).desk.kept.render_math;
        page.update(cx, |page, cx| {
            page.render_math(math, cx);
            page.dress(marks, Rc::new(under), quiet)
        });
        page.clone().into_any_element()
    }

    /// The row of the text at this height of the window.
    fn row_at(&self, y: Pixels, cx: &App) -> Option<usize> {
        let editor = self.editor.as_ref()?.0.read(cx);
        editor.visible_row_range()?.find(|row| {
            let place = editor.row_bounds(*row);
            place.is_some_and(|b| b.top() <= y && y < b.bottom())
        })
    }

    fn source(&mut self, look: Look, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let editor = self.editor(window, cx);
        self.reveal(window, cx);
        if self.dark != Some(look.dark) {
            self.dark = Some(look.dark);
            editor.update(cx, |editor, _| editor.set_editor_style(style(look)));
        }
        let top = |row: usize, cx: &App| {
            let place = editor.read(cx).row_bounds(row)?;
            Some(place.map(f32::from))
        };
        let origin = f32::from(self.place.origin.y);
        let plus = self.hover.filter(|_| self.field.is_none());
        let plus = plus.and_then(|row| Some((row, top(row, cx)?.origin.y - origin)));
        let plus = plus.map(|(row, y)| {
            div()
                .id("paper-plus")
                .role(gpui::Role::Button)
                .aria_label(format!("{} {}", tr::COMMENT_ON_LINE.get(), row + 1))
                .tooltip(feed::says(tr::COMMENT_ON_LINE.get().into()))
                .debug_selector(|| "paper-plus".into())
                .absolute()
                .left(px(6.))
                .top(px(y + (code_line() - 17.) / 2.))
                .flex()
                .items_center()
                .justify_center()
                .size(px(17.))
                .rounded(px(5.))
                .bg(look.works)
                .cursor_pointer()
                .child(icon("plus", 12., look.back))
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(cx.listener(move |paper, _, window, cx| {
                    let line = row as u32 + 1;
                    let about = paper.about(cx);
                    let about = about.filter(|p| (p.from..=p.to).contains(&line));
                    let about = about.unwrap_or(Picked {
                        from: line,
                        to: line,
                        words: None,
                    });
                    paper.comment(about, window, cx);
                }))
        });
        let placed = self.placed(cx);
        let field = self.field.as_ref().map(|f| f.jot.clone());
        // One of the cards is written in its place among them.
        let field = field.filter(|jot| !self.cards || jot.read(cx).note.id.is_empty());
        let height = f32::from(self.place.size.height);
        let field = field.map(|jot| {
            let to = jot.read(cx).note.to.max(1) as usize - 1;
            let y = top(to, cx).map(|b| b.origin.y + b.size.height - origin);
            let seen = editor.read(cx).visible_row_range().unwrap_or(0..0);
            let usual = if to < seen.start { 0. } else { height };
            let y = y.unwrap_or(usual) + 4.;
            div()
                .absolute()
                .left(px(44.))
                .right(px(14.))
                .top(px(y.min(height - 180.).max(6.)))
                .occlude()
                .rounded(px(9.))
                .shadow_lg()
                .bg(look.over)
                .child(jot)
        });
        let cards = (self.cards && !placed.is_empty()).then(|| {
            let all = placed.iter().enumerate();
            let all: Vec<_> = all.map(|(n, p)| self.card(n, p, true, look, cx)).collect();
            div()
                .id("paper-notes")
                .debug_selector(|| "paper-notes".into())
                .absolute()
                .top_0()
                .left(px(44.))
                .right(px(10.))
                .max_h(px((height * 0.6).max(120.)))
                .p(px(6.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .rounded(px(11.))
                .border_1()
                .border_color(look.border)
                .bg(look.over)
                .shadow_lg()
                .occlude()
                .overflow_y_scroll()
                .children(all)
        });
        div()
            .size_full()
            .relative()
            .child(
                div()
                    .debug_selector(|| "paper-editor".into())
                    .size_full()
                    .font_family(mono())
                    .text_size(px(feed::look::code_size()))
                    .line_height(px(code_line()))
                    .child(Editor::new(&editor)),
            )
            .on_mouse_move(cx.listener(|paper, event: &MouseMoveEvent, _, cx| {
                let row = match event.pressed_button {
                    None => paper.row_at(event.position.y, cx),
                    Some(_) => None,
                };
                if row != paper.hover {
                    paper.hover = row;
                    cx.notify();
                }
            }))
            .children(plus)
            .children(field)
            .children(cards)
            .into_any_element()
    }

    /// “Comment” beside what was selected.
    fn offer(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self
            .bubble
            .filter(|_| self.field.is_none() && !self.cards)?;
        let about = self.about(cx)?;
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        let (wide, high) = (self.place.size.width, self.place.size.height);
        let y = match y + 46. > f32::from(high) {
            true => y - 40.,
            false => y + 12.,
        };
        let x = (x - 16.).min(f32::from(wide) - 150.).max(8.);
        let offer = div()
            .id("paper-offer")
            .keep_text_selection("comment-on-selection")
            .debug_selector(|| "paper-offer".into())
            .absolute()
            .left(px(x))
            .top(px(y))
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .px(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(look.border)
            .bg(look.over)
            .shadow_md()
            .occlude()
            .cursor_pointer()
            .text_size(px(SMALL))
            .hover(|s| s.bg(look.raised))
            .child(icon("message-square", 13., look.works))
            .child(tr::COMMENT_VERB.get())
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |paper, _, window, cx| {
                paper.comment(about.clone(), window, cx);
            }));
        Some(offer.into_any_element())
    }

    /// `wide`: the tree stands beside it.
    pub fn draw(
        &mut self,
        wide: bool,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let look = Look::of(cx);
        let form = self.form(cx);
        self.resume(window, cx);
        if form == Form::Text {
            // What stands in the line over it depends on what is selected.
            self.editor(window, cx);
        }
        let head = self.head(form, wide, width, look, cx);
        self.focus_draft(window, cx);
        let short = window.viewport_size().height < px(230.);
        let draft = self.draft_bar(look, short, cx);
        if short && self.discard.is_some() && draft.is_some() {
            return div().size_full().flex().flex_col().children(draft);
        }
        let bars = self.bars(form, look, cx);
        let comparison = self.merge_bar(width, look, cx);
        let body = match form {
            Form::Page => self.sheet(look, window, cx),
            Form::Text => self.source(look, window, cx),
            Form::Picture => {
                let path = self.doc.full.clone();
                self.picture(&path, look, cx)
            }
            Form::Made => self.show_made(look, width, window, cx),
            Form::Live => {
                self.live_now(window, cx);
                let live = self.page_view();
                div().size_full().children(live).into_any_element()
            }
            Form::Folder => self.folder(look, cx),
            Form::Words => self.words(look, cx).into_any_element(),
        };
        let (paper, offer) = (cx.entity(), self.offer(look, cx));
        let body = div()
            .id("paper-body")
            .debug_selector(|| "paper-body".into())
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        paper.update(cx, |paper, cx| {
                            // A picture and a place over the text go by its size.
                            if paper.place != bounds {
                                paper.place = bounds;
                                cx.notify();
                            }
                        })
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(body)
            .children(offer)
            .capture_any_mouse_down(cx.listener(|paper, event: &MouseDownEvent, _, cx| {
                if event.button == MouseButton::Left
                    && paper.bubble.is_none()
                    && let Some((page, _)) = &paper.page
                {
                    page.update(cx, |page, _| page.unpick());
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|paper, _, _, cx| {
                    (paper.bubble, paper.cards) = (None, false);
                    cx.notify();
                }),
            )
            .capture_any_mouse_up(cx.listener(|paper, event: &MouseUpEvent, window, cx| {
                if event.button != MouseButton::Left || paper.cards || paper.form(cx) != Form::Text
                {
                    return;
                }
                let at = event.position - paper.place.origin;
                // The editor hears of it after this.
                cx.defer_in(window, move |paper, _, cx| {
                    let is_some = paper
                        .editor
                        .as_ref()
                        .is_some_and(|(editor, ..)| !editor.read(cx).selected_range().is_empty());
                    if is_some && paper.field.is_none() && !paper.cards {
                        paper.bubble = Some(at);
                        cx.notify();
                    }
                });
            }))
            .on_hover(cx.listener(|paper, over: &bool, _, cx| {
                if !over && paper.hover.take().is_some() {
                    cx.notify();
                }
            }));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            .children(draft)
            .children(bars)
            .children(comparison)
            .child(body)
    }
}

pub(super) fn draft_button(
    id: &'static str,
    words: &str,
    strong: bool,
    look: Look,
    focus: &FocusHandle,
    icon: Option<&str>,
) -> gpui::Stateful<gpui::Div> {
    let control = match icon {
        Some(icon) => button(id.into(), icon, words, look).debug_selector(|| id.into()),
        None => act(id, words, strong, look)
            .role(gpui::Role::Button)
            .aria_label(words.to_owned()),
    };
    control
        .track_focus(focus)
        .border_1()
        .border_color(gpui::transparent_black())
        .focus_visible(|s| s.border_color(look.focus))
}

/// A button with words. `strong`: it is what one would press.
pub(super) fn act(
    id: &'static str,
    words: &str,
    strong: bool,
    look: Look,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(|| id.into())
        .flex()
        .flex_none()
        .items_center()
        .h(px(26.))
        .px(px(10.))
        .rounded(px(7.))
        .cursor_pointer()
        .text_size(px(SMALL))
        .map(|d| match strong {
            true => d
                .bg(look.text)
                .text_color(look.back)
                .hover(|s| s.opacity(0.85)),
            false => d.bg(look.hover).hover(|s| s.bg(look.selected)),
        })
        .child(words.to_owned())
}

fn style(look: Look) -> InputEditorStyle {
    InputEditorStyle {
        foreground: look.text,
        muted_foreground: look.dim,
        background: look.back,
        border: look.border,
        caret: look.text,
        highlight_styles: Arc::new(Inks(look)),
        editor_active_line: Some(look.hover),
        editor_gutter_background: Some(look.back),
        ..InputEditorStyle::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_a_sheet_needs_no_preview_cache() {
        let root = tempfile::tempdir().unwrap();
        let cache = root.path().join("view");
        let path = root.path().join("shop.csv");
        std::fs::write(&path, "name,total\nchair,2\n").unwrap();
        let kind = papers::look(&path).unwrap();
        let parts = preview_parts(cache.clone(), &path, Default::default(), kind, None).unwrap();
        let made = papers::make(&path, kind, None, &parts).unwrap();
        assert!(matches!(made, Made::Tables(tables) if tables.len()==1));
        assert!(!cache.exists());
        let office = preview_parts(
            cache.clone(),
            &path,
            Default::default(),
            papers::Kind::Page,
            None,
        )
        .unwrap();
        assert!(office.starts_with(cache) && office.is_dir());
    }

    #[test]
    fn a_selection_becomes_whole_lines() {
        let text = Rope::from("one two\nthree\nfour\n");
        let of = |range: Range<usize>| {
            let picked = picked(&text, &range);
            let words = quote(Some(&text), "", &picked);
            assert_eq!(quote(None, &text.to_string(), &picked), words);
            (picked.from, picked.to, words)
        };
        // A bare cursor means its line, and so does a line without words.
        assert_eq!(of(3..3), (1, 1, "one two".into()));
        assert_eq!(of(4..7), (1, 1, "two".into()));
        assert_eq!(of(4..10), (1, 2, "one two\nthree".into()));
        assert_eq!(of(0..8), (1, 1, "one two".into()));
        assert_eq!(of(8..14), (2, 2, "three".into()));
    }

    #[test]
    fn a_quote_near_the_end_keeps_line_breaks_and_unicode() {
        let s = format!("{}abc\r\n🛒\r\nend", "sale\n".repeat(75_000));
        let text = Rope::from(s.as_str());
        for range in [
            s.len() - 13..s.len() - 5,
            s.len() - 13..s.len(),
            s.len()..s.len(),
        ] {
            let at = picked(&text, &range);
            assert_eq!(quote(Some(&text), "", &at), quote(None, &s, &at));
        }
    }

    #[test]
    fn the_lines_begin_as_in_the_file() {
        let of = |text| {
            let tabs = tabs(text);
            (tabs.tab_size, tabs.hard_tabs)
        };
        assert_eq!(of("a\n\tb"), (4, true));
        assert_eq!(of("a\n    b\n"), (4, false));
        assert_eq!(of("a\n  b\n    c\n"), (2, false));
        assert_eq!(of("a\n    \n"), (2, false));
        assert_eq!(of("a"), (2, false));
    }
}
