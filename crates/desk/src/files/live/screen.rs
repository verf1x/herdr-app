//! GPUI draws the latest browser frame. Keep the texture and pointer
//! listeners in this view so a movie never invalidates the chat.

use super::{Area, Tell};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, CursorStyle, DispatchPhase, Entity, FocusHandle,
    Focusable, KeyBinding, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, NativeView, ObjectFit, Pixels, Point, RenderImage, ScrollEvent, Task, Window,
    actions, canvas, div, img, px,
};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use web::frames::{ALT, Button, CMD, CTRL, Frames, Gesture, Input, SHIFT, Update};

actions!(screen, [Cut, Paste, Select, Undo, Redo]);

pub(super) fn keys(cx: &mut App) {
    let within = Some("PagePixels");
    let key = |mac, other| {
        if cfg!(target_os = "macos") {
            mac
        } else {
            other
        }
    };
    cx.bind_keys([
        KeyBinding::new(key("cmd-x", "ctrl-x"), Cut, within),
        KeyBinding::new(key("cmd-v", "ctrl-v"), Paste, within),
        KeyBinding::new(key("cmd-a", "ctrl-a"), Select, within),
        KeyBinding::new(key("cmd-z", "ctrl-z"), Undo, within),
        KeyBinding::new(key("cmd-shift-z", "ctrl-shift-z"), Redo, within),
    ]);
}

pub(super) enum Display {
    Native(NativeView),
    Pixels(Entity<Screen>),
}

impl Display {
    pub fn from(
        view: web::View,
        film: bool,
        tell: Tell,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Self> {
        match view {
            web::View::Native(raw) => {
                // SAFETY: this is a fresh, unattached view retained by
                // the page until after the Display has been dropped.
                let view = unsafe { NativeView::new(raw, window, cx) }.ok()?;
                view.reserve_action::<super::LoadAgain>();
                if film {
                    view.reserve_action::<gpui_base::input::Copy>();
                }
                Some(Self::Native(view))
            }
            web::View::Frames(stream) => Some(Self::Pixels(
                cx.new(|cx| Screen::new(stream, film, tell, window, cx)),
            )),
        }
    }

    pub fn element(&self, look: feed::look::Look, cx: &mut App) -> AnyElement {
        match self {
            Self::Native(view) => {
                view.set_background(look.back, cx);
                view.clone().into_any_element()
            }
            Self::Pixels(view) => view.clone().into_any_element(),
        }
    }

    pub fn hide(&self, cx: &mut App) {
        if let Self::Pixels(view) = self {
            view.update(cx, |v, _| {
                v.surface.last.set(None);
                v.drag.set(None);
            });
        }
    }
}

impl Focusable for Display {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self {
            Self::Native(view) => view.focus_handle(cx),
            Self::Pixels(view) => view.read(cx).focus.clone(),
        }
    }
}

#[derive(Default)]
struct Surface {
    area: Cell<Area>,
    last: Cell<Option<(u32, u32, f32)>>,
}

impl Surface {
    fn layout(&self, area: Area, scale: f32, stream: &Frames) {
        self.area.set(area);
        if area.is_empty() {
            return;
        }
        let width = f32::from(area.size.width).round().max(1.) as u32;
        let height = f32::from(area.size.height).round().max(1.) as u32;
        let scale = scale.clamp(1., 4.);
        let size = Some((width, height, scale));
        if self.last.replace(size) != size {
            stream.input(Input::Resize {
                width,
                height,
                scale,
            });
        }
    }

    fn pointer(
        &self,
        at: Point<Pixels>,
        gesture: Gesture,
        button: Option<MouseButton>,
        modifiers: Modifiers,
    ) -> Input {
        // GPUI reports positions in logical units even when the picture
        // has more than one device pixel per point.
        let local = at - self.area.get().origin;
        let button = match button {
            Some(MouseButton::Left) => Button::Left,
            Some(MouseButton::Right) => Button::Right,
            Some(MouseButton::Middle) => Button::Middle,
            _ => Button::None,
        };
        Input::Mouse {
            at: [local.x.into(), local.y.into()],
            gesture,
            button,
            modifiers: bits(modifiers),
        }
    }
}

