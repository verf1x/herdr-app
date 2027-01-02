//! A private app-server for the confirmed account action. Never share the
//! write with a chat, a catalogue, the pool of readers or a protocol log.

use super::*;
use crate::codex_reads::reply_to;
use anyhow::ensure;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::time::Duration;
use talk::ResetState;
use uuid::Uuid;

/// The account id and credit ids are optional. Compare digests locally, never
/// send them to a window or keep the provider's identifiers in the journal.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Balance {
    pub profile: [u8; 32],
    owner: [u8; 32],
    identified: bool,
    credits: BTreeSet<[u8; 32]>,
    count: u32,
    until: Option<talk::Time>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Attempt {
    owner: [u8; 32],
    count: u32,
    key: String,
    // Older servers can omit accountId. Then a shared credit is the
    // only way to identify the account after an interrupted reset.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    credits: BTreeSet<[u8; 32]>,
}

impl Attempt {
    pub(crate) fn matches(&self, balance: &Balance) -> bool {
        self.owner == balance.owner
            && (balance.identified || !self.credits.is_disjoint(&balance.credits))
    }
}

impl Balance {
    pub(super) fn new(result: &Value, profile: [u8; 32], resets: Resets) -> Option<Self> {
        let account = match &result["accountId"] {
            Value::Null => None,
            id => Some(id.as_str().filter(|s| !s.trim().is_empty())?),
        };
        let owner = (profile, Agent::Codex.records(), account);
        let rows = match &result["rateLimitResetCredits"]["credits"] {
            Value::Null => &[][..],
            Value::Array(rows) => &rows[..],
            _ => return None,
        };
        let mut credits = BTreeSet::new();
        for row in rows.iter().filter(|row| row["status"] == "available") {
            if !row["expiresAt"].is_null() {
                expiry(row)?;
            }
            if !row["id"].is_null() {
                let id = row["id"].as_str().filter(|s| !s.trim().is_empty())?;
                credits.insert(Sha256::digest(id.as_bytes()).into());
            }
        }
        Some(Self {
            profile,
            owner: Sha256::digest(serde_json::to_vec(&owner).ok()?).into(),
            identified: account.is_some(),
            credits,
            count: resets.count,
            until: resets.until,
        })
    }

    pub(crate) fn can_confirm(&self) -> bool {
        self.identified || self.count > 0 && !self.credits.is_empty()
    }

    fn active(&self, home: &Home) -> bool {
        programs::saved_profile_key(home, "codex") == Some(self.profile)
            && programs::profile_key("codex") == Some(self.profile)
    }

    pub(crate) fn attempt(&self) -> Attempt {
        Attempt {
            owner: self.owner,
            key: Uuid::new_v4().to_string(),
            count: self.count,
            credits: if self.identified {
                BTreeSet::new()
            } else {
                self.credits.clone()
            },
        }
    }
}

/// One desktop refresh interval at most, and never past a credit or plan
/// window boundary, even if a confirmation stayed open during sleep.
pub(crate) fn current(plan: &Plan) -> bool {
    let at = now();
    plan.error.is_none()
        && at.checked_sub(plan.at).is_some_and(|age| age < 4 * 60_000)
        && plan.resets.is_some_and(|r| r.until.is_none_or(|t| t > at))
        && plan.left().is_some()
        && plan
            .limits
            .iter()
            .filter(|w| w.of_plan())
            .all(|w| w.used >= 0. && w.resets.is_none_or(|t| t > at))
}

fn call(server: &mut Aside, line: &Value) -> Result<Value> {
    server.say(line)?;
    reply_to(line, || server.hear())
}

fn open() -> Result<Aside> {
    let asks = Agent::Codex.asks_limits();
    let home = crate::wsl::agent_home().unwrap_or_default();
    let mut server = Aside::start(asks.program, &home.to_string_lossy())?;
    let hello = call(&mut server, &asks.lines[0])?;
    ensure!(hello.get("error").is_none(), "Codex initialization failed");
    server.say(&asks.lines[1])?;
    Ok(server)
}

