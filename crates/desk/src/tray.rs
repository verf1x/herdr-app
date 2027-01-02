//! What stands on the message field: the tasks of the agent, its work in the
//! background, the messages that wait.

use crate::card;
use crate::composer::Composer;
use crate::keys::plain;
use crate::words::in_program;
use feed::icons::{icon, spinner};
use feed::lang::{book as tr, running};
use feed::look::{Look, SMALL, mono};
use feed::{acts, button};
use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, div, px};
use talk::*;

/// Lines shown of what a command has printed.
const PRINTED: usize = 14;

fn cap_wait(limit: u16) -> tr::Text {
    if limit == 0 {
        tr::WORK_PAUSE_WAIT
    } else {
        tr::WORK_LIMIT_WAIT
    }
}

pub(crate) fn slot_wait(work: &wire::Work) -> Option<tr::Text> {
    let count = work.turns?;
    (count.active >= usize::from(count.limit) || count.waiting != 0).then(|| cap_wait(count.limit))
}

fn queue_wait(
    engine: &crate::Engine,
    row: &wire::Row,
    head: &Head,
    switching: bool,
) -> Option<&'static str> {
    let reason = if *engine != crate::Engine::Here {
        tr::RECONNECTING
    } else if row.reading {
        tr::READING_CONVERSATION
    } else if row.live.is_some() || row.terminal.is_some() {
        tr::QUEUE_ELSEWHERE
    } else if let Some(ask) = head.asks.first() {
        match ask.what {
            AskWhat::Leave { .. } | AskWhat::Rights { .. } => tr::QUEUE_PERMISSION,
            AskWhat::Plan { .. } => tr::QUEUE_PLAN,
            AskWhat::Questions { .. } => tr::QUEUE_ANSWER,
        }
    } else if let Some(hold) = &head.hold {
        match hold {
            Hold::Compact => tr::COMPACTING_CONTEXT,
            Hold::Retry { .. } => tr::QUEUE_RETRY,
            Hold::Silent => tr::QUEUE_SILENT,
        }
    } else if head.status == Status::Working {
        tr::QUEUE_AFTER_TURN
    } else if head.queue_paused {
        tr::QUEUE_PAUSED
    } else if let Some(cap) = head.waiting_slot {
        cap_wait(cap)
    } else if head.queue.first().is_some_and(|m| m.now) {
        tr::QUEUE_AFTER_MESSAGE
    } else if switching && !head.jobs.is_empty() {
        // A background job doesn't delay a message to the same agent.
        tr::QUEUE_BACKGROUND
    } else {
        return None;
    };
    Some(reason.get())
}

