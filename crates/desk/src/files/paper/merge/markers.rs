//! Ranges refer to one exact revision of the working text. Treat comments,
//! indentation and other marker lengths as ordinary bytes. Never try to
//! repair a partially edited or nested block on the person's behalf.
use std::ops::Range;

const MAX_BLOCKS: usize = 2048;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Take {
    Ours,
    Theirs,
    Both,
    Base,
}

#[derive(Clone, Debug)]
pub(super) struct Block {
    pub range: Range<usize>,
    pub line: usize,
    pub ours: Range<usize>,
    pub base: Option<Range<usize>>,
    pub theirs: Range<usize>,
}

impl Block {
    pub fn replacement(&self, source: &str, which: Take) -> Option<String> {
        let span = |r: &Range<usize>| source.get(r.clone());
        let chosen = match which {
            Take::Ours => span(&self.ours)?,
            Take::Theirs => span(&self.theirs)?,
            Take::Both => return Some([span(&self.ours)?, span(&self.theirs)?].concat()),
            Take::Base => span(self.base.as_ref()?)?,
        };
        Some(chosen.to_owned())
    }
}

fn marker(line: &str, width: usize) -> Option<u8> {
    let line = line.trim_end_matches(['\n', '\r']).as_bytes();
    let first = *line.first()?;
    if !matches!(first, b'<' | b'|' | b'=' | b'>')
        || !line.get(..width)?.iter().all(|c| *c == first)
    {
        return None;
    }
    let rest = &line[width..];
    if !rest.is_empty() && (first == b'=' || !matches!(rest[0], b' ' | b'\t')) {
        return None;
    }
    Some(first)
}

/// Recognise normal, diff3 and zdiff3 markers. A setext Markdown underline
/// outside a conflict can legitimately be a row of equals signs.
pub(super) fn find(text: &str, width: usize) -> Option<Vec<Block>> {
    if !(1..=128).contains(&width) || text.len() > 2 << 20 {
        return None;
    }
    let mut blocks = Vec::new();
    let mut lines = text.split_inclusive('\n').enumerate();
    let mut offset = 0;
    while let Some((line, content)) = lines.next() {
        let start = offset;
        offset += content.len();
        match marker(content, width) {
            Some(b'<') if blocks.len() < MAX_BLOCKS => {}
            Some(b'<' | b'|' | b'>') => return None,
            _ => continue,
        }
        let mut next = || {
            for (_, part) in lines.by_ref() {
                let at = offset;
                offset += part.len();
                if let Some(kind) = marker(part, width) {
                    return Some((kind, at, offset));
                }
            }
            None
        };
        let (kind, end, after) = next()?;
        let ours = start + content.len()..end;
        let (base, incoming) = match kind {
            b'=' => (None, after),
            b'|' => {
                let (b'=', end, tail) = next()? else {
                    return None;
                };
                (Some(after..end), tail)
            }
            _ => return None,
        };
        let (b'>', end, tail) = next()? else {
            return None;
        };
        blocks.push(Block {
            range: start..tail,
            line,
            ours,
            base,
            theirs: incoming..end,
        });
    }
    Some(blocks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_and_the_base_preserve_unicode_line_endings_and_surrounding_edits() {
        let text = concat!(
            "вид\r\n=======\r\n",
            "<<<<<<< HEAD\r\nчай\r\n||||||| original\r\nвода\r\n=======\r\nкофе\r\n>>>>>>> site\r\n",
            "ещё\r\n<<<<<<< HEAD\r\n=======\r\nмёд\r\n>>>>>>> site"
        );
        let blocks = find(text, 7).unwrap();
        assert_eq!(blocks.len(), 2);
        let first = &blocks[0];
        assert_eq!(first.line, 2);
        assert_eq!(first.replacement(text, Take::Ours).unwrap(), "чай\r\n");
        assert_eq!(first.replacement(text, Take::Theirs).unwrap(), "кофе\r\n");
        assert_eq!(first.replacement(text, Take::Base).unwrap(), "вода\r\n");
        let mut edited = text.to_owned();
        edited.replace_range(
            first.range.clone(),
            &first.replacement(text, Take::Both).unwrap(),
        );
        let left = find(&edited, 7).unwrap();
        assert_eq!(left.len(), 1);
        assert!(left[0].replacement(&edited, Take::Base).is_none());
        let deletion = left[0].replacement(&edited, Take::Ours).unwrap();
        edited.replace_range(left[0].range.clone(), &deletion);
        assert_eq!(edited, "вид\r\n=======\r\nчай\r\nкофе\r\nещё\r\n");
    }

    #[test]
    fn the_attribute_controls_the_size_and_unbalanced_blocks_remain_manual() {
        let ok = "<<<<<<<<< HEAD\n=======\n=========\nnext\n>>>>>>>>> site\n";
        let block = find(ok, 9).unwrap().pop().unwrap();
        assert_eq!(block.replacement(ok, Take::Ours).unwrap(), "=======\n");
        assert!(find(ok, 7).unwrap().is_empty());
        for malformed in [
            "<<<<<<< HEAD\nmine\n",
            "<<<<<<< HEAD\n<<<<<<< nested\n=======\n>>>>>>>\n",
            "<<<<<<<\n=======\n=======\n>>>>>>>\n",
            "<<<<<<< HEAD\n||||||| old\n>>>>>>>\n",
            "a\n>>>>>>> site\n",
        ] {
            assert!(find(malformed, 7).is_none());
        }
        assert!(find(&"<<<<<<<\n=======\n>>>>>>>\n".repeat(MAX_BLOCKS + 1), 7).is_none());
    }
}
