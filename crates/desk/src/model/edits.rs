//! Edits have a target and must never turn into ordinary drafts. They
//! follow the chat in memory, separate from the draft kept on disk.
use super::*;

pub(super) struct Edit {
    pub(super) instead: String,
    pub(super) draft: Draft,
}

impl Model {
    pub(crate) fn edit(&self) -> Option<(&str, &Draft)> {
        let edit = self.edits.get(self.desk.page.chat()?)?.last()?;
        Some((&edit.instead, &edit.draft))
    }

    pub(crate) fn update_edit(&mut self, draft: &Draft) -> bool {
        if let Some(chat) = self.desk.page.chat()
            && let Some(edit) = self.edits.get_mut(chat).and_then(|v| v.last_mut())
        {
            edit.draft.clone_from(draft);
            true
        } else {
            false
        }
    }

    pub(crate) fn end_edit(&mut self, cx: &mut Context<Self>) {
        if let Some(chat) = self.desk.page.chat()
            && let Some(stack) = self.edits.get_mut(chat)
        {
            stack.pop();
            if stack.is_empty() {
                self.edits.remove(chat);
            }
            self.new_target(cx);
        }
    }

    pub(super) fn start_edit(&mut self, chat: &str, message: &Message, cx: &mut Context<Self>) {
        self.new_target(cx);
        let stack = self.edits.entry(chat.into()).or_default();
        // Another pencil replaces only the edit on the screen.
        stack.pop();
        stack.push(Edit {
            instead: message.id.clone(),
            draft: Draft {
                text: message.text.clone(),
                files: message.files.clone(),
            },
        });
        cx.emit(Happened::Rewrite);
    }

    pub(super) fn restore_edit(&mut self, chat: String, edit: Edit, cx: &mut Context<Self>) {
        if self.desk.row(&chat).is_none() {
            return;
        }
        let here = self.desk.page.chat() == Some(&chat);
        let stack = self.edits.entry(chat).or_default();
        // A later edit can already be under the cursor. Keep it on top.
        stack.insert(0, edit);
        if here && stack.len() == 1 {
            self.new_target(cx);
            cx.emit(Happened::Rewrite);
        }
    }
}
