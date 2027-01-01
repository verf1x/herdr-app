//! A single reviewed prompt, with a separate five-second grace period and
//! receipt for each destination. The source draft never leaves its page.
use super::*;
use crate::words::{agent_access, called};
use talk::dispatch::{Destination, When};
use talk::wire::AgentRow;

mod review;
pub(crate) use review::open;

#[derive(Default)]
pub(super) struct Batch {
    text: String,
    receipts: Vec<Receipt>,
    pub(super) pending: BTreeMap<u64, usize>,
    generation: u64,
}

struct Receipt {
    target: Target,
    id: String,
    state: State,
}

#[derive(Clone, Copy)]
enum State {
    Creating(Time),
    Scheduling,
    Accepted,
    Refused(&'static str),
    Unknown,
}

struct Source {
    draft: DraftTarget,
    to: Destination,
    generation: u64,
    ceiling: Access,
    text: String,
}

struct Target {
    chat: String,
    title: String,
    detail: String,
    to: Destination,
    /// Absent only for a new conversation with a fresh random id.
    existing: Option<(Time, u64, talk::wire::Opening)>,
}

impl Target {
    fn new(agent: &AgentRow, folder: &str, model: Option<&str>) -> Self {
        let to = Destination {
            agent: agent.agent.clone(),
            folder: folder.into(),
            session: None,
            settings: Settings {
                access: Some(Access::Plan),
                model: model.map(str::to_owned),
                ..Default::default()
            },
        };
        Self {
            chat: new_id(),
            title: format!(
                "{} · {}",
                agent.name,
                model.unwrap_or_else(|| tr::AS_CONFIGURED.get())
            ),
            detail: format!("{} · {}", tr::READ_ONLY.get(), folder),
            existing: None,
            to,
        }
    }

    fn from_row(row: &Row, agent: &AgentRow, opening: talk::wire::Opening) -> Self {
        let access = agent_access(Some(&row.agent), row.settings.allows()).0;
        let model = row
            .settings
            .model
            .as_deref()
            .unwrap_or_else(|| tr::AS_CONFIGURED.get());
        Self {
            chat: row.chat.clone(),
            title: called(&row.title),
            detail: format!("{} · {model} · {access} · {}", agent.name, row.folder),
            to: Destination::from(row),
            existing: Some((row.opened, row.turn, opening)),
        }
    }

    fn still_there(&self, model: &Model) -> bool {
        let Some(row) = model.desk.row(&self.chat) else {
            return false;
        };
        row.agent == self.to.agent
            && row.folder == self.to.folder
            && self.existing.is_none_or(|(opened, _, opening)| {
                opened == row.opened && opening == model.target_opening(&self.chat)
            })
            && self
                .to
                .session
                .as_ref()
                .is_none_or(|s| Some(s) == row.session.as_ref())
    }

    fn supported(&self, model: &Model) -> bool {
        let Some(agent) = model.desk.agent(&self.to.agent).filter(|a| a.installed) else {
            return false;
        };
        if !supports(agent, self.to.settings.allows()) {
            return false;
        }
        let row = model.desk.row(&self.chat);
        if let Some((opened, turn, opening)) = self.existing {
            return row.is_some_and(|r| {
                r.opened == opened
                    && r.turn == turn
                    && opening == model.target_opening(&self.chat)
                    && model.available(r)
                    && Destination::from(r) == self.to
            });
        }
        self.to
            .settings
            .model
            .as_ref()
            .is_none_or(|id| agent.models.iter().any(|m| &m.id == id))
            && row.is_none_or(|r| {
                r.turn == 0 && model.available(r) && Destination::from(r) == self.to
            })
    }
}

fn supports(agent: &AgentRow, access: Access) -> bool {
    agent
        .acp
        .as_ref()
        .is_none_or(|info| info.modes.contains(&access))
}

impl Model {
    pub(crate) fn has_receipts(&self) -> bool {
        !self.share.receipts.is_empty()
    }

    fn share_source(&self) -> Option<Source> {
        let draft = self.draft_target()?;
        let to = self.schedule_target()?;
        let current = self.desk.draft();
        let key = self.desk.page.chat().unwrap_or_default();
        if !current.files.is_empty()
            || !dispatch::ordinary(&current.text, &[])
            || self
                .desk
                .kept
                .chips
                .get(key)
                .is_some_and(|list| !list.is_empty())
            || to.folder.is_empty()
            || to.folder.starts_with("hc://")
        {
            return None;
        }
        let ceiling = if self.desk.page == Page::New {
            self.desk.in_force().allows()
        } else {
            to.settings.allows()
        };
        Some(Source {
            draft,
            to,
            generation: self.share.generation,
            ceiling,
            text: current.text,
        })
    }

    fn available(&self, row: &Row) -> bool {
        !snapshot::is_view(&row.chat)
            && !row.folder.is_empty()
            && !row.folder.starts_with("hc://")
            && row.live.is_none()
            && row.terminal.is_none()
            && !row.copy
            && !row.reading
            && row.recipients.is_empty()
            && row.child_asks.is_empty()
            && matches!(row.status, Status::Idle | Status::Working)
            && !self.editing(&row.chat)
            && !self.open.iter().any(|o| {
                o.chat == row.chat && {
                    let h = &o.head;
                    h.hold.is_some() || !h.asks.is_empty() || h.queue_paused || h.has_schedule()
                }
            })
    }

