//! What is left of the person's plans, asked of the agents' own programs.

mod redemption;
pub(crate) use redemption::{Attempt, Balance, current, redeem};

use crate::aside::Aside;
use crate::codex_reads::Reads;
use crate::{Home, now, programs};
use agents::Agent;
use anyhow::{Result, anyhow};
use serde_json::Value;
use std::thread;
use talk::{Plan, Resets};

pub(crate) struct Report {
    pub plans: Vec<(String, Plan)>,
    pub balance: Option<Balance>,
    pub outcome: Option<talk::ResetState>,
}

/// Blocks until all of them have answered or failed; they are asked beside each
/// other. `old`: what is known so far. One that is not installed has no plan.
pub fn ask(old: Vec<(String, Plan)>, reads: Reads, home: &Home) -> Report {
    let installed = Agent::PRIMARY
        .into_iter()
        .filter(|a| programs::find(a.id()).is_some());
    let asked: Vec<_> = installed
        .map(|a| {
            let reads = reads.clone();
            let home = home.clone();
            (a, thread::spawn(move || one(a, &reads, &home)))
        })
        .collect();
    let mut balance = None;
    let told = asked.into_iter().map(|(agent, told)| {
        let told = told.join().unwrap_or_else(|_| Err(anyhow!("it failed")));
        let plan = match told {
            Ok((plan, check)) => {
                if agent == Agent::Codex {
                    balance = check;
                }
                plan
            }
            // The old numbers stay, with the reason beside them.
            Err(e) => {
                let old = old.iter().find(|o| o.0 == agent.id());
                Plan {
                    error: Some(format!("{e:#}")),
                    ..old.map(|o| o.1.clone()).unwrap_or_default()
                }
            }
        };
        (agent.id().to_owned(), plan)
    });
    Report {
        plans: told.collect(),
        balance,
        outcome: None,
    }
}

fn one(agent: Agent, reads: &Reads, home: &Home) -> Result<(Plan, Option<Balance>)> {
    let asks = agent.asks_limits();
    if agent == Agent::Codex {
        let profile = programs::profile_key("codex");
        anyhow::ensure!(
            profile.is_some() && programs::saved_profile_key(home, "codex") == profile,
            "Codex profile changed"
        );
        let reply = reads.begin().first(asks)?;
        return codex(&reply, profile);
    }
    let home = crate::wsl::agent_home().unwrap_or_default();
    let mut aside = Aside::start(asks.program, &home.to_string_lossy())?;
    for line in &asks.lines {
        aside.say(line)?;
    }
    loop {
        if let Some(limits) = agent.limits(&aside.hear()?) {
            return Ok((
                Plan {
                    limits: limits.map_err(|e| anyhow!(e))?,
                    at: now(),
                    ..Default::default()
                },
                None,
            ));
        }
    }
}

fn codex(reply: &Value, profile: Option<[u8; 32]>) -> Result<(Plan, Option<Balance>)> {
    let limits = Agent::Codex
        .limits(reply)
        .ok_or_else(|| anyhow!("unexpected limits reply"))?
        .map_err(|e| anyhow!(e))?;
    let result = &reply["result"];
    let mut resets = resets(&result["rateLimitResetCredits"]);
    let check = resets.and_then(|credits| Balance::new(result, profile?, credits));
    if let Some(summary) = &mut resets
        && summary.count > 0
        && !check.as_ref().is_some_and(Balance::can_confirm)
    {
        summary.state = talk::ResetState::Unverified;
    }
    Ok((
        Plan {
            limits,
            at: now(),
            resets,
            error: None,
        },
        check,
    ))
}

// Like herdr-kit src/usage.rs at c8e3ab5e756827ae6fbc82dcdd583a6bdc908a5d
// (MIT, THIRD-PARTY-NOTICES). The provider can omit or cap the list.
fn resets(summary: &Value) -> Option<Resets> {
    let count = u32::try_from(summary["availableCount"].as_u64()?).ok()?;
    let until = summary["credits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["status"] == "available")
        .filter_map(expiry)
        .min();
    Some(Resets {
        count,
        until,
        ..Default::default()
    })
}

fn expiry(row: &Value) -> Option<talk::Time> {
    let at = jiff::Timestamp::from_second(row["expiresAt"].as_i64()?).ok()?;
    u64::try_from(at.as_millisecond()).ok()
}
