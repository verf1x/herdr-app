//! Notifications and reverse RPCs for one ACP session.
use super::*;
use talk::{Act, Hold, Note, RetryWhy, StepState};

pub(super) fn picture(block: &Value) -> Option<String> {
    if block["type"] != "image" {
        return None;
    }
    let mime = block["mimeType"].as_str()?;
    if !matches!(
        mime,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) {
        return None;
    }
    let data = block["data"].as_str().filter(|s| !s.is_empty())?;
    Some(format!("data:{mime};base64,{data}"))
}

pub(super) fn retry_status(p: &Value, out: &mut Heard) {
    if p["active"] == false {
        out.tell(Event::Freed);
        return;
    }
    let code = p["statusCode"]
        .as_u64()
        .or_else(|| p["error"]["status"].as_u64());
    let why = match code {
        Some(429) => RetryWhy::TooMany,
        Some(500..) => RetryWhy::Overloaded,
        None if p["errorMessage"].is_null() && p["error"]["message"].is_null() => RetryWhy::Offline,
        _ => RetryWhy::Failed,
    };
    let until = p["retryAt"].as_u64().or_else(|| {
        u64::try_from(
            p["nextRetryAt"]
                .as_str()?
                .parse::<jiff::Timestamp>()
                .ok()?
                .as_millisecond(),
        )
        .ok()
    });
    out.tell(Event::Held(Hold::Retry {
        why,
        detail: crate::retry_detail(text(p, "errorMessage"))
            .or_else(|| crate::retry_detail(text(&p["error"], "message"))),
        count: p["attempt"].as_u64(),
        max: p["maxRetries"].as_u64(),
        until,
    }));
}
fn retry(words: &str, at: Time) -> Option<Hold> {
    let (progress, body) = words.strip_prefix("[Retry ")?.split_once(']')?;
    let (n, max) = progress.split_once('/')?;
    let secs = body
        .rsplit_once("Retrying in ")?
        .1
        .trim_end_matches('.')
        .strip_suffix('s')?
        .parse::<u64>()
        .ok()?;
    Some(Hold::Retry {
        detail: body
            .rsplit_once("Retrying in ")
            .and_then(|(msg, _)| crate::retry_detail(msg)),
        why: if body.contains("429") {
            RetryWhy::TooMany
        } else {
            RetryWhy::Failed
        },
        count: n.parse().ok(),
        max: max.parse().ok(),
        until: Some(at.saturating_add(secs.saturating_mul(1000))),
    })
}

impl Acp {
    pub(super) fn live_update(
        &mut self,
        p: &Value,
        at: Time,
        settings: &Settings,
        out: &mut Heard,
    ) {
        let kind = text(&p["update"], "sessionUpdate");
        let before = if kind == "config_option_update" {
            self.offered.now("model")
        } else {
            None
        };
        self.update(p, at, out);
        if !self.current(p) || !matches!(kind, "current_mode_update" | "config_option_update") {
            return;
        }
        if kind == "config_option_update"
            && settings.model == before
            && let Some(model) = self.offered.now("model")
            && Some(&model) != before.as_ref()
        {
            out.model = Some(model);
        }
        let current = self
            .effective_access(self.access)
            .or_else(|| self.agent.profile().allowed().first().copied());
        if settings.access == self.access
            && let Some(choice) = self.reported_access(current)
            && Some(choice) != current
            && choice != Access::Full
        {
            out.access = Some(choice);
            // A notification may restrict a running turn but never grant new rights.
            if choice < current.unwrap_or(Access::Ask) {
                self.access = Some(choice);
            }
        }
    }

