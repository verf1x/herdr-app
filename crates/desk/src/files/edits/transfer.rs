//! Only a worker touches files during recovery. A reservation is for one
//! private path; any newer write invalidates it, even with identical text.
use super::*;

fn changed() -> io::Error {
    io::Error::from(io::ErrorKind::WouldBlock)
}

struct Reserved {
    disk: Disk,
    full: PathBuf,
    reservation: Reservation,
}

impl Reserved {
    fn new(disk: &Disk, full: &Path) -> Option<Self> {
        let mut active = disk.active.lock().expect("no panic with it held");
        if active.contains_key(full) {
            return None;
        }
        let reservation = Reservation::default();
        active.insert(full.into(), reservation.clone());
        Some(Self {
            disk: disk.clone(),
            full: full.into(),
            reservation,
        })
    }

    fn file(&self) -> io::Result<PathBuf> {
        let folder = self.disk.folder.as_deref().ok_or_else(changed)?;
        Ok(self.disk.file(folder, &self.full))
    }

    fn check(&self) -> io::Result<()> {
        let active = self.disk.active.lock().expect("no panic with it held");
        if !active
            .get(&self.full)
            .is_some_and(|r| Arc::ptr_eq(&r.removed, &self.reservation.removed))
            || self
                .disk
                .waits
                .lock()
                .expect("no panic with it held")
                .contains_key(&self.full)
        {
            return Err(changed());
        }
        Ok(())
    }

    // A changed private file is never treated as the one that was offered.
    fn verify(&self, edit: &Edit, remove: bool) -> io::Result<()> {
        let _one = self.disk.writes.lock().expect("no panic with it held");
        self.check()?;
        let file = self.file()?;
        if !file.symlink_metadata()?.is_file() {
            return Err(changed());
        }
        let bytes = fs::read(&file)?;
        let saved = match &self.disk.window {
            Some(window) => {
                let saved: Saved<Edit> = serde_json::from_slice(&bytes)?;
                if &saved.window != window {
                    return Err(changed());
                }
                saved.edit
            }
            None => serde_json::from_slice(&bytes)?,
        };
        if &saved != edit {
            return Err(changed());
        }
        if !remove {
            return self.check();
        }
        let mut removed = self
            .reservation
            .removed
            .lock()
            .expect("no panic with it held");
        self.check()?;
        fs::remove_file(file)?;
        *removed = true;
        Ok(())
    }
}

impl Drop for Reserved {
    fn drop(&mut self) {
        let mut active = self.disk.active.lock().expect("no panic with it held");
        if active
            .get(&self.full)
            .is_some_and(|r| Arc::ptr_eq(&r.removed, &self.reservation.removed))
        {
            active.remove(&self.full);
        }
    }
}

pub(in crate::files) struct Transfer {
    source: Reserved,
    target: Option<Reserved>,
    edit: Edit,
}

impl Transfer {
    pub(in crate::files) fn check(&self) -> io::Result<()> {
        // A window may just have closed, before its debounced write.
        self.source.disk.write();
        self.source.verify(&self.edit, false)
    }

    pub(in crate::files) fn publish(&self) -> io::Result<()> {
        let target = self.target.as_ref().ok_or_else(changed)?;
        let bytes = serde_json::to_vec(&self.edit)?;
        let publish = client::prepare_private(&target.file()?, &bytes)?;
        self.source.verify(&self.edit, false)?;
        let _one = target.disk.writes.lock().expect("no panic with it held");
        target.check()?;
        publish()
    }

    pub(in crate::files) fn discard(&self) -> io::Result<()> {
        self.source.verify(&self.edit, true)
    }

    pub(in crate::files) fn finish(self, accepted: bool) -> io::Result<()> {
        if accepted {
            self.discard()
        } else {
            // The recipient moved away after publication. Withdraw only
            // this operation's private file and never another editor's.
            self.target
                .as_ref()
                .ok_or_else(changed)?
                .verify(&self.edit, true)
        }
    }
}

impl Edits {
    pub(in crate::files) fn transfer(
        &self,
        full: &Path,
        offer: &Offer,
        choice: Recovery,
    ) -> Option<Transfer> {
        let edit = self.offered(full, offer)?;
        let source = self.windows.get(&offer.window)?.borrow();
        let target = if choice == Recovery::Restore {
            if self.all.contains_key(full) {
                return None;
            }
            Some(Reserved::new(&self.disk, full)?)
        } else {
            None
        };
        Some(Transfer {
            source: Reserved::new(&source.disk, full)?,
            target,
            edit,
        })
    }

