//! One accounting pass per file. A model name is the only additional
//! user-facing string. Never send response IDs, paths or prompts.
use super::*;
use std::sync::Arc;
use talk::usage::{Day, Parts, Series};

/// Bound both the popover and the message size on untrusted records.
const MODELS: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub used: Vec<(String, Vec<u64>)>,
    pub models: Vec<Series>,
}

#[derive(Default)]
pub(super) struct Bucket {
    by_model: BTreeMap<Arc<str>, Vec<Day>>,
    days: usize,
}

impl Bucket {
    fn new(days: usize) -> Self {
        Self {
            days,
            ..Self::default()
        }
    }

    fn key(&mut self, model: &str) -> Arc<str> {
        let id = if model.len() <= 128
            && model
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && !model.contains("..")
            && !model.contains("//")
            && model
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_:./+@".contains(&c))
        {
            model
        } else {
            ""
        };
        if let Some((key, _)) = self.by_model.get_key_value(id) {
            return key.clone();
        }
        let name = if self.by_model.len() >= MODELS {
            ""
        } else {
            id
        };
        let key: Arc<str> = name.into();
        self.by_model
            .entry(key.clone())
            .or_insert_with(|| vec![Day::default(); self.days]);
        key
    }

    fn put(&mut self, record: Reading) {
        let key = self.key(&record.model);
        let days = self.by_model.get_mut(&key).expect("model is interned");
        days[record.day].record(record.tokens, record.parts, record.usd);
    }

    fn merge(&mut self, other: Self) {
        for (model, days) in other.by_model {
            if days.iter().all(|d| *d == Day::default()) {
                continue;
            }
            let key = self.key(&model);
            let target = self.by_model.get_mut(&key).expect("model is interned");
            for (here, day) in target.iter_mut().zip(days) {
                here.add(day);
            }
        }
    }

    pub(super) fn totals(&self) -> Vec<u64> {
        let mut totals = vec![0u64; self.days];
        for days in self.by_model.values() {
            for (total, day) in totals.iter_mut().zip(days) {
                *total = total.saturating_add(day.tokens);
            }
        }
        totals
    }
}

impl Totals {
    pub(super) fn push(&mut self, agent: Agent, bucket: Option<Bucket>) {
        let name = agent.id().to_owned();
        self.used.push((
            name.clone(),
            bucket.as_ref().map(Bucket::totals).unwrap_or_default(),
        ));
        if let Some(bucket) = bucket {
            let mut rows = bucket
                .by_model
                .into_iter()
                .filter(|(_, days)| days.iter().any(|d| d.tokens != 0 || d.usd_nanos.is_some()))
                .map(|(model, days)| Series {
                    agent: name.clone(),
                    model: model.to_string(),
                    days,
                })
                .collect::<Vec<_>>();
            rows.sort_by_cached_key(|row| {
                std::cmp::Reverse(row.days.iter().map(|d| u128::from(d.tokens)).sum::<u128>())
            });
            self.models.extend(rows);
        }
    }
}

struct Reading {
    model: Arc<str>,
    day: usize,
    tokens: u64,
    parts: Parts,
    usd: Option<u64>,
}

type Messages = HashMap<u64, Reading>;

/// Blocks of the same reply, or a copy in another chat, are not new
/// spending. Keep the most complete observation on the first day.
fn add(all: &mut Messages, id: u64, mut entry: Reading) {
    use std::collections::hash_map::Entry;
    match all.entry(id) {
        Entry::Vacant(slot) => {
            slot.insert(entry);
        }
        Entry::Occupied(mut slot) => {
            let old = slot.get_mut();
            let first = entry.day.min(old.day);
            let score = |r: &Reading| (r.tokens, r.usd, !r.model.is_empty(), r.parts.total());
            if score(&entry) > score(old) {
                std::mem::swap(old, &mut entry);
            }
            old.day = first;
        }
    }
}