    pub(super) fn update(&mut self, params: &Value, at: Time, out: &mut Heard) {
        let update = &params["update"];
        if self.session.is_some() && self.session.as_deref() != params["sessionId"].as_str() {
            return;
        }
        if self.session.as_deref().is_some_and(|id| !id.is_empty())
            && let Some(event) = goals::report(self.agent, update)
        {
            out.tell(event);
        }
        let kind = text(update, "sessionUpdate");
        let turn = self.active.as_deref().or(self.finished.as_deref());
        match kind {
            "goal_updated" if self.agent == Adapter::Grok => {}
            "available_commands_update" => {
                self.commands = Some(
                    list(&update["availableCommands"])
                        .filter_map(|v| {
                            let name = v["name"].as_str()?.trim().trim_start_matches('/');
                            if name.is_empty()
                                || name.contains(char::is_whitespace)
                                || matches!(
                                    name.to_ascii_lowercase().replace('_', "-").as_str(),
                                    "allow-all"
                                        | "always-approve"
                                        | "permissions"
                                        | "autopilot"
                                        | "yolo"
                                )
                            {
                                return None;
                            }
                            Some(Command {
                                name: name.into(),
                                about: text(v, "description").into(),
                                first: true,
                            })
                        })
                        .collect(),
                );
                self.offers(out);
            }
            "config_option_update" => {
                self.offered.renew(&update["configOptions"]);
                self.offers(out);
            }
            "current_mode_update" => self.offered.moded(text(update, "currentModeId")),
            "session_info_update" => {
                if self.active.is_some()
                    && let Some(retry) = update["_meta"].get("opencode/retry")
                {
                    if retry.is_null() {
                        out.tell(Event::Freed)
                    } else {
                        retry_status(retry, out)
                    }
                }
                if let Some(title) = update["title"].as_str().map(attach::titled).filter(|s| {
                    !s.is_empty()
                        && !s.starts_with("New session")
                        && !s.starts_with("New Agent")
                        && !matches!(*s, "Untitled" | "New Chat" | "New chat")
                }) {
                    out.tell(Event::Title(title.into()));
                }
            }
            "usage_update" => {
                if let Some(used) = update["used"].as_u64() {
                    out.tell(Event::Context {
                        used,
                        window: update["size"].as_u64(),
                    });
                }
            }
            // Ignore session/load replay. After a successful turn only
            // accept content, never a new plan, retry or prompt for access.
            _ if self.active.is_none()
                && (turn.is_none()
                    || !matches!(
                        kind,
                        "agent_message_chunk"
                            | "agent_thought_chunk"
                            | "tool_call"
                            | "tool_call_update"
                    )) => {}
            "agent_message_chunk" | "agent_thought_chunk" => {
                let thought = kind == "agent_thought_chunk";
                let more = text(&update["content"], "text");
                if let Some(data) = picture(&update["content"]) {
                    self.paragraph += 1;
                    self.thought = None;
                    let id = format!("{}:image:{}", turn.unwrap_or_default(), self.paragraph);
                    out.tell(Event::Step {
                        id: id.clone(),
                        act: Act::Picture {
                            prompt: String::new(),
                        },
                        edits: vec![],
                    });
                    out.tell(Event::StepEnded {
                        id,
                        state: StepState::Done,
                        out: String::new(),
                        edits: None,
                        pictures: vec![data],
                        answers: vec![],
                    });
                    return;
                }
                if more.is_empty() || more.starts_with("[MODE_UPDATE]") {
                    return;
                }
                if let Some(hold) = retry(more, at) {
                    if self.active.is_some() {
                        out.tell(Event::Held(hold));
                    }
                    return;
                }
                let msg = text(update, "messageId");
                if self.thought != Some(thought)
                    || !msg.is_empty() && !self.message_id.is_empty() && self.message_id != msg
                {
                    if more.trim().is_empty() {
                        return;
                    }
                    self.thought = Some(thought);
                    self.paragraph += 1;
                    self.message_id.clear();
                }
                if !msg.is_empty() && self.message_id.is_empty() {
                    self.message_id = msg.into();
                }
                out.tell(Event::Grew {
                    id: format!("{}:{}", turn.unwrap_or_default(), self.paragraph),
                    thought,
                    more: more.into(),
                });
            }
            "tool_call" | "tool_call_update" => {
                if let Some(turn) = turn {
                    let id = turn.to_owned();
                    self.call(&id, update, out);
                }
            }
            "plan" => {
                if let Some(tasks) = calls::tasks(&update["entries"]) {
                    self.native_tasks = true;
                    out.tell(Event::Tasks(tasks));
                }
            }
            "notice" => {
                if let Some(message) = [
                    &update["message"],
                    &update["text"],
                    &update["content"]["text"],
                ]
                .into_iter()
                .find_map(Value::as_str)
                .filter(|m| !m.is_empty())
                {
                    out.tell(Event::Note(Note::Warning {
                        text: talk::clip(message, 600),
                    }));
                }
            }
            "compaction_update" => match text(update, "status") {
                "in_progress" => out.tell(Event::Held(Hold::Compact)),
                status => {
                    out.tell(Event::Freed);
                    match status {
                        "completed" => out.tell(Event::Note(Note::Compacted {
                            from: None,
                            to: None,
                        })),
                        "failed" => out.tell(Event::Note(Note::CompactFailed {
                            why: text(update, "message").into(),
                        })),
                        _ => {}
                    }
                }
            },
            "user_message_chunk" => {}
            _ => out.tell(Event::Unknown(format!("update {kind}"))),
        }
    }
}
