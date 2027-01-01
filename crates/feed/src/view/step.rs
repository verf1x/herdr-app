//! What the agent did, in one line and unfolded.

use super::bits::*;
use super::*;
mod log;
mod run;

/// Lines from each end of plain tool details.
const ENDS: usize = 30;
/// Lines of a change that are shown.
const LINES: usize = 60;

impl Feed {
    pub(super) fn worked(
        &self,
        index: usize,
        row: Row,
        open: bool,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let info = self.rows.activity(row);
        let words = match time(self.rows.turn(row.place)) {
            // What it began goes on, whatever was said since.
            Some(_) if info.background => {
                let since = self.rows.item(row.place).map_or(0, |i| i.at);
                let ms = now().saturating_sub(since);
                format!("{} {}", tr::WORKS_FOR.get(), running(ms))
            }
            Some((ms, _)) if ms > 0 => {
                format!("{} {}", tr::WORKED_FOR.get(), took(ms))
            }
            _ => info.label.clone(),
        };
        let mark = if open {
            "chevron-down"
        } else {
            "chevron-right"
        };
        let line = quiet(("worked", index), look)
            .aria_label(words.clone())
            .aria_expanded(open)
            .debug_selector(|| format!("worked: {words}"))
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(5.))
            .h(px(26.))
            .child(div().min_w_0().truncate().child(words))
            .child(icon(mark, 12., look.dim))
            .tooltip(says(info.label.clone()))
            .on_click(cx.listener(move |feed, _, _, cx| feed.flip(index, cx)));
        div().flex().items_center().child(line).into_any_element()
    }

    /// An action in one line. `works`: it goes on.
    pub(super) fn line(
        &self,
        index: usize,
        mark: &str,
        words: String,
        works: bool,
        look: Look,
    ) -> Stateful<gpui::Div> {
        let mark = match works {
            true => spinner(13., look.works).into_any_element(),
            false => icon(mark, 13., look.dim).into_any_element(),
        };
        div()
            .id(("line", index))
            .role(gpui::Role::Button)
            .aria_label(words.clone())
            .debug_selector(|| format!("line: {words}"))
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(26.))
            .mx(px(-6.))
            .px(px(6.))
            .rounded(px(7.))
            .cursor_pointer()
            .text_size(px(13.))
            .text_color(look.muted)
            .hover(|s| s.bg(look.hover).text_color(look.text))
            .child(mark)
            .child(div().min_w_0().truncate().child(self.marked(words, look)))
    }

    pub(super) fn step(
        &self,
        index: usize,
        item: &Item,
        open: bool,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Body::Step(step) = &item.body else {
            let words = tr::THINKING.get().to_owned();
            return self
                .line(index, "brain", words, false, look)
                .aria_expanded(open)
                .on_click(cx.listener(move |feed, _, _, cx| feed.flip(index, cx)))
                .into_any_element();
        };
        if let Act::Agent { .. } = step.act {
            return self.kid(index, item, step, look, cx);
        }
        let (mark, mut words) = run::title(&step.act, &self.folder);
        if step.edits.len() > 1 && !matches!(step.act, Act::Run { .. }) {
            words = format!("{}: {}", tr::EDITED_FILES.get(), step.edits.len());
        }
        let works = step.state == StepState::Runs && !step.back;
        let sum = |count: fn(&Edit) -> u32| step.edits.iter().map(count).sum::<u32>();
        let (added, removed) = (sum(|e| e.added), sum(|e| e.removed));
        let tail = |color: Hsla, words: String| {
            div()
                .debug_selector(|| format!("tail: {words}"))
                .flex_none()
                .text_size(px(SMALL))
                .text_color(color)
                .child(words)
        };
        let state = match step.state {
            StepState::Failed => Some((look.dim, tr::FAILED.get())),
            StepState::Stopped => Some((look.dim, tr::STOPPED_LOWER.get())),
            StepState::Runs if step.back => Some((look.dim, tr::IN_BACKGROUND.get())),
            _ => None,
        };
        // The last that is heard of it while it goes on.
        let news = (step.state == StepState::Runs)
            .then(|| log::news(&step.out))
            .flatten();
        // There is nothing to unfold in what was only read.
        let reads = match &step.act {
            Act::Read { path } if step.pictures.is_empty() && step.state != StepState::Failed => {
                Some(path.clone())
            }
            _ => None,
        };
        let menu = match &step.act {
            Act::Read { path } | Act::Edit { path } | Act::Write { path } => Some(path.clone()),
            _ => None,
        };
        let exact = run::purpose(&step.act).map(|name| std::mem::replace(&mut words, name.into()));
        self.line(index, mark, words, works, look)
            .when(reads.is_none(), |d| d.aria_expanded(open))
            .when_some(exact, |d, command| {
                d.aria_description(command.clone())
                    .tooltip(says(command.clone()))
                    .child(
                        small(look)
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .debug_selector(|| format!("command: {command}"))
                            .child(self.marked(command, look)),
                    )
            })
            .when_some(menu, |d, path| {
                d.on_mouse_up(gpui::MouseButton::Right, Self::file_menu(path, cx))
            })
            .on_click(cx.listener(move |feed, _, _, cx| match &reads {
                Some(path) => feed.open(path, cx),
                None => feed.flip(index, cx),
            }))
            .when(added > 0, |d| d.child(tail(look.good, format!("+{added}"))))
            .when(removed > 0, |d| {
                d.child(tail(look.bad, format!("−{removed}")))
            })
            .children(news.map(|words| {
                div()
                    .debug_selector(|| format!("news: {words}"))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(SMALL))
                    .text_color(look.dim)
                    .child(words)
            }))
            .children(state.map(|(color, words)| tail(color, words.to_owned())))
            .into_any_element()
    }

    /// `task`: of a sub-agent, whether what it was asked is unfolded.
    pub(super) fn detail(
        &self,
        index: usize,
        item: &Item,
        task: Option<bool>,
        look: Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Body::Step(step) = &item.body else {
            return div().into_any_element();
        };
        let under = || div().pl(px(21.)).pt(px(2.)).pb(px(8.));
        if let Act::Agent { .. } = step.act {
            let parts = self.kid_detail(index, item, step, task == Some(true), look, cx);
            return under().child(frame(look).child(parts)).into_any_element();
        }
        let command = log::command(step);
        let asked = match &step.act {
            Act::Other { input, .. } if !input.is_empty() => Some(input),
            Act::Picture { prompt } if !prompt.is_empty() => Some(prompt),
            Act::Tell { text, .. } => Some(text),
            _ => None,
        };
        let page = match &step.act {
            Act::Plan { text } => Some(text.clone()),
            _ => None,
        };
        let told = match &step.act {
            Act::Ask { questions, answers } => questions
                .iter()
                .map(|q| {
                    let answer = answers.iter().find(|a| a.0 == *q);
                    let answer = answer.map_or(String::new(), |a| format!("\n→ {}", a.1));
                    format!("{q}{answer}")
                })
                .collect::<Vec<_>>()
                .join("\n\n"),
            _ => String::new(),
        };
        let path = match &step.act {
            Act::Read { path } | Act::Edit { path } | Act::Write { path } => Some(path.clone()),
            _ => None,
        };
        let output = !step.out.is_empty()
            && !matches!(step.act, Act::Ask { .. } | Act::Plan { .. })
            && (command.is_some() || step.edits.is_empty() || step.state == StepState::Failed);
        let nothing = asked.is_none()
            && page.is_none()
            && told.is_empty()
            && path.is_none()
            && step.edits.is_empty()
            && !output;
        if nothing && command.is_none() && !step.pictures.is_empty() {
            return under().child(self.made(item, cx)).into_any_element();
        }
        let words = match step.state {
            _ if !nothing => None,
            StepState::Runs => Some(tr::STILL_RUNNING.get()),
            _ => Some(tr::NO_OUTPUT.get()),
        };
        let open = path.map(|path| {
            let words = tr::OPEN_FILE.get();
            quiet(named(&item.id, "open"), look)
                .aria_label(words)
                .debug_selector(|| "open-file".into())
                .child(words)
                .on_mouse_up(gpui::MouseButton::Right, Self::file_menu(path.clone(), cx))
                .on_click(cx.listener(move |feed, _, _, cx| feed.open(&path, cx)))
        });
        let frame = frame(look)
            .debug_selector(|| "step-frame".into())
            .when(page.is_some(), |d| {
                d.debug_selector(|| "plan-detail".into())
            })
            .children(command.map(|_| self.log_pane(index, item, true, look, window, cx)))
            .children(asked.map(|text| {
                let shown = if self.sought.as_ref().is_some_and(|p| p.is_in(text)) {
                    text.clone()
                } else {
                    ends(text)
                };
                code(look.text).child(self.marked(shown, look))
            }))
            .children(page.map(|text| self.markdown(named(&item.id, "page"), text, cx)))
            .when(!told.is_empty(), |d| {
                d.child(
                    div()
                        .debug_selector(|| format!("answers: {told}"))
                        .child(self.marked(told, look)),
                )
            })
            .children(
                step.edits
                    .iter()
                    .map(|e| change(e, &self.folder, look, LINES)),
            )
            .when(output, |d| {
                d.child(self.log_pane(index, item, false, look, window, cx))
            })
            .children(words.map(|w| {
                div()
                    .debug_selector(|| format!("says: {w}"))
                    .text_color(look.dim)
                    .child(w.to_owned())
            }))
            .children(open.map(|open| div().flex().child(open)));
        under()
            .child(frame)
            .when(!step.pictures.is_empty(), |d| d.child(self.made(item, cx)))
            .into_any_element()
    }
}