pub(super) fn counted(agent: Agent, folder: &Path, days: &[Time]) -> Bucket {
    // ISO prefixes avoid parsing the timestamp on every accounting line.
    let marks: Vec<_> = days.iter().map(|d| mark(*d)).collect();
    let files = touched_since(folder, days.first().copied().unwrap_or(0));
    let n = days.len().saturating_sub(1);
    let (next, all) = (AtomicUsize::new(0), Mutex::new(Messages::new()));
    let hand = || {
        let (mut mine, mut bucket) = (Messages::new(), Bucket::new(n));
        let finders = agent
            .spent_marks()
            .iter()
            .map(Finder::new)
            .collect::<Vec<_>>();
        while let Some(file) = files.get(next.fetch_add(1, Relaxed)) {
            read(agent, file, &marks, &finders, &mut mine, &mut bucket);
        }
        let mut all = all.lock().expect("no hand fails");
        for (id, event) in mine {
            add(&mut all, id, event);
        }
        bucket
    };
    let mut result = Bucket::new(n);
    thread::scope(|scope| {
        let hands: Vec<_> = (0..HANDS.min(files.len()))
            .map(|_| scope.spawn(hand))
            .collect();
        for part in hands.into_iter().filter_map(|h| h.join().ok()) {
            result.merge(part);
        }
    });
    for message in all.into_inner().expect("no hand fails").into_values() {
        result.put(message);
    }
    result
}

