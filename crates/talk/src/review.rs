//! A turn is identified by its capture, including after a rewrite. The window
//! never supplies a repository path, file content, or a revision to write.
use crate::{Changed, Time};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    List,
    Rewind {
        through: crate::kit::Through,
    },
    RewindApply {
        token: String,
        copy: String,
    },
    Files {
        id: String,
    },
    Preview {
        id: String,
        undo: bool,
    },
    /// A one-use confirmation from a preview in this window.
    Apply {
        token: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Report {
    /// Ask an open turn list to refresh after a capture or restore.
    Refresh,
    List(Vec<Turn>),
    Files {
        turn: Turn,
        files: Vec<Changed>,
    },
    Preview {
        turn: Turn,
        undo: bool,
        blocked: Vec<String>,
        token: Option<String>,
    },
    Applied(Turn),
    Rewind {
        before: bool,
        turns: usize,
        files: Vec<Changed>,
        blocked: Vec<String>,
        token: Option<String>,
    },
    Rewound {
        copy: String,
    },
}

/// An incomplete or overlapping capture still belongs to the history. It
/// cannot be used to replace files without knowing both sides of the edit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub id: String,
    pub message: String,
    pub number: u64,
    pub at: Time,
    pub count: usize,
    pub restored: bool,
    pub state: State,
}

impl Turn {
    /// A combined restore is kept separately from the original captures.
    /// Its number is the first affected turn. This is the last, inclusive.
    pub fn rewound_to(&self) -> Option<u64> {
        let (last, _) = self.id.strip_prefix("rewind-")?.split_once('-')?;
        last.parse().ok().filter(|n| *n >= self.number)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Ready,
    Overlap,
    Incomplete,
    /// The disk could have changed on only one side of a restore. Another
    /// preview checks each path against both sides before offering recovery.
    Interrupted,
}

/// A native review has its own turn. Only exact, reversible commands
/// select the provider operation. Edited instructions stay ordinary text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Target {
    UncommittedChanges,
    BaseBranch { branch: String },
    Commit { sha: String },
}

impl Target {
    pub fn command(&self) -> String {
        match self {
            Self::UncommittedChanges => "/review".into(),
            Self::BaseBranch { branch } => format!("/review --base {branch}"),
            Self::Commit { sha } => format!("/review --commit {sha}"),
        }
    }

    pub fn parse(command: &str) -> Option<Self> {
        if command == "/review" {
            return Some(Self::UncommittedChanges);
        }
        if let Some(branch) = command.strip_prefix("/review --base ") {
            let safe = branch.len() <= 512
                && !branch.starts_with('-')
                && !branch.contains("..")
                && branch.split('/').all(|part| {
                    !part.is_empty()
                        && !part.starts_with('.')
                        && !part.ends_with('.')
                        && !part.ends_with(".lock")
                })
                && branch
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/'));
            return safe.then(|| Self::BaseBranch {
                branch: branch.into(),
            });
        }
        let sha = command.strip_prefix("/review --commit ")?;
        (matches!(sha.len(), 40 | 64) && sha.bytes().all(|c| c.is_ascii_hexdigit()))
            .then(|| Self::Commit { sha: sha.into() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_complete_unedited_review_command_names_a_git_target() {
        for target in [
            Target::UncommittedChanges,
            Target::BaseBranch {
                branch: "upstream/сайт-1.2".into(),
            },
            Target::Commit {
                sha: "a1".repeat(20),
            },
            Target::Commit {
                sha: "ab".repeat(32),
            },
        ] {
            assert_eq!(Target::parse(&target.command()), Some(target));
        }
        for text in [
            "/review now",
            "/review --base trunk\nmore",
            "/review --base -q",
            "/review --base head..main",
            "/review --base ref/$HOME",
            "/review --base",
            "/review --base main.lock",
            "/review --commit ab12",
        ] {
            assert!(Target::parse(text).is_none());
        }
    }
}
