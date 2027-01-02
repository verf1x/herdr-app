//! What is left of a plan and what was used of it: asked of the agents' own
//! programs and read from what they write down. No key is read here.

use crate::{Agent, Program, list, text};
use serde_json::{Value, json};
use std::path::PathBuf;
use talk::{Limit, Stretch, Time};

const ID: &str = "limits";

/// How a program is asked for the limits, apart from any conversation.
pub struct Asks {
    pub program: Program,
    /// All it is told, in this order.
    pub lines: Vec<Value>,
}

mod usage;
pub use usage::Spent;

/// Where Codex keeps what is its own.
pub(crate) fn codex_folder() -> Option<PathBuf> {
    if let Some(home) = crate::LINUX_HOME.get() {
        return Some(home.join(".codex"));
    }
    let own = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    match own("CODEX_HOME") {
        Some(own) => Some(own.into()),
        None => Some(PathBuf::from(own("HOME")?).join(".codex")),
    }
}

impl Agent {
    pub fn asks_limits(self) -> Asks {
        let (args, lines) = match self {
            Agent::Acp(_) => ("", vec![]),
            Agent::Claude => (
                "-p --safe-mode --no-session-persistence --input-format stream-json --output-format stream-json --verbose",
                vec![
                    json!({"type": "control_request", "request_id": ID, "request": {"subtype": "get_usage", "skip_behaviors": true}}),
                ],
            ),
            Agent::Codex => {
                let me = json!({"name": "herdr-native", "title": "Herdr Native", "version": env!("CARGO_PKG_VERSION")});
                (
                    "app-server",
                    vec![
                        json!({"id": "hello", "method": "initialize", "params": {"clientInfo": me}}),
                        json!({"method": "initialized"}),
                        json!({"id": ID, "method": "account/rateLimits/read", "params": {}}),
                    ],
                )
            }
        };
        let program = Program {
            name: self.id().into(),
            args: args.split(' ').map(str::to_owned).collect(),
            env: vec![],
        };
        Asks { program, lines }
    }

    /// None: the line is about something else.
    pub fn limits(self, line: &Value) -> Option<Result<Vec<Limit>, String>> {
        match self {
            Agent::Claude => {
                let response = &line["response"];
                if line["type"] != "control_response" || response["request_id"] != ID {
                    return None;
                }
                Some(match text(response, "subtype") {
                    "error" => Err(text(response, "error").to_owned()),
                    _ => Ok(of_claude(&response["response"]["rate_limits"])),
                })
            }
            Agent::Codex if line["id"] == ID => Some(match line.get("error") {
                Some(error) => Err(text(error, "message").to_owned()),
                None => Ok(of_codex(&line["result"])),
            }),
            Agent::Codex | Agent::Acp(_) => None,
        }
    }

    /// Where its conversations are written down, also those of other programs.
    pub fn records(self) -> Option<PathBuf> {
        Some(match self {
            Agent::Claude => crate::claude::folder()?.join("projects"),
            Agent::Codex => codex_folder()?.join("sessions"),
            Agent::Acp(_) => return None,
        })
    }
}

fn time(v: &Value) -> Option<Time> {
    let at = if let Some(seconds) = v.as_i64() {
        jiff::Timestamp::from_second(seconds).ok()?
    } else {
        v.as_str()?.parse().ok()?
    };
    u64::try_from(at.as_millisecond()).ok()
}

fn of_claude(limits: &Value) -> Vec<Limit> {
    let all = limits["limits"].as_array().filter(|l| !l.is_empty());
    let Some(all) = all else {
        // Of versions before the list.
        let old = [
            ("five_hour", Stretch::Hours(5)),
            ("seven_day", Stretch::Week),
        ];
        let old = old.into_iter().filter_map(|(key, span)| {
            Some(Limit {
                span,
                used: limits[key]["utilization"].as_f64()?,
                resets: time(&limits[key]["resets_at"]),
                ..Limit::default()
            })
        });
        return old.collect();
    };
    let limit = |l: &Value| {
        let scope = &l["scope"];
        let model = scope["model"]["display_name"].as_str();
        let model = model.or(scope["surface"].as_str()).map(str::to_owned);
        let kind = l["kind"].as_str()?;
        let span = match kind {
            _ if kind.starts_with("session") => Stretch::Hours(5),
            _ if kind.starts_with("weekly") => Stretch::Week,
            _ => Stretch::Unknown,
        };
        let known = matches!(kind, "session" | "weekly_all");
        Some(Limit {
            span,
            vague: !known && model.is_none(),
            model: model.filter(|_| !known),
            used: l["percent"].as_f64()?,
            resets: time(&l["resets_at"]),
        })
    };
    all.iter().filter_map(limit).collect()
}

