//! Keep process detection in Core. Only the identity hints of an agent on a
//! main page reach the local history lookup, never shell commands or settings.
use crate::{hc, programs, terminal};
use desk::{AgentStatus, TerminalAgent, TerminalProbe};
use serde_json::Value;

fn args(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn hint(word: &str) -> bool {
    (8..=160).contains(&word.len())
        && !word.starts_with('-')
        && word
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._:-".contains(&c))
}

/// Keep explicit resume arguments ahead of other agents' positional IDs.
fn identifiers(argv: &[&str]) -> (Vec<String>, bool) {
    if argv
        .iter()
        .any(|arg| arg.split('=').next() == Some("--fork-session"))
    {
        return (vec![], false);
    }
    let mut ids = Vec::new();
    let mut named = false;
    for (i, arg) in argv.iter().enumerate() {
        let (key, value) = arg
            .split_once('=')
            .map_or((*arg, argv.get(i + 1).copied()), |(k, v)| (k, Some(v)));
        if matches!(
            key,
            "--resume" | "-r" | "resume" | "--session-id" | "--session" | "--id"
        ) && let Some(id) = value.filter(|s| hint(s))
        {
            ids.push(id.to_owned());
            named = true;
        }
    }
    (ids, !named)
}

fn title(record: &Value, program: &str) -> String {
    let name = record["status"]["title"]
        .as_str()
        .or_else(|| record["title"].as_str())
        .unwrap_or_default();
    let shown = terminal::shown_title(name);
    let first = shown
        .lines()
        .next()
        .unwrap_or("")
        .trim_start_matches(|c: char| {
            !c.is_alphanumeric() && !matches!(c, '[' | '(' | '"' | '~' | '/')
        })
        .trim();
    if first.starts_with(['/', '~'])
        || first.contains('@')
        || first.eq_ignore_ascii_case(program)
        || ["claude code", "codex"].contains(&first.to_ascii_lowercase().as_str())
    {
        return String::new();
    }
    first.chars().take(200).collect()
}

pub(super) fn activity(row: &Value) -> Option<TerminalAgent> {
    let key = row["address"].as_str()?;
    let labels = &row["labels"];
    if labels["native"] != "main" {
        return None;
    }
    let report = &row["status"];
    let fg = &row["foreground"];
    let main = args(&row["argv"]).collect::<Vec<_>>();
    let mut argv = args(&fg["argv"]).collect::<Vec<_>>();
    if argv.is_empty()
        && let Some(name) = fg["name"].as_str()
    {
        argv.push(name)
    }
    argv.extend(main);
    let word = hc::status_word(report).as_str();
    let blocked = row["records"]
        .as_object()
        .and_then(|records| records.values().find(|r| hc::status_word(r) == "blocked"));
    let app = report["app"]
        .as_str()
        .or_else(|| blocked.and_then(|r| r["app"].as_str()));
    let name = labels["native_agent"].as_str().filter(|s| !s.is_empty());
    let first = argv.first().map(|s| s.rsplit('/').next().unwrap_or(s));
    let known = programs::agent_name(app.or(first));
    let known = match known.as_str() {
        "other" | "unknown" if app.is_none() && blocked.is_none() && word.is_none() => None,
        "other" | "unknown" => Some("agent"),
        _ if app.is_some()
            || blocked.is_some()
            || word.is_some()
            || matches!(known.as_str(), "codex" | "claude") =>
        {
            Some(known.as_str())
        }
        _ => None,
    };
    let agent = name.or(known)?;
    if name.is_none()
        && app.is_none()
        && blocked.is_none()
        && agent == "agent"
        && matches!(word, None | Some("idle"))
    {
        return None;
    }

    let status = match word {
        Some("blocked" | "error") => AgentStatus::Blocked,
        Some("working") => AgentStatus::Working,
        None if blocked.is_some() => AgentStatus::Blocked,
        _ => AgentStatus::Idle,
    };
    let since = hc::agent_since(row)
        .or_else(|| row["created_ms"].as_u64())
        .unwrap_or(0);
    let mut probe = TerminalProbe {
        key: key.into(),
        agent: agent.into(),
        ..Default::default()
    };
    let local = !key.contains('/');
    let lease = local
        .then(|| labels["native_lease"].as_str())
        .flatten()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if local {
        probe.folder = fg["cwd"]
            .as_str()
            .or_else(|| row["cwd"].as_str())
            .unwrap_or_default()
            .into();
        probe.pids = [&fg["pid"], &row["pid"]]
            .into_iter()
            .filter_map(|v| u32::try_from(v.as_u64()?).ok())
            .filter(|p| *p > 0)
            .collect();
        if let Some(id) = labels["native_session"]
            .as_str()
            .filter(|id| !id.is_empty() && lease.is_some())
        {
            probe.ids = vec![id.to_owned()];
        } else {
            let (ids, fresh) = identifiers(&argv);
            probe.ids = ids;
            if fresh {
                for arg in argv
                    .iter()
                    .skip(1)
                    .flat_map(|arg| arg.split([' ', '=']))
                    .filter(|word| hint(word))
                {
                    probe.consider(arg);
                }
            }
            if fresh && agent == "codex" {
                probe.since = fg["started_ms"]
                    .as_u64()
                    .or_else(|| row["created_ms"].as_u64());
            }
        }
    }
    let turn = row["turn"].as_u64().filter(|_| word.is_some());
    let seen = labels["herdr.seen"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok());
    Some(TerminalAgent {
        probe,
        title: title(row, agent),
        pane: local.then(|| key.into()),
        dedicated: local && name.is_some() && labels["native_direct"] == "1",
        status,
        changed: since,
        turn,
        seen,
        unread: turn
            .zip(seen)
            .map_or(word == Some("done"), |(turn, seen)| turn > seen),
        lease,
    })
}

/// A command in an ordinary shell may have finished, leaving an unrelated
/// foreground process. Do not act on what the sidebar used to show.
pub(super) fn can_close(row: &Value, expected: &TerminalAgent) -> bool {
    row["state"] == "live"
        && activity(row).is_some_and(|now| {
            now.probe.key == expected.probe.key
                && !now.probe.key.contains('/')
                && now.status == AgentStatus::Idle
                && expected.status == AgentStatus::Idle
                && now.probe.agent == expected.probe.agent
                && now.lease == expected.lease
                && if now.lease.is_some() {
                    now.probe.ids == expected.probe.ids
                } else {
                    !now.probe.pids.is_empty() && now.probe == expected.probe
                }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_main_agent_has_a_row_and_a_fork_does_not_name_the_original() {
        let mut row = json!({"address":"t1","labels":{"native":"main"},"created_ms":2000,"pid":2,"argv":["bash"],"foreground":{"pid":3,"cwd":"/shop","argv":["/usr/bin/claude","--resume=original-session"]}});
        let a = activity(&row).unwrap();
        assert_eq!(a.probe.agent, "claude");
        assert_eq!(a.probe.pids, [3, 2]);
        assert_eq!(a.probe.ids, ["original-session"]);
        row["foreground"]["argv"] =
            json!(["claude", "--resume", "original-session", "--fork-session"]);
        let fork = activity(&row).unwrap();
        assert!(fork.probe.ids.is_empty());
        assert!(!fork.probe.mentions("original-session"));
        row["foreground"]["argv"] = json!(["claude", "--open=original-session"]);
        assert!(activity(&row).unwrap().probe.mentions("original-session"));
        row["foreground"]["argv"] = json!(["codex", "--no-daemon"]);
        assert_eq!(activity(&row).unwrap().probe.since, Some(2000));
        row["foreground"]["argv"] = json!(["codex", "resume", "other-session"]);
        let a = activity(&row).unwrap();
        assert_eq!(a.probe.since, None);
        assert_eq!(a.probe.ids, ["other-session"]);
        row["foreground"]["argv"] = json!(["zsh"]);
        assert_eq!(activity(&row), None);
        row["status"] = json!("idle");
        assert_eq!(activity(&row), None);
        row["foreground"]["argv"] = json!(["codex", "--api-key", "never-send", "private-message"]);
        assert!(activity(&row).unwrap().probe.ids.is_empty());
        row["labels"]["native"] = json!("terminal");
        row["status"] = json!({"state":"blocked","app":"codex"});
        assert_eq!(activity(&row), None);
    }

    #[test]
    fn only_a_still_idle_local_process_may_be_switched_to_chat() {
        let mut row = json!({"state":"live","address":"t1","labels":{"native":"main"},"pid":3,"foreground":{"pid":40,"argv":["codex"]}});
        let agent = activity(&row).unwrap();
        assert!(can_close(&row, &agent));
        row["foreground"]["pid"] = json!(41);
        assert!(!can_close(&row, &agent));
        row["foreground"]["pid"] = json!(40);
        row["status"] = json!("working");
        assert!(!can_close(&row, &agent));
        row["status"] = json!("idle");
        row["address"] = json!("host/t1");
        assert!(!can_close(&row, &activity(&row).unwrap()));
    }

    #[test]
    fn a_question_can_precede_the_first_status_and_only_idle_can_be_unread() {
        let mut row = json!({"address":"t1","labels":{"native":"main","herdr.seen":"2"},"created_ms":5000,"turn":3,"foreground":{"argv":["codex"]},"records":{"folder":{"state":"blocked"}}});
        assert_eq!(activity(&row).unwrap().status, AgentStatus::Blocked);
        row["status"] = json!({"state":"working","app":"codex","title":"Checking the cart"});
        let working = activity(&row).unwrap();
        assert_eq!(working.status, AgentStatus::Working);
        assert_eq!(working.title, "Checking the cart");
        row["status"] = json!("idle");
        let done = activity(&row).unwrap();
        assert_eq!(done.status, AgentStatus::Idle);
        assert!(done.unread);
        row["labels"]["herdr.seen"] = json!("3");
        assert!(!activity(&row).unwrap().unread);
        row["status"] = json!("done");
        assert!(!activity(&row).unwrap().unread);
        row["labels"]["herdr.seen"] = Value::Null;
        assert!(activity(&row).unwrap().unread);
    }
}
