// Adapted from KirillSachkov/herdr-kit@fceaae27b3f0d7435d512a1f23f1cd91d58eeb40
// (transfer.js, work.js and ru.js, MIT, see licenses/herdr-kit-MIT.txt).

//! The source is captured at the time the chooser opens. The result belongs
//! to that thread even when the person has moved elsewhere.
use crate::{
    Desk, Model, Page, over,
    words::{called, effort},
};
use feed::{
    lang::book as tr,
    look::{Look, SMALL, TEXT},
};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, Focusable, FontWeight, Window, div, px,
};
use gpui_base::input::{Textarea, TextareaState};
use std::collections::BTreeMap;
use talk::{
    Settings,
    kit::{Kit, Mode, Pick},
    wire::{Request, Row, VERSION},
};

pub(crate) const WIDTH: f32 = 560.;
const MODES: [Mode; 5] = [
    Mode::Latest,
    Mode::Full,
    Mode::Ask,
    Mode::Task,
    Mode::Independent,
];
pub fn available(row: &Row) -> bool {
    !talk::snapshot::is_view(&row.chat) && MODES.into_iter().any(|mode| mode.offered(row))
}

pub struct Pending {
    chat: String,
    copy: bool,
    follow: bool,
    at: talk::Time,
}

impl Pending {
    pub fn finish(
        self,
        model: &mut Model,
        result: Result<String, String>,
        cx: &mut Context<Model>,
    ) {
        match result {
            Err(reason) => model.say(reason, cx),
            Ok(words) if self.copy => {
                cx.write_to_clipboard(ClipboardItem::new_string(words));
                model.say(tr::BRIEF_COPIED.get().into(), cx);
            }
            Ok(next) if next.is_empty() => {
                if self.follow && model.desk.page.chat() == Some(&self.chat) {
                    model.waiting_handoff = Some((self.chat, self.at));
                }
                model.say(tr::ASKED_FOR_BRIEF.get().into(), cx)
            }
            Ok(next)
                if self.follow
                    && model.desk.page.chat() == Some(&self.chat)
                    && model.desk.row(&next).is_some() =>
            {
                model.go(Page::Chat(next), cx)
            }
            Ok(_) => model.say(tr::THREAD_STARTED.get().into(), cx),
        }
    }
}

pub(crate) struct Choose {
    model: Entity<Model>,
    chat: String,
    mode: Mode,
    agent: String,
    changes: BTreeMap<String, Settings>,
    branch: Option<feed::Branch>,
    worktree: bool,
    field: Entity<TextareaState>,
}

pub fn open(model: Entity<Model>, chat: String, window: &mut Window, cx: &mut App) {
    show(model, chat, None, None, window, cx)
}

pub(crate) fn show(
    model: Entity<Model>,
    chat: String,
    branch: Option<feed::Branch>,
    preferred: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    window.defer(cx, move |window, cx| {
        let state = model.read(cx);
        if state.transfer.is_some() || state.places.starting() {
            return;
        }
        let Some(row) = state.desk.row(&chat) else {
            return;
        };
        let Some(mode) = MODES
            .into_iter()
            .find(|mode| mode.allowed(row, branch.is_some()))
        else {
            return;
        };
        let preferred = preferred.as_ref().unwrap_or(&row.agent);
        let installed = state.desk.agents.iter().filter(|a| a.installed);
        let Some(agent) = installed
            .min_by_key(|a| &a.agent != preferred)
            .map(|a| a.agent.clone())
        else {
            model.update(cx, |m, cx| m.say(tr::NO_AGENT_INSTALLED.get().into(), cx));
            return;
        };
        let settings = Settings {
            model: row.settings.model.clone(),
            effort: row.settings.effort.clone(),
            ..Default::default()
        };
        let changes = BTreeMap::from([(row.agent.clone(), settings)]);
        over::open(
            &model,
            "assign",
            over::Place::Center,
            window,
            cx,
            |window, cx| {
                let field = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(2, 2)
                        .placeholder(tr::NEXT_INSTRUCTION_OPTIONAL.get())
                });
                field.focus_handle(cx).focus(window, cx);
                cx.observe(&model, |_, _, cx| cx.notify()).detach();
                cx.observe(&field, |_, _, cx| cx.notify()).detach();
                Choose {
                    model: model.clone(),
                    chat,
                    mode,
                    branch,
                    changes,
                    agent,
                    worktree: false,
                    field,
                }
            },
        );
    });
}