pub(super) struct Screen {
    stream: Frames,
    focus: FocusHandle,
    film: bool,
    surface: Rc<Surface>,
    drag: Rc<Cell<Option<MouseButton>>>,
    picture: Option<Arc<RenderImage>>,
    cursor: CursorStyle,
    _updates: Task<()>,
}

impl Screen {
    fn new(
        stream: Frames,
        film: bool,
        tell: Tell,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|me, cx| {
            if let Some(image) = me.picture.take() {
                cx.drop_image(image, None)
            }
        })
        .detach();
        let receiver = stream.clone();
        let updates = cx.spawn_in(window, async move |page, cx| {
            let mut failed = false;
            while let Some(update) = receiver.next().await {
                let read = page.update_in(cx, |page, window, cx| match update {
                    Update::Picture(image) => {
                        let fresh = Arc::new(RenderImage::new([image::Frame::new(image)]));
                        if let Some(old) = page.picture.replace(fresh) {
                            cx.drop_image(old, Some(window));
                        }
                        cx.notify();
                    }
                    Update::Cursor(name) => {
                        let cursor = cursor(&name);
                        if cursor != page.cursor {
                            page.cursor = cursor;
                            cx.notify()
                        }
                    }
                    Update::Copy(words) => {
                        if page.surface.last.get().is_some() && page.focus.is_focused(window) {
                            cx.write_to_clipboard(ClipboardItem::new_string(words));
                        }
                    }
                    Update::Page(event) => {
                        failed |= matches!(event, web::Event::Fails(_));
                        tell(event)
                    }
                });
                if read.is_err() {
                    return;
                }
            }
            if !failed {
                tell(web::Event::Fails(web::Fail::Closed));
            }
        });
        Self {
            stream,
            focus: cx.focus_handle(),
            film,
            surface: Default::default(),
            drag: Default::default(),
            picture: None,
            cursor: CursorStyle::Arrow,
            _updates: updates,
        }
    }

    fn edit(&self, key: &str, shift: bool) {
        let command = if cfg!(target_os = "macos") { CMD } else { CTRL };
        self.stream.input(Input::Key {
            key: key.into(),
            typed: None,
            modifiers: command | if shift { SHIFT } else { 0 },
            repeat: false,
        });
    }

    fn paste(&self, cx: &App) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text())
            && text.len() <= 8 << 20
        {
            self.stream.input(Input::Paste(text))
        }
    }

    fn typing(&self, event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
        let keys = &event.keystroke;
        let mut modifiers = bits(keys.modifiers);
        if event.prefer_character_input && keys.key_char.is_some() {
            modifiers &= !(CTRL | ALT);
        }
        let main = if cfg!(target_os = "macos") { CMD } else { CTRL };
        if modifiers == main && matches!(keys.key.as_str(), "r" | "w") {
            return;
        }
        if modifiers == main && keys.key == "v" {
            self.paste(cx)
        } else {
            if modifiers & (CTRL | CMD) != 0
                && !matches!(
                    keys.key.as_str(),
                    "x" | "a"
                        | "c"
                        | "z"
                        | "y"
                        | "left"
                        | "right"
                        | "up"
                        | "down"
                        | "backspace"
                        | "delete"
                        | "home"
                        | "end"
                )
            {
                return;
            }
            self.stream.input(Input::Key {
                key: keys.key.clone(),
                typed: keys.key_char.clone(),
                modifiers,
                repeat: event.is_held,
            });
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    fn release(&self, event: &MouseUpEvent, cx: &mut App) {
        if self.drag.get() == Some(event.button) {
            self.drag.set(None);
            self.stream.input(self.surface.pointer(
                event.position,
                Gesture::Release(event.click_count as u32),
                Some(event.button),
                event.modifiers,
            ));
            cx.stop_propagation();
        }
    }
}

impl Render for Screen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let surface = self.surface.clone();
        let stream = self.stream.clone();
        let drag = self.drag.clone();
        let input = canvas(
            |_, _, _| (),
            move |area, _, window, _| {
                surface.layout(area, window.scale_factor(), &stream);
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && drag.get().is_some() {
                        stream.input(surface.pointer(
                            event.position,
                            Gesture::Move,
                            drag.get(),
                            event.modifiers,
                        ));
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .size_full();
        let mut panel = div()
            .id("live-pixels")
            .debug_selector(|| "live-pixels".into())
            .track_focus(&self.focus)
            .key_context("PagePixels")
            .size_full()
            .relative()
            .occlude()
            .cursor(self.cursor)
            .children(
                self.picture
                    .clone()
                    .map(|pixels| img(pixels).object_fit(ObjectFit::Fill).size_full()),
            )
            .child(input)
            .on_action(cx.listener(|me, _: &gpui_base::input::Copy, _, cx| {
                if me.film {
                    cx.propagate()
                } else {
                    me.edit("c", false)
                }
            }))
            .on_action(cx.listener(|me, _: &Paste, _, cx| me.paste(cx)))
            .on_action(cx.listener(|me, _: &Cut, _, _| me.edit("x", false)))
            .on_action(cx.listener(|me, _: &Undo, _, _| me.edit("z", false)))
            .on_action(cx.listener(|me, _: &Redo, _, _| me.edit("z", true)))
            .on_action(cx.listener(|me, _: &Select, _, _| me.edit("a", false)))
            .on_key_down(cx.listener(|me, e, window, cx| me.typing(e, window, cx)))
            .on_mouse_move(cx.listener(|me, e: &MouseMoveEvent, _, _| {
                if me.drag.get().is_none() {
                    me.stream.input(me.surface.pointer(
                        e.position,
                        Gesture::Move,
                        None,
                        e.modifiers,
                    ));
                }
            }))
            .on_scroll(cx.listener(|me, e: &ScrollEvent, _, cx| {
                let d = e.delta.pixel_delta(px(32.));
                let wheel = Gesture::Wheel([-f32::from(d.x), -f32::from(d.y)]);
                me.stream
                    .input(me.surface.pointer(e.position, wheel, None, e.modifiers));
                cx.stop_propagation();
            }));
        for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            panel = panel
                .on_mouse_down(
                    button,
                    cx.listener(|me, e: &MouseDownEvent, window, cx| {
                        me.focus.focus(window, cx);
                        me.drag.set(Some(e.button));
                        me.stream.input(me.surface.pointer(
                            e.position,
                            Gesture::Press(e.click_count as u32),
                            Some(e.button),
                            e.modifiers,
                        ));
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_up(button, cx.listener(|me, e, _, cx| me.release(e, cx)))
                .on_mouse_up_out(button, cx.listener(|me, e, _, cx| me.release(e, cx)));
        }
        panel
    }
}

fn bits(modifiers: Modifiers) -> u8 {
    (u8::from(modifiers.alt) * ALT)
        | (u8::from(modifiers.control) * CTRL)
        | (u8::from(modifiers.platform) * CMD)
        | (u8::from(modifiers.shift) * SHIFT)
}

fn cursor(name: &str) -> CursorStyle {
    use CursorStyle::*;
    match name {
        "text" | "vertical-text" => IBeam,
        "pointer" => PointingHand,
        "grab" => OpenHand,
        "grabbing" | "move" => ClosedHand,
        "crosshair" => Crosshair,
        "col-resize" => ResizeColumn,
        "row-resize" => ResizeRow,
        "e-resize" | "w-resize" | "ew-resize" => ResizeLeftRight,
        "n-resize" | "s-resize" | "ns-resize" => ResizeUpDown,
        "nw-resize" | "se-resize" | "nwse-resize" => ResizeUpLeftDownRight,
        "ne-resize" | "sw-resize" | "nesw-resize" => ResizeUpRightDownLeft,
        _ => Arrow,
    }
}
