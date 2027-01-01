//! The search in the conversation on the screen. The engine looks through all
//! of it, the feed brings what was found before the eyes.

use crate::model::{Happened, Model};
use feed::button;
use feed::icons::icon;
use feed::lang::book as tr;
use feed::look::{Look, SMALL};
use gpui::prelude::*;
use gpui::{App, Context, Entity, Focusable, KeyBinding, Task, Window, actions, div, px};
use gpui_base::input::{Input, InputEvent, InputState};
use std::time::Duration;
use talk::Phrase;
use talk::wire::Request;

actions!(seek, [Earlier, Later]);

/// After the last letter before the engine is asked.
const REST: Duration = Duration::from_millis(140);
const WIDTH: f32 = 330.;
/// Items over the one that was found, for what stands around it.
const AROUND: usize = 20;

pub fn keys(cx: &mut App) {
    // Before the field, which has the same keys for its cursor.
    let within = Some("Seek > Input");
    cx.bind_keys([
        KeyBinding::new("enter", Earlier, within),
        KeyBinding::new("up", Earlier, within),
        KeyBinding::new("shift-enter", Later, within),
        KeyBinding::new("down", Later, within),
    ]);
}

/// What is looked for in the conversation on the screen.
#[derive(Default)]
pub struct Seeks {
    /// Asked last.
    words: String,
    /// Items that say it. None: not told yet.
    pub places: Option<Vec<usize>>,
    /// Which of them is before the eyes.
    pub at: usize,
    /// It is brought there once the items before the first one here have come.
    comes: bool,
}

impl Model {
    pub fn seek(&mut self, words: &str, cx: &mut Context<Self>) {
        let Some(open) = self.here() else { return };
        let (chat, feed) = (open.chat.clone(), open.feed.clone());
        let phrase = Phrase::new(words);
        let is_empty = phrase.is_none();
        let local = phrase
            .as_ref()
            .filter(|_| talk::snapshot::is_view(&chat))
            .map(|phrase| {
                let rows = feed.read(cx).rows();
                (0..)
                    .map_while(|n| rows.item(n).map(|item| (n, item)))
                    .filter_map(|(n, item)| {
                        (phrase.is_said(item)
                            || rows.words(n).is_some_and(|w| phrase.is_in(w.all())))
                        .then_some(n)
                    })
                    .collect()
            });
        feed.update(cx, |feed, cx| feed.seek(phrase, cx));
        self.seeks = Some(Seeks {
            words: words.to_owned(),
            ..Seeks::default()
        });
        if let Some(places) = local {
            self.looked(&chat, words, places, cx);
        } else if !is_empty {
            self.ask(Request::Look {
                chat,
                words: words.to_owned(),
            });
        }
        cx.notify();
    }

    pub(crate) fn looked(
        &mut self,
        chat: &str,
        words: &str,
        places: Vec<usize>,
        cx: &mut Context<Self>,
    ) {
        let is_here = self.desk.page.chat() == Some(chat);
        if let Some(seeks) = self.seeks.as_mut().filter(|s| is_here && s.words == words) {
            // The newest one first.
            seeks.at = places.len().saturating_sub(1);
            seeks.places = Some(places);
            self.show_found(cx);
        }
    }

    /// To another one, around at the ends.
    pub fn step_seek(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(seeks) = &mut self.seeks else { return };
        let count = seeks.places.as_ref().map_or(0, Vec::len) as isize;
        if count > 0 {
            seeks.at = (seeks.at as isize + by).rem_euclid(count) as usize;
            self.show_found(cx);
            cx.notify();
        }
    }

    fn show_found(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.here() else { return };
        let (chat, feed) = (open.chat.clone(), open.feed.clone());
        let Some(seeks) = &mut self.seeks else { return };
        let place = seeks.places.as_ref().and_then(|p| p.get(seeks.at));
        let Some(&place) = place else { return };
        let is_here = feed.update(cx, |feed, cx| feed.show(place, cx));
        seeks.comes = !is_here;
        if !is_here {
            let before = feed.read(cx).rows().start();
            self.ask(Request::Older {
                chat,
                before,
                count: (before.saturating_sub(place) + AROUND).min(talk::history::PAGE),
            });
        }
    }