fn of_codex(limits: &Value) -> Vec<Limit> {
    let one = json!({"codex": limits["rateLimits"]});
    let all = limits["rateLimitsByLimitId"].as_object();
    let all = all.filter(|m| !m.is_empty()).or(one.as_object());
    let mut out = vec![];
    for (id, limit) in all.into_iter().flatten() {
        let name = limit["limitName"].as_str().unwrap_or(id);
        let model = (id != "codex").then(|| name.to_owned());
        let windows = json!([limit["primary"], limit["secondary"]]);
        out.extend(list(&windows).filter_map(|w| {
            Some(Limit {
                span: match w["windowDurationMins"].as_u64() {
                    Some(10_000..) => Stretch::Week,
                    Some(m @ 1440..) => Stretch::Days(m / 1440),
                    Some(m) => Stretch::Hours(m.div_ceil(60)),
                    None => Stretch::Unknown,
                },
                model: model.clone(),
                used: w["usedPercent"].as_f64()?,
                resets: time(&w["resetsAt"]),
                vague: false,
            })
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(span: Stretch, model: Option<&str>, used: f64, resets: Option<Time>) -> Limit {
        Limit {
            span,
            model: model.map(str::to_owned),
            used,
            resets,
            vague: false,
        }
    }

    #[test]
    fn the_limits_of_claude_in_both_of_their_shapes() {
        let told = |limits: Value| {
            let line = json!({"type": "control_response", "response": {"subtype": "success", "request_id": "limits", "response": {"rate_limits": limits}}});
            Agent::Claude.limits(&line).unwrap().unwrap()
        };
        let new = told(json!({"limits": [
            {"kind": "session", "percent": 15, "resets_at": "2026-01-01T00:00:01Z"},
            {"kind": "weekly_scoped", "percent": 3, "scope": {"model": {"display_name": "Fable"}}},
            {"kind": "odd", "percent": 1},
        ]}));
        let first = limit(Stretch::Hours(5), None, 15., Some(1_767_225_601_000));
        assert_eq!(new[0], first);
        assert_eq!(new[1], limit(Stretch::Week, Some("Fable"), 3., None));
        assert!(new[2].vague);
        let old = told(json!({"five_hour": {"utilization": 7.5}, "seven_day": null}));
        assert_eq!(old, [limit(Stretch::Hours(5), None, 7.5, None)]);
        let line = json!({"type": "control_response", "response": {"subtype": "error", "request_id": "limits", "error": "no"}});
        assert_eq!(Agent::Claude.limits(&line), Some(Err("no".into())));
        assert_eq!(Agent::Claude.limits(&json!({"type": "system"})), None);
    }

    #[test]
    fn the_limits_of_codex_by_their_length_and_model() {
        let told = |result: Value| {
            let line = json!({"id": "limits", "result": result});
            Agent::Codex.limits(&line).unwrap().unwrap()
        };
        let one = told(
            json!({"rateLimits": {"primary": {"usedPercent": 7, "windowDurationMins": 10080, "resetsAt": 5}, "secondary": null}}),
        );
        assert_eq!(one, [limit(Stretch::Week, None, 7., Some(5_000))]);
        let overflow =
            told(json!({"rateLimits":{"primary":{"usedPercent":1,"resetsAt":i64::MAX}}}));
        assert_eq!(overflow[0].resets, None);
        let many = told(json!({"rateLimits": {}, "rateLimitsByLimitId": {
            "codex": {"primary": {"usedPercent": 1, "windowDurationMins": 300}, "secondary": {"usedPercent": 2, "windowDurationMins": 2880}},
            "spark": {"limitName": "Spark", "primary": {"usedPercent": 3}},
        }}));
        assert_eq!(
            many,
            [
                limit(Stretch::Hours(5), None, 1., None),
                limit(Stretch::Days(2), None, 2., None),
                limit(Stretch::Unknown, Some("Spark"), 3., None),
            ]
        );
        let failed = json!({"id": "limits", "error": {"message": "not logged in"}});
        assert_eq!(
            Agent::Codex.limits(&failed),
            Some(Err("not logged in".into()))
        );
    }

    #[test]
    fn a_record_tells_what_was_used() {
        let line = br#"{"type":"assistant","timestamp":"2026-01-02T00:00:00.5Z","extra":[1],"message":{"id":"m","content":[{"text":"\"usage\""}],"usage":{"input_tokens":3,"output_tokens":5,"cache_read_input_tokens":9,"server":{}}}}"#;
        let spent = Spent::Message {
            id: "m",
            at: "2026-01-02T00:00:00.5Z",
            tokens: 17,
            model: "",
            parts: talk::usage::Parts {
                input: 3,
                output: 5,
                read: 9,
                write: 0,
            },
            usd_nanos: None,
        };
        assert_eq!(Agent::Claude.spent(line), Some(spent));
        let user = br#"{"type":"user","timestamp":"t","message":{"id":"m","usage":{}}}"#;
        assert_eq!(Agent::Claude.spent(user), None);
        assert_eq!(Agent::Claude.spent(b"{\"usage\""), None);
        let line = br#"{"type":"event_msg","timestamp":"t","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1,"total_tokens":70}}}}"#;
        assert_eq!(
            Agent::Codex.spent(line),
            Some(Spent::InAll {
                at: "t",
                tokens: 70,
                parts: None,
            })
        );
        // It tells the limits this way, too.
        let limits =
            br#"{"type":"event_msg","timestamp":"t","payload":{"type":"token_count","info":null}}"#;
        assert_eq!(Agent::Codex.spent(limits), None);
    }
}
