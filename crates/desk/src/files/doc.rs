//! An open file: what is known of it, what the person changed, and what the disk
//! says meanwhile. No edit is lost and nobody's is written over unseen; which of
//! two stays is the person's choice. No pixels here.

use super::edits::Edit;
use feed::lang::book as tr;
use papers::{Entry, Found, NotSaved, Revision, Stamp, Text};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Loading,
    /// There is no such file.
    Gone,
    /// It can't be read, and why.
    Shut(String),
    Folder(Vec<Entry>),
    Text,
    /// Not a text.
    Other,
}

pub struct Doc {
    /// The checkout, and the file in it; one from elsewhere has its whole path.
    pub root: String,
    pub path: String,
    pub full: PathBuf,
    pub kind: Kind,
    /// The text as it is on the disk in this version.
    pub saved: String,
    pub version: String,
    /// When it was read last. None: it is to be read whatever is known.
    pub stamp: Option<Stamp>,
    pub size: u64,
    pub is_part: bool,
    pub letters: Option<&'static str>,
    /// The person has changed the text.
    pub dirty: bool,
    /// Somebody wrote the file under those changes.
    pub newer: Option<Text>,
    pub gone: bool,
    /// Why it could not be saved.
    pub failed: Option<String>,
    /// A folder or a binary file replaced the text being edited.
    pub replaced: bool,
    saving: bool,
}

/// What an answer of the disk changes on the screen.
#[derive(Debug, PartialEq, Eq)]
pub enum Came {
    Nothing,
    News,
    /// The editor has to show this text.
    Text(String),
}

impl Doc {
    pub fn new(root: &str, path: &str) -> Self {
        let whole = Path::new(root).join(path);
        // One of the checkout is known by its place in it, however it was named.
        let path = whole.strip_prefix(root).unwrap_or(&whole);
        Self {
            root: root.to_owned(),
            path: client::place::wire(path),
            full: whole.clone(),
            kind: Kind::Loading,
            saved: String::new(),
            version: String::new(),
            stamp: None,
            size: 0,
            is_part: false,
            letters: None,
            dirty: false,
            newer: None,
            gone: false,
            failed: None,
            replaced: false,
            saving: false,
        }
    }

    /// A save would spoil it.
    pub fn is_fixed(&self) -> bool {
        self.is_part || self.letters.is_some()
    }

    pub fn can_merge(&self) -> bool {
        self.is_text()
            && !self.is_fixed()
            && !self.replaced
            && !self.gone
            && self.newer.is_none()
            && self.failed.is_none()
            && !self.saving
    }

    fn is_text(&self) -> bool {
        self.kind == Kind::Text
    }

    /// The version last seen on disk, including the other side of a conflict.
    pub fn revision(&self) -> Option<Revision> {
        let stamp = self.stamp?;
        match &self.kind {
            Kind::Text => {
                let (part, version) = self
                    .newer
                    .as_ref()
                    .map(|n| (n.is_part, &n.version))
                    .unwrap_or((self.is_part, &self.version));
                Some(if part {
                    Revision::Metadata(stamp)
                } else {
                    Revision::Contents(version.clone())
                })
            }
            Kind::Other => Some(Revision::Metadata(stamp)),
            _ => None,
        }
    }

    /// `left`: what was not saved when the window was closed.
    pub fn came(&mut self, found: io::Result<Found>, left: Option<Edit>) -> Came {
        let was_replaced = std::mem::take(&mut self.replaced);
        let back = std::mem::take(&mut self.gone) || was_replaced;
        let news = |is: bool| if is { Came::News } else { Came::Nothing };
        match found {
            Err(e) => {
                self.stamp = None;
                self.gone = e.kind() == ErrorKind::NotFound;
                if self.gone {
                    self.newer = None;
                }
                if let Some(left) = left {
                    return self.recover(left);
                }
                let was = self.kind.clone();
                match self.gone {
                    // Its text outlives the file: it can be put back on the disk.
                    true if self.is_text() => {}
                    true => self.kind = Kind::Gone,
                    false if self.dirty => self.failed = Some(e.to_string()),
                    false => self.kind = Kind::Shut(e.to_string()),
                }
                news(was_replaced || back != self.gone || was != self.kind)
            }
            Ok(Found::Folder | Found::Other { .. }) if self.dirty || left.is_some() => {
                self.replaced = true;
                self.newer = None;
                self.stamp = None;
                if let Some(left) = left {
                    return self.recover(left);
                }
                news(!was_replaced)
            }
            Ok(Found::Same) => news(back),
            Ok(Found::Folder) => {
                let is_new = !matches!(self.kind, Kind::Folder(_));
                if is_new {
                    self.kind = Kind::Folder(vec![]);
                }
                news(is_new)
            }
            Ok(Found::Other { size, stamp }) => {
                (self.size, self.stamp, self.dirty) = (size, Some(stamp), false);
                self.kind = Kind::Other;
                Came::News
            }
            Ok(Found::Text(text)) => {
                (self.size, self.stamp) = (text.size, Some(text.stamp));
                if let Some(left) = left.filter(|l| l.text != text.text) {
                    self.saved = text.text.clone();
                    self.newer = (text.version != left.version).then_some(text);
                    return self.recover(left);
                }
                if self.is_text() && text.version == self.version {
                    let reverted = self.newer.take().is_some();
                    if reverted || back || self.saved.is_empty() {
                        self.saved = text.text;
                    }
                    return news(back || reverted);
                }
                if self.dirty {
                    let is_new = self.newer.as_ref().map(|n| &n.version) != Some(&text.version);
                    self.newer = Some(text);
                    return news(is_new || back);
                }
                Came::Text(self.show(text))
            }
        }
    }

