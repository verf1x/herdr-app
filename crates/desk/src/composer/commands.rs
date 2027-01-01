//! Chat command behaviour from KirillSachkov/herdr-kit chat.js at
//! 4be42fd47fbb947aa0384ec85e7130b2439e54d1 (MIT, see THIRD-PARTY-NOTICES).
use super::*;
use crate::commands::{self, Action, Choice, Options};
use crate::menu::Do;
use crate::over;
use talk::wire::Request;

impl Composer {
    fn check_command(&self, action: Action, cx: &App) -> Result<(), &'static str> {
        let model = self.model.read(cx);
        if model.edit().is_some() {
            return Err(tr::FINISH_EDIT_COMMAND.get());
        }
        let row = model.desk.open();
        if matches!(
            action,
            Action::Compact
                | Action::Clear
                | Action::Fork
                | Action::Side
                | Action::Context
                | Action::Rename
        ) && row.is_none()
        {
            return Err(tr::SEND_MESSAGE_FIRST.get());
        }
        if matches!(action, Action::Compact | Action::Clear | Action::Context)
            && model.desk.next_agent().is_some()
        {
            return Err(tr::FINISH_SWITCH_FIRST.get());
        }
        let open = model.here();
        match action {
            Action::Fork | Action::Side if row.is_none_or(|r| r.session.is_none()) => {
                Err(tr::SEND_MESSAGE_FIRST.get())
            }
            Action::Context
                if !open
                    .and_then(|o| o.head.context)
                    .is_some_and(|(n, max)| n > 0 && max > 0) =>
            {
                Err(tr::CONTEXT_UNAVAILABLE.get())
            }
            Action::Clear
                if open.is_none_or(|o| {
                    o.head.status != Status::Idle
                        || !o.head.jobs.is_empty()
                        || !o.head.queue.is_empty()
                }) =>
            {
                Err(tr::PENDING_BEFORE_CLEAR.get())
            }
            Action::Compact
                if open.is_none_or(|o| {
                    let rows = o.feed.read(cx).latest();
                    !o.head.earlier
                        && rows.start() == 0
                        && !(0..rows.end()).rev().any(|at| {
                            rows.item(at)
                                .is_some_and(|item| matches!(item.body, Body::User(_)))
                        })
                }) =>
            {
                Err(tr::SEND_MESSAGE_FIRST.get())
            }
            _ => Ok(()),
        }
    }

    /// The non-command path belongs to the composer, including the agent's
    /// own commands, prompts like /goal and skills with a dollar prefix.
    pub(super) fn run_command(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let model = self.model.read(cx);
        let text = self.field.read(cx).value();
        if !text.starts_with('/') || model.in_snapshot() || model.restarting() {
            return false;
        }
        let desk = &model.desk;
        let models = desk.agent_here().map_or(&[][..], |a| a.models.as_slice());
        let current = desk.model(model.here().and_then(|o| o.head.model.as_deref()));
        let Some(command) = commands::parse(&text, Options::here(desk), models, current) else {
            return false;
        };
        let command = command.and_then(|c| {
            self.check_command(c.action, cx).map_err(str::to_owned)?;
            Ok(c)
        });
        let chat = desk.page.chat().unwrap_or("").to_owned();
        self.offer.close();
        self.model.update(cx, |m, cx| m.begin_action(cx));
        match command {
            Err(why) => {
                self.model.update(cx, |model, cx| {
                    model.field_issue = Some((why, None));
                    cx.notify();
                });
            }
            Ok(command) => {
                // Leave attachments where they came from, even across a fork.
                self.put(
                    Draft {
                        text: String::new(),
                        files: self.files.clone(),
                    },
                    window,
                    cx,
                );
                self.execute(command, chat, text.trim_end().to_owned(), window, cx);
            }
        }
        cx.notify();
        true
    }

    fn execute(
        &mut self,
        command: Choice,
        chat: String,
        original: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Choice { action, value } = command;
        let model = &self.model;
        match action {
            Action::Model | Action::Effort if value.is_empty() => {
                model.update(cx, |m, _| m.ask_commands());
                menu::open(model, "model", model_lines, None, window, cx);
            }
            Action::Permissions => menu::open(
                model,
                "access",
                |m, _| access_lines(m).into(),
                None,
                window,
                cx,
            ),
            Action::Context => menu::open(
                model,
                "context",
                |m, _| context_lines(m).into(),
                None,
                window,
                cx,
            ),
            Action::Usage => {
                let of = model.clone();
                over::open(model, "limits", over::Place::Corner, window, cx, |_, cx| {
                    crate::limits::Limits::new(of, cx)
                });
            }
            Action::Resume => window.dispatch_action(Box::new(crate::shell::Find), cx),
            Action::Fork | Action::Side => model.update(cx, |m, cx| {
                m.copy_with_question(&chat, None, (action == Action::Side).then_some(value), cx)
            }),
            Action::Model => model.update(cx, |m, cx| m.run(Do::Model(Some(value)), window, cx)),
            Action::Effort => model.update(cx, |m, cx| m.run(Do::Effort(Some(value)), window, cx)),
            Action::Access(mode) => {
                model.update(cx, |m, cx| m.run(Do::Access(Some(mode)), window, cx))
            }
            Action::Diff => model.update(cx, |m, cx| m.show_panel(crate::panel::Tab::Changes, cx)),
            Action::Rename if value.is_empty() => {
                model.update(cx, |m, cx| m.rename(chat, window, cx))
            }
            Action::Rename => model.update(cx, |m, _| {
                let cmd = Request::Rename {
                    chat: chat.clone(),
                    name: value,
                };
                m.command_request(chat, cmd, original);
            }),
            Action::Compact => model.update(cx, |m, cx| {
                let words = if value.is_empty() {
                    COMPACT.to_owned()
                } else {
                    format!("{COMPACT} {value}")
                };
                m.send(
                    Draft {
                        text: words,
                        ..Default::default()
                    },
                    false,
                    cx,
                );
            }),
            Action::Clear => model.update(cx, |m, _| {
                let Some(row) = m.desk.open() else {
                    return;
                };
                let cmd = Request::Clear {
                    chat: chat.clone(),
                    turn: row.turn,
                    session: row.session.clone(),
                    ticket: uuid::Uuid::new_v4().to_string(),
                };
                m.command_request(chat, cmd, original);
            }),
            Action::Prompt => unreachable!("left to the agent"),
        }
    }
}
