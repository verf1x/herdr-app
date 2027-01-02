//! The journal: all chats in one SQLite file, written by the engine alone.

use anyhow::{Result, bail};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};
use serde::{Serialize, de::DeserializeOwned};
use std::path::Path;
use talk::{Item, Time};

/// Each step makes the file of the version before into one of its own number.
const STEPS: [&str; 2] = [
    "
    CREATE TABLE facts (name TEXT PRIMARY KEY, data TEXT NOT NULL) WITHOUT ROWID;
    CREATE TABLE chats (id TEXT PRIMARY KEY, data TEXT NOT NULL) WITHOUT ROWID;
    CREATE TABLE items (
        chat TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
        place INTEGER NOT NULL,
        data TEXT NOT NULL,
        PRIMARY KEY (chat, place)
    ) WITHOUT ROWID;
",
    "ALTER TABLE chats ADD COLUMN closed INTEGER;",
];

pub struct Journal(Connection);

pub enum History {
    Page(talk::history::Page),
    Gone,
    Broken,
}

pub(crate) fn connection(file: &Path, flags: OpenFlags) -> rusqlite::Result<Connection> {
    // SQLite's default Windows VFS has a 1,040-byte path budget. Leave
    // space for the suffixes of WAL, shared memory and rollback journals.
    #[cfg(windows)]
    if file.as_os_str().as_encoded_bytes().len() >= 1024 {
        return Connection::open_with_flags_and_vfs(file, flags, "win32-longpath");
    }
    Connection::open_with_flags(file, flags)
}

impl Journal {
    pub fn open(file: &Path) -> Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

