//! A click is a request to edit. Only the engine knows whether a different
//! window or the agent has already taken this message.
use super::*;
use talk::wire::NextAgent;

impl Model {
    pub fn unqueue(&mut self, message: &Message, edit: bool, cx: &mut Context<Self>) {
        if self.wait_for_engine(cx) {
            return;
        }
        let Some(row) = self.desk.open() else {
            return;
        };
        let chat = row.chat.clone();
        if self
            .asked
            .values()
            .any(|a| matches!(a, Asked::Unqueue(c, ..) if c == &chat))
        {
            return;
        }
        if !edit {
            self.ask(Request::Unqueue {
                chat,
                message: message.id.clone(),
            });
            return;
        }
        if kit::Letter::parse(&message.text).is_some() {
            return;
        }
        let next = row
            .recipients
            .get(&message.id)
            .cloned()
            .or_else(|| {
                self.here()?
                    .head
                    .later
                    .as_ref()
                    .filter(|p| p.message.id == message.id)
                    .map(|p| NextAgent {
                        agent: p.to.agent.clone(),
                        settings: p.to.settings.clone(),
                    })
            })
            .unwrap_or_else(|| NextAgent {
                agent: row.agent.clone(),
                settings: row.settings.clone(),
            });
        if self.desk.kept.recovered.contains_key(&chat) || self.draft_conflicts(&chat, &next) {
            self.say(tr::QUEUE_EDIT_COLLISION.get().into(), cx);
            return;
        }
        let id = self.request(Request::EditQueue {
            chat: chat.clone(),
            message: message.id.clone(),
            agent: next.agent.clone(),
            ticket: new_id(),
        });
        let draft = Draft {
            text: kit::Letter::visible(&message.text).to_owned(),
            files: message.files.clone(),
        };
        // The engine may take the message and this window may go before the
        // reply. The profile then has the only copy, as with a send.
        self.windows
            .unconfirmed(id, &chat, next.clone(), draft.clone());
        self.save_window_draft(cx);
        self.asked
            .insert(id, Asked::Unqueue(chat, Box::new(next), draft));
    }

    fn draft_conflicts(&self, chat: &str, target: &NextAgent) -> bool {
        let saved = &self.desk.kept;
        let agent = saved
            .next
            .get(chat)
            .map(|a| &a.agent)
            .or_else(|| self.desk.row(chat).map(|r| &r.agent));
        agent != Some(&target.agent) && self.desk.draft_for(chat).is_some_and(|d| !d.is_empty())
    }

    pub(super) fn queue_taken(
        &mut self,
        chat: String,
        mut next: NextAgent,
        draft: Draft,
        cx: &mut Context<Self>,
    ) {
        // A delayed reply must never mix text or files for two providers.
        if self.draft_conflicts(&chat, &next) {
            self.desk.kept.recovered.insert(chat, (next, draft));
        } else {
            let current = self.desk.row(&chat);
            if current.is_some_and(|row| row.agent == next.agent) {
                self.desk.kept.next.remove(&chat);
            } else {
                if let Some(row) = current {
                    next.settings.access = Some(row.settings.allows().min(next.settings.allows()));
                }
                self.desk.kept.next.insert(chat.clone(), next);
            }
            self.desk.put_back(Some(&chat), draft);
            if self.desk.page.chat() == Some(&chat) && self.edit().is_none() {
                self.new_target(cx);
                cx.emit(Happened::Rewrite);
            }
        }
        self.save(cx);
        cx.notify();
    }

    pub(crate) fn recover_queue_edit(&mut self, edit: bool, cx: &mut Context<Self>) {
        let Some(chat) = self.desk.page.chat().map(str::to_owned) else {
            return;
        };
        let Some((next, draft)) = self.desk.kept.recovered.remove(&chat) else {
            return;
        };
        if edit {
            if self.draft_conflicts(&chat, &next) {
                self.say(tr::QUEUE_EDIT_COLLISION.get().into(), cx);
            }
            self.queue_taken(chat, next, draft, cx);
        } else {
            self.save(cx);
            cx.notify();
        }
    }
}

impl Model {
    pub(crate) fn schedule_target(&self) -> Option<dispatch::Destination> {
        if self.remote_machine().is_some()
            || self.in_snapshot()
            || self.restarting()
            || self.desk.next_agent().is_some()
            || self.edit().is_some()
            || self.sending()
        {
            return None;
        }
        if self.desk.page == Page::New {
            if self.places.new || self.places.starting() || !self.desk.agent_here()?.installed {
                return None;
            }
            let (agent, folder, settings) = self.desk.aim()?;
            return Some(dispatch::Destination {
                agent,
                folder,
                settings,
                session: None,
            });
        }
        let row = self.desk.open()?;
        let head = &self.here()?.head;
        (row.live.is_none()
            && row.terminal.is_none()
            && !row.copy
            && !row.reading
            && row.recipients.is_empty()
            && head.asks.is_empty()
            && head.hold.is_none()
            && !head.queue_paused)
            .then(|| dispatch::Destination::from(row))
    }

