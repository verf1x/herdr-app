//! Native provider goals and provider-authored follow-up text. Both are
//! distinct from the ordinary draft. Nothing here auto-sends a prompt.
use super::*;
use goal::{Access as Support, Action, Controls, Goal, Status as State, Target};
use gpui_base::input::{Input, InputAccessibility, InputState};

#[derive(Default)]
pub(super) struct Goals {
    open: Option<(String, String)>,
    editor: Option<Editor>,
    dismissed: Option<(String, String)>,
}

struct Editor {
    target: Target,
    objective: Entity<InputState>,
    budget: Entity<InputState>,
}

fn label(goal: &Goal) -> String {
    let status = match goal.status {
        State::Active => tr::GOAL_ACTIVE,
        State::Paused => tr::GOAL_PAUSED,
        State::Blocked => tr::GOAL_BLOCKED,
        State::BudgetLimited => tr::GOAL_BUDGET_USED,
        State::UsageLimited => tr::GOAL_LIMIT,
        State::Complete => tr::GOAL_COMPLETE,
    };
    let mut parts = vec![status.get().to_owned()];
    let unit = tr::GOAL_TOKENS.get();
    match (goal.tokens, goal.budget) {
        (Some(t), Some(b)) => parts.push(format!("{t}/{b} {unit}")),
        (Some(t), None) => parts.push(format!("{t} {unit}")),
        (None, Some(b)) => parts.push(format!("≤ {b} {unit}")),
        _ => {}
    }
    if let Some(t) = goal.seconds {
        parts.push(format!("{}:{:02}", t / 60, t % 60));
    }
    parts.join(" · ")
}

fn field(
    text: String,
    hint: &'static str,
    window: &mut Window,
    cx: &mut Context<Composer>,
) -> Entity<InputState> {
    cx.new(|cx| {
        let mut input = InputState::new(window, cx);
        input.set_accessibility(
            InputAccessibility::new(Some(gpui::Role::TextInput)).with_label(Some(hint.into())),
        );
        input.set_placeholder(hint, window, cx);
        let end = text.len();
        input.set_value(text, window, cx);
        input.set_selected_range(0..end, cx);
        input
    })
}

fn input(name: &'static str, field: &Entity<InputState>, look: Look) -> gpui::Div {
    div()
        .debug_selector(|| name.into())
        .flex_1()
        .min_w_0()
        .px(px(6.))
        .py(px(4.))
        .rounded(px(6.))
        .bg(look.hover)
        .child(Input::new(field))
}

impl Composer {
    pub(crate) fn in_goal_field(&self, window: &Window, cx: &App) -> bool {
        self.goals.editor.as_ref().is_some_and(|e| {
            e.objective.focus_handle(cx).is_focused(window)
                || e.budget.focus_handle(cx).is_focused(window)
        })
    }

    pub(super) fn close_goals(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.goals.open.take().is_none() {
            return false;
        }
        self.goals.editor = None;
        self.focus(window, cx);
        cx.notify();
        true
    }

