//! Changes made during a turn. Captures live in the private engine home.
//! Git itself supplies only names and the checkout identity. An agent, a
//! window and the user's index never have to agree on a temporary index.
mod checkout;
mod restore;
pub(crate) mod rewind;
#[cfg(test)]
mod tests;

use crate::Home;
use anyhow::{Context, Result, ensure};
use checkout::{Checkout, project};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use similar::{DiffTag, TextDiff};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;
use talk::review::{Report, State, Turn};
use talk::{About, Changed, Diff, How};
use uuid::Uuid;

const MAX_TEXT: u64 = 512 * 1024;
pub(crate) const MAX_TURNS: i64 = 200;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Capture {
    pub id: String,
    pub message: String,
    pub number: u64,
    pub at: u64,
    /// On a failed baseline the agent can still work. Do not retry the
    /// baseline after a restart or offer a restore from this turn.
    #[serde(default)]
    pub missed: bool,
}

impl Capture {
    pub fn new(message: String, number: u64) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            message,
            number,
            at: crate::now(),
            missed: false,
        }
    }
}

struct Image {
    key: String,
    stamp: String,
    mode: u32,
    size: u64,
    data: Option<Vec<u8>>,
    cached: bool,
}

impl Image {
    fn unavailable(mark: String, size: u64) -> Self {
        Self {
            key: format!("!{}", digest(mark.as_bytes())),
            stamp: mark,
            mode: 0,
            size,
            data: None,
            cached: false,
        }
    }
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn content_key(mode: u32, bytes: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(mode.to_le_bytes());
    hash.update(bytes);
    format!("{:x}", hash.finalize())
}

struct Pair {
    before: Option<String>,
    after: Option<String>,
}

impl Pair {
    fn sides(&self, undo: bool) -> (Option<&str>, Option<&str>) {
        let (old, new) = (self.before.as_deref(), self.after.as_deref());
        if undo { (old, new) } else { (new, old) }
    }
}

pub(crate) struct Store {
    db: Connection,
    path: PathBuf,
    chat: String,
}

const TABLES:&str = "
PRAGMA foreign_keys=ON;
PRAGMA trusted_schema=OFF;
PRAGMA max_page_count=131072;
CREATE TABLE IF NOT EXISTS turns(
 id TEXT PRIMARY KEY, chat TEXT NOT NULL, message TEXT NOT NULL, number INTEGER NOT NULL,
 at INTEGER NOT NULL, scope TEXT NOT NULL, phase TEXT NOT NULL, overlap INTEGER NOT NULL DEFAULT 0,
 restored INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS history ON turns(chat,at DESC);
CREATE TABLE IF NOT EXISTS confirmations(
 token TEXT PRIMARY KEY, holder TEXT NOT NULL, id TEXT NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
 undo INTEGER NOT NULL, expires INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS images(
 id TEXT PRIMARY KEY, mode INTEGER NOT NULL, size INTEGER NOT NULL, bytes BLOB) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS cache(
 path TEXT PRIMARY KEY, stamp TEXT NOT NULL, image TEXT NOT NULL REFERENCES images(id)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS edits(
 id TEXT NOT NULL REFERENCES turns(id) ON DELETE CASCADE, path TEXT NOT NULL,
 was TEXT REFERENCES images(id), now TEXT REFERENCES images(id), PRIMARY KEY(id,path)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS original ON edits(was);
CREATE INDEX IF NOT EXISTS updated ON edits(now);
CREATE INDEX IF NOT EXISTS latest ON cache(image);
CREATE TABLE IF NOT EXISTS counts(
 id TEXT NOT NULL, path TEXT NOT NULL, added INTEGER NOT NULL, removed INTEGER NOT NULL,
 PRIMARY KEY(id,path), FOREIGN KEY(id,path) REFERENCES edits(id,path) ON DELETE CASCADE) WITHOUT ROWID;
";

const COLUMNS: &str = "id,message,number,at,phase,overlap,restored,
(SELECT count(*) FROM edits WHERE edits.id=turns.id)";

fn summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<Turn> {
    let phase: String = row.get(4)?;
    let state = match phase.as_str() {
        "running" => State::Running,
        "moving" => State::Interrupted,
        "complete" if row.get::<_, bool>(5)? => State::Overlap,
        "complete" => State::Ready,
        _ => State::Incomplete,
    };
    Ok(Turn {
        id: row.get(0)?,
        message: row.get(1)?,
        number: row.get::<_, i64>(2)? as u64,
        at: row.get::<_, i64>(3)? as u64,
        state,
        restored: row.get(6)?,
        count: if state == State::Running {
            0
        } else {
            row.get::<_, i64>(7)? as usize
        },
    })
}

impl Store {
    /// A crash between committing a baseline and associating it with a
    /// conversation can leave only the baseline. A closed conversation
    /// can also disappear while its first scan is in flight.
    pub fn abandon(&mut self, active: &std::collections::BTreeSet<String>) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let running = tx
            .prepare("SELECT id FROM turns WHERE phase='running'")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in running {
            if !active.contains(&id) {
                tx.execute("DELETE FROM edits WHERE id=?1", [&id])?;
                tx.execute("UPDATE turns SET phase='incomplete' WHERE id=?1", [&id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn open(home: &Home, folder: &str, chat: &str) -> Result<Self> {
        let path = project(home, folder)?;
        let root = Home::at(home.path().join("turns"))?;
        let key = digest(path.as_os_str().as_encoded_bytes());
        let target = root.path().join(format!("{key}.sqlite"));
        #[cfg(unix)]
        {
            use std::fs;
            use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
            match fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&target)
            {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let m = target.symlink_metadata()?;
                    ensure!(
                        m.is_file() && m.nlink() == 1 && m.mode() & 0o077 == 0,
                        "expected private review storage"
                    );
                }
                Err(e) => return Err(e.into()),
            }
        }
        #[cfg(windows)]
        drop(client::private::open_rw(&target)?);
        let db = crate::journal::connection(
            &target,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::from_secs(3))?;
        db.execute_batch(TABLES)?;
        Ok(Self {
            db,
            path,
            chat: chat.into(),
        })
    }

    /// The ticket is saved with the chat before the first prompt is written.
    /// A replay can load it, but must never take a new "before" picture.
    pub fn begin(&mut self, ticket: &Capture) -> Result<()> {
        let root = Checkout::open(self.path.clone())?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let made = tx.execute(
            "INSERT OR IGNORE INTO turns(id,chat,message,number,at,scope,phase)
            VALUES(?1,?2,?3,?4,?5,?6,'running')",
            params![
                ticket.id,
                self.chat,
                ticket.message,
                i64::try_from(ticket.number)?,
                i64::try_from(ticket.at)?,
                root.scope
            ],
        )?;
        ensure!(made == 1, "capture already started");
        tx.execute(
            "UPDATE turns SET overlap=1 WHERE phase='running' AND
            (SELECT count(*) FROM turns WHERE phase='running')>1",
            [],
        )?;
        let files = root.picture(&tx)?;
        {
            let mut add = tx.prepare_cached("INSERT INTO edits(id,path,was) VALUES(?1,?2,?3)")?;
            for (path, key) in files {
                add.execute(params![ticket.id, path, key])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn failed(&mut self, ticket: &Capture) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO turns(id,chat,message,number,at,scope,phase)
            VALUES(?1,?2,?3,?4,?5,'','incomplete')",
            params![
                ticket.id,
                self.chat,
                ticket.message,
                i64::try_from(ticket.number)?,
                i64::try_from(ticket.at)?
            ],
        )?;
        if tx.execute(
            "UPDATE turns SET phase='incomplete' WHERE id=?1 AND chat=?2 AND phase='running'",
            params![ticket.id, self.chat],
        )? == 1
        {
            tx.execute("DELETE FROM edits WHERE id=?1", [&ticket.id])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn finish(&mut self, ticket: &Capture) -> Result<()> {
        let root = Checkout::open(self.path.clone())?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let scope: String = tx.query_row(
            "SELECT scope FROM turns WHERE id=?1 AND chat=?2 AND phase='running'",
            params![ticket.id, self.chat],
            |row| row.get(0),
        )?;
        let files = root.picture(&tx)?;
        {
            let mut change = tx.prepare_cached(
                "INSERT INTO edits(id,path,now) VALUES(?1,?2,?3)
                ON CONFLICT(id,path) DO UPDATE SET now=excluded.now",
            )?;
            for (path, key) in files {
                change.execute(params![ticket.id, path, key])?;
            }
        }
        tx.execute("DELETE FROM cache WHERE path NOT IN (SELECT path FROM edits WHERE id=?1 AND now IS NOT NULL)",[&ticket.id])?;
        tx.execute("DELETE FROM edits WHERE id=?1 AND was IS now", [&ticket.id])?;
        tx.execute(
            "UPDATE turns SET phase='complete',overlap=overlap OR ?1 WHERE id=?2",
            params![root.scope != scope, ticket.id],
        )?;
        // Never evict an active capture, a pending recovery or the only way
        // to undo work that the person explicitly restored.
        tx.execute("DELETE FROM turns WHERE id IN (SELECT id FROM turns WHERE chat=?1 AND
            phase IN ('complete','incomplete') AND restored=0 ORDER BY at DESC,rowid DESC LIMIT -1 OFFSET ?2)",
            params![self.chat, MAX_TURNS])?;
        tx.execute(
            "DELETE FROM images WHERE id NOT IN (SELECT image FROM cache)
              AND NOT EXISTS (SELECT 1 FROM edits WHERE was=images.id)
              AND NOT EXISTS (SELECT 1 FROM edits WHERE now=images.id)",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<Turn>> {
        let mut query = self.db.prepare(&format!(
            "SELECT {COLUMNS} FROM turns WHERE chat=?1 ORDER BY at DESC,rowid DESC"
        ))?;
        Ok(query
            .query_map([&self.chat], summary)?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn turn(&self, id: &str) -> Result<Turn> {
        Ok(self.db.query_row(
            &format!("SELECT {COLUMNS} FROM turns WHERE id=?1 AND chat=?2"),
            params![id, self.chat],
            summary,
        )?)
    }

    fn pairs(&self, id: &str) -> Result<BTreeMap<String, Pair>> {
        let mut query = self
            .db
            .prepare("SELECT path,was,now FROM edits WHERE id=?1 ORDER BY path")?;
        Ok(query
            .query_map([id], |row| {
                Ok((
                    row.get(0)?,
                    Pair {
                        before: row.get(1)?,
                        after: row.get(2)?,
                    },
                ))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn image(&self, key: &str) -> Result<Image> {
        let mut query = self
            .db
            .prepare_cached("SELECT mode,size,bytes FROM images WHERE id=?1")?;
        let image = query.query_row([key], |row| {
            Ok(Image {
                key: key.into(),
                mode: row.get(0)?,
                size: row.get::<_, i64>(1)? as u64,
                data: row.get(2)?,
                cached: false,
                stamp: String::new(),
            })
        })?;
        if let Some(data) = &image.data {
            ensure!(
                data.len() as u64 == image.size && content_key(image.mode, data) == key,
                "damaged turn contents"
            );
        }
        Ok(image)
    }

    pub fn files(&self, id: &str) -> Result<Report> {
        let turn = self.turn(id)?;
        ensure!(turn.state != State::Running, "capture still running");
        let mut files = Vec::new();
        let until = std::time::Instant::now() + Duration::from_millis(650);
        let mut read = self
            .db
            .prepare_cached("SELECT added,removed FROM counts WHERE id=?1 AND path=?2")?;
        let mut save = self
            .db
            .prepare_cached("INSERT OR IGNORE INTO counts VALUES(?1,?2,?3,?4)")?;
        let mut measured = Vec::new();
        for (path, pair) in self.pairs(id)? {
            let how = match (&pair.before, &pair.after) {
                (None, _) => How::Added,
                (_, None) => How::Deleted,
                _ => How::Changed,
            };
            let (added, removed) = match read
                .query_row(params![id, path], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?
            {
                Some(counts) => counts,
                None if std::time::Instant::now() < until => {
                    let (_, added, removed) = self.delta(&pair, false)?;
                    measured.push((path.clone(), added, removed));
                    (added, removed)
                }
                // Large sets remain readable. Individual files are still
                // available on request, and the next visit resumes counting.
                None => (0, 0),
            };
            files.push(Changed {
                path,
                how,
                added,
                removed,
                version: id.to_owned(),
            });
        }
        if !measured.is_empty() {
            let tx = self.db.unchecked_transaction()?;
            for (path, added, removed) in measured {
                save.execute(params![id, path, added, removed])?;
            }
            tx.commit()?;
        }
        Ok(Report::Files { turn, files })
    }

    pub fn diff(&self, id: &str, path: &str) -> Result<Diff> {
        let turn = self.turn(id)?;
        ensure!(turn.state != State::Running, "capture still running");
        let pair = self
            .db
            .query_row(
                "SELECT was,now FROM edits WHERE id=?1 AND path=?2",
                params![id, path],
                |row| {
                    Ok(Pair {
                        before: row.get(0)?,
                        after: row.get(1)?,
                    })
                },
            )
            .optional()?
            .context("file not part of this turn")?;
        Ok(self.delta(&pair, true)?.0)
    }

    fn delta(&self, pair: &Pair, show: bool) -> Result<(Diff, u32, u32)> {
        let old = pair
            .before
            .as_deref()
            .map(|key| self.image(key))
            .transpose()?;
        let new = pair
            .after
            .as_deref()
            .map(|key| self.image(key))
            .transpose()?;
        let mut texts = ["", ""];
        for (text, image) in texts.iter_mut().zip([old.as_ref(), new.as_ref()]) {
            if let Some(image) = image {
                if image.size > MAX_TEXT {
                    return Ok((Diff::only(About::Big(image.size)), 0, 0));
                }
                let Some(content) = image
                    .data
                    .as_ref()
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .filter(|s| !s.contains('\0'))
                else {
                    return Ok((Diff::only(About::NoText), 0, 0));
                };
                *text = content;
            }
        }
        let delta = TextDiff::configure()
            .timeout(Duration::from_millis(80))
            .diff_lines(texts[0], texts[1]);
        let mut added = 0;
        let mut removed = 0;
        for op in delta.ops().iter().filter(|op| op.tag() != DiffTag::Equal) {
            added += op.new_range().len() as u32;
            removed += op.old_range().len() as u32;
        }
        if !show {
            return Ok((Diff::default(), added, removed));
        }
        let mut diff = Diff::from_patch(&delta.unified_diff().to_string());
        if let (Some(a), Some(b)) = (&old, &new)
            && (a.mode ^ b.mode) & 0o111 != 0
        {
            diff.about.push(About::Runs(b.mode & 0o111 != 0));
        }
        Ok((diff, added, removed))
    }
}
