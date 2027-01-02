//! The list of threads and projects. What stands in it says `list`; here it is drawn.

mod motion;
mod prepared;
mod sections;
use prepared::{Detail, Prepared};

use crate::desk::{Engine, Mark, Page, closable, mark};
use crate::limits::{self, Limits};
use crate::list::{Line, More, Part};
use crate::menu::Press as _;
use crate::menu::{self, Do};
use crate::model::{Happened, Model};
use crate::over::{self, Place};
use crate::projects::{Badge, Project, badges, of, tally};
use crate::shape::{Kind, Shape, Sign};
use crate::tune::Tune;
use crate::words::{ago, called, name, program};
use feed::icons::{icon, spinner};
use feed::lang::book as tr;
use feed::look::{Look, SMALL};
use feed::{Tip, button, now};
use gpui::prelude::*;
use gpui::{
    AnyElement, Context, DragMoveEvent, Empty, Entity, FontWeight, MouseButton, MouseDownEvent,
    ScrollStrategy, SharedString, Stateful, Task, Window, div, px, size,
};
use gpui_base::{VirtualListScrollHandle, v_virtual_list};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;
use talk::wire::{Row, Turn};

pub const WIDTH: f32 = 268.;
pub fn width(model: &Model) -> f32 {
    model.desk.kept.sidebar.unwrap_or(WIDTH).clamp(180., 600.)
}
/// The bar on top, as high as the one over the conversation.
pub const BAR: f32 = 46.;
// Outside the floating Stillglass sidebar, in logical window points.
pub(super) const GLASS_LEFT: f32 = 6.;
pub(super) const GLASS_TOP: f32 = 4.;
const GLASS_SEARCH: f32 = 46.;
const GLASS_FOOT: f32 = 38.;
/// The system draws the traffic lights in window points even when GPUI
/// content is zoomed out. The same inset follows the list toggle.
pub fn lights(window: &Window) -> f32 {
    if cfg!(target_os = "macos") && !window.is_fullscreen() {
        78. / window.content_zoom()
    } else {
        8.
    }
}
/// The line under the list.
pub const FOOT: f32 = 40.;
/// The field that opens the search, with the button of the look beside it.
pub const SEARCH: f32 = 40.;
/// Between two parts of a list: it is dragged.
const PULL: f32 = 11.;

type Badges = Rc<BTreeMap<String, Badge>>;

/// Sizes in the list: all follow one choice, the heights of rows another one, too.
#[derive(Clone, Copy)]
struct Size {
    scale: f32,
    high: f32,
}

impl Size {
    fn of(shape: &Shape) -> Self {
        Self {
            scale: shape.scale as f32 / 100.,
            high: shape.high as f32 / 100.,
        }
    }

    /// To half a point, so that lines stay sharp.
    fn z(self, n: f32) -> f32 {
        (n * self.scale * 2.).round() / 2.
    }

    fn y(self, n: f32) -> f32 {
        (n * self.scale * self.high * 2.).round() / 2.
    }

    /// Over and under what a row of several lines has in it.
    fn pad(self) -> f32 {
        ((22. * (self.high - 1.) * self.scale).round() / 2.).max(-4.)
    }

    fn line(self, line: &Line) -> f32 {
        match line {
            Line::Head { .. } => self.z(30.) + 6.,
            Line::Project { open: None, .. } => self.y(32.) + 1.,
            Line::Project { .. } => self.y(32.) + 2.,
            Line::Checkout { .. } => self.y(30.) + 1.,
            Line::Thread { kind, .. } => match kind {
                Kind::Line => self.y(30.),
                Kind::Two => self.z(5.) + self.z(20.) + self.z(17.) + self.z(6.) + 2. * self.pad(),
                Kind::Card => {
                    let lines = self.z(20.) + self.z(19.) + self.z(17.) + 2. * self.z(2.);
                    self.z(7.) + lines + self.z(8.) + 2. * self.pad()
                }
            },
            Line::More { .. } | Line::Empty | Line::Quiet => 28.,
        }
    }
}

/// The line between two parts, while it is dragged.
struct Pull;

pub struct Side {
    model: Entity<Model>,
    /// Of the one part or the upper one, and of the lower one.
    scrolls: [VirtualListScrollHandle; 2],
    /// Logical pixels from the top of the divider to the initial press.
    pull_offset: f32,
    inbox: bool,
    other_scroll: VirtualListScrollHandle,
    motion: [motion::Motion; 2],
    reveal: [bool; 2],
    /// The row under the pointer: it has buttons.
    hovered: Option<SharedString>,
    prepared: Option<Prepared>,
    detail: Option<Detail>,
    pub(super) draws: u64,
    pub(super) layouts: u64,
    pub(super) visible: [usize; 2],
    _ages: Task<()>,
}

/// What all rows of one drawing are drawn with.
#[derive(Clone)]
struct Ink {
    look: Look,
    shape: Shape,
    size: Size,
    badges: Badges,
    projects: Rc<Vec<Project>>,
    /// The first nine, while they say which digit opens them.
    digits: Rc<Vec<usize>>,
}

