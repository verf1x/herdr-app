//! Per-window turn selection, confirmations and viewed file versions.
use super::{Checkout, Engine, Key, Model, Panel, Request, Tab, Trouble, View};
use crate::files::FilesView;
use feed::lang::book as tr;
use gpui::Context;
use talk::review::{Action, Report, State, Turn};

#[derive(Default)]
pub(crate) struct Review {
    pub turns: Vec<Turn>,
    pub prompt: Option<Prompt>,
    pub warning: Option<String>,
    pending: Option<(u64, Action)>,
    again: bool,
    listed: bool,
}

pub(crate) struct Prompt {
    pub token: String,
    pub undo: bool,
}

impl Review {
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
}

impl Checkout {
    pub(crate) fn selected_turn(&self) -> Option<&Turn> {
        let View::Turn { id: Some(id), .. } = &self.view else {
            return None;
        };
        self.review.turns.iter().find(|t| t.id == *id)
    }

    pub(crate) fn review_empty(&self) -> &'static str {
        match self.selected_turn().map(|t| t.state) {
            Some(State::Running) => tr::CAPTURING_TURN.get(),
            Some(State::Incomplete) => tr::TURN_NOT_SAVED.get(),
            Some(_) => tr::TURN_UNCHANGED.get(),
            None => tr::NO_SAVED_TURNS.get(),
        }
    }

    pub(crate) fn turn_read(&self) -> bool {
        self.commit.is_some()
            || self.review.warning.is_some()
            || self.review.listed && self.review.turns.is_empty()
    }

    pub(super) fn drop_review(&mut self, tree: bool) {
        self.review = Review::default();
        if matches!(self.view, View::Turn { .. }) {
            self.view = View::All;
            self.commit = None;
            self.active = None;
            self.before = None;
            self.sort(tree);
        }
    }
}

impl Panel {
    pub fn viewed(&self, root: &str, key: &Key, version: &str) -> bool {
        self.viewed
            .iter()
            .rev()
            .any(|(where_, k, v)| where_ == root && k == key && v == version)
    }
}

impl Model {
    pub(crate) fn mark_viewed(&mut self, key: &Key, version: &str, cx: &mut Context<Self>) {
        let Some(c) = self.checkout() else { return };
        if c.file(key).is_none_or(|f| f.version != version) {
            return;
        }
        let root = c.root.clone();
        let panel = &mut self.desk.kept.panel;
        let done = panel.viewed(&root, key, version);
        panel.viewed.retain(|(r, k, _)| r != &root || k != key);
        if !done {
            if panel.viewed.len() >= 1024 {
                panel.viewed.remove(0);
            }
            panel.viewed.push((root, key.clone(), version.to_owned()));
        }
        self.save(cx);
        cx.notify();
    }

    /// The worktree picker may point away from this conversation. Turn
    /// snapshots belong exclusively to the chat's own checkout.
    pub(crate) fn review_chat(&self) -> Option<String> {
        if self.in_snapshot() || self.desk.engine != Engine::Here || self.remote_machine().is_some()
        {
            return None;
        }
        let row = self.desk.open()?;
        if self.desk.workspace(&row.folder) || self.desk.scratch(&row.folder) {
            return None;
        }
        let root = self.root()?;
        (self.home().as_ref() == Some(&root)).then(|| row.chat.clone())
    }

    pub(super) fn follow_review(&mut self) {
        let current = (self.desk.kept.panel.tab == Some(Tab::Changes) && self.front)
            .then(|| self.review_chat())
            .flatten();
        let tree = self.desk.kept.panel.tree;
        for c in &mut self.checkouts.all {
            if let View::Turn { chat, .. } = &c.view
                && Some(chat) != current.as_ref()
            {
                c.drop_review(tree);
            }
        }
    }

    pub(crate) fn next_review_tag(&mut self) -> u64 {
        self.checkouts.tag = self.checkouts.tag.wrapping_add(1).max(1);
        self.checkouts.tag
    }

    pub(super) fn ask_review(&mut self, action: Action) {
        let Some(chat) = self.review_chat() else {
            return;
        };
        let tag = self.next_review_tag();
        let Some(c) = self.checkout_mut() else { return };
        if !matches!(&c.view, View::Turn{chat:id,..} if id==&chat) {
            return;
        }
        c.review.pending = Some((tag, action.clone()));
        c.review.prompt = None;
        // Every window, including the initiator, receives a refresh before
        // the apply result. A background read must not hide a blocked path.
        if matches!(action, Action::Preview { .. } | Action::Apply { .. }) {
            c.review.warning = None;
        }
        self.ask(Request::Review { chat, tag, action });
    }