fn frame(look: Look) -> gpui::Div {
    div()
        .p(px(11.))
        .flex()
        .flex_col()
        .gap(px(9.))
        .rounded(px(10.))
        .border_1()
        .border_color(look.border)
        .text_size(px(13.))
}

pub(super) fn code(color: Hsla) -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .font_family(mono())
        .text_size(px(crate::look::code_size()))
        .line_height(px(crate::look::code_size() + 6.))
        .text_color(color)
}

/// Changed lines of a file.
pub fn change(edit: &Edit, folder: &str, look: Look, limit: usize) -> gpui::Div {
    let lines = edit.lines.iter().take(limit).map(|line| {
        let (mark, color) = match line.mark {
            Mark::Added => ("+", Some(look.good)),
            Mark::Removed => ("−", Some(look.bad)),
            Mark::Same => (" ", None),
            Mark::Gap => ("⋯", None),
        };
        div()
            .flex()
            .items_start()
            .px(px(5.))
            .when_some(color, |d, c| d.bg(c.opacity(0.12)))
            .child(
                div()
                    .w(px(14.))
                    .flex_none()
                    .text_color(color.unwrap_or(look.dim))
                    .child(mark),
            )
            .child(div().flex_1().min_w_0().child(line.text.clone()))
    });
    let rest = edit.lines.len().saturating_sub(limit);
    div()
        .w_full()
        .font_family(mono())
        .text_size(px(crate::look::code_size()))
        .line_height(px(crate::look::code_size() + 6.))
        .child(
            div()
                .pb(px(4.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(look.dim)
                .debug_selector(|| format!("edit-file: {}", edit.path))
                .child(acts::short(&edit.path, folder)),
        )
        .children(lines)
        .when(rest > 0, |d| {
            let words = format!("{} {rest}", tr::MORE_LINES.get());
            d.child(
                div()
                    .debug_selector(|| format!("says: {words}"))
                    .text_color(look.dim)
                    .child(words),
            )
        })
}

/// A long output from both its ends.
pub(super) fn ends(text: &str) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    let Some(left) = lines.len().checked_sub(2 * ENDS).filter(|n| *n > 0) else {
        return lines.join("\n");
    };
    let words = format!("… {left} {} …", tr::MORE.get());
    [
        &lines[..ENDS],
        &[words.as_str()],
        &lines[lines.len() - ENDS..],
    ]
    .concat()
    .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_output_is_shown_from_both_ends() {
        let text: String = (0..100).map(|n| format!("{n}\n")).collect();
        let shown = ends(&text);
        let lines: Vec<&str> = shown.lines().collect();
        assert_eq!(
            (lines.len(), lines[30], lines[60]),
            (61, "… 40 more …", "99")
        );
        assert_eq!(ends("a\nb\n"), "a\nb");
    }
}
