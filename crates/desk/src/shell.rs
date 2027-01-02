//! The window as a whole: the list, the page beside it, the keys.

mod opening;
pub(crate) mod popout;
pub(crate) mod thread_tabs;

use crate::changes::ChangesView;
use crate::composer::{Composer, heading};
use crate::desk::{Engine, Page};
use crate::files::FilesView;
use crate::menu;
use crate::model::{Happened, Model};
use crate::over::{self, Place};
use crate::panel::Tab;
use crate::projects::of;
use crate::seek::Bar;
use crate::shape::ready;
use crate::sheet::Sheet;
use crate::side::{self, Side, bar, in_bar};
use crate::words::{called, name};
use feed::icons::icon;
use feed::lang::book as tr;
use feed::look::{Look, SMALL, TEXT, sans};
use feed::{Feed, button, now};
use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, AnyElement, Bounds, Context, DragMoveEvent, Empty, Entity,
    ExternalPaths, FocusHandle, FontWeight, KeyDownEvent, ModifiersChangedEvent, Pixels,
    SharedString, StyleRefinement, Task, WeakEntity, Window, actions, canvas, div, ease_out_quint,
    px,
};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Presses of the closing key nearer to each other are one: it is held down.
const HELD: Duration = Duration::from_millis(250);
/// So long the conversation before stays while the next one is not ready.
const PATIENCE: Duration = Duration::from_millis(220);
/// One that took longer comes out of nothing in this time.
const COMES: Duration = Duration::from_millis(130);
const MOVE: Duration = Duration::from_millis(190);
/// The field of a new thread comes down to its place in this time.
const GLIDES: Duration = Duration::from_millis(340);
/// A thread is just begun for so many milliseconds.
const BORN: u64 = 1_000;
/// ⌘ alone, held for so long, shows the digits of the first threads.
const DIGITS: Duration = Duration::from_millis(350);
/// Measure the bar before reserving space for the three caption buttons.
const NAMED: f32 = 730.;
const CONTROL: f32 = 36.;
const SMALL_CONTROL: f32 = 28.;

fn draw_controls(window: &Window) -> bool {
    // The Windows platform hides the native title bar when it is transparent
    // but, unlike Wayland, continues to report server decorations.
    !window.is_fullscreen()
        && (cfg!(windows)
            || matches!(
                window.window_decorations(),
                gpui::Decorations::Client { .. }
            ))
}

fn window_controls(window: &Window, look: Look, compact: bool) -> gpui::Div {
    use gpui::WindowControlArea;
    let control = |id: &'static str, mark: &'static str, label: &'static str, area| {
        let close = id == "window-close";
        div()
            .id(id)
            .group(id)
            .debug_selector(move || id.into())
            .role(gpui::Role::Button)
            .aria_label(label)
            .when(cfg!(windows), |d| d.window_control_area(area))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(if compact { SMALL_CONTROL } else { CONTROL }))
            .h_full()
            .cursor_pointer()
            .hover(move |d| {
                if close {
                    d.bg(gpui::rgb(0xc42b1c))
                } else {
                    d.bg(look.hover)
                }
            })
            .child(
                icon(mark, if compact { 14. } else { 16. }, look.muted).group_hover(id, move |s| {
                    if close {
                        s.text_color(gpui::white())
                    } else {
                        s.text_color(look.text)
                    }
                }),
            )
            .tooltip(feed::says(label.into()))
    };
    let (mark, label) = if window.is_maximized() {
        ("copy", tr::RESTORE.get())
    } else {
        ("square", tr::MAXIMIZE.get())
    };
    div()
        .flex()
        .flex_none()
        .h_full()
        .child(
            control(
                "window-minimize",
                "minus",
                tr::MINIMIZE.get(),
                WindowControlArea::Min,
            )
            .on_click(|_, window, _| window.minimize_window()),
        )
        .child(
            control("window-maximize", mark, label, WindowControlArea::Max)
                .on_click(|_, window, _| window.zoom_window()),
        )
        .child(
            control(
                "window-close",
                "x",
                tr::CLOSE_WINDOW.get(),
                WindowControlArea::Close,
            )
            .on_click(|_, window, _| window.remove_window()),
        )
}

/// The line between the conversation and the panel, while it is dragged.
struct Pull;

struct PullSidebar;

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace=desk,no_json)]
pub(crate) struct Zoom(pub i32);

actions!(
    desk,
    [
        NewThread,
        NewTerminal,
        /// What is open over the thread, then the thread.
        CloseTop,
        /// The thread, whatever is open over it.
        CloseThread,
        ReopenThread,
        RenameThread,
        NextThread,
        PreviousThread,
        NeedsYou,
        Inbox,
        ResumeInterrupted,
        ToggleList,
        /// The panel with what changed.
        TurnChanges,
        /// The panel with the files.
        TurnFiles,
        FindFile,
        SaveFile,
        CommentHere,
        ToField,
        StopTurn,
        StopAgent,
        Find,
        /// In the conversation on the screen.
        Seek,
        Prompts,
        RecallPrompts,
        InsertReference,
        ShareText,
        ParkDraft,
        ListKeys,
        Palette,
        AppSettings,
        RemoteChats,
        /// Of the list.
        NextLook,
        Measure,
        Quit
    ]
);

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = desk, no_json)]
pub struct Nth(pub usize);

#[derive(Clone, Copy, PartialEq, gpui::Action)]
#[action(namespace=desk,no_json)]
pub(crate) enum ReadChat {
    PageUp,
    PageDown,
    First,
    Last,
}

/// Frames of the window so far, for a measure from outside.
pub static DRAWN: AtomicU64 = AtomicU64::new(0);

/// Commands shared by the standalone desk and the integrated terminal host.
#[derive(Clone, Copy, PartialEq, gpui::Action)]
#[action(namespace=desk,no_json)]
pub enum ConsoleKey {
    Above,
    Below,
    SplitRight,
    SplitDown,
    ClosePane,
    CloseTab,
}

type ConsoleHandler = Box<dyn Fn(Option<&str>, ConsoleKey, &mut Window, &mut gpui::App) -> bool>;

/// A live pane that shares a sidebar row with another terminal.
pub struct SplitPane {
    pub page: String,
    pub view: gpui::EntityId,
    pub title: String,
    pub folder: String,
    pub select: Box<dyn FnOnce(&mut gpui::App)>,
}

type SplitSearch = Box<dyn Fn(&gpui::App) -> Vec<SplitPane>>;

pub struct Shell {
    /// With draw diagnostics, report the actual preference on the first frame
    /// to use it. Changing the system flag asks GPUI for a fresh frame.
    last_motion: Option<bool>,
    pub split_search: Option<SplitSearch>,
    pub console_key: Option<ConsoleHandler>,
    pub console: Option<gpui::AnyView>,
    pub begin_frame: Option<fn()>,
    pub(crate) tabs: crate::guest::Tabs,
    pub model: Entity<Model>,
    side: Entity<Side>,
    pub composer: Entity<Composer>,
    changes: Entity<ChangesView>,
    files: Entity<FilesView>,
    focus: FocusHandle,
    /// When the key that closes was pressed last.
    closed: Option<Instant>,
    digits: Option<Task<()>>,
    seek: Option<Entity<Bar>>,
    /// The conversation that was drawn last.
    last: Option<WeakEntity<Feed>>,
    waits: Wait,
    filling: Option<opening::Filling>,
    /// Where the field of a new thread stood in the last frame that had one.
    middle: Rc<Cell<Bounds<Pixels>>>,
    /// The thread whose field comes down from the middle.
    glides: Option<String>,
    /// Window resizes and a dragged splitter follow the hand without easing.
    viewport: Pixels,
    pulled: bool,
    sidebar_grab: f32,
    /// Bounds fixed for the duration of a sidebar drag.
    sidebar_bounds: Option<(f32, f32)>,
    auto_hidden_sidebar: bool,
    auto_collapsed_list: bool,
    auto_hide_suppressed: bool,
    pub(crate) blur_applied: bool,
    /// The field (or another control) covered by the temporary thread list.
    drawer_back: Option<FocusHandle>,
}

/// How long the conversation on its way was waited for.
enum Wait {
    No,
    Moment { _till: Task<()> },
    Long,
}

