//! Apply is a separate, one-use request. Check the entire set before changing
//! anything, then compare again on each move. Never write through a link or
//! replace a path created by a concurrent editor.
use super::{Checkout, Image, Pair, Report, State, Store, Turn, checkout, digest};
use anyhow::{Context, Result, ensure};
use cap_std::fs::{Dir, OpenOptions};
use rusqlite::{Transaction, TransactionBehavior, params};
use std::io::Write;
use uuid::Uuid;

const CONFIRM_MS: i64 = 60_000;

impl Store {
    pub(super) fn blocked(&self, root: &Checkout, turn: &Turn, undo: bool) -> Result<Vec<String>> {
        ensure!(
            matches!(turn.state, State::Ready | State::Interrupted),
            "no complete, exclusive capture"
        );
        ensure!(
            undo == turn.restored && turn.count > 0,
            "this preview is stale"
        );
        let matches:bool=self.db.query_row(
            "SELECT scope=?1 AND NOT EXISTS(SELECT 1 FROM turns WHERE phase='running' OR (phase='moving' AND id!=?2)) FROM turns WHERE id=?2",
            params![root.scope,turn.id],|r|r.get(0))?;
        let mut blocked = Vec::new();
        for (path, pair) in self.pairs(&turn.id)? {
            let ready = matches && ready(root, turn, &path, &pair, undo);
            if !ready {
                blocked.push(path);
            }
        }
        Ok(blocked)
    }

    pub fn preview(&self, holder: &str, id: &str, undo: bool) -> Result<Report> {
        let root = Checkout::open(self.path.clone())?;
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let turn = self.turn(id)?;
        let blocked = self.blocked(&root, &turn, undo)?;
        let now = crate::now() as i64;
        tx.execute(
            "DELETE FROM confirmations WHERE holder=?1 OR expires<?2",
            params![holder, now],
        )?;
        let token = if blocked.is_empty() {
            let token = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO confirmations VALUES(?1,?2,?3,?4,?5)",
                params![token, holder, id, undo, now + CONFIRM_MS],
            )?;
            Some(token)
        } else {
            None
        };
        tx.commit()?;
        Ok(Report::Preview {
            turn,
            undo,
            blocked,
            token,
        })
    }

    pub fn apply(&self, holder: &str, token: &str) -> Result<Report> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let (id, undo): (String, bool) = tx
            .query_row(
                "SELECT id,undo FROM confirmations JOIN turns USING(id)
             WHERE token=?1 AND holder=?2 AND expires>=?3 AND chat=?4",
                params![token, holder, crate::now() as i64, self.chat],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .context("preview expired")?;
        tx.execute("DELETE FROM confirmations WHERE id=?1", [&id])?;
        tx.commit()?;
        let root = Checkout::open(self.path.clone())?;
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let turn = self.turn(&id)?;
        let blocked = self.blocked(&root, &turn, undo)?;
        if !blocked.is_empty() {
            return Ok(Report::Preview {
                turn,
                undo,
                blocked,
                token: None,
            });
        }
        self.restore_checked(tx, root, turn, undo)
    }

    /// The caller has compared every path while holding this same transaction.
    pub(super) fn restore_checked(
        &self,
        tx: Transaction<'_>,
        root: Checkout,
        turn: Turn,
        undo: bool,
    ) -> Result<Report> {
        let id = turn.id.clone();
        // Verify all required blobs up front. A corrupt last image must
        // never cause an earlier file to be replaced.
        let pairs = self.pairs(&id)?;
        for pair in pairs.values() {
            let (source, target) = pair.sides(undo);
            for key in [source, target].into_iter().flatten() {
                ensure!(self.image(key)?.data.is_some(), "an image is unavailable");
            }
        }
        tx.execute("UPDATE turns SET phase='moving' WHERE id=?1", [&id])?;
        tx.commit()?;
        // A crash leaves the operation distinguishable from a clean restore.
        // On retry each completed move already matches the requested bytes.
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        for (path, pair) in pairs {
            self.replace(&root, &turn, &path, pair, undo)?;
        }
        tx.execute(
            "UPDATE turns SET phase='complete',restored=?1 WHERE id=?2",
            params![!undo, id],
        )?;
        tx.commit()?;
        Ok(Report::Applied(self.turn(&id)?))
    }

    fn replace(
        &self,
        root: &Checkout,
        turn: &Turn,
        path: &str,
        pair: Pair,
        undo: bool,
    ) -> Result<()> {
        let (expected, wanted) = pair.sides(undo);
        let step = Progress::read(root, turn, path, &pair, undo)?;
        let Some(parent) = root.parent(path, wanted.is_some())? else {
            ensure!(step.done, "missing parent");
            return Ok(());
        };
        let name = checkout::name(path)?;
        let (saved, staged) = names(&turn.id, path);
        let dir = parent.try_clone()?.into_std_file();
        let rename = |from: &str, to: &str| {
            client::place::move_new_at(&dir, from.as_ref(), &dir, to.as_ref())
        };
        let check = |name: &str, key: &str| -> Result<()> {
            ensure!(
                checkout::read(&parent, name, None)?.is_some_and(|image| image.key == key),
                "a file changed while restoring"
            );
            Ok(())
        };
        let mut scratch = Scratch {
            dir: &parent,
            name: &staged,
            owned: None,
        };
        if !step.done {
            if let Some(key) = wanted {
                if !step.prepared {
                    scratch.write(&self.image(key)?)?;
                }
                check(&staged, key)?;
            }
            if let Some(key) = expected
                && !step.saved
            {
                rename(name, &saved)?;
                // Check the bytes of the actual entry moved. A concurrent
                // editor may have replaced it since the check above.
                if let Err(why) = check(&saved, key) {
                    rename(&saved, name)
                        .with_context(|| format!("the file was kept alongside it as {saved}"))?;
                    return Err(why);
                }
            }
            if wanted.is_some() {
                if let Err(error) = rename(&staged, name) {
                    if expected.is_some() {
                        rename(&saved, name).with_context(|| {
                            format!("the file was kept alongside it as {saved}")
                        })?;
                    }
                    return Err(error.into());
                }
                scratch.owned = None;
            }
        }
        // Only remove an original or a staged image if its bytes are
        // still ours. A foreign file beside the restored path stays put.
        if let Some(key) = wanted {
            check(name, key)?;
        } else {
            ensure!(
                checkout::read(&parent, name, None)?.is_none(),
                "a file appeared during restore"
            );
        }
        if let Some(key) = expected
            && (step.saved || !step.done)
        {
            check(&saved, key)?;
            parent.remove_file(saved)?;
        }
        if step.done
            && step.prepared
            && let Some(key) = wanted
        {
            check(&staged, key)?;
            parent.remove_file(&staged)?;
        }
        Ok(())
    }
}

