//! Local launch settings. Neither project files, imported preferences nor
//! requests from other clients may supply an executable or its arguments.
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 64 * 1024;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub command: String,
    /// Literal prefix arguments, never shell input.
    pub arguments: Vec<String>,
    /// (child variable, inherited variable). Never their values.
    pub variables: Vec<(String, String)>,
    pub models: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Issue {
    File,
    Changed,
    Command,
    Arguments,
    Variables,
    Models,
}

fn path(home: &Path, agent: &str) -> Result<PathBuf, Issue> {
    if agent.is_empty()
        || agent.len() > 64
        || !agent
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return Err(Issue::File);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(home).map_err(|_| Issue::File)?;
        if !meta.is_dir() || meta.uid() != unsafe { libc::getuid() } || meta.mode() & 0o077 != 0 {
            return Err(Issue::File);
        }
    }
    #[cfg(windows)]
    crate::private::verify_directory(home).map_err(|_| Issue::File)?;
    Ok(home.join(format!("agent-{agent}.json")))
}

#[cfg(unix)]
fn open(path: &Path, lock: bool) -> io::Result<File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = File::options()
        .read(true)
        .write(lock)
        .create(lock)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != unsafe { libc::getuid() }
        || meta.mode() & 0o077 != 0
        || meta.nlink() != 1
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

#[cfg(windows)]
fn open(path: &Path, lock: bool) -> io::Result<File> {
    if lock {
        crate::private::open_rw(path)
    } else {
        crate::private::open_read(path)
    }
}

