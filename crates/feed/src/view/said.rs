//! What the person said.

use super::bits::*;
use super::pictures::Shot;
use super::*;

impl Feed {
    fn letter(
        &self,
        index: usize,
        item: &str,
        id: &str,
        letter: &kit::Letter<'_>,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let kind = acts::letter_kind(letter.kind);
        let preview = match letter.next {
            Some("") => tr::CONTEXT.get().to_owned(),
            Some(next) => next.to_owned(),
            None => clip(letter.text, 140).replace('\n', " "),
        };
        let target = letter.chat.to_owned();
        let title = if letter.title.is_empty() {
            letter.chat
        } else {
            letter.title
        };
        let caption = small(look)
            .id(named(id, "caption"))
            .role(gpui::Role::Button)
            .aria_label(format!("{kind}, {title}"))
            .when(letter.broken, |d| d.aria_description(tr::BROKE_OFF.get()))
            .aria_expanded(open)
            .flex()
            .items_center()
            .gap(px(7.))
            .cursor_pointer()
            .hover(|s| s.text_color(look.text))
            .child(icon(
                if open {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                13.,
                look.dim,
            ))
            .child(crate::icons::glyph(
                crate::icons::agent_mark(letter.agent),
                15.,
                look.muted,
                look,
            ))
            .child(kind.to_owned())
            .child(
                div()
                    .id(named(id, "thread"))
                    .debug_selector(|| format!("letter-to-{id}"))
                    .min_w_0()
                    .truncate()
                    .text_color(look.text)
                    .hover(|s| s.underline())
                    .child(title.to_owned())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(FeedEvent::Thread(target.clone()));
                    })),
            )
            .when(letter.broken, |d| {
                d.child(
                    div()
                        .debug_selector(|| format!("letter-broken-{id}"))
                        .text_color(look.bad)
                        .child(tr::BROKE_OFF.get().to_owned()),
                )
            })
            .on_click(cx.listener(move |feed, _, _, cx| feed.flip(index, cx)));
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(caption)
            .when(open, |d| {
                d.child(self.told(item, id, letter.text, None, cx))
            })
            .when(!open, |d| {
                d.child(
                    div()
                        .id(named(id, "excerpt"))
                        .cursor_pointer()
                        .text_color(look.muted)
                        .truncate()
                        .debug_selector(|| format!("thread-preview: {preview}"))
                        .child(preview)
                        .on_click(cx.listener(move |feed, _, _, cx| feed.flip(index, cx))),
                )
            })
            .into_any_element()
    }

    pub(super) fn said(
        &self,
        index: usize,
        id: &str,
        at: Time,
        said: &Said,
        whole: Option<bool>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        if said.files.is_empty()
            && let Some(letter) = kit::Letter::parse(&said.text)
        {
            let open = whole.unwrap_or_else(|| letter.expanded());
            let panel = div()
                .mt(px(16.))
                .mb(px(8.))
                .p(px(12.))
                .rounded(px(10.))
                .border_1()
                .border_color(look.border)
                .bg(look.raised)
                .flex()
                .flex_col()
                .gap(px(8.));
            if letter.reports.is_empty() {
                return panel
                    .child(self.letter(index, id, id, &letter, open, cx))
                    .into_any_element();
            }
            // One fold and one selection for the entire turn, but separate
            // click targets, error states and markdown caches for each author.
            let parts = letter.reports.iter().enumerate().map(|(n, child)| {
                let key = format!("{id}-report-{n}");
                self.letter(index, id, &key, child, open, cx)
            });
            return panel.children(parts.collect::<Vec<_>>()).into_any_element();
        }
        let more = whole.map(|whole| {
            let words = match whole {
                true => tr::COLLAPSE.get(),
                false => tr::SHOW_IN_FULL.get(),
            };
            quiet(("more", index), look)
                .aria_label(words)
                .debug_selector(|| format!("long-message-{id}"))
                .aria_expanded(whole)
                .child(words.to_owned())
                .on_click(cx.listener(move |feed, _, _, cx| feed.flip(index, cx)))
        });
        let (pictures, files): (Vec<_>, Vec<_>) =
            said.files.iter().partition(|f| places::is_picture(f));
        let tall = if pictures.len() > 1 { 140. } else { 220. };
        let pictures = (!pictures.is_empty()).then(|| {
            let row = pictures.into_iter().map(|p| Shot::of(p)).collect();
            self.shots(row, at, tall, cx)
        });
        let files: Vec<_> = files
            .into_iter()
            .enumerate()
            .map(|(n, path)| {
                let open = path.clone();
                chip(named(id, &format!("file-{n}")), acts::name(path), look)
                    .debug_selector(|| format!("message-file-{n}"))
                    .on_mouse_up(gpui::MouseButton::Right, Self::file_menu(open.clone(), cx))
                    .on_click(cx.listener(move |feed, _, _, cx| feed.open(&open, cx)))
            })
            .collect();
        let late = (said.mid && said.reached == Reached::Sent).then(|| {
            let words = tr::AGENT_HASNT_READ_IT_YET.get();
            let why = tr::IT_READS_BETWEEN_ITS_STEPS_LONG.get();
            small(look)
                .id(named(id, "late"))
                .role(gpui::Role::Status)
                .aria_label(words)
                .aria_description(why)
                .debug_selector(|| format!("late-{id}"))
                .flex()
                .items_center()
                .gap(px(6.))
                .tooltip(says(why.to_owned()))
                .child(icon("clock", 12., look.dim))
                .child(words.to_owned())
        });
        let unsure = (said.reached == Reached::Unsure).then(|| {
            let words = tr::IT_IS_NOT_KNOWN_WHETHER_AGENT.get();
            let why = if said.mid {
                tr::WAIT_BEFORE_RESENDING
            } else {
                tr::DUPLICATE_IF_RESENT
            }
            .get();
            small(look)
                .id(named(id, "unsure"))
                .role(gpui::Role::Status)
                .aria_label(words)
                .aria_description(why)
                .debug_selector(|| format!("unsure-{id}"))
                .tooltip(says(why.to_owned()))
                .child(words.to_owned())
        });
        // One on its way can only be taken back from the queue.
        let can_rewrite = self.goes_back && !said.mid && said.turn.is_some();
        let mut acts = (said.reached != Reached::Sent).then(|| {
            let words = said.text.clone();
            let tip = tr::COPY.get();
            let copy = (!words.is_empty()).then(|| {
                let key: SharedString = format!("{id}-said").into();
                self.copy_button(key, tip, look, cx, move |_| words.clone())
            });
            let anew =
                can_rewrite.then(|| {
                    let message = Message {
                        id: id.to_owned(),
                        text: said.text.clone(),
                        files: said.files.clone(),
                        now: false,
                    };
                    let tip = tr::EDIT_AND_START_FROM_HERE.get();
                    button(named(id, "rewrite"), "pencil", tip, look)
                        .debug_selector(|| format!("rewrite-{}", message.id))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(FeedEvent::Rewrite(message.clone()))
                        }))
                });
            div()
                .flex()
                .gap(px(2.))
                .h(px(26.))
                .flex_none()
                .invisible()
                .group_hover("said", |s| s.visible())
                .children(copy)
                .children(anew)
        });
        let below = match (acts.is_some(), said.text.is_empty()) {
            (false, _) => 10.,
            (true, true) => 0.,
            // The answer supplies the other half of the 12px gap in Kit.
            (true, false) => 6.,
        };
        div()
            .group("said")
            .debug_selector(|| format!("said-{id}"))
            .flex()
            .flex_col()
            .items_end()
            .gap(px(7.))
            .pt(px(turn::BEFORE_MESSAGE))
            .pb(px(below))
            .children(pictures)
            .when(!files.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .gap_2()
                        .children(files),
                )
            })
            .when(!said.text.is_empty(), |d| {
                let words = self.told(id, id, &said.text, whole, cx);
                // Allow space for the actual buttons and the gap beside them.
                let reserve = acts
                    .as_ref()
                    .map_or(0., |_| if can_rewrite { 60. } else { 32. });
                let bubble = div()
                    .debug_selector(|| format!("bubble-{id}"))
                    .min_w(px(bubble_floor(
                        f32::from(self.size.width),
                        &said.text,
                        reserve,
                    )))
                    .max_w(relative(0.82))
                    .px(px(14.))
                    .py(px(9.))
                    .rounded(px(16.))
                    .bg(bubble_fill(look))
                    .line_height(px(22.))
                    .child(words)
                    .children(more);
                match acts.take() {
                    Some(tools) => d.child(
                        div()
                            .flex()
                            .w_full()
                            .justify_end()
                            .items_end()
                            .gap(px(6.))
                            .child(tools.mb(px(5.)))
                            .child(bubble),
                    ),
                    None => d.child(bubble),
                }
            })
            .children(late)
            .children(unsure)
            .children(acts.map(|tools| tools.my(px(-4.))))
            .into_any_element()
    }
}