    fn toggle_goals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_goals(window, cx) {
            return;
        }
        self.close_later(window, cx);
        let m = self.model.read(cx);
        let (Some(row), Some(open)) = (m.desk.open(), m.here()) else {
            return;
        };
        let Some(session) = row.session.clone() else {
            return;
        };
        let chat = row.chat.clone();
        let target = Target::new(row, open.head.goal.as_deref());
        self.goals.open = Some((chat.clone(), session));
        if open
            .head
            .goal_controls
            .is_some_and(|c| c.access == Support::Unknown)
        {
            self.model
                .update(cx, |m, cx| m.goal(&chat, &target, Action::Read, cx));
        }
        cx.notify();
    }

    pub(super) fn goal_button(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.model.read(cx);
        let row = m.desk.open()?;
        row.session.as_ref()?;
        let controls = m.here()?.head.goal_controls?;
        if controls.access == Support::Unsupported || row.live.is_some() || row.terminal.is_some() {
            return None;
        }
        Some(
            button(
                "thread-goal".into(),
                "sparkles",
                tr::THREAD_GOAL.get(),
                look,
            )
            .debug_selector(|| "thread-goal".into())
            .size(px(28.))
            .on_click(cx.listener(|c, _, w, cx| c.toggle_goals(w, cx)))
            .into_any_element(),
        )
    }

    fn edit_goal(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let current = target.goal.as_ref();
        let objective = field(
            current.map(|g| g.objective.clone()).unwrap_or_default(),
            tr::GOAL_OBJECTIVE.get(),
            window,
            cx,
        );
        let budget = field(
            current
                .and_then(|g| g.budget)
                .map(|t| t.to_string())
                .unwrap_or_default(),
            tr::GOAL_BUDGET.get(),
            window,
            cx,
        );
        objective.focus_handle(cx).focus(window, cx);
        self.goals.editor = Some(Editor {
            target,
            objective,
            budget,
        });
        cx.notify();
    }

    fn start_goal(&mut self, cx: &mut Context<Self>) {
        let (Some((chat, _)), Some(editor)) = (&self.goals.open, &self.goals.editor) else {
            return;
        };
        let objective = editor.objective.read(cx).value().trim().to_owned();
        let amount = editor.budget.read(cx).value();
        let value = amount.trim();
        let budget = value.parse::<u64>().ok();
        let action = Action::Set { objective, budget };
        let ready = Controls {
            access: Support::Ready,
            can_start: true,
        };
        if !value.is_empty() && budget.is_none()
            || !ready.allows(editor.target.goal.as_ref(), &action)
        {
            self.model
                .update(cx, |m, cx| m.say(tr::GOAL_INVALID.get().into(), cx));
            return;
        }
        self.model
            .update(cx, |m, cx| m.goal(chat, &editor.target, action, cx));
    }

    pub(super) fn goal_card(&mut self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.model.read(cx);
        let row = m.desk.open();
        if self.goals.open.as_ref().is_some_and(|(chat, session)| {
            !row.is_some_and(|r| r.chat == *chat && r.session.as_ref() == Some(session))
        }) {
            self.goals.open = None;
            self.goals.editor = None;
        }
        let row = row?;
        let head = &m.here()?.head;
        let goal = head.goal.as_deref();
        let controls = head.goal_controls;
        let expanded = self.goals.open.is_some();
        let name = tr::THREAD_GOAL.get();
        let details = goal
            .map(label)
            .unwrap_or_else(|| tr::GOAL_EMPTY.get().into());
        if !expanded {
            let goal = goal?;
            let text = format!("{name} · {details} · {}", goal.objective);
            return Some(
                pill("show-goal", &text, look)
                    .min_w_0()
                    .child(icon("sparkles", 13., look.dim))
                    .child(div().truncate().child(text))
                    .on_click(cx.listener(|c, _, w, cx| c.toggle_goals(w, cx)))
                    .into_any_element(),
            );
        }
        if controls.is_none() && goal.is_none() {
            self.goals.open = None;
            self.goals.editor = None;
            return None;
        }
        let chat = row.chat.clone();
        let target = Target::new(row, goal);
        if self.goals.editor.as_ref().is_some_and(|editor| {
            editor.target.to != target.to
                || editor.target.turn != target.turn
                || !editor.target.same_goal(goal)
        }) {
            self.goals.editor = None;
        }
        let mut card = div()
            .id("goal-card")
            .debug_selector(|| "goal-card".into())
            .role(gpui::Role::Group)
            .aria_label(name.to_owned())
            .flex()
            .flex_col()
            .gap(px(5.))
            .px(px(10.))
            .py(px(6.))
            .text_size(px(SMALL))
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .items_center()
                    .child(icon("sparkles", 14., look.dim))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("{name} · {details}")),
                    )
                    .child(
                        button("close-goal".into(), "x", tr::CLOSE.get(), look)
                            .debug_selector(|| "close-goal".into())
                            .on_click(cx.listener(|c, _, w, cx| {
                                c.close_goals(w, cx);
                            })),
                    ),
            );
        if let Some(goal) = goal {
            card = card.child(div().child(goal.objective.clone()));
        }
        let Some(mut controls) = controls else {
            return Some(card.into_any_element());
        };
        let limit = crate::tray::slot_wait(&m.work).filter(|_| controls.can_start);
        controls.can_start &= limit.is_none();
        let mut actions = div().flex().flex_wrap().gap(px(5.)).items_center();
        let action_button = |id: &'static str, text: &'static str, action: Action| {
            let target = target.clone();
            let chat = chat.clone();
            pill(id, text, look)
                .child(text)
                .on_click(cx.listener(move |c, _, _, cx| {
                    c.model
                        .update(cx, |m, cx| m.goal(&chat, &target, action.clone(), cx));
                }))
        };
        let access = controls.access;
        let hint = match access {
            Support::Unsupported => Some(tr::GOAL_UNAVAILABLE),
            Support::Rejected => Some(tr::GOAL_REFUSED),
            Support::TimedOut => Some(tr::GOAL_TIMEOUT),
            Support::Pending | Support::Unknown => Some(tr::LOADING),
            Support::Ready
                if !controls.can_start && !goal.is_some_and(|g| g.status == State::Active) =>
            {
                Some(limit.unwrap_or(tr::GOAL_WAIT))
            }
            _ => None,
        };
        if let Some(hint) = hint {
            card = card.child(
                div()
                    .debug_selector(|| "goal-hint".into())
                    .text_color(look.muted)
                    .child(hint.get()),
            );
        }
        let can_edit = controls.can_set(goal);
        let resume = controls.allows(goal, &Action::Resume);
        if let Some(editor) = self.goals.editor.as_ref() {
            card = card
                .child(input("goal-objective", &editor.objective, look))
                .child(input("goal-budget", &editor.budget, look));
            if can_edit {
                actions = actions.child(
                    pill("goal-start", tr::GOAL_START.get(), look)
                        .bg(look.selected)
                        .child(tr::GOAL_START.get())
                        .on_click(cx.listener(|c, _, _, cx| c.start_goal(cx))),
                );
            }
            actions = actions.child(
                pill("goal-cancel", tr::CANCEL.get(), look)
                    .child(tr::CANCEL.get())
                    .on_click(cx.listener(|c, _, w, cx| {
                        c.goals.editor = None;
                        c.focus(w, cx);
                        cx.notify();
                    })),
            );
        } else {
            if can_edit {
                let edit = if goal.is_some() {
                    tr::GOAL_EDIT.get()
                } else {
                    tr::GOAL_NEW.get()
                };
                let to = target.clone();
                actions = actions.child(
                    pill("goal-edit", edit, look)
                        .child(edit)
                        .on_click(cx.listener(move |c, _, w, cx| c.edit_goal(to.clone(), w, cx))),
                );
            }
            for (id, caption, action) in [
                ("goal-pause", tr::GOAL_PAUSE, Action::Pause),
                ("goal-resume", tr::GOAL_RESUME, Action::Resume),
                ("goal-clear", tr::GOAL_CLEAR, Action::Clear),
            ] {
                if controls.allows(goal, &action) {
                    actions = actions.child(action_button(id, caption.get(), action));
                }
            }
        }
        if resume || can_edit && self.goals.editor.is_some() {
            card = card.child(div().text_color(look.muted).child(tr::GOAL_COST.get()));
        }
        if controls.allows(goal, &Action::Read) {
            actions = actions.child(action_button(
                "goal-refresh",
                tr::GOAL_REFRESH.get(),
                Action::Read,
            ));
        }
        Some(card.child(actions).into_any_element())
    }
}

