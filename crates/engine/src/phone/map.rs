//! Projection for the existing mobile web app. Never serialize a whole
//! AgentRow, file attachment, agent command or local journal to the relay.
use phrases::{acts, lang::book as tr};
use serde_json::{Value, json};
use std::path::Path;
use talk::{
    wire::{AgentRow, Row},
    *,
};

fn modes(row: &AgentRow) -> Vec<Access> {
    row.acp
        .as_ref()
        .map(|a| a.modes.clone())
        .unwrap_or_else(|| vec![Access::Ask, Access::Edits, Access::Plan, Access::Full])
}

pub fn catalogue(row: &AgentRow) -> Value {
    let models: Vec<_> = row
        .models
        .iter()
        .filter(|m| !m.id.is_empty() && m.id != "default")
        .map(|m| {
            let speeds: Vec<_> = m
                .speeds
                .iter()
                .map(|(id, name)| json!({"id":id,"name":name}))
                .collect();
            let mut v = json!({"id":m.id,"name":m.name,"speeds":speeds});
            if !m.efforts.is_empty() {
                v["efforts"] = json!(m.efforts);
            }
            v
        })
        .collect();
    let access: Vec<_> = modes(row).into_iter().map(|id| json!({"id":id})).collect();
    json!({"mode":row.usual.access,"modes":access,"model":row.usual.model,"effort":row.usual.effort,
        "speed":row.usual.speed,"discover":row.installed && row.acp.is_some(),"models":models})
}

/// Resolve an alias or the model reported by the running session in
/// exactly the same catalogue the companion used to draw the sheet.
pub fn active<'a>(r: &Row, head: Option<&Head>, agent: &'a AgentRow) -> Option<&'a Model> {
    let current = r
        .settings
        .model
        .as_ref()
        .or_else(|| head.and_then(|h| h.model.as_ref()))
        .or(agent.usual.model.as_ref())?;
    let choices = || {
        agent
            .models
            .iter()
            .filter(|m| !m.id.is_empty() && m.id != "default")
    };
    choices().find(|m| m.id == *current).or_else(|| {
        let name = acts::model(current);
        choices().find(|m| acts::model_label(m) == name)
    })
}

pub fn choose(r: &Row, head: Option<&Head>, agent: &AgentRow, msg: &Value) -> Option<Settings> {
    if msg["agent"] != r.agent || agent.agent != r.agent {
        return None;
    }
    let mut s = r.settings.clone();
    if msg["op"] == "chat.access" {
        let value: Access = serde_json::from_value(msg["value"].clone()).ok()?;
        s.access = Some(*modes(agent).iter().find(|&&mode| mode == value)?);
        return Some(s);
    }
    let id = msg["model"]
        .as_str()
        .filter(|s| !s.is_empty() && *s != "default")?;
    let model = agent.models.iter().find(|m| m.id == id)?;
    let speed = |v: &str| v == "default" || model.speeds.iter().any(|(i, _)| i == v);
    if msg["op"] == "chat.model" {
        if !model.efforts.is_empty()
            && s.effort
                .as_ref()
                .is_some_and(|e| !model.efforts.contains(e))
        {
            s.effort = None;
        }
        if s.speed
            .as_ref()
            .or(agent.usual.speed.as_ref())
            .is_some_and(|v| !speed(v))
        {
            s.speed = Some("default".into());
        }
        s.model = Some(id.into());
    } else {
        if active(r, head, agent)?.id != id {
            return None;
        }
        let value = msg["value"].as_str()?;
        match msg["field"].as_str()? {
            "effort" if model.efforts.iter().any(|v| v == value) => s.effort = Some(value.into()),
            "speed" if !model.speeds.is_empty() && speed(value) => s.speed = Some(value.into()),
            _ => return None,
        }
    }
    Some(s)
}

