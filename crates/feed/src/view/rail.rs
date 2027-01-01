// Adapted from KirillSachkov/herdr-kit@fceaae27b3f0d7435d512a1f23f1cd91d58eeb40
// (prompts.js, rail.js and chat/outline.rs, MIT, see licenses/herdr-kit-MIT.txt).
//! Prompt navigation belongs to one feed. Reading previews never moves the
//! list. A press on an older entry asks only for the missing page range.
mod panel;
mod ticks;

use super::*;
use gpui::{Entity, Focusable, KeyBinding, actions};
use gpui_base::input::{InputEvent, InputState};
use talk::prompts::Prompt;

actions!(
    rail,
    [
        PreviousPrompt,
        NextPrompt,
        GoToPrompt,
        ReusePrompt,
        ClosePrompts
    ]
);

pub(super) fn keys(cx: &mut App) {
    let within = Some("Prompts > Input");
    cx.bind_keys([
        KeyBinding::new("up", PreviousPrompt, within),
        KeyBinding::new("down", NextPrompt, within),
        KeyBinding::new("enter", GoToPrompt, within),
        KeyBinding::new("alt-enter", ReusePrompt, within),
        KeyBinding::new("escape", ClosePrompts, within),
    ]);
}

struct Find {
    field: Entity<InputState>,
    _subscription: Subscription,
    phrase: Option<Phrase>,
    matches: Vec<usize>,
    /// Which of the matches is selected.
    choice: usize,
    /// Start filtering near the message that was on screen at Cmd-Shift-H.
    from: usize,
    blur: Option<Task<()>>,
    language: bool,
}

impl Find {
    fn filter(&mut self, list: &[Prompt]) {
        self.matches.clear();
        self.matches
            .extend(list.iter().enumerate().filter_map(|(i, p)| {
                self.phrase
                    .as_ref()
                    .is_none_or(|query| query.is_in(&p.text))
                    .then_some(i)
            }));
        self.choice = self
            .matches
            .partition_point(|&i| i < self.from)
            .min(self.matches.len().saturating_sub(1));
    }
}

struct Hover {
    index: usize,
    slot: usize,
    // Preserve all marks until the first wheel event.
    marks: Option<Vec<Option<usize>>>,
}

#[derive(Default)]
pub(super) struct Rail {
    pub enabled: bool,
    list: Vec<Prompt>,
    complete: bool,
    requested: bool,
    delay: Option<Task<()>>,
    jump: Option<Prompt>,
    find: Option<Find>,
    hover: Option<Hover>,
    over: [bool; 2],
    leave: Option<Task<()>>,
    wheel: f32,
}

impl Rail {
    /// Streaming text and step deltas never rebuild the index.
    pub fn changes(&self, rows: &Rows, update: &Update) -> Option<usize> {
        if !self.enabled {
            return None;
        }
        let messages = update.items.iter().filter_map(|(n, item)| {
            (matches!(item.body, Body::User(_))
                || rows
                    .item(*n)
                    .is_some_and(|old| matches!(old.body, Body::User(_))))
            .then_some(*n)
        });
        update.cut.into_iter().chain(messages).min()
    }

    pub fn refresh(&mut self, rows: &Rows, from: usize) {
        if !self.enabled {
            return;
        }
        let from = from.max(rows.start());
        let keep = self.list.partition_point(|p| p.place < from);
        let old = self.anchor();
        self.list.truncate(keep);
        self.list.extend(
            (from..)
                .map_while(|i| rows.item(i).map(|item| (i, item)))
                .filter_map(|(i, item)| Prompt::from_item(i, item)),
        );
        self.restore(old);
    }

    fn anchor(&self) -> Option<String> {
        let i = self.selected()?;
        self.list.get(i).map(|p| p.id.clone())
    }

    fn restore(&mut self, old: Option<String>) {
        let at = old.and_then(|id| self.list.iter().position(|p| p.id == id));
        if let Some(search) = &mut self.find {
            search.from = at
                .unwrap_or(search.from)
                .min(self.list.len().saturating_sub(1));
            search.filter(&self.list);
        }
        if let Some(over) = &mut self.hover {
            if let Some(i) = at {
                over.index = i;
                over.marks = None;
            } else {
                self.hover = None;
            }
        }
    }

