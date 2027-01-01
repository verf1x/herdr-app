use super::*;

fn raw_words(raw: &Value) -> Option<&str> {
    raw.as_str()
        .into_iter()
        .chain(
            ["output", "stdout", "text", "error"]
                .iter()
                .filter_map(|k| raw[*k].as_str()),
        )
        .find(|s| !s.trim().is_empty())
}

/// Shell adapters can echo the command, pad the terminal transcript or
/// wrap a second copy of the output for the model. Keep actual JSON output.
fn output(tool: &Value) -> String {
    let raw = &tool["rawOutput"];
    let command = command(&tool["rawInput"]);
    let command = command.trim();
    let bare = (raw["type"] == "shell_result")
        .then(|| raw["output"].as_str())
        .flatten()
        .filter(|s| !s.trim().is_empty());
    let displayed;
    let words = if let Some(bare) = bare {
        bare
    } else {
        displayed = list(&tool["content"])
            .filter_map(|item| item["content"]["text"].as_str())
            .filter(|s| {
                !s.starts_with("[current working directory")
                    && (command.is_empty() || s.trim().trim_start_matches("$ ") != command)
            })
            .collect::<Vec<_>>()
            .join("\n");
        if displayed.trim().is_empty() {
            raw_words(raw).unwrap_or("")
        } else {
            &displayed
        }
    };
    let words = words.trim_end();
    let body = words
        .rsplit_once('\n')
        .filter(|(_, end)| end.starts_with("<shellId: ") && end.ends_with('>'))
        .map_or(words, |(body, _)| body);
    let mut cleaned = String::with_capacity(body.len());
    for line in body.lines() {
        cleaned.push_str(line.trim_end());
        cleaned.push('\n');
    }
    talk::clip_middle(cleaned.trim_end())
}

fn merge(tool: &mut Value, update: &Value, new: bool) {
    // The title of a new call is sometimes its only machine-readable name.
    let named = if new { key(update) } else { name(update) };
    if let Some(name) = named {
        tool["name"] = name.into();
    }
    for (field, v) in update.as_object().into_iter().flatten() {
        if v.is_null()
            || v.as_array().is_some_and(Vec::is_empty)
            || v.as_object().is_some_and(serde_json::Map::is_empty)
            || v.as_str() == Some("")
        {
            continue;
        }
        match field.as_str() {
            "rawInput" => {
                let object = v
                    .as_str()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok());
                let input = object.as_ref().unwrap_or(v);
                if !v.is_object() {
                    tool["displayInput"] = true.into();
                    if !input.is_object() && tool[field].is_object() {
                        continue;
                    }
                }
                if let (Some(prior), Some(more)) = (
                    tool.get_mut(field).and_then(Value::as_object_mut),
                    input.as_object(),
                ) {
                    prior.extend(
                        more.iter()
                            .filter(|(_, v)| !v.is_null())
                            .map(|(k, v)| (k.clone(), v.clone())),
                    );
                } else {
                    tool[field] = input.clone();
                }
            }
            "content" if v.is_array() => {
                let blocks = v.as_array().unwrap();
                // Some tools stream arguments as a single text block. A
                // partial frame is neither progress nor a new result.
                if !finished(update)
                    && !finished(tool)
                    && let [one] = blocks.as_slice()
                    && let Some(text) = one["content"]["text"]
                        .as_str()
                        .map(str::trim_start)
                        .filter(|s| s.starts_with('{'))
                {
                    if tool["rawInput"].is_null()
                        && let Ok(Value::Object(fields)) = serde_json::from_str(text)
                    {
                        tool["rawInput"] = Value::Object(fields);
                        tool["displayInput"] = true.into();
                    }
                    continue;
                }
                let mut rows = blocks.clone();
                if !rows.iter().any(|b| {
                    b["content"]["text"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty())
                }) {
                    rows.extend(
                        list(&tool[field])
                            .filter(|b| b["content"]["text"].is_string())
                            .cloned(),
                    );
                } else if update["rawOutput"].is_null()
                    && tool["rawOutput"]["type"] == "shell_result"
                {
                    tool["rawOutput"] = Value::Null;
                }
                if !rows.iter().any(|b| b["content"]["type"] == "image") {
                    rows.extend(
                        list(&tool[field])
                            .filter(|b| b["content"]["type"] == "image")
                            .take(8)
                            .cloned(),
                    );
                }
                for diff in list(&tool[field]).filter(|item| item["type"] == "diff") {
                    if !rows
                        .iter()
                        .any(|r| r["type"] == "diff" && r["path"] == diff["path"])
                    {
                        rows.push(diff.clone());
                    }
                }
                tool[field] = Value::Array(rows);
            }
            "rawOutput"
                if raw_words(v).is_some()
                    && update["content"].as_array().is_none_or(Vec::is_empty) =>
            {
                if let Some(rows) = tool["content"].as_array_mut() {
                    rows.retain(|b| !b["content"]["text"].is_string());
                }
                tool[field] = v.clone();
            }
            "status" if finished(tool) && !finished(update) => {}
            "title" | "kind" | "locations" | "status" | "rawOutput" => tool[field] = v.clone(),
            _ => {}
        }
    }
}