fn option(id: String, label: String, on: bool, look: Look) -> gpui::Stateful<gpui::Div> {
    div()
        .id(gpui::SharedString::from(id.clone()))
        .debug_selector(|| id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .flex_none()
        .rounded(px(7.))
        .px(px(10.))
        .py(px(6.))
        .text_size(px(SMALL))
        .cursor_pointer()
        .on_mouse_down(gpui::MouseButton::Left, |_, w, _| w.prevent_default())
        .text_color(if on { look.text } else { look.muted })
        .bg(if on { look.selected } else { look.raised })
        .hover(|s| s.bg(look.hover))
        .child(label)
}

impl Choose {
    pub(crate) fn picked(
        &mut self,
        agent: String,
        changes: BTreeMap<String, Settings>,
        cx: &mut Context<Self>,
    ) {
        self.agent = agent;
        self.changes = changes;
        cx.notify();
    }

    fn pick_agent(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).transfer.is_some() {
            return;
        }
        let menu = crate::give::Give::for_transfer(
            cx.weak_entity(),
            self.agent.clone(),
            self.changes.clone(),
            self.mode == Mode::Ask,
        );
        crate::menu::pick_agent(&self.model, menu, window, cx);
    }

    fn options(&self) -> Option<Box<Pick>> {
        if self.mode == Mode::Ask {
            return None;
        }
        let settings = self.changes.get(&self.agent).cloned().unwrap_or_default();
        let pick = Pick {
            model: settings.model,
            effort: settings.effort,
            speed: settings.speed,
            through: self.branch.as_ref().map(|b| b.through.clone()),
        };
        (pick != Pick::default()).then(|| Box::new(pick))
    }

    fn submit(&mut self, copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.field.read(cx).value().trim().to_owned();
        if self.mode == Mode::Ask && !text.is_empty() {
            return;
        }
        if self.mode.task() && text.is_empty() {
            self.field.focus_handle(cx).focus(window, cx);
            return;
        }
        let sent = self.model.update(cx, |m, cx| {
            if m.transfer.is_some() || m.places.starting() || m.wait_for_engine(cx) {
                return false;
            }
            let Some(row) = m
                .desk
                .row(&self.chat)
                .filter(|r| self.mode.allowed(r, self.branch.is_some()))
            else {
                return false;
            };
            if !m.desk.agent(&self.agent).is_some_and(|a| a.installed) {
                return false;
            }
            let command = Kit::Transfer {
                pick: self.options(),
                agent: self.agent.clone(),
                mode: self.mode,
                text,
                copy,
                worktree: self.worktree && self.mode.task(),
            };
            let request = Request::Kit {
                version: VERSION,
                command,
                caller: Some(self.chat.clone()),
                folder: row.folder.clone(),
            };
            m.waiting_handoff = None;
            m.transfer = Some(Pending {
                at: feed::now(),
                chat: self.chat.clone(),
                copy,
                follow: !self.mode.task(),
            });
            m.ask(request);
            cx.notify();
            true
        });
        if sent && !copy {
            over::close(&self.model, window, cx);
        }
    }
}