    fn show(&mut self, text: Text) -> String {
        (self.version, self.saved) = (text.version, text.text);
        (self.size, self.stamp) = (text.size, Some(text.stamp));
        (self.is_part, self.letters) = (text.is_part, text.letters);
        (self.dirty, self.newer, self.failed) = (false, None, None);
        self.kind = Kind::Text;
        self.saved.clone()
    }

    fn recover(&mut self, left: Edit) -> Came {
        (self.version, self.dirty, self.kind) = (left.version, true, Kind::Text);
        Came::Text(left.text)
    }

    /// `same`: the text is again as it was saved. Gives the one that has come
    /// meanwhile: there is nothing left to choose between.
    pub fn typed(&mut self, same: bool) -> Option<String> {
        self.dirty = !same;
        match same {
            true => self.newer.take().map(|text| self.show(text)),
            false => None,
        }
    }

    /// The version to write over; none for a file that is made again. `None` in
    /// all: there is nothing to save, or it is being saved.
    pub fn start_save(&mut self) -> Option<Option<String>> {
        if self.saving
            || self.replaced
            || !self.is_text()
            || self.is_fixed()
            || !self.dirty && !self.gone
        {
            return None;
        }
        self.saving = true;
        Some((!self.gone).then(|| self.version.clone()))
    }

    /// True: the disk has another file there now, or none, and is to be read.
    pub fn end_save(&mut self, text: String, done: Result<(String, Stamp), NotSaved>) -> bool {
        (self.saving, self.failed) = (false, None);
        match done {
            Ok((version, stamp)) => {
                (self.version, self.saved, self.stamp) = (version, text, Some(stamp));
                (self.newer, self.gone) = (None, false);
                false
            }
            Err(NotSaved::Conflict | NotSaved::Gone) => {
                self.stamp = None;
                true
            }
            Err(NotSaved::Failed(e)) => {
                let words = tr::FILE_COULD_NOT_BE_SAVED.get();
                self.failed = Some(format!("{words}: {e}"));
                false
            }
        }
    }

    /// Which of the two stays. Gives the text to show when it is the one on the disk.
    pub fn choose(&mut self, mine: bool) -> Option<String> {
        let newer = self.newer.take()?;
        if mine {
            self.version = newer.version;
            return None;
        }
        Some(self.show(newer))
    }

    /// The file is gone, and what the person wrote is not needed.
    pub fn give_up(&mut self) {
        (self.dirty, self.kind) = (false, Kind::Gone);
    }