impl Composer {
    fn suggestion(&self, cx: &App) -> Option<(String, goal::Suggestion)> {
        let m = self.model.read(cx);
        let row = m.desk.open()?;
        let head = &m.here()?.head;
        if !self.field.read(cx).value().is_empty()
            || !self.files.is_empty()
            || !self.notes(cx).is_empty()
            || m.edit().is_some()
            || row.live.is_some()
            || row.terminal.is_some()
            || head.status != Status::Idle
            || head.has_schedule()
            || !head.asks.is_empty()
            || !head.queue.is_empty()
            || head.hold.is_some()
        {
            return None;
        }
        let suggestion = head.suggestion.as_deref()?;
        if self
            .goals
            .dismissed
            .as_ref()
            .is_some_and(|(chat, id)| *chat == row.chat && *id == suggestion.id)
        {
            return None;
        }
        Some((row.chat.clone(), suggestion.clone()))
    }

    pub(super) fn suggestion_card(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (chat, s) = self.suggestion(cx)?;
        let key = (chat, s.id);
        let close = key.clone();
        let name = format!("{} · {}", tr::USE_SUGGESTION.get(), s.text);
        Some(
            div()
                .flex()
                .gap(px(4.))
                .items_center()
                .mx(px(6.))
                .child(
                    pill("use-suggestion", &name, look)
                        .flex_1()
                        .min_w_0()
                        .child(icon("sparkles", 13., look.dim))
                        .child(div().truncate().child(s.text))
                        .on_click(cx.listener(move |c, _, window, cx| {
                            if let Some((chat, current)) = c.suggestion(cx)
                                && key.0 == chat
                                && key.1 == current.id
                            {
                                c.goals.dismissed = Some(key.clone());
                                c.replace_draft(
                                    Draft {
                                        text: current.text,
                                        files: vec![],
                                    },
                                    window,
                                    cx,
                                );
                                c.focus(window, cx);
                            }
                        })),
                )
                .child(
                    button(
                        "hide-suggestion".into(),
                        "x",
                        tr::DISMISS_SUGGESTION.get(),
                        look,
                    )
                    .debug_selector(|| "hide-suggestion".into())
                    .on_click(cx.listener(move |c, _, _, cx| {
                        c.goals.dismissed = Some(close.clone());
                        cx.notify();
                    })),
                )
                .into_any_element(),
        )
    }
}