impl Side {
    pub fn new(model: Entity<Model>, cx: &mut Context<Self>) -> Self {
        cx.observe(&model, |side: &mut Self, model, cx| {
            let model = model.read(cx);
            if model.desk.list_hidden() {
                side.motion = Default::default();
                side.prepared = None;
                side.detail = None;
                return;
            }
            if side
                .prepared
                .as_ref()
                .is_some_and(|p| p.fits(model, Look::of(cx)))
                && side.detail.as_ref() == Some(&Detail::of(model))
            {
                return;
            }
            cx.notify();
        })
        .detach();
        cx.subscribe(&model, |side: &mut Self, _, event, cx| {
            // Wait for the actual virtual indices, including rows leaving the list.
            if matches!(event, Happened::Page) {
                side.reveal = [true; 2];
                cx.notify();
            }
        })
        .detach();
        // The times in the rows age by themselves.
        let ages = cx.spawn(async move |side, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
                if side
                    .update(cx, |side, cx| {
                        if side.prepared.is_some() {
                            side.prepared = None;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        Self {
            model,
            pull_offset: 0.,
            scrolls: [
                VirtualListScrollHandle::new(),
                VirtualListScrollHandle::new(),
            ],
            inbox: false,
            other_scroll: VirtualListScrollHandle::new(),
            hovered: None,
            motion: Default::default(),
            reveal: [false; 2],
            prepared: None,
            detail: None,
            draws: 0,
            layouts: 0,
            visible: [0; 2],
            _ages: ages,
        }
    }

    fn line(
        &self,
        index: usize,
        line: &Line,
        ink: &Ink,
        saved: Option<&motion::Saved>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = ink.look;
        let tall = ink.size.line(line);
        let row = match line {
            Line::Head { part, count, open } => self.head(*part, *count, *open, ink, cx),
            Line::Project { at, open } => self.project(*at, *open, ink, cx),
            Line::Checkout { .. } => self.checkout(line, ink, cx),
            Line::Thread { .. } => self.thread(line, ink, saved, cx),
            Line::More { of, count, nested } => self.more(of, *count, *nested, ink, cx),
            Line::Empty => note(index, tr::NO_THREADS_YET.get(), ink.dent(), look),
            Line::Quiet => {
                let words = tr::NOTHING_IS_RUNNING_NOW.get();
                note(index, words, 0., look)
            }
        };
        div()
            .h(px(tall))
            .w_full()
            .px(px(8.))
            .child(row)
            .into_any_element()
    }

    fn head(
        &self,
        part: Part,
        count: usize,
        open: Option<bool>,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = ink.look;
        let manual = ink.shape.group == crate::shape::Group::Manual;
        let words = match part {
            Part::Projects => tr::PROJECTS.get(),
            Part::Pinned => tr::PINNED.get(),
            Part::Section(id) => self
                .model
                .read(cx)
                .desk
                .kept
                .list
                .sections
                .group(id)
                .map_or("", |s| s.name.as_str()),
            Part::Needs => tr::NEED_YOU.get(),
            Part::Done => tr::DONE.get(),
            Part::Works => tr::WORKING.get(),
            Part::Recent => tr::RECENT.get(),
            Part::Threads
                if manual
                    && !self
                        .model
                        .read(cx)
                        .desk
                        .kept
                        .list
                        .sections
                        .groups
                        .is_empty() =>
            {
                tr::UNGROUPED.get()
            }
            Part::Threads => tr::THREADS.get(),
            Part::Today => tr::TODAY.get(),
            Part::Yesterday => tr::YESTERDAY.get(),
            Part::Week => tr::THIS_WEEK.get(),
            Part::Older => tr::EARLIER.get(),
        };
        let add = (part == Part::Projects).then(|| {
            button(
                "add-project".into(),
                "folder-plus",
                tr::ADD_PROJECT.get(),
                look,
            )
            .debug_selector(|| "add-project".into())
            .size(px(22.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|side, _, window, cx| {
                cx.stop_propagation();
                side.model
                    .update(cx, |model, cx| model.add_folder(window, cx));
            }))
        });
        let line = div()
            .id(gpui::ElementId::Name(format!("head-{part:?}").into()))
            .debug_selector(|| format!("head-{part:?}"))
            .flex()
            .items_center()
            .gap(px(6.))
            .mt(px(6.))
            .h(px(ink.size.z(30.)))
            .pl(px(8.))
            .pr(px(2.))
            .text_size(px(ink.size.z(SMALL)))
            .text_color(look.dim)
            .child(div().min_w_0().truncate().child(words.to_owned()))
            .child(div().opacity(0.7).child(count.to_string()));
        if manual && matches!(part, Part::Section(_) | Part::Threads) {
            return self.section(line, part, open, look, cx);
        }
        let line = match open {
            None => line,
            Some(open) => line
                .cursor_pointer()
                .hover(|s| s.text_color(look.text))
                .child(chevron(open, look))
                .on_click(cx.listener(move |side, _, _, cx| {
                    side.change(cx, move |desk| {
                        desk.kept.list.fold("projects", !open);
                    })
                })),
        };
        line.child(div().flex_1()).children(add).into_any_element()
    }

    fn change(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut crate::desk::Desk)) {
        self.model
            .update(cx, |model, cx| model.change_list(change, cx));
    }

    fn hover(&self, row: Stateful<gpui::Div>, id: &str, cx: &Context<Self>) -> Stateful<gpui::Div> {
        let id = SharedString::from(id.to_owned());
        row.on_hover(cx.listener(move |side, over: &bool, _, cx| {
            match over {
                true => side.hovered = Some(id.clone()),
                false if side.hovered.as_ref() == Some(&id) => side.hovered = None,
                false => return,
            }
            cx.notify();
        }))
    }

    fn is_hovered(&self, id: &str) -> bool {
        self.hovered.as_deref() == Some(id)
    }

    /// A button in a row: the row does not hear of its press.
    fn small(
        &self,
        id: String,
        glyph: &str,
        tip: &str,
        look: Look,
        cx: &Context<Self>,
        press: impl Fn(&mut Model, &mut Context<Model>) + 'static,
    ) -> Stateful<gpui::Div> {
        let named = id.clone();
        button(gpui::ElementId::Name(id.into()), glyph, tip, look)
            .debug_selector(|| named)
            .size(px(20.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |side, _, _, cx| {
                cx.stop_propagation();
                side.model.update(cx, |model, cx| press(model, cx));
            }))
    }

    /// `open`: its threads are under it. None: a press picks whose are listed.
    fn project(
        &self,
        at: usize,
        open: Option<bool>,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (look, size) = (ink.look, ink.size);
        let Some(p) = ink.projects.get(at) else {
            return div().into_any_element();
        };
        let kept = &self.model.read(cx).desk.kept.list;
        let id = format!("project-{}", p.path);
        let hot = self.is_hovered(&id);
        let on = open.is_none() && kept.only.as_deref() == Some(p.path.as_str());
        let lit = p.open || on || open == Some(true);
        let path = p.path.clone();
        let project_actions =
            !path.starts_with("hc://") && !self.model.read(cx).desk.scratch(&path);
        let pin = (project_actions && (hot || p.pinned)).then(|| {
            let turn = if p.pinned { Turn::Unpin } else { Turn::Pin };
            let glyph = if p.pinned && hot { "pin-off" } else { "pin" };
            self.small(
                format!("pin-{}", p.path),
                glyph,
                pin_words(p.pinned),
                look,
                cx,
                move |model, cx| model.turn_project(path.clone(), turn, cx),
            )
        });
        let path = p.path.clone();
        let tip = format!("{} {}", tr::NEW_THREAD_IN.get(), p.name);
        let new = (hot && project_actions).then(|| {
            self.small(
                format!("new-in-{}", p.path),
                "plus",
                &tip,
                look,
                cx,
                move |model, cx| {
                    model.choose_project(path.clone(), cx);
                    model.go(Page::New, cx);
                },
            )
        });
        let small = size.z(SMALL);
        let count = (ink.shape.count && !hot && p.threads > 0).then(|| {
            div()
                .flex_none()
                .text_size(px(small))
                .text_color(look.dim)
                .child(p.threads.to_string())
        });
        // Unfolded, the threads say it themselves.
        let marks = if open == Some(true) {
            vec![]
        } else {
            tally(&p.marks)
        };
        let mut description = p.path.clone();
        for &(mark, n) in &marks {
            use std::fmt::Write;
            let _ = write!(description, ", {} {n}", mark_words(mark));
        }
        let marks = marks.into_iter().map(|(mark, n)| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .text_size(px(small))
                .text_color(look.muted)
                .child(sign(mark, 14., look))
                .children((n > 1).then(|| n.to_string()))
        });
        let (path, hint) = (p.path.clone(), p.hint.clone());
        let tip = SharedString::from(p.path.clone());
        let named = id.clone();
        let row =
            div()
                .id(gpui::ElementId::Name(id.clone().into()))
                .debug_selector(|| named)
                .role(gpui::Role::Button)
                .aria_label(p.name.clone())
                .aria_description(description)
                .when_some(open, |d, expanded| d.aria_expanded(expanded))
                .aria_selected(on)
                .flex()
                .items_center()
                .h(px(size.y(32.)))
                .when(open.is_some(), |d| d.mt(px(2.)))
                .px(px(8.))
                .gap(px(size.z(9.)))
                .rounded(px(8.))
                .cursor_pointer()
                .when(on, |d| d.bg(look.selected))
                .when(!on, |d| d.hover(|s| s.bg(look.hover)))
                .children(if look.stillglass && ink.shape.mark == Sign::Folder {
                    Some(icon("folder", size.z(14.), look.muted).into_any_element())
                } else {
                    ink.badge(&p.path, ink.shape.mark)
                })
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .when(open.is_some(), |d| d.font_weight(FontWeight::MEDIUM))
                                .text_color(if lit { look.text } else { look.muted })
                                .child(p.name.clone()),
                        )
                        .children(hint.map(|hint| {
                            div().min_w_0().truncate().text_color(look.dim).child(hint)
                        }))
                        .children(open.map(|open| chevron(open, look))),
                )
                .children(pin)
                .children(new)
                .children(count)
                .children(marks)
                .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
                .on_click(cx.listener(move |side, _, _, cx| {
                    let path = path.clone();
                    side.change(cx, move |desk| {
                        let one = desk.kept.list.shape.one;
                        let list = &mut desk.kept.list;
                        match open {
                            None => list.only = (!on).then(|| path.clone()),
                            Some(open) => list.unfold(&path, !open, one),
                        }
                        if project_actions {
                            desk.kept.folder = path;
                        }
                    })
                }));
        let row = self.hover(row, &id, cx);
        if !project_actions {
            return row.into_any_element();
        }
        let path = p.path.clone();
        let pinned = p.pinned;
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |side, event: &MouseDownEvent, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                let model = side.model.read(cx);
                let told = &model.desk.projects;
                let has = |list: &[String]| list.contains(&path);
                let turn =
                    |words, turn| menu::Line::pick(words, false, Do::Project(path.clone(), turn));
                let new = tr::NEW_THREAD.get();
                let copy = tr::COPY_PATH.get();
                let mut lines =
                    vec![menu::Line::pick(new, false, Do::NewIn(path.clone())).with("square-pen")];
                if model.terminal && feed::places::absolute(&path) {
                    let start = |agent| Do::ProjectTerminal {
                        folder: path.clone(),
                        agent,
                    };
                    lines.push(
                        menu::Line::pick(tr::TERMINAL.get(), false, start(None)).with("terminal"),
                    );
                    let mut agents = model.desk.agents.iter().filter(|a| a.installed).peekable();
                    if agents.peek().is_some() {
                        lines.push(menu::Line::Rule);
                    }
                    lines.extend(agents.map(|a| {
                        let label = format!("{} {}", a.name, tr::IN_NEW_TERMINAL.get());
                        menu::Line::pick(label, false, start(Some(a.agent.clone())))
                            .with("terminal")
                    }));
                }
                lines.extend([
                    menu::Line::Rule,
                    match pinned {
                        true => turn(pin_words(true), Turn::Unpin).with("pin-off"),
                        false => turn(pin_words(false), Turn::Pin).with("pin"),
                    },
                    menu::Line::pick(copy, false, Do::Clipboard(path.clone())).with("copy"),
                ]);
                if !has(&told.added) {
                    let words = tr::ADD_TO_MY_LIST.get();
                    lines.push(turn(words, Turn::Add).with("folder-plus"));
                }
                if !has(&told.hidden) {
                    let words = tr::REMOVE_FROM_LIST.get();
                    lines.push(turn(words, Turn::Hide).with("x"));
                }
                if model.terminal
                    && model.home_folder().is_some()
                    && feed::places::absolute(&path)
                    && std::env::var_os("HERDR_NATIVE_PREVIEW").is_none()
                {
                    lines.push(menu::Line::Rule);
                    lines.push(
                        menu::Line::pick(
                            tr::PROJECT_ACTIONS.get(),
                            false,
                            Do::ProjectActions(path.clone()),
                        )
                        .with("terminal"),
                    );
                }
                side.menu(lines, event, window, cx);
            }),
        )
        .into_any_element()
    }

    fn menu(
        &self,
        lines: Vec<menu::Line>,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = Some(event.position);
        let lines = move |_: &Model, _: &str| lines.clone().into();
        menu::open(&self.model, "row", lines, at, window, cx);
    }

    /// A checkout of a project; the threads open in it follow.
    fn checkout(&self, line: &Line, ink: &Ink, cx: &mut Context<Self>) -> AnyElement {
        let Line::Checkout {
            folder,
            branch,
            main,
            here,
            used,
            mark,
            project,
        } = line
        else {
            return div().into_any_element();
        };
        if self.model.read(cx).desk.scratch(folder) {
            return div()
                .text_color(ink.look.dim)
                .child(tr::NO_PROJECT.get())
                .into_any_element();
        }
        let (look, size) = (ink.look, ink.size);
        let words = branch.clone().unwrap_or_else(|| name(folder).to_owned());
        let kind = match main {
            true => tr::MAIN.get(),
            false if look.stillglass => "worktree",
            false => "work tree",
        };
        let state = match mark {
            Some(mark) => sign(*mark, 14., look),
            None => div()
                .size(px(7.))
                .rounded_full()
                .bg(if *used { look.good } else { look.border })
                .into_any_element(),
        };
        let press = tr::PRESS_TO_START_NEW_THREAD_HERE.get();
        let tip = SharedString::from(format!("{folder}\n{press}"));
        let id = format!("checkout-{project}-{folder}");
        let named = id.clone();
        let to = folder.clone();
        let add = self.is_hovered(&id).then(|| {
            let path = folder.clone();
            self.small(
                format!("new-{id}"),
                "plus",
                press,
                look,
                cx,
                move |model, cx| {
                    model.choose_project(path.clone(), cx);
                    model.go(Page::New, cx);
                },
            )
        });
        let row = div()
            .id(gpui::ElementId::Name(id.clone().into()))
            .debug_selector(|| named)
            .role(gpui::Role::Button)
            .aria_label(format!("{words}, {kind}"))
            .aria_description(press)
            .aria_selected(*here)
            .flex()
            .items_center()
            .h(px(size.y(30.)))
            .px(px(8.))
            .gap(px(size.z(9.)))
            .cursor_pointer()
            .when(checkout_box(look, *here), |d| {
                d.rounded_t(px(9.)).bg(look.hover)
            })
            .when(!checkout_box(look, *here), |d| {
                d.rounded(px(if look.stillglass { 8. } else { 9. }))
                    .hover(|s| s.bg(look.hover))
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .w(px(size.z(14.)))
                    .justify_center()
                    .child(state),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(if *used { look.text } else { look.muted })
                    .child(words),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(5.))
                    .when(look.stillglass, |d| {
                        d.h(px(size.z(17.))).flex().items_center()
                    })
                    .when(!look.stillglass, |d| {
                        d.rounded(px(5.)).border_1().border_color(look.border)
                    })
                    .text_size(px(size.z(if look.stillglass { 11.5 } else { 10.5 })))
                    .text_color(look.dim)
                    .child(kind),
            )
            .children(add)
            .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
            .on_click(cx.listener(move |side, _, _, cx| {
                side.model.update(cx, |model, cx| {
                    model.choose_project(to.clone(), cx);
                    model.go(Page::New, cx);
                });
            }));
        self.hover(row, &id, cx).into_any_element()
    }

    fn more(
        &self,
        of: &More,
        count: usize,
        nested: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = ink.look;
        let id = format!("more-{of:?}");
        let (of, shape) = (of.clone(), ink.shape);
        div()
            .id(gpui::ElementId::Name(id.into()))
            .debug_selector(|| "more".into())
            .flex()
            .items_center()
            .h(px(28.))
            .pl(px(8. + if nested { ink.dent() } else { 0. }))
            .rounded(px(7.))
            .text_size(px(SMALL))
            .text_color(look.dim)
            .cursor_pointer()
            .hover(|s| s.bg(look.hover).text_color(look.text))
            .child(tr::MORE_COUNT.with(&count.to_string()))
            .on_click(cx.listener(move |side, _, _, cx| {
                let of = of.clone();
                side.change(cx, move |desk| desk.passing.more(of, &shape));
            }))
            .into_any_element()
    }

    /// What is left of the plans; a press opens the rest of it.
    fn foot(&self, look: Look, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let is_open = model.over.as_ref().is_some_and(|o| o.of == "limits");
        let compact = look.stillglass && width(model) <= WIDTH;
        let line = limits::line(model, look, compact);
        let caption = if line.is_empty() {
            tr::LIMITS.get()
        } else {
            tr::LEFT.get()
        };
        let toggle = self.model.clone();
        let preferences = self.model.clone();
        let button = div()
            .id("limits-line")
            .debug_selector(|| "limits-line".into())
            .role(gpui::Role::Button)
            .aria_label(tr::LIMITS.get())
            .flex()
            .items_center()
            .gap(px(if compact { 6. } else { 11. }))
            .h(px(if compact { 26. } else { 28. }))
            .px(px(if compact { 2. } else { 10. }))
            .rounded(px(if compact { 7. } else { 8. }))
            .cursor_pointer()
            .when(is_open, |d| d.bg(look.selected))
            .hover(|s| s.bg(look.hover))
            .when(!compact || line.is_empty(), |d| {
                d.child(
                    div()
                        .debug_selector(|| format!("limits-caption: {caption}"))
                        .child(caption),
                )
            })
            .children(line)
            .children(model.asks_plans.then(|| spinner(12., look.dim)))
            .aria_expanded(is_open)
            .on_press(move |window, cx| {
                if is_open {
                    if toggle
                        .read(cx)
                        .over
                        .as_ref()
                        .is_some_and(|o| o.of == "limits")
                    {
                        over::close(&toggle, window, cx);
                    }
                } else {
                    let of = toggle.clone();
                    over::open(&toggle, "limits", Place::Corner, window, cx, |_, cx| {
                        Limits::new(of, cx)
                    });
                }
            });
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(if look.stillglass { GLASS_FOOT } else { FOOT }))
            .px(px(if compact { 4. } else { 8. }))
            .border_t_1()
            .border_color(look.border)
            .text_size(px(SMALL))
            .text_color(look.dim)
            .child(div().flex_1().min_w_0().overflow_hidden().child(button))
            .child(
                feed::button("updates".into(), "arrow-up", tr::UPDATES.get(), look)
                    .debug_selector(|| "updates".into())
                    .size(px(28.))
                    .flex_none()
                    .relative()
                    .when(model.updates.visible(), |button| {
                        button.child(
                            div()
                                .absolute()
                                .top(px(2.))
                                .right(px(2.))
                                .size(px(6.))
                                .rounded_full()
                                .bg(look.works)
                                .debug_selector(|| "update-dot".into()),
                        )
                    })
                    .on_click(cx.listener(|side, _, window, cx| {
                        crate::updates::open(&side.model, window, cx)
                    })),
            )
            .child(
                feed::button(
                    "preferences".into(),
                    "settings",
                    &crate::keys::tip(tr::SETTINGS.get(), "settings"),
                    look,
                )
                .debug_selector(|| "preferences".into())
                .size(px(28.))
                .flex_none()
                // Remember the actual editor before opening the dialog.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                // Invoke the command without moving the pointer or relying
                // on a hit test at the centre of a clipped or hidden button.
                .on_a11y_action(gpui::AccessibleAction::Click, move |_, window, cx| {
                    if preferences.read(cx).is_bare() {
                        crate::tune::open_settings(&preferences, window, cx)
                    }
                })
                .on_click(cx.listener(|side, _, window, cx| {
                    crate::tune::open_settings(&side.model, window, cx)
                })),
            )
    }

    fn thread(
        &self,
        line: &Line,
        ink: &Ink,
        saved: Option<&motion::Saved>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Line::Thread {
            at,
            kind,
            child,
            children,
            nested,
            boxed,
        } = *line
        else {
            return div().into_any_element();
        };
        let (look, size, shape) = (ink.look, ink.size, ink.shape);
        let model = self.model.read(cx);
        let (row, console) = match saved {
            Some(s) => (&s.row, s.console),
            None => match model.desk.console_at(at) {
                Some(r) => (r, true),
                None => match model.desk.rows().get(at) {
                    Some(r) => (r, false),
                    None => return div().into_any_element(),
                },
            },
        };
        let here = saved.map_or_else(
            || {
                if console {
                    model.desk.page.terminal() == Some(&row.chat)
                } else {
                    model.desk.page.chat() == Some(row.chat.as_str())
                }
            },
            |s| s.selected,
        );
        let chat = row.chat.clone();
        let id = if console {
            format!("shell-{chat}")
        } else {
            format!("row-{chat}")
        };
        let shown = if console {
            model.desk.console_title(row)
        } else {
            called(&row.title)
        };
        let associated = console.then(|| model.original_chat(&chat)).flatten();
        let hot = saved.is_none() && self.is_hovered(&id);
        let (pinned, idle) = (row.pinned > 0, closable(row));
        let inbox = model.desk.inbox;
        let state = if inbox {
            crate::list::inbox_mark(row)
        } else {
            mark(row)
        };
        let small = size.z(SMALL);
        let quiet = |words: String| {
            div()
                .flex_none()
                .text_size(px(small))
                .text_color(look.dim)
                .child(words)
        };
        // Another program goes on with it.
        let elsewhere = row.live.as_ref().map(|l| program(&l.app));
        let lead = match shape.sign {
            Sign::None => None,
            _ if console && row.agent.is_empty() => {
                Some(icon("terminal", size.z(14.), look.dim).into_any_element())
            }
            Sign::Folder | Sign::Letters if !nested => ink.badge(of(row), shape.sign),
            _ => Some(feed::icons::glyph(
                feed::icons::agent_mark(&row.agent),
                size.z(14.),
                look.dim,
                look,
            )),
        };
        let lead = if let Some((open, count, urgent)) = children {
            let key = format!("children:{chat}");
            let toggle = self.small(
                format!("children-{chat}"),
                if open {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                tr::CHILD_THREADS.get(),
                look,
                cx,
                move |m, cx| m.change_list(|d| d.kept.list.fold(&key, !open), cx),
            );
            Some(
                div()
                    .id("child-threads")
                    .flex()
                    .flex_none()
                    .items_center()
                    .child(toggle)
                    .when(!open, |d| {
                        d.child(quiet(count.to_string()))
                            .children(urgent.map(|m| sign(m, size.z(13.), look)))
                    })
                    .into_any_element(),
            )
        } else {
            lead
        };
        let calm = state.is_none() && !here && (nested || shape.calm_line);
        let urgent = matches!(state, Some(Mark::Asks | Mark::Failed | Mark::Done));
        let title = div()
            .when(child, |d| {
                d.debug_selector(|| {
                    format!(
                        "child-{}-project-{}",
                        row.chat,
                        if nested { "" } else { name(of(row)) }
                    )
                })
            })
            .min_w_0()
            .truncate()
            .text_color(thread_title_color(look, here, calm))
            .when(urgent || (look.stillglass && here), |d| {
                d.font_weight(FontWeight::MEDIUM)
            })
            .child(shown.clone());
        // Under the pointer the buttons take the place of the time; the mark stays.
        let time = || match elsewhere.filter(|_| nested) {
            Some(program) => quiet(program.to_owned()),
            None => quiet(ago(row.updated, now())),
        };
        let mut end: Vec<AnyElement> = vec![];
        if hot {
            if let Some(of) = associated
                .map(|r| r.chat.clone())
                .or_else(|| (!console || model.console_past(&chat).is_some()).then(|| chat.clone()))
                .filter(|_| crate::can_pin(row))
            {
                end.push(
                    self.small(
                        format!("pin-{chat}"),
                        if pinned { "pin-off" } else { "pin" },
                        pin_words(pinned),
                        look,
                        cx,
                        move |model, cx| model.pin(of.clone(), !pinned, cx),
                    )
                    .into_any_element(),
                );
            }
            if idle || console {
                let of = chat.clone();
                // A redraw between mouse down and up must not hand the
                // pressed state to a different opening with the same id.
                let expected = model.target_opening(&chat);
                let cross = self
                    .small(
                        if console {
                            "close-console".into()
                        } else {
                            format!("close-{chat}-{expected:?}")
                        },
                        "x",
                        tr::CLOSE.get(),
                        look,
                        cx,
                        move |model, cx| {
                            if console {
                                cx.emit(Happened::EndConsole(of.clone()))
                            } else if model.target_opening(&of) == expected {
                                model.close(&of, cx)
                            }
                        },
                    )
                    .when(!console, |button| {
                        button.debug_selector(|| format!("close-{chat}"))
                    });
                end.push(cross.into_any_element());
            }
        } else if kind == Kind::Card || kind == Kind::Line && state.is_none() {
            // In two lines the name has the first one to itself.
            end.push(time().into_any_element());
        }
        let digit = ink.digits.iter().position(|n| *n == at);
        end.extend(match (digit, state) {
            (Some(n), _) => Some(cap(n + 1, small, look)),
            (None, Some(state)) if console => Some(
                div()
                    .debug_selector(|| format!("console-mark-{state:?}"))
                    .child(sign(state, size.z(14.), look))
                    .into_any_element(),
            ),
            (None, Some(state)) => Some(sign(state, size.z(14.), look)),
            (None, None) => None,
        });
        let end = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(size.z(20.)))
            .gap(px(if hot { 1. } else { 6. }))
            .children(end);
        let place = if inbox {
            thread_place(row, console)
        } else if console && kind == Kind::Line {
            crate::words::console_place(row)
        } else if child && nested {
            String::new()
        } else {
            name(of(row)).to_owned()
        };
        let indent = if child { size.z(18.) } else { 0. };
        let dent = if nested && !child { ink.dent() } else { 0. } + indent;
        let named = if console {
            "console-row".to_owned()
        } else {
            id.clone()
        };
        let spoken = if inbox {
            format!(
                "{shown}, {place}, {}",
                state.map(mark_words).unwrap_or_default()
            )
            .into()
        } else if console {
            format!(
                "{shown}, {}, {}",
                crate::words::console_place(row),
                state.map(mark_words).unwrap_or_default()
            )
            .trim_end_matches([',', ' '])
            .to_string()
            .into()
        } else {
            spoken(row)
        };
        let tall = !console && kind != Kind::Line;
        let detail = tall.then(|| saying(row, state, shape)).flatten();
        let branch = row.branch.as_deref().filter(|_| tall && shape.branch);
        let description = match (detail.as_deref().or(branch), elsewhere) {
            (Some(line), Some(program)) => Some(format!("{line} · {program}")),
            (line, program) => line.or(program).map(str::to_owned),
        };
        let card = div()
            .id(gpui::ElementId::Name(id.clone().into()))
            .when(saved.is_none(), |d| {
                d.debug_selector(|| named)
                    .role(gpui::Role::ListItem)
                    .aria_label(spoken)
                    .when_some(description, |d, words| d.aria_description(words))
                    .aria_selected(here)
            })
            .when(console && !inbox, |d| {
                d.tooltip(feed::says(row.line.clone()))
            })
            .when(inbox, |d| d.tooltip(feed::says(place.clone())))
            .flex()
            .size_full()
            .rounded(px(if kind == Kind::Card { 10. } else { 8. }))
            .cursor_pointer()
            .when(here, |d| d.bg(look.selected))
            .when(!here, |d| d.hover(|s| s.bg(look.hover)));
        let card = match kind {
            Kind::Line => card
                .items_center()
                .pl(px(8. + dent))
                .pr(px(8.))
                .gap(px(size.z(9.)))
                .children(lead)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.))
                        .child(title)
                        .when(!nested || console, |d| {
                            d.child(quiet(place).flex_1().min_w(px(size.z(36.))).truncate())
                        }),
                )
                .child(end),
            Kind::Two => card
                .items_start()
                .pl(px(8. + dent))
                .pr(px(8.))
                .pt(px(size.z(5.) + size.pad()))
                .gap(px(size.z(9.)))
                .children(lead.map(|lead| {
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(px(size.z(20.)))
                        .child(lead)
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .h(px(size.z(20.)))
                                .child(title.flex_1())
                                .child(end),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .h(px(size.z(17.)))
                                .child(under(row, kind, nested, ink, console, detail, state))
                                .child(time()),
                        ),
                ),
            // A card says the project first, then the thread, then its branch.
            Kind::Card => card
                .flex_col()
                .pl(px(10. + indent))
                .pr(px(10.))
                .pt(px(size.z(7.) + size.pad()))
                .gap(px(size.z(2.)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(size.z(7.)))
                        .h(px(size.z(20.)))
                        .children(lead)
                        .child(
                            quiet(place)
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(look.muted),
                        )
                        .child(end),
                )
                .child(
                    title
                        .w_full()
                        .text_size(px(size.z(13.5)))
                        .line_height(px(size.z(19.)))
                        .font_weight(FontWeight::MEDIUM),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(size.z(17.)))
                        .child(under(row, kind, nested, ink, console, detail, state))
                        .when(matches!(shape.sign, Sign::Folder | Sign::Letters), |d| {
                            d.child(feed::icons::glyph(
                                feed::icons::agent_mark(&row.agent),
                                size.z(12.),
                                look.dim,
                                look,
                            ))
                        }),
                ),
        };
        let open = if console {
            Page::Terminal(chat.clone())
        } else {
            Page::Chat(chat.clone())
        };
        let menu_of = chat.clone();
        let target = self.model.clone();
        let choose = move |_: &mut Window, cx: &mut gpui::App| {
            target.update(cx, |model, cx| {
                if inbox {
                    let row = match &open {
                        Page::Chat(id) => model.desk.row(id),
                        Page::Terminal(id) => model.desk.consoles.iter().find(|r| &r.chat == id),
                        Page::New => None,
                    };
                    if !model.desk.inbox || row.and_then(crate::list::inbox_mark).is_none() {
                        return;
                    }
                }
                model.go(open.clone(), cx);
            });
        };
        let card = self.hover(card, &id, cx);
        let card = if shape.group == crate::shape::Group::Manual
            && !inbox
            && !child
            && !console
            && !nested
            && saved.is_none()
            && crate::list::sections::Sections::top(row)
        {
            self.sortable(card, row, look, cx)
                .on_click(move |_, w, cx| choose(w, cx))
        } else {
            card.on_press(choose)
        };
        let card = card.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |side, event: &MouseDownEvent, window, cx| {
                // Or the press would take the keyboard from the menu.
                window.prevent_default();
                cx.stop_propagation();
                let lines = if console {
                    console_actions(side.model.read(cx), &menu_of)
                } else {
                    thread_actions(side.model.read(cx), &menu_of)
                };
                side.menu(lines, event, window, cx);
            }),
        );
        match boxed {
            // Outside Stillglass the checkout and its active thread share one surface.
            Some(last) if checkout_box(look, true) => div()
                .size_full()
                .bg(look.hover)
                .when(last, |d| d.rounded_b(px(9.)))
                .child(card)
                .into_any_element(),
            _ => card.into_any_element(),
        }
    }

    /// One part of the list, `n`: which of the two that scroll apart.
    fn part(
        &mut self,
        n: usize,
        frame: Rc<motion::Frame>,
        window: &Window,
        cx: &Context<Self>,
    ) -> (f32, AnyElement) {
        let model = self.model.read(cx);
        let animate = !cx.reduce_motion() && model.desk.engine == Engine::Here;
        let layout = self.motion[n].layout(frame, animate, cx.background_executor().now());
        let moving = layout.moving;
        if moving {
            window.request_animation_frame();
        }
        if self.reveal[n] {
            let at = layout.slots.iter().position(|slot| {
                !slot.old && matches!(layout.now.lines[slot.index], Line::Thread{at,..} if model.desk.page_at(at).as_ref()==Some(&model.desk.page))
            });
            if let Some(at) = at {
                self.scrolls[n].scroll_to_item(at, ScrollStrategy::Nearest);
            }
            self.reveal[n] = moving;
        }
        let tall = layout.slots.iter().map(|s| s.height).sum::<f32>() + 8.;
        let wide = width(model);
        let sizes = layout
            .slots
            .iter()
            .map(|s| size(px(wide), px(s.height)))
            .collect();
        let id = ["threads", "lower"][n];
        let list = v_virtual_list(
            cx.entity(),
            id,
            Rc::new(sizes),
            move |side, range, _, cx| {
                let shown = layout.slots.get(range).unwrap_or_default().iter();
                side.visible[n] = shown.len();
                layout.now.visible.borrow_mut().clear();
                shown
                    .map(|slot| {
                        let frame = if slot.old {
                            layout.before.as_ref().unwrap()
                        } else {
                            &layout.now
                        };
                        let index = slot.index;
                        let line = &frame.lines[index];
                        let row = if slot.old {
                            let rows = frame.visible.borrow();
                            let saved = rows.get(&index);
                            if saved.is_none() && matches!(line, Line::Thread { .. }) {
                                return div().h(px(slot.height)).into_any_element();
                            }
                            side.line(index, line, &frame.ink, saved, cx)
                        } else {
                            if animate {
                                frame.remember(index, &side.model.read(cx).desk);
                            }
                            side.line(index, line, &frame.ink, None, cx)
                        };
                        if !slot.old
                            && slot.opacity == 1.
                            && slot.height == frame.ink.size.line(line)
                        {
                            return row;
                        }
                        div()
                            .relative()
                            .w_full()
                            .h(px(slot.height))
                            .overflow_hidden()
                            .opacity(slot.opacity)
                            .child(row)
                            .when(slot.old, |d| {
                                d.debug_selector(|| "folding-out".into())
                                    .child(div().absolute().inset_0().block_mouse_except_scroll())
                            })
                            .into_any_element()
                    })
                    .collect::<Vec<_>>()
            },
        );
        let list = list.track_scroll(&self.scrolls[n]).size_full();
        (tall, list.into_any_element())
    }

    /// Two lists with a line between them to drag. The upper one is no taller
    /// than what is in it.
    fn halves(
        &self,
        upper: (f32, AnyElement),
        lower: AnyElement,
        look: Look,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let desk = &self.model.read(cx).desk;
        let (inset, search, foot) = if look.stillglass {
            let inset = if desk.drawer_open() { 0. } else { GLASS_TOP };
            (inset, GLASS_SEARCH, GLASS_FOOT)
        } else {
            (0., SEARCH, FOOT)
        };
        let top = inset + BAR + search;
        let room = (f32::from(window.viewport_size().height) - top - foot - inset).max(1.);
        let share = desk.kept.list.share.clamp(0.15, 0.85);
        let tall = upper.0.min(room * share);
        div()
            .id("halves")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .on_drag_move(
                cx.listener(move |side, event: &DragMoveEvent<Pull>, _, cx| {
                    let at = f32::from(event.event.position.y) - top - side.pull_offset;
                    let share = (at / room).clamp(0.15, 0.85);
                    side.change(cx, |desk| desk.kept.list.share = share);
                }),
            )
            .child(div().h(px(tall)).flex_none().child(upper.1))
            .child(
                div()
                    .id("pull")
                    .debug_selector(|| "pull".into())
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(PULL))
                    .px(px(8.))
                    .cursor_row_resize()
                    // The drag callback already includes the first movement.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |side, event: &MouseDownEvent, _, _| {
                            side.pull_offset = f32::from(event.position.y) - top - tall;
                        }),
                    )
                    .on_drag(Pull, |_, _, _, cx| cx.new(|_| Empty))
                    .child(div().h(px(1.)).w_full().bg(look.border)),
            )
            .child(div().flex_1().min_h_0().child(lower))
            .into_any_element()
    }

    fn search(&self, look: Look, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.model.read(cx).over.as_ref().map(|o| o.of);
        let is_open = open == Some("look");
        let in_inbox = self.model.read(cx).desk.inbox;
        let field = div()
            .id("search")
            .group("sidebar-search")
            .debug_selector(|| "search".into())
            .role(gpui::Role::Button)
            .aria_label(tr::FIND_THREAD_OR_PROJECT.get())
            .aria_keyshortcuts(crate::keys::hint("find"))
            .aria_expanded(open == Some("find"))
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(9.))
            .h(px(30.))
            .px(px(9.))
            .rounded(px(if look.stillglass { 15. } else { 8. }))
            .bg(if look.stillglass {
                gpui::rgb(0x17171a).into()
            } else {
                look.hover
            })
            .text_color(look.dim)
            .cursor_pointer()
            .hover(|s| {
                if look.stillglass {
                    s.bg(look.hover).text_color(look.text)
                } else {
                    s.text_color(look.text)
                }
            })
            .child(icon("search", 13., look.dim))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(tr::SEARCH.get().to_owned()),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .invisible()
                    .group_hover("sidebar-search", |s| s.visible())
                    .child(
                        div()
                            .debug_selector(|| "search-shortcut".into())
                            .child(crate::keys::hint("find")),
                    ),
            )
            .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::shell::Find), cx));
        let inbox = button(
            "inbox".into(),
            "message-square",
            &crate::keys::tip(tr::INBOX.get(), "inbox"),
            look,
        )
        .debug_selector(|| "inbox".into())
        .size(px(28.))
        .when(in_inbox, |d| d.bg(look.selected))
        .aria_expanded(in_inbox)
        .on_click(cx.listener(|side, _, _, cx| side.model.update(cx, toggle_inbox)));
        let toggle = self.model.clone();
        let tune = button(
            "look-of-list".into(),
            "sliders-horizontal",
            tr::LOOK_OF_LIST.get(),
            look,
        )
        .debug_selector(|| "look-of-list".into())
        .size(px(if look.stillglass { 30. } else { 28. }))
        .when(look.stillglass, |d| d.rounded(px(15.)))
        .when(is_open, |d| d.bg(look.selected))
        .aria_expanded(is_open)
        .on_press(move |window, cx| {
            if is_open {
                if toggle
                    .read(cx)
                    .over
                    .as_ref()
                    .is_some_and(|o| o.of == "look")
                {
                    over::close(&toggle, window, cx);
                }
            } else {
                let of = toggle.clone();
                over::open(&toggle, "look", Place::List, window, cx, |_, cx| {
                    Tune::new(of, cx)
                });
            }
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(SEARCH))
            .px(px(8.))
            .pb(px(6.))
            .when(look.stillglass, |d| {
                d.h(px(GLASS_SEARCH)).px(px(11.)).pb(px(0.))
            })
            .child(field)
            .child(inbox)
            .child(tune)
    }
}

