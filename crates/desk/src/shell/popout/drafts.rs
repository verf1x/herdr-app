//! Match unsent messages to their original thread, including through a
//! restart. Only a deliberate exchange may move a missing thread’s message to New.
use super::*;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DraftOwner {
    #[serde(flatten)]
    thread: Thread,
    agent: String,
    temporary: bool,
    /// A receipt only has to recognize this exact field, even if a later
    /// edit has the same words. Neither snapshot nor receipt copies the text.
    #[serde(skip)]
    version: Arc<()>,
}

impl DraftOwner {
    pub(crate) fn created(chat: &str, folder: &str, agent: &str, opened: talk::Time) -> Self {
        Self {
            thread: Thread {
                chat: chat.into(),
                folder: folder.into(),
                opened,
            },
            agent: agent.into(),
            temporary: true,
            version: Arc::default(),
        }
    }

    pub(crate) fn new(row: &Row, next: Option<&NextAgent>) -> Self {
        Self {
            thread: Thread::of(row),
            agent: next.map_or(&row.agent, |next| &next.agent).clone(),
            temporary: Self::temporary(row),
            version: Arc::default(),
        }
    }

    pub(super) fn field(row: &Row, kept: &Kept) -> Self {
        let mut owner = Self::new(row, kept.next.get(&row.chat));
        if let Some(field) = kept.draft_owners.get(&row.chat).filter(|o| o.owns(row)) {
            owner.version = field.version.clone();
        }
        owner
    }

    fn temporary(row: &Row) -> bool {
        (row.copy || row.temporary)
            && row.status != talk::Status::Blocked
            && row.child_asks.is_empty()
    }

    pub(crate) fn owns(&self, row: &Row) -> bool {
        // Both the agent and the Git checkout can change during a thread.
        // The working folder belongs to the original creation.
        self.thread.owns(row)
    }

    // A provisional session row keeps the last list position until the
    // engine confirms its identity and possibly redirects to another ID.
    pub(crate) fn recovering(&self, folder: &str) -> Option<talk::Time> {
        (self.thread.folder == folder).then_some(self.thread.opened)
    }

    pub(crate) fn same_thread(&self, other: &Self) -> bool {
        self.thread == other.thread
    }

    pub(crate) fn for_agent(mut self, agent: &str) -> Self {
        self.agent = agent.into();
        self
    }

    pub(crate) fn matches(&self, row: &Row, next: Option<&NextAgent>) -> bool {
        self.owns(row) && self.agent == *next.map_or(&row.agent, |next| &next.agent)
    }

    /// Keep a refused submission out of a field now belonging to a
    /// different thread or agent. The original owner may still return.
    pub(crate) fn park(self, draft: Draft) -> Parked {
        let mut saved = self.clone().message(draft, vec![]);
        saved.chat.clone_from(&self.thread.chat);
        saved.owner = Some(self);
        saved
    }

    pub(crate) fn private(mut self) -> Self {
        self.temporary = false;
        self
    }

    pub(crate) fn available(&self, model: &Model, folder: &str, agent: &str) -> bool {
        self.temporary
            && self.thread.folder == folder
            && self.agent == agent
            && !model.windows.children.contains_key(&self.thread.chat)
            && model
                .desk
                .row(&self.thread.chat)
                .is_none_or(|r| !self.owns(r))
            && !model.closing_chat(&self.thread.chat)
    }

    fn message(self, draft: Draft, chips: Vec<Chip>) -> Parked {
        Parked::message(self.thread.folder, self.agent, draft, chips)
    }
}

pub(crate) struct ClosingField {
    slot: Option<String>,
    version: Arc<()>,
}

impl ClosingField {
    pub(crate) fn accepted(self, chat: &str, kept: &mut Kept) {
        let current = |owner: &DraftOwner| Arc::ptr_eq(&owner.version, &self.version);
        if let Some(key) = self.slot {
            if let Some(slot) = kept.window_drafts.get_mut(&key)
                && slot.owner.as_ref().is_some_and(current)
            {
                slot.draft = Draft::default();
                slot.chips.clear();
                slot.answer_for = None;
                slot.first_for = None;
                if slot.empty() {
                    kept.window_drafts.remove(&key);
                }
            }
        } else if kept.draft_owners.get(chat).is_some_and(current) {
            kept.draft_owners.remove(chat);
            kept.drafts.retain(|(id, _)| id != chat);
            kept.chips.remove(chat);
            kept.answer_for.remove(chat);
        } else {
            // A recycled ID may already have displaced this exact field.
            kept.parked
                .retain(|p| !p.owner.as_ref().is_some_and(current));
        }
    }
}

