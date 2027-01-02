use crate::Blocks;
use crate::drawings;
use markdown::{ParseOptions, mdast::Node};
use std::ops::Range;

/// Lines of code in one row: a file of thousands of lines is laid out in parts.
const PIECE: usize = 12;

/// A part of a text that is one row. The text only grows, so the same span is
/// the same words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    from: u32,
    to: u32,
    /// For code: where its block begins, and whether this is its beginning and end.
    pub code: Option<(u32, bool, bool)>,
    /// What it is a part of, or drawn as.
    pub of: Option<Of>,
    // Part of row equality so the list remeasures a heading when its
    // following paragraph appears or becomes a different kind of block.
    pub(crate) spacing: Spacing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Spacing {
    pub above: Option<(u8, u8)>,
    pub tight_below: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Of {
    /// A row of a table: where the table begins, which it is, and whether it is the last.
    Row {
        table: u32,
        /// Later cells may make an earlier row wrap differently.
        end: u32,
        n: u32,
        last: bool,
    },
    /// A list.
    List,
    /// A whole block of code that is drawn as a diagram.
    Drawing,
    Visual {
        closed: bool,
    },
}

impl Piece {
    /// The byte where it begins: it keeps its name while the text grows.
    pub fn start(&self) -> u32 {
        self.from
    }

    pub(crate) fn span(self) -> Range<usize> {
        self.from as usize..self.to as usize
    }
}

/// A text of the agent cut into rows. A new word cuts only the open end anew.
#[derive(Default)]
pub struct Words {
    blocks: Blocks,
    pieces: Vec<Piece>,
    /// The piece where each block begins.
    begins: Vec<usize>,
    /// The code block that is being written, and what of it is cut for good.
    code: Option<(usize, Cut)>,
    /// Tables in both files and replies share one layout per block.
    tables: Vec<crate::sheet::Table>,
    /// A file also cuts lists into separate rows for comments.
    page: bool,
}

/// The pieces of a code block that new lines cannot change, and the byte of
/// its code where they end.
#[derive(Clone, Copy, Default)]
struct Cut {
    pieces: usize,
    at: usize,
}

impl Words {
    /// Bound a plain row without invoking a Markdown, table or diagram parser.
    pub(crate) fn plain(text: String) -> Self {
        let mut pieces = Vec::new();
        let mut start = 0;
        while start < text.len() {
            let limit = text.floor_char_boundary((start + 4096).min(text.len()));
            let section = &text[start..limit];
            let end = if let Some((line, _)) = section.match_indices('\n').nth(63) {
                start + line + 1
            } else if limit < text.len() {
                section.rfind('\n').map_or(limit, |at| start + at + 1)
            } else {
                limit
            };
            pieces.push(Piece {
                from: start as u32,
                to: end as u32,
                spacing: Spacing::default(),
                code: None,
                of: None,
            });
            start = end;
        }
        Self {
            pieces,
            blocks: Blocks::plain(text),
            ..Self::default()
        }
    }

    pub fn new(text: &str) -> Self {
        let mut words = Self::default();
        words.push(text);
        words
    }

    /// A whole text, cut as small as it can be.
    pub fn page(text: &str) -> Self {
        let mut words = Self {
            page: true,
            ..Self::default()
        };
        words.push(text);
        words
    }

    pub(crate) fn table(&self, start: u32) -> &crate::sheet::Table {
        let n = self
            .tables
            .partition_point(|t| t.text.start < start as usize);
        &self.tables[n]
    }

    pub fn all(&self) -> &str {
        self.blocks.text()
    }

    pub fn pieces(&self) -> &[Piece] {
        &self.pieces
    }

    pub fn text(&self, piece: Piece) -> &str {
        &self.all()[piece.span()]
    }

    /// The word after the fence that begins the block of a piece of code.
    pub fn language(&self, piece: Piece) -> &str {
        let Some((at, ..)) = piece.code else {
            return "";
        };
        let line = self.all()[at as usize..].lines().next().unwrap_or("");
        Blocks::code(line).map_or("", |c| c.0)
    }

    /// The code of the whole block that a piece is of.
    pub fn code(&self, piece: Piece) -> &str {
        let at = piece.code.map(|c| c.0 as usize);
        let block = (0..self.blocks.len()).find(|&n| Some(self.blocks.start(n)) == at);
        let code = block.and_then(|n| Blocks::code(self.blocks.get(n)));
        code.map_or("", |c| c.1)
    }

    /// Whether the text goes on from what is there; if not, it is another one.
    pub fn go_on(&mut self, text: &str) -> bool {
        let Some(more) = text.strip_prefix(self.all()) else {
            return false;
        };
        let more = more.to_owned();
        self.push(&more);
        true
    }

    pub fn push(&mut self, more: &str) {
        if more.is_empty() {
            return;
        }
        let first = self.blocks.push(more);
        let end = self.pieces.len();
        let begin = self.begins.get(first).copied().unwrap_or(end);
        let mut done = self
            .code
            .take()
            .filter(|(block, _)| *block == first)
            .map_or(Cut::default(), |(_, cut)| cut);
        self.begins.truncate(first);
        self.pieces.truncate(begin + done.pieces);
        if !self.tables.is_empty() {
            let at = if first < self.blocks.len() {
                self.blocks.start(first)
            } else {
                self.all().len()
            };
            self.tables
                .truncate(self.tables.partition_point(|t| t.text.start < at));
        }
        for index in first..self.blocks.len() {
            let from = if index == first {
                begin
            } else {
                self.pieces.len()
            };
            self.begins.push(from);
            self.code = self
                .cut(index, std::mem::take(&mut done))
                .map(|cut| (index, cut));
        }
        if !self.page {
            // The open end also determines the gap under its predecessor.
            for index in first.saturating_sub(1)..self.blocks.len() {
                let Some(level) = self.blocks.level(index) else {
                    continue;
                };
                let piece = &mut self.pieces[self.begins[index]];
                let previous = index.checked_sub(1).and_then(|i| self.blocks.level(i));
                piece.spacing = Spacing {
                    above: previous.map(|before| (before, level)),
                    tight_below: (level >= 3 && self.blocks.level(index + 1) == Some(0))
                        .then_some(level),
                };
            }
        }
    }

    /// Adds the pieces of a block after those `done`; for code, what is done now.
    fn cut(&mut self, index: usize, done: Cut) -> Option<Cut> {
        let (block, start) = (self.blocks.get(index), self.blocks.start(index));
        let Some((language, code)) = Blocks::code(block) else {
            let piece = |part: Range<usize>, of| Piece {
                from: (start + part.start) as u32,
                to: (start + part.end) as u32,
                spacing: Spacing::default(),
                code: None,
                of,
            };
            let parts = parts(block, start as u32, self.page);
            match parts {
                None => self.pieces.push(piece(0..block.len(), None)),
                Some(parts) => {
                    let parts = parts.into_iter().map(|(part, of)| piece(part, Some(of)));
                    let from = self.pieces.len();
                    self.pieces.extend(parts);
                    let rows = &self.pieces[from..];
                    if let Some(Of::Row { end, .. }) = rows.first().and_then(|p| p.of) {
                        let table = crate::sheet::table(self.blocks.text(), rows, end as usize);
                        self.tables.push(table);
                    }
                }
            }
            return None;
        };
        let begins = match code {
            "" => start + block.len(),
            _ => start + (code.as_ptr() as usize - block.as_ptr() as usize),
        };
        if language == "visual" && !self.page && code.len() <= crate::visual::MAX * 4 {
            let at = start
                + block
                    .split_once('\n')
                    .map_or(block.len(), |(line, _)| line.len() + 1);
            let closed = at + code.len() < start + block.len();
            self.pieces.push(Piece {
                from: at as u32,
                to: (at + code.len()) as u32,
                spacing: Spacing::default(),
                code: Some((start as u32, true, true)),
                of: Some(Of::Visual { closed }),
            });
            return None;
        }
        // Only a fence that is closed has more after the code.
        let is_whole = begins + code.len() < start + block.len();
        if is_whole && drawings::is_diagram(language) && !drawings::is_too_big(code) {
            // It was code in pieces while it was being written.
            self.pieces.truncate(self.pieces.len() - done.pieces);
            self.pieces.push(Piece {
                from: begins as u32,
                to: (begins + code.len()) as u32,
                spacing: Spacing::default(),
                code: Some((start as u32, true, true)),
                of: Some(Of::Drawing),
            });
            return None;
        }
        let lines: Vec<usize> = code[done.at..].split('\n').map(str::len).collect();
        let pieces = lines.chunks(PIECE).len();
        let (mut now, mut at) = (done, done.at);
        for (n, piece) in lines.chunks(PIECE).enumerate() {
            let len = piece.iter().sum::<usize>() + piece.len() - 1;
            self.pieces.push(Piece {
                from: (begins + at) as u32,
                to: (begins + at + len) as u32,
                spacing: Spacing::default(),
                code: Some((start as u32, done.pieces + n == 0, n + 1 == pieces)),
                of: None,
            });
            at += len + 1;
            // The last line may turn out to be the closing fence, and take a piece
            // of its own with it: the two last pieces stay open.
            if n + 2 < pieces {
                now = Cut {
                    pieces: now.pieces + 1,
                    at,
                };
            }
        }
        Some(now)
    }
}

/// Whether a block is a table: its second line is dashes between bars.
pub(crate) fn is_table(text: &str) -> bool {
    let Some((header, rest)) = text.split_once('\n') else {
        return false;
    };
    if !header.contains('|') {
        return false;
    }
    let line = rest.lines().next().unwrap_or("").trim();
    line.contains('-') && line.contains('|') && line.bytes().all(|b| b"|-: \t".contains(&b))
}

/// The rows of a table that begins at `start`, or the items of a list. None: it
/// is neither, or falls apart when it is cut.
fn parts(block: &str, start: u32, lists: bool) -> Option<Vec<(Range<usize>, Of)>> {
    if is_table(block) {
        let mut at = 0;
        let lines = block.split_inclusive('\n').map(|line| {
            let from = at;
            at += line.len();
            from..from + line.trim_end().len()
        });
        let mut rows: Vec<_> = lines.collect();
        rows.remove(1);
        let last = rows.len() - 1;
        let row = |(n, line)| {
            let of = Of::Row {
                table: start,
                end: start + block.len() as u32,
                n: n as u32,
                last: n == last,
            };
            (line, of)
        };
        return Some(rows.into_iter().enumerate().map(row).collect());
    }
    if !lists {
        return None;
    }
    let mark = block.trim_start().split([' ', '\n']).next()?;
    let number = match mark {
        "-" | "*" | "+" => None,
        _ => Some(mark.strip_suffix(['.', ')'])?.parse::<u32>().ok()?),
    };
    let Ok(Node::Root(root)) = markdown::to_mdast(block, &ParseOptions::gfm()) else {
        return None;
    };
    let [Node::List(list)] = &root.children[..] else {
        return None;
    };
    let items = list.children.iter().filter_map(|item| item.position());
    let items: Vec<_> = items.map(|p| p.start.offset..p.end.offset).collect();
    // An item that is drawn alone has the number it is written with.
    let is_told = |(n, item): (usize, &Range<usize>)| match number {
        None => true,
        Some(first) => {
            let own = block[item.clone()].split(['.', ')']).next();
            own.and_then(|own| own.trim().parse().ok()) == Some(first + n as u32)
        }
    };
    let all = items.len() > 1 && items.iter().enumerate().all(is_told);
    all.then(|| items.into_iter().map(|item| (item, Of::List)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diagram_is_code_until_its_fence_is_closed_and_then_one_piece() {
        let body = "A --> B\n".repeat(50);
        let text = format!("Look:\n\n```mermaid\nflowchart LR\n{body}```\n\nThe end.");
        let is_drawn = |words: &Words| {
            let mut all = words.pieces().iter();
            all.any(|p| p.of == Some(Of::Drawing))
        };
        let mut words = Words::new("");
        for part in text.split_inclusive('\n') {
            assert!(!is_drawn(&words) || words.all().contains("B\n```"));
            words.push(part);
        }
        assert_eq!(words.pieces(), Words::new(&text).pieces());
        let [_, drawn, _] = words.pieces() else {
            panic!("{:?}", words.pieces());
        };
        assert_eq!(drawn.of, Some(Of::Drawing));
        assert_eq!(
            words.text(*drawn),
            format!("flowchart LR\n{}", body.trim_end())
        );
        // One that would take too long stays code.
        let long = "A --> B\n".repeat(400);
        let long = format!("```mermaid\nflowchart LR\n{long}```");
        assert!(!is_drawn(&Words::new(&long)));
        assert!(!is_drawn(&Words::new("```rust\nfn a() {}\n```")));
    }

    fn seen(words: &Words) -> Vec<(String, String, bool, bool)> {
        let all = words.pieces().iter();
        all.map(|p| {
            let (_, first, last) = p.code.unwrap_or_default();
            let language = words.language(*p).to_owned();
            (words.text(*p).to_owned(), language, first, last)
        })
        .collect()
    }

    /// Cutting on from the last pieces gives what cutting the whole does.
    #[test]
    fn code_written_in_parts_is_cut_as_the_whole() {
        let line = |n: usize| match n % 9 {
            0..3 => "\n".to_owned(),
            _ => format!("line {n}\n"),
        };
        let code: String = (0..130).map(line).collect();
        let text = format!(
            "Words.\n\n```ts\n{code}``\n{}```\nAfter.\n\n~~~\n{code}~~~\n",
            "x\n".repeat(29)
        );
        for size in [1, 2, 3, 11, 170] {
            let mut words = Words::default();
            for piece in text.as_bytes().chunks(size) {
                words.push(std::str::from_utf8(piece).unwrap());
                let whole = Words::new(words.all());
                assert_eq!(seen(&words), seen(&whole), "by {size}: {:?}", words.all());
            }
            assert_eq!(words.pieces().len(), 1 + 14 + 1 + 11);
            assert_eq!(words.code(words.pieces()[18]), code.trim_end_matches('\n'));
        }
    }

    #[test]
    fn a_word_changes_only_the_last_piece_of_long_code() {
        let mut words = Words::new(&format!("```\n{}", "x\n".repeat(390)));
        let was = words.pieces().to_vec();
        words.push("y");
        let same = was.iter().zip(words.pieces()).take_while(|(a, b)| a == b);
        assert_eq!((same.count(), words.pieces().len()), (was.len() - 1, 33));
    }

    #[test]
    fn a_table_can_change_its_last_line_and_then_another_can_follow() {
        let source = "Before.\n\n| Shop | Amount |\n|:----|------:|\n| Boxes | 42 |\n\nSite | Price\n:--:|--:\nDoors | 12\n\nAfter.";
        for size in [1, 2, 5, 23, 1000] {
            let mut words = Words::default();
            for chunk in source.as_bytes().chunks(size) {
                words.push(std::str::from_utf8(chunk).unwrap());
                let all = Words::new(words.all());
                assert_eq!(words.pieces(), all.pieces(), "{}", words.all());
                assert_eq!(words.tables, all.tables, "{}", words.all());
                for piece in words.pieces() {
                    if let Some(Of::Row { table, end, .. }) = piece.of {
                        assert_eq!(words.table(table).text, table as usize..end as usize);
                    }
                }
            }
            assert_eq!(words.tables.len(), 2);
            assert_eq!(words.pieces.len(), 6);
            let page = Words::page(source);
            assert_eq!(words.tables, page.tables);
        }
    }

    #[test]
    fn a_whole_text_goes_on_from_its_beginning_or_is_another() {
        let mut words = Words::new("One.\n\nTw");
        assert!(words.go_on("One.\n\nTwo."));
        assert_eq!(words.text(words.pieces()[1]), "Two.");
        assert!(!words.go_on("Else"));
    }
}
