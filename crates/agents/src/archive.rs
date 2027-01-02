//! Reduce a local record to the public parts of its messages. This is not a
//! resume transcript. No model context, arguments, credentials, tool output,
//! pictures, original IDs or actionable attachments belong in the result.
use crate::{Agent, attach, claude, list, text};
use serde_json::Value;
use std::collections::HashMap;
use talk::{Act, Body, Item, Reached, Said, Step, StepState, Time, clip};

#[derive(Default)]
pub struct Archive {
    items: Vec<(Source, Item)>,
    asked: HashMap<String, usize>,
    at: Time,
    structured: bool,
    turn: CodexTurn,
    user_turns: Vec<usize>,
}

/// Evidence for one turn, or an unmarked stretch of an older record.
#[derive(Default)]
struct CodexTurn {
    from: usize,
    started: bool,
    id: Option<String>,
    user: Speaker,
    answer: Speaker,
}

/// Even an empty display item suppresses older input for this speaker.
/// Only visible content from the winning source completes an exchange.
#[derive(Default)]
struct Speaker {
    source: Source,
    visible: bool,
}

impl Speaker {
    fn record(&mut self, source: Source, visible: bool) {
        if source > self.source {
            self.source = source;
            self.visible = visible;
        } else if source == self.source {
            self.visible |= visible;
        }
    }
}

// Some Codex versions record the same message up to three times. Prefer
// completed display items, then old events, then the old response format.
#[derive(Clone, Copy, Default, PartialOrd, Ord, PartialEq, Eq)]
enum Source {
    #[default]
    Response,
    Event,
    Display,
}

impl Archive {
    pub fn line(&mut self, agent: Agent, bytes: &[u8]) {
        self.checked_line(agent, bytes, None);
    }

    /// False means a header belongs to another thread. Discard the whole
    /// record, even when some messages preceded the conflicting header.
    pub fn checked_line(&mut self, agent: Agent, bytes: &[u8], session: Option<&str>) -> bool {
        let Ok(line) = serde_json::from_slice::<Value>(bytes) else {
            return true;
        };
        if agent == Agent::Codex
            && text(&line, "type") == "session_meta"
            && let Some(id) = line["payload"].get("id")
            && session.is_some_and(|expected| id.as_str() != Some(expected))
        {
            return false;
        }
        if let Ok(stamp) = text(&line, "timestamp").parse::<jiff::Timestamp>() {
            self.at = stamp.as_millisecond().max(0) as u64;
        }
        match agent {
            Agent::Claude => self.claude(&line),
            Agent::Codex => self.codex(&line),
            Agent::Acp(_) => {}
        }
        true
    }

    fn claude(&mut self, line: &Value) {
        if line["isSidechain"] == true || line["isMeta"] == true || line["isCompactSummary"] == true
        {
            return;
        }
        let content = &line["message"]["content"];
        match text(line, "type") {
            "user" if !list(content).any(|b| b["type"] == "tool_result") => {
                if let Some(said) = Self::message(content) {
                    if let Some(after) = line["parentUuid"].as_str() {
                        let at = *self.asked.entry(after.into()).or_insert(self.items.len());
                        self.items.truncate(at);
                        self.asked.retain(|_, v| *v <= at);
                    }
                    self.push(Source::Display, said);
                }
            }
            "assistant" => {
                if let Some(words) = content.as_str() {
                    self.answer(Source::Display, words);
                }
                for block in list(content) {
                    match text(block, "type") {
                        "text" => self.answer(Source::Display, text(block, "text")),
                        "tool_use" => self.step(text(block, "name")),
                        _ => {}
                    }
                }
            }
            "attachment"
                if line["attachment"]["type"] == "queued_command"
                    && line["attachment"]["commandMode"] == "prompt" =>
            {
                if let Some(Body::User(mut said)) = Self::message(&line["attachment"]["prompt"]) {
                    said.mid = true;
                    self.push(Source::Display, Body::User(said));
                }
            }
            _ => {}
        }
    }