        // Private even if the umask permits other readers. SQLite inherits
        // the database mode when creating a WAL and shared memory. Restrict
        // existing sidecars too, before SQLite opens any descriptors.
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut side = file.as_os_str().to_os_string();
            side.push(suffix);
            #[cfg(windows)]
            let opened = if suffix.is_empty() {
                client::private::open_rw(file)
            } else {
                client::private::open_read(Path::new(&side))
            };
            #[cfg(unix)]
            let opened = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(suffix.is_empty())
                .truncate(false)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&side);
            let handle = match opened {
                Err(e) if !suffix.is_empty() && e.kind() == std::io::ErrorKind::NotFound => {
                    continue;
                }
                other => other?,
            };
            #[cfg(windows)]
            drop(handle);
            #[cfg(unix)]
            let metadata = handle.metadata()?;
            #[cfg(unix)]
            if !metadata.is_file() || metadata.nlink() != 1 {
                bail!("the journal must be a private regular file");
            }
            #[cfg(unix)]
            if metadata.mode() & 0o077 != 0 {
                handle.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
        }
        let mut db = connection(
            &file.canonicalize()?,
            OpenFlags::default() | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        // Readers can keep their snapshots while a writer commits. Sync the
        // WAL before confirming a queued message, settings or a finished turn.
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        #[cfg(target_os = "macos")]
        db.pragma_update(None, "fullfsync", true)?;
        db.pragma_update(None, "foreign_keys", true)?;
        db.pragma_update(None, "cache_size", -1024)?;
        let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let version = version as usize;
        if version > STEPS.len() {
            bail!("the journal was written by a newer version of the app");
        }
        for (n, step) in STEPS.iter().enumerate().skip(version) {
            let change = db.transaction()?;
            change.execute_batch(step)?;
            change.pragma_update(None, "user_version", n as u32 + 1)?;
            change.commit()?;
        }
        Ok(Self(db))
    }

    pub(crate) fn has_chats(&self) -> Result<bool> {
        Ok(self
            .0
            .query_row("SELECT EXISTS(SELECT 1 FROM chats)", [], |r| r.get(0))?)
    }

    pub fn contains(&self, id: &str) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM chats WHERE id = ?)",
            [id],
            |r| r.get(0),
        )?)
    }

    /// Keep a bad record in place. A later build may know how to read it.
    /// Only the engine writes the journal, so validate before changing a
    /// closed flag or allowing a new chat to claim the same key.
    pub fn records<T: DeserializeOwned>(
        &self,
        closed: bool,
        valid: impl Fn(&str, &T) -> bool,
    ) -> Result<Vec<T>> {
        let mut good = Vec::new();
        let mut broken = false;
        {
            let mut query = self.0.prepare(
                "SELECT id, CAST(data AS BLOB) FROM chats WHERE (closed IS NOT NULL) = ?",
            )?;
            let mut rows = query.query([closed])?;
            while let Some(row) = rows.next()? {
                let key = row.get_ref(0)?.as_str();
                let data = row.get_ref(1)?.as_blob()?;
                match (key, serde_json::from_slice(data)) {
                    (Ok(id), Ok(value)) if valid(id, &value) => good.push(value),
                    _ => broken = true,
                }
            }
        }
        if broken {
            self.preserve();
        }
        Ok(good)
    }

    /// A partial list could put later changes in the wrong slots. Never
    /// hand it to the engine, even when only the last item is unreadable.
    pub fn items(&self, chat: &str) -> Result<Option<Vec<Item>>> {
        let mut items = Vec::new();
        let complete = self.visit(chat, 0, None, |_, item| items.push(item))?;
        Ok(complete.then_some(items))
    }

    fn length(&self, chat: &str) -> Result<Option<usize>> {
        let last: Option<i64> = self
            .0
            .prepare_cached("SELECT max(place) FROM items WHERE chat=?1")?
            .query_row([chat], |r| r.get(0))?;
        let length = match last {
            None => 0,
            Some(last) => {
                let Some(n) = last
                    .checked_add(1)
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|n| *n > 0)
                else {
                    self.preserve();
                    return Ok(None);
                };
                n
            }
        };
        Ok(Some(length))
    }

    /// A desktop cursor nearly always knows its absolute place. A phone
    /// returning to an older visit may know only an id. In that case SQLite
    /// can locate the boundary without decoding a conversation in Rust.
    fn locate(&self, chat: &str, key: &talk::history::Anchor) -> Result<Option<usize>> {
        let Some(at) = key.at.map(i64::try_from).transpose().ok() else {
            return Ok(None);
        };
        const FOUND: &str = " AND CASE WHEN json_valid(data) THEN json_extract(data,'$.id')=?2 AND (?3 IS NULL OR json_extract(data,'$.at')=?3) END";
        if let Some(hint) = key.hint.and_then(|n| i64::try_from(n).ok()) {
            let sql = format!("SELECT place FROM items WHERE chat=?1 AND place=?4{FOUND}");
            let place = self
                .0
                .prepare_cached(&sql)?
                .query_row(params![chat, key.id, at, hint], |r| r.get::<_, i64>(0))
                .optional()?
                .and_then(|n| usize::try_from(n).ok());
            if place.is_some() {
                return Ok(place);
            }
        }
        let sql = format!("SELECT place FROM items WHERE chat=?1 AND place>=0{FOUND} LIMIT 1");
        Ok(self
            .0
            .prepare_cached(&sql)?
            .query_row(params![chat, key.id, at], |r| r.get::<_, i64>(0))
            .optional()?
            .and_then(|n| usize::try_from(n).ok()))
    }

    pub fn history(&self, chat: &str, read: &talk::history::Read) -> Result<History> {
        let Some(length) = self.length(chat)? else {
            return Ok(History::Broken);
        };
        let found = match read.anchor() {
            Some(key) => self.locate(chat, key)?,
            None => None,
        };
        let Some(range) = read.range(length, found) else {
            return Ok(History::Gone);
        };
        let mut items = Vec::with_capacity(range.len());
        if !self.visit(chat, range.start, Some(range.end), |_, item| {
            items.push(item)
        })? {
            return Ok(History::Broken);
        }
        Ok(History::Page(read.page(
            range.start,
            items,
            length - range.end,
        )))
    }

    /// A window-only range. Never load a suffix into a mutable Talk.
    /// The items of one chat are clustered by their absolute places.
    pub fn page(
        &self,
        chat: &str,
        range: impl FnOnce(usize) -> std::ops::Range<usize>,
    ) -> Result<Option<(usize, Vec<Item>)>> {
        let Some(length) = self.length(chat)? else {
            return Ok(None);
        };
        let page = range(length);
        let mut items = Vec::new();
        let valid = self.visit(chat, page.start, Some(page.end), |_, item| items.push(item))?;
        Ok(valid.then_some((page.start, items)))
    }

    /// A cold chat stays on disk while the window collects its prompts.
    pub fn outline(
        &self,
        chat: &str,
        before: usize,
        index: &mut talk::prompts::Outline,
    ) -> Result<bool> {
        self.visit(chat, 0, Some(before), |place, item| {
            index.push(place, &item)
        })
    }

    /// Stream a search. Keep only the matching places, even for long answers.
    pub fn matches(&self, chat: &str, phrase: &talk::Phrase) -> Result<Option<Vec<usize>>> {
        let mut places = Vec::new();
        let valid = self.visit(chat, 0, None, |place, item| {
            if phrase.is_said(&item) {
                places.push(place);
            }
        })?;
        Ok(valid.then_some(places))
    }

    fn visit(
        &self,
        chat: &str,
        start: usize,
        end: Option<usize>,
        mut take: impl FnMut(usize, Item),
    ) -> Result<bool> {
        {
            // Include negative indices when checking the beginning so an
            // invalid first index cannot silently disappear from a full read.
            let low = if start == 0 {
                i64::MIN
            } else {
                i64::try_from(start)?
            };
            let high = match end {
                Some(n) => i64::try_from(n)? - 1,
                None => i64::MAX,
            };
            let mut query=self.0.prepare_cached(
                "SELECT place, CAST(data AS BLOB) FROM items WHERE chat=?1 AND place BETWEEN ?2 AND ?3 ORDER BY place"
            )?;
            let mut rows = query.query(params![chat, low, high])?;
            let mut next = start;
            loop {
                let Some(row) = rows.next()? else {
                    if end.is_none_or(|n| next == n) {
                        return Ok(true);
                    }
                    break;
                };
                let place: i64 = row.get(0)?;
                if usize::try_from(place).ok() != Some(next) {
                    break;
                }
                let Ok(item) = serde_json::from_slice(row.get_ref(1)?.as_blob()?) else {
                    break;
                };
                take(next, item);
                next += 1;
            }
        }
        self.preserve();
        Ok(false)
    }

    /// VACUUM INTO includes committed WAL pages. Keep the first snapshot,
    /// even across restarts. A full disk must not hide the healthy chats.
    fn preserve(&self) {
        let Some(path) = self.0.path() else { return };
        let copy = Path::new(path).with_extension("broken.db");
        if copy.exists() {
            eprintln!(
                "Unreadable thread. Kept the existing journal copy at {}",
                copy.display()
            );
            return;
        }
        let temp = copy.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        let snapshot = || -> Result<()> {
            #[cfg(windows)]
            client::create_private(&temp, b"")?;
            #[cfg(unix)]
            use std::os::unix::fs::OpenOptionsExt;
            #[cfg(unix)]
            std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&temp)?;
            let saved = (|| -> Result<()> {
                self.0
                    .execute("VACUUM INTO ?", [temp.to_string_lossy().as_ref()])?;
                std::fs::hard_link(&temp, &copy)?;
                Ok(())
            })();
            let _ = std::fs::remove_file(&temp);
            saved
        };
        match snapshot() {
            Ok(()) => eprintln!(
                "Unreadable thread. Saved a journal copy at {}",
                copy.display()
            ),
            Err(e) => eprintln!("Unreadable thread. Could not copy journal: {e}"),
        }
    }

    pub fn fact<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        let query = "SELECT data FROM facts WHERE name = ?";
        let row = self.0.query_row(query, [name], |r| r.get::<_, String>(0));
        Ok(row
            .optional()?
            .map(|r| serde_json::from_str(&r))
            .transpose()?)
    }

    pub fn learn(&self, name: &str, fact: &impl Serialize) -> Result<()> {
        learn(&self.0, name, fact)
    }

    /// Only a run that marked its own generation can be known to have
    /// crashed. A clean handoff, an old journal or an intervening older
    /// engine must never trigger the optional retirement policy.
    pub(crate) fn begin_engine(&self, generation: u64) -> Result<bool> {
        let unfinished = self.fact::<u64>("active engine")?;
        let previous = generation.saturating_sub(1);
        let tx = self.0.unchecked_transaction()?;
        self.learn("list generation", &generation)?;
        self.learn("active engine", &generation)?;
        tx.commit()?;
        Ok(previous > 0 && unfinished == Some(previous))
    }

    pub(crate) fn end_engine(&self) -> Result<()> {
        self.learn("active engine", &0u64)
    }

    pub fn closed<T: DeserializeOwned>(&self, chat: &str) -> Result<T> {
        let row: String = self.0.query_row(
            "SELECT data FROM chats WHERE id = ? AND closed IS NOT NULL",
            [chat],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_str(&row)?)
    }

    /// None: there is no closed chat of this name.
    pub fn reopen<T: DeserializeOwned>(&self, chat: &str) -> Result<Option<T>> {
        let change =
            "UPDATE chats SET closed = NULL WHERE id = ? AND closed IS NOT NULL RETURNING data";
        let row = self.0.query_row(change, [chat], |r| r.get::<_, String>(0));
        Ok(row
            .optional()?
            .map(|r| serde_json::from_str(&r))
            .transpose()?)
    }

    pub fn remove(&self, chat: &str) -> Result<()> {
        self.0.execute("DELETE FROM chats WHERE id = ?", [chat])?;
        Ok(())
    }

    /// Everything done by `write` is there after a crash, or nothing of it.
    pub fn save(&mut self, write: impl FnOnce(&Writer) -> Result<()>) -> Result<()> {
        let writer = Writer(self.0.transaction()?);
        write(&writer)?;
        Ok(writer.0.commit()?)
    }
}

