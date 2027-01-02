//! A goal belongs to the provider's thread. Only an explicit user action can
//! change it. A suggested prompt is a separate, optional piece of draft text.
use crate::{dispatch::Destination, wire::Row};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    Paused,
    Blocked,
    UsageLimited,
    BudgetLimited,
    Complete,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goal {
    pub objective: String,
    pub status: Status,
    pub budget: Option<u64>,
    pub tokens: Option<u64>,
    pub seconds: Option<u64>,
    pub created: Option<i64>,
    pub updated: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub to: Destination,
    pub turn: u64,
    pub goal: Option<Goal>,
}

impl Target {
    pub fn new(row: &Row, goal: Option<&Goal>) -> Self {
        Self {
            to: row.into(),
            turn: row.turn,
            goal: goal.cloned(),
        }
    }

    /// The cost may have advanced since the last frame. Do not lose a pause
    /// because more tokens arrived, or apply it to a replacement objective.
    pub fn same_goal(&self, current: Option<&Goal>) -> bool {
        match (self.goal.as_ref(), current) {
            (Some(old), Some(new)) => {
                old.created == new.created
                    && old.objective == new.objective
                    && old.budget == new.budget
                    && old.status == new.status
            }
            (None, None) => true,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Read,
    Set {
        objective: String,
        budget: Option<u64>,
    },
    Pause,
    Resume,
    Clear,
}

pub fn valid(text: &str) -> bool {
    text.len() <= 16_000
        && !text.trim().is_empty()
        && text.chars().count() <= 4_000
        && text
            .chars()
            .all(|c| !c.is_control() || matches!(c, '\n' | '\t' | '\r'))
}

impl Action {
    pub fn starts(&self) -> bool {
        matches!(self, Self::Set { .. } | Self::Resume)
    }
}

/// A live bridge can expose goal commands. Other providers may publish
/// read-only goal events without accepting the corresponding commands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    #[default]
    Unknown,
    Ready,
    Pending,
    Unsupported,
    Rejected,
    TimedOut,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Controls {
    pub access: Access,
    pub can_start: bool,
}

impl Controls {
    pub fn can_set(&self, goal: Option<&Goal>) -> bool {
        self.access == Access::Ready
            && self.can_start
            && !matches!(
                goal.map(|g| g.status),
                Some(Status::Active | Status::UsageLimited | Status::BudgetLimited)
            )
    }

    pub fn allows(&self, goal: Option<&Goal>, action: &Action) -> bool {
        if action == &Action::Read {
            return !matches!(self.access, Access::Pending | Access::Unsupported);
        }
        if self.access != Access::Ready || action.starts() && !self.can_start {
            return false;
        }
        let status = goal.map(|g| g.status);
        match action {
            Action::Read => true,
            Action::Set { objective, budget } => {
                self.can_set(goal)
                    && valid(objective)
                    && budget.is_none_or(|n| (1..=i64::MAX as u64).contains(&n))
            }
            Action::Pause => status == Some(Status::Active),
            Action::Resume => matches!(status, Some(Status::Paused | Status::Blocked)),
            Action::Clear => goal.is_some(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub id: String,
    pub text: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Event, Head, Talk};

    fn shown(status: Status) -> Goal {
        Goal {
            objective: "check shop".into(),
            status,
            budget: Some(1000),
            tokens: Some(30),
            seconds: Some(4),
            created: Some(1),
            updated: Some(2),
        }
    }

    #[test]
    fn only_a_current_explicit_goal_can_start_more_work() {
        let ready = Controls {
            access: Access::Ready,
            can_start: true,
        };
        let paused = shown(Status::Paused);
        let set = |objective: &str, budget: Option<u64>| Action::Set {
            objective: objective.into(),
            budget,
        };
        assert!(ready.allows(None, &set("shop", None)));
        assert!(ready.allows(Some(&paused), &Action::Resume));
        assert!(ready.allows(Some(&shown(Status::Active)), &Action::Pause));
        for state in [Status::Active, Status::UsageLimited, Status::BudgetLimited] {
            let g = shown(state);
            assert!(!ready.allows(Some(&g), &set("shop", Some(500))));
            assert!(!ready.allows(Some(&g), &Action::Resume));
        }
        let busy = Controls {
            can_start: false,
            ..ready
        };
        assert!(!busy.allows(Some(&paused), &Action::Resume));
        assert!(busy.allows(Some(&shown(Status::Active)), &Action::Pause));
        for rejected in [
            set(" ", None),
            set("shop", Some(0)),
            set("shop", Some(u64::MAX)),
            set(&"я".repeat(4_001), None),
            set("a\0b", None),
        ] {
            assert!(!ready.allows(None, &rejected));
        }
        let target = Target::new(&Row::default(), Some(&paused));
        let mut current = paused;
        current.tokens = Some(100);
        assert!(target.same_goal(Some(&current)));
        current.created = Some(103);
        assert!(!target.same_goal(Some(&current)));
    }

    #[test]
    fn a_goal_survives_an_ordinary_turn_and_stays_with_its_provider_session() {
        let mut talk = Talk::default();
        talk.hear(Event::Session("shop".into()), 0);
        talk.hear(Event::Goal(Some(Box::new(shown(Status::Active)))), 1);
        talk.hear(
            Event::Suggestion(Box::new(Suggestion {
                id: "once".into(),
                text: "try it".into(),
            })),
            2,
        );
        talk.hear(Event::Began, 3);
        assert!(talk.head().suggestion.is_none());
        assert_eq!(talk.head().goal.as_deref(), Some(&shown(Status::Active)));
        let earlier: Head =
            serde_json::from_value(serde_json::to_value(Head::default()).unwrap()).unwrap();
        assert!(
            earlier.goal.is_none()
                && earlier.goal_controls.is_none()
                && earlier.suggestion.is_none()
        );
        let copy = talk.copied(None).unwrap();
        assert!(copy.head().goal.is_none());
        talk.hear(Event::Session("another".into()), 4);
        assert!(talk.head().goal.is_none());
    }
}
