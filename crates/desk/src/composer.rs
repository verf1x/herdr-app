//! The message field with all that stands over it: what is asked, what waits
//! for the end of the turn, the tasks of the agent.

pub(crate) mod answer_files;
pub(crate) mod chips;
mod commands;
mod comments;
pub(crate) mod delegate;
mod dock;
mod goals;
mod later;
mod markup;
pub(crate) mod parked;
mod picture;
mod secrets;

use crate::card;
use crate::choices::*;
use crate::desk::{Draft, Page, Press, press};
use crate::hints::{self, Recall};
use crate::keys::{MessageKey, bind_local, message_key_free, send_key};
use crate::menu::{self, Side, on_button};
use crate::model::{Happened, Model};
use crate::notes::{self, Note};
use crate::offer::Offer;
use crate::walk::{Walk, refuse};
use crate::words::{effort, name, tilde};
use feed::acts;
use feed::icons::icon;
use feed::lang::book as tr;
use feed::look::{Look, SMALL, TEXT};
use feed::{Tip, button};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, ExternalPaths, Focusable, FontWeight, KeyBinding,
    MouseButton, PathPromptOptions, SharedString, Stateful, Window, actions, div, img, px,
};
use gpui_base::input::{Enter, InputEditsEvent, InputEvent, Paste, Textarea, TextareaState};
use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;
use talk::*;

/// Lines the field grows to before it scrolls.
const LINES: usize = 12;
/// A paste of so many letters becomes a file.
const LONG: usize = 20_000;
/// In a field narrower than this only the shield says what the access is.
const NARROW: f32 = 400.;
/// And in this one the model is told without its effort.
const TIGHT: f32 = 330.;
/// Below this width the glass controls wrap into two rows.
const STACK: f32 = 360.;
/// Above this percentage of the context the bar turns red.
const FULL: u128 = 85;

actions!(
    field,
    [
        HintUp, HintDown, HintTake, HintTab, HintClose, RecallBack, RecallOn, SendNow, SendDraft,
        SteerDraft, IgnoreLine
    ]
);

pub struct Composer {
    dock: dock::Dock,
    pub(crate) model: Entity<Model>,
    field: Entity<TextareaState>,
    markup: markup::Markup,
    files: Vec<String>,
    /// End of the current draft's clipboard reads, in paste order.
    pub(crate) last_paste: Option<(u64, async_channel::Receiver<()>)>,
    later: later::Later,
    goals: goals::Goals,
    /// The way through the ask on the screen.
    pub(crate) walk: Option<Walk>,
    pub(crate) reading_answer: Option<u64>,
    /// The card lives on this parent, even when the child is also open
    /// in its own right. The target itself is always in the walk.
    parent: Option<String>,
    pub(crate) tasks_open: bool,
    /// The list of tasks the person took away, until it changes.
    pub(crate) tasks_off: Option<(String, Vec<Task>)>,
    pub(crate) jobs_open: bool,
    /// The command whose output is shown, and what reads it.
    pub(crate) job: Option<String>,
    pub(crate) watches: Option<gpui::Task<()>>,
    /// How wide the field is on the screen.
    wide: Rc<Cell<f32>>,
    over_controls: bool,
    dim_controls: Option<gpui::Task<()>>,
    /// The field holds the draft of another page until it was filled anew.
    filling: bool,
    /// The words before the last change.
    was: String,
    /// The list of commands or files over the field.
    offer: Offer,
    recall: Recall,
    /// Comments on the code that the person took off, by the chat.
    quiet: HashSet<(Option<String>, String)>,
    /// The send that is still locating its comments on disk.
    locating: Option<u64>,
}

pub fn keys(cx: &mut App) {
    // Before the field, which has the same keys for its cursor.
    let context = Some("ModifiedSend > Input");
    if message_key_free("enter") {
        cx.bind_keys([KeyBinding::new(
            "enter",
            Enter {
                secondary: false,
                shift: true,
            },
            context,
        )]);
    }
    let now = send_key(true, true);
    if message_key_free(now) {
        cx.bind_keys([KeyBinding::new(now, SendNow, context)]);
    }
    let field = "MessageField > Input";
    if crate::keys::disabled("shift-enter") {
        cx.bind_keys([KeyBinding::new("shift-enter", IgnoreLine, Some(field))]);
    }
    for (key, action) in crate::keys::custom() {
        match action {
            MessageKey::Send => bind_local(&key, SendDraft, field, cx),
            MessageKey::Now => bind_local(&key, SteerDraft, field, cx),
            MessageKey::Line => bind_local(
                &key,
                Enter {
                    secondary: false,
                    shift: true,
                },
                field,
                cx,
            ),
            MessageKey::Stop => {
                for context in ["Desk", "Desk > Input"] {
                    bind_local(&key, crate::shell::StopAgent, context, cx);
                }
            }
            _ => {}
        }
    }
    for context in ["EmptyField > Input", "Recall > Input"] {
        for key in MessageKey::Earlier.chords(false) {
            bind_local(&key, RecallBack, context, cx);
        }
        for key in MessageKey::Later.chords(false) {
            bind_local(&key, RecallOn, context, cx);
        }
    }
    cx.bind_keys([
        KeyBinding::new("up", HintUp, Some("Hints > Input")),
        KeyBinding::new("down", HintDown, Some("Hints > Input")),
        KeyBinding::new("enter", HintTake, Some("Hints > Input")),
        KeyBinding::new("tab", HintTab, Some("Hints > Input")),
        KeyBinding::new("escape", HintClose, Some("Hints > Input")),
    ]);
}

