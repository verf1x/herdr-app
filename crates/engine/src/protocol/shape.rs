//! Project messages onto a small, closed vocabulary. A field being
//! recognised never grants permission to copy its contents verbatim.
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::hash::{BuildHasher, RandomState};

const DEPTH: usize = 10;
const NODES: usize = 256;
const IDS: usize = 2048;

#[derive(Default)]
pub(super) struct Shape {
    // Only equality within one recording matters. Neither an identifier
    // nor its process-local hash appears in exported data.
    key: RandomState,
    ids: BTreeMap<u64, usize>,
    order: VecDeque<u64>,
    next: usize,
}

impl Shape {
    pub fn packet(&mut self, data: &Value) -> Option<Value> {
        if !data.is_object() {
            return None;
        }
        let mut left = NODES;
        let clean = self.body(data, 0, &mut left)?;
        if left == 0
            || !["type", "method", "id", "result", "error"]
                .iter()
                .any(|key| clean.get(key).is_some())
        {
            return None;
        }
        // An unknown notification must never become an RPC response.
        if ["method", "type"]
            .iter()
            .any(|key| data.get(key).is_some() && clean.get(key).is_none())
        {
            return None;
        }
        Some(clean)
    }

    fn id(&mut self, name: &str, item: &Value) -> Option<Value> {
        let mut prefix = "";
        if let Some(value) = item.as_str() {
            if name == "id" {
                // These are protocol constants used to dispatch ACP replies.
                if matches!(value, "hello" | "open" | "configure") {
                    return Some(item.clone());
                }
                prefix = ["prompt:", "review "]
                    .into_iter()
                    .find(|p| value.starts_with(p))
                    .unwrap_or("");
            }
        } else if !item.is_number() {
            return None;
        }
        let hash = self.key.hash_one(item);
        let n = if let Some(n) = self.ids.get(&hash) {
            *n
        } else {
            if self.order.len() == IDS
                && let Some(old) = self.order.pop_front()
            {
                self.ids.remove(&old);
            }
            self.next = self.next.checked_add(1)?;
            self.order.push_back(hash);
            self.ids.insert(hash, self.next);
            self.next
        };
        Some(if item.is_number() {
            Value::from(n)
        } else {
            Value::from(format!("{prefix}id{n}"))
        })
    }

    fn body(&mut self, data: &Value, depth: usize, left: &mut usize) -> Option<Value> {
        if depth >= DEPTH || *left == 0 {
            *left = 0;
            return None;
        }
        *left -= 1;
        match data {
            Value::Object(object) => {
                let mut out = serde_json::Map::new();
                // Keep pseudonyms stable across builds of serde_json with or
                // without preserve_order, including a replay on another OS.
                if object.len() > *left {
                    *left = 0;
                    return None;
                }
                let mut fields: Vec<_> = object.iter().collect();
                fields.sort_unstable_by_key(|(key, _)| *key);
                for (key, value) in fields {
                    if *left == 0 {
                        return None;
                    }
                    *left -= 1;
                    let known = match key.as_str() {
                        "id"
                        | "sessionId"
                        | "session_id"
                        | "request_id"
                        | "toolCallId"
                        | "tool_use_id"
                        | "parent_tool_use_id"
                        | "uuid"
                        | "turnId"
                        | "threadId"
                        | "itemId"
                        | "clientId"
                        | "requestId"
                        | "clientUserMessageId" => self.id(key, value),
                        "type" | "method" | "subtype" | "status" | "role" | "sessionUpdate"
                        | "stopReason" | "terminal_reason" | "name" => {
                            value.as_str().filter(|v| tag(key, v)).map(Value::from)
                        }
                        "params"
                        | "result"
                        | "error"
                        | "message"
                        | "content"
                        | "content_block"
                        | "thread"
                        | "turn"
                        | "item"
                        | "event"
                        | "request"
                        | "response"
                        | "delta"
                        | "update"
                        | "prompt"
                        | "input"
                        | "output"
                        | "items"
                        | "agentCapabilities"
                        | "sessionCapabilities"
                        | "resume"
                        | "fork" => self.body(value, depth + 1, left),
                        "text" | "thinking" | "command" | "arguments" | "reasoning"
                            if value.is_string() =>
                        {
                            Some(Value::from("sample"))
                        }
                        "protocolVersion" if value == 1 => Some(Value::from(1)),
                        "index" | "contentIndex" | "summaryIndex" if value.is_u64() => {
                            Some(Value::from(0))
                        }
                        "is_error" | "loadSession" if value.is_boolean() => Some(value.clone()),
                        _ => None,
                    };
                    if let Some(known) = known {
                        out.insert(key.clone(), known);
                    }
                }
                Some(Value::Object(out))
            }
            Value::Array(values) => {
                let mut out = vec![];
                for element in values {
                    if *left == 0 {
                        return None;
                    }
                    if let Some(item) = self.body(element, depth + 1, left) {
                        out.push(item);
                    }
                }
                Some(Value::Array(out))
            }
            Value::String(_) => Some(Value::from("sample")),
            _ => None,
        }
    }
}

