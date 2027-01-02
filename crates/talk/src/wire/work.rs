//! Local desktop controls. Only the settings persist across engine runs.
use crate::{Body, Item, Problem, Time, Why};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkSettings {
    pub keep_awake: bool,
    /// Warn when a single command run by an agent uses at least this much RSS.
    pub guard_mib: Option<u32>,
    /// None preserves ordinary, unlimited operation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_limit: Option<TurnLimit>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnLimit {
    Auto,
    /// Zero holds new turns. Existing work can still finish or be stopped.
    Fixed(u16),
}

impl TurnLimit {
    pub fn capacity(self, processors: u16) -> u16 {
        match self {
            Self::Auto => processors.max(1),
            Self::Fixed(n) => n,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnUsage {
    pub limit: u16,
    pub active: usize,
    pub waiting: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LargeCommand {
    pub chat: String,
    /// A one-use confirmation for this process. No PID or arguments on the wire.
    pub token: String,
    pub name: String,
    pub mib: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    pub settings: WorkSettings,
    #[serde(default)]
    pub processors: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turns: Option<TurnUsage>,
    pub can_keep_awake: bool,
    pub can_guard: bool,
    pub awake: bool,
    pub awake_failed: bool,
    pub warning: Option<LargeCommand>,
    /// One explicitly selected turn per chat, until the engine restarts.
    pub resumes: BTreeMap<String, Time>,
}

/// Only a reset supplied by the agent, never a guess based on a plan or prose.
pub fn limit_until(item: &Item) -> Option<Time> {
    match &item.body {
        Body::Error(Problem {
            why: Why::Limit { until },
            ..
        }) => *until,
        _ => None,
    }
}
