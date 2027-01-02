//! An explicit swap keeps both drafts. A different chat, project or
//! recipient must never inherit the parked files.
use super::*;
use crate::shell::popout::{DraftOwner, Lost};
use chips::Chip;
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Parked {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) owner: Option<DraftOwner>,
    /// Move an active field aside until its owner is known again.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) held: bool,
    pub(crate) chat: String,
    folder: String,
    agent: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) first: bool,
    pub(crate) draft: Draft,
    pub(crate) chips: Vec<Chip>,
    selection: Range<usize>,
    reversed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Recipient {
    folder: String,
    agent: String,
}

impl Recipient {
    pub(crate) fn new(folder: String, agent: String) -> Self {
        Self { folder, agent }
    }
}

impl Parked {
    pub(crate) fn bind(&mut self, owner: DraftOwner) {
        self.owner = Some(owner.for_agent(&self.agent));
    }

    pub(crate) fn message(folder: String, agent: String, draft: Draft, chips: Vec<Chip>) -> Self {
        Self {
            chips,
            ..Self::new(String::new(), folder, agent, draft)
        }
    }

    pub(crate) fn new(chat: String, folder: String, agent: String, draft: Draft) -> Self {
        let end = draft.text.len();
        Self {
            chat,
            folder,
            agent,
            draft,
            selection: end..end,
            ..Default::default()
        }
    }

    pub(crate) fn recipient(&self) -> Recipient {
        Recipient {
            folder: self.folder.clone(),
            agent: self.agent.clone(),
        }
    }

    pub(crate) fn first(chat: String, folder: String, agent: String, draft: Draft) -> Self {
        Self {
            first: true,
            ..Self::new(chat, folder, agent, draft)
        }
    }
}

#[derive(PartialEq)]
enum Choice {
    Parked(usize),
    Lost(Lost),
}

impl crate::desk::Desk {
    pub(crate) fn same_recipient(&self, chat: &str, to: &Recipient) -> bool {
        self.row(chat).is_some_and(|r| {
            let agent = self
                .kept
                .next
                .get(chat)
                .map_or(&r.agent, |next| &next.agent);
            r.folder == to.folder && *agent == to.agent
        })
    }
}

impl crate::desk::Kept {
    pub(crate) fn has_first_submissions(&self) -> bool {
        !self.first_drafts.is_empty()
            || !self.first_for.is_empty()
            || self
                .parked
                .iter()
                .any(|p| p.first && p.owner.is_none() && !p.chat.is_empty())
    }

    /// Older profiles did not tie returned first messages to a creation.
    /// Without that evidence they can only be offered explicitly in New.
    pub(crate) fn identify_first(&mut self, chat: &str, owner: Option<DraftOwner>) -> bool {
        let mut changed = false;
        if let Some(to) = self.first_for.get(chat)
            && !self.draft_owners.contains_key(chat)
        {
            if let Some(owner) = &owner {
                self.draft_owners
                    .insert(chat.into(), owner.clone().for_agent(&to.agent));
            } else {
                self.park_draft(chat.into(), to.clone());
            }
            changed = true;
        }
        for parked in self
            .parked
            .iter_mut()
            .filter(|p| p.first && p.chat == chat && p.owner.is_none())
        {
            if let Some(owner) = &owner {
                parked.owner = Some(owner.clone().for_agent(&parked.agent));
            } else {
                parked.chat.clear();
            }
            changed = true;
        }
        changed
    }

    /// An empty chat can disappear on restart even after every receipt
    /// arrived. The words are already in the field or parked, so only
    /// their destination needs the ordinary missing-creation handling.
    pub(crate) fn unlisted_first_returns(&mut self, missing: impl Fn(&String) -> bool) {
        let fields = self
            .first_for
            .iter()
            .map(|(chat, to)| (chat, &to.folder, &to.agent));
        let parked = self
            .parked
            .iter()
            .filter(|p| p.first)
            .map(|p| (&p.chat, &p.folder, &p.agent));
        for (chat, folder, agent) in fields.chain(parked) {
            if !chat.is_empty() && missing(chat) {
                self.first_drafts
                    .entry(chat.clone())
                    .or_insert_with(|| crate::model::first::FirstDrafts::restored(folder, agent));
            }
        }
    }

    pub(crate) fn close_first_returns(&mut self, chat: &str) {
        if let Some(group) = self.first_drafts.get_mut(chat) {
            group.closed();
        }
        self.first_for.remove(chat);
        for saved in self.parked.iter_mut().filter(|p| p.chat == chat) {
            saved.first = false;
        }
    }

