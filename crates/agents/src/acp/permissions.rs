//! Reverse calls are retained with their wire ids until a reply has been written.
use super::*;
use talk::{Ask, AskWhat, Grant, Granted, Span};

fn option<'a>(line: &'a Value, kind: &str) -> Option<&'a str> {
    list(&line["params"]["options"])
        .filter(|o| o["kind"] == kind)
        .find_map(|o| o["optionId"].as_str().filter(|s| !s.is_empty()))
}
pub(super) fn selected(id: Option<&str>) -> Value {
    match id {
        Some(id) => json!({"outcome":{"outcome":"selected","optionId":id}}),
        None => json!({"outcome":{"outcome":"cancelled"}}),
    }
}
pub(super) fn response(line: &Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":line["id"],"result":result})
}

impl Acp {
    pub(super) fn withdraw(&mut self) {
        for reply in &mut self.replies {
            if reply["result"]["outcome"]["outcome"] == "selected" {
                reply["result"] = selected(None);
            }
        }
        for line in self.permissions.values() {
            if !self.replies.iter().any(|r| r["id"] == line["id"]) {
                self.replies
                    .push_back(Self::decide(line, &Answer::Deny(String::new())));
            }
        }
    }

    pub(super) fn decide(line: &Value, answer: &Answer) -> Value {
        if let Some(form) = questions::Form::parse(line) {
            return response(line, form.answer(answer));
        }
        let id = match answer {
            Answer::Allow => option(line, "allow_once"),
            Answer::Always => option(line, "allow_always"),
            Answer::Chosen(map) => map
                .get("permission")
                .and_then(|v| v.first())
                .and_then(|id| {
                    list(&line["params"]["options"]).find(|o| {
                        o["optionId"] == *id
                            && matches!(text(o, "kind"), "allow_once" | "allow_always")
                    })?["optionId"]
                        .as_str()
                }),
            Answer::Deny(_) => {
                option(line, "reject_once").or_else(|| option(line, "reject_always"))
            }
        };
        response(line, selected(id))
    }
    pub(super) fn current(&self, p: &Value) -> bool {
        self.active.is_some()
            && !self.cancelled
            && self.session.is_some()
            && p["sessionId"].as_str() == self.session.as_deref()
    }
    pub(super) fn wait_for(&mut self, line: &Value, what: AskWhat, out: &mut Heard) {
        let key = line["id"].to_string();
        self.permissions.insert(key.clone(), line.clone());
        out.tell(Event::Asked(Ask {
            id: key,
            from: None,
            what,
        }));
    }
    pub(super) fn permission(
        &mut self,
        line: &Value,
        out: &mut Heard,
        safe: &dyn Fn(&std::path::Path) -> bool,
    ) {
        let p = &line["params"];
        if !self.current(p) {
            self.replies
                .push_back(Self::decide(line, &Answer::Deny(String::new())));
            return;
        }
        let call = &p["toolCall"];
        let previous = call["toolCallId"]
            .as_str()
            .and_then(|key| self.tools.get(key))
            .filter(|previous| !calls::finished(previous));
        let mut tool = previous.cloned().unwrap_or_else(|| json!({}));
        for (k, v) in call
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, v)| !v.is_null())
        {
            tool[k] = v.clone();
        }
        let mut targets = targets::Targets::default();
        if let Some(prior) = previous {
            targets.include(prior)
        }
        targets.include(call);
        let mode = self
            .agent
            .profile()
            .access(self.effective_access(self.access))
            .map(|w| w.id)
            .unwrap_or("ask");
        let plan = tool["kind"] == "switch_mode"
            || matches!(text(&tool, "name"), "ExitPlanMode" | "exit_plan_mode")
            || tool["rawInput"]["plan"].is_string();
        let words = list(&tool["content"])
            .filter_map(|v| v["content"]["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let once = option(line, "allow_once");
        let lasting = option(line, "allow_always");
        if plan && once.is_some() {
            let body = tool["rawInput"]["plan"]
                .as_str()
                .unwrap_or(if words.is_empty() {
                    text(&tool, "title")
                } else {
                    &words
                });
            self.wait_for(line, AskWhat::Plan { text: body.into() }, out);
            return;
        }
        let auto = match mode {
            "plan" if !plan => Some(Answer::Deny(String::new())),
            "full" if !plan => once
                .map(|_| Answer::Allow)
                .or_else(|| lasting.map(|_| Answer::Always)),
            "edits"
                if !plan
                    && tool["kind"] == "edit"
                    && matches!(
                        calls::action(&tool, &targets),
                        talk::Act::Edit { .. } | talk::Act::Write { .. }
                    )
                    && targets.inside(&self.folder, safe) =>
            {
                once.map(|_| Answer::Allow)
            }
            _ => None,
        };
        if let Some(answer) = auto {
            self.replies.push_back(Self::decide(line, &answer));
            return;
        }
        let grants = |kind: &str| {
            list(&p["options"])
                .filter(|o| o["kind"] == kind)
                .filter_map(|o| {
                    let id = o["optionId"].as_str().filter(|s| !s.is_empty())?;
                    Some((
                        id.to_owned(),
                        o["name"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(id)
                            .to_owned(),
                    ))
                })
                .collect::<Vec<_>>()
        };
        let mut choices = grants("allow_once");
        let permanent = grants("allow_always");
        let mut always = None;
        if choices.len() == 1
            && (permanent.is_empty()
                || permanent.len() == 1 && permanent[0].1.to_lowercase().contains("session"))
        {
            choices.clear();
            if let Some((id, label)) = permanent.first() {
                always = Some(vec![Grant {
                    what: if label == id {
                        Granted::Same
                    } else {
                        Granted::Rule(label.clone())
                    },
                    span: Span::Session,
                }]);
            }
        } else {
            choices.extend(permanent);
        }
        let mut why = text(&tool, "title").to_string();
        if targets.edits.is_empty() && !words.is_empty() && words != why {
            why.push('\n');
            why.extend(words.chars().take(4000));
        }
        let act = calls::action(&tool, &targets);
        let mut shown = std::collections::BTreeSet::new();
        for path in targets.paths {
            if shown.insert(path) && !targets.edits.iter().any(|e| e.path == path) {
                why.push('\n');
                why.push_str(path);
            }
        }
        self.wait_for(
            line,
            AskWhat::Leave {
                act,
                edits: targets.edits,
                why,
                always,
                choices,
                only_no: once.is_none() && lasting.is_none(),
                rights: vec![],
            },
            out,
        );
    }
}
