use super::*;
mod range;
use std::fs;
use std::process::Command;

struct Repo {
    _temp: tempfile::TempDir,
    folder: PathBuf,
    home: Home,
}
impl Repo {
    fn open() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let me = Self {
            _temp: temp,
            folder: root.join("Shop Чай"),
            home: Home::at(root.join("state"))?,
        };
        fs::create_dir(&me.folder)?;
        me.git(&["init", "--quiet"])?;
        fs::write(me.folder.join(".gitignore"), "secret\n")?;
        fs::write(me.folder.join("cart"), "in branch\n")?;
        me.git(&["add", "."])?;
        me.git(&["commit", "--quiet", "--no-gpg-sign", "-m", "shop"])?;
        fs::write(me.folder.join("cart"), "in index\n")?;
        me.git(&["add", "cart"])?;
        fs::write(me.folder.join("cart"), "before\n")?;
        Ok(me)
    }
    fn git(&self, args: &[&str]) -> Result<Vec<u8>> {
        let out = Command::new("git")
            .current_dir(&self.folder)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.folder.join("absent"))
            .args([
                "-c",
                "user.name=Shop",
                "-c",
                "user.email=shop@example.test",
                "-c",
                "core.autocrlf=false",
                "-c",
                "core.hooksPath=gone",
            ])
            .args(args)
            .output()?;
        ensure!(out.status.success(), "{:?}", out.stderr);
        Ok(out.stdout)
    }
    fn store(&self, chat: &str) -> Result<Store> {
        Store::open(&self.home, self.folder.to_str().unwrap(), chat)
    }
}
fn token(report: Report) -> String {
    let Report::Preview {
        token: Some(t),
        blocked,
        ..
    } = report
    else {
        panic!("expected a safe preview: {report:?}")
    };
    assert!(blocked.is_empty());
    t
}
fn blocked(report: Report) -> Vec<String> {
    let Report::Preview {
        token: None,
        blocked,
        ..
    } = report
    else {
        panic!("expected a conflict: {report:?}")
    };
    assert!(!blocked.is_empty());
    blocked
}

#[test]
fn the_turn_has_its_own_diff_across_restart_and_restores_without_touching_head_or_index()
-> Result<()> {
    let r = Repo::open()?;
    let head = r.git(&["rev-parse", "HEAD"])?;
    let index = fs::read(r.folder.join(".git/index"))?;
    let cart = r.folder.join("cart");
    let old = r.folder.join("Old name");
    let new = r.folder.join("New name");
    let secret = r.folder.join("secret");
    fs::write(&secret, "untracked and ignored")?;
    fs::write(&old, "original")?;
    let mut store = r.store("a")?;
    let first = Capture::new("send".into(), 1);
    let id = &first.id;
    store.begin(&first)?;
    assert_eq!(store.list()?[0].state, State::Running);
    fs::write(&cart, "after\n")?;
    fs::rename(&old, &new)?;
    fs::write(&secret, "changed outside")?;
    drop(store);
    let mut store = r.store("a")?;
    store.finish(&first)?;
    assert!(store.finish(&first).is_err());
    let Report::Files { files, turn } = store.files(id)? else {
        unreachable!()
    };
    assert_eq!(turn.count, 3);
    assert_eq!(
        files.iter().map(|f| f.how).collect::<Vec<_>>(),
        [How::Added, How::Deleted, How::Changed]
    );
    assert_eq!(
        files
            .iter()
            .map(|f| (f.added, f.removed))
            .collect::<Vec<_>>(),
        [(1, 0), (0, 1), (1, 1)]
    );
    assert_eq!(store.files(id)?, Report::Files { turn, files });
    assert!(store.diff(id, "secret").is_err());
    let shown = store.diff(id, "cart")?;
    let text = serde_json::to_string(&shown)?;
    assert!(
        text.contains("before") && text.contains("after") && !text.contains("in index"),
        "{text}"
    );
    assert!(r.store("b")?.files(id).is_err());
    let code = token(store.preview("window", id, false)?);
    assert!(store.apply("other", &code).is_err());
    let Report::Applied(turn) = store.apply("window", &code)? else {
        unreachable!()
    };
    assert!(turn.restored);
    assert!(store.apply("window", &code).is_err());
    assert_eq!(fs::read_to_string(&cart)?, "before\n");
    assert_eq!(fs::read_to_string(&old)?, "original");
    assert!(!new.exists());
    drop(store);
    let store = r.store("a")?;
    let code = token(store.preview("window", id, true)?);
    store.apply("window", &code)?;
    assert_eq!(fs::read_to_string(&cart)?, "after\n");
    assert!(!old.exists());
    assert_eq!(fs::read_to_string(&new)?, "original");
    assert_eq!(fs::read_to_string(&secret)?, "changed outside");
    assert_eq!(fs::read(r.folder.join(".git/index"))?, index);
    assert_eq!(r.git(&["rev-parse", "HEAD"])?, head);
    Ok(())
}