pub(super) fn names(id: &str, path: &str) -> (String, String) {
    let salt = digest(format!("{id}:{path}").as_bytes());
    (
        format!(".herdr-review-{salt}-saved"),
        format!(".herdr-review-{salt}-new"),
    )
}

pub(super) fn ready(root: &Checkout, turn: &Turn, path: &str, pair: &Pair, undo: bool) -> bool {
    Progress::read(root, turn, path, pair, undo).is_ok()
}

struct Progress {
    prepared: bool,
    saved: bool,
    done: bool,
}

impl Progress {
    fn read(root: &Checkout, turn: &Turn, path: &str, pair: &Pair, undo: bool) -> Result<Self> {
        let (expected, wanted) = pair.sides(undo);
        ensure!(
            [expected, wanted]
                .into_iter()
                .flatten()
                .all(|key| !key.starts_with('!')),
            "the change includes a special or oversized file"
        );
        let found = root.read(path)?;
        let current = found.as_ref().map(|b| b.key.as_str());
        let resumed = turn.state == State::Interrupted;
        let (saved, prepared) = if let Some(dir) = root.parent(path, false)? {
            let (backup, staged) = names(&turn.id, path);
            let kept = |name: &str, key: Option<&str>| -> Result<bool> {
                let Some(image) = checkout::read(&dir, name, None)? else {
                    return Ok(false);
                };
                ensure!(
                    resumed && key == Some(image.key.as_str()),
                    "a file beside this change needs attention"
                );
                Ok(true)
            };
            (kept(&backup, expected)?, kept(&staged, wanted)?)
        } else {
            (false, false)
        };
        let done = resumed && current == wanted;
        ensure!(
            done || if saved {
                current.is_none()
            } else {
                current == expected
            },
            "this file changed after the preview"
        );
        Ok(Self {
            prepared,
            saved,
            done,
        })
    }
}

struct Scratch<'a> {
    dir: &'a Dir,
    name: &'a str,
    owned: Option<(String, String)>,
}

impl Scratch<'_> {
    fn write(&mut self, image: &Image) -> Result<()> {
        let mut opt = OpenOptions::new();
        opt.write(true).create_new(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            opt.mode(0o600);
        }
        let mut f = self.dir.open_with(self.name, &opt)?;
        f.write_all(image.data.as_ref().context("missing content")?)?;
        #[cfg(unix)]
        {
            use cap_std::fs::{Permissions, PermissionsExt};
            f.set_permissions(Permissions::from_mode(image.mode & 0o777))?;
        }
        let file = f.into_std();
        file.sync_all()?;
        self.owned = Some((checkout::stamp(&file)?.0, image.key.clone()));
        Ok(())
    }
}
impl Drop for Scratch<'_> {
    fn drop(&mut self) {
        // The name is in the user's checkout. Never delete an editor's
        // replacement, even when staging or the final rename failed.
        if let Some((stamp, key)) = &self.owned
            && let Ok(Some(image)) = checkout::read(self.dir, self.name, None)
            && &image.stamp == stamp
            && &image.key == key
        {
            let _ = self.dir.remove_file(self.name);
        }
    }
}

#[test]
fn a_replaced_staging_file_is_not_ours_to_remove() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = Dir::open_ambient_dir(temp.path(), cap_std::ambient_authority())?;
    let name = "preview";
    dir.write("source", "before")?;
    let image = checkout::read(&dir, "source", None)?.unwrap();
    let mut scratch = Scratch {
        dir: &dir,
        name,
        owned: None,
    };
    scratch.write(&image)?;
    dir.remove_file(name)?;
    dir.write(name, "other")?;
    drop(scratch);
    assert_eq!(dir.read(name)?, b"other");
    Ok(())
}
