//! What changed in the checkout beside the conversation: the files, and their
//! diffs with the comments under their lines. What stands where is told by
//! [`crate::diffs`]; here it is drawn, only the part on the screen.

mod find;
mod guide;
mod review;
pub(crate) use find::keys as search_keys;

use crate::diffs::{
    Begun, Items, Key, Listed, NAME, Name, Shown, Source, View, What, breaks, chosen, is_pictured,
    line_height, names,
};
use crate::jot::{self, Jot, Jotted};
use crate::menu::{self, Do, Lines, beside_button};
use crate::model::{Happened, Model};
use crate::notes::{Note, Spot};
use crate::panel::{Checkout, Tab, Wheel};
use crate::side::BAR;
use crate::words::{ago, file_name, name};
use feed::code::Spans;
use feed::icons::icon;
use feed::lang::book as tr;
use feed::look::{Look, SMALL, mono};
use feed::prints::{Prints, Room, Seen};
use feed::{Tip, button};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, DragMoveEvent, Empty, Entity, ExternalDragPayload,
    ExternalPaths, FileDragPaths, FocusHandle, FontWeight, HighlightStyle, Hsla, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, SharedString, Size, StyledText, Subscription, Task,
    Window, div, font, img, point, px, size,
};
use gpui_base::{Scrollbar, VirtualListScrollHandle, v_virtual_list};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use talk::{Changed, How, Mark};

/// From this width the files stand beside the diff, not over it.
pub const WIDE: f32 = 760.;
const NAMES: f32 = 270.;
/// The line under the bar with what is looked at.
const TITLE: f32 = 42.;
/// Between the files and the diff: it is dragged.
const PULL: f32 = 9.;
/// The size of code.
/// How long the diff before may stay on the screen after a press.
const PATIENCE: Duration = Duration::from_millis(200);
/// What comes in a moment needs no word about waiting.
const SLOW: Duration = Duration::from_millis(300);
/// Commits in the menu.
const COMMITS: usize = 12;

struct Pull;

/// Lines of a diff that are being chosen, by their numbers in it.
struct Grab {
    diff: usize,
    from: usize,
    to: usize,
}

/// What the rows were laid out for.
#[derive(PartialEq)]
struct For {
    fonts: u64,
    root: String,
    stamp: u64,
    notes: u64,
    prints: u64,
    row: bool,
    width: f32,
    field: Option<(gpui::EntityId, f32)>,
}

struct Laid {
    of: For,
    items: Items,
    sizes: Rc<Vec<Size<Pixels>>>,
    notes: Vec<Note>,
    /// The width of the numbers.
    gutter: f32,
    cols: usize,
    width: f32,
}

/// The rows of the list of files, and what they were made for.
type Files = (String, u64, Rc<Vec<Listed>>);

/// The comment that is being written.
struct Field {
    key: Key,
    jot: Entity<Jot>,
    _hears: Subscription,
}

pub struct ChangesView {
    model: Entity<Model>,
    remote: crate::remote::Slot,
    focus: FocusHandle,
    files: VirtualListScrollHandle,
    lines: VirtualListScrollHandle,
    file_wheel: Wheel,
    line_wheel: Wheel,
    laid: Option<Rc<Laid>>,
    listed: Option<Files>,
    field: Option<Field>,
    search: Option<find::Bar>,
    last_match: Option<(Key, Option<usize>)>,
    grab: Option<Grab>,
    /// What stands at the top: another file begins from its first line.
    at: Option<(String, View, bool, Option<Key>)>,
    /// Diffs that come over the head it went to move it: it goes there again,
    /// unless the person has turned the wheel.
    goes: bool,
    /// Moves on when a picture was read.
    prints: u64,
    patience: Option<Task<()>>,
    slow: Option<Task<()>>,
    /// It has taken long enough for a word about it.
    is_slow: bool,
}

fn sizes(heights: impl Iterator<Item = f32>) -> Rc<Vec<Size<Pixels>>> {
    Rc::new(heights.map(|h| size(px(0.), px(h))).collect())
}

pub fn mark(how: How, look: Look) -> (&'static str, &'static str, Hsla) {
    match how {
        How::New | How::Added => ("A", tr::NEW.get(), look.good),
        How::Changed => ("M", tr::CHANGED.get(), look.works),
        How::TypeChanged => ("T", tr::CHANGED.get(), look.works),
        How::Deleted => ("D", tr::DELETED.get(), look.bad),
        How::Conflict => ("U", tr::CONFLICT.get(), look.bad),
    }
}

/// “+12 −3”.
fn counts(added: u32, removed: u32, look: Look) -> impl Iterator<Item = gpui::Div> {
    let one = |n: u32, sign: &str, color| {
        (n > 0).then(|| {
            div()
                .flex_none()
                .text_size(px(SMALL))
                .text_color(color)
                .child(format!("{sign}{n}"))
        })
    };
    let all = [one(added, "+", look.good), one(removed, "−", look.bad)];
    all.into_iter().flatten()
}

/// The colours of a part of a line: of its code, and behind the changed words.
fn inks(
    part: Range<usize>,
    tones: &Spans,
    words: &[(u32, u32)],
    look: Look,
    back: Option<Hsla>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let inside = |r: Range<usize>| r.start.max(part.start)..r.end.min(part.end);
    let tones = tones.iter().map(|(r, tone)| (inside(r.clone()), *tone));
    let tones: Vec<_> = tones.filter(|(r, _)| !r.is_empty()).collect();
    let words = words.iter().map(|w| inside(w.0 as usize..w.1 as usize));
    let words: Vec<_> = words.filter(|r| back.is_some() && !r.is_empty()).collect();
    let ends = tones.iter().flat_map(|(r, _)| [r.start, r.end]);
    let mut ends: Vec<usize> = ends
        .chain(words.iter().flat_map(|r| [r.start, r.end]))
        .collect();
    ends.sort_unstable();
    ends.dedup();
    let (mut tone, mut word) = (0, 0);
    let mut out = vec![];
    for pair in ends.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        while tones.get(tone).is_some_and(|t| t.0.end <= from) {
            tone += 1;
        }
        while words.get(word).is_some_and(|w| w.end <= from) {
            word += 1;
        }
        let style = HighlightStyle {
            color: tones
                .get(tone)
                .filter(|t| t.0.start <= from)
                .map(|t| look.tone(t.1)),
            background_color: words.get(word).filter(|w| w.start <= from).and(back),
            ..HighlightStyle::default()
        };
        if style != HighlightStyle::default() {
            out.push((from - part.start..to - part.start, style));
        }
    }
    out
}

/// Says why there is nothing.
pub fn empty(words: String, look: Look) -> gpui::Div {
    div()
        .debug_selector(|| "why".into())
        .p(px(14.))
        .text_size(px(12.5))
        .line_height(px(19.))
        .text_color(look.dim)
        .child(words)
}

