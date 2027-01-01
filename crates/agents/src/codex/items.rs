//! What Codex calls items: commands, changes and calls as steps.

use crate::{list, text};
use serde_json::Value;
use talk::{Act, Edit, Right, StepState, Task, TaskState, clip, clip_middle};

/// The longest text of a step's call that is kept.
const CALL: usize = 4_000;

/// None: not a step.
pub fn act(item: &Value) -> Option<(Act, Vec<Edit>)> {
    let s = |k: &str| text(item, k).to_owned();
    let act = match text(item, "type") {
        "commandExecution" => Act::Run {
            command: clip(&command(text(item, "command")), CALL),
            about: String::new(),
        },
        "fileChange" => {
            let first = &item["changes"][0];
            let path = text(first, "path").to_owned();
            let act = if first["kind"]["type"] == "add" {
                Act::Write { path }
            } else {
                Act::Edit { path }
            };
            return Some((act, list(&item["changes"]).map(edit).collect()));
        }
        "mcpToolCall" => Act::Other {
            name: format!("{} · {}", s("server"), s("tool")),
            input: input(&item["arguments"]),
        },
        "dynamicToolCall" => Act::Other {
            name: s("tool"),
            input: input(&item["arguments"]),
        },
        "webSearch" => {
            let action = &item["action"];
            let words = [
                text(item, "query"),
                text(action, "query"),
                text(action, "url"),
            ];
            Act::Web {
                what: words
                    .into_iter()
                    .find(|w| !w.is_empty())
                    .unwrap_or("")
                    .into(),
            }
        }
        "plan" => Act::plan(text(item, "text")),
        "collabAgentToolCall" => match text(item, "tool") {
            "spawnAgent" => Act::Agent {
                about: clip(text(item, "prompt").lines().next().unwrap_or(""), 160),
                prompt: clip(text(item, "prompt"), CALL),
            },
            "sendInput" | "sendMessage" | "followupTask" => Act::Tell {
                about: String::new(),
                text: clip(text(item, "prompt"), CALL),
            },
            _ => return None,
        },
        "subAgentActivity" if item["kind"] == "started" => {
            let path = text(item, "agentPath");
            Act::Agent {
                about: path.rsplit('/').next().unwrap_or("").replace('_', " "),
                prompt: String::new(),
            }
        }
        "imageView" => Act::Read { path: s("path") },
        "imageGeneration" => Act::Picture {
            prompt: clip(text(item, "revisedPrompt"), CALL),
        },
        _ => return None,
    };
    Some((act, vec![]))
}

pub fn state(item: &Value) -> StepState {
    match text(item, "status") {
        "failed" | "declined" => StepState::Failed,
        "inProgress" => StepState::Runs,
        _ => StepState::Done,
    }
}

/// What a finished step brought: its words and its pictures.
pub fn brought(item: &Value) -> (String, Vec<String>) {
    match text(item, "type") {
        "commandExecution" => (
            clip_middle(text(item, "aggregatedOutput").trim_end()),
            vec![],
        ),
        "mcpToolCall" => {
            let content = &item["result"]["content"];
            let words = item["error"]["message"]
                .as_str()
                .map_or_else(|| crate::claude::words(content), str::to_owned);
            (words, crate::claude::pictures(content))
        }
        "dynamicToolCall" => {
            let content = &item["contentItems"];
            let pictures = list(content).filter_map(|c| c["imageUrl"].as_str());
            (
                crate::claude::words(content),
                pictures
                    .filter(|p| p.starts_with("data:"))
                    .take(8)
                    .map(Into::into)
                    .collect(),
            )
        }
        "imageView" => (String::new(), vec![text(item, "path").into()]),
        "imageGeneration" => {
            let path = item["savedPath"].as_str().map(str::to_owned);
            (String::new(), path.into_iter().collect())
        }
        _ => (String::new(), vec![]),
    }
}

/// `/bin/zsh -lc '…'` is Codex's wrapper, not the command.
fn command(whole: &str) -> String {
    let Some((_, inner)) = whole.split_once(" -lc ") else {
        return whole.to_owned();
    };
    match (inner.chars().next(), inner.len() > 1) {
        (Some('\''), true) if inner.ends_with('\'') => {
            inner[1..inner.len() - 1].replace(r"'\''", "'")
        }
        (Some('"'), true) if inner.ends_with('"') => {
            let mut plain = String::new();
            let mut chars = inner[1..inner.len() - 1].chars().peekable();
            while let Some(c) = chars.next() {
                let escaped = c == '\\'
                    && chars
                        .peek()
                        .is_some_and(|n| matches!(n, '"' | '\\' | '$' | '`'));
                plain.push(if escaped {
                    chars.next().unwrap_or(c)
                } else {
                    c
                });
            }
            plain
        }
        _ => inner.to_owned(),
    }
}

/// A new file and a deleted one come as their text, others as a patch.
fn edit(change: &Value) -> Edit {
    let (path, diff) = (text(change, "path"), text(change, "diff"));
    match text(&change["kind"], "type") {
        _ if diff.starts_with("@@ -") || diff.contains("\n@@ -") => Edit::from_patch(path, diff),
        "delete" => Edit::of(path, diff, ""),
        _ => Edit::of(path, "", diff),
    }
}

fn input(arguments: &Value) -> String {
    let some = match arguments {
        Value::Null => None,
        Value::Object(o) if o.is_empty() => None,
        v => serde_json::to_string_pretty(v).ok(),
    };
    clip(&some.unwrap_or_default(), CALL)
}

