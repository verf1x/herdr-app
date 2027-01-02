//! ACP tool names, argument keys and result formats adapted from herdr-kit
//! d874e6890b9741366a1e4976d6c5a721bc8be1c9, src/tools.rs and
//! src/acp/mapper.rs (MIT, see THIRD-PARTY-NOTICES).
use super::*;
use talk::{Act, StepState, Task, TaskState};

mod stream;

fn ended(call: &Value) -> Option<StepState> {
    match text(call, "status") {
        "completed" => Some(StepState::Done),
        "failed" => Some(StepState::Failed),
        "cancelled" => Some(StepState::Stopped),
        _ => None,
    }
}

pub(super) fn finished(call: &Value) -> bool {
    ended(call).is_some()
}

fn first<'a>(input: &'a Value, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .map(|name| text(input, name))
        .find(|s| !s.trim().is_empty())
}

pub(super) fn tasks(rows: &Value) -> Option<Vec<Task>> {
    rows.as_array()?
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let words = first(row, &["content", "title", "step", "text", "description"])?;
            Some(Task {
                id: i.to_string(),
                text: words.into(),
                state: match text(row, "status") {
                    "done" | "completed" => TaskState::Done,
                    "in_progress" | "inProgress" | "active" => TaskState::Now,
                    _ => TaskState::Todo,
                },
            })
        })
        .collect()
}

fn command(input: &Value) -> String {
    if let Some(line) = first(input, &["command", "cmd", "script"]) {
        line.to_owned()
    } else {
        list(&input["commands"])
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn name(call: &Value) -> Option<&str> {
    [
        &call["_meta"]["toolName"],
        &call["_meta"]["goose"]["toolCall"]["toolName"],
        &call["name"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .find(|s| !s.is_empty())
}

fn key(call: &Value) -> Option<&str> {
    name(call).or_else(|| {
        call["title"]
            .as_str()
            .filter(|s| !s.contains([' ', '/', '.']))
    })
}

fn role(call: &Value) -> &str {
    let n = key(call)
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    let kind = text(call, "kind");
    if has(&["todo", "updateplan"]) {
        return "tasks";
    }
    if has(&["exitplan", "submitplan"]) || kind == "switch_mode" {
        return "plan";
    }
    if has(&["askuser", "askquestion", "requestuserinput"])
        || matches!(n.as_str(), "ask" | "question")
    {
        return "ask";
    }
    if n.contains("subagent") || matches!(n.as_str(), "task" | "agent" | "delegate" | "spawnagent")
    {
        return "agent";
    }
    // A shell call remains one even if its generic kind is "edit".
    if has(&["bash", "shell", "terminal", "runcommand", "exec"]) {
        return "execute";
    }
    match kind {
        "read" | "execute" | "fetch" | "search" => kind,
        _ if matches!(n.as_str(), "write" | "writefile" | "createfile") => "write",
        "edit" | "delete" | "move" => "edit",
        _ if has(&["webfetch", "websearch", "fetchurl"]) => "fetch",
        _ if has(&["write", "edit", "patch", "replace", "createfile"]) => "edit",
        _ if has(&["readfile", "readmanyfiles", "readimage", "viewfile"])
            || matches!(n.as_str(), "read" | "view") =>
        {
            "read"
        }
        _ if has(&["grep", "glob", "search", "listfiles", "listdir"]) || n == "ls" => "search",
        _ => kind,
    }
}

pub(super) fn action(call: &Value, targets: &targets::Targets) -> Act {
    let input = &call["rawInput"];
    let title = first(call, &["title"]).unwrap_or_else(|| name(call).unwrap_or_default());
    let path = || {
        first(
            input,
            &[
                "file_path",
                "filePath",
                "filepath",
                "path",
                "absolute_path",
                "fileName",
                "notebook_path",
            ],
        )
        .or_else(|| targets.paths.first().copied())
        .unwrap_or_default()
        .to_owned()
    };
    let role = role(call);
    let get = |fields: &[&str]| first(input, fields).unwrap_or(title);
    match role {
        "execute" => {
            let cmd = command(input);
            let cmd = if cmd.is_empty() {
                title.to_owned()
            } else {
                cmd
            };
            let about = first(input, &["description"]).unwrap_or_default();
            Act::Run {
                command: talk::clip(&cmd, 4_000),
                about: talk::clip(about, 120),
            }
        }
        _ if !targets.edits.is_empty() => {
            let edit = &targets.edits[0];
            let path = edit.path.clone();
            if targets.edits.len() == 1
                && edit.removed == 0
                && first(
                    input,
                    &["old_string", "oldString", "old_str", "old_text", "oldText"],
                )
                .is_none()
            {
                Act::Write { path }
            } else {
                Act::Edit { path }
            }
        }
        "write" => Act::Write { path: path() },
        "edit" => Act::Edit { path: path() },
        "read" => Act::Read { path: path() },
        "search" => Act::Search {
            what: talk::clip(get(&["pattern", "query", "regex", "glob"]), 120),
            place: path(),
        },
        "fetch" => Act::Web {
            what: talk::clip(get(&["url", "query", "q", "prompt"]), 160),
        },
        "agent" => {
            let prompt = first(input, &["prompt", "task", "message"]).unwrap_or_default();
            let about = first(input, &["description", "title", "name"])
                .or_else(|| prompt.lines().next())
                .unwrap_or(title);
            Act::Agent {
                about: talk::clip(about, 160),
                prompt: talk::clip(prompt, 4_000),
            }
        }
        "tasks" => Act::Tasks,
        "plan" => Act::plan(first(input, &["plan", "content"]).unwrap_or_default()),
        "ask" => Act::Ask {
            questions: list(&input["questions"])
                .filter_map(|q| first(q, &["question", "prompt"]))
                .chain(first(input, &["question"]))
                .map(str::to_owned)
                .collect(),
            answers: vec![],
        },
        _ => {
            let shown = name(call)
                .and_then(|n| n.strip_prefix("mcp__"))
                .map(|n| n.replace("__", " · "));
            let input = input
                .as_object()
                .filter(|m| !m.is_empty())
                .map(|m| talk::clip(&serde_json::to_string_pretty(m).unwrap_or_default(), 2_000))
                .unwrap_or_default();
            Act::Other {
                name: shown.unwrap_or_else(|| talk::clip(title, 160)),
                input,
            }
        }
    }
}
