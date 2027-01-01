//! Controls live with the feed. A list row is disposable, a person's choices
//! survive scrolling and layout changes. Only an input edit invalidates numbers.
mod flow;
mod parts;
mod plots;
use super::*;
use crate::visual::{
    self as spec, Block, Control, Scene, Scope, Spec, format_number, list, num, number, text,
};
use gpui::{Div, Entity, rgb};
use gpui_base::slider::{
    Slider, SliderEvent, SliderIndicator, SliderState, SliderThumb, SliderTrack,
};
use serde_json::Value;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub(super) type Cache = HashMap<String, Entry>;
pub(super) struct Entry {
    source: String,
    index: usize,
    seen: Instant,
    russian: bool,
    spec: Spec,
    scene: Result<Scene, String>,
    values: Scope,
    sliders: HashMap<String, Track>,
    switches: HashMap<String, Slide>,
    states: HashMap<usize, State>,
    shapes: Rc<RefCell<plots::Shapes>>,
}
/// A second click reverses the dot from where it is now.
struct Slide {
    start: Instant,
    from: f32,
}

impl Slide {
    fn position(&self, now: Instant, to: f32) -> f32 {
        let t = (now.saturating_duration_since(self.start).as_secs_f32() / 0.19).min(1.);
        to + (self.from - to) * (1. - t).powi(3)
    }
}
struct Track {
    state: Entity<SliderState>,
    down: Rc<Cell<bool>>,
    focus: gpui::FocusHandle,
    _watch: Subscription,
}

impl Track {
    /// A slider moves its own thumb. Giving GPUI a separate drag preview
    /// would force the entire window to be redrawn on every mouse move.
    /// Keep the slider's track, keys, touch and accessibility actions.
    fn pointer(&self) -> Div {
        use gpui::{Axis, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent};
        let state = self.state.clone();
        let pressed = self.down.clone();
        let focus = self.focus.clone();
        let down = self.down.clone();
        let moving = self.state.clone();
        div()
            .absolute()
            .size_full()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                cx.stop_propagation();
                pressed.set(true);
                focus.focus(window, cx);
                state.update(cx, |state, cx| {
                    state.update_value_by_position(
                        Axis::Horizontal,
                        event.position,
                        false,
                        window,
                        cx,
                    )
                });
            })
            .on_paint(move |_, window, _| {
                let reset = down.clone();
                window.observe_mouse_event(move |_: &MouseDownEvent, _, _| reset.set(false));
                let stop = down.clone();
                window.observe_mouse_event(move |event: &MouseUpEvent, _, _| {
                    if event.button == MouseButton::Left {
                        stop.set(false);
                    }
                });
                window.observe_mouse_event(move |event: &MouseMoveEvent, window, cx| {
                    if !down.get() {
                        return;
                    }
                    if event.pressed_button == Some(MouseButton::Left) {
                        moving.update(cx, |state, cx| {
                            state.update_value_by_position(
                                Axis::Horizontal,
                                event.position,
                                false,
                                window,
                                cx,
                            )
                        });
                    } else {
                        down.set(false);
                        moving.update(cx, |state, cx| state.handle_release(cx));
                    }
                });
            })
    }
}

#[derive(Default)]
struct State {
    selected: Option<usize>,
    opened: HashSet<usize>,
    all: bool,
    sort: Option<(usize, bool)>,
    table: bool,
    hidden: HashSet<usize>,
    hover: Option<usize>,
    part: Option<(usize, bool)>,
}

/// Only a complete JSON string is a title. The rest of the block
/// may not have arrived yet, and a title can contain escaped quotes.
fn caption(source: &str) -> String {
    let title = source
        .split_once("\"title\"")
        .and_then(|(_, tail)| tail.trim_start().strip_prefix(':'))
        .and_then(|tail| {
            serde_json::Deserializer::from_str(tail.trim_start())
                .into_iter::<String>()
                .next()?
                .ok()
        })
        .filter(|s| !s.is_empty());
    title.map_or_else(
        || tr::DRAWING.get().into(),
        |s| tr::DRAWING_NAMED.with(&s.chars().take(100).collect::<String>()),
    )
}