impl Ink {
    /// A project's folder, or its two letters, in its colour.
    fn badge(&self, path: &str, sign: Sign) -> Option<AnyElement> {
        let badge = self.badges.get(path).cloned().unwrap_or_default();
        let color = self.look.hues()[badge.hue];
        let size = self.size.z(14.);
        match sign {
            Sign::None => None,
            Sign::Letters => Some(
                div()
                    .debug_selector(|| format!("badge-{}", badge.text))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(size + 4.))
                    .rounded(px(5.))
                    .bg(color.opacity(0.14))
                    .text_color(color)
                    .text_size(px((size * 0.66).round()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(badge.text)
                    .into_any_element(),
            ),
            _ => Some(icon("folder", size, color).into_any_element()),
        }
    }

    /// How far what is under a project stands from the edge.
    fn dent(&self) -> f32 {
        match self.shape.mark {
            Sign::None => 0.,
            _ => self.size.z(23.),
        }
    }
}

/// The same line is shown on screen and read aloud. A question, an answer
/// or the name of a job tells more than the branch.
fn checkout_box(look: Look, current: bool) -> bool {
    current && !look.stillglass
}

fn thread_title_color(look: Look, selected: bool, quiet: bool) -> gpui::Hsla {
    if look.stillglass && selected {
        gpui::rgb(0xf5f5f7).into()
    } else if quiet {
        look.muted
    } else if look.stillglass {
        gpui::rgb(0xc6c6ce).into()
    } else {
        look.text
    }
}

fn saying(row: &Row, state: Option<Mark>, shape: Shape) -> Option<String> {
    let said = match state {
        _ if !shape.words => None,
        _ if row.copy => Some(tr::COPY_NO_MESSAGES_YET.get().to_owned()),
        Some(Mark::Waits) => row
            .background
            .map(|(agents, commands)| crate::tray::behind(agents, commands))
            .or_else(|| row.going.clone()),
        Some(Mark::Asks | Mark::Failed | Mark::Done) => Some(row.line.clone()),
        _ => None,
    };
    said.map(|s| talk::one_line(&s)).filter(|s| !s.is_empty())
}

pub(super) fn thread_place(row: &Row, console: bool) -> String {
    let path = if console { &row.line } else { &row.folder };
    if let Some(machine) = of(row).strip_prefix("hc://") {
        return format!("{machine} · {path}");
    }
    crate::words::tilde(if path.is_empty() { of(row) } else { path })
}

fn under(
    row: &Row,
    kind: Kind,
    nested: bool,
    ink: &Ink,
    console: bool,
    detail: Option<String>,
    state: Option<Mark>,
) -> gpui::Div {
    if console {
        return div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(px(ink.size.z(SMALL)))
            .text_color(ink.look.muted)
            .child(crate::words::console_place(row));
    }
    let (look, shape) = (ink.look, ink.shape);
    let ink_of = match (state, kind) {
        (Some(Mark::Asks), _) => look.asks,
        (Some(Mark::Failed), _) => look.bad,
        (_, Kind::Card) => look.muted,
        _ => look.dim,
    };
    let two = kind == Kind::Two && !nested;
    let part = || div().min_w_0().truncate();
    let mut parts = vec![];
    if two {
        let project = name(of(row)).to_owned();
        parts.push(
            part()
                .flex_none()
                .max_w(px(ink.size.z(130.)))
                .child(project),
        );
    }
    match (detail, &row.branch) {
        (Some(words), _) => parts.push(part().flex_1().text_color(ink_of).child(words)),
        (None, Some(branch)) if shape.branch => {
            let color = if two { look.dim } else { look.muted };
            parts.push(part().text_color(color).child(branch.clone()));
        }
        _ => {}
    }
    if let Some(live) = row.live.as_ref().filter(|_| !(nested && kind == Kind::Two)) {
        parts.push(
            part()
                .flex_none()
                .text_color(look.dim)
                .child(program(&live.app)),
        );
    }
    let dot = || div().flex_none().text_color(look.dim).child("·");
    let parts = parts.into_iter().enumerate().flat_map(|(n, p)| match n {
        0 => vec![p],
        _ => vec![dot(), p],
    });
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(5.))
        .text_size(px(ink.size.z(SMALL)))
        .line_height(px(ink.size.z(16.)))
        .text_color(look.muted)
        .children(parts)
}

