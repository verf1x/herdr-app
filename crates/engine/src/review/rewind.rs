//! Collapse only a continuous suffix of completed captures. A mismatch
//! between two consecutive edits belongs to somebody else. The whole
//! operation is then unavailable, even if a later edit hid the mismatch.
use super::{
    Changed, Checkout, How, MAX_TURNS, Pair, Report, State, Store, Turn, checkout, restore,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Transaction, TransactionBehavior, params};
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Span {
    pub before: bool,
    pub first: u64,
    pub messages: Vec<talk::kit::Through>,
}

/// Only the issuing window can present this receipt. The engine retains
/// the capture identities until one apply, disconnection or expiry.
pub(crate) struct Permit {
    pub token: String,
    sources: Vec<String>,
    aggregate: String,
}

struct Combined {
    turn: Turn,
    sources: Vec<String>,
    edits: BTreeMap<String, Pair>,
    blocked: BTreeSet<String>,
}

impl Store {
    fn combine(&self, root: &Checkout, span: &Span, aggregate: Option<&str>) -> Result<Combined> {
        let n = span.messages.len();
        ensure!(
            (1..=MAX_TURNS as usize).contains(&n) && span.first > 0,
            "no complete turn range"
        );
        let last = span
            .first
            .checked_add(n as u64 - 1)
            .context("invalid range")?;
        let busy: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE phase IN ('running','moving'))",
            [],
            |r| r.get(0),
        )?;
        ensure!(!busy, "finish the active turn or interrupted restore first");
        let mut query = self.db.prepare(
            "SELECT id,number,message,scope=?1 AND phase='complete' AND overlap=0 AND restored=0
             FROM turns WHERE chat=?2 AND number BETWEEN ?3 AND ?4 AND id NOT LIKE 'rewind-%'
             ORDER BY rowid",
        )?;
        let mut matches = query.query(params![
            root.scope,
            self.chat,
            i64::try_from(span.first)?,
            i64::try_from(last)?
        ])?;
        let mut edits = BTreeMap::<String, Pair>::new();
        let mut sources = Vec::with_capacity(n);
        let mut blocked = BTreeSet::new();
        let mut names = 0usize;
        for (i, message) in span.messages.iter().enumerate() {
            let row = matches
                .next()?
                .context("a turn is missing its file capture")?;
            ensure!(
                row.get::<_, i64>(1)? == i64::try_from(span.first + i as u64)?
                    && row.get::<_, String>(2)? == message.id
                    && row.get::<_, bool>(3)?,
                "a turn is incomplete, restored or belongs to a different checkout"
            );
            let id: String = row.get(0)?;
            for (path, pair) in self.pairs(&id)? {
                ensure!(checkout::safe(&path), "invalid change path");
                if [&pair.before, &pair.after]
                    .into_iter()
                    .flatten()
                    .any(|key| key.starts_with('!'))
                {
                    blocked.insert(path.clone());
                }
                match edits.entry(path) {
                    Entry::Vacant(slot) => {
                        names += slot.key().len();
                        ensure!(names <= 4 * 1024 * 1024, "too many changed paths");
                        slot.insert(pair);
                    }
                    Entry::Occupied(mut slot) => {
                        if slot.get().after != pair.before {
                            blocked.insert(slot.key().clone());
                        }
                        slot.get_mut().after = pair.after;
                    }
                }
                ensure!(edits.len() <= checkout::NAMES, "too many changed files");
            }
            sources.push(id);
        }
        ensure!(
            matches.next()?.is_none(),
            "multiple captures for the same turn"
        );
        edits.retain(|_, pair| pair.before != pair.after);
        let id = aggregate
            .map(str::to_owned)
            .unwrap_or_else(|| format!("rewind-{last}-{}", Uuid::new_v4()));
        let turn = Turn {
            id,
            message: span.messages[0].id.clone(),
            number: span.first,
            at: crate::now(),
            count: edits.len(),
            restored: false,
            state: State::Ready,
        };
        for (path, pair) in &edits {
            if !restore::ready(root, &turn, path, pair, false) {
                blocked.insert(path.clone());
            }
        }
        Ok(Combined {
            turn,
            sources,
            edits,
            blocked,
        })
    }

    pub(crate) fn preview_range(&self, span: &Span, approved: &OnceLock<Permit>) -> Result<Report> {
        let root = Checkout::open(self.path.clone())?;
        let tx = self.db.unchecked_transaction()?;
        let Combined {
            turn,
            sources,
            edits,
            blocked,
        } = self.combine(&root, span, None)?;
        let mut files = Vec::with_capacity(edits.len());
        let until = Instant::now() + Duration::from_millis(650);
        for (path, pair) in edits {
            let how = match (&pair.before, &pair.after) {
                (None, _) => How::Deleted,
                (_, None) => How::Added,
                _ => How::Changed,
            };
            let (added, removed) = if Instant::now() < until && !blocked.contains(&path) {
                let (_, plus, minus) = self.delta(&pair, false)?;
                (minus, plus)
            } else {
                (0, 0)
            };
            files.push(Changed {
                path,
                how,
                added,
                removed,
                version: turn.id.clone(),
            });
        }
        tx.commit()?;
        let token = if blocked.is_empty() {
            let token = Uuid::new_v4().to_string();
            ensure!(
                approved
                    .set(Permit {
                        token: token.clone(),
                        sources,
                        aggregate: turn.id
                    })
                    .is_ok(),
                "already previewed"
            );
            Some(token)
        } else {
            None
        };
        Ok(Report::Rewind {
            before: span.before,
            turns: span.messages.len(),
            files,
            blocked: blocked.into_iter().collect(),
            token,
        })
    }

    pub(crate) fn apply_range(&self, span: &Span, permit: &Permit) -> Result<()> {
        let root = Checkout::open(self.path.clone())?;
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let Combined {
            turn,
            sources,
            edits,
            blocked,
        } = self.combine(&root, span, Some(&permit.aggregate))?;
        ensure!(
            sources == permit.sources && blocked.is_empty(),
            "the files or turns changed after the preview"
        );
        if edits.is_empty() {
            return Ok(());
        }
        // Save a separate undo record. The original, per-turn captures
        // remain readable. Crash recovery and per-path checks are identical
        // to an ordinary single-turn restore.
        tx.execute(
            "INSERT INTO turns(id,chat,message,number,at,scope,phase)
            VALUES(?1,?2,?3,?4,?5,?6,'complete')",
            params![
                turn.id,
                self.chat,
                turn.message,
                i64::try_from(turn.number)?,
                i64::try_from(turn.at)?,
                root.scope
            ],
        )?;
        {
            let mut add =
                tx.prepare_cached("INSERT INTO edits(id,path,was,now) VALUES(?1,?2,?3,?4)")?;
            for (path, pair) in edits {
                add.execute(params![turn.id, path, pair.before, pair.after])?;
            }
        }
        self.restore_checked(tx, root, turn, false)?;
        Ok(())
    }
}