/// Text for the original companion. Its disclosure shows title, detail
/// and output and treats a structured diff as raw JSON.
fn details(act: &Act, edits: &[Edit], limit: usize) -> String {
    use std::fmt::Write;
    let mut body = match act {
        Act::Other { input, .. } => input.clone(),
        Act::Run { command, .. } => command.clone(),
        Act::Plan { text } | Act::Tell { text, .. } => text.clone(),
        Act::Agent { prompt, .. } | Act::Picture { prompt } => prompt.clone(),
        Act::Ask { questions, answers } => {
            if answers.is_empty() {
                questions.join("\n")
            } else {
                answers
                    .iter()
                    .map(|(q, a)| format!("{q}\n→ {a}"))
                    .collect::<Vec<_>>()
                    .join("\n\n")
            }
        }
        Act::Read { path } | Act::Edit { path } | Act::Write { path } if edits.is_empty() => {
            path.clone()
        }
        Act::Search { what, place } => [what.as_str(), place.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Act::Web { what } => what.clone(),
        _ => String::new(),
    };
    let mut left = limit;
    for edit in edits {
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        let _ = write!(body, "{} +{} −{}", edit.path, edit.added, edit.removed);
        for line in edit.lines.iter().take(left) {
            let mark = match line.mark {
                Mark::Added => "+",
                Mark::Removed => "−",
                Mark::Gap => "…",
                Mark::Same => " ",
            };
            let _ = write!(body, "\n{mark} {}", line.text);
        }
        if edit.lines.len() > left {
            let _ = write!(
                body,
                "\n{} {}",
                tr::MORE_LINES.get(),
                edit.lines.len() - left
            );
        }
        left = left.saturating_sub(edit.lines.len());
    }
    body
}

fn ask(a: &Ask, folder: &str) -> Value {
    let (yes, no) = if matches!(a.what, AskWhat::Plan { .. }) {
        (tr::ACCEPT_PLAN.get(), tr::KEEP_PLANNING.get())
    } else {
        (tr::ALLOW.get(), tr::DENY.get())
    };
    let mut choices = vec![json!({"id":"allow","label":yes})];
    let mut v = match &a.what {
        AskWhat::Questions { questions } => {
            let list: Vec<_> = questions
                .iter()
                .map(|q| {
                    let options: Vec<_> = q
                        .options
                        .iter()
                        .map(|o| json!({"label":o.label,"description":o.about}))
                        .collect();
                    json!({"id":q.id,"text":q.text,"options":options,"multi":q.many})
                })
                .collect();
            return json!({"kind":"question","id":a.id,"questions":list});
        }
        AskWhat::Leave {
            act,
            edits,
            why,
            always,
            only_no,
            rights,
            choices: grants,
        } => {
            let mut lines = vec![details(act, edits, 200)];
            lines.extend(rights.iter().map(acts::right));
            if *only_no {
                choices.clear();
            } else if !grants.is_empty() {
                choices = grants
                    .iter()
                    .enumerate()
                    .map(|(i, (_, label))| json!({"id":format!("grant-{i}"),"label":label}))
                    .collect();
            } else if let Some(grants) = always {
                choices.push(json!({"id":"always","label":acts::always(grants)}));
                lines.extend(acts::always_words(grants));
            }
            let title = if matches!(act, Act::Run { .. }) {
                tr::RUN_THIS_COMMAND.get().to_owned()
            } else {
                format!("{}?", acts::title(act, folder).1)
            };
            let detail = lines
                .iter()
                .filter(|line| !line.is_empty())
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            json!({"title":title,"about":why,"detail":detail})
        }
        AskWhat::Rights { rights, why } => {
            choices.push(json!({"id":"always","label":tr::FOR_WHOLE_SESSION.get()}));
            let detail = rights
                .iter()
                .map(acts::right)
                .collect::<Vec<_>>()
                .join("\n");
            json!({"title":tr::GIVE_MORE_ACCESS.get(),"about":why,"detail":detail})
        }
        AskWhat::Plan { text } => json!({"title":tr::PLAN.get(),"detail":text}),
    };
    choices.push(json!({"id":"deny","label":no}));
    v["choices"] = json!(choices);
    v["id"] = json!(a.id);
    v
}

pub fn answer(a: &Ask, msg: &Value) -> Option<Answer> {
    if msg["ask"] != a.id {
        return None;
    }
    let choice = msg["choice"].as_str()?;
    if let AskWhat::Questions { questions } = &a.what {
        if choice != "allow" {
            return None;
        }
        let chosen: std::collections::BTreeMap<String, Vec<String>> =
            serde_json::from_value(msg["answers"].clone()).ok()?;
        if chosen.len() != questions.len()
            || !questions.iter().all(|q| {
                chosen.get(&q.id).is_some_and(|list| {
                    !list.is_empty()
                        && (q.many || list.len() == 1)
                        && list.iter().all(|s| !s.trim().is_empty())
                })
            })
        {
            return None;
        }
        return Some(Answer::Chosen(chosen));
    }
    if msg.get("answers").is_some() {
        return None;
    }
    if matches!(a.what, AskWhat::Leave { only_no: true, .. }) && choice != "deny" {
        return None;
    }
    if let AskWhat::Leave { choices, .. } = &a.what
        && !choices.is_empty()
        && choice != "deny"
    {
        let n = choice.strip_prefix("grant-")?.parse::<usize>().ok()?;
        let key = choices.get(n)?.0.clone();
        return Some(Answer::Chosen([("permission".into(), vec![key])].into()));
    }
    match choice {
        "deny" => Some(Answer::Deny(String::new())),
        "allow" if !matches!(a.what, AskWhat::Leave { only_no: true, .. }) => Some(Answer::Allow),
        "always"
            if matches!(
                a.what,
                AskWhat::Leave {
                    only_no: false,
                    always: Some(_),
                    ..
                } | AskWhat::Rights { .. }
            ) =>
        {
            Some(Answer::Always)
        }
        _ => None,
    }
}

pub fn state(row: &Row, head: Option<&Head>) -> Value {
    let end = match row.ended {
        Ended::Done => "ok",
        Ended::Broken => "error",
        _ => "",
    };
    let mut c = json!({"id":row.chat,"project":row.project,"cwd":row.folder,"open":row.opened,"updated":row.updated,
        "title":row.title.words().unwrap_or_default(),"agent":row.agent,"branch":row.branch,
        "status":row.status,"end":end,"line":row.line,"model":row.settings.model,
        "speed":row.settings.speed,"effort":row.settings.effort,"mode":row.settings.access,
        "asks":[],"jobs":if row.going.is_some(){vec![true]}else{vec![]}});
    if let Some(h) = head {
        c["status"] = json!(h.status);
        c["asks"] = Value::Array(h.asks.iter().map(|a| ask(a, &row.folder)).collect());
        c["jobs"] = json!(h.jobs.iter().map(|j| &j.title).collect::<Vec<_>>());
        c["ctx"] = json!(h.context);
        c["queue"] = Value::Array(h.queue.iter().map(|q| json!({"text":q.text})).collect());
        if c["model"].is_null() {
            c["model"] = json!(h.model);
        }
    }
    c
}

pub fn item(i: &Item, row: &Row) -> Value {
    let words;
    let mut v = json!({"id":i.id,"ts":i.at,"end":i.end,"over":i.over});
    let (kind, text) = match &i.body {
        Body::Text { text } => ("text", text.as_str()),
        Body::Thought { text } => ("think", text.as_str()),
        Body::User(s) => {
            v["files"] = Value::Array(
                s.files
                    .iter()
                    .filter_map(|f| Path::new(f).file_name())
                    .map(|f| json!({"name":f.to_string_lossy()}))
                    .collect(),
            );
            ("user", s.text.as_str())
        }
        Body::Step(s) => {
            let st = match s.state {
                StepState::Runs => "run",
                StepState::Failed => "error",
                StepState::Done => "done",
                StepState::Stopped => "stopped",
            };
            let icon = match s.act {
                Act::Run { .. } => "terminal",
                Act::Edit { .. } | Act::Write { .. } => "edit",
                Act::Read { .. } => "file",
                Act::Search { .. } | Act::Web { .. } => "search",
                _ => "plug",
            };
            let title = if s.edits.len() > 1 {
                format!("{}: {}", tr::EDITED_FILES.get(), s.edits.len())
            } else {
                acts::title(&s.act, &row.folder).1
            };
            let detail = details(&s.act, &s.edits, 60);
            let echo = matches!(&s.act, Act::Plan { .. })
                || matches!(&s.act,Act::Ask{answers,..} if !answers.is_empty());
            let out = if echo && s.state != StepState::Failed {
                ""
            } else {
                s.out.as_str()
            };
            v["tool"] = json!({"icon":icon,"title":title,"detail":detail,"out":out,"st":st,"quiet":matches!(s.act,Act::Tasks)});
            ("tool", "")
        }
        Body::Error(p) => {
            let agent = match agents::Agent::find(&row.agent) {
                Some(agent) => agent.name(),
                None => &row.agent,
            };
            // The desktop handles sign-in. Never forward a local command.
            words = match &p.why {
                Why::SignIn { name, .. } => format!("{name} {}", tr::SIGN_IN_REQUIRED.get()),
                Why::LoggedOut => format!("{agent} {}", tr::SIGN_IN_REQUIRED.get()),
                Why::NotInstalled => format!("{agent} {}", tr::NOT_INSTALLED_HERE.get()),
                Why::Gone => format!("{agent} {}", tr::HAS_EXITED.get()),
                _ => acts::problem(p, agent, i.at),
            };
            ("error", words.as_str())
        }
        Body::Note(note) => {
            words = acts::note(note);
            ("note", words.as_str())
        }
    };
    v["kind"] = json!(kind);
    v["text"] = json!(text);
    v
}

pub fn usage(p: &Plan) -> Value {
    let windows: Vec<_> = p
        .limits
        .iter()
        .map(|limit| {
            json!({
                "name": acts::limit_name(limit),
                "percent": limit.used,
                "plan": limit.of_plan(),
                "resets": limit.resets,
            })
        })
        .collect();
    // A provider can return arbitrary diagnostics, including local paths and
    // login instructions. Publish a category, never its original text.
    let error = p.error.as_deref().map(|message| {
        let lower = message.to_ascii_lowercase();
        if [
            "not logged in",
            "not signed in",
            "authentication required",
            "unauthorized",
        ]
        .iter()
        .any(|cause| lower.contains(cause))
        {
            tr::LIMITS_SIGN_IN.get()
        } else if lower.contains("no answer") || lower.contains("timed out") {
            tr::LIMITS_NO_REPLY.get()
        } else {
            tr::LIMITS_UNAVAILABLE.get()
        }
    });
    json!({"windows":windows,"error":error})
}