fn turn_label(turn: &talk::review::Turn) -> String {
    match turn.rewound_to() {
        Some(last) if last == turn.number => tr::REWIND_SINGLE.with(&last.to_string()),
        Some(last) => tr::REWIND_RANGE.with(&format!("{}–{last}", turn.number)),
        None => format!("{} {}", tr::TURN_NUMBER.get(), turn.number),
    }
}

fn view_lines(model: &Model) -> Vec<menu::Line> {
    let Some(checkout) = model.checkout() else {
        return vec![];
    };
    let line = |words: &str, view: View| {
        let on = match (&view, &checkout.view) {
            (View::Commit(a, _), View::Commit(b, _)) => a == b,
            (a, b) => a == b,
        };
        menu::Line::pick(words, on, Do::View(view))
    };
    let mut lines = vec![
        line(tr::ALL_CHANGES.get(), View::All),
        line(tr::NOT_COMMITTED.get(), View::Work),
    ];
    if let View::Turn { chat, .. } = &checkout.view {
        lines.push(menu::Line::Rule);
        lines.push(menu::Line::Head(tr::CHANGES_BY_TURN.get().into()));
        for turn in &checkout.review.turns {
            let title = turn_label(turn);
            lines.push(
                line(
                    &title,
                    View::Turn {
                        chat: chat.clone(),
                        id: Some(turn.id.clone()),
                    },
                )
                .tail(ago(turn.at, feed::now())),
            );
        }
    }
    let commits = checkout.changes.iter().flat_map(|c| &c.commits);
    let commits: Vec<_> = commits
        .take(COMMITS)
        .map(|c| {
            let view = View::Commit(c.id.clone(), c.title.clone());
            line(&c.title, view).tail(ago(c.at, feed::now()))
        })
        .collect();
    if !commits.is_empty() {
        lines.push(menu::Line::Rule);
        lines.push(menu::Line::Head(tr::COMMITS.get().into()));
        lines.extend(commits);
    }
    lines
}

pub fn tree_lines(model: &Model) -> Vec<menu::Line> {
    let root = model.root();
    if let Some(paths) = model.members() {
        return paths
            .iter()
            .map(|path| {
                menu::Line::pick(
                    name(path),
                    root.as_ref() == Some(path),
                    Do::Member(path.clone()),
                )
                .with("folder")
            })
            .collect();
    }
    let trees = model.checkout().and_then(|c| c.changes.as_ref());
    let trees = trees.iter().flat_map(|c| &c.trees).map(|tree| {
        let on = root.as_ref() == Some(&tree.path);
        menu::Line::pick(name(&tree.path), on, Do::Tree(tree.path.clone()))
            .tail(tree.branch.clone().unwrap_or_default())
            .with("folder")
    });
    trees.collect()
}

/// Without a thread the comments wait for one, or go as text.
fn send_lines(model: &Model) -> Vec<menu::Line> {
    let agents = model.desk.agents.iter().filter(|a| a.installed);
    let agents = agents.map(|a| {
        let words = format!("{} {}", tr::NEW_CHAT_WITH.get(), a.name);
        menu::Line::pick(words, false, Do::NotesTo(a.agent.clone()))
            .with(feed::icons::agent_mark(&a.agent))
    });
    let copy = menu::Line::pick(tr::COPY_AS_TEXT.get(), false, Do::CopyNotes);
    agents
        .chain([menu::Line::Rule, copy.with("copy")])
        .collect()
}

impl ChangesView {
    pub fn new(model: Entity<Model>, cx: &mut Context<Self>) -> Self {
        cx.observe(&model, |view: &mut Self, model, cx| {
            view.remote.follow(model.read(cx), cx);
            view.follow_search(model.read(cx));
            cx.notify();
        })
        .detach();
        let prints = Prints::of(cx);
        cx.observe(&prints, |view, _, cx| {
            view.prints += 1;
            cx.notify();
        })
        .detach();
        Self {
            model,
            remote: Default::default(),
            focus: cx.focus_handle(),
            files: VirtualListScrollHandle::new(),
            lines: VirtualListScrollHandle::new(),
            laid: None,
            listed: None,
            field: None,
            search: None,
            last_match: None,
            grab: None,
            at: None,
            goes: false,
            prints: 0,
            file_wheel: Wheel::default(),
            line_wheel: Wheel::default(),
            patience: None,
            slow: None,
            is_slow: false,
        }
    }

    /// The keyboard is somewhere in it.
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// The person writes a comment now.
    pub fn writes(&self, window: &Window, cx: &App) -> bool {
        let field = self.field.as_ref();
        self.typing(window, cx) || field.is_some_and(|f| f.jot.read(cx).is_focused(window, cx))
    }

    /// The key that closes: first a chosen commit, then the panel. True: it was the commit.
    pub fn close_top(&mut self, cx: &mut Context<Self>) -> bool {
        if self.exit_find(cx) {
            return true;
        }
        let model = self.model.read(cx);
        if model.remote_machine().is_some() {
            return self.remote.back(cx);
        }
        let on_commit = model
            .checkout()
            .is_some_and(|c| matches!(c.view, View::Commit(..) | View::Turn { .. }));
        if on_commit {
            self.model
                .update(cx, |model, cx| model.choose_view(View::All, cx));
        }
        on_commit
    }

    // Comments.

    /// Its words are kept already; one that changes an old comment is done with it.
    fn leave(&mut self, cx: &mut Context<Self>) {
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
    }

    fn write(&mut self, key: Key, note: Note, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(cx);
        self.open_field(key, note, window, cx);
        if let Some(field) = &self.field {
            field.jot.update(cx, |jot, cx| jot.focus(window, cx));
        }
        cx.notify();
    }

    fn open_field(&mut self, key: Key, note: Note, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.clone();
        let jot = cx.new(|cx| Jot::new(model, note, window, cx));
        let hears = cx.subscribe_in(&jot, window, |view, _, event, window, cx| {
            if !matches!(event, Jotted::Changed) {
                view.field = None;
                view.focus.focus(window, cx);
            }
            cx.notify();
        });
        self.field = Some(Field {
            key,
            jot,
            _hears: hears,
        });
    }

    /// One that was begun before comes back with the diff it was written under,
    /// without the keyboard: the person may be typing elsewhere.
    fn resume(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let Some(checkout) = model.checkout() else {
            return;
        };
        if let Some(field) = &self.field {
            let shown = match model.desk.all_diffs() {
                true => checkout.file(&field.key).is_some(),
                false => checkout.shown().as_ref() == Some(&field.key),
            };
            let same = field.jot.read(cx).note.root == checkout.root;
            if !shown || !same {
                self.leave(cx);
            }
            return;
        }
        let begun = model.desk.kept.notes.begun.iter();
        let begun = begun.filter(|n| n.root == checkout.root).find_map(|note| {
            let is = |key: &Key| {
                let shown = checkout.diffs.get(key).filter(|_| key.1 == note.path)?;
                let spot = note.locate_in(&shown.diff.lines)?;
                let mut note = note.clone();
                (note.from, note.to) = (spot.from, spot.to);
                Some((key.clone(), note))
            };
            match model.desk.all_diffs() {
                false => is(&checkout.shown()?),
                true => {
                    let all = checkout.sections.iter();
                    let mut all = all.flat_map(|s| (0..s.files.len()).map(|f| s.key(f)));
                    all.find_map(|key| is(&key))
                }
            }
        });
        if let Some((key, note)) = begun {
            self.open_field(key, note, window, cx);
        }
    }

