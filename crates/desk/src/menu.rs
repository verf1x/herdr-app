//! One menu at a time. It opens where its button is, takes the keyboard and
//! gives it back.

pub(crate) mod links;
pub use crate::list::sections::Arrange;
pub use crate::model::rewind::Source as Rewind;

use crate::diffs::View;
use crate::model::Model;
use feed::button;
use feed::icons::icon;
use feed::lang::book as tr;
use feed::look::{Look, SMALL};
use gpui::prelude::*;
use gpui::{
    Anchor, AnyElement, App, Entity, FocusHandle, Focusable, KeyBinding, MouseButton, Pixels,
    Point, ScrollHandle, SharedString, Stateful, Subscription, Window, anchored, deferred, div, px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use std::rc::Rc;
use talk::Access;
use talk::wire::Turn;

gpui::actions!(desk, [CloseMenu, MenuUp, MenuDown, MenuTake]);

pub fn keys(cx: &mut App) {
    let bind = |context: &'static str| {
        let context = Some(context);
        [
            KeyBinding::new("escape", CloseMenu, context),
            KeyBinding::new("up", MenuUp, context),
            KeyBinding::new("down", MenuDown, context),
            KeyBinding::new("enter", MenuTake, context),
        ]
    };
    // Before the field over a long list, which has the same keys for itself.
    cx.bind_keys(["Desk > Menu", "Menu > Input"].into_iter().flat_map(bind));
}

/// What a line of a menu does.
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    Base(String),
    Separate(bool),
    Agent(String),
    ConfigureAgent,
    Launch(crate::Launch),
    NewTerminal,
    ProjectActions(String),
    ProjectTerminal {
        folder: String,
        agent: Option<String>,
    },
    ResumeTerminal(String),
    ReturnConsole(Box<crate::ReturnConsole>),
    UnreadConsole(Box<crate::ReturnConsole>, u64),
    CloseConsole(String),
    Model(Option<String>),
    Effort(Option<String>),
    Speed(Option<String>),
    Access(Option<Access>),
    Folder(String),
    AddFolder,
    Scratch,
    Repositories,
    MakeProject(String),
    PickTerminalFolder,
    /// A new thread in this project.
    NewIn(String),
    Project(String, Turn),
    /// Back into the list, and the next thread begins there.
    TakeBack(String),
    Close(String, talk::wire::Opening),
    Rename(String),
    Arrange(Box<Arrange>),
    ThreadWindow(String),
    ExportThread(String),
    RemoveCopy(String),
    Ports(String),
    Transfer(String),
    Branch(String, Box<feed::Branch>),
    Rewind(Box<Rewind>),
    Quote(String, String),
    Pin(String, bool),
    PinPast(Box<talk::Past>),
    RenamePast(Box<talk::Past>),
    Unread(String),
    Quiet(String, talk::Time, bool),
    /// Go on in a copy of this thread.
    Copy(String),
    /// A path or an identifier, into the clipboard.
    Clipboard(String),
    Asset(Box<links::Action>),
    /// What the changes are looked at against.
    View(View),
    /// Another checkout of the repository.
    Tree(String),
    Member(String),
    /// A new thread with this agent, for the comments on the code.
    NotesTo(String),
    CopyNotes,
    /// The agent keeps a short summary of the conversation.
    Compact,
    /// All lines of the menu, not the first few alone. It stays open.
    Whole,
    /// Switch between model choices and agents available to install.
    Installers,
    Give,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Head(String),
    Pick(Pick),
    /// Side by side, one of them chosen.
    Buttons(Vec<(String, bool, Do)>),
    Rule,
    /// Words only.
    Say(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    icon: Option<&'static str>,
    name: String,
    /// On a line of its own.
    about: String,
    /// Quiet, after the name.
    tail: String,
    on: bool,
    act: Do,
    /// What takes it out of the list; the menu stays open.
    cross: Option<(&'static str, Box<Do>)>,
}

impl Line {
    pub fn pick(name: impl Into<String>, on: bool, act: Do) -> Self {
        Line::Pick(Pick {
            icon: None,
            name: name.into(),
            about: String::new(),
            tail: String::new(),
            on,
            act,
            cross: None,
        })
    }

    fn change(mut self, change: impl FnOnce(&mut Pick)) -> Self {
        if let Line::Pick(pick) = &mut self {
            change(pick);
        }
        self
    }

    pub fn with(self, icon: &'static str) -> Self {
        self.change(|p| p.icon = Some(icon))
    }

    pub fn about(self, words: impl Into<String>) -> Self {
        self.change(|p| p.about = words.into())
    }

    pub fn tail(self, words: impl Into<String>) -> Self {
        self.change(|p| p.tail = words.into())
    }

    pub fn cross(self, tip: &'static str, act: Do) -> Self {
        self.change(|p| p.cross = Some((tip, Box::new(act))))
    }
}

/// What a menu shows for the words in its field.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lines {
    pub all: Vec<Line>,
    /// Stays while the rest scrolls.
    pub foot: Vec<Line>,
    /// A long list has a field over it: what the empty one says.
    pub find: Option<tr::Text>,
}

