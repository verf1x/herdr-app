//! Inline references keep the exact text that the agent will receive.
//! The saved annotations only decorate matching ranges in this draft.
use super::*;
use gpui_base::input::{InlineToken, InlineTokenSpan, InputContent};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Chip {
    start: usize,
    id: String,
    text: String,
    label: String,
}

impl From<&InlineTokenSpan> for Chip {
    fn from(span: &InlineTokenSpan) -> Self {
        let token = span.token();
        Self {
            start: span.range().start,
            id: token.id().to_string(),
            text: token.text().to_string(),
            label: token.label().to_string(),
        }
    }
}

pub(super) fn attachment_label(path: &str) -> String {
    acts::name(&feed::places::slash(path)).to_owned()
}

pub(crate) fn file(path: &str, text: &str) -> InlineToken {
    InlineToken::new(format!("file:{path}"), text.to_owned())
        .with_label(attachment_label(path))
}

#[test]
fn attachment_labels_ignore_trailing_separators() {
    for path in ["/shop/notes/", r"C:\shop\notes\", "C:/shop/notes/"] {
        assert_eq!(file(path, path).label().as_str(), "notes");
    }
    #[cfg(unix)]
    assert_eq!(file(r"/shop/tea\milk", "ref").label().as_str(), r"tea\milk");
}

fn terminal_file(span: &InlineTokenSpan) -> Option<&str> {
    span.token().id().strip_prefix("terminal-file:")
}

pub(super) fn attached(input: &TextareaState, draft: &mut Draft) {
    draft.attach(
        input
            .tokens()
            .iter()
            .filter_map(terminal_file)
            .map(str::to_owned),
    );
}

impl Composer {
    pub(super) fn saved_chips(&self, cx: &App) -> Vec<Chip> {
        self.field
            .read(cx)
            .tokens()
            .iter()
            .map(Chip::from)
            .collect()
    }

    pub(super) fn restore_chips(&mut self, text: String, cx: &App) -> InputContent {
        let model = self.model.read(cx);
        let mut content = InputContent::new(text);
        if model.edit().is_some() {
            return content;
        }
        let key = model.desk.page.chat().unwrap_or_default();
        let Some(chips) = model.desk.kept.chips.get(key) else {
            return content;
        };
        let original = content.text().clone();
        for chip in chips {
            let at = chip.start..chip.start.saturating_add(chip.text.len());
            if original.get(at.clone()) != Some(chip.text.as_str()) {
                continue;
            }
            if let Some(path) = chip.id.strip_prefix("terminal-file:")
                && !self.files.iter().any(|p| p == path)
            {
                continue;
            }
            let token =
                InlineToken::new(chip.id.clone(), chip.text.clone()).with_label(chip.label.clone());
            let Ok(with) = content.with_token(at, token) else {
                // Older or incompatible saved data must never lose the text.
                return InputContent::new(original);
            };
            content = with;
        }
        // A terminal attachment travels with its token through undo and
        // redo. Other files stay in the separate attachment tray.
        for path in content.tokens().iter().filter_map(terminal_file) {
            self.files.retain(|p| p != path);
        }
        content
    }

    pub(super) fn with_chips(&self, look: Look, cx: &mut Context<Self>) -> Textarea {
        let weak = cx.entity().downgrade();
        Textarea::new(&self.field)
            .token(move |span, _, _| {
                let token = span.token();
                let kind = token.id().split_once(':').map(|t| t.0).unwrap_or_default();
                let glyph = match kind {
                    "thread" | "comment" => "message-square",
                    "delegate" => "sparkles",
                    "terminal" | "terminal-file" => "terminal",
                    _ => "file-text",
                };
                let label = token.label().clone();
                let width = span.available_width().min(px(254.)).max(px(28.));
                div()
                    .id(("chip", span.range().start))
                    .debug_selector(|| format!("inline: {label}"))
                    .role(gpui::Role::Button)
                    .aria_label(label.clone())
                    .aria_description(token.text().to_string())
                    .tooltip(feed::says(token.text().trim().to_owned()))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(5.))
                    .max_w(width)
                    .h(span.line_height())
                    .rounded(px(5.))
                    .bg(if span.is_selected() {
                        look.selected
                    } else {
                        look.hover
                    })
                    .text_color(look.text)
                    .text_size(px(12.5))
                    .when(kind != "terminal", |d| d.cursor_pointer())
                    .child(icon(glyph, 13., look.works))
                    .child(div().min_w_0().truncate().child(label))
            })
            .on_token_click(move |event, _, cx| {
                let _ = weak.update(cx, |composer, cx| {
                    let field = composer.field.read(cx);
                    if field
                        .tokens()
                        .iter()
                        .any(|s| s.range() == event.range() && s.token() == event.token())
                    {
                        composer.open_chip(event.token(), cx);
                    }
                });
            })
    }

    fn open_chip(&self, token: &InlineToken, cx: &mut Context<Self>) {
        let Some((kind, target)) = token.id().split_once(':') else {
            return;
        };
        self.model.update(cx, |model, cx| match kind {
            "file" | "terminal-file" => {
                let Some(root) = model.root() else { return };
                let path = if feed::places::absolute(target) {
                    target.to_owned()
                } else {
                    client::place::wire(&std::path::Path::new(&root).join(target))
                };
                model.open_file(&path, None, None, cx);
            }
            "thread" => {
                if let Some((opened, chat)) = target.split_once(':')
                    && let Some(row) = model.desk.row(chat)
                    && opened.parse().ok() == Some(row.opened)
                {
                    model.go(Page::Chat(chat.to_owned()), cx);
                }
            }
            "comment" => {
                if let Some(note) = model.desk.kept.notes.all.iter().find(|n| n.id == target) {
                    let path = client::place::wire(&note.file());
                    model.open_file(&path, Some((note.from, note.to)), None, cx);
                }
            }
            "delegate" => model.say(token.text().to_string(), cx),
            _ => {}
        });
    }
}