/// The row for one who hears it.
fn spoken(row: &Row) -> SharedString {
    let state = match mark(row) {
        Some(mark) => mark_words(mark),
        None => "",
    };
    let parts = [
        called(&row.title),
        name(of(row)).to_owned(),
        state.to_owned(),
    ];
    let parts = parts.into_iter().filter(|p| !p.is_empty());
    parts.collect::<Vec<_>>().join(", ").into()
}

pub fn mark_words(mark: Mark) -> &'static str {
    match mark {
        Mark::Asks => tr::NEEDS_YOU.get(),
        Mark::Works => tr::WORKING.get(),
        Mark::Failed => tr::ERROR.get(),
        Mark::Done => tr::DONE.get(),
        Mark::Waits => tr::AT_WORK_IN_BACKGROUND.get(),
    }
}

fn note(index: usize, words: &'static str, dent: f32, look: Look) -> AnyElement {
    div()
        .id(("list-note", index))
        .role(gpui::Role::Status)
        .aria_label(words)
        .h(px(28.))
        .pl(px(8. + dent))
        .flex()
        .items_center()
        .text_size(px(SMALL))
        .text_color(look.dim)
        .child(words)
        .into_any_element()
}

fn chevron(open: bool, look: Look) -> impl IntoElement {
    let glyph = if open {
        "chevron-down"
    } else {
        "chevron-right"
    };
    icon(glyph, 11., look.dim)
}