    /// The lines that were chosen get a field for a comment.
    fn drop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(grab), Some(laid)) = (self.grab.take(), self.laid.clone()) else {
            return;
        };
        let Some((key, shown)) = laid.items.diffs.get(grab.diff) else {
            return;
        };
        let (from, to) = (grab.from.min(grab.to), grab.from.max(grab.to));
        let lines = shown.diff.lines.get(from..=to).unwrap_or_default();
        let lines = || lines.iter().filter(|l| l.mark != Mark::Gap);
        // Lines that exist now matter more than the deleted ones between them.
        let old = !lines().any(|l| l.mark != Mark::Removed);
        let taken: Vec<_> = lines().filter(|l| old || l.mark != Mark::Removed).collect();
        let number = |l: &talk::Line| if old { l.old } else { l.new };
        let ends = (
            taken.first().and_then(|l| number(l)),
            taken.last().and_then(|l| number(l)),
        );
        let (Some(from), Some(to)) = ends else { return };
        let quote: Vec<&str> = taken.iter().map(|l| l.text.as_str()).collect();
        let mut note = Note {
            root: laid.of.root.clone(),
            path: key.1.clone(),
            from,
            to,
            quote: quote.join("\n"),
            old,
            ..Note::default()
        };
        // Words that are not added yet go along to the new place in the same file.
        if let Some(field) = &self.field {
            let was = &field.jot.read(cx).note;
            if was.id.is_empty() && was.root == note.root && was.path == note.path {
                note.text = was.text.clone();
                self.model
                    .update(cx, |model, cx| model.leave_note(note.clone(), cx));
            }
        }
        self.write(key.clone(), note, window, cx);
    }

    // What the person does.

    fn pick(&mut self, key: Key, cx: &mut Context<Self>) {
        self.at = None;
        self.model.update(cx, |model, cx| model.pick(key, cx));
    }

    /// Opens a file as it is now, at the first line that is new.
    fn open(&mut self, key: &Key, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            let Some(checkout) = model.checkout() else {
                return;
            };
            let line = checkout.diffs.get(key).and_then(|d| d.first_added());
            let line = line.filter(|l| *l > 1);
            let lines = line.map(|l| (l, l));
            model.open_file(&key.1, lines, Some(Tab::Changes), cx);
        });
    }

    // What stands where.

    /// The rows of the diffs, made anew only when something of them is.
    fn lay(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Rc<Laid> {
        // Fresh comments all have an empty note id. Picking new lines creates
        // a new field even when the file, words and height stay the same.
        let field = self
            .field
            .as_ref()
            .map(|f| (f.jot.entity_id(), f.jot.read(cx).high(width, window)));
        let model = self.model.read(cx);
        let checkout = model.checkout().expect("it is drawn only with one");
        let of = For {
            fonts: feed::look::font_revision(),
            root: checkout.root.clone(),
            stamp: checkout.stamp,
            notes: model.notes_stamp,
            prints: self.prints,
            row: model.desk.all_diffs(),
            width,
            field,
        };
        let before = self.laid.take();
        if let Some(laid) = before.as_ref().filter(|l| l.of == of) {
            self.laid = before.clone();
            return laid.clone();
        }
        // Pictures are asked for in one go: their sizes decide where the rest stands.
        let mut wanted = vec![];
        for section in checkout.sections.iter() {
            for (f, file) in section.files.iter().enumerate() {
                let shown = checkout.diffs.get(&section.key(f));
                if is_pictured(&section.scope, file) && shown.is_some_and(|d| d.is_binary()) {
                    wanted.push((file.path.clone(), file.version.clone()));
                }
            }
        }
        let root = of.root.clone();
        let mut pictures = HashMap::new();
        for (path, version) in wanted {
            if let Seen::Here(print) = see(&root, &path, &version, cx) {
                pictures.insert(path, (print.width, print.height));
            }
        }
        let system = window.text_system();
        let mono = system.resolve_font(&font(mono()));
        let letter = system
            .ch_advance(mono, px(feed::look::code_size()))
            .map_or(7.2, f32::from);
        let gutter = (letter * 5.).ceil() + 16.;
        let cols = ((width - gutter - 22.) / letter).floor().max(20.) as usize;
        let model = self.model.read(cx);
        let checkout = model.checkout().expect("it is still there");
        let notes = model.desk.kept.notes.all.iter();
        let notes: Vec<Note> = notes.filter(|n| n.root == root).cloned().collect();
        let shown = checkout.shown();
        let items = Source {
            sections: &checkout.sections,
            diffs: &checkout.diffs,
            folds: &checkout.folds,
            notes: &notes,
            all: of.row,
            active: shown.as_ref(),
            begun: self.field.as_ref().zip(field).map(|(f, (_, high))| Begun {
                key: &f.key,
                note: &f.jot.read(cx).note,
                high,
            }),
            error: checkout.error.as_ref(),
            cols,
            width: width - 28.,
            picture: &|file: &Changed| pictures.get(&file.path).copied(),
            high: &|text| jot::high(text, width, window),
        }
        .items();
        let laid = Rc::new(Laid {
            of,
            sizes: sizes(items.all.iter().map(|i| i.0)),
            items,
            notes,
            gutter,
            cols,
            width,
        });
        if let Some(before) = before.filter(|b| b.of.root == laid.of.root) {
            self.stay(&before, &laid);
        }
        self.laid = Some(laid.clone());
        laid
    }

    /// What is read stays where it is when something over it comes or goes.
    fn stay(&self, before: &Laid, now: &Laid) {
        let scroll = self.lines.base_handle();
        let y = -f32::from(scroll.offset().y);
        let mut top = 0.;
        let first = before.items.all.iter().position(|(high, _)| {
            top += high;
            top > y
        });
        let Some(first) = first.filter(|_| y > 0.) else {
            return;
        };
        // The first row from there that is still there: a line, or a head.
        let mut from = top - before.items.all[first].0;
        for (n, (high, _)) in before.items.all.iter().enumerate().skip(first) {
            if let Some(what) = before.items.told(n)
                && let Some(above) = now.items.above(&what)
            {
                let to = y + above - from;
                return scroll.set_offset(point(px(0.), px(-to.max(0.))));
            }
            from += high;
        }
    }

    fn list(&mut self, cx: &App) -> Rc<Vec<Listed>> {
        let model = self.model.read(cx);
        let checkout = model.checkout().expect("it is drawn only with one");
        let (root, stamp) = (&checkout.root, checkout.stamp);
        if let Some((.., list)) = self
            .listed
            .as_ref()
            .filter(|l| l.0 == *root && l.1 == stamp)
        {
            return list.clone();
        }
        let tree = model.desk.kept.panel.tree;
        let list = Rc::new(names(&checkout.sections, tree, &checkout.closed));
        self.listed = Some((root.clone(), stamp, list.clone()));
        list
    }

    /// Another file begins from its top; in a row the list goes to its head.
    fn go_there(&mut self, laid: &Laid, cx: &App) {
        let model = self.model.read(cx);
        let Some(checkout) = model.checkout() else {
            return;
        };
        let key = match laid.of.row {
            true => checkout.active.clone(),
            false => checkout.shown(),
        };
        let at = (
            laid.of.root.clone(),
            checkout.view.clone(),
            laid.of.row,
            key.clone(),
        );
        let target = checkout
            .found()
            .filter(|h| Some(h.key.as_ref()) == key.as_ref())
            .map(|h| ((*h.key).clone(), h.line));
        if self.at.as_ref() == Some(&at)
            && !self.goes
            && (target.is_none() || self.last_match == target)
        {
            self.last_match = target;
            return;
        }
        self.goes = checkout.comes();
        let is_head = |what: &What| match (what, &key) {
            (What::File { section, file, .. }, Some(key)) => {
                checkout.sections[*section].key(*file) == *key
            }
            _ => false,
        };
        let rows = &laid.items.all;
        let line = target.as_ref().and_then(|(file, n)| {
            let n = (*n)?;
            rows.iter().position(
                |(_, row)| matches!(row,What::Line(d,i) if *i==n && &laid.items.diffs[*d].0==file),
            )
        });
        let first = line
            .map(|n| n.saturating_sub(2))
            .or_else(|| rows.iter().position(|r| is_head(&r.1)))
            .unwrap_or(0);
        self.last_match = target;
        let above: f32 = rows[..first].iter().map(|r| r.0).sum();
        self.lines
            .base_handle()
            .set_offset(point(px(0.), px(-above)));
        self.at = Some(at);
    }

    /// Timers that end a wait for the engine.
    fn wait(&mut self, waits: bool, before: bool, cx: &mut Context<Self>) {
        match before {
            false => self.patience = None,
            true if self.patience.is_none() => {
                self.patience = Some(cx.spawn(async move |view, cx| {
                    cx.background_executor().timer(PATIENCE).await;
                    let _ = view.update(cx, |view: &mut Self, cx| {
                        view.model.update(cx, |model, cx| model.end_patience(cx));
                    });
                }));
            }
            true => {}
        }
        match waits {
            false => (self.slow, self.is_slow) = (None, false),
            true if self.slow.is_none() => {
                self.slow = Some(cx.spawn(async move |view, cx| {
                    cx.background_executor().timer(SLOW).await;
                    let _ = view.update(cx, |view: &mut Self, cx| {
                        view.is_slow = true;
                        cx.notify();
                    });
                }));
            }
            true => {}
        }
    }

    // What is drawn.

    fn title(&self, look: Look, cx: &mut Context<Self>) -> gpui::Div {
        let model = self.model.read(cx);
        let checkout = model.checkout();
        let files = || {
            let sections = checkout.iter().flat_map(|c| c.sections.iter());
            sections.flat_map(|s| &s.files)
        };
        let count = files().count();
        let added = files().map(|f| f.added).sum();
        let removed = files().map(|f| f.removed).sum();
        let words = match checkout.map(|c| &c.view) {
            None | Some(View::All) => tr::ALL_CHANGES.get().to_owned(),
            Some(View::Work) => tr::NOT_COMMITTED.get().to_owned(),
            Some(View::Commit(_, title)) => title.clone(),
            Some(View::Turn { .. }) => checkout
                .and_then(Checkout::selected_turn)
                .map_or_else(|| tr::CHANGES_BY_TURN.get().into(), turn_label),
        };
        let small = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(28.))
                .px(px(7.))
                .rounded(px(7.))
                .cursor_pointer()
                .hover(|s| s.bg(look.hover))
        };
        let view = small("view")
            .role(gpui::Role::Button)
            .aria_label(words.clone())
            .child(
                div()
                    .min_w_0()
                    .max_w(px(260.))
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(words),
            )
            .when(count > 0, |d| {
                d.child(div().text_color(look.dim).child(count.to_string()))
            })
            .child(icon("chevron-down", 12., look.dim));
        let known = checkout.and_then(|c| c.changes.as_ref());
        let group = model.members().is_some();
        let trees = (group || known.is_some_and(|c| c.trees.len() > 1)).then(|| {
            let root = model.root().unwrap_or_default();
            let named = known.filter(|_| !group).and_then(|c| c.branch.clone());
            let named = named.unwrap_or_else(|| name(&root).to_owned());
            let tip: SharedString = if group {
                tr::GROUP_CHOOSE.get()
            } else {
                tr::CHOOSE_WORK_TREE.get()
            }
            .into();
            small("tree")
                .role(gpui::Role::Button)
                .aria_label(tip.clone())
                .aria_description(named.clone())
                .child(icon("git-branch", 12., look.dim))
                .child(
                    div()
                        .max_w(px(130.))
                        .truncate()
                        .text_color(look.dim)
                        .child(named),
                )
                .child(icon("chevron-down", 12., look.dim))
                .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
        });
        let panel = &model.desk.kept.panel;
        let (row, tree) = (model.desk.all_diffs(), panel.tree);
        let history = checkout.filter(|c| c.changes.is_some()).and_then(|c| {
            let chat = model.review_chat()?;
            let on = matches!(c.view, View::Turn { .. });
            let label = if on {
                tr::ALL_CHANGES.get()
            } else {
                tr::CHANGES_BY_TURN.get()
            };
            Some(
                button("by-turn".into(), "clock", label, look)
                    .debug_selector(|| "by-turn".into())
                    .when(on, |d| d.bg(look.selected))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        let view = if on {
                            View::All
                        } else {
                            View::Turn {
                                chat: chat.clone(),
                                id: None,
                            }
                        };
                        v.model.update(cx, |m, cx| m.choose_view(view, cx));
                    })),
            )
        });
        let turn = |id: &'static str, mark, on: bool, tip| {
            button(id.into(), mark, tip, look)
                .debug_selector(|| id.into())
                .when(on, |d| d.bg(look.selected))
        };
        let many = (count > 1).then(|| {
            let tip = match row {
                true => tr::SHOW_ONE_FILE.get(),
                false => tr::SHOW_ALL_FILES_IN_ROW.get(),
            };
            let in_row =
                turn("in-a-row", "layers", row, tip).on_click(cx.listener(|view, _, _, cx| {
                    view.model.update(cx, |m, cx| m.flip_all_diffs(cx))
                }));
            let tip = match tree {
                true => tr::SHOW_AS_LIST.get(),
                false => tr::SHOW_AS_TREE.get(),
            };
            let as_tree = turn("as-a-tree", "list-tree", tree, tip).on_click(cx.listener(
                |view, _, _, cx| {
                    view.model
                        .update(cx, |m, cx| m.change_panel(|p| p.tree ^= true, cx))
                },
            ));
            [in_row, as_tree]
        });
        let model_ = self.model.clone();
        let under = menu::Side::Under;
        let view = beside_button(
            view,
            "view",
            under,
            Some(&self.focus),
            &model_,
            |m, _| view_lines(m).into(),
            cx,
        );
        let trees = trees.map(|button| {
            beside_button(
                button,
                "tree",
                under,
                Some(&self.focus),
                &model_,
                |m, _| tree_lines(m).into(),
                cx,
            )
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(TITLE))
            .pl(px(8.))
            .pr(px(10.))
            .child(view.flex_shrink(1.).min_w_0())
            .child(div().flex_1())
            .children(counts(added, removed, look))
            .children(trees)
            .when(count > 0, |d| {
                d.child(
                    turn(
                        "find-changes",
                        "search",
                        self.search.is_some(),
                        tr::FIND_IN_CHANGES.get(),
                    )
                    .on_click(cx.listener(|v, _, w, cx| v.find(w, cx))),
                )
            })
            .children(self.guide_button(checkout, look, cx))
            .children(history)
            .children(many.into_iter().flatten())
            .children(send_button(&self.model, &self.focus, look, cx))
    }

    /// A row of the list of files.
    fn name(&self, n: usize, listed: &Listed, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let model = self.model.read(cx);
        let Some(checkout) = model.checkout() else {
            return Empty.into_any_element();
        };
        let (s, at) = match listed {
            Listed::Section(s) => {
                let section = &checkout.sections[*s];
                return div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .w_full()
                    .h(px(NAME))
                    .px(px(8.))
                    .pt(px(4.))
                    .text_size(px(11.5))
                    .text_color(look.dim)
                    .child(section.title)
                    .child(section.files.len().to_string())
                    .into_any_element();
            }
            Listed::Name(s, name) => (*s, name),
        };
        let Name {
            name: called,
            about,
            depth,
            file,
            open,
        } = at;
        let row = div()
            .id(("file", n))
            .role(gpui::Role::TreeItem)
            .aria_label(called.clone())
            .debug_selector(|| format!("file-{n}"))
            .group(format!("file-{n}"))
            .flex()
            .items_center()
            .gap(px(8.))
            .w_full()
            .h(px(NAME))
            .pl(px(8. + *depth as f32 * 14.))
            .pr(px(8.))
            .rounded(px(7.))
            .cursor_pointer()
            .when(self.file_wheel.still(), |d| d.hover(|s| s.bg(look.hover)));
        let section = &checkout.sections[s];
        let Some(file) = file else {
            let key = (section.scope.clone(), about.clone());
            let mark = if *open {
                "chevron-down"
            } else {
                "chevron-right"
            };
            return row
                .aria_expanded(*open)
                .child(icon(mark, 12., look.dim))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(look.muted)
                        .child(called.clone()),
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.model
                        .update(cx, |model, cx| model.fold_folder(key.clone(), cx));
                }))
                .into_any_element();
        };
        let (key, file) = (section.key(*file), &section.files[*file]);
        let viewed = self.viewed(n, &key, file, look, cx);
        let picked = chosen(&checkout.sections, checkout.active.as_ref());
        let on = picked.map(|(s, f)| checkout.sections[s].key(f)).as_ref() == Some(&key);
        let (letter, how, color) = mark(file.how, look);
        let notes = model.desk.kept.notes.waiting(&checkout.root);
        let notes = notes.filter(|n| n.path == file.path).count();
        let whole = format!("{}/{}", checkout.root, file.path);
        let tip: SharedString = format!("{how}: {}", file.path).into();
        let gone = file.how == How::Deleted;
        let see = (!gone).then(|| {
            let key = key.clone();
            let id = ("open", n).into();
            let conflict = file.how == How::Conflict && key.0 == talk::Scope::Work;
            let open = if conflict {
                let label = tr::MERGE_OPEN.get();
                button(id, "external-link", label, look)
                    .role(gpui::Role::Button)
                    .aria_label(label)
                    .debug_selector(|| format!("resolve-{n}"))
            } else {
                open_button(id, look)
                    .debug_selector(|| format!("open-{n}"))
                    .invisible()
            };
            open.size(px(20.))
                .when(!conflict && self.file_wheel.still(), |d| {
                    d.group_hover(format!("file-{n}"), |s| s.visible())
                })
                .on_click(cx.listener(move |view, _, _, cx| {
                    cx.stop_propagation();
                    view.open(&key, cx);
                }))
        });
        let noted = (notes > 0).then(|| {
            div()
                .debug_selector(|| format!("waits-{n}"))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(3.))
                .text_size(px(11.5))
                .text_color(look.works)
                .child(icon("message-square", 12., look.works))
                .child(notes.to_string())
        });
        let path = PathBuf::from(&whole);
        let drags = ExternalPaths([path.clone()].into_iter().collect());
        row.when(on, |d| d.bg(look.selected))
            .aria_selected(on)
            .aria_description(tip.clone())
            .child(icon("file-text", 14., color))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .child(div().min_w_0().truncate().child(called.clone()))
                    .when(!about.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(SMALL))
                                .text_color(look.dim)
                                .child(about.clone()),
                        )
                    }),
            )
            .children(see)
            .children(noted)
            .child(viewed)
            .children(counts(file.added, file.removed, look))
            .child(
                div()
                    .flex_none()
                    .w(px(11.))
                    .text_right()
                    .text_size(px(SMALL))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color)
                    .child(letter),
            )
            .when(self.file_wheel.still(), |d| {
                d.tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
            })
            .on_drag(drags, |_, _, _, cx| cx.new(|_| Empty))
            .external_drag_payload(move |_: &ExternalPaths, _, _| {
                let files = FileDragPaths::new([(path.clone(), false)]);
                Some(ExternalDragPayload::Files(files))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    let mut asset = menu::links::Asset::new(&whole);
                    asset.gone = gone;
                    asset.from = Some(Tab::Changes);
                    asset.menu(&view.model, event.position, window, cx);
                }),
            )
            .on_click(cx.listener(move |view, event: &ClickEvent, _, cx| {
                match event.click_count() == 2 && !gone {
                    true => view.open(&key, cx),
                    false => view.pick(key.clone(), cx),
                }
            }))
            .into_any_element()
    }

    /// The head of a file when all stand in a row.
    fn head(
        &self,
        n: usize,
        (key, file): (Key, &Changed),
        (folded, notes): (bool, usize),
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let called = file_name(&file.path);
        let folder = file.path[..file.path.len() - called.len()].trim_end_matches('/');
        let mark = if folded {
            "chevron-right"
        } else {
            "chevron-down"
        };
        let words = (folded && notes > 0).then(|| {
            let words = format!("{}: {notes}", tr::COMMENTS.get());
            div()
                .flex_none()
                .text_size(px(11.5))
                .text_color(look.works)
                .child(words)
        });
        let see = (file.how != How::Deleted).then(|| {
            let key = key.clone();
            let id = ("open-head", n).into();
            let open = if file.how == How::Conflict && key.0 == talk::Scope::Work {
                let label = tr::MERGE_OPEN.get();
                div()
                    .id(id)
                    .role(gpui::Role::Button)
                    .aria_label(label)
                    .debug_selector(|| format!("resolve-head-{n}"))
                    .flex_none()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(5.))
                    .text_size(px(SMALL))
                    .text_color(look.works)
                    .cursor_pointer()
                    .hover(|style| style.bg(look.hover))
                    .child(label)
            } else {
                open_button(id, look)
            };
            open.on_click(cx.listener(move |view, _, _, cx| {
                cx.stop_propagation();
                view.open(&key, cx);
            }))
        });
        div()
            .id(("head", n))
            .role(gpui::Role::Button)
            .aria_label(file.path.clone())
            .aria_expanded(!folded)
            .debug_selector(|| format!("head-{n}"))
            .flex()
            .items_center()
            .gap(px(7.))
            .size_full()
            .px(px(10.))
            .when(n > 0, |d| d.border_t_1().border_color(look.border))
            .cursor_pointer()
            .when(self.line_wheel.still(), |d| d.hover(|s| s.bg(look.hover)))
            .child(icon(mark, 12., look.dim))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(called.to_owned()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(SMALL))
                            .text_color(look.dim)
                            .child(folder.to_owned()),
                    ),
            )
            .children(words)
            .children(counts(file.added, file.removed, look))
            .children(see)
            .on_click(cx.listener(move |view, _, _, cx| {
                view.model
                    .update(cx, |model, cx| model.fold(key.clone(), !folded, cx));
            }))
            .into_any_element()
    }

    fn line(
        &self,
        n: usize,
        (diff, at): (usize, usize),
        laid: &Laid,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shown: &Shown = &laid.items.diffs[diff].1;
        let line = &shown.diff.lines[at];
        let tint = match line.mark {
            Mark::Added => Some(look.good),
            Mark::Removed => Some(look.bad),
            _ => None,
        };
        let grabbed = self.grab.as_ref().filter(|g| g.diff == diff);
        let grabbed = grabbed.is_some_and(|g| (g.from.min(g.to)..=g.from.max(g.to)).contains(&at));
        let (number, side) = match line.mark {
            Mark::Removed => (line.old, "old"),
            _ => (line.new, "new"),
        };
        let number = number.unwrap_or(0);
        let group: SharedString = format!("l{n}").into();
        let quiet = self.grab.is_some() || !self.line_wheel.still();
        let plus = (!quiet).then(|| {
            div()
                .absolute()
                .right(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .size(px(17.))
                .rounded(px(5.))
                .bg(look.works)
                .debug_selector(|| format!("comment-{side}-{number}"))
                .invisible()
                .group_hover(group.clone(), |s| s.visible())
                .child(icon("plus", 12., look.back))
        });
        let digits = div()
            .child(number.to_string())
            .when(!quiet, |d| d.group_hover(group.clone(), |s| s.invisible()));
        let target = cx.entity().downgrade();
        let comment = tr::COMMENT_ON_LINE.get();
        let kind = match line.mark {
            Mark::Added => tr::ADDED.get(),
            Mark::Removed => tr::REMOVED_LINE.get(),
            _ => tr::UNCHANGED.get(),
        };
        let gutter = div()
            .id(("number", n))
            .role(gpui::Role::Button)
            .aria_label(format!("{comment} {number}, {kind}"))
            .aria_description(line.text.chars().take(240).collect::<String>())
            .when(!quiet, |d| d.tooltip(feed::says(comment.into())))
            .on_a11y_action(gpui::AccessibleAction::Click, move |_, window, cx| {
                let _ = target.update(cx, |view, cx| {
                    view.focus.focus(window, cx);
                    view.grab = Some(Grab {
                        diff,
                        from: at,
                        to: at,
                    });
                    view.drop(window, cx);
                });
            })
            .debug_selector(|| format!("{side}-{number}"))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .w(px(laid.gutter))
            .h(px(line_height()))
            .pr(px(10.))
            .text_color(look.dim)
            .cursor_pointer()
            .child(digits)
            .children(plus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    view.focus.focus(window, cx);
                    view.grab = Some(Grab {
                        diff,
                        from: at,
                        to: at,
                    });
                    cx.notify();
                }),
            );
        let mut from = 0;
        let back = tint.map(|c| c.opacity(0.28));
        let rows = breaks(&line.text, laid.cols).into_iter().map(|to| {
            let part = from..to;
            from = to;
            let inks = inks(part.clone(), &shown.tones[at], shown.words(at), look, back);
            let text: SharedString = line.text[part].to_owned().into();
            div()
                .h(px(line_height()))
                .whitespace_nowrap()
                .child(StyledText::new(text).with_highlights(inks))
        });
        let found = self
            .model
            .read(cx)
            .checkout()
            .and_then(Checkout::found)
            .is_some_and(|h| h.line == Some(at) && h.key.as_ref() == &laid.items.diffs[diff].0);
        div()
            .id(("line", n))
            .group(group)
            .flex()
            .items_start()
            .size_full()
            .font_family(mono())
            .text_size(px(feed::look::code_size()))
            .line_height(px(line_height()))
            .when_some(tint, |d, c| d.bg(c.opacity(0.1)))
            .when(found, |d| {
                d.bg(look.works.opacity(0.24))
                    .debug_selector(|| "change-match".into())
            })
            .when(grabbed, |d| d.bg(look.works.opacity(0.2)))
            .on_mouse_move(cx.listener(move |view, event: &MouseMoveEvent, _, cx| {
                let held = event.pressed_button == Some(MouseButton::Left);
                let grab = view.grab.as_mut().filter(|g| g.diff == diff && held);
                if let Some(grab) = grab.filter(|g| g.to != at) {
                    grab.to = at;
                    cx.notify();
                }
            }))
            .child(gutter)
            .child(div().flex_1().min_w_0().overflow_hidden().children(rows))
            .into_any_element()
    }

    fn note(
        &self,
        n: usize,
        (note, spot, named): (&Note, Spot, bool),
        key: Option<Key>,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (view, model) = (cx.entity(), self.model.clone());
        let (edited, id) = (note.clone(), note.id.clone());
        let edit = move |window: &mut Window, cx: &mut App| {
            let note = edited.clone();
            if let Some(key) = key.clone() {
                view.update(cx, |view, cx| view.write(key, note, window, cx));
            }
        };
        let remove = move |_: &mut Window, cx: &mut App| {
            model.update(cx, |model, cx| model.remove_note(&id, cx));
        };
        let card = jot::card(n, note, spot, named, look, edit, remove);
        div()
            .size_full()
            .px(px(14.))
            .py(px(4.))
            .child(card)
            .into_any_element()
    }

    /// A row of the diffs.
    fn item(&self, n: usize, laid: &Laid, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let model = self.model.read(cx);
        let (Some(checkout), Some((high, what))) = (model.checkout(), laid.items.all.get(n)) else {
            return Empty.into_any_element();
        };
        let sections = checkout.sections.clone();
        let said = |words: String| {
            div()
                .size_full()
                .truncate()
                .px(px(14.))
                .pt(px(9.))
                .text_size(px(12.5))
                .text_color(look.dim)
                .child(words)
        };
        match what {
            What::Pad => Empty.into_any_element(),
            What::Section(s) => div()
                .flex()
                .items_center()
                .size_full()
                .px(px(14.))
                .when(n > 0, |d| d.border_t_1().border_color(look.border))
                .text_size(px(SMALL))
                .text_color(look.dim)
                .child(sections[*s].title)
                .into_any_element(),
            What::File {
                section,
                file,
                folded,
                notes,
            } => {
                let section = &sections[*section];
                let of = (section.key(*file), &section.files[*file]);
                self.head(n, of, (*folded, *notes), look, cx)
            }
            What::Line(diff, line) => self.line(n, (*diff, *line), laid, look, cx),
            What::Gap(diff, line) => {
                let text = &laid.items.diffs[*diff].1.diff.lines[*line].text;
                div()
                    .flex()
                    .items_center()
                    .size_full()
                    .pl(px(laid.gutter))
                    .pr(px(14.))
                    .text_size(px(11.5))
                    .text_color(look.dim)
                    .child(div().min_w_0().truncate().child(format!("⋯ {text}")))
                    .into_any_element()
            }
            What::Say(words, detail) => said(words.clone())
                .id(("diff-message", n))
                .when_some(detail.clone(), |d, tip| {
                    d.tooltip(move |_, cx| cx.new(|_| feed::Tip(tip.clone().into())).into())
                })
                .into_any_element(),
            What::Picture(s, f) => {
                let section = &sections[*s];
                let (file, key) = (&section.files[*f], section.key(*f));
                let seen = see(&laid.of.root, &file.path, &file.version, cx);
                let Seen::Here(print) = seen else {
                    let words = match seen {
                        Seen::None => tr::THERE_IS_NO_PICTURE.get(),
                        _ => tr::LOADING.get(),
                    };
                    return said(words.into()).into_any_element();
                };
                let high = high - 24.;
                let wide = (print.width * high / print.height.max(1.)).min(laid.width - 28.);
                div()
                    .size_full()
                    .px(px(14.))
                    .py(px(12.))
                    .child(
                        img(print.image)
                            .id(("picture", n))
                            .debug_selector(|| "changed-picture".into())
                            .w(px(wide))
                            .h(px(high))
                            .rounded(px(7.))
                            .cursor_pointer()
                            .on_click(cx.listener(move |view, _, _, cx| view.open(&key, cx))),
                    )
                    .into_any_element()
            }
            What::Note(k, spot, named) => {
                // It belongs to the diff it stands in: the nearest line over it.
                let before = laid.items.all[..n].iter().rev();
                let mut before = before.filter_map(|i| match i.1 {
                    What::Line(diff, _) | What::Gap(diff, _) => Some(diff),
                    _ => None,
                });
                let key = before.next().map(|d| laid.items.diffs[d].0.clone());
                self.note(*k, (&laid.notes[*k], *spot, *named), key, look, cx)
            }
            What::Field => {
                let field = self.field.as_ref().map(|f| f.jot.clone());
                div()
                    .size_full()
                    .px(px(14.))
                    .py(px(5.))
                    .children(field)
                    .into_any_element()
            }
        }
    }

    /// The files, their diffs, and the line between them.
    fn body(
        &mut self,
        (width, height): (f32, f32),
        look: Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let list = self.list(cx);
        let wide = width >= WIDE;
        let laid = self.lay(if wide { width - NAMES - 1. } else { width }, window, cx);
        self.go_there(&laid, cx);
        let rows = laid.clone();
        let lines = v_virtual_list(
            cx.entity(),
            "diff",
            laid.sizes.clone(),
            move |view: &mut Self, range, _, cx| {
                let one = |n| view.item(n, &rows, look, cx);
                range.map(one).collect::<Vec<_>>()
            },
        );
        let lines = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .on_scroll(cx.listener(|view, _, _, cx| {
                view.goes = false;
                Wheel::turn(view, cx, |v| &mut v.line_wheel);
            }))
            .child(lines.track_scroll(&self.lines).size_full())
            .child(over(Scrollbar::vertical(&self.lines)));
        let high = |l: &Listed| match l {
            Listed::Section(_) => NAME,
            Listed::Name(..) => NAME,
        };
        let full: f32 = list.iter().map(high).sum::<f32>() + 8.;
        let heights = sizes(list.iter().map(high));
        let names = v_virtual_list(
            cx.entity(),
            "files",
            heights,
            move |view: &mut Self, range, _, cx| {
                let shown = list.get(range.clone()).unwrap_or_default();
                let shown = range.zip(shown);
                let one = |(n, l): (usize, &Listed)| view.name(n, l, look, cx);
                shown.map(one).collect::<Vec<_>>()
            },
        );
        let names = div()
            .relative()
            .size_full()
            .py(px(4.))
            .px(px(6.))
            .on_scroll(cx.listener(|view, _, _, cx| Wheel::turn(view, cx, |v| &mut v.file_wheel)))
            .child(names.track_scroll(&self.files).size_full())
            .child(over(Scrollbar::vertical(&self.files)));
        let body = div().flex().flex_1().min_h_0().w_full();
        if wide {
            return body
                .border_t_1()
                .border_color(look.border)
                .child(lines)
                .child(
                    div()
                        .w(px(NAMES))
                        .h_full()
                        .flex_none()
                        .border_l_1()
                        .border_color(look.border)
                        .child(names),
                );
        }
        let most = (height - 200.).max(NAME * 3.);
        let split = self.model.read(cx).desk.kept.panel.split;
        let usual = (height * 0.35).max(NAME * 4.);
        let tall = if split > 0. { split } else { usual };
        let tall = tall.min(full).min(most);
        let top = BAR + TITLE;
        body.flex_col()
            .on_drag_move(
                cx.listener(move |view, event: &DragMoveEvent<Pull>, _, cx| {
                    let at = f32::from(event.event.position.y) - top - PULL / 2.;
                    let at = at.min(full).min(most).max(NAME * 2.);
                    view.model
                        .update(cx, |model, cx| model.fit_panel(|p| p.split = at, cx));
                }),
            )
            .child(div().h(px(tall)).w_full().flex_none().child(names))
            .child(
                div()
                    .id("pull-files")
                    .debug_selector(|| "pull-files".into())
                    .flex()
                    .flex_none()
                    .items_center()
                    .w_full()
                    .h(px(PULL))
                    .cursor_row_resize()
                    .on_drag(Pull, |_, _, _, cx| cx.new(|_| Empty))
                    .child(div().h(px(1.)).w_full().bg(look.border)),
            )
            .child(lines)
    }

    /// What is said in place of the files.
    fn why(&self, cx: &App) -> Option<String> {
        let model = self.model.read(cx);
        if model.remote_machine().is_some() {
            return Some(tr::REMOTE_CHANGES_UNAVAILABLE.get().into());
        }
        if model.root().is_none() {
            return Some(tr::OPEN_THREAD_TO_SEE_ITS_CHANGES.get().into());
        }
        let checkout = model.checkout();
        let read = checkout.is_some_and(Checkout::is_read);
        let error = checkout.and_then(Checkout::error);
        let files = checkout.is_some_and(|c| !c.sections.is_empty());
        if files {
            return None;
        }
        if error.is_some() {
            return error;
        }
        if !read {
            let words = if self.is_slow { tr::LOADING.get() } else { "" };
            return Some(words.into());
        }
        let words = match checkout.map(|c| &c.view) {
            Some(View::Commit(..)) => tr::NO_FILES_CHANGED_IN_THIS_COMMIT.get(),
            Some(View::Turn { .. }) => checkout?.review_empty(),
            _ => tr::WORK_TREE_CLEAN.get(),
        };
        Some(words.into())
    }
}