impl From<Vec<Line>> for Lines {
    fn from(all: Vec<Line>) -> Self {
        Self {
            all,
            ..Self::default()
        }
    }
}

type Make = Rc<dyn Fn(&Model, &str) -> Lines>;

pub struct Menu {
    /// Whose it is: the name of its button.
    pub of: SharedString,
    pub lines: Lines,
    make: Make,
    give: Option<crate::give::Give>,
    /// A transfer dialog suspended while the agent menu has focus.
    previous: Option<crate::over::Over>,
    field: Option<(Entity<InputState>, Subscription)>,
    /// Where the pointer was, for a menu without a button.
    at: Option<Point<Pixels>>,
    chosen: Option<usize>,
    /// The person asked for all lines.
    whole: bool,
    pub(crate) installers: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    pub(crate) back: Option<FocusHandle>,
}

/// The same button can open a fresh menu with identical lines. Its
/// handlers, focus and scroll handle belong to the new instance.
#[derive(PartialEq)]
pub(crate) struct Face {
    focus: FocusHandle,
    lines: Lines,
    chosen: Option<usize>,
    whole: bool,
}

impl Menu {
    pub(crate) fn face(&self) -> Face {
        Face {
            focus: self.focus.clone(),
            lines: self.lines.clone(),
            chosen: self.chosen,
            whole: self.whole,
        }
    }

    fn all(&self) -> impl Iterator<Item = &Line> {
        self.lines.all.iter().chain(&self.lines.foot)
    }

    fn picks(&self) -> Vec<usize> {
        let picks = self.all().enumerate();
        let picks = picks.filter(|l| matches!(l.1, Line::Pick(_)));
        picks.map(|l| l.0).collect()
    }

    /// The next line that can be chosen; around the ends.
    fn step(&mut self, by: isize) {
        let picks = self.picks();
        if picks.is_empty() {
            return;
        }
        let at = self.chosen.and_then(|c| picks.iter().position(|p| *p == c));
        let next = match at {
            Some(at) => (at as isize + by).rem_euclid(picks.len() as isize) as usize,
            None if by > 0 => 0,
            None => picks.len() - 1,
        };
        self.chosen = Some(picks[next]);
        self.scroll.scroll_to_item(picks[next]);
    }
}

/// Whether all lines of this menu are asked for.
pub fn is_whole(model: &Model, of: &str) -> bool {
    model.menu.as_ref().is_some_and(|m| m.of == of && m.whole)
}

/// Whether the keyboard comes back here when the menu closes.
pub fn borrows(model: &Model, from: &FocusHandle) -> bool {
    let menu = model.menu.as_ref();
    menu.is_some_and(|m| m.back.as_ref() == Some(from))
}

/// A field over the lines, with the keyboard in it.
fn field(
    model: &Entity<Model>,
    words: tr::Text,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<InputState>, Subscription) {
    let field = crate::words::search_field(model, words, window, cx);
    field.focus_handle(cx).focus(window, cx);
    let of = model.downgrade();
    let hears = window.subscribe(&field, cx, move |_, event, _, cx| {
        if let (InputEvent::Change, Some(model)) = (event, of.upgrade()) {
            again(&model, true, cx);
        }
    });
    (field, hears)
}

/// Does what a line says. All but one close the menu.
pub(crate) fn give(
    model: &Entity<Model>,
    row: &serde_json::Value,
    window: &mut Window,
    cx: &mut App,
) {
    let request = crate::give::Give::new(row, &model.read(cx).desk);
    pick_agent(model, request, window, cx);
}