impl Render for Choose {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let model = self.model.read(cx);
        let row = model.desk.row(&self.chat);
        let branch = self.branch.is_some();
        let name = row
            .map(|r| {
                let from = model
                    .desk
                    .agent(&r.agent)
                    .map_or(r.agent.as_str(), |a| a.name.as_str());
                format!("{from} · {}", called(&r.title))
            })
            .unwrap_or_default();
        let modes: Vec<_> = MODES
            .into_iter()
            .filter(|mode| row.is_some_and(|r| mode.allowed(r, branch)))
            .collect();
        if !modes.contains(&self.mode)
            && let Some(first) = modes.first()
        {
            self.mode = *first;
        }
        let agent = model
            .desk
            .agent(&self.agent)
            .filter(|a| a.installed)
            .or_else(|| model.desk.agents.iter().find(|a| a.installed));
        if let Some(agent) = agent {
            self.agent.clone_from(&agent.agent);
        }
        let settings = self.changes.get(&self.agent).cloned().unwrap_or_default();
        let mut description = vec![];
        if self.mode != Mode::Ask {
            if let Some(known) = agent.and_then(|a| Desk::known(a, settings.model.as_deref())) {
                description.push(feed::acts::model_label(known));
            } else if let Some(id) = &settings.model {
                description.push(feed::acts::model(id));
            }
            if let Some(value) = &settings.effort {
                description.push(effort(value));
            }
        }
        let description = description.join(" · ");
        let selected = agent.map_or_else(
            || tr::NO_AGENT_INSTALLED.get().to_owned(),
            |a| a.name.clone(),
        );
        let target = format!("{selected} {description}").trim().to_owned();
        let mark = feed::icons::agent_mark(&self.agent);
        let busy = model.transfer.is_some();
        let blank = self.field.read(cx).value().trim().is_empty();
        let hand = !self.mode.task();
        let unavailable =
            model.restarting() || modes.is_empty() || agent.is_none() || (!hand && blank);
        let kind = if branch {
            tr::CONTINUE_IN_NEW_SESSION
        } else {
            tr::NEW_THREAD
        };
        let about = match self.mode {
            Mode::Task => tr::REPLY_WILL_RETURN_TO_THIS_THREAD,
            Mode::Independent => tr::SEPARATE_THREAD_HINT,
            _ if branch => tr::INCLUDES_THIS_MESSAGE,
            _ => tr::HANDOFF_KEEPS_ORIGINAL,
        };
        let heading = match self.mode {
            Mode::Latest => tr::HANDOFF_CONTENTS,
            Mode::Full => tr::ASK_NEXT_AGENT_TO_READ_ENTIRE,
            Mode::Ask if row.is_some_and(|r| r.ended == talk::Ended::Broken) => {
                tr::HANDOFF_AFTER_ERROR
            }
            Mode::Ask => tr::HANDOFF_HINT,
            _ if self.worktree => tr::STARTS_FROM_CURRENT_COMMIT,
            _ => tr::BOTH_AGENTS_SAME_FILES,
        };
        let submit = if busy {
            tr::PLEASE_WAIT
        } else if hand {
            tr::START_SESSION
        } else {
            tr::START_THREAD
        };
        let row = || {
            div()
                .flex()
                .items_center()
                .min_w_0()
                .flex_none()
                .gap(px(6.))
        };
        let hint = |label: tr::Text| {
            div()
                .w_full()
                .whitespace_normal()
                .text_size(px(12.))
                .text_color(look.muted)
                .child(label.get())
        };
        let heading_label =
            |label: tr::Text| div().font_weight(FontWeight::SEMIBOLD).child(label.get());
        let mut kinds: Vec<AnyElement> = vec![];
        let mut choices: Vec<AnyElement> = vec![];
        for mode in modes {
            let label = match mode {
                Mode::Latest => tr::LATEST_STATUS,
                Mode::Full => tr::READ_FULL_HISTORY,
                Mode::Ask => tr::ASK_FOR_BRIEF,
                Mode::Task => tr::GET_REPLY,
                Mode::Independent => tr::INDEPENDENT,
            };
            let key = format!("mode-{mode:?}");
            let entry = option(key, label.get().into(), self.mode == mode, look)
                .when(mode == Mode::Ask && !blank, |d| d.opacity(0.5))
                .on_click(cx.listener(move |v, _, window, cx| {
                    if v.model.read(cx).transfer.is_some()
                        || (mode == Mode::Ask && !v.field.read(cx).value().trim().is_empty())
                    {
                        return;
                    }
                    v.mode = mode;
                    if mode != Mode::Ask {
                        v.field.focus_handle(cx).focus(window, cx);
                    }
                    cx.notify();
                }));
            if mode.task() {
                kinds.push(entry.into_any_element());
            } else {
                if mode == Mode::Latest && !branch {
                    kinds.push(
                        option("mode-Hand".into(), tr::HAND_OFF.get().into(), hand, look)
                            .on_click(cx.listener(|v, _, w, cx| {
                                if v.mode.task() {
                                    v.mode = Mode::Latest;
                                    v.field.focus_handle(cx).focus(w, cx);
                                    cx.notify();
                                }
                            }))
                            .into_any_element(),
                    );
                }
                if hand {
                    choices.push(entry.into_any_element());
                }
            }
        }
        if !hand {
            for (tree, id, label) in [
                (false, "task-folder", tr::CURRENT_FOLDER.get()),
                (true, "task-tree", crate::worktrees::NEW_TREE),
            ] {
                choices.push(
                    option(id.into(), label.into(), tree == self.worktree, look)
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.worktree = tree;
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
        }
        let mut actions = vec![];
        if self.mode.direct() {
            actions.push(
                option(
                    "copy-brief".into(),
                    tr::COPY_BRIEF.get().into(),
                    false,
                    look,
                )
                .on_click(cx.listener(|v, _, w, cx| v.submit(true, w, cx)))
                .into_any_element(),
            );
        }
        let close = |v: &mut Choose,
                     _: &gpui::ClickEvent,
                     w: &mut Window,
                     cx: &mut Context<Choose>| over::close(&v.model, w, cx);
        div()
            .p(px(18.))
            .w(px(WIDTH))
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(TEXT))
            .child(
                row()
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(kind.get()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(look.muted)
                            .child(name),
                    )
                    .child(
                        feed::button("give-close".into(), "x", tr::CLOSE.get(), look)
                            .debug_selector(|| "give-close".into())
                            .on_click(cx.listener(close)),
                    ),
            )
            .when(!branch, |d| d.child(row().children(kinds)))
            .when_some(self.branch.as_ref(), |d, b| {
                let text = if b.excerpt.is_empty() {
                    tr::FILES.get().to_owned()
                } else {
                    b.excerpt.clone()
                };
                d.child(
                    div()
                        .debug_selector(|| format!("branch: {text}"))
                        .bg(look.hover)
                        .rounded(px(7.))
                        .px(px(9.))
                        .py(px(7.))
                        .truncate()
                        .child(text),
                )
            })
            .child(hint(about))
            .child(heading_label(tr::AGENT))
            .child(
                row()
                    .id("give-agents")
                    .debug_selector(|| "give-agents".into())
                    .role(gpui::Role::Button)
                    .aria_label(target.clone())
                    .h(px(38.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .bg(look.hover)
                    .hover(|s| s.bg(look.selected))
                    .cursor_pointer()
                    .on_click(cx.listener(|v, _, w, cx| v.pick_agent(w, cx)))
                    .child(feed::icons::glyph(mark, 16., look.text, look))
                    .child(selected)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(look.muted)
                            .debug_selector(|| format!("destination: {target}"))
                            .child(description),
                    )
                    .when(
                        settings.speed.as_ref().is_some_and(|s| s != "default")
                            && self.mode != Mode::Ask,
                        |d| d.child(feed::icons::icon("bolt", 14., look.asks)),
                    )
                    .child(feed::icons::icon("chevron-down", 12., look.muted)),
            )
            .child(heading_label(if hand { tr::CONTEXT } else { tr::FOLDER }))
            .child(row().children(choices))
            .child(hint(heading))
            .when(self.mode != Mode::Ask, |d| {
                d.child(
                    div()
                        .p(px(9.))
                        .bg(look.back)
                        .rounded(px(8.))
                        .border_1()
                        .border_color(look.border)
                        .child(Textarea::new(&self.field)),
                )
            })
            .child(
                row()
                    .children(actions)
                    .child(div().flex_1())
                    .child(
                        option("give-cancel".into(), tr::CANCEL.get().into(), false, look)
                            .on_click(cx.listener(close)),
                    )
                    .child(
                        option("assign-go".into(), submit.get().into(), true, look)
                            .when(unavailable, |d| d.opacity(0.5))
                            .on_click(cx.listener(|v, _, w, cx| v.submit(false, w, cx))),
                    ),
            )
    }
}
