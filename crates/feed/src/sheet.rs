//! A Markdown file as a page: its blocks with the lines of the file they stand
//! in, tables by their rows, lists by their items, so each can be commented on
//! and only those on the screen are laid out. Made apart from the window.

use crate::Words;
use crate::words::Piece;
use std::ops::Range;

/// A letter of a table counts so much in the width of its column, and no more.
const NARROW: usize = 4;
const LONG: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Middle,
    Right,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Table {
    pub sides: Vec<Side>,
    /// How the width is shared: the more is written in a column the wider it is.
    pub shares: Vec<f32>,
    pub text: Range<usize>,
}

pub struct Sheet {
    /// The feed takes them for its rows.
    pub(crate) words: Words,
    /// Addresses that links of the page name: each block is drawn alone and needs them.
    pub(crate) named: String,
    /// Where each line begins.
    lines: Vec<u32>,
}

/// What a comment on a page is about: lines from 1, both ends included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picked {
    pub from: u32,
    pub to: u32,
    /// These very words, when they are a part of one line.
    pub words: Option<String>,
}

impl Sheet {
    pub fn new(text: &str) -> Self {
        let words = Words::page(&fronted(text));
        let all = words.all();
        let ends = all.bytes().enumerate().filter(|(_, b)| *b == b'\n');
        let lines = std::iter::once(0).chain(ends.map(|(at, _)| at as u32 + 1));
        Self {
            named: named(all),
            lines: lines.collect(),
            words,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.words.pieces().is_empty()
    }

    /// The number of the line a byte is in, from 1.
    pub(crate) fn line(&self, at: usize) -> u32 {
        self.lines.partition_point(|l| *l as usize <= at) as u32
    }

    /// The inclusive range of lines in the complete file, without the
    /// final line break. A continuation may not have been drawn yet.
    pub(crate) fn span(&self, len: usize, from: u32, to: u32) -> Option<Range<usize>> {
        let start = *self.lines.get(from.checked_sub(1)? as usize)? as usize;
        let end = self.lines.get(to as usize).map_or(len, |&i| i as usize - 1);
        (start < end).then_some(start..end)
    }

    pub(crate) fn lines(&self, words: &Words, piece: Piece) -> (u32, u32) {
        let from = piece.start() as usize;
        let len = words.text(piece).trim_end().len();
        (self.line(from), self.line(from + len.saturating_sub(1)))
    }

    /// The row of the list where a part of the page begins, by the name a link has for it.
    pub(crate) fn part(&self, words: &Words, name: &str) -> Option<usize> {
        let name = name.to_lowercase();
        words.pieces().iter().position(|p| {
            let line = words.text(*p).lines().next().unwrap_or("");
            p.code.is_none() && line.starts_with('#') && called(line) == name
        })
    }
}

/// How links call a heading.
fn called(line: &str) -> String {
    let words = line.trim_start_matches('#').trim();
    let signs = words.chars().filter_map(|c| match c {
        ' ' => Some('-'),
        c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
        _ => None,
    });
    signs.flat_map(char::to_lowercase).collect()
}

/// What stands before the page between two lines of dashes is drawn as code.
/// No line comes or goes.
fn fronted(text: &str) -> String {
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"));
    let end = rest.and_then(|rest| {
        let mut at = 0;
        rest.split_inclusive('\n').find_map(|line| {
            let from = at;
            at += line.len();
            (line.trim_end() == "---").then_some((from, at))
        })
    });
    match (rest, end) {
        (Some(rest), Some((from, to))) => {
            format!("~~~~yaml\n{}~~~~\n{}", &rest[..from], &rest[to..])
        }
        _ => text.to_owned(),
    }
}

/// `[name]: address`, wherever it stands.
fn named(text: &str) -> String {
    if !text.contains("]:") {
        return String::new();
    }
    let is = |line: &&str| {
        let bare = line.trim_start();
        let name = bare.strip_prefix('[').and_then(|r| r.split_once("]:"));
        line.len() - bare.len() < 4
            && name.is_some_and(|(name, to)| {
                !name.is_empty() && !name.contains(']') && !to.trim().is_empty()
            })
    };
    text.lines().filter(is).collect::<Vec<_>>().join("\n")
}

/// The cells of a row with their places in it. A bar in code, or after a
/// backslash, is a sign of the text.
pub(crate) fn raw_cells(line: &str) -> Vec<(usize, &str)> {
    let bytes = line.as_bytes();
    let (mut out, mut from, mut at, mut code) = (vec![], 0, 0, false);
    let mut put = |from: usize, to: usize| {
        let raw = &line[from..to];
        let text = raw.trim();
        let skip = raw.len() - raw.trim_start().len();
        out.push((from + skip, text));
    };
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 1,
            b'`' => code = !code,
            b'|' if !code => {
                if from > 0 || !line[from..at].trim().is_empty() {
                    put(from, at);
                }
                from = at + 1;
            }
            _ => {}
        }
        at += 1;
    }
    if !line[from..].trim().is_empty() {
        put(from, line.len());
    }
    out
}