    pub(crate) fn review_came(
        &mut self,
        chat: &str,
        tag: u64,
        answer: Result<Report, Trouble>,
        cx: &mut Context<Self>,
    ) {
        if self.review_chat().as_deref() != Some(chat) {
            return;
        }
        let tree = self.desk.kept.panel.tree;
        let Some(c) = self.checkout_mut() else { return };
        let View::Turn { chat: owner, id } = &mut c.view else {
            return;
        };
        if owner != chat {
            return;
        }
        if tag == 0 && matches!(answer, Ok(Report::Refresh)) {
            if c.review.busy() {
                c.review.again = true;
            } else {
                self.ask_review(Action::List);
            }
            cx.notify();
            return;
        }
        let Some((_, action)) = c.review.pending.take_if(|(n, _)| *n == tag) else {
            return;
        };
        let mut next = None;
        let mut refresh = None;
        match (action, answer) {
            (_, Err(why)) => {
                c.review
                    .warning
                    .get_or_insert_with(|| crate::words::trouble(&why));
            }
            (Action::List, Ok(Report::List(turns))) => {
                c.review.turns = turns;
                c.review.listed = true;
                let rows = &c.review.turns;
                let selected = rows
                    .iter()
                    .find(|t| Some(&t.id) == id.as_ref())
                    .or_else(|| rows.first());
                let next_id = selected.map(|t| t.id.clone());
                if *id != next_id {
                    c.review.warning = None;
                    c.find = None;
                    c.commit = None;
                    c.active = None;
                    c.before = None;
                }
                *id = next_id;
                if let Some(t) = selected {
                    if matches!(t.state, State::Running | State::Incomplete) {
                        c.commit = Some(vec![]);
                    } else {
                        next = Some(Action::Files { id: t.id.clone() });
                    }
                }
            }
            (Action::Files { id: key }, Ok(Report::Files { turn, files }))
                if Some(&key) == id.as_ref() && turn.id == key =>
            {
                if let Some(row) = c.review.turns.iter_mut().find(|t| t.id == key) {
                    *row = turn;
                }
                c.commit = Some(files);
            }
            (
                Action::Preview { .. } | Action::Apply { .. },
                Ok(Report::Preview {
                    turn,
                    blocked,
                    token,
                    undo,
                }),
            ) if Some(&turn.id) == id.as_ref() => {
                if blocked.is_empty()
                    && let Some(token) = token
                {
                    c.review.prompt = Some(Prompt { token, undo });
                } else {
                    let sample = blocked
                        .iter()
                        .take(6)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ");
                    c.review.warning = Some(format!(
                        "{} ({}) · {sample}",
                        tr::CANNOT_RESTORE_CHANGES.get(),
                        blocked.len()
                    ));
                }
            }
            (Action::Apply { .. }, Ok(Report::Applied(turn))) if Some(&turn.id) == id.as_ref() => {
                if let Some(row) = c.review.turns.iter_mut().find(|t| t.id == turn.id) {
                    *row = turn;
                }
                refresh = Some(c.root.clone());
            }
            _ => return,
        }
        c.sort(tree);
        if std::mem::take(&mut c.review.again) {
            next = Some(Action::List)
        }
        if let Some(action) = next {
            self.ask_review(action)
        }
        if let Some(root) = refresh {
            self.moved(&root, cx);
        }
        self.want_diffs();
        cx.notify();
    }

    pub(crate) fn dismiss_restore(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.checkout_mut() {
            c.review.prompt = None;
            c.review.warning = None;
        }
        cx.notify()
    }

    /// Recheck live editor buffers at both presses. The engine independently
    /// compares every file on disk and consumes the window-bound token.
    pub(crate) fn restore_turn(
        &mut self,
        shown: &str,
        confirm: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(c) = self.checkout() else { return };
        let Some(turn) = c.selected_turn().filter(|t| t.id == shown) else {
            return;
        };
        if c.review.busy()
            || turn.count == 0
            || !matches!(turn.state, State::Ready | State::Interrupted)
        {
            return;
        }
        let action = match (&c.review.prompt, confirm) {
            (Some(p), Some(key)) if p.token == key && p.undo == turn.restored => Action::Apply {
                token: key.to_owned(),
            },
            (None, None) => Action::Preview {
                id: turn.id.clone(),
                undo: turn.restored,
            },
            _ => return,
        };
        let Some(files) = c.commit.as_ref() else {
            return;
        };
        if let Some(warning) = FilesView::review_conflict(&self.desk, &c.root, files, cx) {
            let c = self.checkout_mut().expect("same checkout");
            c.review.prompt = None;
            c.review.warning = Some(warning);
        } else {
            self.ask_review(action);
        }
        cx.notify()
    }
}