impl Composer {
    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, LINES)
                .submit_on_enter(true)
        });
        cx.subscribe_in(
            &field,
            window,
            |composer: &mut Self, _, event, window, cx| match event {
                InputEvent::PressEnter { shift: true, .. } => {}
                InputEvent::PressEnter { secondary, .. } => {
                    let modified = composer.model.read(cx).desk.send_modified();
                    let now = *secondary && !modified;
                    // The input itself still dispatches Enter for a disabled key.
                    if (!modified || *secondary) && message_key_free(send_key(modified, now)) {
                        composer.enter(now, window, cx);
                    }
                }
                InputEvent::Change => {}
                InputEvent::Blur => {
                    composer.dim_controls = None;
                    cx.notify();
                }
                _ => cx.notify(),
            },
        )
        .detach();
        cx.subscribe_in(
            &field,
            window,
            |composer: &mut Self, _, edits: &InputEditsEvent, window, cx| {
                composer.input(Some(edits), window, cx);
            },
        )
        .detach();
        cx.subscribe_in(
            &model,
            window,
            |composer: &mut Self, _, event, window, cx| match event {
                Happened::Page => composer.fill(window, cx),
                Happened::Field => {
                    if composer.model.read(cx).desk.page.terminal().is_none() {
                        composer.focus(window, cx)
                    }
                }
                Happened::Notes => composer.locate(comments::Origin::Panel, window, cx),
                Happened::RenameResult(..)
                | Happened::Recall(..)
                | Happened::TitleSuggestion(..)
                | Happened::ReturnTerminal(_)
                | Happened::UnreadConsole(..)
                | Happened::ReturnConsole(_)
                | Happened::EndConsole(_)
                | Happened::FocusTerminal
                | Happened::Attention(..)
                | Happened::Language
                | Happened::Themes
                | Happened::Fonts
                | Happened::ClassicInterface(_)
                | Happened::Zoom(_)
                | Happened::Give(_)
                | Happened::Given(_)
                | Happened::Machines
                | Happened::Terminal(_)
                | Happened::Vacated(_)
                | Happened::PasteAgent { .. }
                | Happened::Picture(..)
                | Happened::LinkMenu(..)
                | Happened::Transfer(..)
                | Happened::FeedMenu(..)
                | Happened::File(_)
                | Happened::Disk(_)
                | Happened::Updates
                | Happened::Ports(_)
                | Happened::Tools(_)
                | Happened::Merge(..)
                | Happened::Ahead(_) => {}
                Happened::Rewrite => {
                    composer.fill(window, cx);
                    composer.focus(window, cx);
                }
                Happened::TerminalQuote(to, text) => {
                    if composer.model.read(cx).draft_target().as_ref() == Some(to) {
                        composer.terminal_quote(text, window, cx);
                    }
                }
                Happened::Append(draft) => {
                    let new = composer.draft(cx).before(draft.clone());
                    composer.put(new, window, cx);
                    composer.focus(window, cx);
                }
                Happened::ReviewDraft(target, text) => {
                    if composer.model.read(cx).draft_target().as_ref() != Some(target) {
                        return;
                    }
                    if !composer.draft(cx).is_empty() {
                        composer
                            .model
                            .update(cx, |m, cx| m.say(tr::REVIEW_PARK_FIRST.get().into(), cx));
                        return;
                    }
                    composer.replace_draft(
                        Draft {
                            text: text.clone(),
                            files: Vec::new(),
                        },
                        window,
                        cx,
                    );
                    composer.focus(window, cx);
                }
                Happened::Words(draft) => {
                    let new = draft.clone().before(composer.draft(cx));
                    composer.put(new, window, cx);
                    composer.focus(window, cx);
                }
            },
        )
        .detach();
        cx.observe(&model, |composer: &mut Self, _, cx| {
            composer.look(cx);
            // The list closes with the last of them.
            if composer.jobs_open {
                let here = composer.model.read(cx).here();
                let mut jobs = here.iter().flat_map(|o| &o.head.jobs);
                composer.jobs_open = jobs.any(|j| j.back);
            }
            composer.offer.fill(composer.model.read(cx));
            cx.notify();
        })
        .detach();
        let mut composer = Self {
            dock: dock::Dock::default(),
            model,
            offer: Offer::new(field.clone(), false),
            markup: Default::default(),
            field,
            files: vec![],
            last_paste: None,
            later: Default::default(),
            goals: Default::default(),
            walk: None,
            reading_answer: None,
            parent: None,
            tasks_open: false,
            tasks_off: None,
            jobs_open: false,
            job: None,
            watches: None,
            wide: Rc::new(Cell::new(f32::MAX)),
            over_controls: false,
            dim_controls: None,
            filling: false,
            was: String::new(),
            recall: Recall::default(),
            quiet: HashSet::new(),
            locating: None,
        };
        composer.fill(window, cx);
        composer
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).in_snapshot() {
            return;
        }
        self.field.focus_handle(cx).focus(window, cx);
    }

    pub fn has_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        self.field.focus_handle(cx).is_focused(window)
    }

    pub fn empty_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        self.has_focus(window, cx)
            && self.field.read(cx).value().is_empty()
            && !self.offer.is_open()
    }

    /// A letter that was typed elsewhere in the window.
    pub fn type_in(&mut self, letter: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).in_snapshot() {
            return;
        }
        self.focus(window, cx);
        self.field
            .update(cx, |field, cx| field.replace(letter.to_owned(), window, cx));
    }

    pub fn draft(&self, cx: &gpui::App) -> Draft {
        let field = self.field.read(cx);
        let mut draft = Draft {
            text: field.value().to_string(),
            files: self.files.clone(),
        };
        chips::attached(field, &mut draft);
        draft
    }

    /// Choosing a different draft in the same conversation retires any
    /// pending file selections, captures or clipboard reads for the old one.
    fn replace_draft(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        self.model.update(cx, Model::new_target);
        self.put(draft, window, cx);
    }

    /// Puts words into the field, with the cursor after them.
    fn put(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        self.recall.changed(&draft.text);
        self.files = draft.files;
        self.was = draft.text.clone();
        let content = self.restore_chips(draft.text, cx);
        self.offer.close();
        self.field.update(cx, |field, cx| {
            let end = content.text().len();
            field.set_value(content, window, cx);
            field.set_selected_range(end..end, cx);
        });
        self.changed(cx);
    }

    pub(crate) fn end_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.model.update(cx, |m, cx| m.end_edit(cx));
        self.fill(window, cx);
    }

    /// The draft of the page that is on the screen now.
    pub(crate) fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dim_controls = None;
        self.recall = Recall::default();
        let model = self.model.read(cx);
        let draft = model
            .edit()
            .map(|(_, d)| d.clone())
            .unwrap_or_else(|| model.desk.draft());
        self.filling = true;
        self.put(draft, window, cx);
        self.filling = false;
        self.tasks_open = false;
        self.jobs_open = false;
        self.watch_job(None, cx);
        self.look(cx);
    }

    /// Capture the actual clipboard text before replacement. Comparing
    /// strings afterwards cannot disambiguate repeated text or a selection.
    pub(crate) fn paste_long(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if text.len() < LONG || text.chars().nth(LONG - 1).is_none() {
            return false;
        }
        let Some(file) = self.model.update(cx, |m, cx| m.keep_paste(text, cx)) else {
            return false;
        };
        self.attach_paste(file, None, window, cx);
        true
    }

    fn attach_paste(
        &mut self,
        file: String,
        inserted: Option<std::ops::Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Let the editor move the surviving tokens and record the ones
        // removed by the selection. Only the new file belongs in the tray.
        self.files.push(file);
        self.offer.close();
        self.was = self.field.update(cx, |field, cx| {
            if let Some(range) = inserted {
                // A direct input commit has already put these words in
                // history. Undo must not turn them into a second file.
                field.set_selected_range(range, cx);
                field.replace("", window, cx);
                let cursor = field.selected_range();
                field.set_value(field.content(), window, cx);
                field.set_selected_range(cursor, cx);
            } else {
                field.replace("", window, cx);
            }
            field.value().to_string()
        });
        self.recall.changed(&self.was);
        self.changed(cx);
    }

    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input(None, window, cx);
    }

    /// After every change of the words, by the keyboard, a paste or an undo.
    fn input(
        &mut self,
        edits: Option<&InputEditsEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = self.field.read(cx);
        let now = field.value().to_string();
        let was = std::mem::replace(&mut self.was, now.clone());
        if was == now {
            // Pasting a token's exact words replaces it with plain text.
            // Undo and redo can likewise change only the annotations.
            return self.changed(cx);
        }
        self.recall.changed(&now);
        // A direct commit can repeat the text it replaces. Trust its exact
        // byte range. Some input methods report the entire buffer instead.
        let pasted = match edits.map(InputEditsEvent::edits) {
            Some([(edit, _)]) if edit.new_end_byte - edit.start_byte < LONG => None,
            Some([(edit, after)])
                if (edit.start_byte != 0 || edit.new_end_byte != after.len())
                    && after == field.text() =>
            {
                let range = edit.start_byte..edit.new_end_byte;
                (now[range.clone()].chars().count() >= LONG).then_some(range)
            }
            _ => hints::pasted(&was, &now, LONG),
        };
        if let Some(range) = pasted
            && !field
                .tokens()
                .iter()
                .any(|token| token.range().start < range.end && range.start < token.range().end)
            && let Some(file) = self
                .model
                .update(cx, |model, cx| model.keep_paste(&now[range.clone()], cx))
        {
            return self.attach_paste(file, Some(range), window, cx);
        }
        self.changed(cx);
        self.offer.look(&self.model, cx);
        if self.offer.is_open() {
            self.dim_controls = None;
        } else if edits.is_some()
            && !self.over_controls
            && Look::of(cx).stillglass
            && self.field.focus_handle(cx).is_focused(window)
        {
            // Replacing the task cancels the previous wakeup.
            self.dim_controls = Some(cx.spawn(async move |composer, cx| {
                let pause = std::time::Duration::from_millis(2800);
                cx.background_executor().timer(pause).await;
                let _ = composer.update(cx, |composer, cx| {
                    composer.dim_controls = None;
                    cx.notify();
                });
            }));
            cx.notify();
        }
    }

    fn take_hint(
        &mut self,
        row: Option<usize>,
        tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((wanted, pick)) = self.offer.delegation(row) {
            return self.review_delegate(wanted, pick, window, cx);
        }
        let run = self.offer.executes(row, tab, cx);
        if self.offer.take(row, window, cx) {
            self.typed(window, cx);
            if run && self.run_command(window, cx) {
                return;
            }
        }
        self.focus(window, cx);
        cx.notify();
    }

    fn close_hints(&mut self, cx: &mut Context<Self>) {
        self.offer.close();
        cx.notify();
    }

    pub(crate) fn share(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.model.read(cx).has_receipts()
            && (self.locating.is_some()
                || !self.notes(cx).is_empty()
                || self.model.read(cx).desk.draft() != self.draft(cx))
        {
            self.model
                .update(cx, |m, cx| m.say(tr::SHARE_PLAIN.get().into(), cx));
            return;
        }
        crate::model::share::open(&self.model, window, cx);
    }

    /// The arrows go through what the person said here.
    fn recall(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let words = {
            let here = self.model.read(cx).here();
            let feed = here.map(|o| o.feed.read(cx));
            let said: Vec<&str> = feed.iter().flat_map(|f| f.latest().said()).collect();
            self.recall.step(back, &said)
        };
        if let Some(text) = words {
            let files = self.files.clone();
            self.replace_draft(Draft { text, files }, window, cx);
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.markup.changed();
        if !self.filling {
            let draft = self.draft(cx);
            let chips = self.saved_chips(cx);
            self.model.update(cx, |model, cx| {
                if model.update_edit(&draft) || model.desk.page.terminal().is_some() {
                    return;
                }
                let key = model.desk.page.chat().unwrap_or_default();
                let was = model
                    .desk
                    .kept
                    .chips
                    .get(key)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let changed = was != chips;
                if changed {
                    if chips.is_empty() {
                        model.desk.kept.chips.remove(key);
                    } else {
                        model.desk.kept.chips.insert(key.into(), chips);
                    }
                }
                let previous = model.desk.draft();
                if previous.text.is_empty() && !draft.text.is_empty() {
                    model.supersede_command();
                }
                let edited = previous != draft;
                if edited {
                    model.desk.keep_draft(draft);
                    model.start_ahead(cx);
                }
                if changed || edited {
                    model.save(cx);
                }
            });
        }
        cx.notify();
    }

    /// Follows what is asked: another ask begins from its first question.
    fn look(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let open = model.here();
        let child = open.and_then(|open| {
            model
                .desk
                .rows()
                .iter()
                .filter(|r| r.parent.as_ref() == Some(&open.chat) && !r.child_asks.is_empty())
                .min_by_key(|r| r.opened)
        });
        let parent = child.and_then(|r| r.parent.as_deref());
        let asks = match child {
            Some(row) => Some(&row.child_asks),
            None => open.map(|o| &o.head.asks),
        };
        let chat = child
            .map(|r| r.chat.as_str())
            .or_else(|| model.desk.page.chat());
        let turn = chat
            .and_then(|id| model.desk.row(id))
            .map_or(0, |row| row.turn);
        let form = open.map(|o| o.form(child.is_some()));
        let previous = form.and_then(|f| f.take());
        let current = self
            .walk
            .as_ref()
            .filter(|w| form.is_some_and(|f| f.current(&w.card)))
            .or(previous.as_ref())
            .filter(|w| Some(w.card.chat.as_str()) == chat);
        let on_screen =
            |a: &&Ask| current.is_some_and(|w| w.card.turn == turn && *a == &w.card.ask);
        // The one on the screen stays, whoever asks next; the agent itself
        // comes before those that work for it.
        let ask = asks.and_then(|asks| {
            let own = || asks.iter().find(|a| a.from.is_none());
            asks.iter().find(on_screen).or_else(own).or(asks.first())
        });
        let matches = |w: &Walk| {
            Some(w.card.chat.as_str()) == chat
                && w.card.turn == turn
                && ask == Some(&w.card.ask)
                && w.files.as_ref().is_none_or(|selection| {
                    model
                        .desk
                        .row(&w.card.chat)
                        .and_then(|row| answer_files::target(row, &w.card.ask))
                        .as_ref()
                        == Some(&selection.expected)
                })
        };
        let same = match (ask, &self.walk) {
            (Some(_), Some(walk)) => form.is_some_and(|f| f.current(&walk.card)) && matches(walk),
            (None, None) => true,
            _ => false,
        };
        if !same {
            if let Some(old) = self.walk.take() {
                model.keep_form(self.parent.as_deref(), old);
            }
            self.walk = ask.zip(chat).map(|(ask, chat)| {
                let now = Instant::now();
                match previous {
                    Some(w) if matches(&w) => w.returning(now),
                    _ => Walk::new(chat, ask, turn, now),
                }
            });
            self.parent = parent.map(str::to_owned);
            if let Some((form, walk)) = form.zip(self.walk.as_ref()) {
                form.follow(walk);
            }
        }
        if let Some(files) = self.walk.as_mut().and_then(|w| w.files.as_mut()) {
            files.invalidate();
        }
        cx.notify();
    }

    pub(crate) fn child(&self) -> Option<&str> {
        self.parent.as_ref()?;
        Some(&self.walk.as_ref()?.card.chat)
    }

    pub(crate) fn ask<'a>(&self, cx: &'a gpui::App) -> Option<&'a Ask> {
        let walk = self.walk.as_ref()?;
        let model = self.model.read(cx);
        if !model
            .here()?
            .form(self.parent.is_some())
            .current(&walk.card)
        {
            return None;
        }
        let asks = match &self.parent {
            Some(parent) => {
                let row = model.desk.row(&walk.card.chat)?;
                if row.parent.as_ref() != Some(parent) || model.desk.page.chat()? != parent {
                    return None;
                }
                &row.child_asks
            }
            None if model.desk.page.chat()? == walk.card.chat => &model.here()?.head.asks,
            None => return None,
        };
        if model
            .desk
            .row(&walk.card.chat)
            .is_some_and(|row| row.turn != walk.card.turn)
        {
            return None;
        }
        asks.iter().find(|a| *a == &walk.card.ask)
    }

    fn can_answer(&self, cx: &App) -> bool {
        self.can_edit_answer(cx)
            && self
                .walk
                .as_ref()
                .and_then(|w| w.files.as_ref())
                .is_none_or(answer_files::Selection::ready)
    }

    fn can_edit_answer(&self, cx: &App) -> bool {
        let model = self.model.read(cx);
        !model.restarting()
            && self.answer_file_state_ok(cx)
            && self.walk.as_ref().is_some_and(|w| {
                !model.answering(&w.card.chat, &w.card.ask.id) && self.ask(cx).is_some()
            })
    }

    fn status(&self, cx: &gpui::App) -> Status {
        // The row knows of a message that still waits for its agent to start.
        let row = self.model.read(cx).desk.open();
        row.map_or(Status::Idle, |r| r.status)
    }

    /// Comments on the code that go with the next message.
    fn notes(&self, cx: &App) -> Vec<Note> {
        let model = self.model.read(cx);
        let chat = model.desk.page.chat().map(str::to_owned);
        let mut notes = model.notes_here();
        notes.retain(|n| {
            !self.quiet.contains(&(chat.clone(), n.id.clone()))
                && !self
                    .walk
                    .as_ref()
                    .is_some_and(|walk| walk.earlier.contains(n))
        });
        notes
    }

    /// The words with the comments after them, as the agent gets them.
    fn told(&self, text: &str, notes: &[(Note, notes::Spot)], cx: &App) -> String {
        if notes.is_empty() {
            return text.trim().to_owned();
        }
        let desk = &self.model.read(cx).desk;
        let home = desk.shown_row().map_or(&desk.kept.folder, |r| &r.folder);
        notes::with(text.trim(), notes, home)
    }

    /// “Send” beside the code: all comments of what is shown there, also those
    /// that were taken off here.
    fn send_notes(&mut self, notes: notes::Located, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        if let Some(lease) = model.desk.shown_row().and_then(|r| r.terminal.clone()) {
            let ids = notes.iter().map(|(n, _)| n.id.clone()).collect();
            let words = self.told("", &notes, cx);
            self.model
                .update(cx, |m, cx| m.paste_agent(lease, words, ids, cx));
            return;
        }
        if model.desk.page.terminal().is_some()
            || model.desk.page.chat().is_some_and(talk::snapshot::is_view)
        {
            let words = self.told("", &notes, cx);
            self.model
                .update(cx, |m, cx| m.copy_for_terminal(words, cx));
            return;
        }
        let chat = model.desk.page.chat().map(str::to_owned);
        self.quiet.retain(|q| q.0 != chat);
        // They answer no question, and what is half written may be the answer.
        if self.walk.is_none() && model.edit().is_none() {
            return self.post(notes, false, window, cx);
        }
        let ids: Vec<String> = notes.iter().map(|(n, _)| n.id.clone()).collect();
        let text = self.told("", &notes, cx);
        self.model.update(cx, |model, cx| {
            model.send_with_notes(Draft::default(), text, ids, false, cx);
        });
    }

    /// What the round button does: with an empty field it stops the turn, even
    /// when there are comments to send.
    fn press(&self, cx: &gpui::App) -> Press {
        let idle = self.status(cx) == Status::Idle;
        let has_notes = idle && !self.notes(cx).is_empty();
        self.press_with(has_notes, cx)
    }

    fn press_with(&self, has_notes: bool, cx: &gpui::App) -> Press {
        if self.model.read(cx).restarting() {
            return Press::Nothing;
        }
        let draft = self.draft(cx);
        // Words with files are a message, not an answer.
        let asks = self.parent.is_none()
            && self.walk.is_some()
            && draft.files.is_empty()
            && self.model.read(cx).desk.next_agent().is_none();
        let empty = draft.is_empty() && !has_notes;
        if self.model.read(cx).edit().is_some() {
            return match empty {
                true => Press::Nothing,
                false => Press::Send,
            };
        }
        // The next agent receives a queued handoff. The current agent's
        // controls and the shortcut for steering do not apply to it.
        if !empty && self.model.read(cx).desk.next_agent().is_some() {
            return Press::Send;
        }
        if asks && !self.can_answer(cx) {
            return Press::Nothing;
        }
        press(empty, self.status(cx), asks)
    }

    /// Enter in the field, or a press on the round button. `now`: into the turn that goes on.
    pub fn enter(&mut self, now: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.dim_controls = None;
        if !self.delegation_ok(cx) {
            return;
        }
        // A command never answers a question or takes the pending notes.
        if self.run_command(window, cx) {
            return;
        }
        self.locate(comments::Origin::Field { now }, window, cx);
    }

    fn post(
        &mut self,
        notes: notes::Located,
        now: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model.read(cx).in_snapshot() || !self.delegation_ok(cx) {
            return;
        }
        // Preserve the draft, edited message, attachments and pending
        // comments. Reconnecting never implies consent to send them.
        if self.model.read(cx).restarting() {
            return;
        }
        let draft = self.draft(cx);
        let ids: Vec<String> = notes.iter().map(|(n, _)| n.id.clone()).collect();
        let empty = draft.is_empty() && notes.is_empty();
        if let Some(instead) = self.model.read(cx).edit().map(|(id, _)| id.to_owned()) {
            if !empty {
                let said = self.told(&draft.text, &notes, cx);
                self.end_edit(window, cx);
                self.model
                    .update(cx, |model, cx| model.rewrite(instead, draft, said, ids, cx));
            }
            return;
        }
        if now && empty {
            let undo = self.model.read(cx).here().and_then(|o| {
                o.head
                    .later
                    .as_ref()
                    .filter(|p| p.undo)
                    .map(|p| (o.chat.clone(), p.message.id.clone()))
            });
            if let Some((chat, id)) = undo {
                self.model.update(cx, |m, cx| m.early(&chat, &id, cx));
                return;
            }
            // Only a click on the warning may interrupt the outgoing agent.
            // A queued handover can outlive the choice in the field.
            self.model.update(cx, |model, cx| {
                if model.desk.next_agent().is_none()
                    && let Some(open) = model.here()
                    && let Some(first) = open.head.queue.iter().find(|m| !m.now)
                {
                    model.send_queued(first.id.clone(), None, cx);
                }
            });
            return;
        }
        match self.press_with(!notes.is_empty(), cx) {
            Press::Reply => return self.reply(notes, window, cx),
            Press::Nothing | Press::Stop => return,
            Press::Send | Press::Later => {}
        }
        if !now
            && notes.is_empty()
            && self.model.read(cx).desk.kept.undo_send
            && dispatch::ordinary(&draft.text, &draft.files)
            && let Some(to) = self.model.read(cx).schedule_target()
        {
            self.stage_draft(draft, dispatch::When::Undo(feed::now()), to, window, cx);
            return;
        }
        let said = self.told(&draft.text, &notes, cx);
        // Taken out first: with a new thread the page changes under it.
        self.model
            .update(cx, |model, _| model.desk.keep_draft(Draft::default()));
        if self.model.update(cx, |model, cx| {
            model.send_with_notes(draft.clone(), said, ids, now, cx)
        }) {
            self.put(Draft::default(), window, cx);
        } else {
            self.model
                .update(cx, |model, _| model.desk.keep_draft(draft));
        }
    }

    /// The words in the field answer what is asked.
    fn reply(&mut self, notes: notes::Located, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.ask(cx).cloned() else {
            return;
        };
        let draft = self.draft(cx);
        let words = self.told(&draft.text, &notes, cx);
        let notes = notes.into_iter().map(|(note, _)| note).collect();
        let answer = match &ask.what {
            AskWhat::Questions { questions } => {
                let walk = self.walk.as_mut().expect("there is an ask");
                walk.next(questions, Some(&words), Instant::now())
            }
            _ => Some(refuse(&words)),
        };
        self.put(Draft::default(), window, cx);
        self.answer(answer, draft, notes, cx);
    }

    /// A press on the card. One right after it appeared was meant for another.
    pub(crate) fn pick(&mut self, option: Option<usize>, cx: &mut Context<Self>) {
        if !self.can_answer(cx) {
            return;
        }
        let now = Instant::now();
        let Some(ask) = self.ask(cx).cloned() else {
            return;
        };
        let AskWhat::Questions { questions } = &ask.what else {
            return;
        };
        let walk = self.walk.as_mut().filter(|w| w.is_ready(now));
        let Some(walk) = walk else { return };
        let answer = match option {
            Some(option) => walk.pick(questions, option, now),
            None => walk.next(questions, None, now),
        };
        self.answer(answer, Draft::default(), vec![], cx);
    }

    pub(crate) fn say(&mut self, answer: Answer, cx: &mut Context<Self>) {
        if self.can_answer(cx)
            && self
                .walk
                .as_ref()
                .is_some_and(|w| w.is_ready(Instant::now()))
        {
            self.answer(Some(answer), Draft::default(), vec![], cx);
        }
    }

    fn answer(
        &mut self,
        answer: Option<Answer>,
        words: Draft,
        notes: Vec<Note>,
        cx: &mut Context<Self>,
    ) {
        let Some(walk) = &mut self.walk else { return };
        if let Some(answer) = answer {
            self.model.update(cx, |model, cx| {
                let earlier = walk
                    .earlier
                    .iter()
                    .filter(|n| model.desk.kept.notes.all.contains(n));
                let ids = earlier.chain(notes.iter()).map(|n| n.id.clone()).collect();
                model.answer(walk, answer, words, ids, cx);
            });
        } else {
            walk.earlier.extend(notes);
        }
        cx.notify();
    }

    // Convert only names from outside the window. An existing draft
    // already uses the engine's names, even after a failed send.
    fn attachment_name(p: &std::path::Path) -> Option<String> {
        let file = p.to_str()?;
        if let Some(guest) = client::wsl::current() {
            guest.paths.from_windows(file)?;
            Some(client::place::wire(p))
        } else if crate::launch::in_wsl() {
            crate::pasted::wsl::here(file).map(|name| name.into_owned())
        } else {
            Some(file.to_owned())
        }
    }

    fn unreachable_attachment(&self, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            model.field_issue = Some((
                tr::COULD_NOT_CHOOSE_FILES.get().into(),
                Some(tr::REMOTE_FILES_UNAVAILABLE.get().into()),
            ));
            cx.notify();
        });
    }

    pub fn attach(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if self.model.read(cx).in_snapshot() {
            return;
        }
        self.model.update(cx, Model::begin_action);
        let names = paths
            .iter()
            .map(|p| Self::attachment_name(p))
            .collect::<Option<Vec<_>>>();
        let Some(names) = names else {
            self.unreachable_attachment(cx);
            return;
        };
        let mut draft = Draft {
            text: String::new(),
            files: std::mem::take(&mut self.files),
        };
        draft.attach(names);
        self.files = draft.files;
        self.changed(cx);
    }

    fn choose_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let action = self.model.update(cx, Model::begin_action);
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |composer, cx| {
            let chosen = paths.await;
            let _ = composer.update_in(cx, |composer, window, cx| {
                // A native dialog can finish after a send or a page switch.
                if composer.model.read(cx).field_action != action {
                    return;
                }
                match chosen {
                    Ok(Ok(Some(paths))) => composer.attach(&paths, cx),
                    Ok(Err(error)) => composer.model.update(cx, |model, cx| {
                        let message = tr::COULD_NOT_CHOOSE_FILES.get();
                        model.field_issue = Some((message.into(), Some(error.to_string())));
                        cx.notify();
                    }),
                    Ok(Ok(None)) | Err(_) => {}
                }
                composer.focus(window, cx);
            });
        })
        .detach();
    }

    // What is drawn.

    fn files(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Attachment controls follow herdr-kit@0fe9b6676509f299e2064c234807dfd3fac2f44e
        // (composer.js, MIT, see licenses/herdr-kit-MIT.txt).
        let chips = self.files.iter().enumerate().map(|(n, path)| {
            let removed = path.clone();
            let off = button(("off", n).into(), "x", tr::REMOVE.get(), look)
                .debug_selector(|| format!("off-{n}"))
                .size(px(16.))
                .rounded(px(8.))
                .bg(look.over)
                .border_1()
                .border_color(look.border)
                .on_click(cx.listener(move |composer, _, _, cx| {
                    cx.stop_propagation();
                    if composer.files.get(n) == Some(&removed) {
                        composer.files.remove(n);
                        composer.changed(cx);
                    }
                }));
            let called = chips::attachment_label(path);
            let open = path.clone();
            let menu = path.clone();
            let chip = div()
                .id(("file", n))
                .debug_selector(|| match is_picture(path) {
                    true => format!("picture: {called}"),
                    false => format!("file: {called}"),
                })
                .role(gpui::Role::Button)
                .aria_label(called.clone())
                .aria_description(path.clone())
                .flex_none()
                .cursor_pointer()
                .tooltip(feed::says(path.clone()))
                .on_click(cx.listener(move |composer, _, _, cx| {
                    cx.stop_propagation();
                    composer
                        .model
                        .update(cx, |model, cx| model.open_file(&open, None, None, cx));
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |composer, event: &gpui::MouseDownEvent, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                        menu::links::Asset::new(&menu).menu(
                            &composer.model,
                            event.position,
                            window,
                            cx,
                        );
                    }),
                );
            if is_picture(path) {
                chip.relative()
                    .size(px(56.))
                    .child(
                        div()
                            .size_full()
                            .rounded(px(9.))
                            .overflow_hidden()
                            .bg(look.hover)
                            .border_1()
                            .border_color(look.border)
                            .child(
                                img(PathBuf::from(path))
                                    .size_full()
                                    .object_fit(gpui::ObjectFit::Contain),
                            ),
                    )
                    .child(off.absolute().top(px(-5.)).right(px(-5.)))
                    .when(
                        self.model.read(cx).has_paste_folder() && self.model.read(cx).can_insert(),
                        |d| {
                            d.child(
                                button(
                                    ("mark-picture", n).into(),
                                    "pencil",
                                    tr::MARK_PICTURE.get(),
                                    look,
                                )
                                .debug_selector(|| format!("mark-picture-{n}"))
                                .absolute()
                                .bottom(px(1.))
                                .left(px(1.))
                                .size(px(21.))
                                .bg(look.over)
                                .border_1()
                                .border_color(look.border)
                                .on_click(cx.listener(
                                    move |composer, _, window, cx| {
                                        cx.stop_propagation();
                                        composer.mark_picture(n, window, cx);
                                    },
                                )),
                            )
                        },
                    )
            } else {
                chip.flex()
                    .items_center()
                    .gap(px(7.))
                    .h(px(28.))
                    .pl(px(9.))
                    .pr(px(6.))
                    .max_w(px(240.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(look.border)
                    .bg(look.hover)
                    .text_size(px(12.5))
                    .child(icon("file-text", 13., look.dim))
                    .child(div().min_w_0().truncate().child(called))
                    .child(off)
            }
        });
        let chips = chips.map(|c| c.into_any_element());
        let notes = self.notes(cx);
        let noted = (!notes.is_empty()).then(|| {
            let words = tr::COMMENTS_ON_CODE.get();
            let words = format!("{words}: {}", notes.len());
            let off = button("notes-off".into(), "x", tr::REMOVE.get(), look)
                .debug_selector(|| "notes-off".into())
                .size(px(18.))
                .on_click(cx.listener(move |composer, _, _, cx| {
                    let chat = composer.model.read(cx).desk.page.chat();
                    let chat = chat.map(str::to_owned);
                    let off = notes.iter().map(|n| (chat.clone(), n.id.clone()));
                    composer.quiet.extend(off);
                    cx.notify();
                }));
            div()
                .id("notes-chip")
                .debug_selector(|| "notes-chip".into())
                .flex()
                .items_center()
                .gap(px(7.))
                .h(px(30.))
                .pl(px(9.))
                .pr(px(5.))
                .rounded(px(9.))
                .border_1()
                .border_color(look.border)
                .text_size(px(SMALL))
                .child(icon("message-square", 13., look.works))
                .child(words)
                .child(off)
                .into_any_element()
        });
        let chips: Vec<AnyElement> = noted.into_iter().chain(chips).collect();
        (!chips.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .gap(px(if look.stillglass { 8. } else { 6. }))
                .px(px(if look.stillglass { 13. } else { 12. }))
                .pt(px(if look.stillglass { 13. } else { 10. }))
                .children(chips)
                .into_any_element()
        })
    }

    fn round(&self, look: Look, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let press = self.press(cx);
        let modified = self.model.read(cx).desk.send_modified();
        let send = MessageKey::Send;
        let (mark, tip, key) = match press {
            Press::Nothing | Press::Send => ("arrow-up", tr::SEND.get(), send),
            Press::Reply => ("arrow-up", tr::REPLY.get(), send),
            Press::Later => {
                let words = tr::SEND_WHEN_IT_FINISHES.get();
                ("clock", words, send)
            }
            Press::Stop => ("square", tr::STOP.get(), MessageKey::Stop),
        };
        // The first update can say Working before the receipt arrives.
        // Another press in this interval must not stop the new turn.
        let sending =
            matches!(press, Press::Nothing | Press::Stop) && self.model.read(cx).sending();
        let busy = self
            .model
            .read(cx)
            .waiting_to_send()
            .or_else(|| sending.then(|| tr::SENDING.get()));
        let off = press == Press::Nothing || busy.is_some();
        let label = busy.unwrap_or(tip);
        let wait = (press == Press::Send)
            .then(|| self.wait_for_switch(cx))
            .flatten()
            .map(|how| tr::SEND_ON_SWITCH.with(&how));
        let tip: SharedString = if busy.is_some() {
            label.into()
        } else {
            key.tip(modified, wait.as_deref().unwrap_or(tip)).into()
        };
        div()
            .id("send")
            .role(gpui::Role::Button)
            .aria_label(label)
            .when_some(key.hint(modified).filter(|_| !off), |d, label| {
                d.aria_keyshortcuts(label)
            })
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(30.))
            .rounded_full()
            .bg(if off { look.selected } else { look.text })
            .when(!off, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)))
            .child(if busy.is_some() {
                div()
                    .flex()
                    .debug_selector(|| "send-pending".into())
                    .child(feed::icons::spinner(14., look.dim))
            } else if press == Press::Stop {
                div()
                    .debug_selector(|| "send-stop".into())
                    .size(px(10.))
                    .rounded(px(2.5))
                    .bg(look.back)
            } else {
                div()
                    .flex()
                    .debug_selector(|| format!("send-{mark}"))
                    .child(icon(mark, 15., if off { look.dim } else { look.back }))
            })
            .debug_selector(|| "send".into())
            .when_some(wait, |d, how| d.aria_description(how))
            .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
            .when(!off, |d| {
                d.on_click(
                    cx.listener(|composer, event: &gpui::ClickEvent, window, cx| {
                        // A second click may land on Stop after the field has cleared.
                        if event.click_count() > 1 {
                            return;
                        }
                        match composer.press(cx) {
                            Press::Stop => {
                                _ = composer.model.update(cx, |model, cx| model.stop(cx))
                            }
                            Press::Nothing => {}
                            _ => composer.enter(false, window, cx),
                        }
                    }),
                )
            })
    }

    /// Beside the clock: into the turn that goes on.
    fn at_once(&self, look: Look, cx: &mut Context<Self>) -> Option<Stateful<gpui::Div>> {
        let model = self.model.read(cx);
        let steers = model.desk.agent_here().is_some_and(|a| a.can.steer)
            || model.here().is_some_and(|open| open.head.steers)
                && !self.field.read(cx).value().trim_start().starts_with('/');
        (self.press(cx) == Press::Later && steers).then(|| {
            button(
                "at-once".into(),
                "arrow-up",
                &MessageKey::Now.tip(model.desk.send_modified(), tr::SEND_NOW.get()),
                look,
            )
            .debug_selector(|| "at-once".into())
            .on_click(cx.listener(|composer, _, window, cx| composer.enter(true, window, cx)))
        })
    }

    // Layout follows KirillSachkov/herdr-kit@ee91d78220cf5ca15662f83687308ade901e33b2
    // (chat.js, composer.js and fresh.js, MIT, see licenses/herdr-kit-MIT.txt).
    fn controls(
        &self,
        look: Look,
        short: bool,
        chat_spacing: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let model = self.model.read(cx);
        let settings = model.desk.in_force();
        let wide = self.wide.get();
        let agent = model.desk.agent_here();
        let told = model.here().and_then(|o| o.head.model.as_deref());
        let id = model.desk.model_id(told);
        let known = agent.and_then(|row| crate::Desk::known(row, id.as_deref()));
        let install = (model.terminal || crate::choices::installable(model).next().is_some())
            && agent.is_none_or(|a| !a.installed)
            && !model.desk.agents.iter().any(|a| a.installed);
        let named = if install {
            tr::INSTALL_AGENT.get().to_owned()
        } else {
            known
                .map(acts::model_label)
                .or_else(|| id.as_deref().map(acts::model))
                .unwrap_or_else(|| tr::MODEL.get().to_owned())
        };
        // A saved thread may outlive this program or its entry in the catalogue.
        let (mark, called) = match agent {
            Some(a) => (a.agent.as_str(), a.name.as_str()),
            None => model
                .desk
                .next_agent()
                .map(|next| next.agent.as_str())
                .or_else(|| model.desk.open().map(|r| r.agent.as_str()))
                .map_or(("cpu", tr::NO_AGENT.get()), |id| (id, id)),
        };
        // Keep a direct target for switching agents without opening a second
        // full-width picker next to the checkout name.
        let agent_button = pill("agent", called, look)
            .size(px(26.))
            .px_0()
            .justify_center()
            .child(feed::icons::glyph(
                feed::icons::agent_mark(mark),
                13.,
                look.muted,
                look,
            ));
        let fast = !install && settings.speed.as_ref().is_some_and(|s| s != "default");
        let model_button = pill("model", &named, look)
            .min_w_0()
            .max_w_full()
            .pl(px(1.))
            .pr(px(6.))
            .child(
                div()
                    .min_w_0()
                    .max_w(px(200.))
                    .text_color(look.text)
                    .truncate()
                    .debug_selector(|| format!("model label: {named}"))
                    .child(named),
            )
            .children(
                settings
                    .effort
                    .as_deref()
                    .filter(|_| !install && wide >= TIGHT)
                    .map(|e| {
                        div()
                            .flex_none()
                            .debug_selector(|| "model-effort".into())
                            .text_color(look.dim)
                            .child(effort(e))
                    }),
            )
            .when(fast, |d| {
                let mark = icon("bolt", 12., look.asks);
                d.child(div().debug_selector(|| "fast".into()).child(mark))
            })
            .child(icon("chevron-down", 11., look.dim));
        let used = model
            .here()
            .filter(|_| model.desk.next_agent().is_none())
            .and_then(|o| o.head.context)
            .filter(|c| c.0 > 0 && c.1 > 0);
        let used = used.map(|(used, most)| {
            let tip: SharedString = room(used, most).into();
            let share = (used as f32 / most as f32).min(1.);
            let full = 100 * u128::from(used) > FULL * u128::from(most);
            div()
                .id("context")
                .debug_selector(|| "context".into())
                .role(gpui::Role::Meter)
                .aria_label(tip.clone())
                .flex()
                .items_center()
                .h(px(26.))
                .px(px(6.))
                .rounded(px(8.))
                .cursor_pointer()
                .hover(|s| s.bg(look.hover))
                .child(
                    div()
                        .w(px(26.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(look.selected)
                        .child(
                            div()
                                .h_full()
                                .rounded_full()
                                .w(px((26. * share).round()))
                                .min_w(px(3.))
                                .debug_selector(|| {
                                    if full {
                                        "context-full".into()
                                    } else {
                                        "context-room".into()
                                    }
                                })
                                .bg(if full { look.bad } else { look.muted }),
                        ),
                )
                .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
        });
        let used = used.map(|used| {
            let lines = |m: &Model, _: &str| context_lines(m).into();
            on_button(used, "context", &self.model, lines, cx)
        });
        // Some agents tell their models only when they are started for it.
        let asks = model.desk.agent_here().is_some_and(|a| a.models.is_empty());
        let share = wide >= NARROW + 120.
            && (model.has_receipts() || model.can_insert() && !self.was.is_empty());
        let model_menu = on_button(model_button, "model", &self.model, model_lines, cx);
        let model_menu = model_menu.when(asks, |d| {
            d.capture_any_mouse_down(cx.listener(|composer, _, _, cx| {
                composer.model.update(cx, |model, _| model.ask_commands());
            }))
        });
        let group = || div().flex().items_center().gap(px(4.));
        let left = if look.stillglass {
            group()
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(3.))
                .px(px(8.))
                .pb(px(8.))
                .when(chat_spacing, |row| row.min_h(px(44.)).pb(px(4.)))
        };
        let left = left
            .child(
                button("attach".into(), "plus", tr::ATTACH_FILES.get(), look)
                    .debug_selector(|| "attach".into())
                    .size(px(28.))
                    .on_click(
                        cx.listener(|composer, _, window, cx| composer.choose_files(window, cx)),
                    ),
            )
            .when(
                wide >= NARROW && model.can_insert() && model.has_paste_folder(),
                |d| {
                    d.child(
                        button("pick-window".into(), "fit", tr::PICK_WINDOW.get(), look)
                            .debug_selector(|| "pick-window".into())
                            .size(px(28.))
                            .on_click(cx.listener(|composer, _, window, cx| {
                                composer.pick_window(window, cx)
                            })),
                    )
                },
            )
            .when(
                wide >= NARROW
                    && model.can_insert()
                    && (!self.files.is_empty()
                        || model.desk.rows().len() > usize::from(model.desk.page.chat().is_some())
                        || !self.notes(cx).is_empty()),
                |d| {
                    d.child(
                        button(
                            "insert-reference".into(),
                            "message-square-plus",
                            tr::INSERT_REFERENCE.get(),
                            look,
                        )
                        .debug_selector(|| "insert-reference".into())
                        .size(px(28.))
                        .on_click(
                            cx.listener(|composer, _, window, cx| composer.references(window, cx)),
                        ),
                    )
                },
            )
            .when(wide >= NARROW + 40., |d| {
                d.children(self.park_control(look, cx))
            })
            .when(share, |d| {
                d.child(
                    button("share-text".into(), "layers", tr::SHARE_TEXT.get(), look)
                        .debug_selector(|| "share-button".into())
                        .size(px(28.))
                        .on_click(
                            cx.listener(|composer, _, window, cx| composer.share(window, cx)),
                        ),
                )
            })
            .children(self.goal_button(look, cx))
            .children(self.later_button(look, cx));
        let (left, right) = if look.stillglass {
            (Some(left), group().min_w_0())
        } else {
            (None, left.child(div().flex_1().min_w_0()))
        };
        let right = right
            .children(used)
            .when(!install, |d| {
                d.child(on_button(
                    agent_button,
                    "agent",
                    &self.model,
                    |m, _| agent_lines(m).into(),
                    cx,
                ))
            })
            .child(model_menu.flex_shrink(1.).min_w_0())
            .children(self.at_once(look, cx));
        let send = self.round(look, cx);
        let Some(left) = left else {
            return right.child(send).into_any_element();
        };
        let stacked = !short && wide < STACK;
        let opacity = if self.dim_controls.is_some() {
            0.43
        } else {
            1.
        };
        div()
            .id("compose-tools")
            .flex()
            .w_full()
            .px(px(9.))
            .pb(px(5.))
            .gap(px(4.))
            .when(stacked, |d| d.flex_col())
            .when(!stacked, |d| d.h(px(44.)).items_center())
            .on_hover(cx.listener(|composer, over: &bool, _, cx| {
                composer.over_controls = *over;
                if *over && composer.dim_controls.take().is_some() {
                    cx.notify();
                }
            }))
            .child(left.opacity(opacity))
            .child(
                group()
                    .min_w_0()
                    .justify_end()
                    .when(stacked, |d| d.w_full().h(px(34.)))
                    .when(!stacked, |d| d.flex_1())
                    .child(right.opacity(opacity))
                    .child(send),
            )
            .into_any_element()
    }

    fn access(&self, look: Look, cx: &App) -> gpui::Div {
        let model = self.model.read(cx);
        let agent = model.desk.agent_here();
        let settings = model.desk.in_force();
        let wide = self.wide.get();
        let choices = agent.and_then(|a| a.acp.as_ref());
        let way = match settings.access {
            Some(a) if choices.is_none_or(|p| p.modes.contains(&a)) => {
                crate::words::agent_access(agent.map(|a| a.agent.as_str()), a).0
            }
            Some(a) if a != Access::Plan && model.desk.settings().access.is_some() => {
                tr::CHOOSE_THE_ACCESS.get()
            }
            _ => tr::AS_CONFIGURED.get(),
        };
        let access_button = pill("access", way, look)
            .child(icon(
                "shield",
                13.,
                if settings.access == Some(Access::Full) {
                    look.asks
                } else {
                    look.muted
                },
            ))
            .when(wide >= NARROW, |d| {
                d.child(
                    div()
                        .debug_selector(|| format!("way: {way}"))
                        .child(way.to_owned()),
                )
            });
        on_button(
            access_button,
            "access",
            &self.model,
            |m, _| access_lines(m).into(),
            cx,
        )
    }

    /// Where the agent works; of a new thread it is chosen here.
    fn place(&self, short: bool, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let model = self.model.read(cx);
        let line = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .h(px(30.))
            .px(px(8.))
            .text_size(px(SMALL))
            .text_color(look.dim);
        if let Some(row) = model.desk.open() {
            let scratch = model.desk.scratch(&row.folder);
            let folder = if scratch {
                tr::NO_PROJECT.get()
            } else if model.desk.workspace(&row.folder) {
                tr::GROUP_HOME.get()
            } else {
                name(&row.folder)
            }
            .to_owned();
            return line
                .debug_selector(|| "agent-place".into())
                .when(!short && !look.stillglass, |line| {
                    // Kit leaves 4px around the footer and 8px at the workspace edge.
                    line.h(px(28.)).mt(px(4.)).mb(px(4. + 8.))
                })
                .w_full()
                .min_w_0()
                .child(icon("folder", 12., look.dim))
                .child(
                    div()
                        .id("chat-folder")
                        .debug_selector(|| "chat-folder".into())
                        .pl(px(3.))
                        .min_w_0()
                        .truncate()
                        .tooltip(feed::says(tilde(&row.folder)))
                        .child(folder),
                )
                .children(row.branch.as_ref().filter(|_| !scratch).map(|branch| {
                    let told = branch.clone();
                    div()
                        .id("chat-branch")
                        .debug_selector(|| format!("branch: {told}"))
                        .tooltip(feed::says(branch.clone()))
                        .flex()
                        .min_w_0()
                        .overflow_hidden()
                        .items_center()
                        .gap(px(5.))
                        .pl(px(8.))
                        .max_w(px(220.))
                        .child(icon("git-branch", 12., look.dim))
                        .child(div().min_w_0().truncate().child(branch.clone()))
                }))
                .child(div().flex_1().min_w_0())
                .child(self.access(look, cx))
                .into_any_element();
        }
        if model.opening_folder {
            return line.child(tr::PREPARING_FOLDER.get()).into_any_element();
        }
        if model.places.starting() {
            return line
                .child(tr::CREATING_WORK_TREE.get().to_owned())
                .into_any_element();
        }
        let folder = &model.desk.kept.folder;
        let words = match folder.is_empty() {
            true => tr::CHOOSE_PROJECT.get().to_owned(),
            false if model.desk.scratch(folder) => tr::NO_PROJECT.get().to_owned(),
            false if model.desk.workspace(folder) => tr::GROUP_HOME.get().to_owned(),
            false => name(folder).to_owned(),
        };
        let folder_button = pill("folder", &words, look)
            .child(icon("folder", 13., look.muted))
            .child(div().max_w(px(260.)).truncate().child(words))
            .child(icon("chevron-down", 11., look.dim));
        let places = &model.places;
        let button = |id, mark, words: String| {
            pill(id, &words, look)
                .child(icon(mark, 13., look.muted))
                .child(
                    div()
                        .min_w_0()
                        .max_w(px(144.))
                        .truncate()
                        .debug_selector(|| format!("place: {words}"))
                        .child(words),
                )
                .child(icon("chevron-down", 11., look.dim))
        };
        let line = line
            .flex_wrap()
            .h_auto()
            .min_h(px(30.))
            .when(!short, |line| line.min_h(px(34.)).pt(px(6.)));
        line.child(on_button(
            folder_button,
            "folder",
            &self.model,
            project_lines,
            cx,
        ))
        .when_some(places.previous.as_ref(), |d, (branch, place, mark, _)| {
            d.child(
                button("previous-branch", "git-branch", branch.clone())
                    .cursor_default()
                    .flex_none(),
            )
            .child(
                button("previous-checkout", mark, place.to_string())
                    .cursor_default()
                    .flex_none(),
            )
        })
        .when(!places.trees.is_empty(), |d| {
            d.child(on_button(
                button("branch", "git-branch", places.caption()),
                "branch",
                &self.model,
                crate::worktrees::branches,
                cx,
            ))
            .child(on_button(
                button(
                    "checkout",
                    places.checkout_icon(),
                    places.checkout_label().to_owned(),
                ),
                "checkout",
                &self.model,
                crate::worktrees::checkout,
                cx,
            ))
        })
        .child(div().flex_1().min_w_0())
        .child(self.access(look, cx))
        .into_any_element()
    }

    // Wording and geometry from herdr-kit talk.js, chat.js and ru.js
    // at 5c824a7a03bafb54c3c951a084a7e5d4695fcb77 (MIT, THIRD-PARTY-NOTICES).
    fn wait_for_switch(&self, cx: &App) -> Option<String> {
        let desk = &self.model.read(cx).desk;
        desk.next_agent()?;
        let row = desk.open()?;
        if row.turn == 0 {
            return None;
        }
        let back = desk
            .agent(&row.agent)
            .map_or(row.agent.as_str(), |a| &a.name);
        let words = match row.status {
            Status::Blocked => tr::WAITING_FOR_ANSWER,
            Status::Working => tr::WAITING_FOR_THIS_TURN,
            Status::Idle if row.going.is_some() => tr::WAITING_FOR_BACKGROUND_WORK,
            _ => return None,
        };
        Some(words.with(back))
    }

    /// The edit warning and the pending agent share the top of the field.
    pub(crate) fn note_line(look: Look) -> gpui::Div {
        div()
            .flex()
            .w_full()
            .h(px(34.))
            .gap(px(8.))
            .items_center()
            .pl(px(15.))
            .pr(px(9.))
            .border_b_1()
            .border_color(look.border)
            .text_size(px(12.5))
            .text_color(look.muted)
            .cursor_default()
    }

    fn next_agent(&self, look: Look, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let model = self.model.read(cx);
        let row = model.desk.open()?;
        let next = model.desk.next_agent()?;
        let agent = model.desk.agent_here()?;
        let first = row.turn == 0;
        if first {
            return None;
        }
        let note = self.wait_for_switch(cx).unwrap_or_else(|| {
            if row.others.contains_key(&next.agent) {
                tr::WILL_LEARN_WHAT_IT_MISSED.get()
            } else {
                tr::WILL_GET_SHORT_SUMMARY.get()
            }
            .to_owned()
        });
        let name = tr::ANSWERS_NEXT.with(&agent.name);
        let back = model
            .desk
            .agent(&row.agent)
            .map_or(row.agent.as_str(), |a| &a.name);
        let keep = tr::KEEP_CURRENT_AGENT.with(back);
        let previous = row.agent.clone();
        Some(
            Self::note_line(look)
                .debug_selector(|| "next-agent".into())
                .child(feed::icons::glyph(
                    feed::icons::agent_mark(&next.agent),
                    13.,
                    look.muted,
                    look,
                ))
                .child(
                    div()
                        .flex_none()
                        .text_color(look.text)
                        .debug_selector(|| format!("next: {name}"))
                        .child(name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(look.dim)
                        .debug_selector(|| format!("learn: {note}"))
                        .child(note),
                )
                .child(
                    button("keep-agent".into(), "x", &keep, look)
                        .debug_selector(|| "keep-agent".into())
                        .on_click(cx.listener(move |composer, _, window, cx| {
                            composer.model.update(cx, |model, cx| {
                                model.run(menu::Do::Agent(previous.clone()), window, cx)
                            })
                        })),
                ),
        )
    }

    /// What the empty field is for.
    pub fn placeholder(&self, cx: &gpui::App) -> &'static str {
        match self
            .ask(cx)
            .filter(|_| self.parent.is_none())
            .map(|a| &a.what)
        {
            Some(AskWhat::Questions { .. }) => tr::OR_WRITE_YOUR_OWN_ANSWER.get(),
            Some(_) => tr::OR_WRITE_WHAT_TO_DO_INSTEAD.get(),
            None if self.model.read(cx).desk.page == Page::New => tr::DRAFT_COMMANDS_HINT.get(),
            None => tr::MESSAGE_COMMANDS.get(),
        }
    }
}