fn bubble_fill(look: Look) -> gpui::Hsla {
    if look.stillglass {
        gpui::rgba(0xffffff19).into()
    } else {
        look.raised
    }
}

/// Markdown may report the width it wrapped to before the window grew.
/// Measure from the source line, independently of the files above it.
fn bubble_floor(width: f32, text: &str, reserve: f32) -> f32 {
    let room = width.min(WIDTH) - 2. * SIDE;
    let cap = (room * 0.82).min(room - reserve).max(0.);
    let mut longest = 0;
    for line in text.lines() {
        let n = line.trim().chars().take(100).count();
        longest = longest.max(n);
        if 28. + 6. * longest as f32 >= cap {
            return cap;
        }
    }
    cap.min(28. + 6. * longest as f32)
}

/// One new line is a new line in a message of the person, not a space.
pub(super) fn hard_breaks(text: &str) -> String {
    let (mut out, mut code) = (String::new(), false);
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let fence = line.trim_start().starts_with("```");
        code ^= fence;
        out.push_str(line);
        let Some(next) = lines.peek() else { break };
        if !code && !fence && !line.trim().is_empty() && !next.trim().is_empty() {
            out.push_str("  ");
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_stillglass_tints_the_message_bubble() {
        let mut look = Look::dark();
        assert_eq!(bubble_fill(look), look.raised);
        look.stillglass = true;
        let tint: gpui::Hsla = gpui::rgba(0xffffff19).into();
        assert_eq!(bubble_fill(look), tint);
    }

    #[test]
    fn a_wrapped_message_grows_with_the_column() {
        let words = "доставка ".repeat(70);
        let narrow = bubble_floor(345., &words, 60.);
        let wide = bubble_floor(768., &words, 60.);
        assert!(wide > 2. * narrow);
        assert_eq!(wide, bubble_floor(1800., &format!("Site\n{words}"), 60.));
        assert_eq!(narrow, bubble_floor(345., &words, 60.));
        assert_eq!(bubble_floor(0., "OK", 60.), 0.);
        assert_eq!(bubble_floor(760., &"OK\n".repeat(12), 60.), 40.);
    }
    #[test]
    fn a_pending_message_uses_the_full_narrow_bubble_cap() {
        let words = "delivery plan ".repeat(8);
        assert_eq!(bubble_floor(280., &words, 0.), (280. - 2. * SIDE) * 0.82);
        assert_eq!(bubble_floor(280., &words, 60.), 188.);
    }

    #[test]
    fn a_new_line_stays_one_in_a_message() {
        assert_eq!(hard_breaks("a\nb\n\nc"), "a  \nb\n\nc");
        assert_eq!(
            hard_breaks("a\n```\nx\ny\n```\nb"),
            "a  \n```\nx\ny\n```\nb"
        );
    }
}
