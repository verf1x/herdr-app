//! Texts the person has changed and not saved, one file each: they outlive the
//! view, the thread and the window.

mod transfer;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Recovery {
    Restore,
    Discard,
}

use crate::desk::Thread as Window;
use feed::lang::book as tr;
use gpui::AppContext;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::{fs, io};
use talk::wire::Row;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    pub root: String,
    pub path: String,
    pub text: String,
    /// Of the file it was made from.
    pub version: String,
}

impl Edit {
    fn full(&self) -> PathBuf {
        Path::new(&self.root).join(&self.path)
    }
}

#[derive(Default)]
enum Loading {
    #[default]
    Ready,
    Reading,
    Failed(String),
}

/// Plain data crosses from the disk worker. The editors and their shared
/// writers belong to the UI thread.
#[derive(Default)]
struct Loaded {
    main: BTreeMap<PathBuf, Edit>,
    windows: BTreeMap<Window, BTreeMap<PathBuf, Edit>>,
}

/// An offer cannot survive editing back to the same words, or closing and
/// opening a new editor whose first edit also had revision one.
#[derive(Clone, Default)]
struct Revision(Arc<()>);

impl PartialEq for Revision {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Revision {}

pub struct Edits {
    loading: Loading,
    /// Otherwise invisible copies waiting for the first file scan.
    unlisted: BTreeMap<String, Row>,
    all: BTreeMap<PathBuf, Edit>,
    revision: Revision,
    disk: Disk,
    // The main window keeps the drafts of closed windows, without keeping
    // their views or connections alive. Only the main window has children.
    windows: BTreeMap<Window, Rc<RefCell<Edits>>>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Offer {
    window: Window,
    revision: Revision,
    target: Revision,
    destination: u64,
}

impl Offer {
    fn time(&self) -> jiff::ZonedDateTime {
        jiff::Timestamp::from_millisecond(self.window.opened as i64)
            .unwrap_or_default()
            .to_zoned_datetime(jiff::tz::TimeZone::system())
    }

    pub(super) fn label(&self) -> String {
        let short: String = talk::one_line(&self.window.chat).chars().take(8).collect();
        format!("{} · {short}", self.time().strftime("%d.%m %H:%M"))
    }

    pub(super) fn details(&self, full: &Path) -> String {
        let path = talk::one_line(&client::place::wire(full));
        let at = self.time().strftime("%d.%m.%Y %H:%M:%S").to_string();
        let id = talk::one_line(&self.window.chat);
        format!("{path}\n{at}.{:03}\n{id}", self.window.opened % 1000)
    }
}

impl Window {
    fn matches(&self, row: &Row, edits: &Edits) -> bool {
        self.owns(row)
            || self.folder.is_empty()
                && self.chat == row.chat
                && self.opened == row.first_opened()
                && edits
                    .all
                    .values()
                    .all(|edit| edit.root == row.folder || edit.root == row.checkout)
    }
}

/// Keep these in a distinct envelope. An older reader must never mistake
/// a separate window's text for the main editor's draft.
#[derive(Serialize, Deserialize)]
struct Saved<T> {
    window: Window,
    edit: T,
}

/// What is still to be written, and where. Whoever writes takes the last state
/// of a file, one after another.
#[derive(Clone)]
pub struct Disk {
    folder: Option<PathBuf>,
    window: Option<Window>,
    waits: Arc<Mutex<HashMap<PathBuf, Option<Edit>>>>,
    writes: Arc<Mutex<()>>,
    active: Arc<Mutex<HashMap<PathBuf, Reservation>>>,
}

/// One private file. The worker holds this lock only across removal,
/// from the last eligibility check until the result is known. The UI
/// never waits on the filesystem.
#[derive(Clone, Default)]
pub(crate) struct Reservation {
    removed: Arc<Mutex<bool>>,
}

impl Reservation {
    pub(crate) fn wait(self) {
        drop(self.removed.lock().expect("no panic with it held"));
    }
}

impl Disk {
    fn file(&self, folder: &Path, full: &Path) -> PathBuf {
        Self::path(self.window.as_ref(), folder, full)
    }