/// The thread an item gave to a new sub-agent.
pub fn born(item: &Value) -> Option<&str> {
    match (text(item, "type"), text(item, "kind"), text(item, "tool")) {
        ("subAgentActivity", "started", _) => item["agentThreadId"].as_str(),
        ("collabAgentToolCall", _, "spawnAgent") => item["receiverThreadIds"][0].as_str(),
        _ => None,
    }
}

pub fn tasks(plan: &Value) -> Vec<Task> {
    let task = |(n, t): (usize, &Value)| Task {
        id: n.to_string(),
        text: text(t, "step").into(),
        state: match text(t, "status") {
            "completed" => TaskState::Done,
            "inProgress" => TaskState::Now,
            _ => TaskState::Todo,
        },
    };
    list(plan).enumerate().map(task).collect()
}

/// What a set of rights gives.
pub fn rights(set: &Value) -> Vec<Right> {
    let mut rights = vec![];
    if set["network"]["enabled"] == true {
        rights.push(Right::Network);
    }
    let files = &set["fileSystem"];
    for (kind, right) in [
        ("write", Right::Write as fn(String) -> Right),
        ("read", Right::Read),
    ] {
        // The older kind of the same list comes beside the new one.
        let own = list(&files["entries"])
            .filter(|e| e["access"] == kind)
            .map(|e| &e["path"]);
        for path in list(&files[kind]).chain(own) {
            let path = [path, &path["path"], &path["pattern"]]
                .iter()
                .find_map(|p| p.as_str())
                .map_or_else(|| path.to_string(), Into::into);
            let right = right(path);
            if !rights.contains(&right) {
                rights.push(right);
            }
        }
    }
    // Something new it asks for: better raw than unsaid.
    let some = set
        .as_object()
        .is_some_and(|o| o.values().any(|v| !v.is_null()));
    if rights.is_empty() && some {
        rights.push(Right::Other(clip(&set.to_string(), 600)));
    }
    rights
}

/// A step in one line, for the list of what goes on.
pub fn gist(act: &Act) -> String {
    let line = match act {
        Act::Run { command, .. } => command.lines().next().unwrap_or(""),
        Act::Read { path } | Act::Edit { path } | Act::Write { path } => path,
        Act::Search { what, .. } | Act::Web { what } => what,
        Act::Agent { about, .. } | Act::Tell { about, .. } => about,
        Act::Other { name, .. } | Act::Skill { name } => name,
        Act::Picture { prompt } => prompt,
        Act::Plan { .. } | Act::Ask { .. } | Act::Tasks => "",
    };
    clip(line, 120)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(command: &str) -> String {
        match act(&json!({"type": "commandExecution", "command": command})) {
            Some((Act::Run { command, .. }, _)) => command,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_shell_around_a_command_is_not_the_command() {
        assert_eq!(run("/bin/zsh -lc 'ls -la'"), "ls -la");
        assert_eq!(run(r"/bin/zsh -lc 'echo '\''a'\'''"), "echo 'a'");
        assert_eq!(
            run(r#"/bin/bash -lc "echo \"\$HOME\" \n""#),
            r#"echo "$HOME" \n"#
        );
        assert_eq!(run("/bin/zsh -lc ls"), "ls");
        assert_eq!(run("/bin/zsh -lc '"), "'");
        assert_eq!(run("cargo test"), "cargo test");
    }

    #[test]
    fn a_change_of_several_files_keeps_each() {
        let (act, edits) = act(&json!({"type": "fileChange", "changes": [
            {"path": "/r/a", "kind": {"type": "add"}, "diff": "x\ny\n"},
            {"path": "/r/b", "kind": {"type": "update"}, "diff": "@@ -1,1 +1,2 @@\n-a\n+b\n+c\n"},
            {"path": "/r/c", "kind": {"type": "delete"}, "diff": "z\n"},
        ]}))
        .unwrap();
        assert_eq!(
            act,
            Act::Write {
                path: "/r/a".into()
            }
        );
        assert_eq!(
            edits
                .iter()
                .map(|e| (e.path.as_str(), e.added, e.removed))
                .collect::<Vec<_>>(),
            [("/r/a", 2, 0), ("/r/b", 2, 1), ("/r/c", 0, 1)]
        );
    }

    #[test]
    fn rights_are_told_once_and_unknown_ones_raw() {
        let set = json!({"network": {"enabled": true}, "fileSystem": {"read": null, "write": ["/w"], "entries": [
            {"access": "write", "path": {"type": "path", "path": "/w"}},
            {"access": "read", "path": {"type": "special", "value": {"kind": "root"}}},
        ]}});
        let told = rights(&set);
        assert_eq!(
            told[..2],
            [Right::Network, Right::Write("/w".into())],
            "{told:?}"
        );
        assert!(matches!(&told[2], Right::Read(p) if p.contains("root")));
        assert!(
            matches!(&rights(&json!({"camera": true}))[..], [Right::Other(w)] if w.contains("camera"))
        );
        assert_eq!(rights(&json!({"network": null, "fileSystem": null})), []);
        assert_eq!(rights(&Value::Null), []);
    }

    #[test]
    fn a_call_of_a_server_brings_words_and_pictures_or_its_error() {
        let call = json!({"type": "mcpToolCall", "server": "shop", "tool": "find", "arguments": {}, "status": "completed",
            "result": {"content": [{"type": "text", "text": "two"}, {"type": "image", "data": "AA", "mimeType": "image/png"}]}});
        assert_eq!(
            brought(&call),
            ("two".into(), vec!["data:image/png;base64,AA".into()])
        );
        let bad = json!({"type": "mcpToolCall", "status": "failed", "error": {"message": "no"}});
        assert_eq!(
            (brought(&bad).0.as_str(), state(&bad)),
            ("no", StepState::Failed)
        );
    }
}