pub(crate) fn pick_agent(
    model: &Entity<Model>,
    request: crate::give::Give,
    window: &mut Window,
    cx: &mut App,
) {
    let previous = if request.heading().is_some() {
        model.update(cx, |m, _| m.over.take())
    } else {
        None
    };
    open(
        model,
        "give",
        |m, words| {
            m.menu
                .as_ref()
                .and_then(|menu| menu.give.as_ref())
                .map(|g| g.lines(m, words))
                .unwrap_or_default()
        },
        Some(window.mouse_position()),
        window,
        cx,
    );
    model.update(cx, |m, cx| {
        if let Some(menu) = &mut m.menu {
            menu.previous = previous;
            menu.give = Some(request);
            menu.chosen = None;
        }
        m.ask(talk::wire::Request::Agents);
        refresh(m, false, cx);
        cx.notify();
    });
}

fn take(model: &Entity<Model>, act: Do, window: &mut Window, cx: &mut App) {
    if model
        .read(cx)
        .menu
        .as_ref()
        .is_some_and(|m| m.give.is_some())
    {
        match act {
            Do::Give => {
                let request = model.update(cx, |m, _| m.menu.as_mut()?.give.take());
                close(model, window, cx);
                if let Some(request) = request {
                    model.update(cx, |m, cx| request.submit(m, cx));
                }
                return;
            }
            Do::Agent(_) | Do::Model(_) | Do::Effort(_) | Do::Speed(_) | Do::Separate(_) => {
                model.update(cx, |m, cx| {
                    if let Some(menu) = &mut m.menu
                        && let Some(g) = &mut menu.give
                    {
                        if matches!(act, Do::Agent(_) | Do::Model(_)) && menu.whole {
                            menu.field = None;
                            menu.whole = false;
                            menu.focus.focus(window, cx);
                            menu.scroll.scroll_to_item(0);
                        }
                        g.choose(&m.desk, act);
                        menu.chosen = None;
                    }
                    refresh(m, false, cx);
                    cx.notify();
                });
                return;
            }
            _ => {}
        }
    }
    if matches!(act, Do::Agent(_)) && is_whole(model.read(cx), "model") {
        model.update(cx, |m, cx| {
            let Some(menu) = &mut m.menu else { return };
            menu.focus.focus(window, cx);
            menu.field = None;
            menu.whole = false;
            menu.chosen = None;
            menu.scroll.scroll_to_item(0);
            m.run(act, window, cx);
            refresh(m, false, cx);
        });
        return;
    }
    if act == Do::Installers {
        model.update(cx, |m, cx| {
            let Some(menu) = &mut m.menu else { return };
            menu.installers = !menu.installers;
            if menu.installers && m.terminal {
                m.ask(talk::wire::Request::Agents);
            }
            refresh(m, true, cx);
            cx.notify();
        });
        return;
    }
    if act != Do::Whole {
        close(model, window, cx);
        return model.update(cx, |model, cx| model.run(act, window, cx));
    }
    model.update(cx, |model, _| {
        model.menu.iter_mut().for_each(|m| m.whole = true);
    });
    again(model, false, cx);
    let menu = model.read(cx).menu.as_ref();
    if let Some(words) = menu
        .filter(|m| m.field.is_none())
        .and_then(|m| m.lines.find)
    {
        let field = field(model, words, window, cx);
        model.update(cx, |model, _| {
            if let Some(menu) = &mut model.menu {
                menu.field = Some(field);
            }
        });
    }
}

pub fn open(
    model: &Entity<Model>,
    of: impl Into<SharedString>,
    make: impl Fn(&Model, &str) -> Lines + 'static,
    at: Option<Point<Pixels>>,
    window: &mut Window,
    cx: &mut App,
) {
    let of = of.into();
    if of == "model" && Model::try_model_picker(model, window, cx) {
        return;
    }
    let make: Make = Rc::new(make);
    let focus = cx.focus_handle();
    let back = crate::over::replace(model, window, cx);
    let lines = make(model.read(cx), "");
    focus.focus(window, cx);
    let field = lines.find.map(|words| field(model, words, window, cx));
    let on = |l: &Line| matches!(l, Line::Pick(Pick { on: true, .. }));
    if (of == "agent" || (of == "model" && model.read(cx).desk.agent_here().is_none()))
        && model.read(cx).terminal
    {
        model.read(cx).ask(talk::wire::Request::Agents);
    }
    let menu = Menu {
        of,
        chosen: lines.all.iter().position(on),
        lines,
        make,
        give: None,
        previous: None,
        field,
        at,
        whole: false,
        installers: false,
        scroll: ScrollHandle::new(),
        focus,
        back,
    };
    model.update(cx, |model, cx| {
        if menu.of == "terminal-folders" {
            cx.emit(crate::Happened::Machines);
        }
        model.menu = Some(menu);
        cx.notify();
    });
}