impl Composer {
    pub(crate) fn tasks(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let model = self.model.read(cx);
        let open = model.here()?;
        let head = &open.head;
        let done = head
            .tasks
            .iter()
            .filter(|t| t.state == TaskState::Done)
            .count();
        let rests = head.status == Status::Idle;
        let off = self.tasks_off.as_ref();
        let is_off = off.is_some_and(|o| o.0 == open.chat && o.1 == head.tasks);
        if head.tasks.is_empty() || rests && (is_off || done == head.tasks.len()) {
            return None;
        }
        let hide = rests.then(|| {
            let off = (open.chat.clone(), head.tasks.clone());
            button("tasks-off".into(), "x", tr::HIDE.get(), look)
                .debug_selector(|| "tasks-off".into())
                .on_click(cx.listener(move |composer, _, _, cx| {
                    cx.stop_propagation();
                    composer.tasks_off = Some(off.clone());
                    cx.notify();
                }))
        });
        let now = head.tasks.iter().find(|t| t.state == TaskState::Now);
        let words = format!(
            "{} {done} {} {}",
            tr::TASKS.get(),
            tr::OF.get(),
            head.tasks.len()
        );
        let all = self.tasks_open.then(|| {
            let task = |task: &Task| {
                let mark = match task.state {
                    TaskState::Done => icon("check", 13., look.good).into_any_element(),
                    TaskState::Now => spinner(13., look.works).into_any_element(),
                    TaskState::Todo => div()
                        .size(px(11.))
                        .m(px(1.))
                        .rounded_full()
                        .border_1()
                        .border_color(look.dim)
                        .into_any_element(),
                };
                let color = if task.state == TaskState::Done {
                    look.dim
                } else {
                    look.text
                };
                let words = format!("task: {:?} {}", task.state, task.text);
                div()
                    .debug_selector(|| words)
                    .flex()
                    .items_start()
                    .gap(px(9.))
                    .py(px(3.))
                    .child(div().pt(px(3.)).child(mark))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(color)
                            .child(task.text.clone()),
                    )
            };
            div()
                .id("all-tasks")
                .max_h(px(260.))
                .overflow_y_scroll()
                .px(px(14.))
                .pb(px(9.))
                .children(head.tasks.iter().map(task))
        });
        let told = words.clone();
        let line = div()
            .id("tasks")
            .role(gpui::Role::Button)
            .aria_label(words.clone())
            .aria_expanded(self.tasks_open)
            .debug_selector(|| told)
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(34.))
            .pl(px(12.))
            .pr(px(if hide.is_some() { 6. } else { 12. }))
            .cursor_pointer()
            .child(icon("list-todo", 14., look.muted))
            .child(div().flex_none().child(words))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(look.dim)
                    .children(now.map(|t| t.text.clone())),
            )
            .child(icon(
                if self.tasks_open {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                13.,
                look.dim,
            ))
            .children(hide)
            .on_click(cx.listener(|composer, _, _, cx| {
                composer.tasks_open ^= true;
                cx.notify();
            }));
        Some(div().child(line).children(all).into_any_element())
    }

    /// Work that goes on beside the turn: a line, and the list of it.
    pub(crate) fn jobs(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let model = self.model.read(cx);
        let open = model.here()?;
        let (agents, commands): (Vec<&Job>, Vec<&Job>) = open
            .head
            .jobs
            .iter()
            .filter(|j| j.back)
            .partition(|j| j.agent);
        if agents.is_empty() && commands.is_empty() {
            return None;
        }
        let words = behind(agents.len(), commands.len());
        let told = words.clone();
        let line = div()
            .id("jobs")
            .role(gpui::Role::Button)
            .aria_label(words.clone())
            .aria_expanded(self.jobs_open)
            .debug_selector(|| told)
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(34.))
            .px(px(12.))
            .cursor_pointer()
            .child(spinner(13., look.background_job))
            .child(div().flex_1().min_w_0().truncate().child(words))
            .child(fold(self.jobs_open, look))
            .on_click(cx.listener(|composer, _, _, cx| {
                composer.jobs_open ^= true;
                composer.watch_job(None, cx);
            }));
        let list = self.jobs_open.then(|| {
            // The agent selected for the next turn does not own these jobs.
            let owner = model
                .desk
                .open()
                .and_then(|row| model.desk.agent(&row.agent));
            let can_stop = owner.is_some_and(|a| a.can.stop_job);
            let heads = [
                (tr::SUBAGENTS.get(), agents),
                (tr::COMMANDS.get(), commands),
            ];
            let mut lines = vec![];
            if owner.is_some_and(|a| a.acp.is_some() && !a.can.stop_job) {
                lines.push(
                    div()
                        .px(px(12.))
                        .py(px(4.))
                        .text_size(px(SMALL))
                        .text_color(look.muted)
                        .debug_selector(|| "whole-agent".into())
                        .child(tr::THIS_AGENT_CAN_ONLY_BE_STOPPED.get())
                        .into_any_element(),
                );
            }
            for (head, jobs) in heads {
                if jobs.is_empty() {
                    continue;
                }
                let head = div()
                    .px(px(12.))
                    .pt(px(4.))
                    .pb(px(2.))
                    .text_size(px(11.))
                    .text_color(look.dim)
                    .child(head);
                lines.push(head.into_any_element());
                for job in jobs {
                    lines.push(self.job(job, can_stop, look, cx));
                    if self.job.as_ref() == Some(&job.id) {
                        lines.push(printed(model.printed.as_ref(), &job.id, look));
                    }
                }
            }
            div()
                .id("all-jobs")
                .max_h(px(260.))
                .overflow_y_scroll()
                .pb(px(6.))
                .children(lines)
        });
        Some(div().child(line).children(list).into_any_element())
    }

    fn job(&self, job: &Job, can_stop: bool, look: Look, cx: &Context<Self>) -> AnyElement {
        let stop = can_stop.then(|| {
            let (id, name) = (job.id.clone(), format!("stop: {}", job.title));
            button(
                ElementId::Name(format!("stop-{id}").into()),
                "square",
                tr::STOP_IT.get(),
                look,
            )
            .debug_selector(|| name)
            .on_click(cx.listener(move |composer, _, _, cx| {
                cx.stop_propagation();
                composer
                    .model
                    .update(cx, |model, cx| model.stop_job(id.clone(), cx))
            }))
        });
        let (id, item, agent) = (job.id.clone(), job.item.clone(), job.agent);
        let ms = feed::now().saturating_sub(job.since);
        let name = format!("job: {}", job.title);
        tray_line(look)
            .id(ElementId::Name(format!("job-{id}").into()))
            .role(gpui::Role::Button)
            .aria_label(job.title.clone())
            .aria_expanded(self.job.as_ref() == Some(&id))
            .debug_selector(|| name)
            .cursor_pointer()
            .hover(|s| s.bg(look.hover))
            .child(spinner(13., look.background_job))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(acts::line(&job.title, 120)),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(SMALL))
                    .text_color(look.dim)
                    .child(running(ms)),
            )
            .children(stop)
            .on_click(cx.listener(move |composer, _, _, cx| {
                if agent {
                    // Its row in the conversation tells what it does.
                    composer.jobs_open = false;
                    composer.watch_job(None, cx);
                    let feed = composer.model.read(cx).here().map(|o| o.feed.clone());
                    if let Some(feed) = feed {
                        feed.update(cx, |feed, cx| feed.show_step(&item, cx));
                    }
                } else {
                    let job = (composer.job.as_ref() != Some(&id)).then(|| id.clone());
                    composer.watch_job(job, cx);
                }
            }))
            .into_any_element()
    }

    /// Another program has the conversation: nothing is said into it from here.
    pub(crate) fn elsewhere(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let model = self.model.read(cx);
        let row = model.desk.open().filter(|r| r.status == Status::Idle)?;
        let (live, chat) = (row.live.as_ref()?, row.chat.clone());
        let words = format!(
            "{} {}. {}",
            tr::CONVERSATION_IS_OPEN.get(),
            in_program(&live.app),
            tr::CLOSE_IT_THERE_TO_CONTINUE_HERE.get()
        );
        let can = model.desk.agent_here().is_some_and(|a| a.can.go_back);
        let copy = can.then(|| {
            let copy = tr::CONTINUE_IN_COPY.get();
            card::action("away-copy", copy, false, look).on_click(cx.listener(
                move |composer, _, _, cx| {
                    let model = composer.model.clone();
                    model.update(cx, |model, cx| model.copy(&chat, None, cx));
                },
            ))
        });
        let card = div()
            .debug_selector(|| "away".into())
            .mb(px(8.))
            .px(px(14.))
            .py(px(9.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(12.))
            .border_1()
            .border_color(look.border)
            .bg(look.over)
            .text_size(px(13.))
            .text_color(look.muted)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector({
                        let words = words.clone();
                        move || format!("away: {words}")
                    })
                    .child(words),
            )
            .children(copy);
        Some(card.into_any_element())
    }

    /// What happens to the conversation when the words in the field are sent.
    pub(crate) fn edited(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.model.read(cx).edit()?;
        let words = tr::EDIT_MESSAGE_HINT.get();
        let tip = format!("{}  {}", tr::DONT_EDIT.get(), plain("escape"));
        let off = button("end-edit".into(), "x", &tip, look)
            .debug_selector(|| "end-edit".into())
            .on_click(cx.listener(|composer, _, window, cx| {
                composer.end_edit(window, cx);
                composer.focus(window, cx);
            }));
        let height = self.model.read(cx).notices.edit_height.clone();
        let notices = self.model.read(cx).notice().map(|_| self.model.entity_id());
        let line = Self::note_line(look)
            .on_children_prepainted(move |children, w, cx| {
                if let Some(cancel) = children.last() {
                    let inset = w.viewport_size().height - cancel.top() + px(12.);
                    if height.replace(inset) != inset
                        && let Some(model) = notices
                    {
                        cx.defer(move |cx| cx.notify(model));
                    }
                }
            })
            .id("edit-warning")
            .role(gpui::Role::Status)
            .aria_label(words)
            .child(icon("pencil", 13., look.dim))
            .child(div().flex_1().min_w_0().truncate().child(words))
            .child(off);
        Some(line.into_any_element())
    }

    // Waiting rows follow work.js in KirillSachkov/herdr-kit@5c824a7a03bafb54c3c951a084a7e5d4695fcb77
    // (MIT, see licenses/herdr-kit-MIT.txt).
    pub(crate) fn queue(&self, look: Look, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let model = self.model.read(cx);
        let (Some(open), Some(row)) = (model.here(), model.desk.open()) else {
            return vec![];
        };
        let waits = open.head.queue.iter().filter(|m| !m.now);
        let mut lines: Vec<_> = waits
            .enumerate()
            .map(|(n, message)| {
                let letter = kit::Letter::parse(&message.text);
                let editable = letter.is_none();
                let text = match letter {
                    Some(letter) if !letter.reports.is_empty() => {
                        let names = letter
                            .reports
                            .iter()
                            .map(|r| {
                                let name = tr::QUOTED_TITLE.with(&acts::line(r.title, 48));
                                if r.broken {
                                    format!("{name} ({})", tr::BROKE_OFF.get())
                                } else {
                                    name
                                }
                            })
                            .collect::<Vec<_>>();
                        format!(
                            "{} {}",
                            acts::letter_kind(letter.kind).to_lowercase(),
                            names.join(", ")
                        )
                    }
                    Some(letter) => format!(
                        "{} {} – {}",
                        acts::letter_kind(letter.kind).to_lowercase(),
                        tr::QUOTED_TITLE.with(&acts::line(letter.title, 80)),
                        acts::line(letter.text, 200),
                    ),
                    None if message.text.trim().is_empty() => {
                        format!("{}, {}", tr::FILES_LOWER.get(), message.files.len())
                    }
                    None => acts::line(&message.text, 200),
                };
                let first = if n == 0 {
                    tr::UP_NEXT.get()
                } else {
                    tr::THEN.get()
                };
                let target = row.recipients.get(&message.id).map(|a| a.agent.clone());
                let to = target
                    .as_deref()
                    .map(|id| {
                        let name = model.desk.agent(id).map_or(id, |a| a.name.as_str());
                        tr::QUEUE_FOR.with(name)
                    })
                    .unwrap_or_default();
                let scheduled = open.head.queued_schedule.as_ref() == Some(&message.id);
                let words = if scheduled {
                    format!("{first}{to} · {}: {text}", tr::QUEUED_SCHEDULE.get())
                } else {
                    format!("{first}{to}: {text}")
                };
                let reason = if n == 0 {
                    queue_wait(&model.desk.engine, row, &open.head, target.is_some())
                } else {
                    Some(tr::QUEUE_AFTER_MESSAGE.get())
                };
                let detail = reason.filter(|_| n == 0);
                let tip = if target.is_some()
                    && (open.head.status != Status::Idle || !open.head.jobs.is_empty())
                {
                    tr::SEND_NOW_CURRENT_WORK_STOPS.get().to_owned()
                } else if n == 0 && target.is_none() && model.desk.next_agent().is_none() {
                    crate::keys::MessageKey::Now.tip(model.desk.send_modified(), tr::SEND_NOW.get())
                } else {
                    tr::SEND_NOW.get().to_owned()
                };
                // A press begun before a queue reorder or a change of turn
                // cannot be released on a different message or recipient.
                let key = format!("{}:{}:{}:{target:?}", row.chat, row.turn, message.id);
                let act = |what: &str, mark: &str, tip: &str| {
                    let name = format!("{what}-{n}");
                    button(
                        ElementId::Name(format!("{what}-{key}").into()),
                        mark,
                        tip,
                        look,
                    )
                    .debug_selector(|| name)
                };
                let id = message.id.clone();
                let drop = message.clone();
                tray_line(look)
                    .id(ElementId::Name(format!("queued-{key}").into()))
                    .role(gpui::Role::ListItem)
                    .aria_label(words.clone())
                    .when_some(reason, |line, why| line.aria_description(why))
                    .when(detail.is_some(), |line| line.h(px(48.)))
                    .debug_selector(|| format!("queued-{n}"))
                    .child(icon("clock", 13., look.dim))
                    .child(
                        div()
                            .when(scheduled, |line| {
                                line.debug_selector(|| format!("queued-schedule-{n}"))
                            })
                            .text_color(look.muted)
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(words))
                            .when_some(detail, |line, why| {
                                line.child(
                                    div()
                                        .debug_selector(|| "queue-reason".into())
                                        .truncate()
                                        .text_size(px(SMALL))
                                        .text_color(look.dim)
                                        .child(why),
                                )
                            }),
                    )
                    .when(n > 0 || open.head.waiting_slot.is_none(), |line| {
                        line.child(act("now", "arrow-up", &tip).on_click(cx.listener(
                            move |c, _, _, cx| {
                                c.model.update(cx, |model, cx| {
                                    model.send_queued(id.clone(), target.clone(), cx)
                                })
                            },
                        )))
                    })
                    .when(editable, |line| {
                        let edit = message.clone();
                        line.child(act("edit", "pencil", tr::EDIT_VERB.get()).on_click(
                            cx.listener(move |c, _, _, cx| {
                                c.model
                                    .update(cx, |model, cx| model.unqueue(&edit, true, cx))
                            }),
                        ))
                    })
                    .child(act("drop", "x", tr::REMOVE.get()).on_click(cx.listener(
                        move |c, _, _, cx| {
                            c.model
                                .update(cx, |model, cx| model.unqueue(&drop, false, cx))
                        },
                    )))
                    .into_any_element()
            })
            .collect();
        if open.head.queued_schedule.is_none()
            && dispatch::combinable(&open.head.queue)
            && row.recipients.is_empty()
            && row.live.is_none()
            && row.terminal.is_none()
            && !row.reading
            && open.head.asks.is_empty()
            && open.head.hold.is_none()
            && !model.restarting()
        {
            let (chat, turn) = (open.chat.clone(), row.turn);
            let expected = open.head.queue.clone();
            let key = expected
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>()
                .join("-");
            let words = tr::JOIN_QUEUE.get();
            lines.insert(
                0,
                tray_line(look)
                    .id(ElementId::Name(format!("join-{chat}-{turn}-{key}").into()))
                    .role(gpui::Role::Button)
                    .aria_label(words)
                    .cursor_pointer()
                    .debug_selector(|| "combine-queue".into())
                    .hover(|s| s.bg(look.hover))
                    .child(icon("arrow-up", 13., look.dim))
                    .child(words)
                    .on_click(cx.listener(move |c, _, _, cx| {
                        c.model
                            .update(cx, |m, cx| m.join_queue(&chat, turn, &expected, cx))
                    }))
                    .into_any_element(),
            );
        }
        if let Some((agent, draft)) = model.desk.kept.recovered.get(&open.chat) {
            let name = model
                .desk
                .agent(&agent.agent)
                .map_or(agent.agent.as_str(), |a| &a.name);
            let text = if draft.text.trim().is_empty() {
                format!("{}, {}", tr::FILES_LOWER.get(), draft.files.len())
            } else {
                acts::line(&draft.text, 200)
            };
            let words = format!("{}{}: {text}", tr::DRAFT.get(), tr::QUEUE_FOR.with(name));
            let action = |id: &'static str, image, tip, edit| {
                button(id.into(), image, tip, look)
                    .debug_selector(move || id.into())
                    .on_click(cx.listener(move |c, _, _, cx| {
                        c.model.update(cx, |m, cx| m.recover_queue_edit(edit, cx))
                    }))
            };
            lines.push(
                tray_line(look)
                    .id("recovered")
                    .role(gpui::Role::ListItem)
                    .aria_label(words.clone())
                    .child(icon("pencil", 13., look.dim))
                    .child(
                        div()
                            .text_color(look.muted)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(words),
                    )
                    .child(action("edit-draft", "pencil", tr::EDIT_VERB.get(), true))
                    .child(action("drop-draft", "x", tr::REMOVE.get(), false))
                    .into_any_element(),
            );
        }
        lines
    }
}

