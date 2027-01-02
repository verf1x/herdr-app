//! The field where a comment on lines of code is written, and the card it
//! becomes. Every change is kept at once: a press elsewhere, another file or a
//! crash lose no words.

use crate::composer::{HintClose, HintDown, HintTab, HintTake, HintUp};
use crate::keys::plain;
use crate::menu::Side;
use crate::model::Model;
use crate::notes::{Note, Spot};
use crate::offer::Offer;
use feed::button;
use feed::lang::book as tr;
use feed::look::{Look, sans};
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, Focusable, KeyBinding, MouseButton, SharedString, TextRun,
    Window, actions, div, font, px,
};
use gpui_base::input::{Enter, InputEvent, Textarea, TextareaState};

/// A line of its words, in the field and on the card.
const LINE: f32 = 19.;
const SIZE: f32 = 13.;
/// Lines the field grows to before it scrolls.
const LINES: usize = 8;
/// What stands beside the words in a row: the space around, the buttons.
const BESIDE_FIELD: f32 = 28. + 2. + 11. + 5. + 6. + 24.;
const BESIDE_CARD: f32 = 28. + 11. + 5. + 6. + 48.;

actions!(jot, [DropNote]);

pub fn keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", DropNote, Some("Note > Input"))]);
}

pub enum Jotted {
    /// It was added, or there was nothing to add.
    Done,
    Dropped,
    /// Its words changed, so it may be taller.
    Changed,
}

pub struct Jot {
    model: Entity<Model>,
    pub note: Note,
    field: Entity<TextareaState>,
    offer: Offer,
    hints: (Side, f32),
}

impl EventEmitter<Jotted> for Jot {}

impl Jot {
    fn hint(note: &Note) -> String {
        let lines = note.lines(note.spot());
        let mut lines = lines.chars();
        let first: String = lines
            .next()
            .into_iter()
            .flat_map(char::to_lowercase)
            .collect();
        format!("{} {first}{}", tr::COMMENT_ON.get(), lines.as_str())
    }

