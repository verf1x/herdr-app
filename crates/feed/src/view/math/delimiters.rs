//! Markdown understands dollars but treats \( and \[ as escaped prose.
//! Substitute equal-length delimiters only when the Markdown tree confirms
//! a complete math node at precisely that span, outside links and code.
use super::parse;
use markdown::{ParseOptions, mdast::Node};
use std::ops::Range;

const LIMIT: usize = 8192;
const FORMULAS: usize = 32;

/// Keep the usual escaping of prices, shell variables and unrecognised
/// formulas. Only a complete expression earns unescaped delimiters.
pub(in crate::view) fn dollars(text: &str) -> Vec<usize> {
    if text.len() > LIMIT || !text.contains('$') {
        return vec![];
    }
    let mut keep = vec![];
    let mut count = 0;
    for range in spans(text).unwrap_or_default() {
        let raw = &text[range.clone()];
        let Some(body) = raw
            .strip_prefix("$$")
            .and_then(|s| s.strip_suffix("$$"))
            .or_else(|| raw.strip_prefix('$').and_then(|s| s.strip_suffix('$')))
        else {
            continue;
        };
        if looks_like_math(text, range.clone(), body) && parse::parse(body).is_some() {
            keep.extend(range.filter(|&i| text.as_bytes()[i] == b'$'));
            count += 1;
            if count == FORMULAS {
                break;
            }
        }
    }
    keep.sort_unstable();
    keep
}

pub(super) fn adapt(text: &str) -> Option<String> {
    if text.len() > LIMIT || !(text.contains(r"\(") || text.contains(r"\[")) {
        return None;
    }
    let mut ranges = vec![];
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        rest = &rest[at + 1..];
        let close = match rest.as_bytes().first() {
            Some(b'(') => r"\)",
            Some(b'[') => r"\]",
            Some(b'\\') => {
                rest = &rest[1..];
                continue;
            }
            _ => continue,
        };
        let start = text.len() - rest.len() - 1;
        let body = &rest[1..];
        let Some(end) = body.find(close) else {
            continue;
        };
        if end > parse::BYTES || parse::parse(&body[..end]).is_none() {
            continue;
        }
        rest = &body[end + 2..];
        ranges.push(start..text.len() - rest.len());
        if ranges.len() > FORMULAS {
            return None;
        }
    }
    if ranges.is_empty() {
        return None;
    }
    let transformed = |ranges: &[Range<usize>]| {
        let mut out = text.to_owned();
        for r in ranges {
            out.replace_range(r.start..r.start + 2, "$$");
            out.replace_range(r.end - 2..r.end, "$$");
        }
        out
    };
    let mut output = transformed(&ranges);
    let valid = spans(&output)?;
    let len = ranges.len();
    ranges.retain(|range| valid.contains(range));
    if ranges.is_empty() {
        return None;
    }
    if ranges.len() != len {
        output = transformed(&ranges);
        let valid = spans(&output)?;
        if !ranges.iter().all(|range| valid.contains(range)) {
            return None;
        }
    }
    Some(output)
}

fn spans(text: &str) -> Option<Vec<Range<usize>>> {
    let mut options = ParseOptions::gfm();
    options.constructs.math_flow = true;
    options.constructs.math_text = true;
    let document = markdown::to_mdast(text, &options).ok()?;
    let mut work = vec![&document];
    let mut ranges = vec![];
    while let Some(node) = work.pop() {
        match node {
            Node::Math(_) | Node::InlineMath(_) => {
                let span = node.position()?;
                ranges.push(span.start.offset..span.end.offset);
            }
            Node::Link(_) | Node::LinkReference(_) => {}
            _ => {
                if let Some(children) = node.children() {
                    work.extend(children)
                }
            }
        }
    }
    Some(ranges)
}

/// A price or a pair of shell variables is not a request for typesetting.
pub(super) fn looks_like_math(source: &str, range: Range<usize>, body: &str) -> bool {
    let Some(raw) = source.get(range.clone()) else {
        return false;
    };
    if raw.starts_with("$$") || raw.starts_with(r"\(") || raw.starts_with(r"\[") {
        return true;
    }
    if !raw.starts_with('$') || !raw.ends_with('$') || body.trim() != body || body.contains('\n') {
        return false;
    }
    let before = source[..range.start].chars().next_back();
    let after = source[range.end..].chars().next();
    let adjacent = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '\\' | '/');
    if before.is_some_and(adjacent) || after.is_some_and(adjacent) {
        return false;
    }
    if body
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, ',' | '.' | ' '))
    {
        return false;
    }
    let mut letters = body.chars();
    if let Some(first) = letters.next()
        && first.is_alphabetic()
        && letters.next().is_none()
    {
        return true;
    }
    // A long variable name or a phrase between dollar signs is more
    // likely prose. Operators, scripts and TeX commands are explicit.
    body.contains([
        '\\', '+', '-', '=', '/', '*', '^', '_', '<', '>', '∫', '∑', '√', '±', '≤', '≥', '∈', '≠',
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escaped_formulas_never_change_offsets_code_links_or_escaped_backslashes() {
        let text = r"🙂 \(a^2\) and \[\frac{a}{b}\], `\(a\)` [\(b\)](shop) \\(skip\\)";
        let adapted = adapt(text).unwrap();
        assert_eq!(adapted.len(), text.len());
        assert_eq!(
            adapted,
            r"🙂 $$a^2$$ and $$\frac{a}{b}$$, `\(a\)` [\(b\)](shop) \\(skip\\)"
        );
        for item in [
            r"`\(x\)`",
            r"\\[x\\]",
            r"[shop](path\(x\))",
            r"[\(x\)](site)",
            r"\(\badcommand{x}\)",
            r"\[incomplete",
        ] {
            assert!(adapt(item).is_none(), "{item}");
        }
    }
    #[test]
    fn prices_environment_variables_and_code_are_still_words() {
        assert_eq!(dollars(&"$x^2$ ".repeat(100)).len(), 2 * FORMULAS);
        for text in [
            "$5 and $10",
            "$1 + $2",
            "$HOME/$PATH",
            "$HOME $PWD",
            r"$foo$bar",
            "$5.00$",
            "$ waiting $",
            "$HOME$",
            "$PATH$",
        ] {
            for span in spans(text).unwrap() {
                let body = &text[span.start + 1..span.end - 1];
                assert!(!looks_like_math(text, span, body), "{text}");
            }
        }
        for item in ["$x$", r"$\alpha$", "$x^2$", "$a + b = c$", "$1+2$"] {
            assert!(
                looks_like_math(item, 0..item.len(), &item[1..item.len() - 1]),
                "{item}"
            );
        }
    }
}