/// “Send 3”, or nothing while there is nothing to send.
pub fn send_button<V: 'static>(
    of: &Entity<Model>,
    focus: &FocusHandle,
    look: Look,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    let (model, to) = (of.read(cx), of.clone());
    let count = model.desk.kept.notes.waiting(&model.root()?).count();
    if count == 0 {
        return None;
    }
    let send = div()
        .id("send-notes")
        .debug_selector(|| "send-notes".into())
        .flex()
        .flex_none()
        .items_center()
        .h(px(26.))
        .px(px(10.))
        .rounded(px(7.))
        .bg(look.text)
        .text_size(px(SMALL))
        .text_color(look.back)
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .child(format!("{} {count}", tr::SEND.get()));
    let lines = |m: &Model, _: &str| -> Lines { send_lines(m).into() };
    let destination = model.desk.shown_row().is_some_and(|row| {
        row.terminal.is_some()
            || (model.desk.page.chat().is_some() && !talk::snapshot::is_view(&row.chat))
    });
    Some(if destination {
        send.on_click(move |_, _, cx| to.update(cx, |_, cx| cx.emit(Happened::Notes)))
            .into_any_element()
    } else {
        beside_button(
            send,
            "send-notes",
            menu::Side::Under,
            Some(focus),
            of,
            lines,
            cx,
        )
        .into_any_element()
    })
}

