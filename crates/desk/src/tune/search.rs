//! Find settings using either language without switching the window locale.
use super::*;
use gpui::Focusable;
use gpui_base::input::{Input, InputEvent, InputState};
use std::cell::Cell;
use talk::Sought;

pub(super) fn field(
    model: &Entity<Model>,
    window: &mut Window,
    cx: &mut Context<Tune>,
) -> Entity<InputState> {
    let field = crate::words::search_field(model, tr::SEARCH_SETTINGS, window, cx);
    cx.subscribe_in(&field, window, |tune, _, event, window, cx| match event {
        InputEvent::Change => {
            tune.controls.scroll.set_offset(Default::default());
            cx.notify();
        }
        InputEvent::PressEnter { .. } => window.focus_next(cx),
        _ => {}
    })
    .detach();
    field
}

pub(super) fn bar(
    field: &Entity<InputState>,
    window: &Window,
    look: Look,
    cx: &Context<Tune>,
) -> impl IntoElement {
    div()
        .id("search-settings")
        .debug_selector(|| "search-settings".into())
        .flex_none()
        .w_full()
        .mb(px(8.))
        .border_1()
        .rounded(px(7.))
        .border_color(if field.focus_handle(cx).is_focused(window) {
            look.focus
        } else {
            look.border
        })
        .child(Input::new(field))
}

pub(super) struct Filter {
    query: Option<Sought>,
    found: Cell<bool>,
}

impl Filter {
    pub fn new(field: Option<&Entity<InputState>>, cx: &Context<Tune>) -> Self {
        let query = field
            .map(|field| field.read(cx).value())
            .filter(|v| !v.trim().is_empty())
            .map(|v| Sought::new(&v));
        Self {
            query,
            found: Cell::new(false),
        }
    }
    pub fn has(&self, labels: &[tr::Text]) -> bool {
        self.matches(labels, &[])
    }
    pub fn matches(&self, labels: &[tr::Text], also: &[&str]) -> bool {
        let Some(query) = &self.query else {
            return true;
        };
        let words = labels
            .iter()
            .flat_map(|text| [text.ru, text.en])
            .chain(also.iter().copied())
            .collect::<Vec<_>>();
        let hit = query.in_any(&words);
        if hit {
            self.found.set(true);
        }
        hit
    }
    /// Choices are already translated when they reach the renderer. Collect
    /// both spellings in one search so a query can mix labels and languages.
    pub fn choices(&self, labels: &[tr::Text], add: impl Fn(&mut Vec<&'static str>)) -> bool {
        if self.has(labels) {
            return true;
        }
        let mut words = Vec::new();
        for russian in [false, true] {
            feed::lang::using(russian, || add(&mut words));
        }
        self.matches(labels, &words)
    }
    pub fn list(&self, shape: &Shape) -> bool {
        self.choices(
            &[
                tr::LOOK_OF_LIST,
                tr::SIDEBAR,
                tr::SIZE,
                tr::SMALLER,
                tr::LARGER,
                tr::RESET,
            ],
            |words| {
                let presets = ready();
                if !presets.iter().any(|r| r.is(shape)) {
                    words.extend([tr::YOUR_OWN.get(), tr::CUSTOM_LAYOUT_HINT.get()]);
                }
                for preset in presets {
                    words.extend([preset.name, preset.about]);
                }
                for item in settings(&shape.sound()).into_iter().flatten() {
                    words.push(item.name);
                    words.extend(item.choices);
                    words.extend(item.about);
                }
            },
        )
    }
    pub fn empty(&self) -> bool {
        self.query.is_some() && !self.found.get()
    }
}