    /// What is to be written down until it is saved. `text`: as it is now.
    pub fn edit(&self, text: String) -> Option<Edit> {
        self.dirty.then(|| Edit {
            root: self.root.clone(),
            path: self.path.clone(),
            text,
            version: self.version.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(words: &str, version: &str) -> io::Result<Found> {
        Ok(Found::Text(Text {
            text: words.into(),
            version: version.into(),
            size: words.len() as u64,
            stamp: Stamp::default(),
            is_part: false,
            letters: None,
        }))
    }

    fn gone() -> io::Result<Found> {
        Err(ErrorKind::NotFound.into())
    }

    fn open() -> Doc {
        let mut doc = Doc::new("/w/shop", "/w/shop/a.rs");
        assert_eq!(doc.came(text("one", "1"), None), Came::Text("one".into()));
        doc
    }

    #[test]
    fn a_file_is_known_by_its_place_in_the_checkout() {
        assert_eq!(open().path, "a.rs");
        let out = Doc::new("/w/shop", "/etc/hosts");
        assert_eq!(
            (out.path.as_str(), out.full),
            ("/etc/hosts", "/etc/hosts".into())
        );
    }

    #[test]
    fn it_follows_the_disk_until_the_person_changes_it() {
        let mut doc = open();
        assert_eq!(doc.came(Ok(Found::Same), None), Came::Nothing);
        assert_eq!(doc.came(text("two", "2"), None), Came::Text("two".into()));
        doc.typed(false);
        assert_eq!(doc.came(text("three", "3"), None), Came::News);
        assert_eq!(doc.came(text("three", "3"), None), Came::Nothing);
        // Mine goes over theirs, by the version that was seen.
        assert_eq!(doc.choose(true), None);
        assert_eq!(doc.start_save(), Some(Some("3".into())));
        assert_eq!(doc.start_save(), None);
        assert!(!doc.end_save("mine".into(), Ok(("4".into(), Stamp::default()))));
        doc.typed(true);
        assert_eq!((doc.dirty, doc.start_save()), (false, None));
    }

    #[test]
    fn the_one_on_the_disk_can_be_taken() {
        let mut doc = open();
        doc.typed(false);
        doc.came(text("two", "2"), None);
        assert_eq!(doc.choose(false), Some("two".into()));
        assert!(!doc.dirty && doc.newer.is_none());
        // An edit that is undone has nothing to ask about.
        doc.typed(false);
        doc.came(text("three", "3"), None);
        assert_eq!(doc.typed(true), Some("three".into()));
        assert_eq!(doc.version, "3");
    }

    #[test]
    fn a_save_over_somebody_elses_text_reads_it_instead() {
        let mut doc = open();
        doc.typed(false);
        doc.start_save();
        assert!(doc.end_save("mine".into(), Err(NotSaved::Conflict)));
        assert_eq!((doc.stamp, doc.dirty), (None, true));
        doc.start_save();
        let full = io::Error::from(ErrorKind::StorageFull);
        assert!(!doc.end_save("mine".into(), Err(NotSaved::Failed(full))));
        assert!(doc.failed.is_some() && doc.dirty);
    }

    #[test]
    fn a_file_that_is_gone_can_be_made_again() {
        let mut doc = open();
        assert_eq!(doc.came(gone(), None), Came::News);
        assert_eq!(doc.came(gone(), None), Came::Nothing);
        assert_eq!((doc.gone, &doc.kind), (true, &Kind::Text));
        assert_eq!(doc.start_save(), Some(None));
        doc.end_save("one".into(), Ok(("1".into(), Stamp::default())));
        assert!(!doc.gone);
        // One that never was comes by itself once it is there.
        let mut doc = Doc::new("/w/shop", "b.rs");
        assert_eq!(doc.came(gone(), None), Came::News);
        assert_eq!(doc.kind, Kind::Gone);
        assert_eq!(doc.came(text("b", "1"), None), Came::Text("b".into()));
    }

    #[test]
    fn what_was_not_saved_comes_back() {
        let left = |version: &str| {
            Some(Edit {
                root: "/w/shop".into(),
                path: "a.rs".into(),
                text: "mine".into(),
                version: version.into(),
            })
        };
        let mut doc = Doc::new("/w/shop", "a.rs");
        let came = doc.came(text("one", "1"), left("1"));
        assert_eq!(
            (came, doc.newer.is_none()),
            (Came::Text("mine".into()), true)
        );
        assert_eq!(doc.edit("mine".into()), left("1"));
        // Somebody wrote the file while the window was closed.
        let mut doc = Doc::new("/w/shop", "a.rs");
        doc.came(text("two", "2"), left("1"));
        assert!(doc.dirty && doc.newer.is_some());
        // It was saved after all.
        let mut doc = Doc::new("/w/shop", "a.rs");
        doc.came(text("mine", "2"), left("1"));
        assert!(!doc.dirty && doc.version == "2");
        // Without the file they are there all the same.
        let mut doc = Doc::new("/w/shop", "a.rs");
        assert_eq!(doc.came(gone(), left("1")), Came::Text("mine".into()));
        assert!(doc.gone && doc.dirty);
    }

    #[test]
    fn a_part_of_a_file_is_only_read() {
        let mut doc = Doc::new("/w/shop", "a.log");
        let Ok(Found::Text(mut long)) = text("one", "1") else {
            unreachable!()
        };
        long.is_part = true;
        doc.came(Ok(Found::Text(long)), None);
        doc.typed(false);
        assert!(doc.is_fixed() && doc.start_save().is_none());
    }
}
