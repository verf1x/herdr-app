//! Match the terminals of one window against the history used by search.
//! Neither seeing a session ID nor matching a PID opens the conversation.
use super::{Opened, Ours};
use std::collections::{BTreeMap, HashSet};
use talk::{Past, TerminalProbe};

pub(crate) fn sessions(
    probes: &[TerminalProbe],
    all: &[Ours],
    opened: &[Opened],
) -> Vec<(String, Past)> {
    let mut matched = BTreeMap::new();
    let mut taken = HashSet::new();
    fn candidates<'a>(all: &'a [Ours], probe: &'a TerminalProbe) -> impl Iterator<Item = &'a Past> {
        all.iter()
            .map(|one| &one.past)
            .filter(move |s| !s.session.is_empty() && s.agent == probe.agent)
    }
    // Reserve all exact matches before assigning any ambiguous fresh threads.
    for p in probes {
        let pid = opened
            .iter()
            .find(|o| p.agent == o.agent.id() && o.pid != 0 && p.pids.contains(&o.pid));
        let exact = match pid {
            Some(live) => candidates(all, p).find(|s| s.session == live.session),
            None => p
                .ids
                .iter()
                .find_map(|id| candidates(all, p).find(|s| s.session == *id))
                .or_else(|| {
                    if p.positional.is_empty() {
                        None
                    } else {
                        candidates(all, p).find(|s| p.mentions(&s.session))
                    }
                }),
        };
        if let Some(s) = exact {
            matched.insert(p.key.clone(), s.clone());
            taken.insert((s.agent.as_str(), s.session.as_str()));
        }
    }
    let mut fresh: Vec<_> = probes
        .iter()
        .filter(|p| {
            p.agent == "codex"
                && p.since.is_some_and(|t| t > 0)
                && !p.folder.is_empty()
                && !matched.contains_key(&p.key)
        })
        .collect();
    fresh.sort_by_key(|p| p.since);
    for p in fresh {
        let earliest = p.since.unwrap().saturating_sub(3000);
        let Some(s) = candidates(all, p)
            .filter(|s| {
                s.folder == p.folder
                    && s.created > 0
                    && s.created >= earliest
                    && !taken.contains(&(s.agent.as_str(), s.session.as_str()))
            })
            .min_by_key(|s| (s.created, s.session.as_str()))
        else {
            continue;
        };
        matched.insert(p.key.clone(), s.clone());
        taken.insert((s.agent.as_str(), s.session.as_str()));
    }
    matched.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn session(agent: &str, session: &str, created: u64) -> Ours {
        Ours {
            past: Past {
                agent: agent.into(),
                session: session.into(),
                folder: "/w/shop".into(),
                created,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn terminal(key: &str, agent: &str) -> TerminalProbe {
        TerminalProbe {
            key: key.into(),
            agent: agent.into(),
            folder: "/w/shop".into(),
            since: Some(7000),
            ..Default::default()
        }
    }

    #[test]
    fn same_id_does_not_make_another_agent_busy_or_rename_its_thread() {
        let all = vec![
            session("codex", "shared-session", 1),
            session("claude", "shared-session", 2),
        ];
        let opened = [Opened {
            agent: agents::Agent::Claude,
            session: "shared-session".into(),
            pid: 24,
            live: Default::default(),
            name: Some("Shop".into()),
        }];
        let found = super::super::merge(std::iter::empty(), all, &opened, &mut Default::default());
        let of = |id: &str| &found.iter().find(|s| s.past.agent == id).unwrap().past;
        assert!(of("claude").live.is_some());
        assert_eq!(of("claude").title, "Shop");
        assert!(of("codex").live.is_none());
        assert_ne!(of("codex").title, "Shop");
    }

    #[test]
    fn process_beats_the_command_and_equal_ids_belong_to_different_agents() {
        let all = [
            session("claude", "current-cli", 0),
            session("claude", "old-session", 0),
            session("cursor", "old-session", 0),
        ];
        let opened = [Opened {
            agent: agents::Agent::Claude,
            session: "current-cli".into(),
            pid: 24,
            live: Default::default(),
            name: None,
        }];
        let by_name = |key, agent| TerminalProbe {
            ids: vec!["old-session".into()],
            ..terminal(key, agent)
        };
        let cli = TerminalProbe {
            pids: vec![10, 24],
            ..by_name("a", "claude")
        };
        let mut by_word = terminal("positional", "cursor");
        by_word.consider("old-session");
        assert_eq!(sessions(&[by_word], &all, &opened)[0].1.agent, "cursor");
        let found = sessions(
            &[cli, by_name("b", "cursor"), by_name("c", "claude")],
            &all,
            &opened,
        );
        let names = found
            .iter()
            .map(|(k, s)| (k.as_str(), s.agent.as_str(), s.session.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                ("a", "claude", "current-cli"),
                ("b", "cursor", "old-session"),
                ("c", "claude", "old-session")
            ]
        );
    }

    #[test]
    fn new_codex_threads_are_assigned_in_start_order_after_named_ones() {
        let mut other = session("codex", "site", 4600);
        other.past.folder = "/w/site".into();
        let all = [
            session("codex", "second", 5000),
            session("codex", "old", 3999),
            other,
            session("codex", "first", 4000),
            session("codex", "reserved", 4500),
            session("codex", "unknown", 0),
        ];
        let fresh = |key| terminal(key, "codex");
        let later = TerminalProbe {
            since: Some(7400),
            ..fresh("b")
        };
        let named = TerminalProbe {
            ids: vec!["reserved".into()],
            since: None,
            ..fresh("c")
        };
        let late = TerminalProbe {
            since: Some(12000),
            ..fresh("d")
        };
        let found = sessions(&[later, fresh("a"), named, late], &all, &[]);
        assert_eq!(
            found
                .iter()
                .map(|(k, s)| (k.as_str(), s.session.as_str()))
                .collect::<Vec<_>>(),
            [("a", "first"), ("b", "second"), ("c", "reserved")]
        );
    }
}
