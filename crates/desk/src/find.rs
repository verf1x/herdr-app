//! The search for a thread or a project: all conversations of this computer,
//! whoever began them. Look locally as the person types, then ask the engine.

mod messages;
mod references;

pub(super) use references::open as references;

use crate::desk::{Engine, Mark, Page, mark};
use crate::model::Model;
use crate::over::{self, Place};
use crate::projects::Project;
use crate::shell::Shell;
use crate::side::sign;
use crate::words::{ago, called, in_program, name};
use feed::icons::{icon, spinner};
use feed::lang::book as tr;
use feed::look::{Look, SMALL, TEXT};
use feed::now;
use gpui::prelude::*;
use gpui::{App, Context, Entity, Focusable, KeyBinding, ScrollHandle, Window, actions, div, px};
use gpui_base::input::{Input, InputEvent, InputState};
use std::borrow::Cow;
use std::time::Duration;
use talk::{Past, Sought, Time, Title};

actions!(find, [Up, Down, Take]);

/// Projects over the threads.
const PROJECTS: usize = 5;
const THREADS: usize = 60;
const TOP: f32 = 90.;
const WIDTH: f32 = 560.;
const HEIGHT: f32 = 394.;

pub fn keys(cx: &mut App) {
    // Before the field, which has the same keys for its cursor.
    cx.bind_keys([
        KeyBinding::new("up", Up, Some("Find > Input")),
        KeyBinding::new("down", Down, Some("Find > Input")),
        KeyBinding::new("enter", Take, Some("Find > Input")),
    ]);
}

pub fn open(
    model: &Entity<Model>,
    shell: gpui::WeakEntity<Shell>,
    window: &mut Window,
    cx: &mut App,
) {
    let of = model.clone();
    over::open(model, "find", Place::Top(TOP), window, cx, |window, cx| {
        Find::new(of, Source::Threads(shell), window, cx)
    });
}

pub(super) fn recall(model: &Entity<Model>, window: &mut Window, cx: &mut App) {
    messages::open(model, window, cx);
}

struct Entry {
    en: Cow<'static, str>,
    ru: Cow<'static, str>,
    words: String,
    key: String,
    action: Box<dyn gpui::Action>,
}

/// Commands are local. Typing here never asks the engine for old sessions.
pub(super) fn palette(
    model: &Entity<Model>,
    tabs: &crate::guest::Tabs,
    window: &mut Window,
    cx: &mut App,
) {
    let mut entries: Vec<_> = crate::keys::commands()
        .into_iter()
        .filter(|command| !matches!(command.id, "palette" | "above" | "below"))
        .filter(|command| match command.id {
            "resume-interrupted" => model.read(cx).has_interruptions(),
            "share-text" => model.read(cx).can_insert() || model.read(cx).has_receipts(),
            "recall-prompts" | "insert-reference" => model.read(cx).can_insert(),
            _ => true,
        })
        .filter(|command| {
            !matches!(command.id, "split-right" | "split-down" | "end-pane")
                || model.read(cx).desk.page.terminal().is_some()
        })
        .filter_map(|command| {
            let title = if command.id == "park-draft" {
                model.read(cx).park_label()?
            } else {
                crate::keys::titles(command.id)?
            };
            Some(Entry {
                en: title.en.into(),
                ru: title.ru.into(),
                words: format!("{} {} {}", title.en, title.ru, command.id),
                key: crate::keys::hint(command.id),
                action: command.act,
            })
        })
        .collect();
    for tab in &tabs.guests {
        if tab.id == "terminal" {
            continue;
        }
        let en = tab.label_in("en");
        let ru = tab.label_in("ru");
        entries.push(Entry {
            en: en.to_owned().into(),
            ru: ru.to_owned().into(),
            words: format!("{} {} {} {} {}", tab.name, tab.id, tab.title, en, ru),
            key: tabs
                .shortcuts
                .get(&tab.id)
                .and_then(|keys| keys.first())
                .cloned()
                .unwrap_or_default(),
            action: Box::new(crate::Visit(tab.id.clone())),
        });
    }
    let of = model.clone();
    over::open(
        model,
        "palette",
        Place::Top(TOP),
        window,
        cx,
        move |window, cx| Find::new(of, Source::Commands(entries), window, cx),
    );
}

