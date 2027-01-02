//! The server owns a thread goal and any turns that it starts. Never
//! synthesize a user message or change the thread's approval policy here.
use super::*;
use talk::goal::{Access as Support, Action, Controls, Goal, Status as State};

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Goals {
    support: Support,
    /// The provider can start a turn immediately on activation. It would
    /// use its current settings, including the last approved sandbox.
    last: Option<Map<String, Value>>,
    /// A snapshot can arrive while a get is outstanding. Do not overwrite
    /// the provider's more recent notification with the old reply.
    notified: bool,
}

impl Goals {
    pub(super) fn turn(&mut self, params: &Value) {
        self.last = Some(
            CHOICES
                .iter()
                .filter_map(|(name, _)| Some((name.to_string(), params.get(*name)?.clone())))
                .collect(),
        );
    }

    pub(super) fn refused_turn(&mut self) {
        self.last = None;
    }

    pub(super) fn timed_out(&mut self, out: &mut Heard) {
        if !self.notified {
            self.support = Support::TimedOut;
        }
        out.tell(Event::GoalControls);
    }
}

impl Codex {
    pub(super) fn controls(&self, session: &str, settings: &Settings) -> Option<Controls> {
        if self.stage != Stage::Open
            || self.thread.as_deref() != Some(session)
            || session.is_empty()
        {
            return None;
        }
        let pending = self.is_waiting(|c| matches!(c, Call::Goal { .. }));
        let can_start = !self.starting
            && !self.stopping
            && !self.held
            && !self.failed
            && self.turn.is_none()
            && self.asks.is_empty()
            && !self.is_waiting(|c| matches!(c, Call::Turn(_) | Call::Compact(_) | Call::Steer(_)))
            && self
                .goals
                .last
                .as_ref()
                .is_some_and(|last| last == &self.chosen(settings));
        Some(Controls {
            access: if pending {
                Support::Pending
            } else {
                self.goals.support
            },
            can_start,
        })
    }

    pub(super) fn goal_line(&self, action: &Action) -> Option<Value> {
        let thread = self.thread.as_deref()?;
        if self.stage != Stage::Open || self.is_waiting(|c| matches!(c, Call::Goal { .. })) {
            return None;
        }
        let mut params = json!({"threadId":thread});
        if action != &Action::Read {
            if self.goals.support != Support::Ready {
                return None;
            }
            params["origin"] = "user".into();
        }
        let method = match action {
            Action::Read => "thread/goal/get",
            Action::Clear => "thread/goal/clear",
            Action::Set { objective, budget } => {
                params["objective"] = objective.trim().into();
                params["status"] = "active".into();
                if let Some(tokens) = budget {
                    params["tokenBudget"] = (*tokens).into();
                }
                "thread/goal/set"
            }
            Action::Resume | Action::Pause => {
                params["status"] = if action == &Action::Resume {
                    "active"
                } else {
                    "paused"
                }
                .into();
                "thread/goal/set"
            }
        };
        Some(json!({"id":self.calls.checked_add(1)?, "method":method, "params":params}))
    }

    pub(super) fn asked_goal(&mut self, method: &str, params: &Value, out: &mut Heard) -> Call {
        self.goals.notified = false;
        out.tell(Event::GoalControls);
        Call::Goal {
            clear: method == "thread/goal/clear",
            starts: params["status"] == "active",
        }
    }

    pub(super) fn goal_result(&mut self, line: &Value, clear: bool, out: &mut Heard) {
        out.tell(Event::GoalControls);
        if let Some(error) = line.get("error") {
            self.goals.support =
                if error["code"] == -32601 || error["message"] == "goals feature is disabled" {
                    Support::Unsupported
                } else {
                    Support::Rejected
                };
            return;
        }
        if self.goals.notified {
            return;
        }
        let result = &line["result"];
        let goal = if clear {
            result["cleared"].as_bool().map(|_| None)
        } else {
            result.get("goal").and_then(|v| {
                if v.is_null() {
                    Some(None)
                } else {
                    parse(self.thread.as_deref()?, v).map(Some)
                }
            })
        };
        if let Some(goal) = goal {
            self.goals.support = Support::Ready;
            out.tell(Event::Goal(goal.map(Box::new)));
        } else {
            self.goals.support = Support::Rejected;
        }
    }

    pub(super) fn goal_news(&mut self, method: &str, params: &Value, out: &mut Heard) {
        let Some(thread) = self.thread.as_deref() else {
            return;
        };
        if self.stage != Stage::Open || params["threadId"] != thread {
            return;
        }
        let goal = if method == "thread/goal/updated" {
            let Some(goal) = parse(thread, &params["goal"]) else {
                return;
            };
            Some(Box::new(goal))
        } else {
            None
        };
        self.goals.notified = true;
        self.goals.support = Support::Ready;
        out.tell(Event::Goal(goal));
        out.tell(Event::GoalControls);
    }
}

fn parse(thread: &str, goal: &Value) -> Option<Goal> {
    let objective = goal["objective"].as_str()?;
    if goal["threadId"] != thread || !talk::goal::valid(objective) {
        return None;
    }
    let status = match goal["status"].as_str()? {
        "active" => State::Active,
        "paused" => State::Paused,
        "blocked" => State::Blocked,
        "usageLimited" => State::UsageLimited,
        "budgetLimited" => State::BudgetLimited,
        "complete" => State::Complete,
        _ => return None,
    };
    Some(Goal {
        objective: objective.into(),
        status,
        budget: match goal.get("tokenBudget")? {
            Value::Null => None,
            n => Some(n.as_u64()?),
        },
        tokens: Some(goal["tokensUsed"].as_u64()?),
        seconds: Some(goal["timeUsedSeconds"].as_u64()?),
        created: Some(goal["createdAt"].as_i64()?),
        updated: Some(goal["updatedAt"].as_i64()?),
    })
}