pub(super) fn pending(id: ElementId, source: &str, look: Look, cx: &App) -> AnyElement {
    use gpui::{Animation, AnimationExt, pulsating_between};
    let label = caption(source);
    let background = div().absolute().size_full().rounded(px(9.)).bg(look.raised);
    let background = if cx.reduce_motion() {
        background.into_any_element()
    } else {
        let breath = Animation::new(Duration::from_millis(1600))
            .repeat()
            .with_easing(pulsating_between(0.4, 1.));
        background
            .with_animation("pending-pulse", breath, |d, share| d.opacity(share))
            .into_any_element()
    };
    div()
        .id(id)
        .w_full()
        .h(px(120.))
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .role(gpui::Role::Status)
        .aria_label(label.clone())
        .text_size(px(13.))
        .text_color(look.muted)
        .debug_selector(|| "visual-pending".into())
        .child(background)
        .child(
            div()
                .truncate()
                .debug_selector(|| format!("pending: {label}"))
                .child(label),
        )
        .into_any_element()
}
pub(super) fn failure(key: ElementId, why: &str, look: Look, cx: &mut Context<Feed>) -> Div {
    let message = tr::REPAIR_VISUAL_REQUEST.with(why);
    let label = tr::COULD_NOT_DRAW.with(why);
    let repair = action(key, tr::ASK_TO_FIX_IT.get().into(), false, look)
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(FeedEvent::Draft(message.clone()))));
    row()
        .flex_wrap()
        .gap(px(8.))
        .text_size(px(12.5))
        .text_color(look.dim)
        .child(
            div()
                .min_w_0()
                .debug_selector(|| format!("fault: {label}"))
                .child(label),
        )
        .child(repair)
}

fn action(id: ElementId, label: String, on: bool, l: Look) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(|| format!("visual: {label}"))
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .aria_selected(on)
        .cursor_pointer()
        .rounded(px(7.))
        .px(px(9.))
        .py(px(4.))
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(if on { l.text } else { l.muted })
        .bg(if on { l.selected } else { l.raised })
        .hover(|s| s.bg(l.hover).text_color(l.text))
        .child(label)
}
fn col() -> Div {
    div().flex().flex_col().min_w_0().gap(px(7.))
}
fn row() -> Div {
    div().flex().items_center().min_w_0().gap(px(6.))
}
fn title(label: String) -> Div {
    div()
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}
fn hue(l: Look, i: usize) -> Hsla {
    let colors = if l.dark {
        [
            0x74adff, 0xffb255, 0x53cbb1, 0xe68ecb, 0xb5a2ff, 0xff8375, 0xaed46b, 0x66cce9,
        ]
    } else {
        [
            0x2868c8, 0xb95b00, 0x007e68, 0xb33e87, 0x7955c2, 0xc34033, 0x588020, 0x197e9e,
        ]
    };
    rgb(colors[i % 8]).into()
}
impl Feed {
    /// Number of paths actually built, for the pointer and slider bench.
    pub fn plot_shapes(&self) -> usize {
        self.visuals
            .borrow()
            .values()
            .map(|e| e.shapes.borrow().built)
            .sum()
    }