/// A line of what was found.
enum Found {
    Command(usize),
    Reference(usize),
    Message(usize, talk::recall::Key),
    Project(Project),
    Terminal(String, String, String),
    Split(crate::SplitPane),
    Panel(String, String),
    /// With the mark of its thread, when it is open here.
    Thread(Past, Option<Mark>),
}

#[derive(Clone, PartialEq)]
enum Target {
    Command(usize),
    Reference(usize),
    Message(talk::recall::Key),
    Project(String),
    Terminal(String),
    Split(gpui::EntityId),
    Panel(String),
    Chat(String),
    Session(String, String),
}

impl Found {
    fn matches(&self, target: &Target) -> bool {
        match (self, target) {
            (Self::Command(i), Target::Command(j)) => i == j,
            (Self::Reference(i), Target::Reference(j)) => i == j,
            (Self::Message(_, key), Target::Message(other)) => key == other,
            (Self::Project(p), Target::Project(path)) => &p.path == path,
            (Self::Terminal(id, _, _), Target::Terminal(other)) => id == other,
            (Self::Split(pane), Target::Split(other)) => pane.view == *other,
            (Self::Panel(id, _), Target::Panel(other)) => id == other,
            (Self::Thread(p, _), Target::Chat(chat)) => p.chat.as_ref() == Some(chat),
            (Self::Thread(p, _), Target::Session(agent, session)) => {
                &p.agent == agent && &p.session == session
            }
            _ => false,
        }
    }

    fn target(&self) -> Target {
        match self {
            Self::Command(n) => Target::Command(*n),
            Self::Reference(n) => Target::Reference(*n),
            Self::Message(_, key) => Target::Message(key.clone()),
            Self::Project(p) => Target::Project(p.path.clone()),
            Self::Terminal(id, _, _) => Target::Terminal(id.clone()),
            Self::Split(pane) => Target::Split(pane.view),
            Self::Panel(id, _) => Target::Panel(id.clone()),
            Self::Thread(p, _) => match &p.chat {
                Some(id) => Target::Chat(id.clone()),
                None => Target::Session(p.agent.clone(), p.session.clone()),
            },
        }
    }
}

enum Source {
    Threads(gpui::WeakEntity<Shell>),
    Commands(Vec<Entry>),
    References(Box<references::References>),
    Messages(Box<messages::Messages>),
}

pub struct Find {
    picked: Option<Target>,
    shown_split: Option<gpui::EntityId>,
    source: Source,
    model: Entity<Model>,
    field: Entity<InputState>,
    at: usize,
    scroll: ScrollHandle,
    room: Option<gpui::Size<gpui::Pixels>>,
    search: Option<gpui::Task<()>>,
}

impl Find {
    fn new(
        model: Entity<Model>,
        source: Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let words = match &source {
            Source::Commands(_) => tr::FIND_COMMAND,
            Source::References(_) => tr::INSERT_REFERENCE,
            Source::Threads(_) => tr::FIND_IN_WINDOW,
            Source::Messages(_) => tr::SEARCH_ALL_YOUR_MESSAGES,
        };
        let field = crate::words::search_field(&model, words, window, cx);
        field.focus_handle(cx).focus(window, cx);
        cx.subscribe(&field, |find: &mut Self, _, event, cx| {
            if let InputEvent::Change = event {
                find.at = 0;
                find.picked = None;
                find.shown_split = None;
                find.scroll.scroll_to_item(0);
                find.ask(cx);
                cx.notify();
            }
        })
        .detach();
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        let mut find = Self {
            picked: None,
            shown_split: None,
            source,
            model,
            field,
            at: 0,
            scroll: ScrollHandle::new(),
            room: None,
            search: None,
        };
        find.ask(cx);
        find
    }