    pub(crate) fn can_wait_for_turn(&self, to: &dispatch::Destination) -> bool {
        if self.desk.page == Page::New {
            return dispatch::After::local(&to.folder);
        }
        self.desk.open().is_some_and(dispatch::After::target)
            && self.here().is_some_and(|o| {
                o.head.status == Status::Idle && o.head.queue.is_empty() && !o.head.has_schedule()
            })
    }

    pub(crate) fn waits_for(&self, expected: &dispatch::After) -> bool {
        self.desk
            .row(&expected.chat)
            .and_then(|row| dispatch::After::new(row, self.desk.open()))
            .as_ref()
            == Some(expected)
    }

    pub(crate) fn schedule_draft(
        &mut self,
        draft: Draft,
        when: dispatch::When,
        to: dispatch::Destination,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.schedule_target().as_ref() != Some(&to)
            || !dispatch::ordinary(&draft.text, &draft.files)
        {
            self.say(tr::LATER_CHANGED.get().into(), cx);
            return false;
        }
        if self.here().is_some_and(|open| open.head.has_schedule()) {
            self.say(tr::LATER_ALREADY.get().into(), cx);
            return false;
        }
        if let dispatch::When::After(source) = &when
            && (!self.can_wait_for_turn(&to) || !self.waits_for(source))
        {
            self.say(tr::AFTER_CHANGED.get().into(), cx);
            return false;
        }
        if when.deadline(now()).is_none() {
            self.say(tr::LATER_TOO_LATE.get().into(), cx);
            return false;
        }
        let text = draft.text.clone();
        self.send_choice(draft, text, vec![], false, Some((when, to)), cx)
    }

    pub(crate) fn goal(
        &mut self,
        chat: &str,
        expected: &goal::Target,
        action: goal::Action,
        cx: &mut Context<Self>,
    ) {
        if self.wait_for_engine(cx)
            || self.desk.page.chat() != Some(chat)
            || self
                .asked
                .values()
                .any(|a| matches!(a,Asked::Goal(id) if id==chat))
        {
            return;
        }
        let (Some(row), Some(open)) = (self.desk.open(), self.here()) else {
            return;
        };
        let current = open.head.goal.as_deref();
        if row.turn != expected.turn
            || dispatch::Destination::from(row) != expected.to
            || !expected.same_goal(current)
            || row.session.is_none()
            || row.terminal.is_some()
            || row.live.is_some()
            || !open
                .head
                .goal_controls
                .is_some_and(|c| c.allows(current, &action))
        {
            self.say(tr::GOAL_CHANGED.get().into(), cx);
            return;
        }
        let request = self.request(Request::Goal {
            chat: chat.into(),
            expected: Box::new(expected.clone()),
            action,
        });
        self.asked.insert(request, Asked::Goal(chat.into()));
    }

    pub(crate) fn early(&mut self, chat: &str, id: &str, cx: &mut Context<Self>) {
        if self.wait_for_engine(cx) || self.desk.page.chat() != Some(chat) {
            return;
        }
        if self
            .here()
            .and_then(|open| open.head.later.as_ref())
            .is_some_and(|p| p.message.id == id)
        {
            let request = self.request(Request::SendEarly {
                chat: chat.into(),
                message: id.into(),
            });
            self.asked.insert(request, Asked::QueueIntent);
        }
    }

    pub(crate) fn join_queue(
        &mut self,
        chat: &str,
        turn: u64,
        expected: &[Message],
        cx: &mut Context<Self>,
    ) {
        if self.wait_for_engine(cx) || self.desk.page.chat() != Some(chat) {
            return;
        }
        let (Some(row), Some(open)) = (self.desk.open(), self.here()) else {
            return;
        };
        if row.turn != turn
            || !row.recipients.is_empty()
            || open.head.queued_schedule.is_some()
            || open.head.queue != expected
        {
            return;
        }
        let request = self.request(Request::JoinQueue {
            chat: chat.into(),
            turn,
            expected: expected.to_vec(),
            to: Box::new(row.into()),
            ticket: new_id(),
        });
        self.asked.insert(request, Asked::QueueIntent);
    }
}