    pub(crate) fn park_draft(&mut self, chat: String, to: Recipient) {
        let first = self.first_for.remove(&chat).is_some();
        let Some(at) = self.drafts.iter().position(|(id, _)| id == &chat) else {
            return;
        };
        let (_, draft) = self.drafts.remove(at);
        let chips = self.chips.remove(&chat).unwrap_or_default();
        let mut saved = Parked::new(chat, to.folder, to.agent, draft);
        if let Some(owner) = self.draft_owners.remove(&saved.chat) {
            saved.bind(if first { owner } else { owner.private() });
        }
        saved.first = first;
        saved.chips = chips;
        self.parked.push(saved);
    }
}

impl Model {
    /// A returned submission can already be editable while New is in flight.
    /// Park the whole field, including later edits, before changing its owner.
    pub(crate) fn check_first_field(&mut self, cx: &mut Context<Self>) {
        if self.desk.kept.first_for.is_empty() {
            return;
        }
        let chat = match &self.desk.page {
            Page::New => "",
            Page::Chat(chat) if self.desk.open().is_some() => chat.as_str(),
            _ => return,
        };
        let Some(to) = self.desk.kept.first_for.get(chat) else {
            return;
        };
        let (_, folder, agent) = self.recipient();
        if folder == to.folder && agent == to.agent {
            return;
        }
        let chat = chat.to_owned();
        let to = to.clone();
        self.first_draft_notice(&chat, cx);
        self.desk.kept.park_draft(chat, to);
        if self.edit().is_none() {
            self.restore_field(cx);
        }
        self.save(cx);
    }

    /// A failed creation has no permanent thread. The empty key is shared
    /// by every new project, including one the user has just switched to.
    pub(crate) fn return_first_draft(
        &mut self,
        chat: &str,
        folder: String,
        agent: String,
        cx: &mut Context<Self>,
    ) {
        self.forget_draft_notice(chat);
        let kept = &mut self.desk.kept;
        kept.next.remove(chat);
        let to = kept
            .first_for
            .remove(chat)
            .unwrap_or(Recipient { folder, agent });
        let mut moved = false;
        for saved in kept.parked.iter_mut().filter(|p| p.chat == chat) {
            if saved.first || saved.owner.is_none() {
                moved |= saved.first;
                saved.chat.clear();
                saved.owner = None;
            }
        }
        if moved {
            self.first_draft_notice("", cx);
        }
        let Some(at) = self.desk.kept.drafts.iter().position(|(id, _)| id == chat) else {
            return;
        };
        let draft = self.desk.kept.drafts.remove(at).1;
        self.desk.kept.draft_owners.remove(chat);
        let chips = self.desk.kept.chips.remove(chat);
        if self.desk.kept.folder == to.folder
            && self.desk.new_agent().is_some_and(|a| a.agent == to.agent)
            && self.desk.draft_for("").is_none()
        {
            self.desk.put_back(None, draft);
            self.desk.kept.first_for.insert(String::new(), to);
            if let Some(chips) = chips {
                self.desk.kept.chips.insert(String::new(), chips);
            }
            if self.desk.page == Page::New {
                self.restore_field(cx);
            }
        } else {
            let mut parked = Parked::first(String::new(), to.folder, to.agent, draft);
            parked.chips = chips.unwrap_or_default();
            self.desk.kept.parked.push(parked);
            if !moved {
                self.first_draft_notice("", cx);
            }
        }
    }

    /// Only free text travels with a refused answer. The choices and files
    /// belong to the live card, and a replacement must never receive them.
    pub(crate) fn answer_draft(&self, draft: Draft) -> Option<Box<Parked>> {
        if draft.is_empty() {
            return None;
        }
        let (chat, folder, agent) = self.recipient();
        Some(Box::new(Parked::new(
            chat.into(),
            folder.into(),
            agent.into(),
            draft,
        )))
    }

    fn recipient(&self) -> (&str, &str, &str) {
        let desk = &self.desk;
        let agent = desk
            .next_agent()
            .map(|a| a.agent.as_str())
            .or_else(|| desk.open().map(|r| r.agent.as_str()))
            .or_else(|| desk.agent_here().map(|a| a.agent.as_str()))
            .unwrap_or(&desk.kept.agent);
        let folder = desk
            .open()
            .map_or(desk.kept.folder.as_str(), |r| r.folder.as_str());
        (desk.page.chat().unwrap_or_default(), folder, agent)
    }

