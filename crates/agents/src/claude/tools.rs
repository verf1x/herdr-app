//! The tools of Claude Code as steps.

use crate::{list, text};
use serde_json::Value;
use talk::{Act, Edit, Task, TaskState, clip, clip_middle};

/// The longest text of a step's call that is kept.
const CALL: usize = 4_000;
/// What an unknown tool was given.
const GIVEN: usize = 2_000;

pub fn act(name: &str, input: &Value) -> (Act, Vec<Edit>) {
    let s = |k: &str| text(input, k).to_owned();
    let path = ["file_path", "notebook_path", "path"]
        .iter()
        .map(|k| text(input, k))
        .find(|p| !p.is_empty())
        .unwrap_or("")
        .to_owned();
    let act = match name {
        "Bash" => Act::Run {
            command: clip(text(input, "command"), CALL),
            about: s("description"),
        },
        "Read" => Act::Read { path },
        "Edit" => {
            let edit = Edit::of(&path, text(input, "old_string"), text(input, "new_string"));
            return (Act::Edit { path }, vec![edit]);
        }
        "MultiEdit" => {
            let edits = list(&input["edits"])
                .map(|e| Edit::of(&path, text(e, "old_string"), text(e, "new_string")))
                .reduce(Edit::join);
            return (Act::Edit { path }, edits.into_iter().collect());
        }
        "Write" => {
            let edit = Edit::of(&path, "", text(input, "content"));
            return (Act::Write { path }, vec![edit]);
        }
        "NotebookEdit" => Act::Edit { path },
        "Grep" | "Glob" => Act::Search {
            what: s("pattern"),
            place: path,
        },
        "ToolSearch" => Act::Search {
            what: s("query"),
            place: String::new(),
        },
        "WebSearch" => Act::Web { what: s("query") },
        "WebFetch" => Act::Web { what: s("url") },
        "Task" | "Agent" => Act::Agent {
            about: s("description"),
            prompt: clip(text(input, "prompt"), CALL),
        },
        "SendMessage" => Act::Tell {
            about: match text(input, "summary") {
                "" => clip(text(input, "message"), CALL),
                about => about.to_owned(),
            },
            text: clip(text(input, "message"), CALL),
        },
        "AskUserQuestion" => Act::Ask {
            questions: list(&input["questions"])
                .map(|q| text(q, "question").to_owned())
                .collect(),
            answers: vec![],
        },
        "ExitPlanMode" => Act::plan(text(input, "plan")),
        "TaskCreate" | "TaskUpdate" | "TaskList" | "TaskGet" | "TodoWrite" => Act::Tasks,
        "Skill" => Act::Skill { name: s("skill") },
        _ => {
            let input = input
                .as_object()
                .filter(|o| !o.is_empty())
                .map(|o| serde_json::to_string_pretty(o).unwrap_or_default());
            let name = name
                .strip_prefix("mcp__")
                .map_or_else(|| name.to_owned(), |n| n.replace("__", " · "));
            Act::Other {
                name,
                input: clip(&input.unwrap_or_default(), GIVEN),
            }
        }
    };
    (act, vec![])
}

/// What really changed, by Claude's own record of the result: one edit may hit
/// twelve places, and a file written anew differs in three lines.
pub fn patched(path: &str, result: &Value) -> Option<Vec<Edit>> {
    let hunks: String = list(&result["structuredPatch"])
        .map(|h| {
            let lines: String = list(&h["lines"])
                .filter_map(Value::as_str)
                .map(|l| format!("{l}\n"))
                .collect();
            format!(
                "@@ -{},{} +{},{} @@\n{lines}",
                h["oldStart"], h["oldLines"], h["newStart"], h["newLines"]
            )
        })
        .collect();
    (!hunks.is_empty()).then(|| vec![Edit::from_patch(path, &hunks)])
}

/// The text of a result: a string, or blocks.
pub fn result(content: &Value) -> String {
    let whole = match content {
        Value::String(s) => s.clone(),
        _ => list(content)
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    };
    clip_middle(whole.trim_end())
}

