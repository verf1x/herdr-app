//! Claude working context. Based on herdr-kit src/claude.rs at
//! 5c824a7a03bafb54c3c951a084a7e5d4695fcb77 (MIT, THIRD-PARTY-NOTICES).
//! The bridge is replayed from its ordered pipe. Only a recorded write
//! advances a query. Replies never block a message or change its status.
use super::*;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Meter {
    summary: bool,
    measured: bool,
    serial: u64,
    pending: Option<Query>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Query {
    id: String,
    fallback: Option<u64>,
    sent: bool,
}

impl Meter {
    pub fn init(&mut self, version: &str) {
        self.cancel();
        self.summary = supports_summary(version);
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }

    pub fn clear(&mut self, out: &mut Heard) {
        self.cancel();
        self.measured = false;
        out.tell(Event::ResetModel);
    }

    pub fn observed(&mut self, used: u64, out: &mut Heard) {
        if used > 0 {
            self.cancel();
            self.measured = true;
            out.tell(Event::Context { used, window: None });
        }
    }

    pub fn finish(&mut self, model: Option<&str>, usage: &Value, out: &mut Heard) {
        if !self.measured {
            return;
        }
        let own = match model {
            Some(id) => usage
                .get(id)
                .or_else(|| usage.get(id.trim_end_matches("[1m]"))),
            None => usage
                .as_object()
                .filter(|all| all.len() == 1)
                .and_then(|all| all.values().next()),
        };
        let fallback = own.and_then(|m| positive(&m["contextWindow"]));
        if self.summary {
            self.serial += 1;
            self.pending = Some(Query {
                id: format!("context-{}", self.serial),
                fallback,
                sent: false,
            });
        } else if fallback.is_some() {
            out.tell(Event::Context {
                used: 0,
                window: fallback,
            });
        }
    }

    pub fn request(&self) -> Option<Value> {
        let q = self.pending.as_ref().filter(|q| !q.sent)?;
        Some(json!({
            "type": "control_request", "request_id": q.id,
            "request": {"subtype": "get_context_usage", "detail": "summary"}
        }))
    }

    pub fn wrote(&mut self, id: &str) {
        if let Some(q) = self.pending.as_mut().filter(|q| q.id == id) {
            q.sent = true;
        }
    }

    pub fn replied(&mut self, id: &str, response: &Value, out: &mut Heard) -> bool {
        if !self.pending.as_ref().is_some_and(|q| q.sent && q.id == id) {
            return false;
        }
        let fallback = self.pending.take().and_then(|q| q.fallback);
        let data = if response["subtype"] == "error" || response["error"].is_string() {
            &Value::Null
        } else {
            &response["response"]
        };
        let window = ["autoWindowAhead", "rawMaxTokens", "maxTokens"]
            .into_iter()
            .find_map(|key| positive(&data[key]))
            .or(fallback);
        if window.is_some() {
            out.tell(Event::Context {
                used: positive(&data["totalTokens"]).unwrap_or(0),
                window,
            });
        }
        true
    }
}

fn positive(v: &Value) -> Option<u64> {
    v.as_u64().filter(|n| *n != 0)
}

/// Older programs can ignore the detail field and start a token-counting
/// API request. An absent, partial or unrecognised version stays local.
fn supports_summary(version: &str) -> bool {
    let v = version.split_ascii_whitespace().next().unwrap_or("");
    let v = v.strip_prefix('v').unwrap_or(v);
    let release = v.split_once('+').map_or(v, |(core, _)| core);
    let mut parts = release.split('.');
    let mut n = [0; 3];
    for component in &mut n {
        let Some(value) = parts.next().and_then(|s| s.parse::<u32>().ok()) else {
            return false;
        };
        *component = value;
    }
    parts.next().is_none() && n >= [2, 1, 257]
}
