//! Server replies are private to a WebSocket. Some notifications, including
//! thread/started, are sent to every connection. Only an opening reply or a
//! spawn item already belonging to this chat can establish ownership.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Route {
    opening: Option<Value>,
    root: Option<String>,
    children: BTreeSet<String>,
    running: BTreeMap<String, String>,
    cleaned: bool,
    leaving: Option<Value>,
    left: bool,
}

impl Route {
    fn ours(&self, id: &str) -> bool {
        self.root.as_deref() == Some(id) || self.children.contains(id)
    }

    pub(super) fn wrote(&mut self, line: &Value) {
        match line["method"].as_str() {
            Some("thread/start" | "thread/resume" | "thread/fork") => {
                self.opening = line.get("id").cloned();
            }
            Some("thread/backgroundTerminals/clean") => self.cleaned = true,
            Some("thread/unsubscribe") => self.leaving = line.get("id").cloned(),
            Some("turn/interrupt") => {
                if let Some(thread) = line["params"]["threadId"].as_str()
                    && self.running.get(thread).map(String::as_str)
                        == line["params"]["turnId"].as_str()
                {
                    self.running.remove(thread);
                }
            }
            _ => (),
        }
    }

    pub(super) fn accepts(&mut self, line: &Value) -> bool {
        let Some(method) = line["method"].as_str() else {
            if self.leaving.is_some() && self.leaving.as_ref() == line.get("id") {
                self.left = true;
            }
            if self.opening.is_some() && self.opening.as_ref() == line.get("id") {
                self.opening = None;
                if let Some(id) = line["result"]["thread"]["id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                {
                    self.root = Some(id.into());
                    self.children.clear();
                    self.running.clear();
                }
            }
            return line.get("id").is_some();
        };
        let params = &line["params"];
        let Some(id) = params["threadId"].as_str() else {
            return line.get("id").is_none()
                && matches!(
                    method,
                    "account/rateLimits/updated" | "mcpServer/startupStatus/updated"
                );
        };
        if !self.ours(id) {
            return false;
        }
        match method {
            "item/started" | "item/completed" => {
                if let Some(child) =
                    agents::codex_child_in(&params["item"]).filter(|id| !id.is_empty())
                {
                    self.children.insert(child.into());
                }
            }
            "turn/started" => {
                if let Some(turn) = params["turn"]["id"].as_str() {
                    self.running.insert(id.into(), turn.into());
                }
            }
            "turn/completed"
                if self.running.get(id).map(String::as_str) == params["turn"]["id"].as_str() =>
            {
                self.running.remove(id);
            }
            _ => (),
        }
        true
    }

    pub(super) fn interrupts(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.running)
            .into_iter()
            .enumerate()
            .map(|(i, (thread, turn))| {
                json!({"id":format!("host-stop-{i}"),"method":"turn/interrupt",
                "params":{"threadId":thread,"turnId":turn}})
            })
            .collect()
    }

    // An ordinary close sends the bridge's own final calls. A forced
    // disconnect cannot kill the other conversations on the same server.
    pub(super) fn leave(&mut self) -> Vec<Value> {
        if self.leaving.is_some() {
            return vec![];
        }
        let mut lines = self.interrupts();
        let Some(root) = &self.root else {
            return lines;
        };
        if !self.cleaned {
            lines.push(json!({"id":"host-clean","method":"thread/backgroundTerminals/clean","params":{"threadId":root}}));
        }
        lines.push(
            json!({"id":"host-leave","method":"thread/unsubscribe","params":{"threadId":root}}),
        );
        lines
    }

    pub(super) fn awaiting_leave(&self) -> bool {
        self.leaving.is_some() && !self.left
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_reply_and_a_spawn_item_give_a_connection_its_threads() {
        let mut route = Route::default();
        route.wrote(&json!({"id":"open","method":"thread/start"}));
        let word = |id: &str| json!({"method":"item/agentMessage/delta","params":{"threadId":id,"delta":"x"}});
        assert!(
            !route.accepts(&json!({"method":"thread/started","params":{"thread":{"id":"site"}}}))
        );
        assert!(!route.accepts(&word("site")));
        assert!(route.accepts(&json!({"id":"list","result":{"thread":{"id":"site"}}})));
        assert!(!route.accepts(&word("site")));
        assert!(route.accepts(&json!({"id":"open","result":{"thread":{"id":"shop"}}})));
        assert!(route.accepts(&word("shop")));
        let spawn = |id: &str, child: &str| {
            json!({"method":"item/completed","params":{"threadId":id,
            "item":{"type":"collabAgentToolCall","tool":"spawnAgent","receiverThreadIds":[child]}}})
        };
        assert!(!route.accepts(&spawn("site", "wrong")));
        assert!(!route.accepts(&word("wrong")));
        assert!(route.accepts(&spawn("shop", "worker")));
        assert!(route.accepts(&spawn("worker", "helper")));
        assert!(route.accepts(&word("helper")));
        let request = |id: &str| json!({"id":27,"method":"item/commandExecution/requestApproval","params":{"threadId":id}});
        assert!(!route.accepts(&request("site")));
        assert!(route.accepts(&request("helper")));
        assert!(!route.accepts(
            &json!({"id":27,"method":"item/commandExecution/requestApproval","params":{}})
        ));
        assert!(!route.accepts(
            &json!({"method":"serverRequest/resolved","params":{"threadId":"site","requestId":27}})
        ));
    }

    #[test]
    fn an_interrupted_connection_only_stops_its_own_current_turns() {
        let mut route = Route {
            root: Some("shop".into()),
            ..Default::default()
        };
        for (id, turn) in [("shop", "now"), ("site", "other")] {
            route.accepts(
                &json!({"method":"turn/started","params":{"threadId":id,"turn":{"id":turn}}}),
            );
        }
        route.accepts(
            &json!({"method":"turn/completed","params":{"threadId":"shop","turn":{"id":"old"}}}),
        );
        let end = route.leave();
        assert_eq!(end.len(), 3);
        assert!(end.iter().all(|line| line["params"]["threadId"] == "shop"));
        assert_eq!(end[0]["params"]["turnId"], "now");
        route.wrote(&end[2]);
        assert!(route.leave().is_empty());
    }
}