fn read(
    agent: Agent,
    file: &Path,
    marks: &[String],
    finders: &[Finder<'_>],
    messages: &mut Messages,
    sums: &mut Bucket,
) {
    let Ok(file) = File::open(file) else { return };
    let mut lines = BufReader::with_capacity(64 << 10, file);
    let mut line = vec![];
    let mut context = String::new();
    let mut identified = false;
    let (mut before, mut split) = (0, Some(Parts::default()));
    let day = |at: &str| {
        let at = at.get(..19)?;
        let day = marks.partition_point(|m| m.as_str() <= at).checked_sub(1)?;
        (day + 1 < marks.len()).then_some(day)
    };
    loop {
        if !matches!(
            agents::record_line(&mut lines, u64::MAX, &mut line, finders),
            Ok(1..)
        ) {
            return;
        }
        if !finders.iter().any(|finder| finder.find(&line).is_some()) {
            continue;
        }
        match agent.spent(&line) {
            Some(Spent::Context { model }) => {
                context.clear();
                if model.len() <= 128 {
                    context.push_str(model);
                }
            }
            Some(Spent::Message {
                id,
                at,
                model,
                tokens,
                parts,
                usd_nanos,
            }) => {
                // Recent Codex rollouts include a response ledger. Its
                // mirrored thread-wide snapshots must not be added again.
                identified = true;
                if let Some(day) = day(at) {
                    let mut name = DefaultHasher::new();
                    id.hash(&mut name);
                    let model = sums.key(if model.is_empty() { &context } else { model });
                    add(
                        messages,
                        name.finish(),
                        Reading {
                            model,
                            day,
                            tokens,
                            parts,
                            usd: usd_nanos,
                        },
                    );
                }
            }
            Some(Spent::InAll { at, tokens, parts }) if !identified => {
                let more = tokens.saturating_sub(before);
                let by_kind = parts
                    .zip(split)
                    .and_then(|(latest, previous)| latest.since(previous))
                    .unwrap_or_default();
                (before, split) = (tokens, parts);
                if more > 0
                    && let Some(day) = day(at)
                {
                    let model = sums.key(&context);
                    sums.put(Reading {
                        day,
                        model,
                        tokens: more,
                        parts: by_kind,
                        usd: None,
                    });
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn usage(agent: Agent, a: Vec<Value>, b: Vec<Value>) -> Totals {
        let root = tempfile::tempdir().unwrap();
        for (name, lines) in [("shop", a), ("site", b)] {
            let text = lines
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            std::fs::write(root.path().join(format!("{name}.jsonl")), text).unwrap();
        }
        let days = [
            "2026-01-02T00:00:00Z",
            "2026-01-03T00:00:00Z",
            "2026-01-04T00:00:00Z",
        ]
        .map(|at| at.parse::<jiff::Timestamp>().unwrap().as_millisecond() as Time);
        let mut totals = Totals::default();
        totals.push(agent, Some(counted(agent, root.path(), &days)));
        totals
    }

    fn days<'a>(totals: &'a Totals, model: &str) -> &'a [Day] {
        &totals
            .models
            .iter()
            .find(|r| r.model == model)
            .unwrap()
            .days
    }

    #[test]
    fn claude_copies_charge_once_on_the_first_day_and_do_not_price_the_same_tokens_twice() {
        let reply = |id: &str, day: u8, model: &str, n: u64, cost: Option<f64>| {
            json!({
                "type":"assistant","timestamp":format!("2026-01-0{day}T14:00:00Z"),"costUSD":cost,
                "message":{"id":id,"model":model,"usage":{"input_tokens":n,"output_tokens":10,"cache_read_input_tokens":3}}
            })
        };
        let paid = reply("x", 3, "small", 70, Some(0.13));
        let data = usage(
            Agent::Claude,
            vec![
                reply("x", 2, "small", 2, None),
                paid.clone(),
                reply("y", 2, "large", 4, None),
            ],
            vec![
                paid,
                reply("z", 3, "small", 7, None),
                reply("other", 3, "", 1, None),
            ],
        );
        assert_eq!(data.used[0].1, [100, 34]);
        let small = days(&data, "small");
        assert_eq!(
            small[0],
            Day {
                tokens: 83,
                covered: 83,
                usd_nanos: Some(130_000_000),
                ..Day::default()
            }
        );
        assert_eq!(
            small[1].unpriced,
            Parts {
                input: 7,
                output: 10,
                read: 3,
                write: 0
            }
        );
        assert_eq!(days(&data, "")[1].tokens, 14);
        assert_eq!(days(&data, "large")[0].tokens, 17);
    }

    #[test]
    fn codex_cumulative_snapshots_cross_days_and_models_and_reset_per_file() {
        let usage = |day: u8, n: u64| {
            json!({
                "type":"event_msg","timestamp":format!("2026-01-0{day}T14:00:00Z"),
                "payload":{"type":"token_count","info":{"total_token_usage":{
                    "input_tokens":n*6,"cached_input_tokens":n*2,"output_tokens":n*4,"total_tokens":n*10
                }}}
            })
        };
        let context = |model: &str| json!({"type":"turn_context","payload":{"model":model}});
        let data = self::usage(
            Agent::Codex,
            vec![
                context("shop"),
                usage(1, 13),
                usage(2, 20),
                context("site"),
                usage(2, 20),
                usage(3, 22),
                usage(3, 1),
                usage(3, 2),
            ],
            vec![usage(2, 1), context("shop"), usage(3, 6)],
        );
        assert_eq!(data.used[0].1, [80, 80]);
        assert_eq!(days(&data, "shop")[0].tokens, 70);
        assert_eq!(days(&data, "shop")[1].tokens, 50);
        assert_eq!(
            days(&data, "site")[1].unpriced,
            Parts {
                input: 12,
                output: 12,
                read: 6,
                write: 0
            }
        );
        assert_eq!(days(&data, "")[0].tokens, 10);
    }

    #[test]
    fn identified_codex_responses_override_the_context_model_and_exclude_mirrored_snapshots() {
        let reply = json!({"type":"token_usage_record","timestamp":"2026-01-02T12:00:00Z",
            "payload":{"response_id":"reply","model":"small","usage":{"input_tokens":11,"output_tokens":6,"total_tokens":17}}});
        let mirrored = json!({"type":"event_msg","timestamp":"2026-01-02T12:00:00Z",
            "payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":17}}}});
        let data = usage(
            Agent::Codex,
            vec![
                json!({"type":"turn_context","payload":{"model":"large"}}),
                reply.clone(),
                mirrored,
            ],
            vec![reply],
        );
        assert_eq!(data.used[0].1, [17, 0]);
        assert_eq!(data.models.len(), 1);
        assert_eq!(days(&data, "small")[0].unpriced.input, 11);
    }

    #[test]
    fn model_labels_are_bounded_and_unknown_models_do_not_lose_usage() {
        let mut bucket = Bucket::new(1);
        for id in (1..=90)
            .map(|i| format!("agent-{i}"))
            .chain(["multi\nline".into(), "/home/shop/record".into()])
        {
            let model = bucket.key(&id);
            bucket.put(Reading {
                day: 0,
                tokens: 1,
                parts: Parts::default(),
                model,
                usd: None,
            });
        }
        assert_eq!(bucket.totals(), [92]);
        assert!(bucket.by_model.len() <= MODELS + 1);
        assert!(bucket.by_model.contains_key(""));
    }
}