    fn path(source: Option<&Window>, folder: &Path, full: &Path) -> PathBuf {
        if let Some(window) = source {
            let key = serde_json::to_vec(&(window, full)).expect("paths from the wire");
            return folder.join(format!("window-{:x}.json", Sha256::digest(key)));
        }
        let mut hash = DefaultHasher::new();
        full.hash(&mut hash);
        folder.join(format!("{:016x}.json", hash.finish()))
    }

    /// A closing window may still be writing or retrying a deletion.
    /// Reuse its writer if the same window is opened in the meantime.
    fn idle(&self) -> bool {
        Arc::strong_count(&self.writes) == 1
            && self.waits.lock().expect("no panic with it held").is_empty()
    }

    /// Writes down whatever waits.
    pub fn write(&self) {
        let _one = self.writes.lock().expect("no panic with it held");
        let waits = std::mem::take(&mut *self.waits.lock().expect("no panic with it held"));
        let Some(folder) = &self.folder else { return };
        for (full, edit) in waits {
            let file = self.file(folder, &full);
            let done = match &edit {
                None => fs::remove_file(&file).or_else(|e| match e.kind() {
                    std::io::ErrorKind::NotFound => Ok(()),
                    _ => Err(e),
                }),
                Some(edit) => {
                    let text = match &self.window {
                        Some(window) => serde_json::to_vec(&Saved {
                            window: window.clone(),
                            edit,
                        }),
                        None => serde_json::to_vec(edit),
                    }
                    .expect("plain data");
                    fs::create_dir_all(folder).and_then(|()| client::replace_private(&file, &text))
                }
            };
            if let Err(e) = done {
                // Retry on the next flush, unless another edit or deletion won.
                let mut waiting = self.waits.lock().expect("no panic with it held");
                waiting.entry(full).or_insert(edit);
                eprintln!("{}: {e}", file.display());
            }
        }
    }
}

impl Loaded {
    fn read(folder: &Path) -> io::Result<Self> {
        let mut loaded = Self::default();
        let files = match fs::read_dir(folder) {
            Ok(files) => files,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(loaded),
            Err(e) => return Err(e),
        };
        for entry in files {
            let entry = entry?;
            let file = entry.path();
            if file.extension().is_none_or(|e| e != "json") || !entry.file_type()?.is_file() {
                continue;
            }
            let bytes = fs::read(&file)?;
            if entry.file_name().as_encoded_bytes().starts_with(b"window-") {
                let Ok(Saved { window, edit }) = serde_json::from_slice::<Saved<Edit>>(&bytes)
                else {
                    continue;
                };
                let full = edit.full();
                if Disk::path(Some(&window), folder, &full) == file {
                    loaded.windows.entry(window).or_default().insert(full, edit);
                }
            } else if let Ok(edit) = serde_json::from_slice::<Edit>(&bytes) {
                loaded.main.insert(edit.full(), edit);
            }
        }
        Ok(loaded)
    }
}

impl crate::Model {
    /// The last view of a closed window can vanish before its background
    /// write completes. Wait for those writers too when the app quits.
    pub(crate) fn flush_writers(&self, cx: &gpui::App) -> gpui::Task<()> {
        let edits = self.file_edits.borrow();
        let mut writers = vec![edits.disk()];
        for window in edits.windows.values() {
            let slot = window.borrow();
            if !slot.disk.idle() {
                writers.push(slot.disk());
            }
        }
        cx.background_spawn(async move {
            for writer in writers {
                writer.write();
            }
        })
    }

