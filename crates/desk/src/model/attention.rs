//! A notification names one creation of a chat and one turn. Reusing the
//! name, switching agents or answering in another window retires the action.
use super::*;

#[derive(Clone, Debug)]
pub struct ChatAlert {
    chat: String,
    opened: Time,
    turn: u64,
    agent: String,
    session: Option<String>,
    status: Status,
    unread: bool,
}

impl ChatAlert {
    pub fn from_row(row: &Row) -> Self {
        Self {
            chat: row.chat.clone(),
            opened: row.opened,
            turn: row.turn,
            agent: row.agent.clone(),
            session: row.session.clone(),
            status: row.status,
            unread: row.unread,
        }
    }

    pub fn chat(&self) -> &str {
        &self.chat
    }

    pub fn current(&self, model: &Model) -> bool {
        model.desk.row(&self.chat).is_some_and(|r| {
            r.opened == self.opened
                && r.turn == self.turn
                && r.agent == self.agent
                && r.session == self.session
                && r.status == self.status
                && (self.status == Status::Blocked || !self.unread || r.unread)
                && !model.quiet_or_visible(r)
        })
    }

    /// The system does not need the message, a path or the session id.
    pub fn words(&self, model: &Model) -> Option<(String, String)> {
        if !self.current(model) {
            return None;
        }
        let row = model.desk.row(&self.chat)?;
        let name = model.desk.agent(&row.agent).map_or(&row.agent, |a| &a.name);
        let state = match self.status {
            Status::Blocked => tr::NEEDS_YOU,
            Status::Idle => tr::DONE,
            Status::Working => return None,
        };
        let body = prompts::single_line(&crate::words::called(&row.title), 120);
        Some((format!("{name} · {}", state.get()), body))
    }
}

impl Model {
    pub fn initial_delivery(&mut self, system: bool) {
        self.notices.system_default = system;
    }

    pub fn system_notifications(&self) -> bool {
        self.desk
            .kept
            .system_notifications
            .unwrap_or(self.notices.system_default)
    }

    pub(super) fn quiet_or_visible(&self, row: &Row) -> bool {
        let visible = |chat: &str, opened: Option<Time>| {
            self.front && self.visible_chat(chat)
                || opened.is_some_and(|at| self.windows.visible(chat, at))
        };
        snapshot::is_view(&row.chat)
            || self.desk.is_quiet(row)
            || visible(&row.chat, Some(row.opened))
            || row
                .parent
                .as_deref()
                .is_some_and(|id| visible(id, self.desk.row(id).map(|p| p.opened)))
            || row.session.is_some()
                && self
                    .desk
                    .consoles
                    .iter()
                    .any(|c| c.agent == row.agent && c.session == row.session)
    }