/// A digit on a key.
fn cap(n: usize, size: f32, look: Look) -> AnyElement {
    div()
        .flex_none()
        .min_w(px(18.))
        .px(px(4.))
        .rounded(px(5.))
        .border_1()
        .border_color(look.border)
        .bg(look.raised)
        .text_center()
        .text_size(px(size - 1.))
        .line_height(px(16.))
        .text_color(look.text)
        .child(n.to_string())
        .into_any_element()
}

fn pin_words(pinned: bool) -> &'static str {
    match pinned {
        true => tr::UNPIN.get(),
        false => tr::PIN.get(),
    }
}

/// What a thread is, without a word.
pub fn sign(mark: Mark, size: f32, look: Look) -> AnyElement {
    let words = mark_words(mark);
    let id = ("thread-status", mark as u32);
    let mark = match mark {
        Mark::Asks => icon("is-blocked", size, look.asks).into_any_element(),
        Mark::Works => spinner(size, look.works).into_any_element(),
        Mark::Failed => icon("is-failed", size, look.bad).into_any_element(),
        Mark::Done => icon("is-done", size, look.good).into_any_element(),
        Mark::Waits => icon("is-waiting", size, look.background_job).into_any_element(),
    };
    div()
        .id(id)
        .role(gpui::Role::Image)
        .aria_label(words)
        .tooltip(feed::says(words.to_owned()))
        .flex()
        .flex_none()
        .size(px(size))
        .items_center()
        .justify_center()
        .child(mark)
        .into_any_element()
}

