//! Only the window knows these threads. Closing, finding and reopening them
//! changes its own state. The engine cannot watch, resume or export one.
use super::*;
use crate::profile::source;
use talk::snapshot::{self, Index, is_view};
mod discard;
mod disk;
mod portable;
mod transport;
pub(crate) use portable::Stored;
pub(super) use transport::Export;

pub(super) struct Library {
    dir: PathBuf,
    index: Index,
    /// Only a full Kit trial restricts history and insertion in every chat.
    kit: bool,
}

impl Library {
    pub(super) fn load(file: &Path, desk: &mut Desk, first: bool) -> Option<Self> {
        let dir = file.with_file_name(snapshot::DIR);
        // Old trials have only the directory. Even an unreadable index or
        // a directory removed after import must keep search local.
        let present = |path: &Path| !matches!(path.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        let full = present(&dir) || present(&file.with_file_name(snapshot::MARKER));
        if !full && desk.kept.imported.is_empty() {
            return None;
        }
        let mut index = if full {
            source::snapshot::<Index>(&dir.join(snapshot::INDEX)).unwrap_or_default()
        } else {
            Index::default()
        };
        index.rows.retain(|row| {
            is_view(&row.chat)
                && row.session.is_none()
                && row.live.is_none()
                && row.terminal.is_none()
                && !desk.kept.imported.contains_key(&row.chat)
        });
        index.rows.extend(
            desk.kept
                .imported
                .iter()
                .take(portable::FILES)
                .filter_map(|(id, stored)| stored.row(id)),
        );
        for row in &mut index.rows {
            if let Some(&times) = desk.kept.views.get(&row.chat) {
                (row.opened, row.pinned) = times;
            }
            if row.opened > 0 {
                desk.born(row.clone());
            }
        }
        let selected = if first {
            index.selected.as_ref()
        } else {
            desk.kept.open.as_ref()
        };
        if let Some(chat) = selected.filter(|id| desk.row(id).is_some()).cloned() {
            desk.go(Page::Chat(chat));
        }
        Some(Self {
            dir,
            index,
            kit: full,
        })
    }
}

impl Model {
    pub(crate) fn reading_import(&self) -> bool {
        self.desk
            .page
            .chat()
            .is_some_and(|id| self.desk.kept.imported.contains_key(id))
    }

    pub(crate) fn snapshot(&self) -> Option<(Time, usize)> {
        let library = self.library.as_ref()?;
        if !library.kit && !self.reading_import() {
            return None;
        }
        let at = if self.reading_import() {
            self.desk.open().map_or(0, |r| r.updated)
        } else {
            library.index.at
        };
        Some((at, library.index.rows.len()))
    }

    pub(crate) fn in_snapshot(&self) -> bool {
        self.desk.page.chat().is_some_and(is_view)
    }

    pub(crate) fn archived(&self) -> &[Row] {
        self.library.as_ref().map_or(&[], |l| &l.index.rows)
    }

    pub(super) fn show_view(&mut self, chat: String, cx: &mut Context<Self>) {
        if self.desk.row(&chat).is_none() {
            let Some(mut row) = self.archived().iter().find(|r| r.chat == chat).cloned() else {
                return;
            };
            row.opened = now();
            row.pinned = 0;
            self.desk.kept.views.insert(chat.clone(), (row.opened, 0));
            self.desk.born(row);
        }
        self.go(Page::Chat(chat), cx);
    }

    pub(super) fn load_view(&mut self, chat: String, cx: &mut Context<Self>) {
        let Some(library) = &self.library else { return };
        if !is_view(&chat) || self.desk.row(&chat).is_none() {
            return;
        }
        let path = library.dir.join(&chat);
        let imported = self
            .desk
            .kept
            .imported
            .get(&chat)
            .cloned()
            .zip(self.home_folder().map(PathBuf::from));
        let key = chat.clone();
        let work = cx.background_executor().spawn(async move {
            if let Some((record, home)) = imported {
                return Some(Rows::archive(
                    disk::saved(&home, &key, &record).ok()?.items(),
                ));
            }
            let items: Vec<Item> = source::snapshot(&path)?;
            Some(Rows::new(0, items, &Head::default()))
        });
        cx.spawn(async move |model, cx| {
            let rows = work.await;
            let _ = model.update(cx, |model, cx| {
                if !model.coming.contains(&chat) {
                    return;
                }
                model.coming.retain(|id| id != &chat);
                if model.desk.row(&chat).is_none() || model.open.iter().any(|o| o.chat == chat) {
                    return;
                }
                if rows.is_none() {
                    model.failure(tr::IMPORT_FAILED.get().into(), cx)
                }
                model.display(chat, rows.unwrap_or_default(), Head::default(), cx);
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