    fn words(&self, cx: &App) -> String {
        self.field.read(cx).value().trim().to_owned()
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        if matches!(self.source, Source::Messages(_)) {
            return self.ask_messages(cx);
        }
        if matches!(self.source, Source::Commands(_) | Source::References(_))
            || self.model.read(cx).snapshot().is_some()
        {
            return;
        }
        // Dropping the task cancels both the pending search and its refreshes.
        self.search = None;
        let words = self.words(cx);
        let recent = words.is_empty();
        let deep = words.chars().nth(1).is_some();
        self.model.update(cx, |model, _| {
            model.seek_past(&words, recent || deep);
            if recent {
                model.ask(talk::wire::Request::Past {
                    words: String::new(),
                });
            }
        });
        if !recent && !deep {
            return;
        }
        self.search = Some(cx.spawn(async move |view, cx| {
            let mut first = deep;
            loop {
                let delay = if first { 220 } else { 2500 };
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
                if view
                    .update(cx, |v, cx| {
                        let m = v.model.read(cx);
                        if first || (m.front && matches!(m.desk.engine, Engine::Here)) {
                            m.ask(talk::wire::Request::Past {
                                words: words.clone(),
                            });
                        }
                    })
                    .is_err()
                {
                    break;
                }
                first = false;
            }
        }));
    }