    pub(super) fn quiet(&mut self, chat: String, opened: Time, mute: bool, cx: &mut Context<Self>) {
        if snapshot::is_view(&chat) || self.desk.row(&chat).is_none_or(|r| r.opened != opened) {
            return;
        }
        if mute {
            self.desk.kept.quiet.insert(chat, opened);
        } else {
            self.desk.kept.quiet.remove(&chat);
        }
        self.desk.reset_badge();
        self.save(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::{cell::RefCell, rc::Rc};

    fn row(status: Status) -> Row {
        Row {
            chat: "cart".into(),
            opened: 4,
            agent: "claude".into(),
            session: Some("session-one".into()),
            folder: "/shop".into(),
            status,
            turn: 8,
            ..Default::default()
        }
    }

    #[gpui::test]
    fn muting_retires_just_that_turns_card(cx: &mut TestAppContext) {
        let model = cx.new(|cx| Model::new(|_| 1, None, cx));
        model.update(cx, |m, cx| {
            let row = row(Status::Blocked);
            let target = ChatAlert::from_row(&row);
            m.desk.rows_came(vec![row], &[]);
            m.attention("Update".into(), "Information".into(), |_, _| {}, cx);
            let (title, body) = target.words(m).unwrap();
            m.attention_for(Some(target), title, body, |_, _| {}, cx);
        });
        cx.run_until_parked();
        assert_ne!(
            model.read_with(cx, |m, _| m.notice().unwrap().body.clone()),
            "Information"
        );
        model.update(cx, |m, cx| m.quiet("cart".into(), 4, true, cx));
        cx.run_until_parked();
        assert_eq!(
            model.read_with(cx, |m, _| m.notice().unwrap().body.clone()),
            "Information"
        );
    }

    #[gpui::test]
    fn muting_and_a_second_visible_chat_suppress_sounds_without_replaying_them(
        cx: &mut TestAppContext,
    ) {
        let model = cx.new(|cx| Model::new(|_| 1, None, cx));
        let heard = Rc::new(RefCell::new(Vec::new()));
        let record = heard.clone();
        cx.update(|cx| {
            cx.subscribe(&model, move |_, e, _| {
                if let Happened::Attention(sound, _) = e {
                    record.borrow_mut().push(*sound)
                }
            })
            .detach();
        });
        model.update(cx, |m, cx| {
            m.terminal = true;
            m.front = true;
            m.hear([Word::Here], cx);
            let tell = |m: &mut Model, status, cx: &mut Context<Model>| {
                m.hear(
                    [Word::News(News::Rows {
                        revision: [0; 2],
                        rows: vec![row(status)],
                        gone: Vec::new(),
                    })],
                    cx,
                )
            };
            tell(m, Status::Working, cx);
            m.quiet("cart".into(), 4, true, cx);
            tell(m, Status::Blocked, cx);
            tell(m, Status::Working, cx);
            tell(m, Status::Idle, cx);
            m.quiet("cart".into(), 4, false, cx);
            tell(m, Status::Idle, cx);
            m.desk.rows_came(
                vec![Row {
                    chat: "other".into(),
                    ..Default::default()
                }],
                &[],
            );
            m.desk.page = Page::Chat("other".into());
            m.desk.pair = Some(["cart".into(), "other".into()]);
            tell(m, Status::Blocked, cx);
            m.desk.pair = None;
            tell(m, Status::Working, cx);
            m.quiet("cart".into(), 3, true, cx);
            tell(m, Status::Idle, cx);
        });
        cx.run_until_parked();
        assert_eq!(*heard.borrow(), ["done"]);
    }

    #[gpui::test]
    fn a_terminal_replaces_the_muted_chat_once_and_cannot_reuse_an_old_lease(
        cx: &mut TestAppContext,
    ) {
        let model = cx.new(|cx| Model::new(|_| 1, None, cx));
        model.update(cx, |m, cx| {
            let mut cart = row(Status::Blocked);
            cart.terminal = Some("lease".into());
            m.desk.rows_came(vec![cart], &[]);
            assert_eq!(m.desk.badge_count(), 1);
            m.attach_console(
                crate::Console::new("one".into(), "/shop".into(), 1),
                None,
                false,
                cx,
            );
            let mut agent = TerminalAgent {
                status: Status::Blocked,
                lease: Some("lease".into()),
                probe: TerminalProbe {
                    agent: "claude".into(),
                    ids: vec!["session-one".into()],
                    ..Default::default()
                },
                ..Default::default()
            };
            m.console_agent("one", Some(agent.clone()), cx);
            assert_eq!(m.desk.badge_count(), 1);
            agent.status = Status::Working;
            m.console_agent("one", Some(agent.clone()), cx);
            assert_eq!(m.desk.badge_count(), 0);
            agent.status = Status::Blocked;
            m.console_agent("one", Some(agent.clone()), cx);
            assert_eq!(m.desk.badge_count(), 1);
            m.quiet("cart".into(), 4, true, cx);
            assert_eq!(m.desk.badge_count(), 0);
            assert!(m.quiet_terminal(&agent));
            agent.lease = Some("another".into());
            assert!(!m.quiet_terminal(&agent));
        });
    }

    #[gpui::test]
    fn a_finished_notification_expires_when_another_window_reads_the_answer(
        cx: &mut TestAppContext,
    ) {
        let model = cx.new(|cx| Model::new(|_| 1, None, cx));
        model.update(cx, |m, _| {
            let mut cart = row(Status::Idle);
            cart.unread = true;
            let alert = ChatAlert::from_row(&cart);
            m.desk.rows_came(vec![cart.clone()], &[]);
            assert!(alert.current(m));
            assert_eq!(m.desk.badge_count(), 1);
            cart.unread = false;
            m.desk.rows_came(vec![cart], &[]);
            assert!(!alert.current(m));
            assert_eq!(m.desk.badge_count(), 0);
        });
    }
}