    /// Earlier items have come.
    pub(crate) fn go_on_seeking(&mut self, chat: &str, cx: &mut Context<Self>) {
        if self.desk.page.chat() == Some(chat) && self.seeks.as_ref().is_some_and(|s| s.comes) {
            self.show_found(cx);
        }
    }

    pub fn stop_seeking(&mut self, cx: &mut Context<Self>) {
        if self.seeks.take().is_some() {
            for open in self.feeds() {
                open.update(cx, |feed, cx| feed.seek(None, cx));
            }
            if let Some(open) = self.here() {
                open.feed.update(cx, |feed, cx| feed.ready_prompts(cx));
            }
            cx.notify();
        }
    }
}

/// The field over the conversation.
pub struct Bar {
    model: Entity<Model>,
    field: Entity<InputState>,
    asks: Option<Task<()>>,
}

impl Bar {
    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = crate::words::search_field(&model, tr::FIND_IN_CHAT, window, cx);
        cx.subscribe(&field, |bar: &mut Self, _, event, cx| {
            if let InputEvent::Change = event {
                bar.asks = Some(cx.spawn(async move |bar, cx| {
                    cx.background_executor().timer(REST).await;
                    let _ = bar.update(cx, |bar, cx| {
                        let words = bar.field.read(cx).value().trim().to_owned();
                        bar.model.update(cx, |model, cx| model.seek(&words, cx));
                    });
                }));
            }
        })
        .detach();
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        Self {
            model,
            field,
            asks: None,
        }
    }

    /// The keyboard comes here, the words before are ready to be typed over.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.field.focus_handle(cx).focus(window, cx);
        self.field
            .update(cx, |field, cx| field.select_all(window, cx));
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.field.focus_handle(cx).is_focused(window)
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| model.step_seek(by, cx));
    }

    pub(crate) fn end(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            model.stop_seeking(cx);
            cx.emit(Happened::Field);
        });
    }

    /// “2 of 7”, counted from the newest one.
    fn count(&self, cx: &App) -> Option<String> {
        let seeks = self.model.read(cx).seeks.as_ref()?;
        let count = seeks.places.as_ref()?.len();
        Some(match count {
            0 => tr::NONE_FOUND.get().to_owned(),
            _ => format!("{} {} {count}", count - seeks.at, tr::OF.get()),
        })
    }
}

impl Render for Bar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let part = |id: &'static str, name, tip| {
            button(id.into(), name, tip, look).debug_selector(move || id.into())
        };
        let up = tr::EARLIER_RETURN.get();
        let down = tr::LATER.get();
        let row = div()
            .id("seek")
            .debug_selector(|| "seek".into())
            .key_context("Seek")
            .on_action(cx.listener(|bar, _: &Earlier, _, cx| bar.step(-1, cx)))
            .on_action(cx.listener(|bar, _: &Later, _, cx| bar.step(1, cx)))
            .w(px(WIDTH))
            .h(px(36.))
            .pl(px(11.))
            .pr(px(5.))
            .flex()
            .items_center()
            .gap(px(3.))
            .rounded(px(11.))
            .border_1()
            .border_color(look.border)
            .bg(look.over)
            .text_size(px(13.))
            .child(icon("search", 13., look.dim))
            .child(div().flex_1().min_w_0().child(Input::new(&self.field)))
            .children(self.count(cx).map(|words| {
                div()
                    .id("seek-count")
                    .role(gpui::Role::Status)
                    .aria_label(words.clone())
                    .flex_none()
                    .px(px(4.))
                    .text_size(px(SMALL))
                    .text_color(look.dim)
                    .child(words)
            }))
            .child(
                part("seek-up", "arrow-up", up)
                    .on_click(cx.listener(|bar, _, _, cx| bar.step(-1, cx))),
            )
            .child(
                part("seek-down", "arrow-down", down)
                    .on_click(cx.listener(|bar, _, _, cx| bar.step(1, cx))),
            )
            .child(
                part("seek-close", "x", tr::CLOSE_ESC.get())
                    .on_click(cx.listener(|bar, _, _, cx| bar.end(cx))),
            );
        // A line of its own: over the conversation it would cover what it finds.
        div()
            .flex_none()
            .w_full()
            .px(px(14.))
            .pb(px(8.))
            .flex()
            .justify_end()
            .child(row)
    }
}
