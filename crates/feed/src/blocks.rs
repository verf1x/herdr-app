use markdown::{ParseOptions, mdast::Node};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Start {
    at: usize,
    // ATX depth, zero for paragraphs. Other blocks keep their own layout.
    level: Option<u8>,
}

/// Markdown that only grows, cut into its top-level blocks.
///
/// The blocks are the same as if the whole text were parsed at once, but a new
/// word parses only the open end: a block is settled once a complete line has
/// begun another one after it.
#[derive(Default)]
pub struct Blocks {
    text: String,
    /// Where each block starts.
    starts: Vec<Start>,
    /// The blocks before this one never change again.
    settled: usize,
    /// Where the text after them begins.
    open: usize,
    /// The end is an unclosed fence of this character and length: until a
    /// complete line closes it, new text can only make the block longer.
    fence: Option<(u8, usize)>,
}

impl Blocks {
    /// Opaque text from an imported conversation. Never parse markup.
    pub(crate) fn plain(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn len(&self) -> usize {
        self.starts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    /// The byte where a block begins.
    pub fn start(&self, index: usize) -> usize {
        self.starts[index].at
    }

    pub(crate) fn level(&self, index: usize) -> Option<u8> {
        self.starts.get(index)?.level
    }

    pub fn get(&self, index: usize) -> &str {
        let end = self
            .starts
            .get(index + 1)
            .map_or(self.text.len(), |start| start.at);
        self.text[self.start(index)..end].trim_end()
    }

    /// The text of a fenced block without its fences, and the word after the first.
    pub fn code(block: &str) -> Option<(&str, &str)> {
        let (mark, len) = fence(block.lines().next()?)?;
        let (first, body) = block.split_once('\n').unwrap_or((block, ""));
        let body = match body
            .rfind('\n')
            .map_or((0, body), |at| (at, &body[at + 1..]))
        {
            (at, last) if closes(last, mark, len) => &body[..at],
            _ => body,
        };
        Some((
            first.trim_start().trim_start_matches(mark as char).trim(),
            body,
        ))
    }

    /// Adds text to the end; the first block that is not as it was.
    pub fn push(&mut self, more: &str) -> usize {
        let mut line = self.text.rfind('\n').map_or(0, |at| at + 1);
        self.text.push_str(more);
        // The last line may still turn into anything: “2” after a list is a
        // paragraph, “2.” its next item.
        let last_line = self.text.rfind('\n').map_or(0, |at| at + 1);
        let mut first = self.settled;
        if let Some((mark, len)) = self.fence {
            first = self.starts.len() - 1;
            let closing = self.text[line..last_line].split_inclusive('\n').find(|l| {
                line += l.len();
                closes(l, mark, len)
            });
            if closing.is_none() {
                return first;
            }
            // However long the code is, it is not parsed again.
            (self.settled, self.open) = (first + 1, line);
        }
        self.starts.truncate(self.settled);
        self.starts
            .extend(starts(&self.text[self.open..]).map(|s| Start { at: self.open + s.at, ..s }));
        let settled = self
            .starts
            .partition_point(|s| s.at < last_line)
            .saturating_sub(1);
        if settled > self.settled {
            (self.settled, self.open) = (settled, self.start(settled));
        }
        self.fence = self.starts[self.settled..].last().and_then(|s| {
            let at = s.at;
            let mut lines = self.text[at..last_line.max(at)].split_inclusive('\n');
            let open = fence(lines.next()?.trim_end_matches(['\r', '\n']))?;
            (!lines.any(|l| closes(l, open.0, open.1))).then_some(open)
        });
        first
    }
}

/// Only blank lines can separate blocks when *every* nonempty line
/// starts with a letter. Inline formatting still goes to the Markdown
/// renderer when its paragraph comes into view. A single possible list,
/// heading, table separator, definition, indentation or fence sends the
/// entire open section through the full parser.
fn paragraphs(text: &str) -> Option<Vec<Start>> {
    if text.contains('\r') {
        return None;
    }
    let mut starts = Vec::new();
    let mut offset = 0;
    let mut blank = true;
    for line in text.split('\n') {
        if let Some(first) = line.chars().next() {
            if !first.is_alphabetic() {
                return None;
            }
            if blank {
                starts.push(Start { at: offset, level: Some(0) });
            }
        }
        blank = line.is_empty();
        offset += line.len() + 1;
    }
    Some(starts)
}

fn starts(text: &str) -> impl Iterator<Item = Start> + use<> {
    paragraphs(text)
        .unwrap_or_else(|| markdown_starts(text).collect())
        .into_iter()
}

fn markdown_starts(text: &str) -> impl Iterator<Item = Start> + '_ {
    // Only MDX can fail to parse, and it is off.
    let nodes = match markdown::to_mdast(text, &ParseOptions::gfm()) {
        Ok(Node::Root(root)) => root.children,
        _ => vec![],
    };
    nodes.into_iter().filter_map(move |node| {
        let at = node.position()?.start.offset;
        let level = match node {
            Node::Paragraph(_) => Some(0),
            Node::Heading(h) if text[at..].starts_with('#') => Some(h.depth),
            _ => None,
        };
        Some(Start { at, level })
    })
}

fn fence(line: &str) -> Option<(u8, usize)> {
    let rest = line.trim_start();
    let mark = *rest.as_bytes().first()?;
    if !matches!(mark, b'`' | b'~') {
        return None;
    }
    let len = rest.bytes().take_while(|&b| b == mark).count();
    let fits = (line.len() - rest.len() < 4
        || rest[len..].trim() == "visual"
        || rest[len..].trim().is_empty())
        && len >= 3;
    (fits && !(mark == b'`' && rest[len..].contains('`'))).then_some((mark, len))
}

fn closes(line: &str, mark: u8, len: usize) -> bool {
    let line = line.trim_end_matches(['\n', '\r', '\t', ' ']);
    fence(line).is_some_and(|(m, l)| m == mark && l >= len && line.trim_start().len() == l)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TALK: &str = "Intro with **bold**\nand a second line.\n\n# Title\nText right under it.\n\n- one\n- two\n\n  still two\n\n- three\n\n1. first\n\n2. second\n\n2 is a number\n\n> quote\nlazy line\n\n```ts\nconst a = 1;\n\n# not a title\n``\n```x\n```\nAfter the code.\n\n~~~~\n```\n~~~\n~~~~\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\nSetext\n===\n\n    indented\n\n    code\n\n***\n**bold** at the start\n\n<div>\nraw\n</div>\n\nLast one – с кириллицей и 🙂.\n\n```rust\nfn open() {\n";

    /// Every way to cut the text into pieces gives what one parse of the whole does, at every step.
    #[test]
    fn a_growing_text_has_the_blocks_of_the_whole() {
        let chars: Vec<char> = TALK.chars().collect();
        for seed in 1..60u64 {
            let (mut at, mut dice, mut blocks, mut seen) =
                (0, seed, Blocks::default(), Vec::<String>::new());
            while at < chars.len() {
                dice = dice
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let take = if seed == 1 {
                    1
                } else {
                    1 + (dice >> 33) as usize % (seed as usize * 2)
                };
                let more: String = chars[at..chars.len().min(at + take)].iter().collect();
                at += take;
                let first = blocks.push(&more);
                let whole: Vec<_> = markdown_starts(blocks.text()).collect();
                assert_eq!(
                    blocks.starts,
                    whole,
                    "seed {seed}, after {:?}",
                    blocks.text()
                );
                let now: Vec<String> = (0..blocks.len())
                    .map(|i| blocks.get(i).to_owned())
                    .collect();
                assert_eq!(
                    seen[..first.min(seen.len())],
                    now[..first.min(seen.len())],
                    "a block before the told one changed"
                );
                seen = now;
            }
        }
    }

    #[test]
    fn finding_paragraphs_leaves_inline_markup_for_the_view() {
        let line = "One **two**.\nThree.\n\nТовар [five](file).\n\n東京.\n\n";
        let text = line.repeat(100);
        let all: Vec<_> = markdown_starts(&text).collect();
        assert_eq!(all.len(), 300);
        assert_eq!(paragraphs(&text).unwrap(), all);
        for end in [
            "---",
            "1. item",
            "  space",
            "## Title",
            "[a]: shop",
            "\rNew",
            "    code",
            "~~~",
            "> quote",
            "a | b\n:-- | --",
        ] {
            let text = format!("{line}{end}");
            assert!(paragraphs(&text).is_none());
            assert!(starts(&text).eq(markdown_starts(&text)));
        }
    }

    #[test]
    fn settled_text_is_not_parsed_again() {
        let mut blocks = Blocks::default();
        blocks.push(&"A paragraph.\n\n".repeat(500));
        assert_eq!((blocks.push("And"), blocks.settled), (499, 499));
        blocks.push("\n\n```ts\n");
        let fence = blocks.push("let a = 1;\n");
        assert_eq!(
            (blocks.push("let b = 2;"), blocks.fence),
            (fence, Some((b'`', 3)))
        );
        blocks.push("\n```");
        assert_eq!(blocks.settled, fence, "the closing line may still go on");
        assert_eq!(
            (blocks.push("\n"), blocks.fence, blocks.settled),
            (fence, None, fence + 1)
        );
        assert_eq!(
            Blocks::code(blocks.get(blocks.len() - 1)),
            Some(("ts", "let a = 1;\nlet b = 2;"))
        );
    }

    #[test]
    fn code_is_told_from_its_fences() {
        assert_eq!(Blocks::code("```\n```"), Some(("", "")));
        assert_eq!(Blocks::code("~~~ py\na\n"), Some(("py", "a\n")));
        assert_eq!(Blocks::code("plain"), None);
        assert_eq!(Blocks::code("```a`b"), None);
    }
}
