//! Parse only the accounting fields, never reply bodies or tool arguments.
//! Claude reports disjoint categories. Codex input includes cached reads
//! and writes and its output already includes reasoning.
use crate::Agent;
use serde::Deserialize;
use talk::usage::Parts;

#[derive(Debug, PartialEq)]
pub enum Spent<'a> {
    /// A response may be written again for each block or copied with a fork.
    Message {
        id: &'a str,
        at: &'a str,
        model: &'a str,
        tokens: u64,
        parts: Parts,
        usd_nanos: Option<u64>,
    },
    /// Codex snapshots apply to the model selected for the current turn.
    Context { model: &'a str },
    InAll {
        at: &'a str,
        tokens: u64,
        parts: Option<Parts>,
    },
}

impl Agent {
    /// A line without one of these markers cannot affect usage.
    pub fn spent_marks(self) -> &'static [&'static [u8]] {
        match self {
            Agent::Acp(_) => &[],
            Agent::Claude => &[b"\"usage\""],
            Agent::Codex => &[
                b"\"token_count\"",
                b"\"turn_context\"",
                b"\"token_usage_record\"",
            ],
        }
    }

    pub fn spent(self, line: &[u8]) -> Option<Spent<'_>> {
        match self {
            Agent::Claude => {
                let line: ClaudeLine = serde_json::from_slice(line).ok()?;
                if line.r#type != "assistant" || line.message.id.is_empty() {
                    return None;
                }
                let u = line.message.usage;
                let parts = Parts {
                    input: u.input_tokens.unwrap_or_default(),
                    output: u.output_tokens.unwrap_or_default(),
                    read: u.cache_read_input_tokens.unwrap_or_default(),
                    write: u.cache_creation_input_tokens.unwrap_or_default(),
                };
                // A session-wide result is never a per-message charge.
                let usd_nanos = line.cost.and_then(|charge| {
                    let n = charge.as_f64()? * 1_000_000_000.;
                    (n.is_finite() && (0.0..u64::MAX as f64).contains(&n)).then(|| n.round() as u64)
                });
                Some(Spent::Message {
                    id: line.message.id,
                    at: line.timestamp,
                    model: line.message.model.unwrap_or_default(),
                    tokens: parts.total(),
                    parts,
                    usd_nanos,
                })
            }
            Agent::Acp(_) => None,
            Agent::Codex => {
                let line: CodexLine = serde_json::from_slice(line).ok()?;
                let p = line.payload;
                match line.r#type {
                    "turn_context" => Some(Spent::Context {
                        model: p.model.unwrap_or_default(),
                    }),
                    "token_usage_record" => {
                        let usage = p.usage?;
                        Some(Spent::Message {
                            id: p.response_id.filter(|id| !id.is_empty())?,
                            at: line.timestamp?,
                            model: p.model.unwrap_or_default(),
                            tokens: usage.total_tokens,
                            parts: usage.parts().unwrap_or_default(),
                            usd_nanos: None,
                        })
                    }
                    "event_msg" if p.r#type == Some("token_count") => {
                        let total = p.info?.total_token_usage;
                        Some(Spent::InAll {
                            at: line.timestamp?,
                            tokens: total.total_tokens,
                            parts: total.parts(),
                        })
                    }
                    _ => None,
                }
            }
        }
    }
}

#[derive(Deserialize)]
struct ClaudeLine<'a> {
    r#type: &'a str,
    timestamp: &'a str,
    #[serde(borrow)]
    message: ClaudeMessage<'a>,
    #[serde(rename = "costUSD")]
    cost: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct ClaudeMessage<'a> {
    id: &'a str,
    model: Option<&'a str>,
    usage: Usage,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct CodexLine<'a> {
    r#type: &'a str,
    timestamp: Option<&'a str>,
    #[serde(borrow)]
    payload: CodexPayload<'a>,
}

#[derive(Deserialize)]
struct CodexPayload<'a> {
    r#type: Option<&'a str>,
    model: Option<&'a str>,
    response_id: Option<&'a str>,
    usage: Option<CodexTotal>,
    info: Option<CodexInfo>,
}

#[derive(Deserialize)]
struct CodexInfo {
    total_token_usage: CodexTotal,
}

#[derive(Deserialize)]
struct CodexTotal {
    total_tokens: u64,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cached_input_tokens: Option<u64>,
    cache_write_input_tokens: Option<u64>,
}

impl CodexTotal {
    fn parts(&self) -> Option<Parts> {
        let read = self.cached_input_tokens.unwrap_or_default();
        let write = self.cache_write_input_tokens.unwrap_or_default();
        let parts = Parts {
            input: self.input_tokens?.checked_sub(read)?.checked_sub(write)?,
            output: self.output_tokens?,
            read,
            write,
        };
        (parts.total() <= self.total_tokens).then_some(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codex_excludes_cached_input_and_does_not_count_reasoning_twice() {
        let line=br#"{"type":"token_usage_record","timestamp":"today","payload":{"response_id":"reply","model":"small","usage":{"input_tokens":100,"cached_input_tokens":50,"cache_write_input_tokens":10,"output_tokens":30,"reasoning_output_tokens":18,"total_tokens":130}}}"#;
        assert_eq!(
            Agent::Codex.spent(line),
            Some(Spent::Message {
                id: "reply",
                model: "small",
                at: "today",
                tokens: 130,
                usd_nanos: None,
                parts: Parts {
                    input: 40,
                    read: 50,
                    write: 10,
                    output: 30
                },
            })
        );
        let line=br#"{"type":"event_msg","timestamp":"t","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":8,"cached_input_tokens":23,"output_tokens":1,"total_tokens":9}}}}"#;
        assert_eq!(
            Agent::Codex.spent(line),
            Some(Spent::InAll {
                at: "t",
                tokens: 9,
                parts: None
            })
        );
    }

    #[test]
    fn only_a_nonnegative_per_message_amount_is_a_charge() {
        for (price, usd_nanos) in [
            ("null", None),
            ("-1", None),
            (r#""0.004""#, None),
            ("0", Some(0)),
            ("0.004", Some(4_000_000)),
        ] {
            let record = format!(
                r#"{{"type":"assistant","timestamp":"today","costUSD":{price},"message":{{"id":"id","model":"shop","usage":{{"cache_creation_input_tokens":2,"output_tokens":7}}}}}}"#
            );
            assert_eq!(
                Agent::Claude.spent(record.as_bytes()),
                Some(Spent::Message {
                    id: "id",
                    model: "shop",
                    at: "today",
                    tokens: 9,
                    usd_nanos,
                    parts: Parts {
                        write: 2,
                        output: 7,
                        ..Parts::default()
                    },
                })
            );
        }
    }
}
