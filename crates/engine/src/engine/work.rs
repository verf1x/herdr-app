//! Work options belong to this engine home. Only settings go to the
//! journal. A process handle or one-shot instruction dies with the engine.
use super::*;
use talk::wire::{Interrupted, Work, WorkSettings};

#[cfg(target_os = "macos")]
mod awake;
mod guard;
mod resume;
mod slots;

#[derive(Default)]
pub(super) struct Controls {
    state: Work,
    slots: slots::Slots,
    alarms: BTreeMap<String, resume::Alarm>,
    #[cfg(target_os = "macos")]
    requested: bool,
    #[cfg(target_os = "macos")]
    assertion: Option<awake::Assertion>,
    guard: Option<guard::Guard>,
}

impl Controls {
    pub(super) fn load(journal: &Journal) -> Result<Self> {
        let mut settings: WorkSettings = journal.fact("work settings")?.unwrap_or_default();
        if !cfg!(target_os = "macos") {
            settings.keep_awake = false;
        }
        let can_guard = client::wsl::current().is_none();
        if !can_guard || settings.guard_mib == Some(0) {
            settings.guard_mib = None;
        }
        Ok(Self {
            state: Work {
                settings,
                processors: std::thread::available_parallelism()
                    .map(|n| u16::try_from(n.get()).unwrap_or(u16::MAX))
                    .unwrap_or(1),
                can_keep_awake: cfg!(target_os = "macos"),
                can_guard,
                ..Work::default()
            },
            ..Self::default()
        })
    }

    pub(super) fn news(&self) -> News {
        News::Work(Box::new(self.state.clone()))
    }

    pub(super) fn awaiting_limit(&self) -> bool {
        !self.alarms.is_empty()
    }
}

fn working(chat: &Chat) -> bool {
    let head = chat.kept.talk.head();
    chat.kept.run.is_some()
        && chat.kept.terminal.is_none()
        && (!cfg!(windows) || chat.observable())
        && (head.status == talk::Status::Working || !head.jobs.is_empty())
}

pub(super) enum ResultOf {
    Scan(uuid::Uuid, Option<Box<crate::memory::Command>>),
    Ready {
        chat: String,
        ticket: String,
        available: bool,
    },
}

impl Engine {
    fn tell_work(&mut self) {
        self.clients
            .tell_all(&self.clients.everyone(), &self.work.news());
    }

    pub(super) fn work_settings(
        &mut self,
        before: WorkSettings,
        after: WorkSettings,
    ) -> Result<Option<Refusal>> {
        let state = &self.work.state;
        if state.settings != before {
            return Ok(Some(Refusal::Over));
        }
        if after.keep_awake && !state.can_keep_awake
            || after.guard_mib.is_some() && !state.can_guard
            || after.guard_mib == Some(0)
        {
            return Ok(Some(Refusal::Unknown));
        }
        if before == after {
            return Ok(None);
        }
        self.journal.learn("work settings", &after)?;
        self.work.state.settings = after;
        if before.guard_mib != after.guard_mib {
            self.work.guard = None;
            self.work.state.warning = None;
        }
        let usage = self.work.state.turns;
        if before.turn_limit != after.turn_limit {
            self.admit_turns();
        }
        if usage == self.work.state.turns {
            self.tell_work();
        }
        Ok(None)
    }

    pub(super) fn work_result(&mut self, result: ResultOf) -> Result<()> {
        match result {
            ResultOf::Scan(id, command) => self.scanned(id, command),
            ResultOf::Ready {
                chat,
                ticket,
                available,
            } => self.after_limit(chat, ticket, available)?,
        }
        Ok(())
    }

    pub(super) fn work_clock(&mut self, next: &mut Vec<Instant>, at: Instant, wall: Time) {
        if self.work.awaiting_limit() {
            self.resume_clock(next, at, wall);
        }
        {
            let settings = self.work.state.settings;
            let active = (settings.keep_awake || settings.guard_mib.is_some())
                && self.chats.values().any(working);
            #[cfg(target_os = "macos")]
            {
                let wanted = settings.keep_awake && active;
                if wanted != self.work.requested {
                    self.work.requested = wanted;
                    self.work.assertion = wanted.then(awake::Assertion::acquire).flatten();
                    self.work.state.awake = self.work.assertion.is_some();
                    self.work.state.awake_failed = wanted && !self.work.state.awake;
                    self.tell_work();
                }
            }
            if let Some(mib) = settings.guard_mib.filter(|_| active) {
                self.guard_clock(next, at, mib);
            } else if self.work.guard.take().is_some() && self.work.state.warning.take().is_some() {
                self.tell_work();
            }
        }
    }
}