    fn interact(
        &self,
        key: &str,
        resize: bool,
        change: impl FnOnce(&mut Entry),
        cx: &mut Context<Self>,
    ) {
        let mut cache = self.visuals.borrow_mut();
        let Some(entry) = cache.get_mut(key) else {
            return;
        };
        change(entry);
        self.views.changed(entry.index);
        if resize && entry.index < self.list.item_count() {
            self.list.pause_following_tail();
            self.list.remeasure_items(entry.index..entry.index + 1);
        }
        cx.notify();
    }
    fn input(&self, key: &str, id: &str, value: Value, cx: &mut Context<Self>) {
        let time = cx.background_executor().now();
        let reduce = cx.reduce_motion();
        self.interact(
            key,
            true,
            |e| {
                if let Some(next) = value.as_bool() {
                    let before = if next { 0. } else { 1. };
                    let from = e
                        .switches
                        .remove(id)
                        .map_or(before, |s| s.position(time, before));
                    if !reduce {
                        e.switches.insert(id.into(), Slide { start: time, from });
                    }
                }
                e.values.insert(id.into(), value);
                e.scene = e.spec.scene(&e.values);
            },
            cx,
        )
    }
    pub(super) fn visual(
        &self,
        key: String,
        index: usize,
        source: &str,
        look: Look,
        cx: &mut Context<Self>,
    ) -> Result<AnyElement, String> {
        let mut cache = self.visuals.borrow_mut();
        let russian = lang::is_russian();
        if cache.get(&key).is_none_or(|e| e.source != source) {
            let spec = Spec::read(source)?;
            if cache.len() >= 32
                && let Some(old) = cache
                    .iter()
                    .min_by_key(|(_, e)| e.seen)
                    .map(|(k, _)| k.clone())
            {
                cache.remove(&old);
            }
            let mut sliders = HashMap::new();
            for i in &spec.inputs {
                if let Control::Slider { min, max, step } = i.control {
                    let id = i.id.clone();
                    let k = key.clone();
                    // Use a normalized track even for very small or offset ranges.
                    let start = (number(&i.initial).unwrap_or(min) - min) / (max - min);
                    let slider = cx.new(|_| {
                        SliderState::new()
                            .min(0.)
                            .max(1.)
                            .step((step / (max - min)).clamp(1e-8, 1.) as f32)
                            .default_value(start as f32)
                    });
                    let sub = cx.subscribe(&slider, move |feed, _, event, cx| {
                        if let SliderEvent::Change(v) = event {
                            let fraction = f64::from(v.end()).clamp(0., 1.);
                            let new = min + (fraction * (max - min) / step).round() * step;
                            feed.input(&k, &id, new.clamp(min, max).into(), cx)
                        }
                    });
                    sliders.insert(
                        i.id.clone(),
                        Track {
                            state: slider,
                            down: Rc::default(),
                            focus: cx.focus_handle().tab_stop(true),
                            _watch: sub,
                        },
                    );
                }
            }
            let values = Scope::new();
            let scene = spec.scene(&values);
            cache.insert(
                key.clone(),
                Entry {
                    source: source.into(),
                    index,
                    seen: Instant::now(),
                    russian,
                    spec,
                    scene,
                    values,
                    sliders,
                    switches: HashMap::new(),
                    states: HashMap::new(),
                    shapes: Rc::default(),
                },
            );
        }
        let e = cache.get_mut(&key).unwrap();
        e.seen = Instant::now();
        e.index = index;
        if e.russian != russian {
            e.russian = russian;
            e.scene = e.spec.scene(&e.values)
        }
        e.shapes.borrow_mut().begin();
        let ui = Ui {
            feed: self,
            key: &key,
            look,
            entry: e,
            width: self.column().max(80.),
        };
        let mut root = col()
            .w_full()
            .py(px(10.))
            .gap(px(12.))
            .text_size(px(13.))
            .line_height(px(19.))
            .text_color(look.text);
        if let Ok(scene) = &e.scene
            && !scene.title.is_empty()
        {
            root = root.child(
                title(scene.title.clone())
                    .text_size(px(14.5))
                    .line_height(px(20.))
                    .debug_selector(|| format!("drawing: {}", scene.title)),
            )
        }
        for (n, i) in e.spec.inputs.iter().enumerate() {
            root = root.child(ui.control(i, n, cx))
        }
        match &e.scene {
            Ok(scene) => root = root.child(ui.body(&scene.body, cx)),
            Err(why) if e.spec.inputs.is_empty() => return Err(why.clone()),
            Err(why) => root = root.child(ui.error(0, why, cx)),
        }
        Ok(root.into_any_element())
    }
}
#[derive(Clone, Copy)]
struct Ui<'a> {
    feed: &'a Feed,
    key: &'a str,
    look: Look,
    entry: &'a Entry,
    width: f32,
}
impl Ui<'_> {
    fn id(self, n: usize, tag: impl std::fmt::Display) -> ElementId {
        named(self.key, &format!("{n}-{tag}"))
    }
    fn change<F: Fn(&mut State) + 'static>(
        self,
        n: usize,
        update: F,
        cx: &Context<Feed>,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + use<F> {
        let key = self.key.to_owned();
        let feed = cx.entity().downgrade();
        move |_, _, cx| {
            let _ = feed.update(cx, |f, cx| {
                f.interact(&key, true, |e| update(e.states.entry(n).or_default()), cx)
            });
        }
    }
    fn control(self, i: &spec::Input, n: usize, cx: &mut Context<Feed>) -> Div {
        let l = self.look;
        let v = self.entry.values.get(&i.id).unwrap_or(&i.initial);
        let mut line = row().w_full().flex_wrap().child(
            div()
                .min_w(px(76.))
                .text_color(l.muted)
                .child(i.label.clone()),
        );
        let put = |value: Value| {
            let (key, id) = (self.key.to_owned(), i.id.clone());
            cx.listener(move |f, _: &gpui::ClickEvent, _, cx| f.input(&key, &id, value.clone(), cx))
        };
        match &i.control {
            Control::Choice(options) => {
                for (j, s) in options.iter().enumerate() {
                    line = line.child(
                        action(self.id(0, format!("choice{n}-{j}")), s.clone(), v == s, l)
                            .on_click(put(s.clone().into())),
                    )
                }
            }
            Control::Switch => {
                let on = v == true;
                let end = if on { 1. } else { 0. };
                let at = self
                    .entry
                    .switches
                    .get(&i.id)
                    .filter(|_| !cx.reduce_motion())
                    .map_or(end, |slide| {
                        slide.position(cx.background_executor().now(), end)
                    });
                let key = self.key.to_owned();
                let id = i.id.clone();
                line = line.child(
                    div()
                        .id(self.id(0, format!("switch{n}")))
                        .role(gpui::Role::Switch)
                        .aria_label(i.label.clone())
                        .aria_toggled(if on {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|d| d.border_1().border_color(l.text).p(px(1.)))
                        .on_key_down(cx.listener(move |feed, event: &gpui::KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "space" | "enter")
                                && event.keystroke.modifiers == gpui::Modifiers::default()
                            {
                                cx.stop_propagation();
                                if !event.is_held {
                                    feed.input(&key, &id, (!on).into(), cx)
                                }
                            }
                        }))
                        .debug_selector(|| format!("switch: {}", i.label))
                        .w(px(32.))
                        .h(px(18.))
                        .p(px(2.))
                        .rounded_full()
                        .cursor_pointer()
                        .bg(if on { hue(l, 0) } else { l.selected })
                        .child(
                            div()
                                .debug_selector(|| format!("switch dot: {}", i.label))
                                .relative()
                                .left(px(14. * at))
                                .size(px(14.))
                                .rounded_full()
                                .bg(rgb(0xffffff))
                                .when(at != end, |d| {
                                    d.child(
                                        canvas(
                                            |_, window, _| window.request_animation_frame(),
                                            |_, _, _, _| {},
                                        )
                                        .absolute()
                                        .size_full(),
                                    )
                                }),
                        )
                        .on_click(put((!on).into())),
                )
            }
            Control::Slider { min, max, .. } => {
                let control = &self.entry.sliders[&i.id];
                let state = &control.state;
                let p = ((number(v).unwrap_or(*min) - min) / (max - min)) as f32;
                let thumb = SliderThumb::new(state)
                    .absolute()
                    .left(relative(p))
                    .top(px(-5.))
                    .ml(px(-7.))
                    .size(px(14.))
                    .rounded_full()
                    .bg(l.text)
                    .border_2()
                    .border_color(l.back);
                let track = SliderIndicator::new(state)
                    .relative()
                    .w_full()
                    .h(px(4.))
                    .rounded_full()
                    .bg(l.selected)
                    .child(div().h_full().w(relative(p)).rounded_full().bg(hue(l, 0)))
                    .child(thumb);
                let slider = Slider::new(state)
                    .track_focus(&control.focus)
                    .accessibility_label(i.label.clone())
                    .w_full()
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .child(SliderTrack::new(state).w_full().child(track))
                    .child(control.pointer());
                line = line
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(86.))
                            .mx(px(9.))
                            .debug_selector(|| format!("slider: {}", i.label))
                            .child(slider),
                    )
                    .child(div().text_right().min_w(px(54.)).child(num(v, &i.unit)))
            }
        }
        line
    }
    fn prose(self, id: ElementId, source: String, cx: &mut Context<Feed>) -> AnyElement {
        let linked = self.feed.prose.borrow_mut().visual_links(&source);
        self.feed
            .markdown(id, linked, cx)
            .style(Look::words(cx))
            .into_any_element()
    }
    fn error(self, n: usize, why: &str, cx: &mut Context<Feed>) -> Div {
        failure(self.id(n, "repair"), why, self.look, cx)
    }
    fn body(self, blocks: &[Rc<Block>], cx: &mut Context<Feed>) -> Div {
        let mut body = col().w_full().gap(px(14.));
        for b in blocks {
            let basic = State::default();
            let state = self.entry.states.get(&b.id).unwrap_or(&basic);
            let d = &b.data;
            let name = text(&d["title"]);
            let mut part = col()
                .w_full()
                .debug_selector(|| format!("block: {}", text(&d["type"])));
            if !name.is_empty() && d["type"] != "chart" {
                part = part.child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(self.look.muted)
                        .debug_selector(|| format!("heading: {name}"))
                        .child(name),
                )
            }
            let content = match d["type"].as_str().unwrap_or("") {
                "text" => div().child(self.prose(self.id(b.id, "text"), text(&d["text"]), cx)),
                "fault" => self.error(b.id, &text(&d["text"]), cx),
                "stats" | "cards" | "ask" | "steps" | "columns" | "tabs" => {
                    self.parts(b, state, cx)
                }
                "flow" => self.flow(b, state, cx),
                "chart" => self.chart(b, state, cx),
                "table" => self.table(b.id, d, state, cx),
                _ => self.bars(b, state, cx),
            };
            body = body.child(part.child(content))
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn eight_series_use_the_window_palette_and_then_start_again() {
        let light = Look::light();
        let dark = Look::dark();
        for n in 0..8 {
            assert_ne!(hue(light, n), hue(dark, n));
            for look in [light, dark] {
                assert_ne!(hue(look, n), hue(look, n + 1));
                assert_eq!(hue(look, n), hue(look, n + 8));
            }
        }
    }
}