    /// The worker has committed this exact file. A confirmed discard
    /// must no longer block a restore, even if a different draft from
    /// the same window finished first. Never consume a reopened editor.
    pub(in crate::files) fn accept(&mut self, operation: &Transfer, offer: &Offer) -> bool {
        let full = &operation.source.full;
        let restore = operation.target.is_some();
        if operation.source.disk.window.as_ref() != Some(&offer.window)
            || operation.source.check().is_err()
        {
            return false;
        }
        if restore && (self.revision != offer.target || self.all.contains_key(full)) {
            return false;
        }
        let Some(source) = self.windows.get(&offer.window) else {
            return false;
        };
        let mut source = source.borrow_mut();
        if restore && source.revision != offer.revision {
            return false;
        }
        let Some(edit) = source.all.remove(full) else {
            return false;
        };
        source.revision = Revision::default();
        if restore {
            self.all.insert(full.to_owned(), edit);
            self.revision = Revision::default();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(folder: &Path) -> (Edits, Edit, Offer) {
        let mut main = Edits::new(Some(folder.to_owned()));
        let edit = Edit {
            root: "/w/shop".into(),
            path: "cart.txt".into(),
            text: "pending".into(),
            version: "original".into(),
        };
        let row = Row {
            chat: "cart".into(),
            folder: edit.root.clone(),
            opened: 8,
            ..Default::default()
        };
        let child = main.separate(&row);
        child
            .borrow_mut()
            .put(&edit.full(), Some(edit.clone()))
            .unwrap()
            .write();
        let offer = Offer {
            window: Window::of(&row),
            revision: child.borrow().revision.clone(),
            target: main.revision.clone(),
            destination: 1,
        };
        (main, edit, offer)
    }

    #[test]
    fn withdrawing_a_published_draft_keeps_its_source_and_allows_a_retry() {
        let folder = tempfile::tempdir().unwrap();
        let (mut main, edit, offer) = setup(folder.path());
        let path = edit.full();
        let first = main.transfer(&path, &offer, Recovery::Restore).unwrap();
        first.check().unwrap();
        assert!(main.transfer(&path, &offer, Recovery::Restore).is_none());
        assert!(main.transfer(&path, &offer, Recovery::Discard).is_none());
        first.publish().unwrap();
        first.finish(false).unwrap();
        let reloaded = || Edits::new(Some(folder.path().into()));
        assert!(reloaded().of(&path).is_none());
        assert_eq!(
            reloaded().windows[&offer.window].borrow().of(&path),
            Some(&edit)
        );
        let next = main.transfer(&path, &offer, Recovery::Restore).unwrap();
        next.publish().unwrap();
        assert!(main.accept(&next, &offer));
        next.finish(true).unwrap();
        let loaded = reloaded();
        assert_eq!(loaded.of(&path), Some(&edit));
        assert!(loaded.windows.is_empty());
    }

    #[test]
    fn cancelling_after_publication_never_deletes_a_newer_identical_edit() {
        let folder = tempfile::tempdir().unwrap();
        let (mut main, edit, offer) = setup(folder.path());
        let path = edit.full();
        let transfer = main.transfer(&path, &offer, Recovery::Restore).unwrap();
        transfer.publish().unwrap();
        main.put(&path, Some(edit.clone())).unwrap().write();
        assert!(!main.accept(&transfer, &offer));
        assert!(transfer.finish(false).is_err());
        let loaded = Edits::new(Some(folder.path().into()));
        assert_eq!(loaded.of(&path), Some(&edit));
        assert_eq!(
            loaded.windows[&offer.window].borrow().of(&path),
            Some(&edit)
        );
    }

    #[test]
    fn a_private_file_created_after_the_offer_is_never_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let (main, edit, offer) = setup(folder.path());
        let path = edit.full();
        let transfer = main.transfer(&path, &offer, Recovery::Restore).unwrap();
        transfer.check().unwrap();
        let file = main.disk.file(folder.path(), &path);
        fs::write(&file, "different").unwrap();
        assert!(transfer.publish().is_err());
        assert_eq!(fs::read_to_string(file).unwrap(), "different");
        assert_eq!(main.offered(&path, &offer), Some(edit));
    }

    #[test]
    fn an_existing_edit_awaiting_deletion_stops_a_transfer_even_if_disk_is_empty() {
        let folder = tempfile::tempdir().unwrap();
        let (mut main, edit, mut offer) = setup(folder.path());
        let path = edit.full();
        main.put(&path, Some(edit.clone()));
        let pending = main.put(&path, None).unwrap();
        offer.target = main.revision.clone();
        let transfer = main.transfer(&path, &offer, Recovery::Restore).unwrap();
        assert!(transfer.publish().is_err());
        pending.write();
        assert!(Edits::new(Some(folder.path().into())).of(&path).is_none());
        assert_eq!(main.offered(&path, &offer), Some(edit));
    }

    #[test]
    fn discard_rechecks_the_private_file_even_if_the_model_did_not_see_the_change() {
        let folder = tempfile::tempdir().unwrap();
        let (main, edit, offer) = setup(folder.path());
        let path = edit.full();
        let transfer = main.transfer(&path, &offer, Recovery::Discard).unwrap();
        transfer.check().unwrap();
        let file = transfer.source.file().unwrap();
        let newer = Saved {
            window: offer.window.clone(),
            edit: Edit {
                text: "new".into(),
                ..edit
            },
        };
        fs::write(&file, serde_json::to_vec(&newer).unwrap()).unwrap();
        assert!(transfer.discard().is_err());
        let loaded = Edits::new(Some(folder.path().into()));
        assert_eq!(
            loaded.windows[&offer.window].borrow().of(&path),
            Some(&newer.edit)
        );
    }

    #[test]
    fn choosing_one_of_two_closed_drafts_for_discard_does_not_cancel_the_other_confirmation() {
        let folder = tempfile::tempdir().unwrap();
        let (mut main, edit, mut offer) = setup(folder.path());
        let first = edit.full();
        let second_edit = Edit {
            path: "total.txt".into(),
            ..edit
        };
        let second = second_edit.full();
        {
            let mut slot = main.windows[&offer.window].borrow_mut();
            slot.put(&second, Some(second_edit)).unwrap().write();
            offer.revision = slot.revision.clone();
        }
        let a = main.transfer(&first, &offer, Recovery::Discard).unwrap();
        let b = main.transfer(&second, &offer, Recovery::Discard).unwrap();
        a.discard().unwrap();
        b.discard().unwrap();
        assert!(main.accept(&b, &offer));
        assert!(main.accept(&a, &offer));
        assert!(main.windows[&offer.window].borrow().all.is_empty());
        assert!(Edits::new(Some(folder.path().into())).windows.is_empty());
    }

    #[test]
    fn a_discard_committed_before_reopen_cannot_resurrect_or_consume_a_new_edit() {
        let folder = tempfile::tempdir().unwrap();
        let (mut main, edit, offer) = setup(folder.path());
        let path = edit.full();
        let transfer = main.transfer(&path, &offer, Recovery::Discard).unwrap();
        transfer.check().unwrap();
        transfer.discard().unwrap();
        let row = Row {
            chat: "cart".into(),
            folder: edit.root.clone(),
            opened: 12,
            original: Some(8),
            ..Default::default()
        };
        let child = main.separate(&row);
        assert_eq!(
            child.borrow().of(&path),
            Edits::new(Some(folder.path().into()))
                .separate(&row)
                .borrow()
                .of(&path)
        );
        child
            .borrow_mut()
            .put(&path, Some(edit.clone()))
            .unwrap()
            .write();
        assert!(!main.accept(&transfer, &offer));
        assert_eq!(child.borrow().of(&path), Some(&edit));
        assert_eq!(
            Edits::new(Some(folder.path().into()))
                .separate(&row)
                .borrow()
                .of(&path),
            Some(&edit)
        );
    }

    #[test]
    fn reopening_during_removal_defers_only_that_window_until_the_result_is_known() {
        let folder = tempfile::tempdir().unwrap();
        let (mut main, edit, offer) = setup(folder.path());
        let path = edit.full();
        let transfer = main.transfer(&path, &offer, Recovery::Discard).unwrap();
        transfer.check().unwrap();
        let row = Row {
            chat: "cart".into(),
            folder: edit.root.clone(),
            opened: 8,
            ..Default::default()
        };
        let removing = transfer.source.reservation.removed.lock().unwrap();
        let pending = main
            .try_separate(&row)
            .err()
            .expect("wait off the UI thread");
        let other = Row {
            chat: "total".into(),
            ..row.clone()
        };
        assert!(main.try_separate(&other).is_ok());
        drop(removing);
        pending.wait();
        assert_eq!(main.separate(&row).borrow().of(&path), Some(&edit));
        assert!(transfer.discard().is_err());
    }

    #[test]
    fn reopening_after_publish_keeps_the_edit_and_withdraws_only_the_unused_target() {
        let folder = tempfile::tempdir().unwrap();
        let (mut main, edit, offer) = setup(folder.path());
        let path = edit.full();
        let transfer = main.transfer(&path, &offer, Recovery::Restore).unwrap();
        transfer.check().unwrap();
        transfer.publish().unwrap();
        let row = Row {
            chat: "cart".into(),
            folder: edit.root.clone(),
            opened: 8,
            ..Default::default()
        };
        let child = main.separate(&row);
        assert!(!main.accept(&transfer, &offer));
        let later = Edit {
            text: "new words".into(),
            ..edit
        };
        child
            .borrow_mut()
            .put(&path, Some(later.clone()))
            .unwrap()
            .write();
        transfer.finish(false).unwrap();
        assert!(main.of(&path).is_none());
        let mut read = Edits::new(Some(folder.path().into()));
        assert!(read.of(&path).is_none());
        assert_eq!(read.separate(&row).borrow().of(&path), Some(&later));
    }

    #[test]
    fn reopening_a_window_invalidates_an_earlier_discard_before_its_write() {
        let folder = tempfile::tempdir().unwrap();
        let (mut main, edit, offer) = setup(folder.path());
        let path = edit.full();
        let transfer = main.transfer(&path, &offer, Recovery::Discard).unwrap();
        transfer.check().unwrap();
        let row = Row {
            chat: "cart".into(),
            folder: edit.root.clone(),
            opened: 12,
            original: Some(8),
            ..Default::default()
        };
        let child = main.separate(&row);
        assert!(transfer.discard().is_err());
        assert!(!main.accept(&transfer, &offer));
        assert_eq!(child.borrow().of(&path), Some(&edit));
        assert_eq!(
            Edits::new(Some(folder.path().into())).windows[&offer.window]
                .borrow()
                .of(&path),
            Some(&edit)
        );
    }
}
