//! Open threads have two identities. An agent's session may not be
//! known yet, and a copy may still have the same one as its original.
use super::{Desk, Mark, Row, mark};
use std::cell::OnceCell;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Index {
    chats: HashMap<String, usize>,
    sessions: OnceCell<HashMap<String, HashMap<String, usize>>>,
    /// Avoid scanning a thousand threads on every character of a stream.
    badge: OnceCell<usize>,
    /// Changes to membership, order, grouping or height of list entries.
    layout: u64,
    /// Changes that affect what is painted inside existing entries.
    paint: u64,
}

impl Index {
    pub fn position(&self, chat: &str) -> Option<usize> {
        self.chats.get(chat).copied()
    }

    pub fn enter(&mut self, row: &Row, at: usize) {
        self.badge.take();
        self.chats.insert(row.chat.clone(), at);
    }

    pub fn remove(&mut self, chat: &str, at: usize, rows: &[Row]) {
        self.chats.remove(chat);
        self.remap(rows, at);
    }

    pub fn remap(&mut self, rows: &[Row], start: usize) {
        self.badge.take();
        self.layout += 1;
        self.sessions.take();
        for (i, row) in rows.iter().enumerate().skip(start) {
            if let Some(at) = self.chats.get_mut(&row.chat) {
                *at = i;
            } else {
                self.enter(row, i);
            }
        }
    }

    pub fn replace(&mut self, old: &Row, row: &Row, words: bool, inbox: bool) {
        let session = old.session != row.session || old.agent != row.agent;
        if session
            || old.opened != row.opened
            || crate::list::inbox_mark(old) != crate::list::inbox_mark(row)
        {
            self.badge.take();
        }
        if session {
            self.sessions.take();
        }
        let state = mark(row);
        let shows_words = if inbox {
            crate::list::inbox_mark(row).is_some()
        } else {
            words && matches!(state, Some(Mark::Asks | Mark::Failed | Mark::Done))
        };
        if session
            || old.project != row.project
            || old.folder != row.folder
            || old.checkout != row.checkout
            || old.parent != row.parent
            || old.branch != row.branch
            || old.updated != row.updated
            || mark(old) != state
            || inbox && crate::list::inbox_mark(old) != crate::list::inbox_mark(row)
        {
            self.layout += 1;
        } else if old.title != row.title
            || old.live != row.live
            || old.copy != row.copy
            || old.going != row.going
            || old.background != row.background
            || (shows_words && old.line != row.line)
        {
            self.paint += 1;
        }
    }
}

impl Desk {
    pub(crate) fn is_quiet(&self, row: &Row) -> bool {
        self.kept.quiet.get(&row.chat) == Some(&row.opened)
    }

    pub(crate) fn reset_badge(&mut self) {
        self.index.badge.take();
    }

    /// Count the same entries as the inbox, including hidden projects, but
    /// respect muted chats. A terminal replaces its chat, never doubles it.
    pub fn badge_count(&self) -> usize {
        if self.kept.dock_badge == Some(false) {
            return 0;
        }
        *self.index.badge.get_or_init(|| {
            crate::list::Entries(&self.rows, &self.consoles)
                .indexed()
                .filter(|(_, row)| crate::list::inbox_mark(row).is_some())
                .filter(|(index, row)| {
                    if *index < self.rows.len() {
                        !talk::snapshot::is_view(&row.chat) && !self.is_quiet(row)
                    } else {
                        row.session
                            .as_deref()
                            .and_then(|id| self.session(&row.agent, id))
                            .is_none_or(|chat| !self.is_quiet(chat))
                    }
                })
                .count()
        })
    }

    pub(crate) fn list_layout(&self) -> u64 {
        self.index.layout
    }

    pub(crate) fn list_paint(&self) -> u64 {
        self.index.paint
    }

    pub(crate) fn session(&self, agent: &str, session: &str) -> Option<&Row> {
        let all = self.index.sessions.get_or_init(|| {
            let mut all = HashMap::<_, HashMap<_, _>>::new();
            for (i, row) in self.rows.iter().enumerate() {
                if let Some(session) = &row.session {
                    let agent = all.entry(row.agent.clone()).or_default();
                    // The first in list order wins, also after a pin changes.
                    agent.entry(session.clone()).or_insert(i);
                }
            }
            all
        });
        self.rows.get(*all.get(agent)?.get(session)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use talk::Status;

    fn row(n: u64) -> Row {
        Row {
            chat: format!("c{n}"),
            agent: "claude".into(),
            session: Some(format!("s{n}")),
            title: talk::Title::Words(format!("Shop {n}")),
            opened: n + 1,
            ..Default::default()
        }
    }

    #[test]
    fn one_lookup_table_survives_repeated_snapshots_and_word_updates() {
        let mut desk = Desk::default();
        let all = || (0..1000).map(row).collect();
        desk.rows_came(all(), &[]);
        let initial = desk.list_layout();
        assert_eq!(desk.session("claude", "s513").unwrap().chat, "c513");
        for _ in 0..3 {
            desk.here();
            desk.rows_came(all(), &[]);
            assert!(desk.index.sessions.get().is_some());
            assert_eq!(desk.list_layout(), initial);
        }
        let mut running = row(10);
        running.status = Status::Working;
        desk.rows_came(vec![running.clone()], &[]);
        let first = (desk.list_layout(), desk.list_paint());
        assert_ne!(first.0, initial);
        for n in 0..20 {
            running.line = format!("Step {n}");
            desk.rows_came(vec![running.clone()], &[]);
            assert_eq!((desk.list_layout(), desk.list_paint()), first);
            assert!(desk.index.sessions.get().is_some());
            assert_eq!(desk.session("claude", "s10").unwrap().line, running.line);
        }
        running.status = Status::Idle;
        desk.rows_came(vec![running], &[]);
        assert_ne!(desk.list_layout(), first.0);
    }

    #[test]
    fn copies_and_their_terminals_find_the_first_matching_agent_after_every_move() {
        let mut desk = Desk::default();
        let mut copy = row(1);
        copy.session = row(0).session;
        let mut other = row(2);
        other.agent = "codex".into();
        other.session = row(0).session;
        desk.rows_came(vec![row(0), copy.clone(), other], &[]);
        let first = |desk: &Desk| desk.session("claude", "s0").map(|r| r.chat.clone());
        assert_eq!(first(&desk).as_deref(), Some("c1"));
        let mut pinned = row(0);
        pinned.pinned = 123;
        desk.rows_came(vec![pinned], &[]);
        assert_eq!(first(&desk).as_deref(), Some("c0"));
        desk.take_out("c0");
        assert_eq!(first(&desk).as_deref(), Some("c1"));
        assert_eq!(desk.session("codex", "s0"), desk.row("c2"));
        copy.session = Some("s3".into());
        desk.rows_came(vec![copy], &[]);
        assert!(first(&desk).is_none());
        assert_eq!(desk.session("claude", "s3"), desk.row("c1"));
        desk.born(row(3));
        assert_eq!(desk.session("claude", "s3").unwrap().chat, "c3");
        desk.here();
        desk.rows_came(vec![row(3)], &[]);
        assert!(desk.row("c2").is_none());
        assert!(desk.session("codex", "s0").is_none());
        assert_eq!(desk.rows(), [row(3)]);
    }
}