impl Shell {
    /// Draws, regroupings and the most recent virtual range in each part.
    pub fn sidebar_work(&self, cx: &gpui::App) -> (u64, u64, [usize; 2]) {
        let side = self.side.read(cx);
        (side.draws, side.layouts, side.visible)
    }

    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::watch_thread(&model, window, cx);
        let side = cx.new(|cx| Side::new(model.clone(), cx));
        let composer = cx.new(|cx| Composer::new(model.clone(), window, cx));
        let changes = cx.new(|cx| ChangesView::new(model.clone(), cx));
        let files = cx.new(|cx| FilesView::new(model.clone(), window, cx));
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&model, window, |shell, model, event, window, cx| {
            if let Happened::Give(row) = event {
                crate::menu::give(model, row, window, cx);
            }
            if let Happened::Picture(chat, path, action) = event
                && model.read(cx).desk.page.chat() == Some(chat)
            {
                crate::menu::links::image_action(model, path, *action, window, cx);
            }
            if let Happened::LinkMenu(chat, at, target, link) = event
                && model.read(cx).desk.page.chat() == Some(chat)
            {
                crate::menu::links::link(model, target, *at, None, link.clone(), window, cx);
            }
            if let Happened::Transfer(chat, cut, agent) = event
                && model.read(cx).desk.page.chat() == Some(chat)
            {
                crate::transfer::show(
                    model.clone(),
                    chat.clone(),
                    cut.clone(),
                    agent.clone(),
                    window,
                    cx,
                );
            }
            if let Happened::FeedMenu(chat, at, copies, cut) = event {
                if model.read(cx).desk.page.chat() != Some(chat)
                    || model.read(cx).desk.row(chat).is_none()
                {
                    return;
                }
                let chat = chat.clone();
                let copies = copies.clone();
                let cut = cut.clone();
                let rewind = cut.as_ref().and_then(|cut| {
                    menu::Rewind::capture(model.read(cx), chat.clone(), cut.clone(), cx)
                });
                crate::menu::open(
                    model,
                    "feed",
                    move |m, _| {
                        if m.desk.page.chat() != Some(&chat) {
                            return crate::menu::Lines::default();
                        }
                        let mut lines = copies
                            .iter()
                            .map(|(name, text)| {
                                crate::menu::Line::pick(
                                    name.get(),
                                    false,
                                    crate::menu::Do::Clipboard(text.clone()),
                                )
                                .with("copy")
                            })
                            .collect::<Vec<_>>();
                        if let Some((_, text)) =
                            copies.iter().find(|(kind, _)| *kind == tr::COPY_SELECTION)
                            && m.can_append(&chat)
                        {
                            lines.push(
                                crate::menu::Line::pick(
                                    tr::QUOTE_SELECTION.get(),
                                    false,
                                    crate::menu::Do::Quote(chat.clone(), text.clone()),
                                )
                                .with("message-square-plus"),
                            );
                        }
                        if !lines.is_empty() {
                            lines.push(crate::menu::Line::Rule);
                        }
                        if let Some(cut) = &cut
                            && m.desk.row(&chat).is_some_and(talk::kit::can_branch)
                        {
                            lines.push(
                                crate::menu::Line::pick(
                                    tr::CONTINUE_FROM_MESSAGE.get(),
                                    false,
                                    crate::menu::Do::Branch(chat.clone(), Box::new(cut.clone())),
                                )
                                .with("arrow-right"),
                            );
                            if let Some(source) = &rewind
                                && m.can_rewind(&chat)
                            {
                                lines.push(
                                    crate::menu::Line::pick(
                                        tr::REWIND_FILES.get(),
                                        false,
                                        crate::menu::Do::Rewind(Box::new(source.clone())),
                                    )
                                    .with("arrow-left"),
                                );
                            }
                        }
                        lines.extend(crate::side::thread_actions(m, &chat));
                        lines.into()
                    },
                    Some(*at),
                    window,
                    cx,
                );
            }
            if matches!(event, Happened::Field | Happened::Page)
                && model.read(cx).desk.drawer_open()
            {
                shell.drawer_back = None;
                model.update(cx, side::hide_list);
            }
            if matches!(event, Happened::Field | Happened::Page)
                && shell.model.read(cx).in_snapshot()
            {
                shell.focus.focus(window, cx);
            }
            if matches!(event, Happened::Page) {
                shell.turn(cx);
                cx.notify();
            }
        })
        .detach();
        cx.observe_window_activation(window, |shell, window, cx| {
            let front = window.is_window_active();
            if front {
                gpui_base::apply_system_reduce_motion(cx);
            } else {
                shell.digits = None;
                shell.show_digits(false, cx);
            }
            shell
                .model
                .update(cx, |model, cx| model.in_front(front, cx));
        })
        .detach();
        let focus = cx.focus_handle();
        if model.read(cx).in_snapshot() {
            focus.focus(window, cx);
        } else {
            composer.update(cx, |composer, cx| composer.focus(window, cx));
        }
        Self {
            last_motion: None,
            console: None,
            split_search: None,
            console_key: None,
            begin_frame: None,
            tabs: Default::default(),
            model,
            side,
            composer,
            changes,
            files,
            focus,
            closed: None,
            digits: None,
            seek: None,
            last: None,
            waits: Wait::No,
            filling: None,
            middle: Rc::default(),
            glides: None,
            viewport: window.viewport_size().width,
            pulled: false,
            sidebar_grab: 0.,
            sidebar_bounds: None,
            auto_hidden_sidebar: false,
            auto_collapsed_list: false,
            auto_hide_suppressed: false,
            blur_applied: false,
            drawer_back: None,
        }
    }

    /// Another conversation is on its way to the screen.
    fn turn(&mut self, cx: &mut Context<Self>) {
        self.filling = None;
        let model = self.model.read(cx);
        let page = model.desk.page.chat();
        let born = page.and_then(|chat| model.desk.row(chat));
        // One that is only read now was made by nobody here.
        let is_born = |r: &&talk::wire::Row| !r.reading && now().saturating_sub(r.opened) < BORN;
        let is_born = self.middle.get() != Bounds::default() && born.filter(is_born).is_some();
        self.glides = page
            .filter(|_| is_born && !cx.reduce_motion())
            .map(str::to_owned);
        if !is_born {
            self.middle.set(Bounds::default());
        }
        let is_ready = model.here().is_some() || model.desk.page.chat().is_none();
        self.waits = match is_ready {
            true => Wait::No,
            false => Wait::Moment {
                _till: cx.spawn(async move |shell, cx| {
                    cx.background_executor().timer(PATIENCE).await;
                    let _ = shell.update(cx, |shell: &mut Self, cx| {
                        if shell.model.read(cx).here().is_none() {
                            shell.waits = Wait::Long;
                            cx.notify();
                        }
                    });
                }),
            },
        };
    }

    /// The first nine threads say which digit opens them while the key that goes
    /// with it is held alone.
    fn hold(&mut self, event: &ModifiersChangedEvent, window: &Window, cx: &mut Context<Self>) {
        let mut wanted = gpui::Modifiers::default();
        match cfg!(target_os = "macos") {
            true => wanted.platform = true,
            false => wanted.control = true,
        }
        if event.modifiers != wanted || !window.is_window_active() {
            self.digits = None;
            return self.show_digits(false, cx);
        }
        self.digits = Some(cx.spawn(async move |shell, cx| {
            cx.background_executor().timer(DIGITS).await;
            let _ = shell.update(cx, |shell, cx| shell.show_digits(true, cx));
        }));
    }

    // Escape is shared by the chat, its field and the margins around a
    // selection. Losing keyboard focus does not dismiss a search or edit.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).desk.drawer_open() {
            return self.model.update(cx, side::hide_list);
        }
        if self
            .changes
            .update(cx, |view, cx| view.escape_review(window, cx))
        {
            return;
        }
        let model = self.model.read(cx);
        if let Some(open) = model.here()
            && open.feed.read(cx).enlarged().is_some()
        {
            open.feed
                .clone()
                .update(cx, |feed, cx| feed.close_picture(window, cx));
        } else if model.seeks.is_some()
            && let Some(bar) = &self.seek
        {
            bar.update(cx, |bar, cx| bar.end(cx));
        } else if model.edit().is_some() {
            self.composer.update(cx, |composer, cx| {
                composer.end_edit(window, cx);
                composer.focus(window, cx);
            });
        } else if crate::keys::message_key_free("escape") {
            self.model.update(cx, |model, cx| model.stop(cx));
        } else {
            cx.propagate();
        }
    }

    fn seek(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.clone();
        if model.read(cx).desk.kept.panel.tab == Some(Tab::Changes)
            && model.read(cx).remote_machine().is_none()
            && self.changes.read(cx).has_focus(window, cx)
            && !self.changes.read(cx).writes(window, cx)
        {
            return self.changes.update(cx, |view, cx| view.find(window, cx));
        }
        let Some(open) = model.read(cx).here() else {
            return;
        };
        open.feed
            .clone()
            .update(cx, |feed, cx| feed.leave_prompts(cx));
        if self.seek.is_none() || model.read(cx).seeks.is_none() {
            model.update(cx, |model, cx| {
                model.seeks = Some(Default::default());
                cx.notify();
            });
            self.seek = Some(cx.new(|cx| Bar::new(model, window, cx)));
        }
        if let Some(bar) = &self.seek {
            bar.update(cx, |bar, cx| bar.focus(window, cx));
        }
    }

    fn show_digits(&mut self, on: bool, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            if model.digits != on {
                model.digits = on;
                cx.notify();
            }
        });
    }

    fn console_key(
        &self,
        command: ConsoleKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(dispatch) = &self.console_key else {
            return false;
        };
        let page = self.model.read(cx).desk.page.terminal().map(str::to_owned);
        dispatch(page.as_deref(), command, window, cx)
    }

    fn close_top(&mut self, key: ConsoleKey, window: &mut Window, cx: &mut Context<Self>) {
        // Holding the close key must not also close what it uncovers.
        let now = cx.background_executor().now();
        if self
            .closed
            .replace(now)
            .is_some_and(|before| now - before < HELD)
        {
            return;
        }
        let model = self.model.read(cx);
        if model.menu.is_some() {
            menu::close(&self.model, window, cx);
        } else if model.over.is_some() {
            over::close(&self.model, window, cx);
        } else if model.desk.drawer_open() {
            self.model.update(cx, side::hide_list);
        } else if !self.console_key(key, window, cx) {
            if self.is_beside(window, cx) {
                self.close_panel(window, cx);
            } else if self.model.read(cx).windows.single() {
                window.remove_window();
            } else {
                self.close(cx);
            }
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            if let Some(key) = model.desk.page.terminal() {
                return cx.emit(Happened::EndConsole(key.to_string()));
            }
            match model.desk.page.chat().map(str::to_owned) {
                Some(chat) => model.close(&chat, cx),
                None => {
                    if let Some(page) = model.desk.leave_new() {
                        model.go(page, cx);
                    }
                }
            }
        })
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            if let Some(page) = model.desk.step(by) {
                model.go(page, cx);
            }
        });
    }

    fn terminal_button(&self, model: &Model, look: Look, cx: &Context<Self>) -> Option<AnyElement> {
        if !model.terminal || model.desk.page.chat().is_some_and(talk::snapshot::is_view) {
            return None;
        }
        if let Some(row) = model.desk.console() {
            let choice = crate::ReturnConsole::from_row(row)?;
            return Some(
                in_bar(
                    button(
                        "return-chat".into(),
                        "message-square",
                        tr::OPEN_IN_CHAT.get(),
                        look,
                    )
                    .debug_selector(|| "return-chat".into()),
                )
                .on_click(cx.listener(move |shell, _, window, cx| {
                    shell.model.update(cx, |m, cx| {
                        if m.desk.page.terminal() == Some(&choice.key) {
                            m.run(
                                menu::Do::ReturnConsole(Box::new(choice.clone())),
                                window,
                                cx,
                            )
                        }
                    })
                }))
                .into_any_element(),
            );
        }
        let (tip, action) = match model.desk.open() {
            Some(row)
                if row.terminal.is_some() && !row.reading && row.status == talk::Status::Idle =>
            {
                let lease = row.terminal.clone()?;
                return Some(
                    in_bar(
                        button(
                            "return-chat".into(),
                            "message-square",
                            tr::OPEN_IN_CHAT.get(),
                            look,
                        )
                        .debug_selector(|| "return-chat".into()),
                    )
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.model.update(cx, |m, cx| {
                            if m.desk.shown_row().is_some_and(|r| {
                                r.terminal.as_ref() == Some(&lease)
                                    && !r.reading
                                    && r.status == talk::Status::Idle
                            }) {
                                cx.emit(Happened::ReturnTerminal(lease.clone()));
                            }
                        });
                    }))
                    .into_any_element(),
                );
            }
            _ if model.desk.page.terminal().is_some() => return None,
            Some(row) if crate::choices::can_resume(model, row) => (
                tr::CONTINUE_IN_TERMINAL.get(),
                menu::Do::ResumeTerminal(row.chat.clone()),
            ),
            None if model.desk.agent_here().is_some_and(|a| a.installed) => {
                (tr::START_AGENT_IN_TERMINAL.get(), menu::Do::NewTerminal)
            }
            _ => return None,
        };
        Some(
            in_bar(
                button("agent-terminal".into(), "terminal", tip, look)
                    .debug_selector(|| "agent-terminal".into()),
            )
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell
                    .model
                    .update(cx, |m, cx| m.run(action.clone(), window, cx));
            }))
            .into_any_element(),
        )
    }

    fn fit_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Keep at least 180 logical pixels for both the list and the field.
        // Changing the zoom must not change what the next window restores.
        let narrow = window.viewport_size().width < px(360.);
        if self.model.read(cx).desk.drawer.is_some() != narrow {
            self.model.update(cx, |model, cx| {
                model.desk.drawer = narrow.then_some(false);
                cx.notify();
            });
        }
        let model = self.model.read(cx);
        if model.desk.drawer_open() {
            if self.drawer_back.is_none() && model.is_bare() {
                self.drawer_back = window.focused(cx);
                self.focus.focus(window, cx);
            }
        } else if let Some(back) = self.drawer_back.take()
            && self.focus.is_focused(window)
        {
            back.focus(window, cx);
        }
    }

    fn available_room(&self, model: &Model, window: &Window, look: Look) -> f32 {
        if self.auto_hidden_sidebar && !model.desk.list_hidden() && model.desk.drawer.is_none() {
            f32::from(window.viewport_size().width)
        } else {
            room(model, window, look)
        }
    }

    fn top(&self, window: &Window, look: Look, cx: &mut Context<Self>) -> gpui::Div {
        let model = self.model.read(cx);
        let width = self.available_room(model, window, look);
        let compact = width < NAMED;
        let hidden = model.desk.list_hidden();
        let left = if hidden || self.auto_hidden_sidebar {
            side::lights(window)
        } else {
            12.
        };
        let show = if self.auto_hidden_sidebar && !model.windows.single() {
            Some(
                in_bar(
                    button(
                        "show-list",
                        "panel-left",
                        &crate::keys::tip(tr::SHOW_LIST.get(), "list"),
                        look,
                    )
                    .debug_selector(|| "show-list".into())
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.auto_hidden_sidebar = false;
                        shell.auto_collapsed_list = false;
                        shell.auto_hide_suppressed = true;
                        cx.notify();
                    })),
                )
                .mr(px(8.)),
            )
        } else {
            (hidden && !model.windows.single())
                .then(|| in_bar(side::list_button(&self.model, true, look)).mr(px(8.)))
        };
        let row = model.desk.open();
        let title = row.map(|r| called(&r.title)).or_else(|| {
            model
                .desk
                .console()
                .map(|shell| model.desk.console_title(shell))
        });
        let folder = row
            .or_else(|| model.desk.console())
            .map(|r| name(of(r)).to_owned());
        let show_project = (model.remote_machine().is_none() && !model.panel_project().is_empty())
            || self.guest_visible("@project-mods", cx);
        // Keep the active tab reachable so it can still be closed after navigation.
        let visible_guests = self
            .tabs
            .guests
            .iter()
            .enumerate()
            .filter(|(_, g)| g.id != "@project-mods" || show_project);
        let guest_count = visible_guests.clone().count();
        let tabs = bar()
            .when(look.stillglass, |bar| {
                bar.relative().top(px(side::GLASS_TOP))
            })
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .pl(px(left))
            .pr(px(18.))
            .gap(px(7.))
            .text_size(px(13.))
            .children(show)
            .children(self.return_button(look, cx))
            .children(folder.map(|f| {
                div()
                    .when(cfg!(windows), |d| {
                        d.window_control_area(gpui::WindowControlArea::Drag)
                    })
                    .min_w_0()
                    .max_w(px(190.))
                    .truncate()
                    .text_color(look.dim)
                    .child(f)
            }))
            .children(
                row.and_then(|r| r.parent.as_deref())
                    .and_then(|id| model.desk.row(id))
                    .map(|parent| {
                        let id = parent.chat.clone();
                        let title = called(&parent.title);
                        in_bar(
                            div()
                                .id("parent-thread")
                                .role(gpui::Role::Link)
                                .aria_label(title.clone())
                                .debug_selector(|| "parent-thread".into())
                                .max_w(px(180.))
                                .min_w_0()
                                .truncate()
                                .text_color(look.muted)
                                .hover(|s| s.text_color(look.text).underline())
                                .cursor_pointer()
                                .tooltip(feed::says(title.clone()))
                                .child(title),
                        )
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.model.update(cx, |m, cx| m.visit_thread(&id, cx));
                        }))
                    }),
            )
            .when(model.desk.page == Page::New && !compact, |bar| {
                bar.child(
                    div()
                        .debug_selector(|| "fresh-bar-title".into())
                        .truncate()
                        .child(tr::NEW_THREAD.get()),
                )
            })
            .children(title.map(|title| {
                div()
                    .when(cfg!(windows), |d| {
                        d.window_control_area(gpui::WindowControlArea::Drag)
                    })
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(title)
            }))
            .child(side::drag_space())
            .children(model.side_source(cx).map(|source| {
                let chat = model.desk.page.chat().unwrap().to_owned();
                in_bar(button(
                    "return-side-answer".into(),
                    "message-square-plus",
                    &tr::RETURN_SIDE_ANSWER.with(&called(&source.title)),
                    look,
                ))
                .debug_selector(|| "return-side-answer".into())
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.model.update(cx, |m, cx| m.use_side(&chat, cx))
                }))
            }))
            .children(self.terminal_button(model, look, cx))
            .children(row.filter(|r| crate::transfer::available(r)).map(|r| {
                let chat = r.chat.clone();
                let tip = tr::HAND_OFF_OR_ASSIGN_TASK.get();
                in_bar(
                    button("transfer".into(), "arrow-right", tip, look)
                        .debug_selector(|| "transfer".into()),
                )
                .on_click(cx.listener(move |shell, _, window, cx| {
                    crate::transfer::open(shell.model.clone(), chat.clone(), window, cx)
                }))
            }))
            .child(self.tab(Tab::Files, window, look, cx))
            .child(self.tab(Tab::Changes, window, look, cx))
            .children(visible_guests.map(|(index, g)| {
                let id = g.id.clone();
                let selector = format!("guest-{id}");
                let model = self.model.read(cx);
                let on = model.desk.kept.panel.tab == Some(Tab::Guest)
                    && self.tabs.shown.as_ref().is_some_and(|(i, _)| *i == index);
                let color = if on { look.text } else { look.muted };
                let named = if g.id == "terminal" {
                    !compact
                } else {
                    let controls = if draw_controls(window) {
                        3. * CONTROL
                    } else {
                        0.
                    };
                    width >= controls + NAMED + 70. * guest_count as f32
                };
                let mark = match &g.icon {
                    Some(icon) => gpui::svg()
                        .path(icon.clone())
                        .size(px(14.))
                        .text_color(color)
                        .into_any_element(),
                    None => icon("folder", 14., color).into_any_element(),
                };
                in_bar(
                    div()
                        .id(gpui::SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .role(gpui::Role::Tab)
                        .aria_label(g.label())
                        .aria_selected(on)
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .h(px(28.))
                        .px(px(8.))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .text_size(px(SMALL))
                        .text_color(color)
                        .when(on, |d| d.bg(look.selected))
                        .hover(|s| s.bg(look.hover))
                        .child(mark)
                        .when(named, |d| d.child(g.label()))
                        .tooltip(feed::says(g.label())),
                )
                .on_click(cx.listener(move |shell, _, window, cx| shell.visit(&id, window, cx)))
            }));
        div()
            .flex()
            .flex_none()
            .w_full()
            .h(px(if window.viewport_size().height < px(180.) {
                44.
            } else {
                side::BAR
            }))
            .child(tabs)
            .when(draw_controls(window), |d| {
                d.child(window_controls(window, look, compact))
            })
    }

    /// A button that opens the panel on this, and closes it.
    fn tab(
        &self,
        tab: Tab,
        window: &Window,
        look: Look,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let model = self.model.read(cx);
        let on = model.desk.kept.panel.tab == Some(tab);
        let named = self.available_room(model, window, look) >= NAMED;
        let (id, mark, words, key) = match tab {
            Tab::Guest => unreachable!("installed tabs have their own buttons"),
            Tab::Files => ("files-tab", "files", tr::FILES.get(), "files"),
            Tab::Changes => ("changes-tab", "git-compare", tr::CHANGES.get(), "changes"),
        };
        let color = if on { look.text } else { look.muted };
        let button = div()
            .id(id)
            .debug_selector(|| id.into())
            .role(gpui::Role::Tab)
            .aria_label(words)
            .aria_keyshortcuts(crate::keys::hint(key))
            .aria_selected(on)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .px(px(8.))
            .rounded(px(8.))
            .cursor_pointer()
            .text_size(px(SMALL))
            .text_color(color)
            .when(on, |d| d.bg(look.selected))
            .hover(|s| s.bg(look.hover))
            .child(icon(mark, 14., color))
            .when(named, |d| d.child(words))
            .tooltip(feed::says(crate::keys::tip(words, key)));
        in_bar(button)
            .on_click(cx.listener(move |shell, _, window, cx| shell.turn_panel(tab, window, cx)))
    }

    pub(crate) fn turn_panel(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        let was_in = self.is_beside(window, cx);
        self.model.update(cx, |model, cx| model.turn_panel(tab, cx));
        // The keyboard does not stay in what is gone.
        if was_in && self.model.read(cx).desk.kept.panel.tab != Some(tab) {
            self.model.update(cx, |_, cx| cx.emit(Happened::Field));
        }
    }

    /// The keyboard is in the panel.
    fn is_beside(&self, window: &Window, cx: &Context<Self>) -> bool {
        match self.model.read(cx).desk.kept.panel.tab {
            Some(Tab::Guest) => !self.composer.read(cx).has_focus(window, cx),
            Some(Tab::Changes) => self.changes.read(cx).has_focus(window, cx),
            Some(Tab::Files) => self.files.read(cx).has_focus(window, cx),
            None => false,
        }
    }

    /// The key that closes takes the panel when the person is in it.
    fn close_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.model.read(cx).desk.kept.panel.tab;
        let less = match tab {
            Some(Tab::Guest) => false,
            Some(Tab::Changes) => self.changes.update(cx, |view, cx| view.close_top(cx)),
            Some(Tab::Files) => self.files.update(cx, |view, cx| view.close_top(window, cx)),
            None => false,
        };
        if let Some(tab) = tab.filter(|_| !less) {
            self.turn_panel(tab, window, cx);
        }
    }

    /// What stands beside the conversation, with the line to drag before it.
    fn panel(
        &mut self,
        window: &mut Window,
        look: Look,
        shift: f32,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, f32)> {
        let model = self.model.read(cx);
        let panel = &model.desk.kept.panel;
        let tab = panel.tab;
        if tab != Some(Tab::Files) {
            // A sound goes on only while its file is on the screen.
            crate::files::hush_all_but(None, cx);
            self.files.update(cx, |files, cx| files.hide(window, cx));
        }
        let tab = tab?;
        let model = self.model.read(cx);
        let panel = &model.desk.kept.panel;
        let available = self.available_room(model, window, look);
        if available < crate::panel::TALK + crate::panel::LEAST {
            self.turn_panel(tab, window, cx);
            self.auto_hidden_sidebar = false;
            self.auto_collapsed_list = false;
            self.auto_hide_suppressed = false;
            return None;
        }
        let cached = |view: gpui::AnyView| view.cached(StyleRefinement::default().size_full());
        let (panel_view, width) = match tab {
            Tab::Guest => {
                let (index, mounted) = self.tabs.shown.as_ref()?;
                let guest = &self.tabs.guests[*index];
                let content = match mounted {
                    Ok(view) => cached(view.clone()).into_any_element(),
                    Err(error) => div()
                        .id("panel-fails")
                        .debug_selector(|| "panel-fails".into())
                        .role(gpui::Role::Status)
                        .aria_label(error.clone())
                        .size_full()
                        .p_3()
                        .text_color(look.bad)
                        .child(error.clone())
                        .into_any_element(),
                };
                (
                    content,
                    panel.guest_width(&guest.id, guest.width, available),
                )
            }
            Tab::Changes => (
                cached(self.changes.clone().into()).into_any_element(),
                panel.width(true, available),
            ),
            // Markdown owns the invalidation of its off-screen paragraphs.
            Tab::Files => (
                cached(self.files.clone().into())
                    .retain_children()
                    .into_any_element(),
                panel.width(model.has_file, available),
            ),
        };
        let width = width.min((available - crate::panel::TALK).max(0.));
        let pull = div()
            .id("pull-panel")
            .debug_selector(|| "pull-panel".into())
            .absolute()
            .left(px(-4.))
            .top_0()
            .bottom_0()
            .w(px(8.))
            .cursor_col_resize()
            .on_drag(Pull, |_, _, _, cx| cx.new(|_| Empty));
        // The resize handle must track the pointer even during the first frame.
        let content = div()
            .debug_selector(|| "panel-content".into())
            .relative()
            .left(px(shift))
            .size_full()
            .when(look.stillglass, |d| {
                d.rounded(px(16.))
                    .overflow_hidden()
                    .bg(gpui::linear_gradient(
                        165.,
                        gpui::linear_color_stop(gpui::rgba(0x151517eb), 0.),
                        gpui::linear_color_stop(gpui::rgba(0x101012f5), 1.),
                    ))
            })
            .child(panel_view);
        let part = div()
            .relative()
            .flex_none()
            .w(px(width))
            .h_full()
            .when(!look.stillglass, |d| {
                d.border_l_1().border_t_1().border_color(look.border)
            })
            .child(content)
            .child(pull);
        Some((part.into_any_element(), width))
    }

    fn retry_button(&self, chat: &str, look: Look, cx: &Context<Self>) -> Option<AnyElement> {
        let model = self.model.read(cx);
        if !model.retry_opening(chat) {
            return None;
        }
        let name = if model.desk.page.chat() == Some(chat) {
            "history-read"
        } else {
            "other-history-read"
        };
        let chat = chat.to_owned();
        Some(
            div()
                .id(name)
                .debug_selector(move || name.into())
                .role(gpui::Role::Button)
                .aria_label(tr::TRY_AGAIN.get())
                .px(px(10.))
                .py(px(6.))
                .rounded(px(7.))
                .bg(look.over)
                .text_size(px(13.))
                .text_color(look.muted)
                .cursor_pointer()
                .hover(|style| style.bg(look.hover))
                .child(tr::TRY_AGAIN.get())
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell
                        .model
                        .update(cx, |model, cx| model.retry_watch(&chat, cx));
                }))
                .into_any_element(),
        )
    }

    fn page(
        &mut self,
        look: Look,
        window: &Window,
        shift: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.model.read(cx).desk.page.terminal().is_some() {
            return div()
                .size_full()
                .children(self.console.clone())
                .into_any_element();
        }
        let feed = self.model.read(cx).here().map(|o| o.feed.clone());
        let filling = feed.as_ref().and_then(|feed| self.opening(feed, cx));
        let model = self.model.read(cx);
        let column = || div().w_full().max_w(px(feed::WIDTH)).px_4();
        if model.desk.page == Page::New {
            let folder = &model.desk.kept.folder;
            let middle = self.middle.clone();
            let title = (!folder.is_empty()).then(|| name(folder));
            let small = |w: gpui::Pixels| w < px(400.);
            let compact = small(middle.get().size.width);
            let height = f32::from(window.viewport_size().height);
            let short = height < 240.;
            let me = cx.weak_entity();
            return div()
                .relative()
                .left(px(shift))
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(22.))
                .pb(px((height - 240.).clamp(0., 90.)))
                .when(!short, |d| d.child(heading(title, compact, look)))
                .when_some(model.desk.start_problem(), |body, problem| {
                    let name = model.desk.agent_here().map_or("", |row| row.name.as_str());
                    let (words, reason) =
                        feed::acts::problem_card(problem, name, feed::now(), true);
                    body.child(
                        column().child(
                            div()
                                .id("start-error")
                                .role(gpui::Role::Status)
                                .aria_label(words.clone())
                                .when_some(reason, |d, why| {
                                    d.aria_description(why.clone()).tooltip(feed::says(why))
                                })
                                .debug_selector(|| "start-error".into())
                                .text_color(look.bad)
                                .text_size(px(SMALL))
                                .max_h(px(100.))
                                .overflow_y_scroll()
                                .child(words),
                        ),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .max_w(px(776.))
                        .px(px(20.))
                        .id("new-draft")
                        .when(short, |d| d.min_h_0().max_h_full().overflow_y_scroll())
                        .relative()
                        .child(
                            canvas(
                                move |bounds, _, cx| {
                                    let previous = middle.replace(bounds);
                                    if small(previous.size.width) != small(bounds.size.width) {
                                        cx.defer(move |cx| {
                                            let _ = me.update(cx, |_, cx| cx.notify());
                                        });
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        )
                        .child(self.composer.clone()),
                )
                .into_any_element();
        }
        let mut retry = model
            .desk
            .page
            .chat()
            .and_then(|chat| self.retry_button(chat, look, cx));
        let middle = match (filling, model.here()) {
            (Some(filling), _) => filling,
            (None, Some(open)) => {
                let empty = open.feed.read(cx).is_empty();
                let words = match model.desk.open().is_some_and(|r| r.reading) {
                    _ if model.in_snapshot() => tr::THIS_SNAPSHOT_HAS_NO_MESSAGES.get(),
                    true => tr::READING_CONVERSATION.get(),
                    false => tr::WRITE_FIRST_MESSAGE.get(),
                };
                match empty {
                    true => blank(words.to_owned(), look),
                    false => {
                        // It draws itself again only for its own changes.
                        let feed = gpui::AnyView::from(open.feed.clone())
                            .cached(StyleRefinement::default().size_full())
                            .retain_children();
                        // One that was waited for does not jump at the eyes.
                        match self.waits {
                            Wait::Long if !cx.reduce_motion() => div()
                                .debug_selector(|| "comes-in".into())
                                .size_full()
                                .child(feed)
                                .with_animation(
                                    ("came", open.feed.entity_id()),
                                    Animation::new(COMES).with_easing(ease_out_quint()),
                                    |d, at| d.opacity(at),
                                )
                                .into_any_element(),
                            _ => feed.into_any_element(),
                        }
                    }
                }
            }
            (None, None) if model.in_snapshot() || model.recovering() => {
                blank(tr::READING_CONVERSATION.get().into(), look)
            }
            (None, None) => match &model.desk.engine {
                Engine::Away(why) => empty(look)
                    .child(crate::words::engine_unavailable("chat-away", why.clone()))
                    .into_any_element(),
                Engine::Connecting => blank(tr::CONNECTING.get().to_owned(), look),
                Engine::Here if retry.is_some() => {
                    empty(look).children(retry.take()).into_any_element()
                }
                // The one before stays for the moment that this one takes.
                Engine::Here => self.previous(),
            },
        };
        div()
            .relative()
            .left(px(shift))
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .children(self.seek.clone().filter(|_| model.seeks.is_some()))
            .children(retry)
            .child(div().flex_1().min_h_0().w_full().child(middle))
            .child(
                if let Some((at, count)) = model.snapshot().filter(|_| model.in_snapshot()) {
                    let badge = format!(
                        "{} · {} · {}",
                        if model.reading_import() {
                            tr::IMPORTED_THREAD.get()
                        } else {
                            tr::KIT_SNAPSHOT.get()
                        },
                        feed::clock(at),
                        tr::READ_ONLY.get()
                    );
                    let all = format!("{} · {}", tr::ALL_SESSIONS.get(), count);
                    column()
                        .py(px(12.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .text_size(px(SMALL))
                        .text_color(look.muted)
                        .debug_selector(|| "kit-snapshot".into())
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .id("snapshot-title")
                                .role(gpui::Role::Status)
                                .aria_label(badge.clone())
                                .tooltip(feed::says(badge.clone()))
                                .child(badge),
                        )
                        .child(
                            div()
                                .id("browse-snapshot")
                                .debug_selector(|| "browse-snapshot".into())
                                .role(gpui::Role::Button)
                                .aria_label(all.clone())
                                .flex()
                                .items_center()
                                .flex_none()
                                .gap(px(6.))
                                .py(px(6.))
                                .px(px(8.))
                                .rounded(px(7.))
                                .cursor_pointer()
                                .hover(|s| s.bg(look.hover))
                                .child(icon("search", 14., look.dim))
                                .child(all)
                                .on_click(cx.listener(|shell, _, window, cx| {
                                    crate::find::open(&shell.model, cx.weak_entity(), window, cx)
                                })),
                        )
                        .into_any_element()
                } else {
                    self.under(
                        column()
                            .when(!thread_tabs::compact_chat(model, window, look), |d| {
                                d.pt(px(10.))
                            })
                            .child(self.composer.clone()),
                        window,
                        model,
                    )
                },
            )
            .into_any_element()
    }

    /// The field at its place under the conversation. That of a thread that was
    /// just begun comes down there from the middle.
    fn under(&self, field: gpui::Div, window: &Window, model: &Model) -> AnyElement {
        let is_its = |chat: &&String| model.desk.page.chat() == Some(chat.as_str());
        let Some(chat) = self.glides.as_ref().filter(is_its) else {
            return field.into_any_element();
        };
        let up = window.viewport_size().height - self.middle.get().bottom();
        field
            .relative()
            .debug_selector(|| "glides".into())
            .with_animation(
                SharedString::from(format!("glide-{chat}")),
                Animation::new(GLIDES).with_easing(ease_out_quint()),
                move |d, at| d.top(-up * (1. - at)),
            )
            .into_any_element()
    }
}

/// Leave the title bar reachable when a wide sidebar is restored on a small screen.
fn list_width(model: &Model, window: &Window, look: Look) -> f32 {
    let inset = if look.stillglass {
        side::GLASS_LEFT
    } else {
        0.
    };
    let panel_reserve = model
        .desk
        .kept
        .panel
        .tab
        .is_some()
.then_some(crate::panel::TALK)
        .unwrap_or(0.);
    let room = f32::from(window.viewport_size().width) - crate::panel::TALK - panel_reserve;
    (side::width(model) + inset).min(room.max(180.))
}

/// The width of the conversation and the panel together.
pub fn room(model: &Model, window: &Window, look: Look) -> f32 {
    let list = match model.desk.list_hidden() || model.desk.drawer.is_some() {
        true => 0.,
        false => list_width(model, window, look),
    };
    f32::from(window.viewport_size().width) - list
}

fn blank(words: String, look: Look) -> AnyElement {
    empty(look)
        .debug_selector(|| format!("blank: {words}"))
        .child(words)
        .into_any_element()
}

fn empty(look: Look) -> gpui::Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.))
        .text_color(look.dim)
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        feed::perf::frame(cx);
        let _cost = feed::perf::sample("shell", cx);
        DRAWN.fetch_add(1, Ordering::Relaxed);
        let reduced = cx.reduce_motion();
        if self.last_motion != Some(reduced) {
            self.last_motion = Some(reduced);
            if std::env::var_os("HERDR_NATIVE_DRAWN").is_some() {
                eprintln!("native reduced motion {reduced}");
            }
        }
        if let Some(begin) = self.begin_frame {
            begin()
        }
        self.fit_list(window, cx);
        let look = Look::of(cx);
        self.apply_window_blur(window, look);
        // At the largest zoom reserve the remaining space for the composer.
        let thread_tabs = (window.viewport_size().height >= px(180.))
            .then(|| self.thread_strip(look, cx))
            .flatten();
        let panel_open = self.model.read(cx).desk.kept.panel.tab.is_some();
        if !panel_open {
            let restore_list = self.auto_collapsed_list
                && self.model.read(cx).desk.kept.list_hidden;
            self.auto_hidden_sidebar = false;
            self.auto_collapsed_list = false;
            self.auto_hide_suppressed = false;
            if restore_list {
                self.model.update(cx, |model, cx| {
                    model.desk.kept.list_hidden = false;
                    model.save(cx);
                    cx.notify();
                });
            }
        }
        let narrow_panel = f32::from(window.viewport_size().width)
            - 180.
            < crate::panel::TALK + crate::panel::LEAST;
        let auto_hide_list = panel_open
            && !self.auto_hidden_sidebar
            && !self.auto_hide_suppressed
            && narrow_panel;
        if auto_hide_list {
            let already_hidden = self.model.read(cx).desk.kept.list_hidden;
            self.auto_hidden_sidebar = true;
            self.auto_collapsed_list = !already_hidden;
            // Keep this layout-only collapse in Shell state. Persisting
            // list_hidden would turn a temporary narrow-window adjustment
            // into a user preference through the panel's delayed save.
            let _ = already_hidden;
        }
        let model = self.model.read(cx);
        let show_list = !model.desk.list_hidden() && !self.auto_hidden_sidebar;
        let start = model.desk.page == Page::New
            && !model.desk.drawer_open()
            && window.viewport_size().width >= px(700.)
            && window.viewport_size().height >= px(400.);
        let show_panel = model.desk.kept.panel.tab.is_some();
        let mut arrive = |id: &'static str, shown| {
            let target = if shown { 18.0_f32 } else { 0.0 };
            gpui_base::motion::transition(
                id,
                target,
                gpui_base::motion::Transition::new(MOVE),
                window,
                cx,
            ) - target
        };
        let left = arrive("native-list", show_list);
        let right = -arrive("native-panel", show_panel);
        let panel = self.panel(window, look, right, cx);
        let width = window.viewport_size().width;
        let available = self.available_room(self.model.read(cx), window, look);
        let left_width = f32::from(width) - available;
        let inset = if look.stillglass {
            side::GLASS_LEFT
        } else {
            0.
        };
        let panel_room = panel
            .as_ref()
            .map_or(0., |(_, width)| width.max(crate::panel::LEAST).min(available));
        let sidebar_limit =
            (f32::from(width) - inset - panel_room - crate::panel::TALK).min(480.);
        let right_width = panel.as_ref().map_or(0., |(_, width)| width.min(available));
        // Keep the outside gutter stable through normal panel transitions.
        // At the drag limit the conversation takes priority over that gutter.
        let spare = (available - right_width - crate::panel::TALK).max(0.);
        let chat_inset = (available - (feed::WIDTH - 8.)).clamp(0., 8.).min(spare);
        // The middle of the free space is offset from the window's centre
        // by half the difference between the two occupied widths.
        let middle = (left_width - right_width) / 2.;
        let manual = self.pulled || self.viewport != width || cx.has_active_drag();
        self.pulled = false;
        self.viewport = width;
        let shift = gpui_base::motion::transition(
            "native-centre",
            middle,
            gpui_base::motion::Transition::new(if manual { Duration::ZERO } else { MOVE }),
            window,
            cx,
        ) - middle;
        let model = self.model.read(cx);
        let drawer = model.desk.drawer_open();
        let chat_open = model.desk.page.chat().is_some();
        let mut list = show_list.then(|| {
            let side = gpui::AnyView::from(self.side.clone())
                .cached(StyleRefinement::default().size_full());
            div()
                .relative()
                .left(px(left))
                .h_full()
                .w(px(list_width(model, window, look)))
                .when(drawer, |d| d.absolute().inset_0().size_full().occlude())
                .flex_none()
                .when(look.stillglass && !drawer, |d| {
                    d.pl(px(side::GLASS_LEFT)).py(px(side::GLASS_TOP))
                })
                .when(!look.stillglass, |d| {
                    d.border_r_1().border_color(look.border)
                })
                .child(side)
        });
        let away = match (&model.desk.engine, model.here()) {
            // The conversation is there to read, but nothing goes to the agent.
            (Engine::Away(why), Some(_)) => Some(why.clone()),
            _ => None,
        };
        let notices = crate::notices::draw(&self.model, window, cx);
        let notice = away
            .filter(|_| notices.is_none())
            .map(|why| crate::words::engine_unavailable("notice-away", why))
            .map(|words| {
                div()
                    .absolute()
                    .top(px(side::BAR + 6.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .max_w(px(520.))
                            .px(px(14.))
                            .py(px(9.))
                            .rounded(px(11.))
                            .border_1()
                            .border_color(look.border)
                            .bg(look.over)
                            .shadow_lg()
                            .text_size(px(SMALL))
                            .child(words),
                    )
            });
        let over = over::draw(&self.model, window.viewport_size().height, cx);
        div()
            .id("desk")
            .map(|root| self.thread_keys(root, cx))
            .relative()
            // Words are selected over the rows of the feed in one go.
            .child(gpui_base::TextSelectionLayer)
            .key_context("Desk")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .bg(if self.blur_applied {
                gpui::rgba(0x000000c7).into()
            } else if start && !look.stillglass {
                look.side
            } else {
                look.back
            })
            .text_color(look.text)
            .text_size(px(TEXT))
            .font_family(sans())
            .on_action(cx.listener(|shell, _: &NewTerminal, _, cx| {
                if shell.model.read(cx).terminal {
                    shell
                        .model
                        .update(cx, |model, cx| model.launch(model.new_shell(), cx));
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|shell, _: &NewThread, _, cx| {
                shell.model.update(cx, |model, cx| model.go(Page::New, cx))
            }))
            .on_action(cx.listener(|shell, _: &CloseTop, window, cx| {
                shell.close_top(ConsoleKey::CloseTab, window, cx)
            }))
            .on_action(
                cx.listener(|shell, key: &ConsoleKey, window, cx| match key {
                    ConsoleKey::ClosePane | ConsoleKey::CloseTab => {
                        shell.close_top(*key, window, cx)
                    }
                    ConsoleKey::Above | ConsoleKey::Below => {
                        if !shell.console_key(*key, window, cx) {
                            shell.step(if *key == ConsoleKey::Above { -1 } else { 1 }, cx);
                        }
                    }
                    ConsoleKey::SplitRight | ConsoleKey::SplitDown => {
                        shell.console_key(*key, window, cx);
                    }
                }),
            )
            .on_action(cx.listener(|shell, _: &TurnChanges, window, cx| {
                shell.turn_panel(Tab::Changes, window, cx);
            }))
            .on_action(cx.listener(|shell, _: &TurnFiles, window, cx| {
                shell.turn_panel(Tab::Files, window, cx);
            }))
            .on_action(cx.listener(|shell, _: &FindFile, window, cx| {
                shell
                    .model
                    .update(cx, |model, cx| model.show_panel(Tab::Files, cx));
                shell.files.update(cx, |files, cx| files.find(window, cx));
            }))
            .on_action(cx.listener(|shell, _: &SaveFile, window, cx| {
                shell.files.update(cx, |files, cx| files.save(window, cx));
            }))
            .on_action(cx.listener(|shell, _: &CommentHere, window, cx| {
                shell
                    .files
                    .update(cx, |files, cx| files.comment(window, cx));
            }))
            .on_action(cx.listener(|shell, _: &CloseThread, _, cx| shell.close(cx)))
            .on_action(cx.listener(|shell, _: &ReopenThread, _, cx| {
                shell.model.update(cx, |model, cx| model.reopen(cx));
            }))
            .on_action(cx.listener(|shell, _: &RenameThread, window, cx| {
                shell.model.update(cx, |model, cx| {
                    if let Some(chat) = model.desk.page.selected().map(str::to_owned) {
                        model.rename(chat, window, cx);
                    }
                });
            }))
            .on_action(cx.listener(|shell, _: &Palette, window, cx| {
                crate::find::palette(&shell.model, &shell.tabs, window, cx);
            }))
            .on_action(cx.listener(|shell, _: &RecallPrompts, window, cx| {
                crate::find::recall(&shell.model, window, cx);
            }))
            .on_action(cx.listener(|shell, _: &ParkDraft, window, cx| {
                shell
                    .composer
                    .update(cx, |composer, cx| composer.park(window, cx));
            }))
            .on_action(cx.listener(|shell, _: &InsertReference, window, cx| {
                shell
                    .composer
                    .update(cx, |composer, cx| composer.references(window, cx));
            }))
            .on_action(cx.listener(|shell, _: &ShareText, window, cx| {
                shell.composer.update(cx, |c, cx| c.share(window, cx));
            }))
            .on_action(cx.listener(|shell, _: &Find, window, cx| {
                crate::find::open(&shell.model, cx.weak_entity(), window, cx);
            }))
            .on_action(cx.listener(|shell, key: &ReadChat, window, cx| {
                let model = shell.model.read(cx);
                let Some(open) = model.here() else {
                    return cx.propagate();
                };
                let feed = open.feed.read(cx);
                let field = shell.composer.read(cx);
                if !model.is_bare()
                    || model.seeks.is_some()
                    || feed.searching_prompts()
                    || feed.enlarged().is_some()
                    || !(shell.focus.is_focused(window)
                        || feed.reading_focus(window)
                        || field.empty_focus(window, cx))
                {
                    return cx.propagate();
                }
                open.feed.clone().update(cx, |feed, cx| match key {
                    ReadChat::First => feed.first(cx),
                    ReadChat::Last => feed.to_end(cx),
                    ReadChat::PageUp => feed.scroll_page(false, cx),
                    ReadChat::PageDown => feed.scroll_page(true, cx),
                });
            }))
            .on_action(cx.listener(|shell, _: &Seek, window, cx| shell.seek(window, cx)))
            .on_action(cx.listener(|shell, _: &Prompts, window, cx| {
                let Some(open) = shell.model.read(cx).here() else {
                    return;
                };
                let feed = open.feed.clone();
                shell.model.update(cx, |model, cx| model.stop_seeking(cx));
                feed.update(cx, |feed, cx| feed.find_prompts(window, cx));
            }))
            .on_action(cx.listener(|shell, _: &RemoteChats, window, cx| {
                crate::remote::chats::open(&shell.model, window, cx);
            }))
            .on_action(cx.listener(|shell, _: &AppSettings, window, cx| {
                crate::tune::open_settings(&shell.model, window, cx);
            }))
            .on_action(cx.listener(|shell, _: &ListKeys, window, cx| {
                let owner = cx.entity();
                over::open(
                    &shell.model,
                    "keys",
                    Place::Top(60.),
                    window,
                    cx,
                    move |_, cx| Sheet::new(owner, cx),
                );
            }))
            .on_action(cx.listener(|_, _: &Measure, _, cx| feed::perf::toggle(cx)))
            .on_action(cx.listener(|shell, _: &NextLook, _, cx| {
                shell.model.update(cx, |model, cx| {
                    model.change_list(
                        |desk| {
                            let shape = &mut desk.kept.list.shape;
                            let all = ready();
                            let at = all.iter().position(|r| r.is(shape));
                            let next = at.map_or(0, |at| (at + 1) % all.len());
                            *shape = all[next].of(*shape);
                        },
                        cx,
                    )
                })
            }))
            .on_modifiers_changed(cx.listener(|shell, event, window, cx| {
                shell.hold(event, window, cx);
            }))
            .on_action(cx.listener(|shell, _: &NextThread, _, cx| shell.step(1, cx)))
            .on_action(cx.listener(|shell, _: &PreviousThread, _, cx| shell.step(-1, cx)))
            .on_action(cx.listener(|shell, _: &NeedsYou, _, cx| {
                shell.model.update(cx, |model, cx| {
                    if let Some(page) = model.desk.needs() {
                        model.go(page, cx);
                    }
                })
            }))
            .on_action(
                cx.listener(|shell, _: &Inbox, _, cx| shell.model.update(cx, side::toggle_inbox)),
            )
            .on_action(cx.listener(|shell, _: &ResumeInterrupted, window, cx| {
                crate::model::resume::open(&shell.model, window, cx)
            }))
            .on_action(
                cx.listener(|shell, _: &ToggleList, window, cx| {
                    let narrow_panel = f32::from(window.viewport_size().width)
                        - 180.
                        < crate::panel::TALK + crate::panel::LEAST;
                    if narrow_panel {
                        if let Some(tab) = shell.model.read(cx).desk.kept.panel.tab {
                            shell.turn_panel(tab, window, cx);
                        }
                    }
                    let was_auto_hidden = shell.auto_hidden_sidebar;
                    if was_auto_hidden {
                        shell.auto_hide_suppressed = true;
                        // A deliberate toggle supersedes the temporary auto-collapse.
                        shell.auto_collapsed_list = false;
                        shell.auto_hidden_sidebar = false;
                    }
                    let already_hidden = shell.model.read(cx).desk.list_hidden();
                    if !was_auto_hidden || already_hidden {
                        shell.model.update(cx, side::hide_list);
                    }
                }),
            )
            .on_action(cx.listener(|shell, _: &ToField, _, cx| {
                shell.model.update(cx, |_, cx| cx.emit(Happened::Field))
            }))
            .on_action(cx.listener(|shell, _: &StopTurn, window, cx| shell.escape(window, cx)))
            .on_action(cx.listener(|shell, _: &StopAgent, _, cx| {
                if shell.model.read(cx).is_bare() && !shell.model.read(cx).desk.drawer_open() {
                    shell.model.update(cx, |model, cx| model.stop(cx));
                }
            }))
            .on_action(cx.listener(|shell, nth: &Nth, _, cx| {
                shell.model.update(cx, |model, cx| {
                    if let Some(page) = model.desk.at(nth.0 - 1) {
                        model.go(page, cx);
                    }
                })
            }))
            // Letters typed over the conversation are meant for the field.
            .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                let keys = &event.keystroke;
                let letter = keys
                    .key_char
                    .as_deref()
                    .filter(|c| !c.chars().any(char::is_control));
                let plain =
                    !keys.modifiers.platform && !keys.modifiers.control && !keys.modifiers.function;
                let seeks = shell
                    .seek
                    .as_ref()
                    .is_some_and(|s| s.read(cx).is_focused(window, cx))
                    || shell
                        .model
                        .read(cx)
                        .here()
                        .is_some_and(|o| o.feed.read(cx).searching_prompts());
                let writes = match shell.model.read(cx).desk.kept.panel.tab {
                    Some(Tab::Guest) => !shell.composer.read(cx).has_focus(window, cx),
                    Some(Tab::Changes) => shell.changes.read(cx).writes(window, cx),
                    Some(Tab::Files) => shell.files.read(cx).has_focus(window, cx),
                    None => false,
                };
                let free = shell.model.read(cx).desk.page.terminal().is_none()
                    && !shell.model.read(cx).desk.drawer_open()
                    && plain
                    && !seeks
                    && !writes
                    && !shell.composer.read(cx).in_time_field(window, cx)
                    && !shell.composer.read(cx).in_goal_field(window, cx)
                    && shell.model.read(cx).is_bare();
                if let Some(letter) = letter.filter(|_| free) {
                    let letter = letter.to_owned();
                    shell
                        .composer
                        .update(cx, |composer, cx| composer.type_in(&letter, window, cx));
                    cx.stop_propagation();
                }
            }))
            .on_drop(cx.listener(|shell, paths: &ExternalPaths, _, cx| {
                if shell.model.read(cx).desk.page.terminal().is_some()
                    || shell.model.read(cx).desk.drawer_open()
                {
                    return cx.propagate();
                }
                shell
                    .composer
                    .update(cx, |composer, cx| composer.attach(paths.paths(), cx))
            }))
            .children(if drawer { None } else { list.take() })
            .on_action(cx.listener(|shell, action: &Zoom, window, cx| {
                let level = if action.0 == 0 {
                    1.0
                } else {
                    ((window.content_zoom() * 10.).round() + action.0 as f32).clamp(5., 30.) / 10.
                };
                if level != window.content_zoom() {
                    window.set_content_zoom(level, cx);
                    shell
                        .model
                        .update(cx, |_, cx| cx.emit(Happened::Zoom(level)));
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|shell, action: &crate::Visit, window, cx| {
                if action.0 == "terminal"
                    && shell.guest_visible("terminal", cx)
                    && shell.composer.read(cx).has_focus(window, cx)
                {
                    shell
                        .model
                        .update(cx, |_, cx| cx.emit(Happened::FocusTerminal));
                } else {
                    shell.visit(&action.0, window, cx)
                }
            }))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.top(window, look, cx))
                    .child(
                        div()
                            .debug_selector(|| "workspace-body".into())
                            .when(look.stillglass, |d| {
                                let right = spare.min(14.);
                                d.mt(px(4.))
                                    .mr(px(right))
                                    .mb(px(12.))
                                    .when(!show_list, |d| d.ml(px((spare - right).clamp(0., 14.))))
                                    .rounded(px(11.))
                                    .overflow_hidden()
                                    .bg(look.back)
                            })
                            .when(start && !look.stillglass, |d| d.mr(px(8.)).mb(px(8.)))
                            .when(start && !look.stillglass, |d| {
                                d.rounded(px(10.)).bg(look.back)
                            })
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .on_drag_move(cx.listener(
                                |shell, event: &DragMoveEvent<Pull>, window, cx| {
                                    shell.pulled = true;
                                    // The panel ends inside the Stillglass frame.
                                    let end = event.bounds.right();
                                    let wide = f32::from(end - event.event.position.x).round();
                                    shell.model.update(cx, |model, cx| {
                                        let most =
                                            shell.available_room(model, window, Look::of(cx)) - crate::panel::TALK;
                                        let wide = wide.min(most).max(crate::panel::LEAST);
                                        let files = model.desk.kept.panel.tab == Some(Tab::Files);
                                        if model.desk.kept.panel.tab == Some(Tab::Guest)
                                            && let Some((i, _)) = &shell.tabs.shown
                                        {
                                            let id = shell.tabs.guests[*i].id.clone();
                                            model.fit_panel(
                                                |p| {
                                                    p.widths.insert(id, wide);
                                                },
                                                cx,
                                            );
                                            return;
                                        }
                                        let names = files && !model.has_file;
                                        model.fit_panel(
                                            |p| match names {
                                                true => p.names = wide,
                                                false => {
                                                    p.code = wide;
                                                    p.code_dragged = true;
                                                }
                                            },
                                            cx,
                                        );
                                    });
                                },
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .when(shift != 0., |d| d.overflow_hidden())
                                    .flex_col()
                                    .children(thread_tabs)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_1()
                                            .min_h_0()
                                            .w_full()
                                            .when(chat_open && !look.stillglass, |d| {
                                                d.pr(px(chat_inset))
                                            })
                                            .child(self.page(look, window, shift, cx)),
                                    ),
                            )
                            .children(panel.map(|(view, _)| view)),
                    )
                    .children(notice),
            )
            .children(list)
            .when(show_list && !drawer && sidebar_limit > 220., |d| {
                d.child(
                    div()
                        .id("pull-sidebar")
                        .debug_selector(|| "pull-sidebar".into())
                        .absolute()
                        .left(px(left_width + left - 4.))
                        .top(px(side::BAR))
                        .bottom_0()
                        .w(px(8.))
                        .cursor_col_resize()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |shell, event: &gpui::MouseDownEvent, _, _| {
                                let current = (left_width - inset).clamp(180., 600.);
                                let lower = current.min(220.);
                                let upper = sidebar_limit.max(current).min(600.);
                                shell.sidebar_grab =
                                    f32::from(event.position.x) - left_width - left;
                                shell.sidebar_bounds = Some((lower, upper));
                            }),
                        )
                        .on_drag(PullSidebar, |_, _, _, cx| cx.new(|_| Empty))
                        .on_drag_move(cx.listener(
                            move |shell, event: &DragMoveEvent<PullSidebar>, _, cx| {
                                let (lower, upper) = shell.sidebar_bounds.unwrap_or_else(|| {
                                    let current = (left_width - inset).clamp(180., 600.);
                                    (current.min(220.), sidebar_limit.max(current).min(600.))
                                });
                                let width = (f32::from(event.event.position.x)
                                    - inset
                                    - shell.sidebar_grab)
                                    .round()
                                    .clamp(lower, upper);
                                shell.pulled = true;
                                shell.model.update(cx, |model, cx| {
                                    if model.desk.kept.sidebar != Some(width) {
                                        model.desk.kept.sidebar = Some(width);
                                        model.save(cx);
                                        cx.notify();
                                    }
                                });
                            },
                        )),
                )
            })
            .children(crate::menu::draw("feed", &self.model, cx))
            .children(crate::menu::draw("link", &self.model, cx))
            .children(crate::menu::draw("found", &self.model, cx))
            .children(crate::menu::draw("give", &self.model, cx))
            .children(over)
            .children(notices)
    }
}