    pub fn reset(&mut self) {
        let enabled = self.enabled;
        *self = Self {
            enabled,
            ..Self::default()
        };
    }

    pub fn reconnect(&mut self) {
        self.jump = None;
        self.delay = None;
        self.requested = false;
    }

    pub fn counted(&mut self, added: usize) {
        for p in &mut self.list {
            p.place += added;
        }
        if let Some(p) = &mut self.jump {
            p.place += added;
        }
    }

    fn selected(&self) -> Option<usize> {
        if let Some(find) = &self.find {
            return find.matches.get(find.choice).copied();
        }
        self.hover.as_ref().map(|over| over.index)
    }

    fn close(&mut self) {
        self.find = None;
        self.hover = None;
        self.leave = None;
        self.over = [false; 2];
        self.wheel = 0.;
    }
}

impl Feed {
    /// Skip a brief visit. A large uncounted record stays on disk until the
    /// person actually uses the rail or search.
    pub fn ready_prompts(&mut self, cx: &mut Context<Self>) {
        if !self.rail.enabled
            || self.rail.complete
            || self.rail.requested
            || self.rail.delay.is_some()
            || self.latest().start() == 0
            || self.latest().uncounted()
        {
            return;
        }
        self.rail.delay = Some(cx.spawn(async move |feed, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(220))
                .await;
            let _ = feed.update(cx, |feed, cx| feed.ask_outline(cx));
        }));
    }

    fn ask_outline(&mut self, cx: &mut Context<Self>) {
        let before = self.latest().start();
        if self.rail.complete || self.rail.requested || (before == 0 && !self.latest().uncounted())
        {
            return;
        }
        self.rail.requested = true;
        cx.emit(FeedEvent::Outline(before));
    }

    pub fn outline(
        &mut self,
        before: usize,
        first: Option<(String, Time)>,
        mut prompts: Vec<Prompt>,
        cx: &mut Context<Self>,
    ) {
        self.rail.requested = false;
        self.rail.delay = None;
        let Some((id, at)) = first else { return };
        if !self
            .latest()
            .item(before)
            .is_some_and(|item| item.id == id && item.at == at)
        {
            return;
        }
        // Some of these prompts might already have arrived as ordinary rows.
        let old = self.rail.anchor();
        let start = self.latest().start();
        prompts.retain(|p| p.place < start);
        let index = self.rail.list.partition_point(|p| p.place < start);
        self.rail.list.splice(0..index, prompts);
        self.rail.complete = true;
        self.rail.restore(old);
        cx.notify();
    }

    pub fn leave_prompts(&mut self, cx: &mut Context<Self>) {
        self.rail.delay = None;
        self.history.stop_jump();
        self.dismiss_prompts(cx);
    }

    pub fn dismiss_prompts(&mut self, cx: &mut Context<Self>) {
        self.rail.jump = None;
        self.history.stop_jump();
        if self.rail.find.is_some() || self.rail.hover.is_some() {
            self.rail.close();
            cx.notify();
        }
    }

    pub fn searching_prompts(&self) -> bool {
        self.rail.find.is_some()
    }

    fn current_prompt(&self) -> usize {
        let last = self.rail.list.len().saturating_sub(1);
        if self.list.is_following_tail() {
            return last;
        }
        let top = self.list.logical_scroll_top();
        let mut y = -top.offset_in_item;
        let mut place = self.rows.start();
        for n in top.item_ix..self.list.item_count() {
            if let Some(row) = self.list_row(n) {
                place = row.place;
            }
            let Some(frame) = self.list.bounds_for_item(n) else {
                break;
            };
            y += frame.size.height;
            if y > px(108.) {
                break;
            }
        }
        self.rail
            .list
            .partition_point(|p| p.place <= place)
            .saturating_sub(1)
    }

    pub fn find_prompts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.rail.enabled || self.large.is_some() {
            return;
        }
        let from = self
            .rail
            .selected()
            .unwrap_or_else(|| self.current_prompt());
        self.rail.close();
        self.rail.jump = None;
        cx.emit(FeedEvent::FindPrompts);
        self.ask_outline(cx);
        let field = cx.new(|cx| {
            let mut field = InputState::new(window, cx);
            field.set_placeholder(tr::FIND_YOUR_MESSAGES.get(), window, cx);
            field
        });
        let subscription = cx.subscribe(&field, |feed, input, event, cx| {
            let Some(find) = &mut feed.rail.find else {
                return;
            };
            match event {
                InputEvent::Change => {
                    find.phrase = Phrase::new(&input.read(cx).value());
                    find.filter(&feed.rail.list);
                    cx.notify();
                }
                InputEvent::Blur => {
                    find.blur = Some(cx.spawn(async move |feed, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(120))
                            .await;
                        let _ = feed.update(cx, |feed, cx| feed.dismiss_prompts(cx));
                    }));
                }
                InputEvent::Focus => find.blur = None,
                _ => {}
            }
        });
        let mut find = Find {
            field: field.clone(),
            _subscription: subscription,
            phrase: None,
            matches: vec![],
            choice: 0,
            from,
            blur: None,
            language: lang::is_russian(),
        };
        find.filter(&self.rail.list);
        self.rail.find = Some(find);
        field.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn exit_prompts(&mut self, cx: &mut Context<Self>) {
        self.rail.close();
        cx.emit(FeedEvent::Field);
        cx.notify();
    }

    fn pick_prompt(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(prompt) = self.rail.list.iter().find(|p| p.id == id).cloned() else {
            return;
        };
        self.exit_prompts(cx);
        self.rail.jump = Some(prompt);
        self.finish_jump(true, cx);
    }

    fn reuse_prompt(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.branch || !self.head.asks.is_empty() {
            return;
        }
        let Some(p) = self.rail.list.iter().find(|p| p.id == id) else {
            return;
        };
        let anchor = talk::history::Anchor {
            id: p.id.clone(),
            at: Some(p.at),
            hint: Some(p.place),
        };
        self.exit_prompts(cx);
        let read = history::request(talk::history::Cursor::Around(anchor), 1);
        cx.emit(FeedEvent::ReusePrompt(read));
    }

    pub(super) fn finish_jump(&mut self, progress: bool, cx: &mut Context<Self>) {
        let Some(prompt) = self.rail.jump.take() else {
            return;
        };
        if self.head.paged {
            let key = talk::history::Anchor {
                id: prompt.id,
                at: Some(prompt.at),
                hint: Some(prompt.place),
            };
            if self
                .rows
                .item(prompt.place)
                .or_else(|| self.latest().item(prompt.place))
                .is_some_and(|item| key.matches(item))
            {
                self.show_step(&key.id, cx);
            } else if progress {
                self.jump(talk::history::Cursor::Around(key), cx);
            }
            return;
        }
        let before = self.rows.start();
        if before > prompt.place {
            if progress {
                let count = (before - prompt.place + 20).min(talk::history::PAGE);
                self.rail.jump = Some(prompt);
                cx.emit(FeedEvent::Jump { before, count });
            }
        } else if self
            .rows
            .item(prompt.place)
            .is_some_and(|i| i.id == prompt.id && i.at == prompt.at)
        {
            self.show_step(&prompt.id, cx);
        }
    }

    fn step_prompt(&mut self, by: isize, cx: &mut Context<Self>) {
        let by_one =
            |at: usize, count: usize| at.saturating_add_signed(by).min(count.saturating_sub(1));
        if let Some(find) = &mut self.rail.find {
            find.choice = by_one(find.choice, find.matches.len());
        } else if let Some(over) = &mut self.rail.hover {
            over.index = by_one(over.index, self.rail.list.len());
            over.marks = None;
        }
        cx.notify();
    }

    fn preview_reply(&self, prompt: &Prompt) -> String {
        // The last indexed reply may continue on the first loaded page.
        let rows = if self.rows.item(prompt.place).is_some() {
            &self.rows
        } else {
            self.latest()
        };
        let start = rows.start();
        if prompt.place < start && !prompt.continues {
            return prompt.reply.clone();
        }
        let text = (start.max(prompt.place + 1)..)
            .map_while(|i| rows.item(i).map(|item| (i, item)))
            .take_while(|(_, item)| !matches!(item.body, Body::User(_)))
            .filter(|(_, item)| matches!(item.body, Body::Text { .. }))
            .filter_map(|(i, _)| rows.words(i).map(Words::all))
            .filter(|text| !text.trim().is_empty())
            .last()
            .unwrap_or(&prompt.reply);
        prompts::single_line(text, 400)
    }
}
