//! Colours of an open file in the editor. The painter of the feed reads a line
//! at a time; what each line leaves open is remembered, so typing on a line
//! reads anew only what stands under it, and only as far as it is looked at.

use feed::code::{Lang, Open, Spans, Tone};
use feed::look::Look;
use gpui::{Context, HighlightStyle, SharedString, Window};
use gpui_base::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope, RopeExt,
};
use std::cell::RefCell;
use std::ops::Range;

/// So many lines are read ahead in one frame.
const STEP: usize = 3_000;
/// Far from what was read a line is painted as if the text began so much above it.
const ABOVE: usize = 200;

// Match the editor limits in Herdr Kit 0fe9b66, code.js (MIT, THIRD-PARTY-NOTICES).
// They count UTF-16 code units, even across rope chunks.
const FILE_LIMIT: usize = 256 * 1024;
const LINE_LIMIT: usize = 16 * 1024;

fn plain(text: &Rope, changed: Option<Range<usize>>) -> bool {
    if text.len_utf16() > FILE_LIMIT {
        return true;
    }
    let affected = match changed {
        Some(rows) => text.slice_lines(rows),
        None => text.slice(..),
    };
    if affected.len_utf16() < LINE_LIMIT {
        return false;
    }
    let mut units = 0;
    for chunk in affected.chunks() {
        for c in chunk.chars() {
            if c == '\n' {
                units = 0;
            } else {
                units += c.len_utf16();
                if units >= LINE_LIMIT {
                    return true;
                }
            }
        }
    }
    false
}

const TONES: [(&str, Tone); 9] = [
    ("word", Tone::Word),
    ("text", Tone::Text),
    ("number", Tone::Number),
    ("note", Tone::Note),
    ("kind", Tone::Kind),
    ("call", Tone::Call),
    ("name", Tone::Name),
    ("added", Tone::Added),
    ("removed", Tone::Removed),
];

fn name(tone: Tone) -> &'static str {
    let named = TONES.iter().find(|t| t.1 == tone);
    named.map_or("", |t| t.0)
}

/// The colours of the theme, by the names above.
pub struct Inks(pub Look);

impl HighlightStyleResolver for Inks {
    fn style(&self, name: &str) -> Option<HighlightStyle> {
        let tone = TONES.iter().find(|t| t.0 == name)?.1;
        Some(HighlightStyle::color(self.0.tone(tone)))
    }
}

pub struct Paint {
    lang: Lang,
    text: Rope,
    plain: bool,
    /// What is open before each line, as far as it is known. The first has nothing.
    opens: RefCell<Vec<Open>>,
}

impl Paint {
    /// `path`: of the file, which tells its language.
    pub fn new(path: &str) -> Option<Self> {
        Some(Self {
            lang: Lang::of_file(path)?,
            text: Rope::new(),
            plain: false,
            opens: RefCell::new(vec![Open::default()]),
        })
    }

    fn take(&mut self, edit: Option<InputEdit>, text: &Rope) {
        let row = edit.as_ref().map_or(0, |e| e.start_position.row);
        // Only changed lines can push a painted text over the line limit. When
        // a plain text shrinks, another long line might still be present.
        let changed = edit
            .filter(|_| !self.plain)
            .map(|e| row..e.new_end_position.row + 1);
        self.plain = plain(text, changed);
        self.opens.get_mut().truncate(row + 1);
        self.text = text.clone();
    }

    fn line(&self, row: usize) -> String {
        let line = self.text.slice_line(row).to_string();
        line.trim_end_matches(['\n', '\r']).to_owned()
    }

    fn read(&self, rows: Range<usize>, mut open: Open, mut each: impl FnMut(Open)) -> Open {
        let mut spans = Spans::new();
        for row in rows {
            open = self.lang.line(&self.line(row), open, &mut spans);
            spans.clear();
            each(open);
        }
        open
    }

    /// What is open before this line.
    fn open(&self, row: usize) -> Open {
        let mut opens = self.opens.borrow_mut();
        if let Some(open) = opens.get(row) {
            return *open;
        }
        let known = opens.len() - 1;
        let to = row.min(known + STEP);
        let last = opens[known];
        let open = self.read(known..to, last, |open| opens.push(open));
        match to == row {
            true => open,
            false => self.read(row.saturating_sub(ABOVE)..row, Open::default(), |_| {}),
        }
    }

    /// The painted parts of a range that begins with a line, in their order.
    fn spans(&self, range: &Range<usize>) -> Vec<(Range<usize>, Tone)> {
        if self.plain {
            return vec![];
        }
        let mut row = self.text.offset_to_point(range.start).row;
        let mut open = self.open(row);
        let (rows, mut out, mut some) = (self.text.lines_len(), vec![], Spans::new());
        while row < rows {
            let from = self.text.line_start_offset(row);
            if from >= range.end {
                break;
            }
            open = self.lang.line(&self.line(row), open, &mut some);
            let here = some.drain(..);
            let here = here.map(|(r, tone)| (r.start + from..r.end + from, tone));
            out.extend(here.filter(|(r, _)| r.start < range.end && r.end > range.start));
            row += 1;
        }
        out
    }
}