fn open_button(id: gpui::ElementId, look: Look) -> gpui::Stateful<gpui::Div> {
    button(id, "external-link", tr::OPEN_FILE.get(), look)
}

/// A bar that comes over what it scrolls.
pub fn over(bar: Scrollbar) -> gpui::Div {
    div().absolute().inset_0().child(bar)
}

/// The picture of a changed file, as it is in this version of it.
fn see(root: &str, path: &str, version: &str, cx: &mut App) -> Seen {
    let mut hash = DefaultHasher::new();
    version.hash(&mut hash);
    let whole = format!("{root}/{path}");
    Prints::see(&whole, hash.finish(), Room::Whole, cx)
}

impl Render for ChangesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _cost = feed::perf::sample("changes", cx);
        let look = Look::of(cx);
        self.resume(window, cx);
        let model = self.model.read(cx);
        let checkout = model.checkout();
        let before = checkout.is_some_and(|c| c.before.is_some());
        let waits = model.root().is_some() && !checkout.is_some_and(Checkout::is_read);
        self.wait(waits, before, cx);
        let model = self.model.read(cx);
        let room = crate::shell::room(model, window, look);
        let width = model.desk.kept.panel.width(true, room);
        let height = f32::from(window.viewport_size().height) - BAR;
        let remote = model.remote_machine().is_some();
        let body = match self.why(cx) {
            Some(words) if remote => {
                let body = self
                    .remote
                    .show(&self.model, Tab::Changes, window, cx)
                    .unwrap_or_else(|| empty(words, look).into_any_element());
                div()
                    .size_full()
                    .debug_selector(|| "remote-changes".into())
                    .child(body)
            }
            Some(words) => {
                let detail = model
                    .checkout()
                    .and_then(|c| c.error.as_ref())
                    .and_then(crate::words::git_detail);
                div().size_full().child(
                    empty(words.clone(), look)
                        .id("changes-message")
                        .role(gpui::Role::Status)
                        .aria_label(words)
                        .when_some(detail, |d, tip| {
                            d.tooltip(move |_, cx| cx.new(|_| feed::Tip(tip.clone().into())).into())
                        }),
                )
            }
            None => self.body((width, height), look, window, cx),
        };
        div()
            .id("changes")
            .debug_selector(|| "changes".into())
            .key_context("Changes")
            // A press brings the keyboard here, so that the key that closes takes
            // the panel and not the thread beside it.
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .text_size(px(13.))
            .text_color(look.text)
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, _, window, cx| view.drop(window, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _, window, cx| view.drop(window, cx)),
            )
            // One that was dragged only a little stays where it was.
            .on_drop(|_: &ExternalPaths, _, _| {})
            .when(!remote, |d| d.child(self.title(look, cx)))
            .children(self.search_bar(look, cx))
            .children(self.guide_bar(look, cx))
            .children(self.review_bar(look, cx))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feed::code::Tone;

    #[test]
    fn colours_of_a_line_go_with_its_changed_words() {
        let look = Look::light();
        let tones = vec![(0..3, Tone::Word), (4..9, Tone::Text)];
        let told = |part: Range<usize>, words: &[(u32, u32)], back| {
            let all = inks(part, &tones, words, look, back).into_iter();
            all.map(|(r, s)| (r, s.color.is_some(), s.background_color.is_some()))
                .collect::<Vec<_>>()
        };
        let back = Some(look.good);
        assert_eq!(
            told(0..12, &[(2, 6), (10, 12)], back),
            [
                (0..2, true, false),
                (2..3, true, true),
                (3..4, false, true),
                (4..6, true, true),
                (6..9, true, false),
                (10..12, false, true)
            ]
        );
        // The second row of a long line has its own part of them.
        assert_eq!(
            told(5..12, &[(2, 6)], back),
            [(0..1, true, true), (1..4, true, false)]
        );
        assert_eq!(told(3..4, &[(3, 4)], None), []);
    }
}