impl WindowDraft {
    fn take_field(&mut self, owner: DraftOwner) -> Parked {
        // A missing empty thread can no longer be reopened to reconcile
        // first sends. An explicit exchange in New still takes them before
        // later edits, and only for the recipient of each submission.
        let mut draft = Draft::default();
        let mut first = false;
        let mut chips = vec![];
        if let Some(group) = &mut self.first_drafts
            && group.has(&owner, &owner.agent)
        {
            draft = group.take(&owner.agent);
            first = true;
            if group.is_empty() {
                self.first_drafts = None;
            }
        }
        if self.answer_for.is_none() && self.owner.as_ref() == Some(&owner) {
            draft.append(std::mem::take(&mut self.draft));
            chips = std::mem::take(&mut self.chips);
            first |= self.first_for.take().is_some();
        }
        let mut saved = owner.message(draft, chips);
        saved.first = first;
        saved
    }

    pub(super) fn empty(&self) -> bool {
        self.draft.is_empty()
            && self.parked.is_empty()
            && self.first_drafts.is_none()
            && self.recovered.is_none()
            && self.unconfirmed.is_empty()
            && self.notes.all.is_empty()
            && self.notes.begun.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Lost {
    Main(String, DraftOwner),
    Separate(String, DraftOwner, Option<usize>),
}

impl Model {
    pub(crate) fn lost_message(&self, folder: &str, agent: &str) -> Option<Lost> {
        let kept = &self.desk.kept;
        if self.windows.single() || self.desk.page != Page::New || !self.desk.has_list() {
            return None;
        }
        for (chat, owner) in &kept.draft_owners {
            if owner.available(self, folder, agent)
                && !kept.answer_for.contains_key(chat)
                && self.desk.draft_for(chat).is_some()
            {
                return Some(Lost::Main(chat.clone(), owner.clone()));
            }
        }
        kept.window_drafts.iter().find_map(|(key, slot)| {
            let owner = slot.owner.as_ref()?;
            if slot
                .first_drafts
                .as_ref()
                .is_some_and(|group| group.has(owner, agent))
            {
                let target = owner.clone().for_agent(agent);
                if target.available(self, folder, agent) {
                    return Some(Lost::Separate(key.clone(), target, None));
                }
            }
            if slot.answer_for.is_none()
                && !slot.draft.is_empty()
                && owner.available(self, folder, agent)
            {
                return Some(Lost::Separate(key.clone(), owner.clone(), None));
            }
            slot.parked.iter().enumerate().find_map(|(i, p)| {
                let owner = p.owner.as_ref()?;
                owner
                    .available(self, folder, agent)
                    .then(|| Lost::Separate(key.clone(), owner.clone(), Some(i)))
            })
        })
    }
}

impl Lost {
    pub(crate) fn take(self, kept: &mut Kept) -> Option<Parked> {
        match self {
            Self::Main(chat, owner) => {
                let at = kept.drafts.iter().position(|(id, _)| id == &chat)?;
                kept.draft_owners.remove(&chat);
                kept.next.remove(&chat);
                let draft = kept.drafts.remove(at).1;
                let chips = kept.chips.remove(&chat).unwrap_or_default();
                Some(owner.message(draft, chips))
            }
            Self::Separate(key, owner, parked) => {
                let slot = kept.window_drafts.get_mut(&key)?;
                let message = if let Some(i) = parked {
                    slot.parked.remove(i)
                } else {
                    slot.take_field(owner)
                };
                if slot.empty() {
                    kept.window_drafts.remove(&key);
                }
                Some(message)
            }
        }
    }
}

impl Kept {
    /// Unconfirmed words of a thread that may vanish can move to New. A
    /// recovered queue edit, question or review note must stay in its own
    /// conversation.
    pub(crate) fn identify_window_messages(&mut self) {
        for slot in self.window_drafts.values_mut() {
            let Some(owner) = slot.owner.as_ref().filter(|o| o.temporary) else {
                continue;
            };
            for parked in &mut slot.parked {
                if parked.first && parked.owner.as_ref().is_some_and(|o| o.same_thread(owner)) {
                    parked.bind(owner.clone());
                }
            }
            for (to, draft) in slot.unconfirmed.drain(..) {
                let group = slot.first_drafts.get_or_insert_with(|| {
                    FirstDrafts::restored(&owner.thread.folder, &owner.agent)
                });
                group.unconfirmed(owner, to.agent, draft);
            }
        }
    }

    pub(crate) fn closing_field(
        &mut self,
        row: &Row,
        slot: Option<String>,
    ) -> Option<ClosingField> {
        if !row.copy {
            return None;
        }
        let owner = match &slot {
            Some(key) => self.window_drafts.get(key)?.owner.as_ref()?,
            None => self.draft_owners.get(&row.chat)?,
        };
        if !owner.owns(row) {
            return None;
        }
        let version = owner.version.clone();
        if slot.is_none() {
            self.hold_field(&row.chat);
        }
        Some(ClosingField { slot, version })
    }

    // An optimistic close may be refused. Move the field out of the
    // active list until its receipt or the next confirmed list arrives.
    fn hold_field(&mut self, chat: &str) {
        let Some(mut owner) = self.draft_owners.remove(chat) else {
            return;
        };
        let Some(at) = self.drafts.iter().position(|(id, _)| id == chat) else {
            return;
        };
        let (chat, draft) = self.drafts.remove(at);
        let chips = self.chips.remove(&chat).unwrap_or_default();
        let held = self.answer_for.remove(&chat).is_none();
        owner.temporary &= held;
        let mut saved = owner.clone().message(draft, chips);
        saved.first = self.first_for.remove(&chat).is_some();
        saved.chat = chat;
        saved.owner = Some(owner);
        saved.held = held;
        self.parked.push(saved);
    }

    pub(crate) fn check_draft_owner(&mut self, row: &Row) {
        let chat = &row.chat;
        if talk::snapshot::is_view(chat) {
            return;
        }
        // A first message sent by another client makes this a journalled
        // thread. Earlier fields in either window now wait for Reopen too.
        if !row.temporary && !row.copy {
            let permanent = |owner: &mut DraftOwner| {
                if owner.owns(row) {
                    owner.temporary = false;
                }
            };
            for slot in self.window_drafts.values_mut() {
                if let Some(owner) = &mut slot.owner {
                    permanent(owner);
                }
                slot.parked
                    .iter_mut()
                    .filter_map(|p| p.owner.as_mut())
                    .for_each(permanent);
            }
            self.parked
                .iter_mut()
                .filter_map(|p| p.owner.as_mut())
                .for_each(permanent);
        }
        if let Some(owner) = self.draft_owners.get_mut(chat) {
            if owner.owns(row) {
                owner.temporary = DraftOwner::temporary(row);
                return;
            }
            self.next.remove(chat);
            self.hold_field(chat);
        }
        if self.drafts.iter().any(|(id, _)| id == chat) {
            // Fields typed before the engine confirmed creation, and older
            // profiles which did not yet record the origin of a field.
            self.draft_owners
                .insert(chat.clone(), DraftOwner::new(row, self.next.get(chat)));
            return;
        }
        if let Some(at) = self
            .parked
            .iter()
            .position(|p| p.held && p.owner.as_ref().is_some_and(|o| o.owns(row)))
        {
            let field = &mut self.parked[at];
            let agent = self.next.get(chat).map_or(&row.agent, |next| &next.agent);
            if self.drafts.len() >= DRAFTS
                || field.owner.as_ref().is_some_and(|o| o.agent != *agent)
            {
                // Leave this one available via Take draft in its own
                // thread. A refusal must not evict a newer active field.
                field.held = false;
                return;
            }
            let saved = self.parked.remove(at);
            if saved.first {
                self.first_for.insert(chat.clone(), saved.recipient());
            }
            let owner = saved.owner.expect("held field");
            if !saved.chips.is_empty() {
                self.chips.insert(chat.clone(), saved.chips);
            }
            self.drafts.push((chat.clone(), saved.draft));
            self.draft_owners.insert(chat.clone(), owner);
        }
    }

    /// Older profiles did not record an owner. Names of threads are random,
    /// so such a slot belongs to the thread it is saved under.
    pub(crate) fn window_slot(&self, row: &Row) -> Option<&String> {
        self.window_drafts.iter().find_map(|(key, slot)| {
            slot.owner
                .as_ref()
                .map_or(*key == row.chat, |owner| owner.owns(row))
                .then_some(key)
        })
    }
}