    fn codex(&mut self, line: &Value) {
        let p = &line["payload"];
        let item = &p["item"];
        let kind = (text(line, "type"), text(p, "type"));
        match kind {
            ("event_msg", "thread_rolled_back") => {
                if let Some(n) = p["num_turns"].as_u64().filter(|n| *n > 0) {
                    self.finish_turn();
                    let keep = self
                        .user_turns
                        .len()
                        .saturating_sub(usize::try_from(n).unwrap_or(usize::MAX));
                    if let Some(&cut) = self.user_turns.get(keep) {
                        self.items.truncate(cut);
                        self.user_turns.truncate(keep);
                        self.turn.from = cut;
                    }
                }
                return;
            }
            ("event_msg", "user_message") => {
                return self.codex_user(p, Source::Event, &p["message"]);
            }
            ("event_msg", "item_completed")
                if matches!(text(item, "type"), "UserMessage" | "userMessage") =>
            {
                return self.codex_user(p, Source::Display, &item["content"]);
            }
            (
                "event_msg",
                "task_started" | "turn_started" | "task_complete" | "turn_complete"
                | "turn_aborted" | "item_completed" | "agent_message",
            ) => self.turn_event(p, false),
            ("response_item", _) if self.structured => return,
            _ => {}
        }
        let (source, content) = match kind {
            ("event_msg", "item_completed") => match text(item, "type") {
                "AgentMessage" | "agentMessage" => (
                    Source::Display,
                    item.get("content").unwrap_or(&item["text"]),
                ),
                "CommandExecution"
                | "FileChange"
                | "McpToolCall"
                | "WebSearch"
                | "ImageView"
                | "CollabAgentToolCall" => return self.step(text(item, "type")),
                "Extension" => return self.step(text(item, "kind")),
                _ => return,
            },
            ("event_msg", "agent_message") => (Source::Event, &p["message"]),
            ("response_item", "message") => match text(p, "role") {
                "user" => return self.codex_user(p, Source::Response, &p["content"]),
                "assistant" => (Source::Response, &p["content"]),
                _ => return,
            },
            _ => return,
        };
        let before = self.items.len();
        if let Some(words) = content.as_str() {
            self.answer(source, words);
        }
        for block in list(content) {
            if matches!(text(block, "type"), "text" | "Text" | "output_text") {
                self.answer(source, text(block, "text"));
            }
        }
        self.turn.answer.record(source, self.items.len() > before);
    }

    fn codex_user(&mut self, payload: &Value, source: Source, content: &Value) {
        let body = Self::message(content);
        if source != Source::Response {
            self.turn_event(payload, body.is_some());
        }
        self.turn.user.record(source, body.is_some());
        if let Some(body) = body {
            self.push(source, body);
        }
    }

    fn turn_event(&mut self, payload: &Value, visible_user: bool) {
        if !self.structured {
            // Once this file has display events, raw messages can be model
            // context. Even rolling back every event must never reveal them.
            self.structured = true;
            self.items.retain(|(src, _)| *src != Source::Response);
            self.user_turns.clear();
            self.turn = CodexTurn {
                from: self.items.len(),
                ..Default::default()
            };
        }
        let kind = text(payload, "type");
        if matches!(kind, "task_complete" | "turn_complete" | "turn_aborted") {
            self.finish_turn();
            return;
        }
        let start = matches!(kind, "task_started" | "turn_started");
        let id = payload["turn_id"].as_str().filter(|id| !id.is_empty());
        // Old event pairs can precede the first marked turn. An id by
        // itself may just complete a fallback message. Only a new user
        // after both sides of an unmarked exchange starts another turn.
        let after_exchange = visible_user
            && !self.turn.started
            && self.turn.id.is_none()
            && self.turn.user.visible
            && self.turn.answer.visible;
        if start || after_exchange || self.turn.id.as_deref().zip(id).is_some_and(|(a, b)| a != b) {
            self.finish_turn();
        }
        self.turn.started |= start;
        if self.turn.id.is_none() {
            self.turn.id = id.map(str::to_owned);
        }
    }