/// A bar that moves the window.
pub fn bar() -> gpui::Stateful<gpui::Div> {
    div()
        .id("bar")
        .flex()
        .flex_none()
        .items_center()
        .h(px(BAR))
        .w_full()
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            match event.click_count {
                2 => window.titlebar_double_click(),
                _ => window.start_window_move(),
            }
        })
}

/// A button of a bar: it must not move the window.
pub fn in_bar(button: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    button.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

pub(super) fn list_button(model: &Entity<Model>, show: bool, look: Look) -> Stateful<gpui::Div> {
    let (id, label) = if show {
        ("show-list", tr::SHOW_LIST)
    } else {
        ("hide-list", tr::HIDE_LIST)
    };
    let target = model.clone();
    let mouse = model.clone();
    button(
        id.into(),
        "panel-left",
        &crate::keys::tip(label.get(), "list"),
        look,
    )
    .debug_selector(move || id.into())
    // An assistive client can keep a stale button after a resize or
    // while Settings is open. Do not toggle the list underneath it.
    .on_a11y_action(gpui::AccessibleAction::Click, move |_, _, cx| {
        let model = target.read(cx);
        if model.is_bare() && model.desk.list_hidden() == show {
            target.update(cx, hide_list);
        }
    })
    .on_click(move |_, _, cx| mouse.update(cx, hide_list))
}

/// On Windows the OS hit-tests titlebar drags before GPUI delivers a click.
/// Only empty space can own this hitbox. The bar itself contains buttons.
pub(crate) fn drag_space() -> gpui::Div {
    div().flex_1().h_full().when(cfg!(windows), |d| {
        d.window_control_area(gpui::WindowControlArea::Drag)
    })
}

impl Render for Side {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _cost = feed::perf::sample("sidebar", cx);
        let look = Look::of(cx);
        let model = self.model.read(cx);
        self.draws += 1;
        if self.inbox != model.desk.inbox {
            self.inbox = model.desk.inbox;
            std::mem::swap(&mut self.scrolls[0], &mut self.other_scroll);
            self.motion = Default::default();
            self.hovered = None;
            self.reveal = [false; 2];
        }
        self.visible = [0; 2];
        self.detail = Some(Detail::of(model));
        if self.prepared.as_ref().is_none_or(|p| !p.fits(model, look)) {
            self.layouts += 1;
            self.prepared = Some(Prepared::of(model, look));
        }
        let prepared = self.prepared.as_ref().unwrap();
        let upper = prepared.upper.clone();
        let lower = prepared.lower.clone();
        let size = upper.ink.size;
        let empty = upper.lines.is_empty().then(|| {
            let (words, why) = match &model.desk.engine {
                Engine::Connecting => (tr::CONNECTING.get(), None),
                Engine::Away(why) => (tr::ENGINE_OFFLINE_TIP.get(), Some(why.clone())),
                Engine::Here if model.desk.inbox => (tr::INBOX_EMPTY.get(), None),
                Engine::Here => (tr::EMPTY_LIST_HINT.get(), None),
            };
            // While search is open, it announces the same connection error.
            let in_search = why.is_some()
                && model.snapshot().is_none()
                && model.over.as_ref().is_some_and(|o| o.of == "find");
            div()
                .id("list-status")
                .when(!in_search, |d| d.role(gpui::Role::Status).aria_label(words))
                .px(px(18.))
                .pt(px(if look.stillglass { 6. } else { 10. }))
                .text_size(px(SMALL))
                .text_color(look.dim)
                .map(|d| match why {
                    Some(why) => d
                        .when(!in_search, |d| d.aria_description(why.clone()))
                        .child(crate::words::engine_unavailable("list-away", why)),
                    None => d.child(words),
                })
        });
        let terminal = model.terminal;
        let new_here = model.desk.page == Page::New;
        let drawer = model.desk.drawer_open();
        let lights = lights(window);
        let hide = list_button(&self.model, false, look);
        let new = button(
            "new-thread".into(),
            "square-pen",
            &crate::keys::tip(tr::NEW_THREAD.get(), "new"),
            look,
        )
        .debug_selector(|| "new-thread".into())
        .when(new_here && !look.stillglass, |d| d.bg(look.selected))
        .on_click(cx.listener(|side, _, _, cx| {
            side.model.update(cx, |model, cx| model.go(Page::New, cx));
        }));
        let upper = self.part(0, upper, window, cx);
        let empty = empty.filter(|_| upper.0 <= 8.);
        if lower.is_none() {
            self.motion[1] = Default::default();
        }
        let rows = match lower {
            None => div().flex_1().min_h_0().child(upper.1).into_any_element(),
            Some(lower) => {
                let lower = self.part(1, lower, window, cx).1;
                self.halves(upper, lower, look, window, cx)
            }
        };
        div()
            .id("side")
            .debug_selector(|| "desk-sidebar".into())
            .size_full()
            .flex()
            .flex_col()
            .when(!look.stillglass, |d| d.bg(look.side))
            .when(look.stillglass, |d| {
                d.when(!drawer, |d| d.rounded(px(16.)))
                    .bg(gpui::linear_gradient(
                        165.,
                        gpui::linear_color_stop(gpui::rgba(0x151517eb), 0.),
                        gpui::linear_color_stop(gpui::rgba(0x101012f5), 1.),
                    ))
            })
            .text_color(look.text)
            .text_size(px(size.z(13.)))
            // A row that moved away from under a still pointer never hears that it left.
            .on_hover(cx.listener(|side, over: &bool, _, cx| {
                if !over && side.hovered.take().is_some() {
                    cx.notify();
                }
            }))
            .child(
                bar()
                    .pl(px(if look.stillglass { lights + 3. } else { lights }))
                    .pr(px(if look.stillglass { 11. } else { 8. }))
                    .gap(px(2.))
                    .child(in_bar(hide))
                    .child(drag_space())
                    .when(terminal, |bar| {
                        let choose = button(
                            "terminal-folders".into(),
                            "terminal",
                            &crate::keys::tip(tr::NEW_TERMINAL.get(), "terminal"),
                            look,
                        )
                        .debug_selector(|| "terminal-folders".into());
                        bar.child(menu::beside_button(
                            choose,
                            "terminal-folders",
                            menu::Side::Under,
                            None,
                            &self.model,
                            crate::choices::terminal_lines,
                            cx,
                        ))
                    })
                    .child(in_bar(new)),
            )
            .child(self.search(look, cx))
            .children(empty)
            .child(rows)
            .child(self.foot(look, cx))
            .children(menu::draw("row", &self.model, cx))
    }
}