/// Its lines for what is in the field and in the model now. `typed`: the first
/// one is chosen.
fn again(model: &Entity<Model>, typed: bool, cx: &mut App) {
    model.update(cx, |model, cx| {
        refresh(model, typed, cx);
        cx.notify();
    });
}

/// What the menu offers may have become another by itself.
pub fn refresh(model: &mut Model, typed: bool, cx: &App) {
    let Some(menu) = &model.menu else { return };
    let words = menu.field.as_ref().map(|f| f.0.read(cx).value());
    let words = words.unwrap_or_default();
    let lines = (menu.make)(model, words.trim());
    if let Some(menu) = &mut model.menu
        && (typed || menu.lines != lines)
    {
        menu.lines = lines;
        let picks = menu.picks();
        // A newly installed program disappears from this list. Enter
        // must never start the next installer that took over its line.
        let first = typed || menu.installers;
        if first {
            menu.scroll.scroll_to_item(0);
        }
        if first || menu.chosen.is_some_and(|c| !picks.contains(&c)) {
            menu.chosen = picks.first().copied();
        }
    }
}

pub fn close(model: &Entity<Model>, window: &mut Window, cx: &mut App) {
    let menu = model.update(cx, |model, cx| {
        cx.notify();
        let mut menu = model.menu.take()?;
        if let Some(previous) = menu.previous.take() {
            model.over = Some(previous);
            if let Some(selection) = menu.give.take() {
                selection.submit(model, cx);
            }
        }
        Some(menu)
    });
    if let Some(back) = menu.and_then(|m| m.back) {
        back.focus(window, cx);
    }
}

/// Where a menu stands to its button.
#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    /// The button is at the bottom of the window.
    Over,
    Under,
}

/// Buttons that act on mouse down need the same action for assistive clients.
/// Running it directly also works when the center of the row is clipped.
pub(crate) trait Press {
    fn on_press(self, act: impl Fn(&mut Window, &mut App) + Clone + 'static) -> Self;
}

impl Press for Stateful<gpui::Div> {
    fn on_press(self, act: impl Fn(&mut Window, &mut App) + Clone + 'static) -> Self {
        let mouse = act.clone();
        self.on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.prevent_default();
            mouse(window, cx);
        })
        .on_a11y_action(gpui::AccessibleAction::Click, move |_, window, cx| {
            act(window, cx)
        })
    }
}

/// Makes a button open a menu over it, and draws the menu when it is open.
pub fn on_button(
    button: Stateful<gpui::Div>,
    of: &'static str,
    model: &Entity<Model>,
    lines: impl Fn(&Model, &str) -> Lines + 'static,
    cx: &App,
) -> gpui::Div {
    beside_button(button, of, Side::Over, None, model, lines, cx)
}

pub fn beside_button(
    button: Stateful<gpui::Div>,
    of: &'static str,
    side: Side,
    panel: Option<&FocusHandle>,
    model: &Entity<Model>,
    lines: impl Fn(&Model, &str) -> Lines + 'static,
    cx: &App,
) -> gpui::Div {
    let is_open = model.read(cx).menu.as_ref().is_some_and(|m| m.of == of);
    let (to, lines) = (model.clone(), Rc::new(lines));
    let panel = panel.cloned();
    let look = Look::of(cx);
    let button = button
        .aria_expanded(is_open)
        .when(is_open, |d| d.bg(look.selected))
        .on_press(move |window, cx| {
            cx.stop_propagation();
            // The outside mouse handler may have closed it before this press.
            if is_open {
                if to.read(cx).menu.as_ref().is_some_and(|m| m.of == of) {
                    close(&to, window, cx);
                }
                return;
            }
            // The button acts on mouse down, before GPUI can focus its panel.
            // Remember that panel as the place to return the keyboard to.
            if let Some(panel) = &panel {
                panel.focus(window, cx);
            }
            if matches!(of, "branch" | "checkout") {
                to.update(cx, |m, cx| m.branches(false, cx));
            }
            let lines = lines.clone();
            open(&to, of, move |m, w| lines(m, w), None, window, cx);
        });
    div()
        .relative()
        .flex_none()
        .child(button)
        .children(place(of, side, model, cx))
}