    /// Keep local destinations above recent and remote conversations.
    fn found(&self, cx: &App) -> Vec<Found> {
        let words = self.words(cx);
        let sought = Sought::new(&words);
        if let Source::Messages(state) = &self.source {
            return state.rows();
        }
        if let Source::References(state) = &self.source {
            return state.rows(&sought);
        }
        if let Source::Commands(entries) = &self.source {
            return entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| sought.in_any(&[&entry.words, &entry.key]))
                .map(|(index, _)| Found::Command(index))
                .collect();
        }
        let model = self.model.read(cx);
        let desk = &model.desk;
        let projects = match words.is_empty() {
            true => vec![],
            false => desk.projects(),
        };
        let projects = projects.into_iter();
        let projects = projects.filter(|p| sought.in_any(&[&p.name]));
        let projects = projects.take(PROJECTS).map(Found::Project);
        let terminals: Vec<_> = desk
            .consoles
            .iter()
            .filter(|_| !words.is_empty())
            .filter_map(|row| {
                let title = desk.console_title(row);
                sought
                    .in_any(&[&title, &row.folder])
                    .then_some((row, title))
            })
            .collect();
        let threads = threads(model, &sought).into_iter().filter_map(|past| {
            let console = desk
                .consoles
                .iter()
                .find(|r| r.agent == past.agent && r.session.as_deref() == Some(&past.session));
            if let Some(row) = console
                && terminals
                    .iter()
                    .any(|(terminal, _)| terminal.chat == row.chat)
            {
                return None;
            }
            let row = console.or_else(|| past.chat.as_ref().and_then(|c| desk.row(c)));
            let mark = match row {
                Some(row) => mark(row),
                None if past.live.as_ref().is_some_and(|live| live.busy) => Some(Mark::Works),
                None => None,
            };
            Some(Found::Thread(past, mark))
        });
        let panels = match &self.source {
            Source::Threads(shell) if !words.is_empty() => shell.upgrade(),
            _ => None,
        };
        let mut splits = panels
            .as_ref()
            .and_then(|shell| shell.read(cx).split_search.as_ref())
            .map(|search| search(cx))
            .unwrap_or_default();
        splits.retain(|pane| sought.in_any(&[&pane.title, &pane.folder]));
        let pages: std::collections::BTreeSet<_> =
            splits.iter().map(|pane| pane.page.clone()).collect();
        let panels = panels.iter().flat_map(|shell| {
            shell.read(cx).tabs.guests.iter().filter_map(|guest| {
                let title = guest.label();
                sought
                    .in_any(&[&title, &guest.id])
                    .then(|| Found::Panel(guest.id.clone(), title))
            })
        });
        projects
            .chain(panels)
            .chain(terminals.iter().filter_map(|(row, title)| {
                // A matching pane already leads to this page.
                if pages.contains(&row.chat) {
                    return None;
                }
                Some(Found::Terminal(row.chat.clone(), title.clone(), row.folder.clone()))
            }))
            .chain(splits.into_iter().map(Found::Split))
            .chain(threads)
            .collect()
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let rows = self.found(cx);
        let count = rows.len() as isize;
        if count > 0 {
            self.at = (self.at as isize + by).rem_euclid(count) as usize;
            self.picked = Some(rows[self.at].target());
            self.scroll.scroll_to_item(self.at);
            cx.notify();
        }
    }

    fn take(&mut self, target: Option<Target>, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.found(cx);
        let Some(found) = rows
            .into_iter()
            .find(|r| target.as_ref().is_none_or(|t| r.matches(t)))
        else {
            // The chosen session disappeared between rendering and Enter.
            self.picked = None;
            self.at = 0;
            cx.notify();
            return;
        };
        match found {
            Found::Message(_, key) => self.insert(key, cx),
            Found::Reference(n) => self.reference(n, window, cx),
            Found::Command(n) => {
                over::close(&self.model, window, cx);
                if let Source::Commands(entries) = &self.source
                    && let Some(entry) = entries.get(n)
                {
                    window.dispatch_action(entry.action.boxed_clone(), cx);
                }
            }
            Found::Project(project) => {
                over::close(&self.model, window, cx);
                self.model.update(cx, |model, cx| {
                    model.choose_project(project.path, cx);
                    model.go(Page::New, cx);
                });
            }
            Found::Panel(id, _) => {
                over::close(&self.model, window, cx);
                if let Source::Threads(shell) = &self.source {
                    let _ = shell.update(cx, |shell, cx| {
                        if !shell.guest_visible(&id, cx) {
                            shell.visit(&id, window, cx);
                        }
                    });
                }
            }
            Found::Split(pane) => {
                over::close(&self.model, window, cx);
                (pane.select)(cx);
                self.model.update(cx, |m, cx| m.visit_console(&pane.page, cx));
            }
            Found::Terminal(id, _, _) => {
                over::close(&self.model, window, cx);
                self.model.update(cx, |model, cx| model.visit_console(&id, cx));
            }
            Found::Thread(past, _) => {
                over::close(&self.model, window, cx);
                self.model.update(cx, |model, cx| model.open_past(past, cx));
            }
        }
    }

    fn line(
        &self,
        n: usize,
        found: &Found,
        now: Time,
        look: Look,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (glyph, title, about, mark) = match found {
            Found::Reference(n) => {
                let Source::References(state) = &self.source else {
                    unreachable!()
                };
                state.line(*n, look)
            }
            Found::Message(n, _) => {
                let Source::Messages(state) = &self.source else {
                    unreachable!()
                };
                state.line(*n, now, look)
            }
            Found::Command(n) => {
                let Source::Commands(entries) = &self.source else {
                    unreachable!()
                };
                let entry = &entries[*n];
                (
                    icon("sliders-horizontal", 14., look.dim).into_any_element(),
                    if feed::lang::is_russian() {
                        &entry.ru
                    } else {
                        &entry.en
                    }
                    .to_string(),
                    entry.key.clone(),
                    None,
                )
            }
            Found::Project(p) => {
                let hint = p.hint.as_ref().map(|h| format!("{h} · "));
                let words = tr::NEW_THREAD_IN_PROJECT.get();
                let about = hint.unwrap_or_default() + words;
                (
                    icon("folder", 14., look.muted).into_any_element(),
                    p.name.clone(),
                    about,
                    None,
                )
            }
            Found::Panel(_, title) => (
                icon("sliders-horizontal", 14., look.dim).into_any_element(),
                title.clone(),
                String::new(),
                None,
            ),
            Found::Split(pane) => {
                // A split has no separate desk row, but its page row carries
                // the shared chat state (working, blocked, unread, or done).
                // Keep that indicator visible instead of dropping it for
                // every split result.
                let mark = self
                    .model
                    .read(cx)
                    .desk
                    .consoles
                    .iter()
                    .find(|row| row.chat == pane.page)
                    .and_then(mark);
                (
                    icon("terminal", 14., look.dim).into_any_element(),
                    pane.title.clone(),
                    pane.folder.clone(),
                    mark,
                )
            }
            Found::Terminal(id, title, folder) => (
                icon("terminal", 14., look.dim).into_any_element(),
                title.clone(),
                folder.clone(),
                self.model
                    .read(cx)
                    .desk
                    .consoles
                    .iter()
                    .find(|row| &row.chat == id)
                    .and_then(mark),
            ),
            Found::Thread(past, mark) => {
                let live = if past.chat.as_deref().is_some_and(talk::snapshot::is_view) {
                    Some(tr::SNAPSHOT.get().to_owned())
                } else {
                    past.live.as_ref().map(|live| in_program(&live.app))
                };
                let parts = [
                    live,
                    Some(name(&past.project).to_owned()),
                    Some(ago(past.updated, now)),
                ];
                let about: Vec<String> = parts.into_iter().flatten().collect();
                let title = match past.title.is_empty() {
                    true => called(&Title::None),
                    false => talk::one_line(&past.title),
                };
                let glyph =
                    feed::icons::glyph(feed::icons::agent_mark(&past.agent), 14., look.dim, look);
                (glyph, title, about.join(" · "), *mark)
            }
        };
        let description = match found {
            Found::Thread(past, _) => {
                let desk = &self.model.read(cx).desk;
                let agent = desk.agent(&past.agent).map_or(&past.agent, |row| &row.name);
                format!("{agent} · {about}")
            }
            _ => about.clone(),
        };
        let target = found.target();
        let other = target.clone();
        div()
            .id(("found", n))
            .debug_selector(|| format!("found-{n}"))
            .role(gpui::Role::ListItem)
            .aria_label(title.clone())
            .aria_description(description)
            .aria_selected(n == self.at)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(9.))
            .h(px(34.))
            .px(px(9.))
            .rounded(px(7.))
            .cursor_pointer()
            .when(n == self.at, |d| d.bg(look.selected))
            .hover(|s| s.bg(look.hover))
            .child(glyph)
            .child(
                div()
                    .debug_selector(|| format!("found-title-{n}"))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(title),
            )
            .child(
                div()
                    .flex_none()
                    .max_w(gpui::relative(0.44))
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(look.dim)
                    .child(about),
            )
            .children(mark.map(|m| sign(m, 14., look)))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |find, event: &gpui::MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    let model = find.model.read(cx);
                    let lines = match find.found(cx).into_iter().find(|r| r.matches(&other)) {
                        Some(Found::Thread(past, _)) => actions_for(model, &past),
                        Some(Found::Terminal(id, ..)) => crate::side::console_actions(model, &id),
                        Some(Found::Split(pane)) => {
                            crate::side::console_actions_at(model, &pane.page, Some(&pane.folder))
                        }
                        _ => return,
                    };
                    if !lines.is_empty() {
                        crate::menu::open(
                            &find.model,
                            "found",
                            move |_, _| lines.clone().into(),
                            Some(event.position),
                            window,
                            cx,
                        )
                    }
                }),
            )
            .on_click(
                cx.listener(move |find, _, window, cx| find.take(Some(target.clone()), window, cx)),
            )
    }
}