pub(super) fn toggle_inbox(model: &mut Model, cx: &mut Context<Model>) {
    model.desk.inbox ^= true;
    cx.notify();
}

pub fn hide_list(model: &mut Model, cx: &mut Context<Model>) {
    let show = model.desk.list_hidden();
    model.desk.inbox = false;
    if model.desk.drawer.is_some() {
        model.desk.drawer = Some(show);
    } else {
        model.desk.kept.list_hidden = !show;
        model.save(cx);
    }
    cx.notify();
}

fn notification_choice(model: &Model, row: &talk::wire::Row) -> menu::Line {
    let quiet = model.desk.is_quiet(row);
    let title = if quiet {
        tr::RESUME_THREAD_ALERTS
    } else {
        tr::QUIET_THREAD
    };
    menu::Line::pick(
        title.get(),
        false,
        Do::Quiet(row.chat.clone(), row.opened, !quiet),
    )
    .with("message-square")
}

pub(crate) fn console_actions(model: &Model, key: &str) -> Vec<menu::Line> {
    console_actions_at(model, key, None)
}

/// Build actions for a console, optionally using the working directory of a
/// selected split pane. A split shares the page row with its siblings, but its
/// cwd is independent and must be used for path actions.
pub(crate) fn console_actions_at(
    model: &Model,
    key: &str,
    folder: Option<&str>,
) -> Vec<menu::Line> {
    let Some(row) = model.desk.consoles.iter().find(|r| r.chat == key) else {
        return vec![];
    };
    let path = folder.unwrap_or(&row.line);
    let mut items = Vec::new();
    let mut add = |words, act, icon| items.push(menu::Line::pick(words, false, act).with(icon));
    let chat = model.original_chat(key);
    if let Some(r) = chat {
        let pinned = r.pinned != 0;
        add(
            pin_words(pinned),
            Do::Pin(r.chat.clone(), !pinned),
            if pinned { "pin-off" } else { "pin" },
        );
    }
    if chat.is_none()
        && let Some(past) = model.console_past(key)
    {
        add(pin_words(false), Do::PinPast(Box::new(past.clone())), "pin");
    }
    add(tr::RENAME.get(), Do::Rename(key.into()), "pencil");
    if let Some(target) = crate::ReturnConsole::from_row(row) {
        add(
            tr::OPEN_IN_CHAT.get(),
            Do::ReturnConsole(Box::new(target)),
            "message-square",
        );
    }
    if let Some(r) = chat
        && model.desk.agent(&r.agent).is_some_and(|a| a.can.go_back)
        && r.title != talk::Title::None
    {
        add(
            tr::CONTINUE_IN_COPY.get(),
            Do::Copy(r.chat.clone()),
            "git-branch",
        );
    }
    let unread = tr::MARK_AS_UNREAD.get();
    if let Some((choice, turn)) = model.unread_target(key) {
        add(unread, Do::UnreadConsole(Box::new(choice), turn), "check");
    } else if let Some(r) = chat
        && crate::can_mark(row)
        && crate::can_mark(r)
        && !model.console_counts_turns(key)
    {
        add(unread, Do::Unread(r.chat.clone()), "check");
    }
    if !key.contains('/') && std::path::Path::new(path).is_absolute() {
        add(
            tr::TERMINAL_IN_THIS_FOLDER.get(),
            Do::Launch(crate::Launch::In(path.to_owned().into())),
            "terminal",
        );
    }
    if !key.contains('/') {
        add(tr::COPY_PATH.get(), Do::Clipboard(path.to_owned()), "copy");
    }
    if let Some(session) = &row.session {
        add(
            tr::COPY_SESSION_ID.get(),
            Do::Clipboard(session.clone()),
            "copy",
        );
    }
    if let Some(r) = chat {
        add(
            tr::COPY_THREAD_ID.get(),
            Do::Clipboard(r.chat.clone()),
            "copy",
        );
        items.push(notification_choice(model, r));
    }
    items.push(menu::Line::Rule);
    items.push(menu::Line::pick(tr::CLOSE.get(), false, Do::CloseConsole(key.into())).with("x"));
    items
}

