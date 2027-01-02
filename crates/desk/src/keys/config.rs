//! The imported profile is read-only. Add or remove keys in the same private
//! override file watched by the window, including explicit nulls for defaults.
use super::{MAC, Mapping, Table, herdr, normalized, platform_keys, table};
use serde_json::Value;
use std::fs;
#[cfg(unix)]
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(crate) struct Keyboard {
    pub native: PathBuf,
    pub profile: Option<PathBuf>,
    pub modified: bool,
    pub tabs: Vec<(String, String, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Failure {
    Read,
    Changed,
    Write,
}

#[derive(Clone)]
pub(super) struct Settings {
    before: Option<Vec<u8>>,
    inherited: Mapping,
    own: Mapping,
    pub active: Table,
    modified: bool,
}

pub(super) fn merged(inherited: &Mapping, own: &Mapping) -> Mapping {
    inherited
        .iter()
        .chain(own)
        .filter_map(|(key, action)| Some((normalized(MAC, key)?, action.clone())))
        .collect()
}

fn keys(written: &Mapping, modified: bool) -> Table {
    let mut result = table(MAC, written);
    result.extend(super::message::table(written, modified));
    for (key, action) in written {
        if let Some(id) = action.as_ref().filter(|id| id.starts_with("tab-")) {
            result.entry(id.clone()).or_default().push(key.clone());
        }
    }
    result
}

// Shifted punctuation may arrive as a symbol or a physical key with Shift.
// Keep the two forms together, including when a default is disabled.
fn alternatives(key: &str) -> Vec<&str> {
    match key {
        "cmd-shift-]" | "cmd-}" => vec!["cmd-shift-]", "cmd-}"],
        "cmd-shift-[" | "cmd-{" => vec!["cmd-shift-[", "cmd-{"],
        "cmd-shift-/" | "cmd-?" => vec!["cmd-shift-/", "cmd-?"],
        "ctrl-shift-/" | "ctrl-?" | "ctrl-shift-?" => {
            vec!["ctrl-shift-/", "ctrl-?", "ctrl-shift-?"]
        }
        _ => vec![key],
    }
}

fn bytes(path: &Path) -> Result<Option<Vec<u8>>, Failure> {
    let info = match fs::symlink_metadata(path) {
        Ok(info) => info,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Failure::Read),
    };
    if !info.is_file() {
        return Err(Failure::Read);
    }
    const LIMIT: u64 = 4 * 1024 * 1024;
    let mut data = Vec::new();
    #[cfg(windows)]
    let file = client::private::open_read(path);
    #[cfg(unix)]
    let file = File::open(path);
    file.map_err(|_| Failure::Read)?
        .take(LIMIT + 1)
        .read_to_end(&mut data)
        .map_err(|_| Failure::Read)?;
    if data.len() as u64 > LIMIT {
        return Err(Failure::Read);
    }
    Ok(Some(data))
}

impl Keyboard {
    pub(super) fn load(&self) -> Result<Settings, Failure> {
        let before = bytes(&self.native)?;
        let own = before
            .as_deref()
            .map(serde_json::from_slice::<Mapping>)
            .transpose()
            .map_err(|_| Failure::Read)?
            .unwrap_or_default();
        let inherited = if let Some(file) = &self.profile
            && let Some(data) = bytes(file)?
        {
            let mut profile: Value = serde_json::from_slice(&data).map_err(|_| Failure::Read)?;
            if !profile.is_object() {
                return Err(Failure::Read);
            }
            platform_keys(&mut profile, MAC);
            herdr(&profile)
        } else {
            Mapping::new()
        };
        let active = keys(&merged(&inherited, &own), self.modified);
        Ok(Settings {
            before,
            modified: self.modified,
            own,
            inherited,
            active,
        })
    }
}

impl Settings {
    pub fn assigned(&self, id: &str) -> Vec<&str> {
        let mut list = Vec::new();
        if let Some(keys) = self.active.get(id) {
            for key in keys {
                let aliases = alternatives(key);
                if !list.iter().any(|k| aliases.contains(k)) {
                    list.push(key.as_str())
                }
            }
        }
        list
    }

    pub fn conflict(&self, id: &str, key: &str) -> Option<&str> {
        let keys = alternatives(key);
        self.active.iter().find_map(|(owner, active)| {
            (owner != id && active.iter().any(|k| keys.contains(&k.as_str())))
                .then_some(owner.as_str())
        })
    }

    pub fn assign(&mut self, id: &str, old: Option<&str>, new: Option<&str>) {
        if let Some(old) = old {
            for key in alternatives(old) {
                if self
                    .active
                    .get(id)
                    .is_some_and(|assigned| assigned.iter().any(|k| k == key))
                {
                    self.enter(key, None);
                }
            }
        }
        if let Some(new) = new {
            for key in alternatives(new) {
                self.enter(key, Some(id.to_owned()));
            }
        }
    }

    fn enter(&mut self, key: &str, action: Option<String>) {
        self.own
            .retain(|name, _| normalized(MAC, name).as_deref() != Some(key));
        self.own.insert(key.into(), action);
    }

    /// Keep a shortcut deliberately reassigned to a different command.
    pub fn reset(&mut self, id: &str) {
        let base = keys(&merged(&self.inherited, &Mapping::new()), self.modified);
        self.own.retain(|key, owner| {
            if let Some(owner) = owner {
                return owner != id;
            }
            let Some(normalized) = normalized(MAC, key) else {
                return true;
            };
            !base.get(id).is_some_and(|keys| keys.contains(&normalized))
        });
    }

    pub fn save(self, board: &Keyboard) -> Result<Self, Failure> {
        let path = &board.native;
        if board.profile.as_ref() == Some(path) {
            return Err(Failure::Write);
        }
        let guard = path.with_extension("json.lock");
        #[cfg(unix)]
        let file = {
            match client::create_private(&guard, b"") {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(Failure::Write),
            }
            if !fs::symlink_metadata(&guard).is_ok_and(|m| m.is_file()) {
                return Err(Failure::Write);
            }
            File::open(&guard)
        };
        #[cfg(windows)]
        let file = client::private::open_rw(&guard);
        let lock = file.map_err(|_| Failure::Write)?;
        lock.try_lock().map_err(|_| Failure::Changed)?;
        let result = (|| {
            let now = board.load().map_err(|_| Failure::Changed)?;
            if self.before != now.before || !self.inherited.iter().eq(now.inherited.iter()) {
                return Err(Failure::Changed);
            }
            let mut data = serde_json::to_vec_pretty(&self.own).map_err(|_| Failure::Write)?;
            data.push(b'\n');
            if self.before.is_none() {
                client::create_private(path, &data)
            } else {
                client::replace_private(path, &data)
            }
            .map_err(|_| Failure::Write)?;
            board.load()
        })();
        let _ = lock.unlock();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn files(dir: &Path) -> Keyboard {
        Keyboard {
            native: dir.join("keys.json"),
            profile: Some(dir.join("profile.json")),
            tabs: Vec::new(),
            modified: false,
        }
    }

    #[test]
    fn changing_a_key_preserves_order_disabled_keys_and_the_imported_profile() {
        let home = tempfile::tempdir().unwrap();
        let board = files(home.path());
        let profile = board.profile.as_ref().unwrap();
        let original =
            br#"{"layout:kit":{"f4":"kit.search","f9":"kit.tab-shop"},"global":{"f12":null}}"#;
        client::create_private(profile, original).unwrap();
        client::create_private(&board.native, br#"{"f8":"look","f6":null,"f7":"look"}"#).unwrap();
        let mut settings = board.load().unwrap();
        assert_eq!(settings.assigned("look"), ["f8", "f7"]);
        assert_eq!(settings.conflict("find", "f9"), Some("tab-shop"));
        settings.assign("find", Some("f4"), Some("f9"));
        let mut settings = settings.save(&board).unwrap();
        assert!(settings.assigned("find").contains(&"f9"));
        assert!(!settings.assigned("find").contains(&"f4"));
        assert!(settings.assigned("tab-shop").is_empty());
        assert_eq!(settings.own["f4"], None);
        settings.reset("find");
        let settings = settings.save(&board).unwrap();
        assert!(settings.assigned("find").contains(&"f4"));
        assert_eq!(settings.assigned("tab-shop"), ["f9"]);
        assert_eq!(settings.assigned("look"), ["f8", "f7"]);
        assert_eq!(settings.own["f6"], None);
        assert_eq!(fs::read(profile).unwrap(), original);
    }

    #[test]
    fn editing_one_symbol_also_disables_its_shifted_key_and_reset_keeps_other_assignments() {
        let home = tempfile::tempdir().unwrap();
        let board = files(home.path());
        let mut settings = board.load().unwrap();
        let symbol = if MAC { "cmd-?" } else { "ctrl-?" };
        let shifted = if MAC { "cmd-shift-/" } else { "ctrl-shift-/" };
        assert_eq!(settings.conflict("find", symbol), Some("keys"));
        settings.assign("keys", Some(symbol), None);
        let mut settings = settings.save(&board).unwrap();
        assert_eq!(settings.own[shifted], None);
        assert!(settings.conflict("find", symbol).is_none());
        settings.assign("find", None, Some(shifted));
        let mut settings = settings.save(&board).unwrap();
        settings.reset("keys");
        let settings = settings.save(&board).unwrap();
        assert_eq!(settings.conflict("keys", symbol), Some("find"));
        assert!(settings.assigned("find").contains(&shifted));
    }

    #[test]
    fn a_stale_or_invalid_file_cannot_be_overwritten_even_by_a_second_window() {
        let home = tempfile::tempdir().unwrap();
        let board = files(home.path());
        let mut one = board.load().unwrap();
        let mut two = one.clone();
        one.assign("find", None, Some("f10"));
        two.assign("new", None, Some("f11"));
        let saved = one.save(&board).unwrap();
        assert_eq!(two.save(&board).err(), Some(Failure::Changed));
        assert_eq!(saved.assigned("find")[0], "f10");
        fs::write(&board.native, "{").unwrap();
        assert_eq!(saved.save(&board).err(), Some(Failure::Changed));
        assert_eq!(board.load().err(), Some(Failure::Read));
        assert_eq!(fs::read(&board.native).unwrap(), b"{");
    }
}