fn read(server: &mut Aside, id: u32) -> Result<(Plan, Balance)> {
    let line = json!({"method":"account/rateLimits/read", "id":id, "params":{}});
    let mut reply = call(server, &line)?;
    // A duplicate from an earlier read must not answer a later one.
    reply["id"] = "limits".into();
    let (plan, balance) = codex(&reply, programs::profile_key("codex"))?;
    Ok((plan, balance.ok_or_else(|| anyhow!("no reset summary"))?))
}

fn consume(server: &mut Aside, key: &str) -> ResetState {
    let line = json!({
        "id":"reset", "method":"account/rateLimitResetCredit/consume",
        "params":{"idempotencyKey": key}
    });
    let Ok(reply) = call(server, &line) else {
        return ResetState::Unknown;
    };
    if reply.get("error").is_some() {
        return ResetState::Unknown;
    }
    match reply["result"]["outcome"].as_str() {
        Some("reset") => ResetState::Reset,
        Some("alreadyRedeemed") => ResetState::AlreadyRedeemed,
        Some("nothingToReset") => ResetState::NothingToReset,
        Some("noCredit") => ResetState::NoCredit,
        _ => ResetState::Unknown,
    }
}

fn spent(plan: &Plan) -> f64 {
    plan.limits
        .iter()
        .filter(|w| w.of_plan())
        .map(|w| w.used)
        .sum()
}

// Like herdr-kit src/usage.rs at c8e3ab5e756827ae6fbc82dcdd583a6bdc908a5d
// (MIT, THIRD-PARTY-NOTICES), give the service a moment to publish the
// new numbers. Only reads repeat. A stale count grants no second offer.
fn refresh(
    server: &mut Aside,
    shown: &Balance,
    before: &Plan,
    home: &Home,
    attempt: &Attempt,
    state: ResetState,
) -> Option<(Plan, Balance)> {
    for id in 2..=6 {
        if id > 2 {
            thread::sleep(Duration::from_millis(400));
        }
        let (plan, fresh) = match read(server, id) {
            Ok(read) => read,
            // The server can disappear after a successful charge. Open a
            // fresh one for a single read, never to replay the write.
            Err(_) if state == ResetState::Unknown && shown.active(home) => {
                read(&mut open().ok()?, id).ok()?
            }
            Err(_) => continue,
        };
        if fresh.owner != shown.owner {
            return None;
        }
        let available = plan.resets?.count;
        let current = match state {
            ResetState::Reset => available < attempt.count && spent(&plan) < spent(before),
            ResetState::AlreadyRedeemed => available < attempt.count,
            ResetState::NoCredit => available == 0,
            _ => true,
        };
        if current {
            return Some((plan, fresh));
        }
    }
    None
}

pub(crate) fn redeem(
    mut plans: Vec<(String, Plan)>,
    at: usize,
    shown: Balance,
    home: &Home,
    attempt: &Attempt,
) -> Report {
    let plan = &mut plans[at].1;
    let mut state = ResetState::Changed;
    let mut balance = None;
    if shown.active(home)
        && let Ok(mut server) = open()
        && let Ok((before, check)) = read(&mut server, 1)
    {
        if check == shown && shown.active(home) && before.limits == plan.limits && current(plan) {
            state = consume(&mut server, &attempt.key);
            match refresh(&mut server, &shown, &before, home, attempt, state) {
                Some((after, fresh)) => {
                    *plan = after;
                    balance = Some(fresh);
                }
                _ => plan.error = Some("Limits unavailable".into()),
            }
        } else {
            *plan = before;
            // A retry can discover a different login at this last read.
            balance = Some(check);
        }
    }
    plan.resets.as_mut().expect("offered").state = state;
    Report {
        plans,
        balance,
        outcome: Some(state),
    }
}
