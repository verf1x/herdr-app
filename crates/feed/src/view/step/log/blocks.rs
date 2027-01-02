//! Stable byte windows keep the tail appendable. Looking up the hundredth
//! block doesn't visit the ninety-nine before it, even for one long line.
use std::ops::Range;

const BYTES: usize = 384;

pub(super) fn count(text: &str) -> usize {
    text.len().div_ceil(BYTES)
}

fn boundary(text: &str, index: usize) -> usize {
    let stop = index * BYTES;
    if stop == 0 || stop >= text.len() {
        return stop.min(text.len());
    }
    // Prefer a whole line. Only look back, so appending more bytes never
    // moves a completed boundary. Inside a giant line keep Unicode intact.
    let first = stop - BYTES / 2;
    text.as_bytes()[first..stop]
        .iter()
        .rposition(|c| *c == b'\n')
        .map_or_else(|| text.floor_char_boundary(stop), |i| first + i + 1)
}

pub(super) fn range(text: &str, index: usize) -> Range<usize> {
    boundary(text, index)..boundary(text, index + 1)
}

pub(super) fn find(text: &str, byte: usize) -> usize {
    let n = byte / BYTES;
    n + usize::from(boundary(text, n + 1) <= byte)
}

/// The first and last few visible lines. Retain leading spaces, but a
/// trailing newline in a command's result isn't its last line.
pub(super) fn ends(text: &str, cols: usize, lines: usize) -> String {
    let bytes = 1024;
    let start = &text[..text.floor_char_boundary(bytes.min(text.len()))];
    let end = &text[text.ceil_char_boundary(text.len().saturating_sub(bytes))..];
    let first = start.lines().take(lines).collect::<Vec<_>>().join("\n");
    let last = end
        .trim_end_matches(['\n', '\r'])
        .lines()
        .rev()
        .take(lines)
        .collect::<Vec<_>>();
    let last = last.into_iter().rev().collect::<Vec<_>>().join("\n");
    let prefix = first.chars().take(cols).collect::<String>();
    let suffix = last
        .char_indices()
        .rev()
        .nth(cols.saturating_sub(1))
        .map_or(0, |(i, _)| i);
    format!("{prefix}\n…\n{}", &last[suffix..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_byte_is_reachable_even_across_a_split_in_a_wide_line() {
        for text in [
            "雪☀🛒".repeat(12_000),
            (0..5_010).map(|i| format!("test {i}\r\n")).collect(),
            "a\n\n".repeat(1_000),
            "\n".repeat(2 * BYTES),
        ] {
            let mut shown = String::new();
            for index in 0..count(&text) {
                let part = range(&text, index);
                assert!(part.len() <= BYTES * 2 && !part.is_empty());
                assert_eq!(find(&text, part.start), index);
                assert_eq!(find(&text, part.end - 1), index);
                shown.push_str(&text[part]);
            }
            assert_eq!(shown, text);
            let longer = format!("{text}{}", "more\n".repeat(200));
            for index in 0..count(&text).saturating_sub(1) {
                assert_eq!(range(&text, index), range(&longer, index));
            }
        }
    }

    #[test]
    fn an_excerpt_has_the_first_and_last_text_even_on_one_long_line() {
        assert_eq!(
            ends(&format!("one{}two\r\n", "🛒".repeat(8192)), 4, 2),
            "one🛒\n…\n🛒two"
        );
        assert_eq!(
            ends(&format!("first\n{}\nlast\n", "line\n".repeat(8192)), 40, 1),
            "first\n…\nlast"
        );
    }
}
