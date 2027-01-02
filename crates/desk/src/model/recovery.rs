//! The selected session can survive the loss of a journal entry. A row is
//! only a place to wait until the engine confirms where the draft belongs.
use super::*;
use talk::wire::NextAgent;

impl Model {
    pub(crate) fn recovering(&self) -> bool {
        self.desk.page.chat().is_some_and(|chat| {
            self.asked
                .values()
                .any(|a| matches!(a,Asked::Recover(id) if id==chat))
        })
    }

    pub(super) fn recover_missing(&mut self, rows: &mut Vec<Row>, gone: &[String]) {
        let Some(past) = self.desk.missing_selection(rows, gone) else {
            return;
        };
        let Some(old) = past.chat.clone() else { return };
        self.positions.forget(&old);
        self.unwatch(old.clone());
        self.open.retain(|o| o.chat != old);
        self.coming.retain(|c| c != &old);
        // Even a visible match cannot tell whether the old id was
        // deliberately closed. Only the engine knows its journal.
        rows.push(Row {
            chat: old.clone(),
            agent: past.agent.clone(),
            folder: past.folder.clone(),
            session: Some(past.session.clone()),
            title: Title::Words(past.title.clone()),
            project: past.project.clone(),
            opened: past.created,
            original: self
                .desk
                .kept
                .draft_owners
                .get(&old)
                .and_then(|owner| owner.recovering(&past.folder)),
            updated: past.updated,
            reading: true,
            ..Row::default()
        });
        if !self.recovering() {
            let id = self.request(Request::Recover {
                past: Box::new(past),
            });
            self.asked.insert(id, Asked::Recover(old));
        }
    }

    pub(super) fn recovery_failed(&mut self, old: String, why: Refusal, cx: &mut Context<Self>) {
        let here = self.desk.page.chat() == Some(&old);
        self.desk.take_out(&old);
        if here {
            self.turned(cx);
            if why != Refusal::NoChat {
                self.failure(tr::THREAD_IS_GONE.get().into(), cx);
            }
        }
        self.save(cx);
    }

    pub(super) fn move_draft(&mut self, old: &str, chat: &str) {
        self.asked
            .retain(|_, a| !matches!(a, Asked::Recover(id) if id==old));
        let target = self.desk.row(chat).map(|row| NextAgent {
            agent: row.agent.clone(),
            settings: row.settings.clone(),
        });
        let saved = &mut self.desk.kept;
        if !saved.recovered.contains_key(chat)
            && let Some(edit) = saved.recovered.remove(old)
        {
            saved.recovered.insert(chat.into(), edit);
        }
        let Some(at) = saved.drafts.iter().position(|(id, _)| id == old) else {
            return;
        };
        let (_, draft) = saved.drafts.remove(at);
        let next = saved.next.remove(old);
        let occupied = saved.drafts.iter().any(|(id, _)| id == chat);
        if occupied
            && let Some(speaker) = next.as_ref().or(target.as_ref())
            && saved
                .next
                .get(chat)
                .or(target.as_ref())
                .is_some_and(|n| n.agent != speaker.agent)
        {
            // Different destinations cannot safely share a single send.
            match saved.recovered.entry(chat.into()) {
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert((speaker.clone(), draft));
                }
                std::collections::btree_map::Entry::Occupied(_) => {
                    saved.drafts.push((old.into(), draft));
                    if let Some(next) = next {
                        saved.next.insert(old.into(), next);
                    }
                }
            }
            return;
        }
        if let Some(next) = next {
            saved.next.entry(chat.into()).or_insert(next);
        } else if !occupied {
            saved.next.remove(chat);
        }
        saved.draft_owners.remove(old);
        self.desk.put_back(Some(&chat.to_owned()), draft);
    }
}