    pub(crate) fn load_file_edits(&mut self, cx: &mut gpui::Context<Self>) {
        let mut edits = self.file_edits.borrow_mut();
        if matches!(edits.loading, Loading::Reading) {
            return;
        }
        let Some(folder) = edits.disk.folder.clone() else {
            return;
        };
        edits.loading = Loading::Reading;
        let read = cx.background_spawn(async move { Loaded::read(&folder) });
        cx.spawn(async move |model, cx| {
            let loaded = read.await;
            let _ = model.update(cx, |m, cx| {
                let mut edits = m.file_edits.borrow_mut();
                match loaded {
                    Ok(loaded) => {
                        edits.restore(loaded);
                        for (_, row) in std::mem::take(&mut edits.unlisted) {
                            if m.desk.row(&row.chat).is_none()
                                && (edits.has_separate(&row)
                                    || m.desk.kept.window_slot(&row).is_some())
                            {
                                m.desk.received_copy(row);
                            }
                        }
                    }
                    Err(e) => edits.loading = Loading::Failed(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Edits {
    pub(crate) fn pending(folder: Option<PathBuf>) -> Self {
        Self::empty(folder, None)
    }

    #[cfg(test)]
    pub(crate) fn new(folder: Option<PathBuf>) -> Self {
        let mut edits = Self::pending(folder.clone());
        if let Some(folder) = folder
            && let Ok(loaded) = Loaded::read(&folder)
        {
            edits.restore(loaded);
        }
        edits
    }

    fn restore(&mut self, loaded: Loaded) {
        self.all = loaded.main;
        for (window, all) in loaded.windows {
            self.window(window).borrow_mut().all = all;
        }
        self.loading = Loading::Ready;
    }

    pub(crate) fn ready(&self) -> bool {
        matches!(self.loading, Loading::Ready)
    }

    pub(super) fn failed(&self) -> bool {
        matches!(self.loading, Loading::Failed(..))
    }

    pub(crate) fn unavailable(&self) -> Option<String> {
        match &self.loading {
            Loading::Ready => None,
            Loading::Reading => Some(tr::READING_FILE_DRAFTS.get().into()),
            Loading::Failed(error) => {
                Some(format!("{} · {error}", tr::FILE_DRAFTS_UNAVAILABLE.get()))
            }
        }
    }

    fn empty(folder: Option<PathBuf>, window: Option<Window>) -> Self {
        Self {
            loading: Loading::Ready,
            unlisted: BTreeMap::new(),
            all: BTreeMap::new(),
            revision: Revision::default(),
            windows: BTreeMap::new(),
            disk: Disk {
                folder,
                window,
                waits: Arc::default(),
                writes: Arc::default(),
                active: Arc::default(),
            },
        }
    }

    fn window(&mut self, window: Window) -> Rc<RefCell<Edits>> {
        self.windows
            .entry(window)
            .or_insert_with_key(|key| {
                Rc::new(RefCell::new(Self::empty(
                    self.disk.folder.clone(),
                    Some(key.clone()),
                )))
            })
            .clone()
    }

    fn key(&self, row: &Row) -> Window {
        let mut key = Window {
            chat: row.chat.clone(),
            opened: row.first_opened(),
            folder: String::new(),
        };
        if !self
            .windows
            .get(&key)
            .is_some_and(|s| key.matches(row, &s.borrow()))
        {
            key.folder.clone_from(&row.folder);
        }
        key
    }

    #[cfg(test)]
    pub fn separate(&mut self, row: &Row) -> Rc<RefCell<Edits>> {
        self.try_separate(row).ok().expect("no removal in progress")
    }

    pub(crate) fn try_separate(&mut self, row: &Row) -> Result<Rc<RefCell<Edits>>, Reservation> {
        self.windows.retain(|_, slot| {
            let edits = slot.borrow();
            Rc::strong_count(slot) > 1 || !edits.all.is_empty() || !edits.disk.idle()
        });
        let slot = self.window(self.key(row));
        {
            let mut source = slot.borrow_mut();
            source.revision = Revision::default();
            let reservations = source.disk.active.clone();
            let mut active = reservations.lock().expect("no panic with it held");
            let mut wait = None;
            active.retain(|path, operation| {
                if !source.all.contains_key(path) {
                    // A restore already moved the edit. Leave its private
                    // cleanup alone unless the user writes a newer edit.
                    return true;
                }
                let Ok(removed) = operation.removed.try_lock() else {
                    wait = Some(operation.clone());
                    return true;
                };
                if *removed {
                    source.all.remove(path);
                }
                false
            });
            if let Some(wait) = wait {
                return Err(wait);
            }
        }
        Ok(slot)
    }

    pub fn has_separate(&self, row: &Row) -> bool {
        self.windows
            .get(&self.key(row))
            .is_some_and(|edits| !edits.borrow().all.is_empty())
    }

    /// The first list and file scan can finish in either order. Never
    /// show a stray empty copy, or bring back a row closed during the scan.
    pub(crate) fn keep_copies<'a>(
        &'a mut self,
        snapshot: bool,
        rows: &[Row],
        gone: &[String],
    ) -> impl FnMut(&Row) -> bool + use<'a> {
        if snapshot {
            self.unlisted.clear();
        } else if !self.unlisted.is_empty() {
            for chat in rows.iter().map(|row| &row.chat).chain(gone) {
                self.unlisted.remove(chat);
            }
        }
        move |row| {
            if self.ready() {
                return self.has_separate(row);
            }
            self.unlisted.insert(row.chat.clone(), row.clone());
            false
        }
    }

    fn closed<'a>(
        &'a self,
        model: &'a crate::Model,
    ) -> impl Iterator<Item = (&'a Window, &'a Rc<RefCell<Edits>>)> {
        self.windows.iter().filter(move |(window, slot)| {
            Rc::strong_count(slot) == 1
                && model.desk.has_list()
                && model.remote_machine().is_none()
                && model
                    .desk
                    .row(&window.chat)
                    .is_none_or(|r| !window.matches(r, &slot.borrow()))
                && !model.closing_chat(&window.chat)
        })
    }

    pub(super) fn closed_paths(
        &self,
        root: &str,
        model: &crate::Model,
        paths: &mut std::collections::HashSet<String>,
    ) {
        for (_, slot) in self.closed(model) {
            paths.extend(slot.borrow().paths(root).map(str::to_owned));
        }
    }

    fn offer_for(&self, model: &crate::Model, window: &Window, source: &Edits) -> Offer {
        Offer {
            window: window.clone(),
            revision: source.revision.clone(),
            target: self.revision.clone(),
            destination: model.draft_epoch,
        }
    }

    pub(super) fn has_closed(&self, root: &str, model: &crate::Model) -> bool {
        self.closed(model)
            .any(|(_, slot)| slot.borrow().paths(root).next().is_some())
    }

    pub(super) fn choices(&self, root: &str, model: &crate::Model) -> Vec<(String, Offer)> {
        let mut choices = Vec::new();
        for (window, slot) in self.closed(model) {
            let source = slot.borrow();
            for path in source.paths(root) {
                choices.push((path.into(), self.offer_for(model, window, &source)));
            }
        }
        choices
    }

    /// Just the owner and revision during layout. Copy text only on demand.
    pub(super) fn offer(
        &self,
        root: &str,
        full: &Path,
        choice: Option<&Offer>,
        model: &crate::Model,
    ) -> Option<Offer> {
        self.closed(model).find_map(|(window, slot)| {
            if choice.is_some_and(|choice| &choice.window != window) {
                return None;
            }
            let source = slot.borrow();
            let edit = source.of(full)?;
            (edit.root == root).then(|| self.offer_for(model, window, &source))
        })
    }

    pub(super) fn offered(&self, full: &Path, offer: &Offer) -> Option<Edit> {
        let src = self.windows.get(&offer.window)?.borrow();
        if self.revision != offer.target || src.revision != offer.revision {
            return None;
        }
        src.of(full).cloned()
    }

    /// The main view can see a closed editor's draft too.
    pub fn separate_conflict(&self, full: &Path, desk: &crate::Desk, path: &str) -> Option<String> {
        self.windows.values().find_map(|edits| {
            let edits = edits.borrow();
            edits
                .all
                .contains_key(full)
                .then(|| edits.warning(desk, path))
        })
    }

    pub fn warning(&self, desk: &crate::Desk, path: &str) -> String {
        let warning = tr::SAVE_EDITS_BEFORE_RESTORE.get();
        let Some(window) = &self.disk.window else {
            return warning.into();
        };
        let row = desk.row(&window.chat).filter(|r| window.matches(r, self));
        let Some(row) = row else {
            return format!(
                "{warning} · {} · {} · {}",
                tr::FILES.get(),
                tr::CLOSED_WINDOW_DRAFTS.get(),
                talk::one_line(path)
            );
        };
        let title = crate::words::called(&row.title);
        format!(
            "{warning} · {} · {title} · {}",
            tr::OPEN_WINDOW.get(),
            talk::one_line(path)
        )
    }

    pub fn of(&self, full: &Path) -> Option<&Edit> {
        self.all.get(full)
    }

    pub(super) fn has_draft_at(&self, affected: &super::manage::Affected) -> bool {
        self.all.keys().any(|path| affected.contains(path))
            || self
                .windows
                .values()
                .any(|slot| slot.borrow().has_draft_at(affected))
    }

    /// The files of a checkout that have some.
    pub fn paths(&self, root: &str) -> impl Iterator<Item = &str> {
        let here = self.all.values().filter(move |e| e.root == root);
        here.map(|e| e.path.as_str())
    }

    /// None: it is saved, or dropped. Gives what writes it down, if there is anything to.
    pub fn put(&mut self, full: &Path, edit: Option<Edit>) -> Option<Disk> {
        if self.all.get(full) == edit.as_ref() {
            return None;
        }
        self.revision = Revision::default();
        self.disk
            .active
            .lock()
            .expect("no panic with it held")
            .remove(full);
        match edit.clone() {
            Some(edit) => _ = self.all.insert(full.to_owned(), edit),
            None => _ = self.all.remove(full),
        }
        let mut waits = self.disk.waits.lock().expect("no panic with it held");
        waits.insert(full.to_owned(), edit);
        Some(self.disk.clone())
    }

    /// Saving an older revision must leave any later typing intact.
    pub fn saved(&mut self, full: &Path, over: Option<&str>, text: &str) -> Option<Disk> {
        let edit = self.of(full)?;
        if edit.text != text || over.is_some_and(|version| version != edit.version) {
            return None;
        }
        self.put(full, None)
    }

    pub fn disk(&self) -> Disk {
        self.disk.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(chat: &str, opened: talk::Time) -> Row {
        Row {
            chat: chat.into(),
            opened,
            folder: "/w/shop".into(),
            ..Default::default()
        }
    }

    #[test]
    fn protects_closed_window_drafts_in_a_nested_checkout() {
        let home = tempfile::tempdir().unwrap();
        let nested = home.path().join("folder/project");
        fs::create_dir_all(&nested).unwrap();
        let mut edits = Edits::new(None);
        let edit = Edit {
            root: nested.to_str().unwrap().into(),
            path: "missing.txt".into(),
            text: "draft".into(),
            version: "older".into(),
        };
        let path = edit.full();
        edits
            .separate(&row("closed", 1))
            .borrow_mut()
            .put(&path, Some(edit));

        let affected = crate::files::manage::Affected::new(home.path().join("folder"), None);
        let unrelated = crate::files::manage::Affected::new(home.path().join("other"), None);
        assert!(edits.has_draft_at(&affected));
        assert!(!edits.has_draft_at(&unrelated));
    }

    #[gpui::test]
    fn a_remote_cwd_is_never_an_invitation_to_recover_a_local_file(cx: &mut gpui::TestAppContext) {
        let model = cx.new(|cx| crate::Model::new(|_| 1, None, cx));
        model.update(cx, |m, cx| {
            let edit = Edit {
                root: "/w/shop".into(),
                path: "cart.txt".into(),
                text: "local".into(),
                version: "older".into(),
            };
            let path = edit.full();
            let mut edits = Edits::new(None);
            edits
                .separate(&row("lost", 1))
                .borrow_mut()
                .put(&path, Some(edit));
            assert!(edits.offer("/w/shop", &path, None, m).is_none());
            m.desk.here();
            m.desk.rows_came(Vec::new(), &[]);
            assert!(m.file_edits.borrow().ready());
            assert!(edits.offer("/w/shop", &path, None, m).is_some());
            assert!(edits.offer("/w/site", &path, None, m).is_none());
            m.attach_console(
                crate::Console::remote("peer/main".into(), "/w/shop".into(), 5).unwrap(),
                None,
                true,
                cx,
            );
            assert_eq!(m.remote_machine(), Some("peer"));
            assert!(edits.offer("/w/shop", &path, None, m).is_none());
            let mut paths = std::collections::HashSet::new();
            edits.closed_paths("/w/shop", m, &mut paths);
            assert!(paths.is_empty());
        });
    }

    #[test]
    fn old_window_files_confirm_a_unique_owner_only_in_their_original_folder() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("edits");
        fs::create_dir(&folder).unwrap();
        let full = Path::new("/w/shop/cart.txt");
        let key = serde_json::to_vec(&(serde_json::json!({"chat":"a", "opened":3}), full)).unwrap();
        let file = folder.join(format!("window-{:x}.json", Sha256::digest(key)));
        fs::write(file, br#"{"window":{"chat":"a","opened":3},"edit":{"root":"/w/shop","path":"cart.txt","text":"old","version":"one"}}"#).unwrap();
        let mut main = Edits::new(Some(folder));
        let mut other = row("a", 3);
        other.folder = "/w/site".into();
        assert!(!main.has_separate(&other));
        assert!(main.separate(&other).borrow().of(full).is_none());
        assert_eq!(
            main.separate(&row("a", 3)).borrow().of(full).unwrap().text,
            "old"
        );
    }

    #[test]
    fn a_late_save_cannot_remove_newer_text_or_a_different_base() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("edits");
        let mut main = Edits::new(Some(folder.clone()));
        let chat = "shop";
        let slot = main.separate(&row(chat, 3));
        let mut edits = slot.borrow_mut();
        let edit = Edit {
            root: "/w/shop".into(),
            path: "a.rs".into(),
            text: "latest".into(),
            version: "two".into(),
        };
        let path = edit.full();
        edits.put(&path, Some(edit.clone())).unwrap().write();
        assert!(edits.saved(&path, Some("two"), "earlier").is_none());
        assert!(edits.saved(&path, Some("one"), "latest").is_none());
        let mut again = Edits::new(Some(folder));
        assert_eq!(
            again.separate(&row(chat, 3)).borrow().of(&path),
            Some(&edit)
        );
    }

    #[test]
    fn window_names_cannot_choose_paths_or_impersonate_another_draft() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("edits");
        let mut main = Edits::new(Some(folder.clone()));
        let chat = "../../window.json";
        let slot = main.separate(&row(chat, 3));
        let mut edits = slot.borrow_mut();
        let edit = Edit {
            root: "/w/shop".into(),
            path: "a.rs".into(),
            text: "latest".into(),
            version: "two".into(),
        };
        let path = edit.full();
        edits.put(&path, Some(edit.clone())).unwrap().write();
        let files = fs::read_dir(&folder)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(files.len(), 1);
        let file = files[0].path();
        assert!(
            file.file_stem()
                .unwrap()
                .to_str()
                .unwrap()
                .strip_prefix("window-")
                .unwrap()
                .bytes()
                .all(|c| c.is_ascii_hexdigit())
        );
        assert!(serde_json::from_slice::<Edit>(&fs::read(&file).unwrap()).is_err());
        let mut main = Edits::new(Some(folder.clone()));
        assert!(main.of(&path).is_none());
        assert!(main.separate(&row(chat, 4)).borrow().of(&path).is_none());
        assert_eq!(main.separate(&row(chat, 3)).borrow().of(&path), Some(&edit));
        fs::rename(file, folder.join("window-renamed.json")).unwrap();
        assert!(!Edits::new(Some(folder)).has_separate(&row(chat, 3)));
    }

    #[test]
    fn a_failed_write_retries_the_latest_edits_and_leaves_no_partial_file() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("edits");
        fs::write(&folder, "shop").unwrap();
        let mut edits = Edits::new(Some(folder.clone()));
        let edit = Edit {
            root: "/w/shop".into(),
            path: "a.rs".into(),
            text: "latest".into(),
            version: "one".into(),
        };
        let file = edit.full();
        let disk = edits.put(&file, Some(edit.clone())).unwrap();
        disk.write();
        assert_eq!(fs::read_to_string(&folder).unwrap(), "shop");
        fs::remove_file(&folder).unwrap();
        disk.write();
        assert_eq!(Edits::new(Some(folder.clone())).of(&file), Some(&edit));
        let files = fs::read_dir(folder).unwrap().flatten().collect::<Vec<_>>();
        assert_eq!(files.len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(files[0].metadata().unwrap().permissions().mode() & 0o077, 0);
        }
    }

    #[gpui::test]
    fn quitting_after_a_window_closed_drains_its_latest_pending_write(
        cx: &mut gpui::TestAppContext,
    ) {
        let home = tempfile::tempdir().unwrap();
        let model =
            cx.new(|cx| crate::Model::new(|_| 1, Some(home.path().join("window.json")), cx));
        cx.run_until_parked();
        let edit = Edit {
            root: "/w/shop".into(),
            path: "cart.txt".into(),
            text: "latest".into(),
            version: "one".into(),
        };
        let owner = row("copy", 4);
        let full = edit.full();
        let delayed = model.update(cx, |m, _| {
            let slot = m.file_edits.borrow_mut().separate(&owner);
            let delayed = slot
                .borrow_mut()
                .put(
                    &full,
                    Some(Edit {
                        text: "old".into(),
                        ..edit.clone()
                    }),
                )
                .unwrap();
            slot.borrow_mut().put(&full, Some(edit.clone()));
            delayed
        });
        model.update(cx, |m, cx| {
            m.save_now();
            m.flush_writers(cx).detach();
        });
        cx.run_until_parked();
        let restored = || {
            Edits::new(Some(home.path().join("edits")))
                .separate(&owner)
                .borrow()
                .of(&full)
                .cloned()
        };
        assert_eq!(restored().as_ref(), Some(&edit));
        delayed.write();
        assert_eq!(restored().as_ref(), Some(&edit));
    }

    #[test]
    fn they_are_there_after_a_restart_until_they_are_saved() {
        let home = tempfile::tempdir().unwrap();
        let folder = Some(home.path().join("edits"));
        let edit = |path: &str, text: &str| Edit {
            root: "/w/shop".into(),
            path: path.into(),
            text: text.into(),
            version: "1".into(),
        };
        let mut edits = Edits::new(folder.clone());
        let (a, b) = (Path::new("/w/shop/a.rs"), Path::new("/etc/hosts"));
        edits.put(a, Some(edit("a.rs", "one")));
        edits.put(b, Some(edit("/etc/hosts", "two")));
        // The last one counts, however many were waiting.
        let disk = edits.put(a, Some(edit("a.rs", "three"))).unwrap();
        assert!(edits.put(a, Some(edit("a.rs", "three"))).is_none());
        disk.write();
        let mut again = Edits::new(folder.clone());
        assert_eq!(again.of(a).unwrap().text, "three");
        assert_eq!(
            again.paths("/w/shop").collect::<Vec<_>>(),
            ["/etc/hosts", "a.rs"]
        );
        again.put(a, None).unwrap().write();
        let last = Edits::new(folder);
        assert!(last.of(a).is_none() && last.of(b).is_some());
    }
}