    fn finish_turn(&mut self) {
        let turn = std::mem::take(&mut self.turn);
        // Inspect only the pending suffix. A rollback then truncates directly
        // at a real user turn, skipping any intervening context-only markers.
        self.items
            .extract_if(turn.from.., |(src, item)| match item.body {
                Body::User(_) => *src != turn.user.source,
                Body::Text { .. } => *src != turn.answer.source,
                _ => false,
            })
            .for_each(drop);
        for (i, (_, item)) in self.items[turn.from..].iter().enumerate() {
            if matches!(item.body, Body::User(_)) {
                if turn.started || turn.id.is_some() {
                    self.user_turns.push(turn.from);
                    break;
                }
                self.user_turns.push(turn.from + i);
            }
        }
        self.turn.from = self.items.len();
    }

    fn message(content: &Value) -> Option<Body> {
        let words = if content.is_array() {
            let blocks = list(content)
                .filter(|b| {
                    matches!(
                        text(b, "type"),
                        "input_text" | "text" | "Text" | "skill" | "mention"
                    )
                })
                .cloned()
                .collect();
            Value::Array(blocks)
        } else {
            content.clone()
        };
        let (mut text, paths) = attach::received(&words)
            .filter(claude::is_typed)
            .unwrap_or_default();
        if [
            "<environment_context>",
            "# AGENTS.md instructions",
            "<permissions instructions>",
            "<turn_aborted>",
            "<subagent_notification>",
            "<collaboration_mode>",
        ]
        .iter()
        .any(|m| text.trim_start().starts_with(m))
        {
            return None;
        }
        if text.is_empty() {
            if !paths.is_empty()
                || list(content).any(|b| {
                    matches!(
                        crate::text(b, "type"),
                        "image" | "localImage" | "input_image" | "Image"
                    )
                })
            {
                text = "[attachment]".into();
            } else {
                return None;
            }
        }
        Some(Body::User(Said {
            text,
            files: vec![],
            mid: false,
            reached: Reached::Taken,
            turn: None,
            transition: None,
        }))
    }

    fn answer(&mut self, source: Source, words: &str) {
        if !words.trim().is_empty() {
            self.push(source, Body::Text { text: words.into() });
        }
    }

