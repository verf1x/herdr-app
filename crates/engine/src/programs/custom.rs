//! Each engine process serves exactly one Home. A snapshot belongs to a
//! launch, so changing a profile cannot modify a process that is already up.
use agents::Agent;
use client::{
    Home,
    agent_profile::{Issue, Profile},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{LazyLock, RwLock};

type Profiles = BTreeMap<&'static str, Result<Profile, Issue>>;
static ACTIVE: LazyLock<RwLock<Profiles>> = LazyLock::new(RwLock::default);

/// Called on startup and on the same explicit refresh used after installation.
pub(crate) fn reload(home: &Home) -> BTreeSet<&'static str> {
    let mut next = BTreeMap::new();
    for agent in Agent::ALL {
        let profile = Profile::load(home.path(), agent.id());
        if !profile.as_ref().is_ok_and(|p| p == &Profile::default()) {
            next.insert(agent.id(), profile);
        }
    }
    let mut active = ACTIVE.write().expect("profile lock");
    let changed = Agent::ALL
        .into_iter()
        .map(Agent::id)
        .filter(|id| active.get(id) != next.get(id))
        .collect();
    *active = next;
    changed
}

/// Only the digest of the local profile can accompany a draft or a reset.
/// The profile has environment variable names, never their values.
fn digest(profile: &Profile) -> Option<[u8; 32]> {
    use sha2::{Digest, Sha256};
    if profile == &Profile::default() {
        return Some([0; 32]);
    }
    Some(Sha256::digest(serde_json::to_vec(profile).ok()?).into())
}

pub(crate) fn profile_key(id: &str) -> Option<[u8; 32]> {
    let profiles = ACTIVE.read().ok()?;
    match profiles.get(id) {
        None => Some([0; 32]),
        Some(Ok(profile)) => digest(profile),
        Some(Err(_)) => None,
    }
}

/// Saving in the window and asking the engine to reload are separate steps.
pub(crate) fn saved_profile_key(home: &Home, id: &str) -> Option<[u8; 32]> {
    digest(&Profile::load(home.path(), id).ok()?)
}

/// Prefix arguments are literal. Variable values are never part of a spec.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Executable {
    pub agent: String,
    pub path: String,
    pub prefix: Vec<String>,
    pub variables: Vec<(String, String)>,
}

pub(crate) fn executable(name: &str) -> Option<Executable> {
    let id = agents::ACP
        .iter()
        .find(|row| row.bin == name)
        .map_or(name, |row| row.id);
    let custom = ACTIVE
        .read()
        .expect("profile lock")
        .get(id)
        .cloned()
        .transpose()
        .ok()?
        .unwrap_or_default();
    let path = if custom.command.is_empty() {
        super::installed(name)?.to_str()?.to_owned()
    } else {
        let path = Path::new(&custom.command);
        if std::env::var_os("STAND_IN_HOME").is_some() {
            let home = std::env::home_dir()?.canonicalize().ok()?;
            if !path.canonicalize().ok()?.starts_with(home) {
                return None;
            }
        }
        if client::wsl::current().is_none() {
            #[cfg(unix)]
            if !super::runs(path) {
                return None;
            }
            #[cfg(windows)]
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                || !path.is_file()
            {
                return None;
            }
        }
        custom.command
    };
    Some(Executable {
        agent: id.to_owned(),
        path,
        prefix: custom.arguments,
        variables: custom.variables,
    })
}

/// Keep capabilities from live discovery for models that are already known.
pub(crate) fn models(agent: Agent, known: &[talk::Model]) -> Vec<talk::Model> {
    let mut models = known.to_vec();
    let active = ACTIVE.read().expect("profile lock");
    if let Some(Ok(profile)) = active.get(agent.id()) {
        for id in &profile.models {
            if !models.iter().any(|m| m.id == *id) {
                models.push(talk::Model {
                    id: id.clone(),
                    name: id.clone(),
                    ..Default::default()
                });
            }
        }
    }
    models
}