pub(crate) struct Choice {
    pub title: String,
    pub about: String,
    pub icon: &'static str,
    source: Source,
}

enum Source {
    Attached(String),
    Comment(Note),
    Thread {
        chat: String,
        opened: Time,
        session: Option<String>,
    },
}

fn location(note: &Note) -> String {
    if note.from == note.to {
        format!("{}:{}", note.path, note.from)
    } else {
        format!("{}:{}-{}", note.path, note.from, note.to)
    }
}

impl Composer {
    pub(crate) fn references(&self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let mut entries = self
            .files
            .iter()
            .map(|path| Choice {
                title: attachment_label(path),
                about: path.clone(),
                icon: "file-text",
                source: Source::Attached(path.clone()),
            })
            .collect::<Vec<_>>();
        entries.extend(self.notes(cx).into_iter().map(|note| Choice {
            title: prompts::single_line(&note.text, 120),
            about: location(&note),
            icon: "message-square",
            source: Source::Comment(note),
        }));
        entries.extend(
            model
                .desk
                .rows()
                .iter()
                .filter(|row| {
                    model.desk.page.chat() != Some(&row.chat)
                        && row.terminal.is_none()
                        && !snapshot::is_view(&row.chat)
                })
                .map(|row| Choice {
                    title: crate::words::called(&row.title),
                    about: format!("{} · {}", row.folder, row.chat),
                    icon: "message-square-plus",
                    source: Source::Thread {
                        chat: row.chat.clone(),
                        opened: row.opened,
                        session: row.session.clone(),
                    },
                }),
        );
        crate::find::references(&self.model, cx.entity().downgrade(), entries, window, cx);
    }

    pub(crate) fn insert_reference(
        &mut self,
        choice: &Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The text is sent and copied verbatim. Keep the comment body in
        // the review tray so removing it there still prevents sending it.
        let token = match &choice.source {
            Source::Attached(path) if self.files.contains(path) => {
                file(path, &self.separated(&format!("@{path}"), cx))
            }
            Source::Comment(note) if self.notes(cx).contains(note) => {
                let spot = location(note);
                InlineToken::new(
                    format!("comment:{}", note.id),
                    self.separated(&format!("@{spot}"), cx),
                )
                .with_label(spot)
            }
            Source::Thread {
                chat,
                opened,
                session,
            } => {
                let Some(row) = self.model.read(cx).desk.row(chat) else {
                    return;
                };
                if row.opened != *opened || row.session != *session || row.terminal.is_some() {
                    return;
                }
                let title = crate::words::called(&row.title);
                let text = self.separated(&format!("{title} [thread {chat}]"), cx);
                InlineToken::new(format!("thread:{opened}:{chat}"), text).with_label(title)
            }
            _ => return,
        };
        self.insert_chip(token, window, cx);
    }

    fn separated(&self, words: &str, cx: &App) -> String {
        let field = self.field.read(cx);
        let selection = field.selected_range();
        let text = field.value();
        let left = if text[..selection.start]
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace())
        {
            " "
        } else {
            ""
        };
        let right = if text[selection.end..].starts_with(char::is_whitespace) {
            ""
        } else {
            " "
        };
        format!("{left}{words}{right}")
    }

    fn insert_chip(
        &mut self,
        token: InlineToken,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .field
            .update(cx, |field, cx| field.replace_with_token(token, window, cx))
            .is_err()
        {
            return false;
        }
        self.typed(window, cx);
        self.focus(window, cx);
        true
    }
}

impl Composer {
    pub(super) fn terminal_quote(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = tr::TERMINAL.get();
        let field = self.field.read(cx);
        let at = field.selected_range().start;
        let mut quote = String::new();
        if at != 0 && !field.value()[..at].ends_with('\n') {
            quote.push('\n');
        }
        let start = at + quote.len();
        quote.push_str(title);
        quote.push_str(":\n");
        if text.chars().nth(LONG - 1).is_none() {
            for line in text.lines() {
                quote.push_str("> ");
                quote.push_str(line);
                quote.push('\n');
            }
            quote.push('\n');
            if quote.chars().nth(LONG - 1).is_none() {
                self.field.update(cx, |field, cx| {
                    field.replace(quote, window, cx);
                    let token = InlineToken::new("terminal:quote", title);
                    if let Ok(content) = field
                        .content()
                        .with_token(start..start + title.len(), token)
                    {
                        let _ = field.set_tokens(content, cx);
                    }
                });
                self.typed(window, cx);
                self.focus(window, cx);
                return;
            }
        }
        let Some(path) = self.model.update(cx, |m, cx| m.keep_paste(text, cx)) else {
            return;
        };
        let token = InlineToken::new(
            format!("terminal-file:{path}"),
            self.separated(&format!("@{path}"), cx),
        )
        .with_label(format!("{title} · .txt"));
        if !self.insert_chip(token, window, cx) {
            let _ = std::fs::remove_file(path);
        }
    }
}