fn tag(field: &str, value: &str) -> bool {
    match field {
        "method" => matches!(
            value,
            "initialize"
                | "initialized"
                | "model/list"
                | "skills/list"
                | "mcpServer/status/list"
                | "thread/start"
                | "thread/resume"
                | "thread/fork"
                | "thread/revert"
                | "thread/started"
                | "thread/status/changed"
                | "thread/compact/start"
                | "thread/goal/set"
                | "thread/goal/get"
                | "thread/goal/clear"
                | "thread/goal/updated"
                | "thread/goal/cleared"
                | "turn/start"
                | "turn/started"
                | "turn/completed"
                | "turn/steer"
                | "turn/interrupt"
                | "serverRequest/resolved"
                | "review/start"
                | "item/started"
                | "item/completed"
                | "item/agentMessage/delta"
                | "item/reasoning/textDelta"
                | "item/reasoning/summaryTextDelta"
                | "item/commandExecution/outputDelta"
                | "item/commandExecution/requestApproval"
                | "item/fileChange/requestApproval"
                | "item/tool/requestUserInput"
                | "session/new"
                | "session/resume"
                | "session/fork"
                | "session/load"
                | "session/prompt"
                | "session/update"
                | "session/request_permission"
                | "session/cancel"
                | "session/set_mode"
                | "session/set_config_option"
                | "error"
        ),
        "type" => matches!(
            value,
            "user"
                | "assistant"
                | "system"
                | "stream_event"
                | "result"
                | "control_request"
                | "control_response"
                | "message_start"
                | "message_stop"
                | "message_delta"
                | "content_block_start"
                | "content_block_delta"
                | "content_block_stop"
                | "text"
                | "text_delta"
                | "thinking"
                | "thinking_delta"
                | "tool_use"
                | "tool_result"
                | "userMessage"
                | "agentMessage"
                | "reasoning"
                | "commandExecution"
                | "fileChange"
                | "mcpToolCall"
                | "plan"
                | "reviewMode"
                | "enteredReviewMode"
                | "exitedReviewMode"
                | "contextCompaction"
        ),
        "subtype" => matches!(
            value,
            "init"
                | "initialize"
                | "success"
                | "error"
                | "interrupt"
                | "can_use_tool"
                | "set_model"
                | "set_permission_mode"
                | "compact_boundary"
                | "task_started"
                | "task_notification"
        ),
        "terminal_reason" => matches!(value, "completed" | "aborted_streaming"),
        "status" => matches!(
            value,
            "completed"
                | "failed"
                | "interrupted"
                | "inProgress"
                | "in_progress"
                | "pending"
                | "running"
                | "cancelled"
                | "declined"
        ),
        "role" => matches!(value, "user" | "assistant"),
        "sessionUpdate" => matches!(
            value,
            "agent_message_chunk"
                | "agent_thought_chunk"
                | "user_message_chunk"
                | "tool_call"
                | "tool_call_update"
                | "plan"
                | "available_commands_update"
                | "current_mode_update"
                | "session_info_update"
        ),
        "stopReason" => matches!(
            value,
            "end_turn" | "cancelled" | "max_tokens" | "max_turn_requests" | "refusal"
        ),
        "name" => matches!(
            value,
            "Bash"
                | "Read"
                | "Write"
                | "Edit"
                | "Grep"
                | "Glob"
                | "Task"
                | "TodoWrite"
                | "AskUserQuestion"
        ),
        _ => false,
    }
}
