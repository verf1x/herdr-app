//! While the first sends await receipts, their row may exist only in
//! this window. Keep their order and recipients, never their calls.
use super::*;
use crate::composer::parked::Recipient;
use crate::shell::popout::DraftOwner;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FirstDrafts {
    folder: String,
    agent: String,
    confirmed: bool,
    /// Once the first real row arrives, this owner survives Reopen and
    /// restart. Never infer it from a later row bearing the same name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner: Option<DraftOwner>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provisional: Option<Time>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    closed: bool,
    #[serde(skip)]
    origin: Origin,
    #[serde(skip)]
    opening: Option<talk::wire::Opening>,
    sent: Vec<Submission>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Origin {
    #[default]
    Restored,
    New(u64),
    Retry,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Submission {
    agent: String,
    draft: Draft,
    /// On restart every missing receipt is uncertain. Only a deliberate
    /// edit and send in the new window can issue another request.
    #[serde(skip)]
    ticket: Option<u64>,
}

impl FirstDrafts {
    pub(crate) fn restored(folder: &str, agent: &str) -> Self {
        Self {
            folder: folder.into(),
            agent: agent.into(),
            confirmed: false,
            owner: None,
            provisional: None,
            closed: false,
            origin: Origin::Restored,
            opening: None,
            sent: Vec::new(),
        }
    }

    /// The main profile can outlive a separate window. A replacement
    /// client must not wait for, or accept, the old client's tickets.
    pub(crate) fn snapshot(&self) -> Self {
        let mut saved = self.clone();
        saved.origin = Origin::Restored;
        saved.opening = None;
        for entry in &mut saved.sent {
            entry.ticket = None;
        }
        saved
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.sent.is_empty()
    }

    pub(crate) fn unconfirmed(&mut self, owner: &DraftOwner, agent: String, draft: Draft) {
        self.owner.get_or_insert_with(|| owner.clone());
        self.sent.push(Submission {
            ticket: None,
            agent,
            draft,
        });
    }

    pub(crate) fn has(&self, owner: &DraftOwner, agent: &str) -> bool {
        self.owner.as_ref().is_some_and(|o| o.same_thread(owner))
            && self.sent.iter().any(|entry| entry.agent == agent)
    }

    pub(crate) fn take(&mut self, agent: &str) -> Draft {
        let mut draft = Draft::default();
        for entry in self.sent.extract_if(.., |entry| entry.agent == agent) {
            draft.append(entry.draft);
        }
        draft
    }

    /// An acknowledgement predating this connection cannot tell us
    /// whether a restarted engine kept an empty chat.
    pub(crate) fn reconnect(&mut self) {
        self.confirmed = false;
        self.opening = None;
    }

    pub(crate) fn closed(&mut self) {
        self.closed = true;
    }

    fn matches(&self, row: &Row, provisional: bool) -> bool {
        provisional && self.folder == row.folder && self.provisional == Some(row.first_opened())
            || self.owner.as_ref().is_some_and(|owner| owner.owns(row))
    }

    fn recipient(&self, desk: &Desk, chat: &str) -> String {
        desk.kept
            .next
            .get(chat)
            .map(|next| &next.agent)
            .or_else(|| desk.row(chat).map(|row| &row.agent))
            .unwrap_or(&self.agent)
            .clone()
    }
}

impl crate::desk::Kept {
    // Both the field and the parked drafts can have been edited after
    // submitting. Bind them before a replacement row can claim either.
    fn bind_creation(&mut self, chat: &str, owner: &DraftOwner) {
        if self.drafts.iter().any(|(id, _)| id == chat) && !self.draft_owners.contains_key(chat) {
            let field = match self.next.get(chat) {
                Some(next) => owner.clone().for_agent(&next.agent),
                None => owner.clone(),
            };
            self.draft_owners.insert(chat.into(), field);
        }
        for parked in self
            .parked
            .iter_mut()
            .filter(|p| p.chat == chat && p.owner.is_none())
        {
            parked.bind(owner.clone());
        }
    }

    /// A locally created row can have a different timestamp from the
    /// engine's. Bind it once, while this client still owns the creation.
    pub(crate) fn observe_first(&mut self, row: &Row, provisional: bool) -> bool {
        let chat = &row.chat;
        let mut changed = false;
        let group = self.first_drafts.get_mut(chat);
        if let Some(group) = group
            && group.owner.is_none()
            && group.folder == row.folder
            && !group.closed
            // Unnumbered rows are local previews. A real engine always
            // numbers an opening, and only its private proof identifies it.
            && row.opening == 0
            && (provisional && group.confirmed && matches!(group.origin, Origin::New(_))
                || group.provisional == Some(row.first_opened()))
        {
            group.owner = Some(DraftOwner::new(row, None));
            group.provisional = None;
            changed = true;
        }
        if self
            .first_drafts
            .get(chat)
            .is_some_and(|group| group.owner.is_none() && group.provisional.is_none())
            && !self.draft_owners.contains_key(chat)
            && self.drafts.iter().any(|(id, _)| id == chat)
        {
            // Older profiles lack even a local creation timestamp. Treat
            // later edits as part of the unverified first field too.
            let group = &self.first_drafts[chat];
            let to = self
                .first_for
                .entry(chat.clone())
                .or_insert_with(|| Recipient::new(group.folder.clone(), group.agent.clone()))
                .clone();
            self.park_draft(chat.clone(), to);
        }
        let owner = self
            .first_drafts
            .get(chat)
            .and_then(|g| g.owner.clone())
            .or_else(|| self.draft_owners.get(chat).cloned());
        if provisional && let Some(owner) = &owner {
            self.bind_creation(chat, owner);
        }
        changed |= self.identify_first(chat, owner);
        changed
    }
}

impl Model {
    pub(super) fn creating(&mut self, chat: &str, ticket: u64) {
        let Some(row) = self.desk.row(chat) else {
            return;
        };
        let group = FirstDrafts {
            origin: Origin::New(ticket),
            provisional: Some(row.first_opened()),
            ..FirstDrafts::restored(&row.folder, &row.agent)
        };
        self.desk.kept.first_drafts.insert(chat.into(), group);
    }

    pub(crate) fn target_opening(&self, chat: &str) -> talk::wire::Opening {
        let generation = self.revisions.latest[0];
        let row = self.desk.row(chat);
        if self.desk.provisional(chat)
            && let Some(group) = self.desk.kept.first_drafts.get(chat)
        {
            if let Some(opening) = group.opening {
                return opening;
            }
            if let Origin::New(ticket) = group.origin {
                return talk::wire::Opening {
                    generation,
                    opening: 0,
                    creating: Some(ticket),
                };
            }
        }
        talk::wire::Opening {
            generation,
            opening: row.map_or(0, |row| row.opening),
            creating: None,
        }
    }

    pub(super) fn verified_copy(&self, chat: &str, ticket: u64) -> bool {
        // Standalone views have no numbered openings. A live client needs
        // the private evidence before sending even the question's title.
        !self.awaiting_rows.contains_key(chat)
            && (self.desk.has_list() && self.revisions.latest[0] == 0
                || self.desk.kept.first_drafts.get(chat).is_some_and(|g| {
                    g.origin == Origin::New(ticket) && g.opening == Some(self.target_opening(chat))
                }))
    }

    pub(super) fn created(
        &mut self,
        ticket: u64,
        opening: talk::wire::Opening,
        original: Time,
        cx: &mut Context<Self>,
    ) {
        let Some((chat, group)) = self
            .desk
            .kept
            .first_drafts
            .iter_mut()
            .find(|(_, g)| g.origin == Origin::New(ticket))
        else {
            return;
        };
        let chat = chat.clone();
        let owner = DraftOwner::created(&chat, &group.folder, &group.agent, original);
        group.opening = Some(opening);
        group.owner = Some(owner.clone());
        group.confirmed = true;
        self.desk.kept.bind_creation(&chat, &owner);
        self.release_rows(cx);
        self.save(cx);
    }

    // The list can overtake a private acknowledgement. An id and a folder
    // alone authorize neither a future send nor restoring the current field.
    pub(super) fn wait_for_creations(&mut self, rows: &mut Vec<Row>, gone: &mut Vec<String>) {
        if self.desk.kept.first_drafts.is_empty() {
            return;
        }
        let pending = |chat: &str| {
            self.desk
                .kept
                .first_drafts
                .get(chat)
                .filter(|g| g.owner.is_none() && g.provisional.is_some())
        };
        for chat in gone.extract_if(.., |id| pending(id).is_some()) {
            self.awaiting_rows.insert(chat, None);
        }
        for row in rows.extract_if(.., |r| {
            pending(&r.chat).is_some_and(|g| {
                r.opening != 0 || !g.confirmed && g.provisional != Some(r.first_opened())
            })
        }) {
            self.awaiting_rows.insert(row.chat.clone(), Some(row));
        }
    }

    pub(super) fn release_rows(&mut self, cx: &mut Context<Self>) {
        let groups = &self.desk.kept.first_drafts;
        let (mut ready, mut gone) = (vec![], vec![]);
        for (chat, row) in self.awaiting_rows.extract_if(.., |chat, _| {
            groups.get(chat).is_none_or(|g| g.owner.is_some())
        }) {
            match row {
                Some(row) => ready.push(row),
                None => gone.push(chat),
            }
        }
        if !ready.is_empty() || !gone.is_empty() {
            self.apply_rows(ready, gone, cx);
        }
    }

    /// Move the draft into the ordered group or leave it with its own call.
    pub(super) fn first_draft(&mut self, chat: &str, ticket: u64, draft: Draft) -> Option<Draft> {
        let Some(row) = self.desk.row(chat) else {
            return Some(draft);
        };
        if let Some(group) = self.desk.kept.first_drafts.get(chat) {
            if !group.matches(row, self.desk.provisional(chat)) {
                return Some(draft);
            }
        } else {
            // Pressing Enter again after a refusal doesn't issue another
            // New. The original empty row can still disappear on restart.
            if !row.copy
                && (row.turn != 0
                    || row.session.is_some()
                    || row.parent.is_some()
                    || row.terminal.is_some()
                    || row.reading)
            {
                return Some(draft);
            }
            let group = FirstDrafts {
                origin: Origin::Retry,
                confirmed: true,
                owner: Some(DraftOwner::new(row, None)),
                ..FirstDrafts::restored(&row.folder, &row.agent)
            };
            self.desk.kept.first_drafts.insert(chat.into(), group);
        }
        // A creation receipt can arrive between two sends. Keep them
        // together until all the outstanding messages have a result.
        let agent = self.desk.kept.first_drafts[chat].recipient(&self.desk, chat);
        let group = self.desk.kept.first_drafts.get_mut(chat).unwrap();
        group.sent.push(Submission {
            ticket: Some(ticket),
            agent,
            draft,
        });
        None
    }

    pub(super) fn creation_received(&mut self, ticket: u64, cx: &mut Context<Self>) {
        if let Some(group) = self
            .desk
            .kept
            .first_drafts
            .values_mut()
            .find(|g| g.origin == Origin::New(ticket))
        {
            group.confirmed = true;
            self.save(cx);
        }
    }

    pub(super) fn first_receipt(
        &mut self,
        chat: &str,
        ticket: u64,
        sent: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(group) = self.desk.kept.first_drafts.get_mut(chat) else {
            return;
        };
        let Some(at) = group
            .sent
            .iter()
            .position(|entry| entry.ticket == Some(ticket))
        else {
            return;
        };
        if sent {
            group.confirmed = true;
            group.sent.remove(at);
            self.save(cx);
        } else {
            group.sent[at].ticket = None;
        }
    }

    pub(super) fn reconcile_first_drafts(&mut self, cx: &mut Context<Self>) {
        let ready = self.desk.has_list();
        let mut changed = false;
        for (chat, mut group) in std::mem::take(&mut self.desk.kept.first_drafts) {
            if group.origin == Origin::Restored && !ready {
                self.desk.kept.first_drafts.insert(chat, group);
                continue;
            }
            let row = self.desk.row(&chat);
            let provisional = self.desk.provisional(&chat);
            let same = row.is_none_or(|r| group.matches(r, provisional));
            if ready && !group.confirmed && row.is_some() && same && !provisional {
                group.confirmed = true;
                changed = true;
            }
            if group.sent.iter().any(|entry| entry.ticket.is_some()) {
                // A late refusal can still precede one already returned. A
                // positive receipt removes just that entry from the group.
                self.desk.kept.first_drafts.insert(chat, group);
                continue;
            }
            // A restarted engine may recall that New succeeded but no
            // longer know its opening. Wait only for a proven live creation.
            let numbered = self.revisions.latest[0] != 0;
            let unresolved = group.owner.is_none()
                && (self.awaiting_rows.contains_key(&chat)
                    || numbered
                        && group.provisional.is_some()
                        && (group.confirmed || group.origin == Origin::Restored));
            if unresolved || ready && numbered && provisional && group.opening.is_none() {
                group.confirmed = false;
            }
            let agent = group.recipient(&self.desk, &chat);
            // Group by destination in submission order, even when the
            // current field already belongs to a different recipient.
            let available = same && !(group.closed && row.is_none());
            let uncertain = group.origin == Origin::Restored && !group.sent.is_empty();
            // A positive receipt may precede the first real row. Until
            // that row arrives the provisional timestamp is not an owner.
            let waiting = matches!(group.origin, Origin::New(id) if self.asked.contains_key(&id))
                || if group.confirmed {
                    provisional && !group.closed
                } else {
                    !ready
                };
            changed |= !group.sent.is_empty() || !waiting || !available;
            let mut replies = BTreeMap::<String, Draft>::new();
            for entry in group.sent.drain(..) {
                replies.entry(entry.agent).or_default().append(entry.draft);
            }
            for (recipient, draft) in replies {
                let here = recipient == agent && available;
                let owner = group.owner.clone().map(|o| o.for_agent(&recipient));
                let mut saved = Parked::first(
                    if available || owner.is_some() {
                        chat.clone()
                    } else {
                        String::new()
                    },
                    group.folder.clone(),
                    recipient,
                    draft,
                );
                saved.owner = owner;
                if here {
                    self.desk
                        .kept
                        .first_for
                        .insert(chat.clone(), saved.recipient());
                    self.desk.put_back(Some(&chat), saved.draft);
                    if self.desk.page.chat() == Some(&chat) && self.edit().is_none() {
                        self.restore_field(cx);
                    }
                } else {
                    // A missing creation will give its own instructions
                    // after the parked draft moves to the new thread page.
                    if group.confirmed || waiting || saved.chat.is_empty() {
                        self.first_draft_notice(&saved.chat, cx);
                    }
                    self.desk.kept.parked.push(saved);
                }
            }
            if waiting && available {
                self.desk.kept.first_drafts.insert(chat, group);
                continue;
            }
            if !group.confirmed && available {
                if unresolved && self.desk.draft_for(&chat).is_some() {
                    let to = self
                        .desk
                        .kept
                        .first_for
                        .entry(chat.clone())
                        .or_insert_with(|| Recipient::new(group.folder.clone(), agent.clone()))
                        .clone();
                    self.desk.kept.park_draft(chat.clone(), to);
                }
                self.missing_creation(&chat, group.folder, agent, cx);
            }
            if uncertain {
                self.say(tr::ACTION_NOT_CONFIRMED.get().into(), cx);
            }
        }
        if changed {
            self.save(cx);
        }
    }

    fn missing_creation(
        &mut self,
        chat: &str,
        folder: String,
        agent: String,
        cx: &mut Context<Self>,
    ) {
        // A prepared agent can answer Watch without ever having a row.
        // Only a deliberate retry should create the missing conversation.
        self.positions.forget(chat);
        self.open.retain(|o| o.chat != chat);
        self.coming.retain(|c| c != chat);
        self.unwatch(chat.into());
        if self.desk.page.chat() == Some(chat) {
            let issue = self.field_issue.take();
            self.go(Page::New, cx);
            self.field_issue = issue;
        }
        self.return_first_draft(chat, folder, agent, cx);
        self.field_errors.remove(chat);
        self.desk.take_out(chat);
    }
}