fn cells(line: &str) -> Vec<(usize, String)> {
    raw_cells(line)
        .into_iter()
        .map(|(at, cell)| (at, cell.replace("\\|", "|")))
        .collect()
}

/// Table input is trimmed and list and heading markers are already
/// escaped. Keep rich text if there is any ambiguity, including GFM's
/// bare URLs and email addresses, escaped punctuation and entities.
pub(crate) fn plain_cell(text: &str) -> bool {
    if text.is_empty() || text.trim() != text || text.starts_with("--") {
        return false;
    }
    if text.bytes().any(|b| {
        matches!(
            b,
            0..=31
                | 127
                | b'*'
                | b'_'
                | b'`'
                | b'~'
                | b'['
                | b']'
                | b'<'
                | b'>'
                | b'\\'
                | b'&'
                | b':'
                | b'@'
                | b'$'
                | b'#'
                | b'|'
        )
    }) {
        return false;
    }
    !text
        .as_bytes()
        .windows(4)
        .any(|s| s.eq_ignore_ascii_case(b"www."))
}

/// The words of a cell stand alone, and are no list and no heading there.
pub(crate) fn marker(cell: &str) -> Option<usize> {
    let first = cell.split(' ').next().unwrap_or("");
    let digits = first.trim_end_matches(['.', ')']);
    let numbered = digits.len() + 1 == first.len() && digits.parse::<u32>().is_ok();
    if numbered {
        return Some(digits.len());
    }
    let marks = !first.is_empty() && first.bytes().all(|b| b == b'#');
    (marks || matches!(first, "-" | "+" | "*") || cell.starts_with('>')).then_some(0)
}

pub(crate) fn in_line(mut cell: String) -> String {
    if let Some(at) = marker(&cell) {
        cell.insert(at, '\\');
    }
    cell
}