fn actions_for(model: &Model, past: &Past) -> Vec<crate::menu::Line> {
    use crate::menu::{Do, Line};
    if let Some(row) = model
        .desk
        .consoles
        .iter()
        .find(|r| r.agent == past.agent && r.session.as_deref() == Some(&past.session))
    {
        return crate::side::console_actions(model, &row.chat);
    }
    if let Some(chat) = &past.chat
        && model.desk.row(chat).is_some()
    {
        return crate::side::thread_actions(model, chat);
    }
    if past.session.is_empty() || past.chat.as_deref().is_some_and(talk::snapshot::is_view) {
        return vec![];
    }
    let mut lines = vec![
        Line::pick(tr::PIN.get(), false, Do::PinPast(Box::new(past.clone()))).with("pin"),
        Line::pick(
            tr::RENAME.get(),
            false,
            Do::RenamePast(Box::new(past.clone())),
        )
        .with("pencil"),
    ];
    if model.terminal && std::path::Path::new(&past.folder).is_absolute() {
        lines.push(
            Line::pick(
                tr::TERMINAL_IN_THIS_FOLDER.get(),
                false,
                Do::Launch(crate::Launch::In(past.folder.clone().into())),
            )
            .with("terminal"),
        );
    }
    lines.push(
        Line::pick(
            tr::COPY_PATH.get(),
            false,
            Do::Clipboard(past.folder.clone()),
        )
        .with("copy"),
    );
    lines.push(
        Line::pick(
            tr::COPY_SESSION_ID.get(),
            false,
            Do::Clipboard(past.session.clone()),
        )
        .with("copy"),
    );
    if let Some(chat) = &past.chat {
        lines.push(
            Line::pick(tr::COPY_THREAD_ID.get(), false, Do::Clipboard(chat.clone())).with("copy"),
        );
    }
    lines
}

