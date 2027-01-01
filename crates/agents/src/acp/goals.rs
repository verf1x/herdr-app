//! ACP itself does not define a goal. Only recognize an extension for
//! the dialect that emitted it, and never turn a notification into a command.
use super::*;
use talk::goal::{Goal, Status};

pub(super) fn report(agent: Adapter, update: &Value) -> Option<Event> {
    let (value, grok) = match (agent, text(update, "sessionUpdate")) {
        (Adapter::Opencode, "session_info_update") => {
            let value = update["_meta"].get("opencode/goal")?;
            if value.is_null() {
                return Some(Event::Goal(None));
            }
            (value, false)
        }
        (Adapter::Grok, "goal_updated") => (update, true),
        _ => return None,
    };
    let id = value[if grok { "goal_id" } else { "id" }].as_str()?;
    let objective = value["objective"].as_str()?.trim();
    if id.trim().is_empty() || !talk::goal::valid(objective) {
        return None;
    }
    let status = match (grok, value["status"].as_str()?) {
        (_, "active") => Status::Active,
        (_, "complete") => Status::Complete,
        (false, "paused")
        | (
            true,
            "user_paused" | "back_off_paused" | "no_progress_paused" | "infra_paused"
            | "doom_loop_paused",
        ) => Status::Paused,
        (true, "blocked") => Status::Blocked,
        (true, "budget_limited") => Status::BudgetLimited,
        _ => return None,
    };
    let number = |key: &str| {
        if !grok || value[key].is_null() {
            Some(None)
        } else {
            value[key].as_u64().map(Some)
        }
    };
    Some(Event::Goal(Some(Box::new(Goal {
        objective: objective.into(),
        status,
        tokens: number("tokens_used")?,
        budget: number("token_budget")?,
        seconds: number("elapsed_ms")?.map(|ms| ms / 1_000),
        created: None,
        updated: None,
    }))))
}