/// “1 subagent · 2 commands”.
pub(crate) fn behind(agents: usize, commands: usize) -> String {
    let subagents = tr::SUBAGENTS_COUNT.show(agents as u64);
    let ran = tr::COMMANDS_COUNT.show(commands as u64);
    match (agents, commands) {
        (0, _) => format!("{ran} {}", tr::IN_BACKGROUND.get()),
        (_, 0) => subagents,
        _ => format!("{subagents} · {ran}"),
    }
}

fn fold(open: bool, look: Look) -> gpui::Svg {
    let mark = if open {
        "chevron-down"
    } else {
        "chevron-right"
    };
    icon(mark, 13., look.dim)
}

/// The end of what a command has printed.
fn printed(told: Option<&(String, Option<String>)>, job: &str, look: Look) -> AnyElement {
    let told = told.filter(|t| t.0 == job).map(|t| t.1.as_deref());
    let words = match told {
        // The first answer comes in a moment.
        None => String::new(),
        Some(None) => tr::OUTPUT_WHEN_FINISHED.get().into(),
        Some(Some(text)) if text.trim().is_empty() => tr::NO_OUTPUT_YET.get().into(),
        Some(Some(text)) => acts::tail(text, PRINTED).to_owned(),
    };
    let told = words.clone();
    div()
        .debug_selector(|| format!("printed: {told}"))
        .mx(px(12.))
        .mb(px(6.))
        .p(px(9.))
        .rounded(px(9.))
        .bg(look.raised)
        .font_family(mono())
        .text_size(px(feed::look::code_size()))
        .line_height(px(feed::look::code_size() + 5.))
        .text_color(look.muted)
        .child(words)
        .into_any_element()
}

fn tray_line(look: Look) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(34.))
        .pl(px(12.))
        .pr(px(6.))
        .text_size(px(13.))
        .text_color(look.text)
}

#[cfg(test)]
mod tests {
    #[test]
    fn work_in_the_background_is_told_in_a_few_words() {
        let of = super::behind;
        assert_eq!(of(0, 2), "2 commands in the background");
        assert_eq!(of(1, 0), "1 subagent");
        assert_eq!(of(1, 2), "1 subagent · 2 commands");
    }
}