/// The engine also knows former names and agents. While it searches, use
/// open threads, terminals and the recent sessions from the initial reply.
fn threads(model: &Model, sought: &Sought) -> Vec<Past> {
    let desk = &model.desk;
    let rows = desk
        .rows()
        .iter()
        .filter(|r| !talk::snapshot::is_view(&r.chat))
        .chain(
            desk.consoles
                .iter()
                .filter(|r| r.session.is_some() && model.original_chat(&r.chat).is_none()),
        )
        .chain(model.archived());
    let mut rows: Vec<_> = rows
        .filter(|r| {
            sought.in_any(&[
                &called(&r.title),
                &r.agent,
                r.branch.as_deref().unwrap_or_default(),
                name(&r.project),
                r.session.as_deref().unwrap_or_default(),
                &r.chat,
            ])
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.updated));
    // The local archive has no engine to supply another page. Its oldest
    // entries must remain reachable by scrolling without knowing their names.
    let limit = if model.snapshot().is_some() {
        rows.len()
    } else {
        THREADS
    };
    let mut matches: Vec<Past> = rows
        .into_iter()
        .take(limit)
        .map(|r| Past {
            agent: r.agent.clone(),
            session: r.session.clone().unwrap_or_default(),
            folder: r.folder.clone(),
            project: r.project.clone(),
            title: called(&r.title),
            branch: r.branch.clone(),
            created: r.opened,
            updated: r.updated,
            chat: (!desk.kept.consoles.contains_key(&r.chat)).then(|| r.chat.clone()),
            live: r.live.clone(),
        })
        .collect();
    let history = model.past();
    let found = history.found.as_ref().unwrap_or(&history.recent);
    for p in found {
        let known = matches.iter().any(|m| {
            (p.chat.is_some() && p.chat == m.chat)
                || (!p.session.is_empty() && p.agent == m.agent && p.session == m.session)
        });
        if !known
            && (history.found.is_some()
                || sought.in_any(&[
                    &p.title,
                    &p.agent,
                    p.branch.as_deref().unwrap_or_default(),
                    name(&p.project),
                    &p.session,
                    p.chat.as_deref().unwrap_or_default(),
                ]))
        {
            matches.push(p.clone());
        }
    }
    matches.sort_by_key(|p| std::cmp::Reverse(p.updated));
    matches.truncate(limit);
    matches
}