/// The menu that was opened at the pointer, when it is the one of this name.
pub fn draw(of: &str, model: &Entity<Model>, cx: &App) -> Option<AnyElement> {
    place(of, Side::Under, model, cx)
}

/// A menu may stay open through a resize or a change of window zoom.
#[derive(gpui::IntoElement)]
struct Card {
    content: Stateful<gpui::Div>,
    transfer: bool,
}

impl RenderOnce for Card {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let room = window.viewport_size();
        let width = if self.transfer {
            crate::transfer::WIDTH
        } else {
            340.
        };
        let width = (f32::from(room.width) - 16.).clamp(1., width);
        self.content
            .min_w(px(width.min(220.)))
            .max_w(px(width))
            .max_h(px((f32::from(room.height) - 16.).clamp(1., 420.)))
    }
}

fn place(of: &str, side: Side, model: &Entity<Model>, cx: &App) -> Option<AnyElement> {
    let look = Look::of(cx);
    let menu = model.read(cx).menu.as_ref().filter(|m| m.of == of)?;
    let line = |n: usize, line: &Line| {
        let chosen = menu.chosen == Some(n);
        draw_line(n, line, chosen, model, look)
    };
    let all = menu.lines.all.iter().enumerate().map(|(n, l)| line(n, l));
    let first = menu.lines.all.len();
    let foot = menu.lines.foot.iter().enumerate();
    let foot = foot.map(|(n, l)| line(first + n, l));
    let field = menu.field.as_ref().map(|(field, _)| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(34.))
            .px(px(9.))
            .mb(px(4.))
            .border_b_1()
            .border_color(look.border)
            .child(icon("search", 13., look.dim))
            .child(div().flex_1().child(Input::new(field)))
    });
    let step = |by: isize| {
        let model = model.clone();
        move |cx: &mut App| {
            model.update(cx, |model, cx| {
                model.menu.iter_mut().for_each(|m| m.step(by));
                cx.notify();
            })
        }
    };
    let (up, down) = (step(-1), step(1));
    let (taken, out, esc) = (model.clone(), model.clone(), model.clone());
    // A composer popup opens towards the draft. It should not cover the
    // adjacent file, even when the draft sits in a narrow column.
    let right = matches!(of, "model" | "access" | "context" | "agent");
    let under =
        side == Side::Under || (of == "access" && model.read(cx).desk.page == crate::Page::New);
    let card = div()
        .id("menu")
        .debug_selector(|| format!("popup: {of}"))
        .occlude()
        .track_focus(&menu.focus)
        .key_context("Menu")
        .flex()
        .flex_col()
        .when(menu.previous.is_some(), |d| {
            d.w(px(crate::transfer::WIDTH)).h(px(420.))
        })
        .when(of == "model", |d| d.w(px(290.)))
        .when(of == "context", |d| d.w(px(270.)))
        .when(of == "access", |d| d.w(px(300.)))
        .p(px(5.))
        .rounded(px(12.))
        .border_1()
        .border_color(look.border)
        .bg(look.over)
        .shadow_lg()
        .text_size(px(13.))
        .text_color(look.text)
        .when_some(
            menu.give.as_ref().and_then(|g| g.heading()),
            |d, heading| {
                let model = model.clone();
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .p(px(5.))
                        .gap(px(8.))
                        .child(
                            button("give-back".into(), "chevron-left", tr::BACK.get(), look)
                                .debug_selector(|| "give-back".into())
                                .on_click(move |_, w, cx| close(&model, w, cx)),
                        )
                        .child(heading),
                )
            },
        )
        .children(field)
        .child(
            div()
                .id("menu-lines")
                .flex()
                .flex_col()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&menu.scroll)
                .children(all),
        )
        .child(div().flex_none().children(foot))
        // Each is bound to a key of its own, or Esc would reach the turn that goes on.
        .on_action(move |_: &MenuUp, _, cx| up(cx))
        .on_action(move |_: &MenuDown, _, cx| down(cx))
        .on_action(move |_: &MenuTake, window, cx| {
            let menu = taken.read(cx).menu.as_ref();
            if menu.is_some_and(|m| {
                m.give.is_some()
                    && m.chosen.is_none()
                    && m.lines
                        .foot
                        .iter()
                        .any(|l| matches!(l, Line::Pick(Pick { act: Do::Give, .. })))
            }) {
                return take(&taken, Do::Give, window, cx);
            }
            let line = menu.and_then(|m| m.all().nth(m.chosen?).cloned());
            if let Some(Line::Pick(pick)) = line {
                take(&taken, pick.act, window, cx);
            }
        })
        .on_action(move |_: &CloseMenu, window, cx| close(&esc, window, cx))
        .on_mouse_down_out(move |event, window, cx| {
            if !out.read(cx).hits_notice(event.position) {
                close(&out, window, cx);
            }
        });
    let card = Card {
        content: card,
        transfer: menu.previous.is_some(),
    };
    if menu.previous.is_some() {
        return Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_center()
                .child(card)
                .into_any_element(),
        );
    }
    let place = match menu.at {
        Some(at) => anchored().position(at).anchor(Anchor::TopLeft),
        None if under => anchored()
            .anchor(if right {
                Anchor::TopRight
            } else {
                Anchor::TopLeft
            })
            .offset(gpui::point(px(0.), px(6.))),
        None => anchored()
            .anchor(if right {
                Anchor::BottomRight
            } else {
                Anchor::BottomLeft
            })
            .offset(gpui::point(px(0.), px(-6.))),
    };
    let place = place.snap_to_window_with_margin(px(8.)).child(card);
    let layer = deferred(place).with_priority(1);
    let layer = match menu.at {
        Some(_) => div().absolute().child(layer),
        None => {
            let at = if under {
                div().absolute().bottom_0()
            } else {
                div().absolute().top_0()
            };
            let at = if right { at.right_0() } else { at.left_0() };
            at.child(layer)
        }
    };
    Some(layer.into_any_element())
}