pub(crate) fn table(all: &str, rows: &[Piece], end: usize) -> Table {
    let start = rows[0].start() as usize;
    let rule = all[start..].lines().nth(1).unwrap_or("");
    let side = |cell: &(usize, String)| match (cell.1.starts_with(':'), cell.1.ends_with(':')) {
        (true, true) => Side::Middle,
        (false, true) => Side::Right,
        _ => Side::Left,
    };
    let mut sides: Vec<Side> = cells(rule).iter().map(side).collect();
    sides.resize(cells(&all[rows[0].span()]).len(), Side::Left);
    let mut wide = vec![NARROW; sides.len()];
    for piece in rows {
        let line = &all[piece.span()];
        for (n, (_, text)) in cells(line).iter().enumerate().take(wide.len()) {
            wide[n] = wide[n].max(text.chars().count()).min(LONG);
        }
    }
    let sum: usize = wide.iter().sum();
    Table {
        shares: wide.iter().map(|w| *w as f32 / sum.max(1) as f32).collect(),
        sides,
        text: start..end,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "---\ntitle: Shop\n---\n# The shop\n\nWords [here][a] and\nthere.\n\n\
        - one\n- two\n  - deep\n\n1. first\n1. second\n\n| Name | Price |\n|:--|--:|\n\
        | `a|b` | 1 |\n| c \\| d | 22 |\n\n```js\nlet a;\n```\n\n[a]: https://a.b\n";

    fn told(sheet: &Sheet) -> Vec<(u32, u32, &str)> {
        let all = sheet.words.pieces().iter();
        all.map(|p| {
            let (from, to) = sheet.lines(&sheet.words, *p);
            (from, to, sheet.words.text(*p).lines().next().unwrap_or(""))
        })
        .collect()
    }

    #[test]
    fn each_part_of_a_page_knows_its_lines() {
        let sheet = Sheet::new(PAGE);
        assert_eq!(
            told(&sheet),
            [
                (2, 2, "title: Shop"),
                (4, 4, "# The shop"),
                (6, 7, "Words [here][a] and"),
                (9, 9, "- one"),
                (10, 11, "- two"),
                // Alone each would be the first.
                (13, 14, "1. first"),
                (16, 16, "| Name | Price |"),
                (18, 18, "| `a|b` | 1 |"),
                (19, 19, "| c \\| d | 22 |"),
                (22, 22, "let a;"),
                (25, 25, "[a]: https://a.b"),
            ]
        );
        assert_eq!(sheet.named, "[a]: https://a.b");
        assert_eq!(
            (
                sheet.part(&sheet.words, "the-shop"),
                sheet.part(&sheet.words, "x")
            ),
            (Some(1), None)
        );
        assert!(Sheet::new("\n\n").is_empty());
    }

    #[test]
    fn a_table_shares_its_width_by_its_words() {
        let sheet = Sheet::new(PAGE);
        let Some(crate::words::Of::Row { table, .. }) = sheet.words.pieces()[7].of else {
            panic!("a row")
        };
        let table = sheet.words.table(table);
        assert_eq!(table.sides, [Side::Left, Side::Right]);
        assert_eq!(table.shares, [0.5, 0.5]);
        assert!(sheet.words.all()[table.text.clone()].ends_with("| 22 |"));
        assert_eq!(
            cells("| `a|b` | c \\| d ||"),
            [(2, "`a|b`".into()), (10, "c | d".into()), (18, "".into())]
        );
        assert_eq!(cells("a | b").len(), 2);
    }

    #[test]
    fn plain_cells_still_leave_formatting_and_autolinks_to_markdown() {
        for text in [
            "Order",
            "Корзина",
            "3.75",
            "-5",
            "10/20",
            "90%",
            "+5",
            "東京 🏷",
        ] {
            assert!(plain_cell(&in_line(text.into())), "{text}");
        }
        for text in [
            "**Shop**",
            "x_y",
            "[go](shop)",
            "www.shop.example",
            "WWW.site.example",
            "x@shop.example",
            "https://shop.example",
            "~old~",
            "a &amp; b",
            "a\\+b",
            "$x$",
            "> hello",
            "---",
            "1. item",
            "a\nb",
            "# name",
            "![a](shop.png)",
            "a | b",
        ] {
            assert!(!plain_cell(&in_line(text.into())), "{text}");
        }
    }

    #[test]
    fn a_cell_is_never_a_list_or_a_heading() {
        for (cell, line) in [
            ("#", "\\#"),
            ("1.", "1\\."),
            ("2) x", "2\\) x"),
            ("- x", "\\- x"),
            ("> 5", "\\> 5"),
            ("-5", "-5"),
            ("#tag", "#tag"),
            ("1.5", "1.5"),
            ("*x*", "*x*"),
            ("", ""),
        ] {
            assert_eq!(in_line(cell.into()), line);
        }
    }

    #[test]
    fn an_open_end_breaks_nothing() {
        assert_eq!(told(&Sheet::new("---\na: 1\n")).len(), 2);
        assert_eq!(told(&Sheet::new("```\na\nb")), [(2, 3, "a")]);
    }
}