impl InputHighlighter for Paint {
    fn language(&self) -> SharedString {
        "".into()
    }

    fn update(
        &mut self,
        edit: Option<InputEdit>,
        text: &Rope,
        _: bool,
        _: &mut Window,
        _: &mut Context<EditorState>,
    ) {
        self.take(edit, text);
    }

    fn styles(
        &self,
        range: &Range<usize>,
        inks: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let mut out = vec![];
        let mut at = range.start;
        for (span, tone) in self.spans(range) {
            let span = span.start.max(at)..span.end.min(range.end);
            if span.is_empty() {
                continue;
            }
            if at < span.start {
                out.push((at..span.start, HighlightStyle::default()));
            }
            at = span.end;
            out.push((span, inks.style(name(tone)).unwrap_or_default()));
        }
        if at < range.end {
            out.push((at..range.end, HighlightStyle::default()));
        }
        out
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_base::input::Point;

    fn paint(text: &str) -> Paint {
        let mut paint = Paint::new("a.rs").unwrap();
        paint.take(None, &Rope::from(text));
        paint
    }

    fn told(paint: &Paint, range: Range<usize>) -> Vec<(String, Tone)> {
        let all = paint.spans(&range).into_iter();
        all.map(|(r, tone)| (paint.text.slice(r).to_string(), tone))
            .collect()
    }

    #[test]
    fn a_comment_over_lines_is_painted_wherever_one_looks() {
        let text = "/*\nfn a\n*/\nfn b() {}\n";
        let painted = paint(text);
        assert_eq!(told(&painted, 3..8), [("fn a".to_owned(), Tone::Note)]);
        let words = told(&painted, 11..text.len());
        assert_eq!(words[0], ("fn".to_owned(), Tone::Word));
        // The runs cover all of what is asked for, in one line.
        let runs = painted.styles(&(0..text.len()), &Inks(Look::light()));
        assert_eq!(
            (runs[0].0.start, runs.last().unwrap().0.end),
            (0, text.len())
        );
        assert!(runs.windows(2).all(|w| w[0].0.end == w[1].0.start));
    }

    #[test]
    fn large_or_minified_source_stays_plain_until_it_shrinks() {
        let exact = "😀a\n".repeat(FILE_LIMIT / 4);
        assert!(!paint(&exact).plain);
        assert!(paint(&(exact + "a")).plain);
        let short = format!("fn a\n{}\nfn b\n", "😀".repeat(LINE_LIMIT / 2 - 1));
        let long = short.replacen("\nfn b", "ab\nfn b", 1);
        let mut painted = paint(&short);
        assert_eq!(told(&painted, 0..2)[0].1, Tone::Word);
        let change = |old: usize, new: usize| InputEdit {
            start_byte: short.len() - 6,
            old_end_byte: short.len() - 6 + old,
            new_end_byte: short.len() - 6 + new,
            start_position: Point::new(1, short.len() - 11),
            old_end_position: Point::new(1, short.len() - 11 + old),
            new_end_position: Point::new(1, short.len() - 11 + new),
        };
        painted.take(Some(change(0, 2)), &Rope::from(long.as_str()));
        assert!(painted.plain && painted.spans(&(0..long.len())).is_empty());
        assert_eq!(
            painted.styles(&(0..long.len()), &Inks(Look::light())).len(),
            1
        );
        painted.take(Some(change(2, 0)), &Rope::from(short.as_str()));
        assert_eq!(told(&painted, 0..2)[0].1, Tone::Word);
        assert!(paint(&"a".repeat(LINE_LIMIT)).plain);
        assert!(!paint(&"a".repeat(LINE_LIMIT - 1)).plain);
    }

    #[test]
    fn an_edit_is_read_from_its_line_on() {
        let mut painted = paint("fn a\nfn b\nfn c\n");
        assert_eq!(painted.open(3), Open::Nothing);
        assert_eq!(painted.opens.borrow().len(), 4);
        let edit = InputEdit {
            start_byte: 5,
            old_end_byte: 5,
            new_end_byte: 7,
            start_position: Point::new(1, 0),
            old_end_position: Point::new(1, 0),
            new_end_position: Point::new(1, 2),
        };
        painted.take(Some(edit), &Rope::from("fn a\n/*fn b\nfn c\n"));
        assert_eq!(painted.opens.borrow().len(), 2);
        assert_eq!(told(&painted, 12..16), [("fn c".to_owned(), Tone::Note)]);
    }

    /// A jump to the end of a long file waits for nothing.
    #[test]
    fn far_from_what_was_read_it_is_guessed_from_above() {
        let text = format!("/*\n{}*/\nfn b\n", "x\n".repeat(STEP * 2));
        let painted = paint(&text);
        let last = text.len() - 5..text.len();
        let row = STEP * 2 + 2;
        assert_eq!(painted.open(row), Open::Nothing);
        assert_eq!(painted.opens.borrow().len(), STEP + 1);
        assert_eq!(told(&painted, last.clone())[0].0, "fn");
        // It is caught up with while one looks.
        painted.open(row);
        assert_eq!(painted.opens.borrow().len(), row + 1);
        assert_eq!(told(&painted, last)[0].0, "fn");
    }
}
