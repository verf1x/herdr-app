//! Optional local typesetting for answers and Markdown documents.
//! Unrecognised input stays with the ordinary Markdown renderer. The plug-in
//! exposes the exact TeX to text selection and accessibility, not glyphs.
mod delimiters;
mod layout;
mod parse;

use super::Feed;
pub(super) use delimiters::dollars;
use gpui::{App, Context, SharedString, Window, div, prelude::*, px};
use gpui_base::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin,
};
use markdown::mdast::Node;
use std::hash::{DefaultHasher, Hash, Hasher};

impl Feed {
    pub fn render_math(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.math != active {
            self.math = active;
            self.prose.get_mut().clear_words();
            self.views.invalidate();
            self.list.remeasure_items(0..self.list.item_count());
            cx.notify();
        }
    }
}

struct Formula {
    block: bool,
    original: Option<SharedString>,
    width: f32,
}

/// Cached alongside the links of a paragraph so changing the layout or
/// scrolling does not repeat the scan for escaped delimiters.
pub(super) struct Syntax {
    pub text: SharedString,
    original: Option<SharedString>,
    revision: u64,
}

impl Syntax {
    pub fn new(source: &SharedString, dollars: bool) -> Option<Self> {
        let (text, original) = match delimiters::adapt(source) {
            Some(adapted) => (adapted.into(), Some(source.clone())),
            None if dollars => (source.clone(), None),
            None => return None,
        };
        let mut revision = DefaultHasher::new();
        original.hash(&mut revision);
        Some(Self {
            text,
            original,
            revision: revision.finish(),
        })
    }

    pub fn extensions(&self, width: f32) -> MarkdownExtensions {
        MarkdownExtensions::default()
            .raw_html(false)
            .parser_revision(self.revision)
            .plugin(Formula {
                block: false,
                original: self.original.clone(),
                width,
            })
            .plugin(Formula {
                block: true,
                original: self.original.clone(),
                width,
            })
    }
}

pub(super) fn fence(width: f32) -> MarkdownExtensions {
    MarkdownExtensions::default()
        .raw_html(false)
        .plugin(Formula {
            block: true,
            original: None,
            width,
        })
}

impl MarkdownPlugin for Formula {
    fn name(&self) -> &str {
        if self.block {
            "block-formula"
        } else {
            "inline-formula"
        }
    }
    fn is_block(&self) -> bool {
        self.block
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let position = node.position()?;
        let (source, offset) = self
            .original
            .as_ref()
            .map_or((cx.source(), 0), |s| (s.as_ref(), cx.offset()));
        let range = offset + position.start.offset..offset + position.end.offset;
        let raw = source.get(range.clone())?;
        let (body, plain) = match node {
            Node::InlineMath(math)
                if !self.block && delimiters::looks_like_math(source, range, &math.value) =>
            {
                (&math.value, raw)
            }
            Node::Math(math)
                if self.block
                    && (raw.trim_end().ends_with("$$") || raw.trim_end().ends_with(r"\]")) =>
            {
                (&math.value, raw)
            }
            Node::Code(code) if self.block && code.lang.as_deref() == Some("math") => {
                (&code.value, code.value.as_str())
            }
            _ => return None,
        };
        let expression = parse::parse(body)?;
        Some(
            MarkdownNode::new(self.name(), expression)
                .markdown(raw.to_owned())
                .text(plain.to_owned())
                .accessibility_label(body.clone()),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        window: &mut Window,
        _: &mut App,
    ) -> Option<InlineElement> {
        let style = context.text_style();
        let display = node.as_text().starts_with("$$") || node.as_text().starts_with(r"\[");
        let em = f32::from(context.font_size()) * if display { 1.10 } else { 1. };
        let shape = layout::Layout::new(node.data()?, style, em, window);
        if shape.width > self.width.max(100.) {
            return None;
        }
        let baseline = px(shape.above);
        let object = shape.draw(
            style.color,
            node.accessibility_name().to_owned(),
            display,
            node.source_range().map_or(0, |r| r.start),
        );
        Some(InlineElement::new(object).with_baseline(baseline))
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, _: &mut App) -> impl IntoElement {
        let style = window.text_style();
        let em = f32::from(style.font_size.to_pixels(window.rem_size())).max(14.) * 1.12;
        let shape = layout::Layout::new(node.data().expect("parsed formula"), &style, em, window);
        let fits = shape.width <= self.width;
        let pos = node.source_range().map_or(0, |r| r.start);
        div()
            .id(("formula", pos))
            .flex()
            .items_center()
            .py(px(8.))
            .max_w_full()
            .overflow_x_scroll()
            .when(fits, |d| d.justify_center())
            .child(shape.draw(style.color, node.accessibility_name().to_owned(), true, pos))
    }
}
