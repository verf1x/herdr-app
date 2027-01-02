//! Explicit test-only controls. No model or external provider is contacted.
use super::*;

impl Codex {
    pub(super) fn goal(&mut self, line: &Value) {
        let params = &line["params"];
        assert_eq!(params["threadId"], self.thread);
        let method = line["method"].as_str().unwrap();
        add(&home().join("goal-calls"), method);
        let result = |v: Value| out(json!({"id":line["id"],"result":v}));
        if home().join("disable-goals").is_file() {
            out(
                json!({"id":line["id"],"error":{"code":-32600,"message":"goals feature is disabled"}}),
            );
            return;
        }
        if method == "thread/goal/get" {
            result(json!({"goal":self.goal}));
            return;
        }
        assert_eq!(params["origin"], "user");
        assert!(params.get("approvalPolicy").is_none() && params.get("sandboxPolicy").is_none());
        if method == "thread/goal/clear" {
            self.goal = None;
            self.news("thread/goal/cleared", json!({}));
            result(json!({"cleared":true}));
            return;
        }
        let mut next = self.goal.clone().unwrap_or_else(|| {
            json!({
                "threadId":self.thread, "tokenBudget":null, "tokensUsed":0, "timeUsedSeconds":0,
                "createdAt":500, "updatedAt":501
            })
        });
        for key in ["objective", "status", "tokenBudget"] {
            if let Some(value) = params.get(key) {
                next[key] = value.clone();
            }
        }
        let hold = home().join("hold-goal");
        for _ in 0..1_000 {
            if !hold.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.goal = Some(next);
        self.news("thread/goal/updated", json!({"goal":self.goal}));
        result(json!({"goal":self.goal}));
    }
}