    fn recipients(&self, source: &Source) -> Vec<Target> {
        let mut choices = Vec::new();
        for row in self.desk.rows() {
            if self.available(row)
                && row.settings.allows() <= source.ceiling
                && let Some(a) = self.desk.agent(&row.agent).filter(|a| a.installed)
                && supports(a, row.settings.allows())
            {
                choices.push(Target::from_row(row, a, self.target_opening(&row.chat)));
            }
        }
        for agent in self
            .desk
            .agents
            .iter()
            .filter(|a| a.installed && supports(a, Access::Plan))
        {
            if agent.models.is_empty() {
                choices.push(Target::new(agent, &source.to.folder, None));
            }
            let mut seen = std::collections::BTreeSet::new();
            for model in &agent.models {
                if !model.id.is_empty() && seen.insert(&model.id) {
                    choices.push(Target::new(agent, &source.to.folder, Some(&model.id)));
                }
            }
        }
        choices
    }

    fn share_text(&mut self, source: Source, targets: Vec<Target>, cx: &mut Context<Self>) {
        if self.has_receipts()
            || targets.is_empty()
            || !self.share_source().is_some_and(|s| {
                s.generation == source.generation
                    && s.draft == source.draft
                    && s.to == source.to
                    && s.text == source.text
                    && s.ceiling == source.ceiling
            })
        {
            self.say(tr::LATER_CHANGED.get().into(), cx);
            return;
        }
        self.share.text = source.text;
        let clicked = now();
        for target in targets {
            let existing = target.existing.is_some();
            let valid = target.supported(self) && target.to.settings.allows() <= source.ceiling;
            let index = self.share.receipts.len();
            self.share.receipts.push(Receipt {
                target,
                id: new_id(),
                state: State::Refused(tr::QUEUE_CHANGED.get()),
            });
            if !valid {
                continue;
            }
            if existing {
                self.schedule_copy(index, When::Undo(clicked), None);
            } else {
                let receipt = &self.share.receipts[index];
                let to = &receipt.target.to;
                let id = self.request(Request::New {
                    chat: receipt.target.chat.clone(),
                    agent: to.agent.clone(),
                    folder: to.folder.clone(),
                    settings: to.settings.clone(),
                });
                self.share.receipts[index].state = State::Creating(clicked);
                self.share.pending.insert(id, index);
            }
        }
        cx.notify();
    }

    fn schedule_copy(&mut self, index: usize, when: When, creating: Option<u64>) {
        let receipt = &self.share.receipts[index];
        let target = match creating {
            Some(ticket) => talk::wire::Opening {
                generation: self.revisions.latest[0],
                opening: 0,
                creating: Some(ticket),
            },
            None => self.target_opening(&receipt.target.chat),
        };
        let id = (self.transport)(
            Request::Schedule {
                chat: receipt.target.chat.clone(),
                to: Box::new(receipt.target.to.clone()),
                message: Message {
                    id: receipt.id.clone(),
                    text: self.share.text.clone(),
                    ..Default::default()
                },
                when,
            },
            Some(target),
        );
        self.share.receipts[index].state = State::Scheduling;
        self.share.pending.insert(id, index);
    }

    pub(super) fn share_reply(&mut self, to: u64, error: Option<Refusal>, cx: &mut Context<Self>) {
        let Some(index) = self.share.pending.remove(&to) else {
            return;
        };
        let receipt = &self.share.receipts[index];
        let state = match (receipt.state, error) {
            (_, Some(Refusal::Restarting | Refusal::Unconfirmed)) => State::Unknown,
            (_, Some(Refusal::NotReceived)) => State::Refused(tr::REQUEST_NOT_RECEIVED.get()),
            (_, Some(Refusal::MissingFolder)) => State::Refused(tr::FOLDER_IS_GONE.get()),
            (_, Some(Refusal::FolderUnavailable)) => State::Refused(tr::FOLDER_UNAVAILABLE.get()),
            (_, Some(Refusal::InUse)) => State::Refused(tr::OPEN_IN_ANOTHER_PROGRAM.get()),
            (_, Some(Refusal::InTerminal)) => State::Refused(tr::OPEN_IN_TERMINAL_HINT.get()),
            (_, Some(_)) => State::Refused(tr::QUEUE_CHANGED.get()),
            (State::Creating(clicked), None) => {
                // A failed New must never send into an existing conversation.
                // A late reply cannot extend the person's original click.
                let when = When::Undo(clicked);
                if receipt.target.supported(self) && when.deadline(now()).is_some() {
                    self.schedule_copy(index, when, Some(to));
                    cx.notify();
                    return;
                }
                State::Refused(tr::QUEUE_CHANGED.get())
            }
            (State::Scheduling, None) => State::Accepted,
            _ => return,
        };
        self.share.receipts[index].state = state;
        if !matches!(state, State::Accepted)
            && self.over.as_ref().is_none_or(|o| o.of != "share-text")
        {
            self.say(tr::SHARE_CHECK.get().into(), cx);
        }
        cx.notify();
    }

    pub(super) fn share_interrupted(&mut self) {
        self.share.generation = self.share.generation.wrapping_add(1);
        for (_, index) in std::mem::take(&mut self.share.pending) {
            self.share.receipts[index].state = State::Unknown;
        }
    }
}