/// Keep execution controls and session identity under the adapter's control.
fn variable(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.as_bytes()[0].is_ascii_digit()
        && name
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
        && !matches!(
            name,
            "HOME"
                | "PATH"
                | "SHELL"
                | "TERM"
                | "PWD"
                | "USERPROFILE"
                | "BASH_ENV"
                | "ENV"
                | "IFS"
                | "BROWSER"
                | "WSLENV"
                | "COMSPEC"
                | "SYSTEMROOT"
                | "PATHEXT"
                | "NODE_OPTIONS"
                | "NODE_PATH"
                | "PYTHONPATH"
                | "PYTHONHOME"
                | "RUBYOPT"
                | "PERL5OPT"
                | "CODEX_HOME"
                | "CODEX_THREAD_ID"
                | "CLAUDE_CONFIG_DIR"
                | "CLAUDECODE"
                | "CLAUDE_PID"
                | "CLAUDE_EFFORT"
                | "CLAUDE_AGENT_SDK_VERSION"
                | "STAND_IN_HOME"
                | "OPENCODE_PERMISSION"
                | "OPENCODE_CONFIG_CONTENT"
                | "KILO_PERMISSION"
        )
        && ![
            "HERDR_",
            "HC_",
            "DYLD_",
            "LD_",
            "WSL_",
            "ORCA_",
            "CLAUDE_CODE_",
            "XDG_",
            "GIT_",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

impl Profile {
    pub fn from_fields(
        command: &str,
        arguments: &str,
        variables: &str,
        models: &str,
    ) -> Result<Self, Issue> {
        let mut pairs = Vec::new();
        for line in variables.lines().filter(|s| !s.trim().is_empty()) {
            let mut fields = line.split_whitespace();
            let target = fields.next().ok_or(Issue::Variables)?;
            let source = fields.next().unwrap_or(target);
            if fields.next().is_some() {
                return Err(Issue::Variables);
            }
            pairs.push((target.to_owned(), source.to_owned()));
        }
        let profile = Self {
            command: command.trim().to_owned(),
            arguments: arguments
                .lines()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            variables: pairs,
            models: models
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        };
        profile.check()?;
        Ok(profile)
    }

    fn check(&self) -> Result<(), Issue> {
        let command = self.command.as_str();
        let absolute = if crate::wsl::current().is_some() {
            command.starts_with('/') && !command.starts_with("//")
        } else {
            Path::new(command).is_absolute()
        };
        if !command.is_empty()
            && (!absolute
                || command.len() > 4096
                || command.contains(char::is_control)
                || command.split(['/', '\\']).any(|s| s == ".."))
        {
            return Err(Issue::Command);
        }
        if self.arguments.len() > 64
            || self
                .arguments
                .iter()
                .any(|s| s.is_empty() || s.len() > 4096 || s.contains(['\r', '\n', '\0']))
        {
            return Err(Issue::Arguments);
        }
        let mut seen = std::collections::BTreeSet::new();
        if self.variables.len() > 32
            || self.variables.iter().any(|(target, source)| {
                !variable(target) || !variable(source) || !seen.insert(target)
            })
        {
            return Err(Issue::Variables);
        }
        seen.clear();
        if self.models.len() > 64
            || self.models.iter().any(|id| {
                id.is_empty()
                    || id.len() > 200
                    || id.starts_with('-')
                    || id.contains(char::is_whitespace)
                    || id.contains(char::is_control)
                    || !seen.insert(id)
            })
        {
            return Err(Issue::Models);
        }
        Ok(())
    }

    pub fn load(home: &Path, agent: &str) -> Result<Self, Issue> {
        let file = match open(&path(home, agent)?, false) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(_) => return Err(Issue::File),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Issue::File)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Issue::File);
        }
        let profile: Self = serde_json::from_slice(&bytes).map_err(|_| Issue::File)?;
        profile.check()?;
        Ok(profile)
    }

    /// Reject a stale editor. The lock is independent of the engine's lock.
    pub fn save(&self, home: &Path, agent: &str, before: &Self) -> Result<(), Issue> {
        self.check()?;
        let path = path(home, agent)?;
        let bytes = serde_json::to_vec(self).map_err(|_| Issue::File)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Issue::File);
        }
        let lock = open(&home.join("agent-settings.lock"), true).map_err(|_| Issue::File)?;
        let _writer = crate::home::Writer::take(lock).map_err(|_| Issue::Changed)?;
        if Self::load(home, agent)? != *before {
            return Err(Issue::Changed);
        }
        crate::replace_private(&path, &bytes).map_err(|_| Issue::File)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_local_private_profile_supplies_literal_arguments_and_variable_names() {
        let root = tempfile::tempdir().unwrap();
        let state = crate::Home::at(root.path().join("state")).unwrap();
        let home = state.path();
        let command = home.join("shop tools").join("editor");
        let blank = Profile::load(home, "claude").unwrap();
        let profile = Profile::from_fields(
            command.to_str().unwrap(),
            "--config\nsite folder\n$HOME && echo *",
            "EDITOR_TOKEN SHOP_TOKEN\nLANG",
            "shop/review\nsite:small",
        )
        .unwrap();
        profile.save(home, "claude", &blank).unwrap();
        let read = Profile::load(home, "claude").unwrap();
        assert_eq!(
            read.arguments,
            ["--config", "site folder", "$HOME && echo *"]
        );
        assert_eq!(
            read.variables[0],
            ("EDITOR_TOKEN".into(), "SHOP_TOKEN".into())
        );
        assert_eq!(read.variables[1], ("LANG".into(), "LANG".into()));
        assert_eq!(read.models, ["shop/review", "site:small"]);
        assert!(Profile::load(home, "codex").unwrap() == blank);
        assert_eq!(blank.save(home, "claude", &blank), Err(Issue::Changed));
        blank.save(home, "claude", &read).unwrap();
        assert!(Profile::load(home, "claude").unwrap() == blank);
        assert!(Profile::load(home, "../shop").is_err());
    }

    #[test]
    fn invalid_arguments_control_variables_and_duplicate_model_names_are_rejected() {
        assert!(matches!(
            Profile::from_fields("./shop", "", "", ""),
            Err(Issue::Command)
        ));
        assert!(matches!(
            Profile::from_fields("", "bad\0flag", "", ""),
            Err(Issue::Arguments)
        ));
        for source in [
            "TOKEN=literal",
            "TOKEN secret-value",
            "BAD NAME EXTRA",
            "WSLENV",
            "PATH OTHER",
            "TOKEN HERDR_NATIVE_CHAT",
            "USER LANGUAGE\nUSER LANG",
            "LD_PRELOAD",
            "1INVALID",
        ] {
            assert!(matches!(
                Profile::from_fields("", "", source, ""),
                Err(Issue::Variables)
            ));
        }
        for names in ["shop\nshop", "--option", "two words"] {
            assert!(matches!(
                Profile::from_fields("", "", "", names),
                Err(Issue::Models)
            ));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_profile_or_home_link_cannot_select_an_executable() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir().unwrap();
        let state = crate::Home::at(root.path().join("state")).unwrap();
        let home = state.path();
        let file = home.join("agent-codex.json");
        let other = root.path().join("other");
        crate::create_private(&other, b"{}").unwrap();
        symlink(&other, &file).unwrap();
        let blank = Profile::default();
        assert!(Profile::load(home, "codex").is_err());
        assert_eq!(blank.save(home, "codex", &blank), Err(Issue::File));
        std::fs::remove_file(&file).unwrap();
        std::fs::hard_link(&other, &file).unwrap();
        assert!(Profile::load(home, "codex").is_err());
        std::fs::remove_file(&file).unwrap();
        crate::create_private(&file, b"{}").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Profile::load(home, "codex").is_err());
        symlink(home, root.path().join("indirect")).unwrap();
        assert!(Profile::load(&root.path().join("indirect"), "claude").is_err());
        assert_eq!(std::fs::read(other).unwrap(), b"{}");
    }
}
