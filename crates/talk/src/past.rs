//! Conversations the agents keep on this computer, whoever began them.

use crate::Time;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Past {
    pub agent: String,
    /// The agent's name of it.
    pub session: String,
    pub folder: String,
    /// The repository the folder belongs to, else the folder itself.
    #[serde(default)]
    pub project: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The start (not last activity) narrows a new Codex terminal to its session.
    #[serde(default)]
    pub created: Time,
    pub updated: Time,
    /// The chat of it here, closed or open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    /// Another program has it open now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<Live>,
}

/// Hints for a local terminal. These never confer a right to drive an agent.
/// The UI sends only possible identifiers, never the command line.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalProbe {
    pub key: String,
    pub agent: String,
    pub folder: String,
    pub pids: Vec<u32>,
    pub ids: Vec<String>,
    /// Agents with positional IDs. For the lookup, the UI and engine from
    /// the same build can compare hashes without forwarding arbitrary words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub positional: Vec<u64>,
    /// Only a new Codex may fall back to place and time.
    pub since: Option<Time>,
}

impl TerminalProbe {
    fn token(word: &str) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        word.hash(&mut h);
        h.finish()
    }

    pub fn consider(&mut self, word: &str) {
        if (8..=160).contains(&word.len()) && self.positional.len() < 40 {
            self.positional.push(Self::token(word));
        }
    }

    pub fn mentions(&self, session: &str) -> bool {
        !self.positional.is_empty() && self.positional.contains(&Self::token(session))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Live {
    /// As that program calls itself: `cli`, `orca`.
    pub app: String,
    pub busy: bool,
}

/// The last part of a path.
pub fn base(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}

/// Words that were typed to find something by.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sought(Vec<String>);

impl Sought {
    pub fn new(typed: &str) -> Self {
        let words = typed.to_lowercase();
        Self(words.split_whitespace().map(str::to_owned).collect())
    }

    /// Every word is somewhere in one of these texts, in any order and case.
    pub fn in_any(&self, texts: &[&str]) -> bool {
        self.0.is_empty() || {
            let text = texts.join("\n").to_lowercase();
            self.0.iter().all(|w| text.contains(w))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_found_in_any_order_and_case() {
        let is = |typed: &str| Sought::new(typed).in_any(&["Login PAGE", base("/w/shop/")]);
        assert_eq!(
            ["page log", "shop login", "", "login blog"].map(is),
            [true, true, true, false]
        );
        assert!(Sought::new("ВХОД").in_any(&["Страница входа"]));
    }
}
