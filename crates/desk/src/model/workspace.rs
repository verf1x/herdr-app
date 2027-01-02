//! Thread folders chosen explicitly in the new conversation picker.
mod group;
use super::*;
use client::place::worktree::space::{self, Area};

impl Desk {
    pub(crate) fn area(&self, path: &str) -> Option<Area> {
        space::area(self.profile.as_deref()?, path)
    }

    pub(crate) fn workspace(&self, path: &str) -> bool {
        self.area(path) == Some(Area::Workspaces)
    }

    pub(crate) fn scratch(&self, path: &str) -> bool {
        self.area(path) == Some(Area::Scratch)
            && !self
                .projects
                .added
                .iter()
                .chain(&self.projects.pinned)
                .any(|p| p == path)
    }
}

fn id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..16].to_owned()
}

impl Model {
    pub(crate) fn can_start_private(&self) -> bool {
        self.desk.page == Page::New
            && self.desk.engine == Engine::Here
            && !self.windows.single()
            && self.home_folder().is_some()
            && !self.places.starting()
            && !self.opening_folder
    }

    pub(super) fn scratch_thread(&mut self, cx: &mut Context<Self>) {
        if !self.can_start_private() {
            return;
        }
        let Some(target) = self.draft_target() else {
            return;
        };
        let profile = self.home_folder().unwrap().to_owned();
        self.opening_folder = true;
        self.start_ahead(cx);
        cx.notify();
        cx.spawn(async move |model, cx| {
            let created = cx
                .background_executor()
                .spawn(async move { Area::Scratch.create(&profile, &id()) })
                .await;
            let _ = model.update(cx, |m, cx| {
                m.opening_folder = false;
                cx.notify();
                if m.draft_target().as_ref() != Some(&target) || !m.can_start_private() {
                    return;
                }
                let Ok(path) = created else {
                    return m.failure(tr::SCRATCH_UNAVAILABLE.get().into(), cx);
                };
                m.choose_project(path, cx);
                cx.emit(Happened::Field);
            });
        })
        .detach();
    }

    pub(super) fn promote_scratch(&mut self, chat: &str, cx: &mut Context<Self>) {
        if self.desk.engine != Engine::Here || self.windows.single() {
            return;
        }
        let Some(row) = self.desk.row(chat) else {
            return;
        };
        if !self.desk.scratch(&row.folder) || row.terminal.is_some() || snapshot::is_view(chat) {
            return;
        }
        let path = row.folder.clone();
        self.turn_project(path, Turn::Add, cx);
    }
}