pub struct Writer<'a>(Transaction<'a>);

fn learn(database: &Connection, name: &str, fact: &impl Serialize) -> Result<()> {
    let data = serde_json::to_string(fact)?;
    let change = "INSERT INTO facts VALUES (?1, ?2) ON CONFLICT DO UPDATE SET data = ?2";
    database.execute(change, params![name, data])?;
    Ok(())
}

impl Writer<'_> {
    /// An empty conversation leaves no record. Either outcome belongs
    /// to the same transaction as the requesting window's receipt.
    pub fn close(&self, chat: &str, keep_at: Option<Time>) -> Result<()> {
        if let Some(at) = keep_at {
            let change = "UPDATE chats SET closed = ? WHERE id = ?";
            self.0.execute(change, params![at as i64, chat])?;
        } else {
            self.0.execute("DELETE FROM chats WHERE id = ?", [chat])?;
        }
        Ok(())
    }

    pub fn learn(&self, name: &str, fact: &impl Serialize) -> Result<()> {
        learn(&self.0, name, fact)
    }

    pub fn chat(&self, id: &str, data: &impl Serialize) -> Result<()> {
        let data = serde_json::to_string(data)?;
        let change =
            "INSERT INTO chats (id, data) VALUES (?1, ?2) ON CONFLICT DO UPDATE SET data = ?2";
        let mut change = self.0.prepare_cached(change)?;
        change.execute(params![id, data])?;
        Ok(())
    }

    /// Store the name of a closed session in the same transaction. An
    /// existing conversation retains its original closure time and items.
    pub fn closed(&self, id: &str, data: &impl Serialize, at: Time) -> Result<()> {
        let data = serde_json::to_string(data)?;
        let change = "INSERT INTO chats (id,data,closed) VALUES (?1,?2,?3) ON CONFLICT DO UPDATE SET data=?2 WHERE closed IS NOT NULL";
        anyhow::ensure!(
            self.0.execute(change, params![id, data, at as i64])? == 1,
            "Session is already open"
        );
        Ok(())
    }

    /// Forgets the items from this one on.
    pub fn cut(&self, chat: &str, place: usize) -> Result<()> {
        let change = "DELETE FROM items WHERE chat = ? AND place >= ?";
        let mut change = self.0.prepare_cached(change)?;
        change.execute(params![chat, place as i64])?;
        Ok(())
    }

    pub fn item(&self, chat: &str, place: usize, item: &Item) -> Result<()> {
        let data = serde_json::to_string(item)?;
        let change = "INSERT INTO items VALUES (?1, ?2, ?3) ON CONFLICT DO UPDATE SET data = ?3";
        let mut change = self.0.prepare_cached(change)?;
        change.execute(params![chat, place as i64, data])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use talk::{Body, Item};

    fn item(id: &str) -> Item {
        Item {
            id: id.into(),
            at: 1,
            end: None,
            over: false,
            body: Body::Text { text: id.into() },
        }
    }

    fn file(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("hn-journal-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder.join("journal.db")
    }

    #[test]
    fn a_private_journal_repairs_old_modes_and_rejects_an_aliased_sidecar() {
        #[cfg(unix)]
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
        let path = file("private");
        let parent = path.parent().unwrap();
        #[cfg(windows)]
        client::private::directory(parent).unwrap();
        std::fs::write(&path, "").unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let db = Journal::open(&path).unwrap();
        for name in ["journal.db", "journal.db-wal", "journal.db-shm"] {
            #[cfg(windows)]
            client::private::open_read(&parent.join(name)).unwrap();
            #[cfg(unix)]
            assert_eq!(
                std::fs::metadata(parent.join(name)).unwrap().mode() & 0o777,
                0o600
            );
        }
        drop(db);
        let other = parent.join("shop");
        std::fs::write(&other, "unchanged").unwrap();
        let wal = parent.join("journal.db-wal");
        #[cfg(unix)]
        {
            std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o644)).unwrap();
            symlink(&other, &wal).unwrap();
            assert!(Journal::open(&path).is_err());
            std::fs::remove_file(&wal).unwrap();
        }
        std::fs::hard_link(&other, &wal).unwrap();
        assert!(Journal::open(&path).is_err());
        #[cfg(unix)]
        assert_eq!(std::fs::metadata(&other).unwrap().mode() & 0o777, 0o644);
        assert_eq!(std::fs::read_to_string(other).unwrap(), "unchanged");
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn long_unicode_profiles_keep_their_wal_and_saved_chats() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut nested = root.path().to_owned();
        for _ in 0..7 {
            nested.push("магазин ".repeat(14).trim_end());
        }
        let profile = crate::Home::at(nested)?;
        let file = profile.journal();
        assert!(file.as_os_str().as_encoded_bytes().len() > 1040);
        let db = Journal::open(&file)?;
        db.learn("shop", &42)?;
        drop(db);
        assert_eq!(Journal::open(&file)?.fact::<usize>("shop")?, Some(42));
        Ok(())
    }

    #[test]
    fn only_a_contiguous_requested_range_is_a_page() {
        let home = tempfile::tempdir().unwrap();
        let db = home.path().join("journal.db");
        let mut j = Journal::open(&db).unwrap();
        let page = |j: &Journal| j.page("a", |n| n.saturating_sub(2)..n).unwrap();
        assert_eq!(page(&j), Some((0, vec![])));
        j.save(|w| {
            w.chat("a", &json!({"id":"a"}))?;
            for n in [0, 2, 3] {
                w.item("a", n, &item(&format!("i{n}")))?;
            }
            Ok(())
        })
        .unwrap();
        let tail = Some((2, vec![item("i2"), item("i3")]));
        assert_eq!(page(&j), tail);
        assert!(j.page("a", |_| 0..2).unwrap().is_none());
        assert!(
            j.matches("a", &talk::Phrase::new("i2").unwrap())
                .unwrap()
                .is_none()
        );
        assert!(db.with_extension("broken.db").is_file());
        j.save(|w| w.item("a", 1, &item("i1"))).unwrap();
        assert_eq!(
            j.matches("a", &talk::Phrase::new("i").unwrap()).unwrap(),
            Some(vec![0, 1, 2, 3])
        );
        assert_eq!(j.page("a", |_| 1..1).unwrap(), Some((1, vec![])));
        j.0.execute("UPDATE items SET place=-1 WHERE chat='a' AND place=0", [])
            .unwrap();
        assert_eq!(page(&j), tail);
        assert!(j.items("a").unwrap().is_none());
        assert!(j.page("a", |_| 0..2).unwrap().is_none());
    }

    #[test]
    fn recovery_only_follows_an_unfinished_immediately_preceding_engine() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("store");
        let journal = Journal::open(&file).unwrap();
        assert!(!journal.begin_engine(1).unwrap());
        drop(journal);
        let journal = Journal::open(&file).unwrap();
        assert!(journal.begin_engine(2).unwrap());
        journal.end_engine().unwrap();
        assert!(!journal.begin_engine(3).unwrap());
        // An older engine knew how to advance the list, but had no
        // retirement preference or crash marker to leave behind.
        journal.learn("list generation", &4u64).unwrap();
        assert!(!journal.begin_engine(5).unwrap());
        assert_eq!(journal.fact::<u64>("list generation").unwrap(), Some(5));
    }

    #[test]
    fn opening_the_journal_always_syncs_commits_including_after_an_upgrade() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("store");
        for _ in 0..2 {
            let Journal(db) = Journal::open(&file).unwrap();
            let mode: String = db
                .pragma_query_value(None, "journal_mode", |r| r.get(0))
                .unwrap();
            let sync: u32 = db
                .pragma_query_value(None, "synchronous", |r| r.get(0))
                .unwrap();
            assert_eq!(mode, "wal");
            assert_eq!(sync, 2, "FULL at every commit");
            #[cfg(target_os = "macos")]
            assert!(
                db.pragma_query_value::<bool, _>(None, "fullfsync", |r| r.get(0))
                    .unwrap()
            );
        }
    }

    #[test]
    fn what_was_saved_is_there_and_half_a_save_is_not() {
        let file = file("save");
        let mut j = Journal::open(&file).unwrap();
        j.save(|w| {
            w.chat("a", &json!({"id": "a"}))?;
            for n in 0..3 {
                w.item("a", n, &item(&format!("i{n}")))?;
            }
            Ok(())
        })
        .unwrap();
        let broken = j.save(|w| {
            w.cut("a", 0)?;
            bail!("no")
        });
        assert!(broken.is_err());
        j.save(|w| {
            w.cut("a", 2)?;
            w.item("a", 1, &item("new"))
        })
        .unwrap();
        drop(j);
        let j = Journal::open(&file).unwrap();
        assert_eq!(
            j.records::<Value>(false, |_, _| true).unwrap(),
            [json!({"id": "a"})]
        );
        assert_eq!(j.items("a").unwrap().unwrap(), [item("i0"), item("new")]);
        j.remove("a").unwrap();
        assert_eq!(
            (
                j.items("a").unwrap().unwrap(),
                j.records::<Value>(false, |_, _| true).unwrap()
            ),
            (vec![], vec![])
        );
        assert_eq!(j.fact::<u32>("x").unwrap(), None);
        j.learn("x", &1).unwrap();
        j.learn("x", &2).unwrap();
        assert_eq!(j.fact("x").unwrap(), Some(2));
        drop(j);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_closed_chat_is_out_of_the_way_and_comes_back_whole() {
        let file = file("close");
        // Written before chats could be closed.
        let db = Connection::open(&file).unwrap();
        db.execute_batch(STEPS[0]).unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();
        drop(db);
        let mut j = Journal::open(&file).unwrap();
        j.save(|w| {
            w.chat("a", &json!({"id": "a"}))?;
            w.item("a", 0, &item("i"))
        })
        .unwrap();
        assert_eq!(j.reopen::<Value>("a").unwrap(), None);
        j.save(|w| w.close("a", Some(5))).unwrap();
        assert_eq!(
            j.records::<Value>(false, |_, _| true).unwrap(),
            Vec::<Value>::new()
        );
        assert_eq!(j.reopen("a").unwrap(), Some(json!({"id": "a"})));
        assert_eq!(
            j.records::<Value>(false, |_, _| true).unwrap(),
            [json!({"id": "a"})]
        );
        assert_eq!(j.items("a").unwrap().unwrap(), [item("i")]);
        drop(j);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_journal_of_a_newer_app_is_left_alone() {
        let file = file("newer");
        drop(Journal::open(&file).unwrap());
        let db = Connection::open(&file).unwrap();
        db.pragma_update(None, "user_version", STEPS.len() as u32 + 1)
            .unwrap();
        assert!(Journal::open(&file).is_err());
        drop(db);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }
}
