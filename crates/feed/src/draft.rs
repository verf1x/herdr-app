//! Source-preserving Markdown for a draft. It is parsed off the UI thread.
//! No links, images or other document elements are opened for a draft.
use crate::look::Look;
use gpui::{FontStyle, FontWeight, HighlightStyle, StrikethroughStyle, UnderlineStyle, px};
use gpui_base::input::TextDecoration;
use markdown::{ParseOptions, mdast::Node};

const LIMIT: usize = 32 * 1024;
const MARKS: usize = 256;

/// Very large pastes and pathological nesting must not affect typing.
pub fn can_style_draft(text: &str) -> bool {
    text.len() <= LIMIT
        && text.bytes().any(|b| {
            matches!(
                b,
                b'#' | b'*' | b'_' | b'`' | b'~' | b'[' | b'>' | b'=' | b'-'
            )
        })
}

pub fn draft_styles(text: &str, look: Look) -> Vec<TextDecoration> {
    if !can_style_draft(text)
        || text.lines().any(|line| {
            line.bytes()
                .filter(|b| matches!(b, b'>' | b'['))
                .nth(64)
                .is_some()
        })
    {
        return Vec::new();
    }
    let Ok(root) = markdown::to_mdast(text, &ParseOptions::gfm()) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    let mut stack = vec![&root];
    while let Some(node) = stack.pop() {
        if result.len() >= MARKS {
            break;
        }
        if let Some(children) = node.children() {
            stack.extend(children.iter().rev());
        }
        let Some(position) = node.position() else {
            continue;
        };
        let range = position.start.offset..position.end.offset;
        let mut style = HighlightStyle::default();
        match node {
            Node::Heading(_) => {
                style.font_weight = Some(FontWeight::BOLD);
                style.color = Some(look.works);
            }
            Node::Strong(_) => style.font_weight = Some(FontWeight::BOLD),
            Node::Emphasis(_) => style.font_style = Some(FontStyle::Italic),
            Node::Delete(_) => {
                style.strikethrough = Some(StrikethroughStyle {
                    thickness: px(1.),
                    ..Default::default()
                })
            }
            Node::InlineCode(_) | Node::Code(_) => {
                style.color = Some(look.good);
                style.background_color = Some(look.hover);
            }
            Node::Link(_) | Node::LinkReference(_) | Node::Image(_) | Node::ImageReference(_) => {
                style.color = Some(look.works);
                style.underline = Some(UnderlineStyle {
                    thickness: px(1.),
                    ..Default::default()
                });
            }
            Node::Blockquote(_) => style.color = Some(look.muted),
            _ => continue,
        }
        if !range.is_empty() && text.get(range.clone()).is_some() {
            result.push(TextDecoration::new(range, style));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_draft_source_ranges_work_in_both_themes_with_unicode_and_fences() {
        let text = "# Магазин 🛒\n\n**Cart** *item* ~~old~~ `value` [help](shop.md)\n\n> Quote\n\n```rs\n**literal**\n```";
        for look in [Look::light(), Look::dark()] {
            let ranges = draft_styles(text, look);
            let style = |source: &str| {
                ranges
                    .iter()
                    .find(|r| &text[r.range.clone()] == source)
                    .unwrap_or_else(|| panic!("{source} {ranges:?}"))
                    .style
            };
            assert_eq!(style("# Магазин 🛒").color, Some(look.works));
            assert_eq!(style("**Cart**").font_weight, Some(FontWeight::BOLD));
            assert_eq!(style("*item*").font_style, Some(FontStyle::Italic));
            assert!(style("~~old~~").strikethrough.is_some());
            assert!(style("[help](shop.md)").underline.is_some());
            assert_eq!(style("`value`").color, Some(look.good));
            assert_eq!(style("> Quote").color, Some(look.muted));
            assert_eq!(style("```rs\n**literal**\n```").color, Some(look.good));
            assert!(
                !ranges
                    .iter()
                    .any(|d| &text[d.range.clone()] == "**literal**")
            );
        }
    }

    #[test]
    fn draft_styles_are_bounded_and_unfinished_or_escaped_words_stay_plain() {
        let look = Look::light();
        for plain in [
            "plain text",
            "**not yet",
            "\\*literal\\*",
            &">".repeat(1000),
            &"**long** ".repeat(6000),
        ] {
            assert!(draft_styles(plain, look).is_empty());
        }
        assert_eq!(draft_styles(&"**word** ".repeat(500), look).len(), MARKS);
    }
}
