//! Only ordinal references to a signed-off file list are understood.
use serde::Deserialize;
use talk::Body;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    guide: String,
    steps: Vec<Step>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Step {
    pub file: usize,
    pub why: String,
}

pub(super) fn from_reply(rows: &feed::Rows, id: &str, n: usize) -> Option<Vec<Step>> {
    let tag = format!("\"guide\":\"{id}\"");
    let mut order = None;
    let mut bytes = 0;
    for i in (rows.start().max(rows.end().saturating_sub(1024))..rows.end()).rev() {
        match &rows.item(i)?.body {
            Body::User(s) => {
                if s.text.len() <= 65536 && s.text.contains(&tag) {
                    return order;
                }
                order = None;
            }
            Body::Text { .. } if order.is_none() => {
                // Feed moves the raw answer into its incremental parser.
                let text = rows.words(i)?.all();
                bytes += text.len();
                if bytes > 256 * 1024 {
                    break;
                }
                order = parse(text, id, n);
            }
            _ => {}
        }
    }
    None
}

fn parse(text: &str, id: &str, n: usize) -> Option<Vec<Step>> {
    if n == 0 || n > super::FILES || text.len() > 65536 {
        return None;
    }
    let raw = text.trim();
    let raw = if let Some(inner) = raw.strip_prefix("\x60\x60\x60") {
        let inner = inner.strip_suffix("\x60\x60\x60")?;
        inner.strip_prefix("json").unwrap_or(inner).trim()
    } else {
        raw
    };
    let Reply { guide, mut steps } = serde_json::from_str(raw).ok()?;
    if guide != id || steps.is_empty() || steps.len() > n {
        return None;
    }
    let mut used = vec![false; n];
    for step in &mut steps {
        step.file = step.file.checked_sub(1)?;
        if std::mem::replace(used.get_mut(step.file)?, true) {
            return None;
        }
        step.why = step
            .why
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect::<String>()
            .trim()
            .to_owned();
        if step.why.is_empty() {
            return None;
        }
    }
    // Never hide the rest of the comparison when a model skips a file.
    steps.extend(
        used.into_iter()
            .enumerate()
            .filter(|(_, seen)| !*seen)
            .map(|(file, _)| Step {
                file,
                why: String::new(),
            }),
    );
    Some(steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_bounded_list_of_existing_numeric_references_can_move_the_view() {
        let reply = |steps| json!({"guide":"one","steps":steps}).to_string();
        let data = reply(json!([{"file":2,"why":"checks\ncontracts"}]));
        let steps = parse(&format!("\x60\x60\x60json\n{data}\n\x60\x60\x60"), "one", 3).unwrap();
        assert_eq!(steps.iter().map(|s| s.file).collect::<Vec<_>>(), [1, 0, 2]);
        assert_eq!(steps[0].why, "checkscontracts");
        assert!(steps[1].why.is_empty());
        assert!(parse(&data, "other", 3).is_none());
        for malformed in [
            json!([]),
            json!([{"file":0,"why":"ok"}]),
            json!([{"file":3,"why":"no"}]),
            json!([{"file":"../site","why":"no"}]),
            json!([{"file":1,"why":" " }]),
            json!([{"file":1,"why":"text","command":"run"}]),
            json!([{"file":1,"why":"first"},{"file":1,"why":"second"}]),
            json!([{"file":1,"why":"a".repeat(65536)}]),
        ] {
            assert!(parse(&reply(malformed), "one", 2).is_none());
        }
    }
}
