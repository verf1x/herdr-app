//! What an agent can do and what the person chose of it.

use crate::Access;
use serde::{Deserialize, Serialize};

/// How an agent should work in a chat. None: as the person set it up everywhere.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub speed: Option<String>,
    pub access: Option<Access>,
    /// What `access: None` means for this agent.
    pub usual: Option<Access>,
}

impl Settings {
    /// The access that is in force.
    pub fn allows(&self) -> Access {
        self.access.or(self.usual).unwrap_or(Access::Ask)
    }
}

/// What an agent is able to do. The window asks for these, never for its name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Can {
    /// Take a message into a turn that goes on.
    pub steer: bool,
    pub pictures: bool,
    /// Stop one job and work on.
    pub stop_job: bool,
    /// Go back to a message, and copy a conversation up to one.
    pub go_back: bool,
    pub compact: bool,
    /// Hear words with a refusal. One that can't gets them as a message.
    pub hear_why: bool,
    /// A faster answer is paid for apart from the plan.
    pub speed_costs: bool,
    /// The standard speed is distinct from the profile's default.
    #[serde(default)]
    pub reset_speed: bool,
    /// What an explicit click on the plan can do. Older catalogues offer neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_reset: Option<PlanReset>,
    /// Compaction accepts extra instructions along with the command.
    #[serde(default)]
    pub compact_instructions: bool,
    /// A native review command can be prepared for this conversation.
    #[serde(default)]
    pub review: bool,
    /// This catalogue supplies models to the engine's isolated title helper.
    #[serde(default)]
    pub titles: bool,
    /// What begins the name of a command in a message.
    pub mark: char,
}

/// No URL or command comes from the catalogue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanReset {
    OpenUsage,
    Confirm,
}

impl PlanReset {
    pub fn builtin(agent: &str) -> Option<Self> {
        match agent {
            "claude" => Some(Self::OpenUsage),
            "codex" => Some(Self::Confirm),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Offers {
    /// ACP reports effort choices for just this model.
    #[serde(default)]
    pub current: Option<String>,
    /// Values before the first configuration change.
    #[serde(default)]
    pub initial: Option<Settings>,
    pub models: Vec<Model>,
    /// None while a separate catalogue is pending. An explicit empty list
    /// removes old folder commands and must not fall back to global ones.
    #[serde(default)]
    pub commands: Option<Vec<Command>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub about: String,
    pub efforts: Vec<String>,
    /// Id and name of the speeds beside the usual one.
    pub speeds: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Command {
    pub name: String,
    pub about: String,
    /// The agent reads it only at the very beginning of a message.
    pub first: bool,
}