fn draw_line(n: usize, line: &Line, chosen: bool, model: &Entity<Model>, look: Look) -> AnyElement {
    let press = |act: &Do| {
        let (model, act) = (model.clone(), act.clone());
        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
            take(&model, act.clone(), window, cx);
        }
    };
    match line {
        Line::Head(words) => div()
            .flex_none()
            .px(px(8.))
            .pt(px(7.))
            .pb(px(4.))
            .text_size(px(11.))
            .text_color(look.dim)
            .child(words.clone())
            .into_any_element(),
        Line::Say(words) => div()
            .id(("menu-status", n))
            .role(gpui::Role::Status)
            .aria_label(words.clone())
            .px(px(8.))
            .py(px(6.))
            .text_size(px(SMALL))
            .text_color(look.muted)
            .debug_selector(|| format!("menu: {words}"))
            .child(words.clone())
            .into_any_element(),
        Line::Rule => div()
            .flex_none()
            .h(px(1.))
            .my(px(5.))
            .bg(look.border)
            .into_any_element(),
        Line::Buttons(all) => {
            let selected = all.iter().position(|(_, on, _)| *on);
            let all = all.iter().enumerate().map(|(k, (name, on, act))| {
                div()
                    .id(("choice", n * 100 + k))
                    .role(gpui::Role::RadioButton)
                    .aria_label(name.clone())
                    .aria_toggled(if *on {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .debug_selector(|| format!("choice: {name}"))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .text_size(px(SMALL))
                    .text_color(if *on { look.text } else { look.muted })
                    .hover(|s| s.text_color(look.text))
                    .when_some(
                        match act {
                            Do::Agent(id) => Some(feed::icons::agent_mark(id)),
                            _ => None,
                        },
                        |d, mark| {
                            d.flex()
                                .items_center()
                                .gap(px(6.))
                                .child(feed::icons::glyph(mark, 13., look.muted, look))
                        },
                    )
                    .child(name.clone())
                    .on_click(press(act))
            });
            div()
                .flex()
                .flex_wrap()
                .gap(px(2.))
                .px(px(3.))
                .pb(px(3.))
                .children(all)
                .map(|d| crate::pill::track(d, ("choice-track", n), selected, look.selected))
                .into_any_element()
        }
        Line::Pick(pick) => {
            let group = format!("line-{n}");
            let on = pick.on.then(|| icon("check", 13., look.text));
            let cross = pick.cross.as_ref().map(|(tip, act)| {
                let (model, act) = (model.clone(), act.as_ref().clone());
                button(("cross", n).into(), "x", tip, look)
                    .debug_selector(|| format!("cross-{n}"))
                    .absolute()
                    .right(px(-4.))
                    .top(px(-3.))
                    .size(px(22.))
                    .invisible()
                    .group_hover(group.clone(), |s| s.visible())
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        model.update(cx, |model, cx| model.run(act.clone(), window, cx));
                        again(&model, false, cx);
                    })
            });
            let has_cross = cross.is_some();
            let end = div()
                .relative()
                .flex_none()
                .size(px(16.))
                .children(on.map(|on| {
                    let on = div().pt(px(1.5)).child(on);
                    match has_cross {
                        true => on.group_hover(group.clone(), |s| s.invisible()),
                        false => on,
                    }
                }))
                .children(cross);
            let named = group.clone();
            div()
                .id(("line", n))
                .role(gpui::Role::MenuItem)
                .aria_label(pick.name.clone())
                .aria_selected(pick.on)
                .when(!pick.about.is_empty() || !pick.tail.is_empty(), |d| {
                    let words = match (pick.about.as_str(), pick.tail.as_str()) {
                        ("", tail) => tail.to_owned(),
                        (about, "") => about.to_owned(),
                        (about, tail) => format!("{about} – {tail}"),
                    };
                    d.aria_description(words)
                })
                .debug_selector(|| named)
                .group(group)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(9.))
                .px(px(8.))
                .py(px(6.))
                .rounded(px(8.))
                .cursor_pointer()
                .when(chosen, |d| d.bg(look.hover))
                .hover(|s| s.bg(look.hover))
                .when_some(
                    match &pick.act {
                        Do::Launch(crate::Launch::In(path)) => {
                            Some(path.to_string_lossy().into_owned())
                        }
                        Do::Launch(crate::Launch::Install(recipe)) => Some(recipe.clone()),
                        Do::Launch(crate::Launch::Login(command)) => Some(command.join(" ")),
                        _ => None,
                    },
                    |d, command| d.tooltip(feed::says(command)),
                )
                .children(
                    pick.icon
                        .map(|m| feed::icons::glyph(m, 14., look.muted, look)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .when_some(
                                    match &pick.act {
                                        Do::Asset(action) => Some(format!("asset-{}", action.id())),
                                        Do::Launch(crate::Launch::Upgrade(_)) => {
                                            Some("agent-upgrade".into())
                                        }
                                        Do::ConfigureAgent => Some("open-agent-profile".into()),
                                        Do::Scratch => Some("no-project".into()),
                                        Do::Repositories => Some("repositories".into()),
                                        Do::Member(path) => {
                                            Some(format!("member-{}", crate::words::name(path)))
                                        }
                                        Do::MakeProject(_) => Some("make-project".into()),
                                        Do::Installers => Some("agent-installers".into()),
                                        Do::Transfer(_) => Some("transfer-from-thread".into()),
                                        Do::ProjectActions(_) => {
                                            Some("open-project-actions".into())
                                        }
                                        Do::ThreadWindow(_) => Some("open-thread-window".into()),
                                        Do::ExportThread(_) => Some("export-thread".into()),
                                        Do::RemoveCopy(_) => Some("remove-copy".into()),
                                        Do::Arrange(action)
                                            if matches!(action.as_ref(), Arrange::Pick(_)) =>
                                        {
                                            Some("arrange-thread".into())
                                        }
                                        Do::Branch(..) => Some("branch-from-message".into()),
                                        Do::Rewind(..) => Some("rewind-from-message".into()),
                                        Do::Quote(..) => Some("quote-selection".into()),
                                        Do::Agent(id) => Some(format!("to-{id}")),
                                        Do::Model(Some(id)) => Some(format!("pick-model-{id}")),
                                        _ => None,
                                    },
                                    |d, id| d.debug_selector(move || id),
                                )
                                .truncate()
                                .child(pick.name.clone()),
                        )
                        .when(!pick.about.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(look.dim)
                                    .child(pick.about.clone()),
                            )
                        }),
                )
                .when(!pick.tail.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(px(SMALL))
                            .text_color(look.dim)
                            .child(pick.tail.clone()),
                    )
                })
                .when(pick.on || has_cross, |d| d.child(end))
                .on_click(press(&pick.act))
                .into_any_element()
        }
    }
}
