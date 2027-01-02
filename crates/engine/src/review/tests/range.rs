use super::*;
use crate::review::rewind::{Permit, Span};
use std::sync::OnceLock;
use talk::kit::Through;

fn span(ids: &[&str]) -> Span {
    Span {
        before: true,
        first: 1,
        messages: ids
            .iter()
            .map(|name| Through {
                id: (*name).into(),
                at: 1,
            })
            .collect(),
    }
}

fn approved(store: &Store, span: &Span) -> Result<Permit> {
    let permit = OnceLock::new();
    let result = store.preview_range(span, &permit)?;
    assert!(
        matches!(result,Report::Rewind{token:Some(_),ref blocked,..} if blocked.is_empty()),
        "{result:?}"
    );
    permit.into_inner().context("missing grant")
}

#[test]
fn a_whole_range_is_one_undo_without_moving_the_index_or_unrelated_work() -> Result<()> {
    let r = Repo::open()?;
    let head = r.git(&["rev-parse", "HEAD"])?;
    let index = fs::read(r.folder.join(".git/index"))?;
    let mut store = r.store("shop")?;
    let cart = r.folder.join("cart");
    let new = r.folder.join("copy");
    let transient = r.folder.join("extra");
    let other = r.folder.join("mine");
    let a = Capture::new("one".into(), 1);
    let b = Capture::new("two".into(), 2);
    store.begin(&a)?;
    fs::write(&cart, "first\n")?;
    fs::write(&transient, "temporary")?;
    store.finish(&a)?;
    fs::write(&other, "between turns")?;
    store.begin(&b)?;
    fs::write(&cart, "second\nand third\n")?;
    fs::remove_file(&transient)?;
    fs::write(&new, "untracked")?;
    store.finish(&b)?;
    let span = span(&["one", "two"]);
    let permit = OnceLock::new();
    let Report::Rewind {
        turns,
        files,
        token: Some(_),
        ..
    } = store.preview_range(&span, &permit)?
    else {
        unreachable!()
    };
    assert_eq!(turns, 2);
    assert_eq!(
        files
            .iter()
            .map(|f| (f.path.as_str(), f.how, f.added, f.removed))
            .collect::<Vec<_>>(),
        [("cart", How::Changed, 1, 2), ("copy", How::Deleted, 0, 1)]
    );
    assert_eq!(store.list()?.len(), 2);
    assert_eq!(fs::read(&cart)?, b"second\nand third\n");
    store.apply_range(&span, permit.get().unwrap())?;
    assert_eq!(fs::read(&cart)?, b"before\n");
    assert!(!new.exists() && !transient.exists());
    assert_eq!(fs::read(&other)?, b"between turns");
    drop(store);
    let store = r.store("shop")?;
    let turns = store.list()?;
    assert_eq!(turns.len(), 3);
    let undo = &turns[0];
    assert_eq!(
        (undo.number, undo.rewound_to(), undo.count),
        (1, Some(2), 2)
    );
    assert!(undo.restored && !turns[1].restored && !turns[2].restored);
    assert!(store.apply_range(&span, permit.get().unwrap()).is_err());
    let receipt = token(store.preview("window", &undo.id, true)?);
    store.apply("window", &receipt)?;
    assert_eq!(fs::read(&cart)?, b"second\nand third\n");
    assert_eq!(fs::read(&new)?, b"untracked");
    assert_eq!(fs::read(&other)?, b"between turns");
    assert!(!transient.exists());
    assert_eq!(head, r.git(&["rev-parse", "HEAD"])?);
    assert_eq!(index, fs::read(r.folder.join(".git/index"))?);
    Ok(())
}

#[test]
fn a_gap_on_one_path_blocks_the_entire_range_even_when_the_bytes_cancel() -> Result<()> {
    let r = Repo::open()?;
    let mut store = r.store("shop")?;
    let cart = r.folder.join("cart");
    let a = Capture::new("one".into(), 1);
    let b = Capture::new("two".into(), 2);
    store.begin(&a)?;
    fs::write(&cart, "first")?;
    store.finish(&a)?;
    fs::write(&cart, "my independent change")?;
    store.begin(&b)?;
    fs::write(&cart, "before\n")?;
    fs::write(r.folder.join("file"), "from agent")?;
    store.finish(&b)?;
    let permit = OnceLock::new();
    let answer = store.preview_range(&span(&["one", "two"]), &permit)?;
    assert!(matches!(answer,Report::Rewind{token:None,ref blocked,..} if blocked==&["cart"]));
    assert!(permit.get().is_none());
    assert_eq!(fs::read(r.folder.join("file"))?, b"from agent");
    assert_eq!(store.list()?.len(), 2);
    Ok(())
}

#[test]
fn stale_or_ambiguous_ranges_cannot_leave_one_file_reverted() -> Result<()> {
    let r = Repo::open()?;
    let mut store = r.store("shop")?;
    let cart = r.folder.join("cart");
    let last = r.folder.join("end");
    let a = Capture::new("one".into(), 1);
    store.begin(&a)?;
    fs::write(&cart, "first")?;
    fs::write(&last, "last")?;
    store.finish(&a)?;
    let ready = span(&["one"]);
    for bad in [span(&[]), span(&["one", "missing"]), span(&["later"])] {
        assert!(store.preview_range(&bad, &OnceLock::new()).is_err());
    }
    let permit = approved(&store, &ready)?;
    fs::write(&last, "somebody else")?;
    assert!(store.apply_range(&ready, &permit).is_err());
    assert_eq!(fs::read(&cart)?, b"first");
    fs::write(&last, "last")?;
    r.git(&["checkout", "-q", "-b", "other"])?;
    assert!(store.apply_range(&ready, &permit).is_err());
    assert_eq!(fs::read(&cart)?, b"first");
    r.git(&["checkout", "-q", "-"])?;
    let b = Capture::new("one".into(), 1);
    store.begin(&b)?;
    assert!(store.preview_range(&ready, &OnceLock::new()).is_err());
    store.finish(&b)?;
    assert!(store.apply_range(&ready, &permit).is_err());
    assert_eq!(store.list()?.len(), 2);
    assert_eq!(fs::read(&last)?, b"last");
    Ok(())
}

#[test]
fn empty_captures_need_no_undo_and_shared_or_incomplete_captures_have_no_grant() -> Result<()> {
    let r = Repo::open()?;
    let mut own = r.store("shop")?;
    let mut other = r.store("other")?;
    let a = Capture::new("one".into(), 1);
    own.begin(&a)?;
    own.finish(&a)?;
    let clear = span(&["one"]);
    let permit = approved(&own, &clear)?;
    own.apply_range(&clear, &permit)?;
    assert_eq!(own.list()?.len(), 1);
    let b = Capture::new("two".into(), 2);
    let c = Capture::new("other".into(), 1);
    own.begin(&b)?;
    other.begin(&c)?;
    own.finish(&b)?;
    other.finish(&c)?;
    assert!(
        own.preview_range(&span(&["one", "two"]), &OnceLock::new())
            .is_err()
    );
    let d = Capture::new("later".into(), 3);
    own.begin(&d)?;
    own.failed(&d)?;
    let incomplete = Span {
        first: 3,
        ..span(&["later"])
    };
    assert!(own.preview_range(&incomplete, &OnceLock::new()).is_err());
    Ok(())
}
