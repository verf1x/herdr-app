//! The dialects of coding agents. A [`Bridge`] is the only one that knows how
//! its agent speaks; the rest of the app knows [`talk::Event`]s.
//!
//! A bridge changes only by the lines that went between the app and the agent,
//! in their order: [`Bridge::heard`] and [`Bridge::wrote`]. What to write is
//! not a reaction to an event but a comparison: [`Bridge::next`] looks at what
//! the person wants and at what the agent was told already. So a bridge that
//! is given all lines of a turn again, after a crash of the engine, stands
//! where the first one stood and goes on from there. Nothing is lost and
//! nothing is written twice.

mod acp;
mod archive;
mod attach;
pub use acp::{Adapter, ROWS as ACP, Row as AcpRow, Transcript as AcpTranscript, older, past_page};
#[cfg(test)]
mod chat;
mod claude;
mod codex;
mod past;
mod plan;
mod record;
mod servers;
pub use servers::{MAX_SERVERS, Servers};

// The engine process has one machine. When it supervises Linux agents
// from Windows their records live in that distribution's home directory.
static LINUX_HOME: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

pub fn use_linux_home(home: std::path::PathBuf) -> bool {
    home.is_absolute() && LINUX_HOME.set(home).is_ok()
}

pub use archive::Archive;
pub use attach::LOST;
pub use claude::{Card, Claude};
pub use codex::{Codex, child_in as codex_child_in};
pub use past::{Opened, Reads};
pub use plan::{Asks, Spent};
pub use record::record_line;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use talk::{Answer, Event, Message, Task, Time};
pub use talk::{Can, Command, Model, Offers, Settings};

/// Only protocol setup is timed here. A running turn may legitimately take hours.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Setup {
    Greeting,
    Session,
    /// The agent has not acknowledged the start of a turn yet.
    Receipt,
}

pub trait Bridge: Send {
    fn pending_setup(&self) -> Option<Setup> {
        None
    }

    /// The original has continued while its copy is opening.
    fn source_advanced(&mut self, _turn: &str) {}

    /// Installed chat guides. Helpers, history readers and CLI sessions do not use them.
    fn guides(&mut self, _root: &str, _previous: Option<&str>) {}

    /// A line the agent printed.
    fn heard(&mut self, line: &Value, settings: &Settings, at: Time, out: &mut Heard);

    /// The engine may vouch for a relative edit target in the current folder.
    fn heard_in(
        &mut self,
        line: &Value,
        settings: &Settings,
        at: Time,
        out: &mut Heard,
        _safe: &dyn Fn(&std::path::Path) -> bool,
    ) {
        self.heard(line, settings, at, out)
    }

    /// A line that was written to the agent.
    fn wrote(&mut self, line: &Value, at: Time, out: &mut Heard);

    /// The lines to write now. Asked again only after [`Bridge::wrote`] was
    /// told of all of them.
    fn next(&self, want: &Want) -> Vec<Value>;

    /// Only a live provider with a native goal API can take an explicit
    /// request. An information-only event does not grant this ability.
    fn goal_controls(&self, _session: &str, _settings: &Settings) -> Option<talk::goal::Controls> {
        None
    }
    fn starts_goal(&self) -> bool {
        false
    }
    fn goal_request(&self, _action: &talk::goal::Action) -> Option<Value> {
        None
    }

    /// The agent can't take the new settings on the way: its program has to be
    /// started again with them.
    fn stuck(&self) -> bool;
    fn needs_restart(&self, _settings: &Settings) -> bool {
        false
    }

    /// Last requests for a process that owns this conversation. The host
    /// releases the process even if it never acknowledges them.
    fn leave(&self) -> Vec<Value> {
        vec![]
    }

    /// Only a notification the bridge can safely repeat for the active turn.
    fn repeat_cancel(&self) -> Option<Value> {
        None
    }

    /// Only the additional message has a deadline. The main prompt does not.
    fn receipt_due(&self) -> Option<Time> {
        None
    }
    /// Optional RPCs can expire without holding up a change of agent.
    fn reply_by(&self) -> Option<Time> {
        self.receipt_due()
    }
    fn expire_replies(&mut self, _at: Time, _out: &mut Heard) {}