    fn step(&mut self, name: &str) {
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || "._-:/".contains(c))
        {
            return;
        }
        let mut step = Step::new(Act::Other {
            name: clip(name, 100),
            input: String::new(),
        });
        step.state = StepState::Done;
        self.push(Source::Display, Body::Step(step));
    }

    fn push(&mut self, source: Source, body: Body) {
        self.items.push((
            source,
            Item {
                id: String::new(),
                at: self.at,
                end: None,
                over: false,
                body,
            },
        ));
    }

    pub fn finish(mut self) -> Vec<Item> {
        if self.structured {
            self.finish_turn();
        }
        let mut items: Vec<Item> = vec![];
        for (_, mut i) in self.items {
            if matches!(&i.body, Body::User(said) if !said.mid)
                && let Some(prev) = items.last_mut()
            {
                prev.over = true;
            }
            i.id = format!("item-{}", items.len());
            items.push(i);
        }
        if let Some(last) = items.last_mut() {
            last.over = true;
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(agent: Agent, events: &[Value]) -> Vec<Item> {
        let mut archive = Archive::default();
        for e in events {
            archive.line(agent, &serde_json::to_vec(e).unwrap());
        }
        let items = archive.finish();
        let data = serde_json::to_string(&items).unwrap();
        assert!(!data.contains("private"));
        items
    }

    #[test]
    fn only_the_displayed_branch_and_no_tool_data() {
        let items = read(
            Agent::Claude,
            &[
                json!({"type":"user","parentUuid":"root","message":{"content":"private"}}),
                json!({"type":"assistant","message":{"content":[{"type":"text","text":"private"}]}}),
                json!({"type":"user","parentUuid":"root","message":{"content":"shop\n[File: /private/test]\n<about-this-chat>private"}}),
                json!({"type":"attachment","attachment":{"type":"queued_command","commandMode":"prompt","prompt":"or site"}}),
                json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":"private"},{"type":"tool_use","name":"Read","input":{"path":"private"}}]}}),
                json!({"type":"user","message":{"content":[{"type":"tool_result","content":"private"}]}}),
                json!({"type":"user","message":{"content":"<system-reminder>private"}}),
                json!({"type":"user","isMeta":true,"message":{"content":"private"}}),
                json!({"type":"assistant","isSidechain":true,"message":{"content":"private"}}),
                json!({"type":"assistant","message":{"content":[{"type":"text","text":"OK"}]}}),
            ],
        );
        assert_eq!(items.len(), 4);
        assert!(matches!(&items[0].body, Body::User(s) if s.text=="shop" && s.files.is_empty()));
        assert!(matches!(&items[1].body, Body::User(s) if s.mid));
        assert!(matches!(&items[2].body, Body::Step(s) if s.out.is_empty()));
        assert!(items[3].over);
    }

    #[test]
    fn completed_codex_items_win_over_prompt_context_and_repeated_events() {
        let items = read(
            Agent::Codex,
            &[
                json!({"type":"response_item","payload":{"type":"message","role":"developer","content":"private"}}),
                json!({"type":"response_item","payload":{"type":"message","role":"user","content":"private"}}),
                json!({"type":"event_msg","payload":{"type":"user_message","message":"private"}}),
                json!({"type":"event_msg","timestamp":"2026-01-01T00:00:00Z","payload":{"type":"item_completed","item":{"type":"UserMessage","content":[{"type":"text","text":"Hello"},{"type":"image","url":"private"}]}}}),
                json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"Reasoning","text":"private"}}}),
                json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"CommandExecution","command":"private"}}}),
                json!({"type":"event_msg","payload":{"type":"agent_message","message":"private"}}),
                json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"AgentMessage","content":[{"type":"Text","text":"Hi"}]}}}),
            ],
        );
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].at, 1767225600000);
        assert!(matches!(&items[0].body,Body::User(s) if s.text=="Hello"));
        assert!(matches!(&items[2].body,Body::Text{text} if text=="Hi"));
    }

    #[test]
    fn older_codex_records_are_still_readable() {
        let items = read(
            Agent::Codex,
            &[
                json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>private"}]}}),
                json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Hello"}]}}),
                json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Hi"}]}}),
            ],
        );
        assert_eq!(items.len(), 2);
    }

    fn event(kind: &str) -> Value {
        json!({"type":"event_msg","payload":{"type":kind}})
    }

    fn shown(turn: &str, speaker: &str, words: &str) -> Value {
        json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":turn,
            "item":{"type":speaker,"id":"private","content":[{"type":"Text","text":words},
                {"type":"Image","url":"private"}]}}})
    }

    fn legacy(speaker: &str, words: &str) -> Value {
        json!({"type":"event_msg","payload":{"type":speaker,"message":words}})
    }

    fn raw(role: &str, words: &str) -> Value {
        json!({"type":"response_item","payload":{"type":"message","role":role,"content":words}})
    }

    fn rollback(turns: u32) -> Value {
        json!({"type":"event_msg","payload":{"type":"thread_rolled_back","num_turns":turns}})
    }

    fn words(items: &[Item]) -> Vec<&str> {
        items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                assert_eq!(item.id, format!("item-{i}"));
                match &item.body {
                    Body::User(said) => said.text.as_str(),
                    Body::Text { text } => text.as_str(),
                    Body::Step(_) => "[step]",
                    _ => panic!("unexpected archive item"),
                }
            })
            .collect()
    }

    #[test]
    fn codex_display_precedence_is_local_to_the_turn_that_offered_it() {
        let items = read(
            Agent::Codex,
            &[
                event("task_started"),
                raw("user", "Check cart"),
                legacy("user_message", "Check cart"),
                legacy("agent_message", "Cart ready"),
                raw("assistant", "Cart ready"),
                event("task_complete"),
                event("turn_started"),
                raw("user", "private"),
                legacy("user_message", "private"),
                shown("two", "UserMessage", "Check site"),
                shown("two", "AgentMessage", "Site ready"),
                legacy("agent_message", "private"),
                raw("assistant", "Site ready"),
                event("turn_complete"),
            ],
        );
        assert_eq!(
            words(&items),
            ["Check cart", "Cart ready", "Check site", "Site ready"]
        );
        assert_eq!(
            items.iter().map(|i| i.over).collect::<Vec<_>>(),
            [false, true, false, true]
        );
    }

    #[test]
    fn a_new_user_after_an_unmarked_codex_exchange_preserves_the_earlier_turn() {
        for id in ["two", ""] {
            for duplicate in [false, true] {
                let mut record = vec![
                    legacy("user_message", "Check cart"),
                    legacy("agent_message", "Cart ready"),
                    raw("user", "private"),
                ];
                if duplicate {
                    record.push(legacy("user_message", "private"));
                }
                record.extend([
                    shown(id, "UserMessage", "Check site"),
                    shown(id, "CommandExecution", "private"),
                    legacy("agent_message", "private"),
                    shown(id, "AgentMessage", "Site ready"),
                ]);
                let both = read(Agent::Codex, &record);
                assert_eq!(
                    words(&both),
                    [
                        "Check cart",
                        "Cart ready",
                        "Check site",
                        "[step]",
                        "Site ready"
                    ]
                );
                assert!(both[1].over && both[4].over);
                record.push(rollback(1));
                assert_eq!(
                    words(&read(Agent::Codex, &record)),
                    ["Check cart", "Cart ready"]
                );
                record.extend([
                    legacy("user_message", "Check cart"),
                    legacy("agent_message", "Cart ready"),
                ]);
                assert_eq!(
                    words(&read(Agent::Codex, &record)),
                    ["Check cart", "Cart ready", "Check cart", "Cart ready"]
                );
            }
        }
    }

    #[test]
    fn an_id_on_a_display_item_alone_cannot_reveal_codex_fallback_text() {
        for started in [false, true] {
            let mut record = Vec::new();
            if started {
                record.push(event("task_started"));
            }
            record.push(legacy("user_message", "private"));
            if started {
                record.push(legacy("agent_message", "private"));
            }
            record.extend([
                shown("one", "UserMessage", "Check cart"),
                shown("one", "AgentMessage", "Cart ready"),
            ]);
            assert_eq!(
                words(&read(Agent::Codex, &record)),
                ["Check cart", "Cart ready"]
            );
            record.extend([rollback(1), raw("user", "private")]);
            assert!(read(Agent::Codex, &record).is_empty());
        }
    }

    #[test]
    fn only_a_visible_unmarked_codex_exchange_can_precede_a_new_turn() {
        for (user, answer) in [
            (
                legacy("user_message", "private"),
                legacy("agent_message", ""),
            ),
            (legacy("user_message", "private"), event("agent_message")),
            (
                legacy("user_message", "private"),
                json!({"type":"event_msg","payload":{
                "type":"agent_message","message":[{"type":"internal","text":"private"}]}}),
            ),
            (
                legacy("user_message", " "),
                legacy("agent_message", "private"),
            ),
            (
                legacy("user_message", "<environment_context>private"),
                legacy("agent_message", "private"),
            ),
        ] {
            let mut record = vec![
                user,
                answer,
                shown("one", "UserMessage", "Check cart"),
                shown("one", "AgentMessage", "Cart ready"),
            ];
            assert_eq!(
                words(&read(Agent::Codex, &record)),
                ["Check cart", "Cart ready"]
            );
            record.push(rollback(1));
            assert!(read(Agent::Codex, &record).is_empty());
        }
    }

    #[test]
    fn filtered_codex_display_items_suppress_their_fallback_without_starting_a_turn() {
        for user in [
            shown("one", "UserMessage", "<environment_context>private"),
            json!({"type":"event_msg","payload":{"type":"item_completed",
                "item":{"type":"UserMessage","content":[]}}}),
        ] {
            let mut record = vec![
                legacy("user_message", "private"),
                legacy("agent_message", "private"),
                user,
                shown("one", "AgentMessage", "Cart ready"),
            ];
            assert_eq!(words(&read(Agent::Codex, &record)), ["Cart ready"]);
            record.push(rollback(1));
            assert_eq!(words(&read(Agent::Codex, &record)), ["Cart ready"]);
        }

        // The empty display answer outranks the events on either side.
        // Neither one can turn the fallback prompt into a separate turn.
        let mut record = vec![
            legacy("user_message", "private"),
            legacy("agent_message", "private"),
            shown("", "AgentMessage", ""),
            legacy("agent_message", "private"),
            shown("next", "UserMessage", "Check cart"),
            shown("next", "AgentMessage", "Cart ready"),
        ];
        assert_eq!(
            words(&read(Agent::Codex, &record)),
            ["Check cart", "Cart ready"]
        );
        record.push(rollback(1));
        assert!(read(Agent::Codex, &record).is_empty());
    }

    #[test]
    fn repeated_words_in_separate_codex_turns_are_real_messages() {
        let items = read(
            Agent::Codex,
            &[
                shown("one", "userMessage", "Again"),
                legacy("agent_message", "Ready"),
                shown("two", "UserMessage", "Again"),
                shown("two", "AgentMessage", "Ready"),
                event("turn_aborted"),
                legacy("user_message", "Again"),
                legacy("agent_message", "Ready"),
            ],
        );
        assert_eq!(
            words(&items),
            ["Again", "Ready", "Again", "Ready", "Again", "Ready"]
        );
    }

    #[test]
    fn rollback_counts_user_turns_across_formats_and_drops_their_steps() {
        let items = read(
            Agent::Codex,
            &[
                event("task_started"),
                legacy("user_message", "Check cart"),
                legacy("agent_message", "Cart ready"),
                event("task_complete"),
                event("turn_started"),
                shown("two", "CommandExecution", "private"),
                shown("two", "UserMessage", "private"),
                shown("two", "CommandExecution", "private"),
                shown("two", "AgentMessage", "private"),
                event("turn_complete"),
                event("task_started"),
                raw("user", "private"),
                legacy("user_message", "<environment_context>private"),
                event("task_complete"),
                event("task_started"),
                legacy("user_message", "private"),
                legacy("agent_message", "private"),
                event("turn_aborted"),
                rollback(2),
                event("turn_started"),
                shown("three", "UserMessage", "Check site"),
                shown("three", "AgentMessage", "Site ready"),
            ],
        );
        assert_eq!(
            words(&items),
            ["Check cart", "Cart ready", "Check site", "Site ready"]
        );
        assert!(items[1].over && items[3].over);
    }

    #[test]
    fn repeated_rollbacks_and_an_incomplete_last_turn_keep_only_live_text() {
        let mut archive = Archive::default();
        for line in [
            legacy("user_message", "private"),
            legacy("agent_message", "private"),
            legacy("user_message", "private"),
            rollback(1),
            rollback(u32::MAX),
            rollback(1),
            event("turn_started"),
            shown("last", "UserMessage", "Keep"),
            rollback(0),
            json!({"type":"event_msg","payload":{"type":"thread_rolled_back","num_turns":-1}}),
            json!({"type":"event_msg","payload":{"type":"thread_rolled_back","num_turns":"one"}}),
        ] {
            archive.line(Agent::Codex, &serde_json::to_vec(&line).unwrap());
        }
        archive.line(
            Agent::Codex,
            br#"{"type":"event_msg","payload":{"type":"thread_rolled_back""#,
        );
        let items = archive.finish();
        assert_eq!(words(&items), ["Keep"]);
        assert!(items[0].over);
    }

    #[test]
    fn discarded_codex_display_data_never_promotes_hidden_fallbacks() {
        let items = read(
            Agent::Codex,
            &[
                raw("user", "private"),
                event("turn_started"),
                legacy("user_message", "private"),
                shown("filtered", "UserMessage", "<environment_context>private"),
                legacy("agent_message", "private"),
                shown("filtered", "AgentMessage", ""),
                event("turn_complete"),
                shown("gone", "UserMessage", "Withdraw"),
                rollback(1),
                raw("user", "private"),
                raw("assistant", "private"),
                shown("last", "AgentMessage", "Ready"),
            ],
        );
        assert_eq!(words(&items), ["Ready"]);
    }
}