    /// `note`: with the words so far; one that has an id is changed in place.
    pub fn new(
        model: Entity<Model>,
        note: Note,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let words = Self::hint(&note);
        cx.subscribe_in(&model, window, |jot: &mut Self, _, event, window, cx| {
            if let crate::model::Happened::Language = event {
                jot.field.update(cx, |field, cx| {
                    field.set_placeholder(Self::hint(&jot.note), window, cx);
                });
            }
        })
        .detach();
        let field = cx.new(|cx| {
            let mut field = TextareaState::new(window, cx)
                .auto_grow(1, LINES)
                .submit_on_enter(true);
            field.set_placeholder(words, window, cx);
            field.set_value(note.text.clone(), window, cx);
            let end = note.text.len();
            field.set_selected_range(end..end, cx);
            field
        });
        cx.subscribe(&field, |jot: &mut Self, field, event, cx| match event {
            InputEvent::PressEnter { shift: false, .. } => jot.add(cx),
            InputEvent::Change => {
                let text = field.read(cx).value().to_string();
                if text != jot.note.text {
                    jot.note.text = text;
                    let note = jot.note.clone();
                    jot.model.update(cx, |model, cx| model.leave_note(note, cx));
                    jot.offer.look(&jot.model, cx);
                    cx.emit(Jotted::Changed);
                    cx.notify();
                }
            }
            _ => {}
        })
        .detach();
        cx.observe(&model, |jot, model, cx| {
            jot.offer.fill(model.read(cx));
            cx.notify();
        })
        .detach();
        Self {
            model,
            note,
            offer: Offer::new(field.clone(), true),
            hints: (Side::Under, 296.),
            field,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.field.focus_handle(cx).focus(window, cx);
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.field.focus_handle(cx).is_focused(window)
    }

    /// How high it stands in a view of this width.
    pub fn high(&self, width: f32, window: &Window) -> f32 {
        let rows = rows(&self.note.text, width - BESIDE_FIELD, window);
        rows.min(LINES) as f32 * LINE + 14.
    }

    fn take_hint(&mut self, row: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.offer.take(row, window, cx);
        self.focus(window, cx);
        cx.notify();
    }

    fn close_hints(&mut self, cx: &mut Context<Self>) {
        self.offer.close();
        cx.notify();
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let note = self.note.clone();
        self.model.update(cx, |model, cx| {
            model.forget_begun(&note, cx);
            model.put_note(note, cx);
        });
        cx.emit(Jotted::Done);
    }

    fn drop(&mut self, cx: &mut Context<Self>) {
        let note = self.note.clone();
        self.model
            .update(cx, |model, cx| model.forget_begun(&note, cx));
        cx.emit(Jotted::Dropped);
    }
}

impl Render for Jot {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let full = !self.note.text.trim().is_empty();
        let tip = format!("{}  {}", tr::ADD.get(), plain("enter"));
        let add = button("add-note".into(), "arrow-up", &tip, look)
            .debug_selector(|| "add-note".into())
            .size(px(24.))
            .when(full, |d| d.bg(look.selected))
            .on_click(cx.listener(|jot, _, _, cx| jot.add(cx)));
        // Keyboard navigation and scrolling can leave the pointer far
        // from the editor. Measure the field even with the menu closed.
        let previous = self.hints;
        let editor = cx.weak_entity();
        let measure = gpui::canvas(
            move |bounds, window, cx| {
                let above = f32::from(bounds.top()) - 12.;
                let below = f32::from(window.viewport_size().height - bounds.bottom()) - 12.;
                let side = if above > below {
                    Side::Over
                } else {
                    Side::Under
                };
                let next = (side, above.max(below).clamp(0., 296.).floor());
                if previous != next {
                    cx.defer(move |cx| {
                        let _ = editor.update(cx, |jot, cx| {
                            jot.hints = next;
                            cx.notify();
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();

        let (take, close) = (cx.entity(), cx.entity());
        let hints = self.offer.draw(
            self.hints,
            look,
            move |n, window, cx| take.update(cx, |jot, cx| jot.take_hint(Some(n), window, cx)),
            move |cx| close.update(cx, |jot, cx| jot.close_hints(cx)),
        );
        let context = match self.offer.is_open() {
            true => "Hints",
            false => "Note",
        };
        let step = |by: isize, jot: &mut Self, cx: &mut Context<Self>| {
            jot.offer.step(by);
            cx.notify();
        };
        div()
            .id("note-field")
            .debug_selector(|| "note-field".into())
            .relative()
            .key_context(context)
            .on_action(cx.listener(move |jot, _: &HintUp, _, cx| step(-1, jot, cx)))
            .on_action(cx.listener(move |jot, _: &HintDown, _, cx| step(1, jot, cx)))
            .on_action(cx.listener(|jot, _: &HintTake, window, cx| jot.take_hint(None, window, cx)))
            .on_action(cx.listener(|jot, _: &HintTab, window, cx| jot.take_hint(None, window, cx)))
            .on_action(cx.listener(|jot, _: &HintClose, _, cx| jot.close_hints(cx)))
            .on_action(cx.listener(|jot, _: &DropNote, _, cx| jot.drop(cx)))
            .w_full()
            .flex()
            .items_end()
            .gap(px(6.))
            .pl(px(11.))
            .pr(px(5.))
            .py(px(4.))
            .rounded(px(9.))
            .border_1()
            .border_color(look.works)
            .bg(look.over)
            .cursor_text()
            .font_family(sans())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|jot, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    jot.focus(window, cx);
                }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .py(px(2.))
                    .text_size(px(SIZE))
                    .line_height(px(LINE))
                    .on_action(|_: &Enter, _, _| {})
                    .child(Textarea::new(&self.field)),
            )
            .child(add)
            .child(measure)
            .children(hints)
    }
}

/// In how many rows words stand.
fn rows(text: &str, width: f32, window: &Window) -> usize {
    let text: SharedString = text.to_owned().into();
    let run = TextRun {
        len: text.len(),
        font: font(sans()),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let system = window.text_system();
    let lines = system.shape_text(text, px(SIZE), &[run], Some(px(width.max(40.))), None);
    let lines = lines.unwrap_or_default();
    lines
        .iter()
        .map(|l| l.wrap_boundaries().len() + 1)
        .sum::<usize>()
        .max(1)
}

/// How high the words of a card stand in a view of this width.
pub fn high(text: &str, width: f32, window: &Window) -> f32 {
    rows(text, width - BESIDE_CARD, window) as f32 * LINE
}

/// A comment beside its code. `named`: it is away from its lines and names them.
pub fn card(
    n: usize,
    note: &Note,
    spot: Spot,
    named: bool,
    look: Look,
    edit: impl Fn(&mut Window, &mut App) + 'static,
    remove: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let about = note.about(spot, named);
    let act = |what: &'static str, mark: &str, tip: &str| {
        button((what, n).into(), mark, tip, look)
            .debug_selector(|| format!("{what}-{n}"))
            .size(px(24.))
    };
    div()
        .id(("note", n))
        .debug_selector(|| format!("note-{n}"))
        .w_full()
        .flex()
        .items_start()
        .gap(px(6.))
        .pl(px(11.))
        .pr(px(5.))
        .py(px(7.))
        .rounded(px(9.))
        .bg(look.raised)
        .font_family(sans())
        .when(!note.waits(), |d| d.opacity(0.6))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .when(!about.is_empty(), |d| {
                    d.child(
                        div()
                            .h(px(crate::diffs::ABOUT))
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(look.dim)
                            .child(about),
                    )
                })
                .child(
                    div()
                        .text_size(px(SIZE))
                        .line_height(px(LINE))
                        .child(note.text.clone()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(LINE))
                .child(
                    act("edit-note", "pencil", tr::EDIT_VERB.get())
                        .on_click(move |_, window, cx| edit(window, cx)),
                )
                .child(
                    act("drop-note", "x", tr::DELETE.get())
                        .on_click(move |_, window, cx| remove(window, cx)),
                ),
        )
}