    fn can(&self) -> Can;

    /// It has told all that it offers.
    fn has_offered(&self) -> bool;

    /// The state, for [`Bridge::heard`] to go on after a restart of the engine.
    fn save(&self) -> Value;
}

/// Late duplicates can be delivered as fresh lines after the host
/// reconnects. Keep only a small bounded history of protocol ids.
#[derive(Debug, Default, Serialize, Deserialize)]
struct RecentEnds(std::collections::VecDeque<String>);

impl RecentEnds {
    fn named(&self) -> bool {
        !self.0.is_empty()
    }

    fn fresh(&self, id: &str) -> bool {
        !id.is_empty() && id.len() <= 256 && !self.0.iter().any(|old| old == id)
    }

    fn keep(&mut self, id: &str) {
        if self.0.len() >= 32 {
            self.0.pop_front();
        }
        self.0.push_back(id.into());
    }
}

/// What came out of a line.
#[derive(Debug, Default)]
pub struct Heard {
    /// A fresh session replaced an unavailable one. Seed its first prompt
    /// with the journaled conversation, even after an engine restart.
    pub retell: bool,
    /// A named, successful response belonging to this turn. A legacy
    /// status or a truncated answer cannot authorize a different chat.
    pub confirmed_end: bool,
    /// The ACP session received the private guide index along with a real message.
    pub briefed: Option<String>,
    /// Provider changes during a live turn. Ignore replayed session settings.
    pub access: Option<talk::Access>,
    pub model: Option<String>,
    pub events: Vec<Event>,
    /// What the agent offers, when it told so.
    pub offers: Option<Offers>,
    /// Already reported by a running agent. Never persisted with its settings.
    pub servers: Option<Servers>,
}

impl Heard {
    fn tell(&mut self, event: Event) {
        self.events.push(event);
    }
}

/// All that the person and the engine want of an agent at a moment.
#[derive(Debug, Default)]
pub struct Want<'a> {
    pub settings: Settings,
    /// The message to give now, see [`talk::Talk::due`].
    pub message: Option<&'a Message>,
    /// It goes into a turn that goes on.
    pub mid: bool,
    /// What was said before with another agent: goes in front of the message.
    pub before: Option<&'a str>,
    /// The pictures of the message, read from the disk.
    pub pictures: Vec<Picture>,
    pub answers: &'a [(String, Answer)],
    pub stop: bool,
    /// Jobs to stop, by their ids.
    pub stop_jobs: &'a [String],
    /// Only what it offers is asked for: no conversation is begun.
    pub offers_only: bool,
    /// Prepare a process for an unsent draft without creating a remote session.
    pub draft: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub media: String,
    /// In base64.
    pub data: String,
}

/// An agent this app knows how to speak with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
    Acp(Adapter),
}