/// Keep only the identity needed to interpret late output. The conversation
/// already owns the result, edits and pictures. Never offer these details to
/// the permission handler as evidence for another call.
fn remember(tool: &mut Value, act: &Act) {
    let mut brief = json!({"status":tool["status"]});
    for field in ["name", "title", "kind"] {
        if let Some(s) = tool[field].as_str() {
            brief[field] = talk::clip(s, 160).into();
        }
    }
    match act {
        Act::Edit { path } | Act::Write { path } | Act::Read { path } => {
            brief["rawInput"]["path"] = path.as_str().into()
        }
        Act::Run { command, about } => {
            brief["rawInput"] = json!({"command":command,"description":about})
        }
        _ => {}
    }
    *tool = brief;
}

impl Acp {
    pub(in crate::acp) fn call(&mut self, turn: &str, update: &Value, out: &mut Heard) {
        let Some(key) = update["toolCallId"].as_str().filter(|s| !s.is_empty()) else {
            return;
        };
        let id = format!("{turn}:tool:{key}");
        let entry = self.tools.entry(key.into());
        let new = matches!(entry, std::collections::btree_map::Entry::Vacant(_));
        let tool = entry.or_insert_with(|| Value::Object(Default::default()));
        if new {
            self.thought = None;
        }
        let late = finished(tool);
        merge(tool, update, new);
        let mut targets = targets::Targets::default();
        targets.include(tool);
        let act = action(tool, &targets);
        let state = ended(tool);
        if self.active.is_some()
            && !late
            && matches!(act, Act::Tasks)
            && !self.native_tasks
            && !matches!(state, Some(StepState::Failed | StepState::Stopped))
            && let Some(rows) = ["todos", "items", "plan", "tasks", "entries"]
                .into_iter()
                .find(|k| tool["rawInput"][*k].is_array())
            && let Some(entries) = tasks(&tool["rawInput"][rows])
        {
            out.tell(Event::Tasks(entries));
        }
        let words = if matches!(act, Act::Tasks | Act::Plan { .. }) {
            String::new()
        } else {
            output(tool)
        };
        let mut pictures: Vec<_> = list(&tool["content"])
            .filter_map(|c| updates::picture(&c["content"]))
            .take(8)
            .collect();
        if pictures.is_empty()
            && state == Some(StepState::Done)
            && !late
            && let Act::Read { path } = &act
            && talk::is_picture(path)
        {
            pictures.push(
                std::path::Path::new(&self.folder)
                    .join(path)
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        let edits = targets.edits;
        if state.is_some() {
            remember(tool, &act);
        }
        if late {
            let changed = !edits.is_empty()
                || update["rawInput"]
                    .as_object()
                    .is_some_and(|o| !o.is_empty())
                || name(update).is_some();
            out.tell(Event::StepUpdate {
                id,
                act: changed.then_some(act),
                edits,
                state: ended(update),
                out: words,
                pictures,
            });
            return;
        }
        out.tell(Event::Step {
            id: id.clone(),
            act,
            edits,
        });
        if let Some(state) = state {
            out.tell(Event::StepEnded {
                id,
                state,
                out: words,
                edits: None,
                pictures,
                answers: vec![],
            });
        } else if !words.is_empty() || !pictures.is_empty() {
            out.tell(Event::StepUpdate {
                id,
                act: None,
                edits: vec![],
                state: None,
                out: words,
                pictures,
            });
        }
    }
}