impl Render for Find {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _cost = feed::perf::sample("search", cx);
        let look = Look::of(cx);
        let room = window.viewport_size();
        let resized = self.room.replace(room) != Some(room);
        let found = self.found(cx);
        // Preserve the implicit Enter target when a live pane disappears
        // between this frame and the next keypress.
        self.shown_split = match found.first() {
            Some(Found::Split(pane)) => Some(pane.view),
            _ => None,
        };
        if let Some(target) = &self.picked {
            let at = found.iter().position(|row| row.matches(target));
            if let Some(at) = at {
                if self.at != at || resized {
                    self.at = at;
                    self.scroll.scroll_to_item(at);
                }
            } else {
                // Invalidate a vanished selection. The next Enter only clears it.
                self.at = 0;
            }
        }
        self.at = self.at.min(found.len().saturating_sub(1));
        let model = self.model.read(cx);
        let away = match &model.desk.engine {
            _ if matches!(self.source, Source::Commands(_) | Source::References(_))
                || model.snapshot().is_some() =>
            {
                None
            }
            Engine::Away(why) => Some(why.clone()),
            _ => None,
        };
        let looking = away.is_none()
            && match &self.source {
                Source::Threads(_) => model.past().looking,
                Source::Messages(state) => state.pending(),
                Source::Commands(_) | Source::References(_) => false,
            };
        let quiet = || {
            div()
                .id("find-status")
                .role(gpui::Role::Status)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(9.))
                .h(px(34.))
                .px(px(9.))
                .text_size(px(SMALL))
                .text_color(look.dim)
        };
        let end = match (looking, away) {
            (true, _) => {
                let words = match &self.source {
                    Source::Messages(_) => tr::LOADING.get(),
                    _ => tr::SEARCHING_OLD_THREADS_TOO.get(),
                };
                Some(
                    quiet()
                        .aria_label(words)
                        .child(spinner(13., look.dim))
                        .child(words),
                )
            }
            (false, Some(why)) => Some(
                quiet()
                    .aria_label(tr::ENGINE_OFFLINE_TIP.get())
                    .aria_description(why.clone())
                    .child(crate::words::engine_unavailable("find-away", why)),
            ),
            (false, None) if matches!(&self.source, Source::Messages(state) if state.failed) => {
                let words = tr::PROMPT_TEXT_UNAVAILABLE.get();
                Some(quiet().aria_label(words).child(words))
            }
            (false, None) if found.is_empty() => {
                let words = tr::NOTHING_FOUND.get();
                Some(quiet().aria_label(words).child(words))
            }
            _ => None,
        };
        let now = now();
        let lines = found.iter().enumerate();
        let lines = lines.map(|(n, f)| self.line(n, f, now, look, cx).into_any_element());
        let lines: Vec<_> = lines.collect();
        div()
            .id("find")
            .key_context("Find")
            .w(px((f32::from(room.width) - 18.).clamp(1., WIDTH)))
            .h(px((f32::from(room.height)
                - over::top(TOP, room.height)
                - 10.)
                .clamp(1., 46. + HEIGHT)))
            .flex()
            .flex_col()
            .text_size(px(13.))
            .on_action(cx.listener(|find, _: &Up, _, cx| find.step(-1, cx)))
            .on_action(cx.listener(|find, _: &Down, _, cx| find.step(1, cx)))
            .on_action(
                cx.listener(|find, _: &Take, window, cx| {
                    let target = find.picked.clone().or_else(|| find.shown_split.map(Target::Split));
                    find.take(target, window, cx)
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .h(px(46.))
                    .px(px(15.))
                    .border_b_1()
                    .border_color(look.border)
                    .text_size(px(TEXT))
                    .child(icon("search", 15., look.dim))
                    .child(div().flex_1().child(Input::new(&self.field))),
            )
            .child(
                div()
                    .id("found")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .p(px(6.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(lines)
                    .children(end),
            )
    }
}