/// Recompute at the press: the session and the available actions can change.
pub(crate) fn thread_actions(model: &Model, menu_of: &str) -> Vec<menu::Line> {
    let Some(row) = model.desk.row(menu_of) else {
        return vec![];
    };
    let (pinned, idle) = (row.pinned > 0, closable(row));
    let copies = model.desk.agent(&row.agent).is_some_and(|a| a.can.go_back)
        && row.title != talk::Title::None;
    let transfer = crate::transfer::available(row);
    let line = |words, act| menu::Line::pick(words, false, act);
    let pin = line(pin_words(pinned), Do::Pin(menu_of.to_owned(), !pinned)).with(if pinned {
        "pin-off"
    } else {
        "pin"
    });
    let export = model.can_export(row).then(|| {
        line(
            tr::EXPORT_THREAD.get(),
            Do::ExportThread(menu_of.to_owned()),
        )
        .with("download")
    });
    if talk::snapshot::is_view(menu_of) {
        let mut lines = vec![
            pin,
            line(tr::COPY_PATH.get(), Do::Clipboard(row.folder.clone())).with("copy"),
            line(
                tr::CLOSE.get(),
                Do::Close(menu_of.to_owned(), model.target_opening(menu_of)),
            )
            .with("x"),
        ];
        if model.desk.kept.imported.contains_key(menu_of) {
            lines.remove(1);
        }
        lines.extend(export);
        if model.can_remove_copy(row) {
            lines.push(
                line(tr::REMOVE_COPY.get(), Do::RemoveCopy(menu_of.to_owned())).with("trash-2"),
            );
        }
        return lines;
    }
    let mut lines = Vec::new();
    if crate::can_pin(row) {
        lines.push(pin)
    }
    lines.push(line(tr::RENAME.get(), Do::Rename(menu_of.to_owned())).with("pencil"));
    if model.desk.engine == crate::Engine::Here
        && model.desk.scratch(&row.folder)
        && !model.windows.single()
    {
        lines.push(
            line(tr::MAKE_PROJECT.get(), Do::MakeProject(menu_of.into())).with("folder-plus"),
        );
    }
    if crate::can_mark(row) {
        let words = tr::MARK_AS_UNREAD.get();
        lines.push(line(words, Do::Unread(menu_of.to_owned())).with("check"));
    }
    if copies {
        let words = tr::CONTINUE_IN_COPY.get();
        lines.push(line(words, Do::Copy(menu_of.to_owned())).with("git-branch"));
    }
    if let Some(line) = crate::choices::resume_line(model, row) {
        lines.push(line);
    }
    if let Some(id) = row.session.as_ref().filter(|id| !id.is_empty()) {
        let words = tr::COPY_SESSION_ID.get();
        lines.push(line(words, Do::Clipboard(id.clone())).with("copy"));
    }
    if !menu_of.is_empty() {
        let words = tr::COPY_THREAD_ID.get();
        lines.push(line(words, Do::Clipboard(menu_of.to_owned())).with("copy"));
    }
    if transfer {
        let words = tr::HAND_OFF_OR_ASSIGN_TASK.get();
        lines.push(line(words, Do::Transfer(menu_of.to_owned())).with("arrow-right"));
    }
    if row.offers_ports()
        && model.desk.engine == crate::Engine::Here
        && client::wsl::current().is_none()
    {
        lines.push(line(tr::THREAD_PORTS.get(), Do::Ports(menu_of.to_owned())).with("terminal"));
    }
    if model.terminal && std::path::Path::new(&row.folder).is_absolute() {
        lines.push(
            line(
                tr::TERMINAL_IN_THIS_FOLDER.get(),
                Do::Launch(crate::Launch::In(row.folder.clone().into())),
            )
            .with("terminal"),
        );
    }
    let words = tr::COPY_PATH.get();
    lines.push(line(words, Do::Clipboard(row.folder.clone())).with("copy"));
    if !model.windows.single() {
        lines.push(notification_choice(model, row));
    }
    lines.extend(sections::for_thread(model, row));
    lines.extend(model.window_choice(menu_of));
    lines.extend(export);
    if idle {
        lines.push(menu::Line::Rule);
        let close = line(
            tr::CLOSE.get(),
            Do::Close(menu_of.to_owned(), model.target_opening(menu_of)),
        );
        lines.push(close.with("x"));
    }

    lines
}

#[cfg(test)]
mod stillglass_tests {
    use super::*;

    #[test]
    fn only_the_thread_owns_selection_in_a_stillglass_checkout() {
        let classic = Look::dark();
        let glass = Look {
            stillglass: true,
            ..classic
        };
        assert!(checkout_box(classic, true));
        assert!(!checkout_box(classic, false));
        assert!(!checkout_box(glass, true));
    }

    #[test]
    fn stillglass_distinguishes_the_active_thread_from_quiet_and_regular_rows() {
        let classic = Look::dark();
        let glass = Look {
            stillglass: true,
            ..classic
        };
        assert_eq!(
            thread_title_color(glass, true, false),
            gpui::Hsla::from(gpui::rgb(0xf5f5f7))
        );
        assert_eq!(
            thread_title_color(glass, false, false),
            gpui::Hsla::from(gpui::rgb(0xc6c6ce))
        );
        assert_eq!(thread_title_color(glass, false, true), glass.muted);
        assert_eq!(thread_title_color(classic, true, false), classic.text);
    }
}