#[test]
fn a_change_after_preview_cancels_the_whole_restore_and_consumes_the_confirmation() -> Result<()> {
    let r = Repo::open()?;
    let mut s = r.store("a")?;
    let capture = Capture::new("msg".into(), 3);
    let id = &capture.id;
    s.begin(&capture)?;
    let cart = r.folder.join("cart");
    let other = r.folder.join("after");
    fs::write(&cart, "new")?;
    fs::write(&other, "also new")?;
    s.finish(&capture)?;
    let old = token(s.preview("desk", id, false)?);
    let current = token(s.preview("desk", id, false)?);
    assert!(s.apply("desk", &old).is_err());
    fs::write(&cart, "edited in another window")?;
    assert_eq!(blocked(s.apply("desk", &current)?), ["cart"]);
    assert_eq!(fs::read_to_string(&other)?, "also new");
    fs::write(&cart, "new")?;
    assert!(s.apply("desk", &current).is_err());
    let code = token(s.preview("desk", id, false)?);
    r.git(&["switch", "-c", "other"])?;
    assert_eq!(blocked(s.apply("desk", &code)?).len(), 2);
    assert_eq!(fs::read_to_string(&cart)?, "new");
    Ok(())
}

#[test]
fn overlapping_and_failed_captures_cannot_be_restored_and_identical_blobs_are_shared() -> Result<()>
{
    let r = Repo::open()?;
    let mut first = r.store("a")?;
    let mut second = r.store("b")?;
    let a = Capture::new("msg".into(), 1);
    let b = Capture::new("msg".into(), 4);
    first.begin(&a)?;
    second.begin(&b)?;
    fs::write(r.folder.join("cart"), "new")?;
    fs::write(r.folder.join("other"), "new")?;
    second.finish(&b)?;
    first.finish(&a)?;
    assert_eq!(first.list()?[0].state, State::Overlap);
    assert_eq!(second.list()?[0].state, State::Overlap);
    assert!(first.preview("h", &a.id, false).is_err());
    let count: i64 = first
        .db
        .query_row("SELECT count(*) FROM images", [], |row| row.get(0))?;
    assert_eq!(count, 3);
    let c = Capture::new("msg2".into(), 2);
    first.begin(&c)?;
    first.failed(&c)?;
    assert_eq!(first.turn(&c.id)?.state, State::Incomplete);
    assert!(first.preview("h", &c.id, false).is_err());
    Ok(())
}