/// A small button with words.
fn pill(id: &'static str, words: &str, look: Look) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(words.to_owned())
        .tooltip(feed::says(words.to_owned()))
        .debug_selector(|| id.into())
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(8.))
        .rounded(px(8.))
        .cursor_pointer()
        .text_size(px(SMALL))
        .text_color(look.muted)
        .hover(|s| s.bg(look.hover))
}

fn field_style(look: Look, focused: bool) -> (f32, gpui::Hsla, gpui::Background) {
    if look.stillglass {
        use gpui::{linear_color_stop, linear_gradient, rgb};

        let ring = rgb(if focused { 0x55555d } else { 0x2c2c31 }).into();
        let fill = linear_gradient(
            180.,
            linear_color_stop(rgb(0x1c1c20), 0.),
            linear_color_stop(rgb(0x17171a), 1.),
        );
        return (20., ring, fill);
    }
    let ring = if !focused {
        look.border
    } else if !look.dark && look.border.a < 1. {
        // Keep the large field outline as subtle as the standalone light theme.
        let mut ring = look.focus;
        ring.a = ring.a.min(Look::light().focus.a);
        ring
    } else {
        look.focus
    };
    let fill = if look.dark { look.over } else { look.raised };
    (16., ring, fill.into())
}

#[test]
fn only_stillglass_has_a_gradient_and_a_soft_focused_outline() {
    use crate::launch::WindowTheme;
    use gpui::{linear_color_stop, linear_gradient, rgb};

    let glass = WindowTheme::Stillglass.resolve(Look::dark());
    let gradient = linear_gradient(
        180.,
        linear_color_stop(rgb(0x1c1c20), 0.),
        linear_color_stop(rgb(0x17171a), 1.),
    );
    assert_eq!(
        field_style(glass, true),
        (20., rgb(0x55555d).into(), gradient)
    );
    assert_eq!(
        field_style(glass, false),
        (20., rgb(0x2c2c31).into(), gradient)
    );
    for look in [
        Look::light(),
        Look::dark(),
        WindowTheme::AtomOneDark.resolve(Look::dark()),
    ] {
        let fill = if look.dark { look.over } else { look.raised };
        assert_eq!(field_style(look, false), (16., look.border, fill.into()));
        assert_eq!(field_style(look, true), (16., look.focus, fill.into()));
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _cost = feed::perf::sample("composer", cx);
        let look = Look::of(cx);
        let words = self.placeholder(cx);
        if self.field.read(cx).presentation().placeholder() != words {
            self.field.update(cx, |field, cx| {
                field.set_accessibility(
                    gpui_base::input::InputAccessibility::new(Some(gpui::Role::MultilineTextInput))
                        .with_label(Some(tr::MESSAGE.get().into()))
                        .with_placeholder(Some(words.into())),
                );
                field.set_placeholder(words, window, cx);
            });
        }
        let card = card::draw(self, look, window, cx);
        let mut tray: Vec<AnyElement> = self.tasks(look, cx).into_iter().collect();
        tray.extend(self.secret_banner(look, cx));
        tray.extend(self.jobs(look, cx));
        tray.extend(self.goal_card(look, cx));
        tray.extend(self.suggestion_card(look, cx));
        tray.extend(self.later_picker(look, cx));
        tray.extend(self.later_card(look, cx));
        tray.extend(self.queue(look, cx));
        let tray = (!tray.is_empty()).then(|| {
            div()
                .id("tray")
                .debug_selector(|| "tray".into())
                .mx(px(10.))
                .max_h(px(330.))
                .overflow_y_scroll()
                .rounded_t(px(14.))
                .border_1()
                .border_b_0()
                .border_color(look.border)
                .bg(look.side)
                .text_size(px(13.))
                .children(tray)
        });
        // A menu has the keyboard only for a while.
        let own = self.field.focus_handle(cx);
        let focused = own.is_focused(window) || menu::borrows(self.model.read(cx), &own);
        let (wide, me) = (self.wide.clone(), cx.entity());
        let measure = gpui::canvas(
            move |bounds, _, cx| {
                let now = f32::from(bounds.size.width);
                let kind = |w: f32| (w < TIGHT, w < STACK, w < NARROW);
                if kind(wide.replace(now)) != kind(now) {
                    cx.defer(move |cx| me.update(cx, |_, cx| cx.notify()));
                }
            },
            |_, _, _, _| {},
        );
        // A short window must still fit a line of input, Send and the
        // project selector below the title bar.
        let short = window.viewport_size().height < px(180.)
            || crate::shell::thread_tabs::compact_chat(self.model.read(cx), window, look);
        let chat_spacing = !short && !look.stillglass && self.model.read(cx).desk.open().is_some();
        let (above, below) = if short {
            (2., 2.)
        } else if look.stillglass {
            (13., 5.)
        } else if self.model.read(cx).desk.page == Page::New {
            (13., 9.)
        } else if chat_spacing {
            // Keep the 22px line for chips and multiline drafts. Kit uses 21px plus 5px below.
            (13., 4.)
        } else {
            (12., 8.)
        };
        let line = if look.stillglass { 21. } else { 22. };
        let tall = if !short && self.model.read(cx).desk.page == Page::New {
            2. * line
        } else {
            line
        };
        let text = self.field.read(cx).value();
        self.style_draft(&text, look, cx);
        let context = match () {
            _ if self.offer.is_open() => "Hints",
            _ if text.is_empty() => "EmptyField",
            _ if self.recall.is_on(&text) => "Recall",
            _ => "Words",
        };
        let mut field_context = gpui::KeyContext::default();
        field_context.add(context);
        field_context.add("MessageField");
        if self.model.read(cx).desk.send_modified() {
            field_context.add("ModifiedSend");
        }
        let (take, close) = (cx.entity(), cx.entity());
        let hints = self.offer.draw(
            (Side::Over, 296.),
            look,
            move |n, window, cx| take.update(cx, |c, cx| c.take_hint(Some(n), false, window, cx)),
            move |cx| close.update(cx, |c, cx| c.close_hints(cx)),
        );
        let issue = self
            .model
            .read(cx)
            .field_problem()
            .map(|(message, detail)| {
                div()
                    .id("field-issue")
                    .debug_selector(|| "field-issue".into())
                    .mx(px(14.))
                    .py(px(6.))
                    .text_size(px(SMALL))
                    .text_color(look.bad)
                    .child(message)
                    .when_some(detail, |line, detail| {
                        line.tooltip(move |_, cx| cx.new(|_| Tip(detail.clone().into())).into())
                    })
            });
        let parts = [
            card,
            self.elsewhere(look, cx),
            tray.map(IntoElement::into_any_element),
            issue.map(IntoElement::into_any_element),
        ];
        let note = self
            .edited(look, cx)
            .or_else(|| self.next_agent(look, cx).map(IntoElement::into_any_element));
        let chat = self.model.read(cx).here().map(|o| o.chat.as_str());
        let (dock, note) = self.dock.draw(chat, parts, note, look, window, cx);
        let (radius, ring, fill) = field_style(look, focused);
        let field =
            div()
                .id("field")
                .debug_selector(|| if focused { "field: lit" } else { "field: dim" }.into())
                .key_context(field_context)
                .on_action(cx.listener(|composer, _: &SendNow, window, cx| {
                    // Another window can still own an older binding.
                    if message_key_free(send_key(true, true)) {
                        composer.enter(true, window, cx)
                    } else {
                        cx.propagate();
                    }
                }))
                .on_action(cx.listener(|composer, _: &SendDraft, window, cx| {
                    composer.enter(false, window, cx)
                }))
                .on_action(cx.listener(|composer, _: &SteerDraft, window, cx| {
                    composer.enter(true, window, cx)
                }))
                .on_action(cx.listener(|_, _: &IgnoreLine, _, _| {}))
                .on_action(cx.listener(|composer, _: &HintUp, _, cx| {
                    composer.offer.step(-1);
                    cx.notify();
                }))
                .on_action(cx.listener(|composer, _: &HintDown, _, cx| {
                    composer.offer.step(1);
                    cx.notify();
                }))
                .on_action(cx.listener(|composer, _: &HintTake, window, cx| {
                    composer.take_hint(None, false, window, cx)
                }))
                .on_action(cx.listener(|composer, _: &HintTab, window, cx| {
                    composer.take_hint(None, true, window, cx)
                }))
                .on_action(cx.listener(|composer, _: &HintClose, _, cx| composer.close_hints(cx)))
                .on_action(cx.listener(|composer, _: &RecallBack, window, cx| {
                    composer.recall(true, window, cx)
                }))
                .on_action(cx.listener(|composer, _: &RecallOn, window, cx| {
                    composer.recall(false, window, cx)
                }))
                .relative()
                .child(measure.absolute().size_full())
                .children(hints)
                .rounded(px(radius))
                .border_1()
                .border_color(ring)
                .bg(fill)
                .when(look.stillglass, |field| {
                    // The inner highlights sit inside the rim without adding layout height.
                    let edge = || {
                        div()
                            .absolute()
                            .left(px(radius))
                            .right(px(radius))
                            .h(px(1.))
                    };
                    let top = if focused { 0xffffff36 } else { 0xffffff23 };
                    field
                        .shadow_md()
                        .child(edge().top_0().bg(gpui::rgba(top)))
                        .child(edge().bottom_0().bg(gpui::rgba(0xffffff12)))
                })
                .when(!look.stillglass, |field| field.shadow_sm())
                .cursor_text()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|composer, _, window, cx| {
                        // The empty part of the card is the field, too.
                        window.prevent_default();
                        composer.focus(window, cx);
                    }),
                )
                .children(note)
                .children(self.files(look, cx))
                .child(
                    div()
                        .px(px(if look.stillglass { 16. } else { 14. }))
                        .pt(px(above))
                        .pb(px(below))
                        .min_h(px(tall + above + below))
                        .text_size(px(TEXT))
                        .line_height(px(line))
                        // The field lets it go on when it is a wish to send, and it
                        // would come back as a new line.
                        .on_action(|_: &Enter, _, _| {})
                        .child(self.with_chips(look, cx)),
                )
                .child(self.controls(look, short, chat_spacing, cx));
        div()
            .w_full()
            .text_color(look.text)
            // A press here leaves the keyboard where it is.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .capture_action(
                cx.listener(|composer, _: &gpui_base::input::Escape, window, cx| {
                    composer.dim_controls = None;
                    if composer.close_later(window, cx) || composer.close_goals(window, cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(
                cx.listener(|composer, _: &gpui_base::input::Undo, window, cx| {
                    if !composer.in_goal_field(window, cx) && composer.undo_send(window, cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(cx.listener(|composer, _: &Paste, window, cx| {
                if !composer.in_time_field(window, cx)
                    && !composer.in_goal_field(window, cx)
                    && composer.paste(window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .on_drop(cx.listener(|composer, paths: &ExternalPaths, _, cx| {
                composer.attach(paths.paths(), cx)
            }))
            .children(dock)
            .child(field)
            .child(self.place(short, look, cx))
    }
}

/// A title over the field.
pub fn heading(project: Option<&str>, compact: bool, look: Look) -> gpui::Div {
    let title = div()
        .debug_selector(|| "fresh-title".into())
        .w_full()
        .max_w(px(feed::WIDTH))
        .px_4()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(if compact { 17. } else { 27. }))
        .line_height(px(36.))
        .text_color(look.text);
    match project {
        None => title.child(
            div()
                .debug_selector(|| "fresh-no-project".into())
                .truncate()
                .child(tr::WHAT_SHALL_WE_DO.get()),
        ),
        Some(name) => title
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(tr::NEW_THREAD_PROMPT.get()),
            )
            .child(
                div()
                    .ml(px(if compact { 5. } else { 8. }))
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .debug_selector(|| format!("fresh-project: {name}"))
                    .child(name.to_owned()),
            )
            .child(div().flex_none().child("?")),
    }
}
