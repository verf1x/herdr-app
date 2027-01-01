//! Closing a view never removes a copy. Removal has its own confirmation,
//! followed by a content and identity check outside the window thread.
use super::{disk::Removal, *};
use gpui::{PromptButton, PromptLevel};

impl Model {
    pub(crate) fn can_remove_copy(&self, row: &Row) -> bool {
        let id = &row.chat;
        !self.windows.single()
            && !self.desk.paired(id)
            && self.home_folder().is_some()
            && self.exporting.is_none()
            && self
                .desk
                .kept
                .imported
                .get(id)
                .and_then(|saved| saved.row(id))
                .is_some_and(|expected| {
                    row.agent == "archive"
                        && row.title == expected.title
                        && row.updated == expected.updated
                        && row.folder.is_empty()
                        && row.project.is_empty()
                        && row.session.is_none()
                        && row.live.is_none()
                        && row.terminal.is_none()
                        && self
                            .archived()
                            .iter()
                            .any(|r| r.chat == *id && r.agent == "archive")
                })
    }

    pub(in crate::model) fn remove_copy(
        &mut self,
        chat: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.importing {
            return;
        }
        let Some(row) = self
            .desk
            .row(&chat)
            .filter(|r| self.can_remove_copy(r))
            .cloned()
        else {
            return;
        };
        let stored = self.desk.kept.imported[&chat].clone();
        let home = self.home_folder().expect("native profile").to_owned();
        let details = format!(
            "{}\n{}\n\n{}",
            crate::words::called(&row.title),
            chat,
            tr::REMOVE_COPY_HINT.get()
        );
        let reply = w.prompt(
            PromptLevel::Warning,
            tr::REMOVE_COPY.get(),
            Some(&details),
            &[
                PromptButton::Cancel(tr::CANCEL.get().into()),
                PromptButton::Other(tr::REMOVE_COPY.get().into()),
            ],
            cx,
        );
        self.importing = true;
        cx.spawn(async move |model, cx| {
            if !matches!(reply.await, Ok(1)) {
                let _ = model.update(cx, |m, cx| {
                    m.importing = false;
                    cx.notify()
                });
                return;
            }
            let check = cx.background_spawn(async move { Removal::prepare(&home, &chat, &stored) });
            let checked = check.await;
            let _ = model.update(cx, |m, cx| {
                m.importing = false;
                if let Ok(permit) = checked
                    && m.desk.row(&row.chat) == Some(&row)
                    && m.can_remove_copy(&row)
                    && m.finish_removing(&row.chat, permit, cx)
                {
                    m.say(tr::COPY_REMOVED.get().into(), cx);
                } else {
                    m.failure(tr::REMOVE_COPY_FAILED.get().into(), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_removing(&mut self, chat: &str, permit: Removal, cx: &mut Context<Self>) -> bool {
        // A profile we cannot save must never lose a file. Restore the
        // index too if the checked file has changed since decoding it.
        let saved = self.desk.kept.imported.remove(chat).expect("known copy");
        self.save_now();
        if self.save_error.is_some() || permit.finish().is_err() {
            self.desk.kept.imported.insert(chat.into(), saved);
            self.save_now();
            return false;
        }
        let library = self.library.as_mut().expect("indexed copy");
        library.index.rows.retain(|r| r.chat != chat);
        if library.index.rows.is_empty() && !library.kit {
            self.library = None
        }
        self.open.retain(|o| o.chat != chat);
        self.coming.retain(|id| id != chat);
        self.edits.remove(chat);
        self.desk.kept.views.remove(chat);
        self.desk.kept.closed.retain(|id| id != chat);
        let before = self.desk.page.clone();
        self.desk.take_out(chat);
        if self.desk.page != before {
            self.turned(cx)
        }
        self.save_now();
        true
    }
}