#[test]
fn a_large_or_binary_file_is_not_offered_as_an_empty_text_patch() -> Result<()> {
    let r = Repo::open()?;
    let mut s = r.store("a")?;
    let ticket = Capture::new("go".into(), 1);
    s.begin(&ticket)?;
    let big = r.folder.join("big");
    fs::File::create(&big)?.set_len(checkout::MAX_FILE + 1)?;
    fs::write(r.folder.join("binary"), b"\0\x01")?;
    s.finish(&ticket)?;
    assert_eq!(s.diff(&ticket.id, "binary")?.about, [About::NoText]);
    assert_eq!(
        s.diff(&ticket.id, "big")?.about,
        [About::Big(checkout::MAX_FILE + 1)]
    );
    assert_eq!(blocked(s.preview("desk", &ticket.id, false)?), ["big"]);
    assert!(big.exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_symlink_substituted_for_a_parent_after_preview_cannot_redirect_a_restore() -> Result<()> {
    let r = Repo::open()?;
    let mut s = r.store("a")?;
    let dir = r.folder.join("code");
    fs::create_dir(&dir)?;
    fs::write(dir.join("file"), "old")?;
    let ticket = Capture::new("go".into(), 1);
    s.begin(&ticket)?;
    fs::write(dir.join("file"), "same")?;
    s.finish(&ticket)?;
    let code = token(s.preview("desk", &ticket.id, false)?);
    let other = r.folder.with_file_name("other");
    fs::rename(&dir, &other)?;
    std::os::unix::fs::symlink(&other, &dir)?;
    assert_eq!(blocked(s.apply("desk", &code)?), ["code/file"]);
    assert_eq!(fs::read_to_string(other.join("file"))?, "same");
    Ok(())
}

#[test]
fn resuming_a_partly_completed_restore_only_moves_verified_files() -> Result<()> {
    for step in 0..4 {
        let r = Repo::open()?;
        let mut s = r.store("a")?;
        let ticket = Capture::new("msg".into(), 1);
        let id = &ticket.id;
        let cart = r.folder.join("cart");
        s.begin(&ticket)?;
        fs::write(&cart, "changed")?;
        s.finish(&ticket)?;
        // Simulate process death at every rename boundary.
        s.db.execute("UPDATE turns SET phase='moving' WHERE id=?1", [id])?;
        let (saved, new) = restore::names(id, "cart");
        let (saved, new) = (r.folder.join(saved), r.folder.join(new));
        fs::write(&new, "before\n")?;
        if step > 0 {
            fs::rename(&cart, &saved)?
        }
        if step > 1 {
            fs::rename(&new, &cart)?
        }
        if step > 2 {
            fs::remove_file(&saved)?
        }
        drop(s);
        let s = r.store("a")?;
        let code = token(s.preview("window", id, false)?);
        s.apply("window", &code)?;
        assert_eq!(fs::read_to_string(&cart)?, "before\n");
        assert!(!saved.exists() && !new.exists());
        let code = token(s.preview("window", id, true)?);
        s.apply("window", &code)?;
        assert_eq!(fs::read_to_string(&cart)?, "changed");
    }
    Ok(())
}

#[test]
fn an_unrelated_file_next_to_a_recovery_is_never_replaced_or_deleted() -> Result<()> {
    let r = Repo::open()?;
    let mut s = r.store("a")?;
    let ticket = Capture::new("msg".into(), 1);
    let id = &ticket.id;
    let cart = r.folder.join("cart");
    s.begin(&ticket)?;
    fs::write(&cart, "changed")?;
    s.finish(&ticket)?;
    let (saved, new) = restore::names(id, "cart");
    for name in [saved, new] {
        let path = r.folder.join(name);
        fs::write(&path, "a different file")?;
        for phase in ["complete", "moving"] {
            s.db.execute("UPDATE turns SET phase=?2 WHERE id=?1", params![id, phase])?;
            assert_eq!(blocked(s.preview("window", id, false)?), ["cart"]);
            assert_eq!(fs::read_to_string(&path)?, "a different file");
            assert_eq!(fs::read_to_string(&cart)?, "changed");
        }
        fs::remove_file(&path)?;
    }
    Ok(())
}

#[test]
fn a_baseline_without_a_chat_is_retired_before_another_turn() -> Result<()> {
    let r = Repo::open()?;
    let mut first = r.store("a")?;
    let ticket = Capture::new("msg".into(), 1);
    first.begin(&ticket)?;
    let mut next = r.store("b")?;
    next.abandon(&[ticket.id.clone()].into())?;
    assert_eq!(first.list()?[0].state, State::Running);
    next.abandon(&Default::default())?;
    assert_eq!(first.list()?[0].state, State::Incomplete);
    let saved = Capture::new("msg".into(), 2);
    next.begin(&saved)?;
    fs::write(r.folder.join("cart"), "new")?;
    next.finish(&saved)?;
    assert_eq!(next.list()?[0].state, State::Ready);
    Ok(())
}
