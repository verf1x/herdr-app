//! Resolve comments off the UI thread. A change of question, recipient or
//! message while the disk is busy must never turn Send into another action.
use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Origin {
    Field { now: bool },
    Panel,
}

impl Origin {
    fn blocked(self, model: &Model) -> bool {
        // Core accepts a terminal paste independently of the chat engine.
        // Copying a draft from a snapshot also requires no connection.
        if self == Self::Panel
            && (model.desk.shown_row().is_some_and(|r| r.terminal.is_some())
                || model.desk.page.terminal().is_some()
                || model.in_snapshot())
        {
            return false;
        }
        model.restarting()
    }
}

#[derive(PartialEq)]
struct Destination {
    page: Page,
    folder: String,
    root: Option<String>,
    terminal: Option<String>,
    agent: Option<String>,
    settings: Settings,
    tree: Option<String>,
    edit: Option<String>,
    walk: Option<Walk>,
    ask: Option<Ask>,
    draft: Option<Draft>,
}

impl Composer {
    fn destination(&self, from: Origin, cx: &App) -> Destination {
        let model = self.model.read(cx);
        let desk = &model.desk;
        let row = desk.shown_row();
        let terminal = row.and_then(|r| r.terminal.clone());
        let edit = model.edit().map(|(id, _)| id.to_owned());
        let apart = from == Origin::Panel
            && (self.walk.is_some() || edit.is_some() || terminal.is_some() || model.in_snapshot());
        Destination {
            page: desk.page.clone(),
            folder: row.map_or(&desk.kept.folder, |r| &r.folder).clone(),
            root: model.root(),
            terminal,
            agent: desk.agent_here().map(|a| a.agent.clone()),
            settings: desk.settings(),
            tree: model
                .places
                .new
                .then(|| model.places.base.clone().unwrap_or_default()),
            edit,
            walk: self.walk.clone(),
            ask: self.ask(cx).cloned(),
            draft: (!apart).then(|| self.draft(cx)),
        }
    }

    fn comments(&self, from: Origin, cx: &App) -> Vec<Note> {
        if from == Origin::Panel {
            let model = self.model.read(cx);
            let Some(root) = model.root() else {
                return vec![];
            };
            model.desk.kept.notes.waiting(&root).cloned().collect()
        } else {
            self.notes(cx)
        }
    }

    pub(super) fn locate(&mut self, from: Origin, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        if self.locating == Some(model.field_action) || from.blocked(model) {
            return;
        }
        let notes = self.comments(from, cx);
        if notes.is_empty() {
            if let Origin::Field { now } = from {
                self.post(vec![], now, window, cx);
            }
            return;
        }
        let destination = self.destination(from, cx);
        let action = self.model.update(cx, Model::begin_action);
        self.locating = Some(action);
        let read = notes::as_now(notes, cx.background_executor());
        cx.spawn_in(window, async move |composer, cx| {
            let located = read.await;
            let _ = composer.update_in(cx, |composer, window, cx| {
                if composer.locating != Some(action) {
                    return;
                }
                composer.locating = None;
                let model = composer.model.read(cx);
                if model.field_action != action || from.blocked(model) {
                    return;
                }
                let current = composer.comments(from, cx);
                if destination != composer.destination(from, cx)
                    || !current.iter().eq(located.iter().map(|(note, _)| note))
                {
                    composer.model.update(cx, |model, cx| {
                        model.field_issue =
                            Some((tr::REVIEW_COMMENTS_BEFORE_SENDING.get().into(), None));
                        cx.notify();
                    });
                    return;
                }
                match from {
                    Origin::Panel => composer.send_notes(located, window, cx),
                    Origin::Field { now } => composer.post(located, now, window, cx),
                }
            });
        })
        .detach();
    }
}
