//! One low-frequency sampler for all active chats. It is torn down at idle.
use super::*;
use crate::{link::Monitor, memory};
use talk::wire::LargeCommand;
use uuid::Uuid;

const CHECK: Duration = Duration::from_secs(5);
const FRESH: Duration = Duration::from_secs(15);
type Roots = Vec<(String, String, Monitor)>;

pub(super) struct Guard {
    id: Uuid,
    roots: mpsc::SyncSender<Roots>,
    next: Instant,
    pending: bool,
    choice: Option<(Instant, Box<memory::Command>)>,
}

impl Guard {
    fn start(at: Instant, mib: u32, engine: mpsc::Sender<In>) -> Self {
        let id = Uuid::new_v4();
        let (roots, tasks) = mpsc::sync_channel(1);
        thread::spawn(move || {
            while let Ok(roots) = tasks.recv() {
                let command = memory::largest(roots, mib).map(Box::new);
                if engine.send(In::Work(ResultOf::Scan(id, command))).is_err() {
                    break;
                }
            }
        });
        Self {
            id,
            roots,
            next: at,
            pending: false,
            choice: None,
        }
    }
}

fn current(command: &memory::Command, chats: &BTreeMap<String, Chat>) -> bool {
    chats.get(&command.chat).is_some_and(|chat| {
        working(chat)
            && chat
                .kept
                .run
                .as_ref()
                .is_some_and(|r| r.host == command.run)
    })
}

impl Engine {
    pub(super) fn guard_clock(&mut self, next: &mut Vec<Instant>, at: Instant, mib: u32) {
        let guard = self
            .work
            .guard
            .get_or_insert_with(|| Guard::start(at, mib, self.to_me.clone()));
        let stale = guard.choice.as_ref().is_some_and(|(when, command)| {
            at.saturating_duration_since(*when) >= FRESH || !current(command, &self.chats)
        });
        if stale {
            guard.choice = None;
            self.work.state.warning = None;
        }
        if guard.next <= at {
            guard.next = at + CHECK;
            if !guard.pending {
                let roots = self
                    .chats
                    .iter()
                    .filter(|(_, chat)| working(chat))
                    .filter_map(|(id, chat)| {
                        Some((
                            id.clone(),
                            chat.kept.run.as_ref()?.host.clone(),
                            chat.monitor()?,
                        ))
                    })
                    .collect();
                guard.pending = guard.roots.try_send(roots).is_ok();
            }
        }
        next.push(guard.next);
        if stale {
            self.tell_work();
        }
    }

    pub(super) fn scanned(&mut self, id: Uuid, command: Option<Box<memory::Command>>) {
        let Some(guard) = self.work.guard.as_mut().filter(|g| g.id == id) else {
            return;
        };
        guard.pending = false;
        let command = command.filter(|candidate| current(candidate, &self.chats));
        let warning = command.as_ref().map(|candidate| {
            let previous = guard
                .choice
                .as_ref()
                .filter(|(_, old)| old.same(candidate))
                .and(self.work.state.warning.as_ref());
            LargeCommand {
                chat: candidate.chat.clone(),
                token: previous.map_or_else(|| Uuid::new_v4().to_string(), |w| w.token.clone()),
                name: candidate.name(),
                mib: candidate.bytes / (1024 * 1024),
            }
        });
        guard.choice = command.map(|candidate| (Instant::now(), candidate));
        if self.work.state.warning != warning {
            self.work.state.warning = warning;
            self.tell_work();
        }
    }

    pub(in crate::engine) fn stop_large(&mut self, chat: &str, token: &str) -> Option<Refusal> {
        if !self
            .work
            .state
            .warning
            .as_ref()
            .is_some_and(|warning| warning.chat == chat && warning.token == token)
        {
            return Some(Refusal::Over);
        }
        self.work.state.warning = None;
        let choice = self.work.guard.take().and_then(|guard| guard.choice);
        let sent = if let Some((when, command)) = choice
            && when.elapsed() < FRESH
            && current(&command, &self.chats)
            && let Some(mib) = self.work.state.settings.guard_mib
            && let Some(stream) = self.chats.get(chat).and_then(Chat::monitor)
        {
            command.stop(&stream, mib)
        } else {
            false
        };
        self.tell_work();
        (!sent).then_some(Refusal::Over)
    }
}