impl Agent {
    pub const PRIMARY: [Agent; 2] = [Agent::Claude, Agent::Codex];
    pub const ALL: [Agent; acp::ALL.len()] = acp::ALL;
    pub fn acp(self) -> Option<&'static AcpRow> {
        match self {
            Agent::Acp(id) => Some(id.profile()),
            _ => None,
        }
    }

    /// Its name for the journal and between processes.
    pub fn id(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::Acp(id) => id.profile().id,
        }
    }

    pub fn find(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    /// Its name for the person.
    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Code",
            Agent::Codex => "Codex",
            Agent::Acp(id) => id.profile().name,
        }
    }

    /// The program that goes on with a conversation, and the bridge to it.
    pub fn begin(
        self,
        begin: &Begin,
        settings: &Settings,
        folder: &str,
        tasks: Vec<Task>,
    ) -> (Program, Box<dyn Bridge>) {
        match self {
            Agent::Claude => (
                Claude::program(begin, settings),
                Box::new(Claude::new(begin, settings, tasks)),
            ),
            Agent::Acp(id) => acp::Acp::begin(id, begin, settings, folder),
            Agent::Codex => (Codex::program(), Box::new(Codex::new(begin, folder))),
        }
    }

    /// Pictures go to it inside of a message, not by their paths.
    pub fn takes_pictures(self) -> bool {
        self != Agent::Codex
    }

    /// What the person chose in its own settings, as far as they can be read.
    pub fn usual(self) -> Settings {
        match self {
            Agent::Claude => claude::usual(),
            Agent::Codex => codex::usual(),
            Agent::Acp(id) => Settings {
                access: id
                    .profile()
                    .allowed()
                    .first()
                    .copied()
                    .filter(|_| id.profile().modes.iter().all(|w| w.env.is_some())),
                ..Default::default()
            },
        }
    }

    /// The title the agent gave a conversation and only wrote down. One that
    /// tells it does so with [`Event::Title`].
    pub fn title(self, session: &str) -> Option<String> {
        match self {
            Agent::Claude => claude::title(session),
            Agent::Codex | Agent::Acp(_) => None,
        }
    }

    /// The bridge as [`Bridge::save`] left it.
    pub fn load(self, state: Value) -> serde_json::Result<Box<dyn Bridge>> {
        Ok(match self {
            Agent::Claude => Box::new(Claude::load(state)?),
            Agent::Codex => Box::new(Codex::load(state)?),
            Agent::Acp(_) => Box::new(serde_json::from_value::<acp::Acp>(state)?),
        })
    }
}

/// A program to start.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Program {
    pub name: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Which conversation of the agent a program goes on with. One where nothing
/// was said yet is begun anew: agents write a conversation down with its first
/// message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Begin {
    /// With this name, where the agent lets us choose.
    New(String),
    /// `at`: the conversation is cut there. For Claude Code it is the last
    /// record that stays, for Codex the first turn that goes.
    Resume { session: String, at: Option<String> },
    /// A copy of another one, under a new name.
    Copy {
        from: String,
        session: String,
        at: Option<String>,
    },
}

/// The tooltip needs the provider's message, never its whole error object.
fn retry_detail(message: &str) -> Option<String> {
    let words = message.trim();
    (!words.is_empty()).then(|| words.chars().take(600).collect())
}

/// A text field of a message, empty when it is not there.
fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn list(v: &Value) -> impl DoubleEndedIterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

fn strings(v: &Value) -> Vec<String> {
    list(v)
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

#[test]
fn the_catalogue_and_the_restored_bridge_agree_on_every_capability() {
    for agent in Agent::ALL {
        let (_, bridge) = agent.begin(
            &Begin::New("shop".into()),
            &Settings::default(),
            "/shop",
            vec![],
        );
        let restored = agent.load(bridge.save()).unwrap();
        let primary = Agent::PRIMARY.contains(&agent);
        let expected = Can {
            steer: primary,
            pictures: true,
            stop_job: primary,
            go_back: true,
            compact: agent.acp().is_none_or(|a| !a.compact.is_empty()),
            hear_why: agent == Agent::Claude,
            speed_costs: agent == Agent::Claude,
            reset_speed: agent == Agent::Codex,
            plan_reset: talk::PlanReset::builtin(agent.id()),
            compact_instructions: agent == Agent::Claude,
            review: agent == Agent::Codex,
            titles: agent == Agent::Codex,
            mark: if agent == Agent::Codex { '$' } else { '/' },
        };
        assert_eq!(bridge.can(), expected, "{}", agent.id());
        assert_eq!(restored.can(), expected, "{}", agent.id());

        let mut old = serde_json::to_value(expected).unwrap();
        for field in [
            "reset_speed",
            "plan_reset",
            "compact_instructions",
            "review",
            "titles",
        ] {
            old.as_object_mut().unwrap().remove(field);
        }
        let old: Can = serde_json::from_value(old).unwrap();
        assert_eq!(
            old,
            Can {
                reset_speed: false,
                plan_reset: None,
                compact_instructions: false,
                review: false,
                titles: false,
                ..expected
            }
        );
    }
}