    fn parked(&self) -> Option<Choice> {
        let (chat, folder, agent) = self.recipient();
        let parked = &self.desk.kept.parked;
        // An exchange puts the current field at the end of the ordinary
        // queue. Offer every lost message before cycling through that queue.
        if self.desk.page == Page::New && self.desk.has_list() {
            if let Some(i) = parked.iter().position(|p| {
                p.owner
                    .as_ref()
                    .is_some_and(|owner| owner.available(self, folder, agent))
            }) {
                return Some(Choice::Parked(i));
            }
            if let Some(source) = self.lost_message(folder, agent) {
                return Some(Choice::Lost(source));
            }
        }
        parked
            .iter()
            .position(|p| {
                p.folder == folder
                    && p.agent == agent
                    && p.chat == chat
                    && p.owner
                        .as_ref()
                        .is_none_or(|owner| self.desk.open().is_some_and(|r| owner.owns(r)))
            })
            .map(Choice::Parked)
    }

    pub(crate) fn park_label(&self) -> Option<tr::Text> {
        if !self.can_insert() {
            return None;
        }
        let chat = self.desk.page.chat().unwrap_or_default();
        let full = self
            .desk
            .kept
            .drafts
            .iter()
            .any(|(id, draft)| id == chat && !draft.is_empty());
        match (self.parked().is_some(), full) {
            (false, false) => None,
            (false, true) => Some(tr::PARK_DRAFT),
            (true, false) => Some(tr::TAKE_DRAFT),
            (true, true) => Some(tr::SWAP_DRAFT),
        }
    }

    fn exchange(&mut self, current: Option<Parked>, cx: &mut Context<Self>) -> Parked {
        let parked = match self.parked() {
            Some(Choice::Parked(index)) => Some(self.desk.kept.parked.remove(index)),
            Some(Choice::Lost(source)) => source.take(&mut self.desk.kept),
            None => None,
        };
        if let Some(current) = current {
            self.desk.kept.parked.push(current);
        }
        let mut next = parked.unwrap_or_default();
        let key = self.desk.page.chat().unwrap_or_default();
        self.desk.kept.answer_for.remove(key);
        if next.first {
            self.desk
                .kept
                .first_for
                .insert(key.into(), next.recipient());
        } else {
            self.desk.kept.first_for.remove(key);
        }
        if next.chips.is_empty() {
            self.desk.kept.chips.remove(key);
        } else {
            self.desk
                .kept
                .chips
                .insert(key.into(), std::mem::take(&mut next.chips));
        }
        self.save(cx);
        cx.notify();
        next
    }
}

impl Composer {
    pub(crate) fn park(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        if model.park_label().is_none() || self.locating.is_some() {
            return;
        }
        let draft = self.draft(cx);
        let current = (!draft.text.is_empty() || !draft.files.is_empty()).then(|| {
            let (chat, folder, agent) = model.recipient();
            let field = self.field.read(cx);
            Parked {
                owner: model
                    .desk
                    .open()
                    .filter(|_| !model.desk.provisional(chat) && !talk::snapshot::is_view(chat))
                    .map(|row| DraftOwner::new(row, model.desk.kept.next.get(chat))),
                held: false,
                chat: chat.into(),
                first: model.desk.kept.first_for.contains_key(chat),
                folder: folder.into(),
                agent: agent.into(),
                draft,
                chips: self.saved_chips(cx),
                selection: field.selected_range(),
                reversed: field.is_selection_reversed(),
            }
        });
        let saved = self.model.update(cx, |m, cx| m.exchange(current, cx));
        let valid = saved.draft.text.get(saved.selection.clone()).is_some();
        self.replace_draft(saved.draft, window, cx);
        if valid {
            self.field.update(cx, |field, cx| {
                field.set_selected_range_with_direction(saved.selection, saved.reversed, cx);
            });
        }
        self.focus(window, cx);
    }

    pub(super) fn park_control(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let model = self.model.read(cx);
        let label = model.park_label()?;
        let to = model.draft_target()?;
        let source = model.parked();
        let mark = if source.is_some() { "undo-2" } else { "layers" };
        Some(
            button("park-draft".into(), mark, label.get(), look)
                .debug_selector(|| "park-draft".into())
                .size(px(28.))
                .on_click(cx.listener(move |composer, _, window, cx| {
                    let model = composer.model.read(cx);
                    if model.draft_target().as_ref() == Some(&to) && model.parked() == source {
                        composer.park(window, cx);
                    }
                }))
                .into_any_element(),
        )
    }
}