/// A sub-agent's own words, without the frame Claude Code puts around them.
pub fn report(words: &str) -> String {
    let Some((_, report)) = words.split_once("The report follows:\n") else {
        return words.to_owned();
    };
    let report = report.rsplit_once("\nagentId: ").map_or(report, |x| x.0);
    report
        .lines()
        .map(|l| l.strip_prefix("  ").unwrap_or(l))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The task list after a call, from what the tool answered: whole lists and
/// single changes alike. False: it was not about tasks.
pub fn tasks_after(tasks: &mut Vec<Task>, result: &Value) -> bool {
    let state = |s: &str| match s {
        "completed" => TaskState::Done,
        "in_progress" => TaskState::Now,
        _ => TaskState::Todo,
    };
    let (created, changed) = (&result["task"], &result["statusChange"]);
    if result["newTodos"].is_array() {
        *tasks = list(&result["newTodos"])
            .enumerate()
            .map(|(n, t)| Task {
                id: n.to_string(),
                text: text(t, "content").to_owned(),
                state: state(text(t, "status")),
            })
            .collect();
    } else if let (Some(id), Some(words)) = (created["id"].as_str(), created["subject"].as_str()) {
        if tasks.iter().any(|t| t.id == id) {
            return false;
        }
        tasks.push(Task {
            id: id.to_owned(),
            text: words.to_owned(),
            state: TaskState::Todo,
        });
    } else if let (Some(id), Some(to)) = (result["taskId"].as_str(), changed["to"].as_str()) {
        if to == "deleted" {
            tasks.retain(|t| t.id != id);
        } else if let Some(task) = tasks.iter_mut().find(|t| t.id == id) {
            task.state = state(to);
        }
    } else {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use talk::{Line, Mark};

    #[test]
    fn what_was_asked_gives_way_to_what_really_changed() {
        let (act, edits) = act(
            "MultiEdit",
            &json!({"file_path": "/r/a.rs", "edits": [{"old_string": "a\n", "new_string": "b\nc\n"}, {"old_string": "d\n", "new_string": ""}]}),
        );
        assert_eq!(
            (act, edits.len(), edits[0].added, edits[0].removed),
            (
                Act::Edit {
                    path: "/r/a.rs".into()
                },
                1,
                2,
                2
            )
        );
        let real = patched("/r/a.rs", &json!({"structuredPatch": [{"oldStart": 7, "oldLines": 1, "newStart": 7, "newLines": 2, "lines": ["-a", "+b", "+c"]}, {"oldStart": 90, "oldLines": 1, "newStart": 91, "newLines": 0, "lines": ["-d"]}]})).unwrap();
        assert_eq!(
            (real[0].added, real[0].removed, real[0].lines[0].old),
            (2, 2, Some(7))
        );
        assert_eq!(
            real[0].lines[3],
            Line {
                mark: Mark::Gap,
                old: None,
                new: None,
                text: String::new()
            }
        );
        assert_eq!(patched("a", &json!({"structuredPatch": []})), None);
    }

    #[test]
    fn an_unknown_tool_shows_its_name_and_what_it_was_given() {
        assert_eq!(
            act("mcp__shop__find", &json!({})).0,
            Act::Other {
                name: "shop · find".into(),
                input: String::new()
            }
        );
        assert!(
            matches!(act("New", &json!({"x": 1})).0, Act::Other { input, .. } if input.contains("\"x\": 1"))
        );
    }

    #[test]
    fn long_texts_of_a_call_are_cut() {
        let plan = act("ExitPlanMode", &json!({"plan":"б".repeat(40_010)})).0;
        assert!(matches!(plan,Act::Plan{text} if text.chars().count()==40_000));
        let run = act("Bash", &json!({"command": "x".repeat(5_000)})).0;
        assert!(matches!(run, Act::Run { command, .. } if command.chars().count() <= CALL + 1));
        let given = act("mcp__a__b", &json!({"x": "y".repeat(5_000)})).0;
        assert!(matches!(given, Act::Other { input, .. } if input.chars().count() <= GIVEN + 1));
        let told = act("SendMessage", &json!({"message": "go on"})).0;
        assert!(matches!(told, Act::Tell { about, .. } if about == "go on"));
    }

    #[test]
    fn a_report_comes_without_its_frame() {
        assert_eq!(
            report("Agent done. The report follows:\n  All good\n    code\nagentId: 7"),
            "All good\n  code"
        );
        assert_eq!(report("plain"), "plain");
        assert_eq!(
            result(
                &json!([{"type": "text", "text": "a"}, {"type": "image"}, {"type": "text", "text": "b\n"}])
            ),
            "a\nb"
        );
    }

    #[test]
    fn a_task_list_follows_lists_and_single_changes() {
        let mut l = vec![];
        for r in [
            json!({"task": {"id": "1", "subject": "Read"}}),
            json!({"task": {"id": "2", "subject": "Fix"}}),
            json!({"taskId": "1", "statusChange": {"to": "in_progress"}}),
            json!({"taskId": "2", "statusChange": {"to": "deleted"}}),
        ] {
            assert!(tasks_after(&mut l, &r));
        }
        assert_eq!(
            l,
            [Task {
                id: "1".into(),
                text: "Read".into(),
                state: TaskState::Now
            }]
        );
        assert!(tasks_after(
            &mut l,
            &json!({"newTodos": [{"content": "Test", "status": "completed"}]})
        ));
        assert_eq!(
            (l.len(), l[0].state, tasks_after(&mut l, &json!("ok"))),
            (1, TaskState::Done, false)
        );
    }
}
