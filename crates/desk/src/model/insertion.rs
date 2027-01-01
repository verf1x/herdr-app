//! A draft can change destination while a picker or terminal action is open.
//! Recheck the page, session, agent and draft before touching its contents.
use super::*;

#[derive(Clone, Debug, PartialEq)]
pub struct DraftTarget {
    recipient: DraftRecipient,
    epoch: u64,
}

/// A review guide stays with the conversation across drafts and sends.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DraftRecipient {
    page: Page,
    folder: String,
    agent: String,
    opened: Time,
    original: Time,
    session: Option<String>,
}

impl Model {
    pub(crate) fn can_insert(&self) -> bool {
        matches!(self.desk.engine, Engine::Here)
            && self.snapshot().is_none()
            && self.edit().is_none()
            && match &self.desk.page {
                Page::New => true,
                Page::Chat(chat) => self.can_append(chat),
                Page::Terminal(_) => false,
            }
    }

    pub fn draft_target(&self) -> Option<DraftTarget> {
        Some(DraftTarget {
            recipient: self.draft_recipient()?,
            epoch: self.draft_epoch,
        })
    }

    pub(crate) fn draft_recipient(&self) -> Option<DraftRecipient> {
        if !self.can_insert() {
            return None;
        }
        let desk = &self.desk;
        let agent = desk
            .agent_here()
            .map_or_else(|| desk.kept.agent.clone(), |a| a.agent.clone());
        let (folder, opened, original, session) = match &desk.page {
            Page::New => (desk.kept.folder.clone(), 0, 0, None),
            Page::Chat(chat) => {
                let row = desk.row(chat)?;
                (
                    row.folder.clone(),
                    row.opened,
                    row.first_opened(),
                    row.session.clone(),
                )
            }
            Page::Terminal(_) => return None,
        };
        Some(DraftRecipient {
            page: desk.page.clone(),
            folder,
            agent,
            opened,
            original,
            session,
        })
    }

    pub fn quote_terminal(&mut self, to: &DraftTarget, text: String, cx: &mut Context<Self>) {
        if !text.trim().is_empty() && self.draft_target().as_ref() == Some(to) {
            cx.emit(Happened::TerminalQuote(to.clone(), text));
        }
    }
}
