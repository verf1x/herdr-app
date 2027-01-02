//! A sub-agent: one row that says what it does now, and unfolded its task, its
//! last steps and its report.

use super::bits::*;
use super::*;

/// Steps that are shown of it.
const KIDS: usize = 40;

fn token_detail(total: u64) -> String {
    format!("{} · {total}", tr::TOKENS.get())
}

/// What a sub-agent answers with, in one line without its markup.
fn first_words(report: &str) -> String {
    let line = report.lines().find(|l| !l.trim().is_empty());
    let line = line.unwrap_or_default().replace(['#', '*', '`'], "");
    acts::line(line.trim(), 120)
}

impl Feed {
    pub(super) fn kid(
        &self,
        index: usize,
        item: &Item,
        step: &Step,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let runs = step.state == StepState::Runs;
        let job = self.head.jobs.iter().find(|j| j.item == item.id);
        let job = job.filter(|_| runs);
        let news = match (step.state, step.inner.last().map(|i| &i.what)) {
            (StepState::Failed, _) => tr::ERROR.get().to_owned(),
            (StepState::Stopped, _) => tr::STOPPED.get().to_owned(),
            (StepState::Done, _) => first_words(&step.out),
            (StepState::Runs, last) => match (job, last) {
                (Some(job), _) if !job.now.is_empty() => acts::line(&job.now, 120),
                (_, Some(InnerWhat::Says { text })) => acts::line(text, 120),
                (_, Some(InnerWhat::Does(act))) => acts::title(act, &self.folder).1,
                _ => String::new(),
            },
        };
        let color = match step.state {
            StepState::Failed => look.bad,
            _ => look.dim,
        };
        let steps = (step.count > 0).then(|| tr::STEPS_COUNT.show(step.count as u64));
        let usage = job.and_then(|j| j.tokens).map(|total| {
            let count = if total < 1000 {
                total.to_string()
            } else {
                crate::lang::tokens(total)
            };
            (
                format!("{} · {count}", tr::TOKENS.get()),
                token_detail(total),
            )
        });
        let ms = match runs {
            true => Some(now().saturating_sub(item.at)),
            false => item.end.map(|end| end.saturating_sub(item.at)),
        };
        let time = ms.filter(|ms| *ms >= 1_000).map(took);
        let (mark, words) = acts::title(&step.act, &self.folder);
        let stop = job.map(|job| {
            let tip = tr::STOP_SUBAGENT.get();
            let id = job.id.clone();
            button(named(&item.id, "stop"), "square", tip, look)
                .debug_selector(|| format!("stop-{id}"))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(FeedEvent::StopJob(id.clone()));
                }))
        });
        let small = |words: String| {
            div()
                .debug_selector(|| format!("kid: {words}"))
                .flex_none()
                .text_size(px(SMALL))
                .text_color(look.dim)
                .child(words)
        };
        self.line(index, mark, words, runs, look)
            .h(px(30.))
            .on_click(cx.listener(move |feed, _, _, cx| feed.flip(index, cx)))
            .child(small(tr::SUBAGENT.get().to_owned()))
            .child(
                div()
                    .debug_selector(|| format!("news: {news}"))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(SMALL))
                    .text_color(color)
                    .child(news),
            )
            .children(steps.map(small))
            .when_some(usage, |d, (amount, detail)| {
                d.aria_description(detail.clone()).child(
                    small(amount)
                        .id(named(&item.id, "tokens"))
                        .tooltip(says(detail)),
                )
            })
            .children(time.map(small))
            .children(stop)
            .into_any_element()
    }

    /// `task`: what it was asked is unfolded too.
    pub(super) fn kid_detail(
        &self,
        index: usize,
        item: &Item,
        step: &Step,
        task: bool,
        look: Look,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let runs = step.state == StepState::Runs;
        let prompt = match &step.act {
            Act::Agent { prompt, .. } => prompt.as_str(),
            _ => "",
        };
        let asked = (!prompt.is_empty()).then(|| {
            let mark = if task {
                "chevron-down"
            } else {
                "chevron-right"
            };
            let head = quiet(named(&item.id, "task"), look)
                .aria_label(tr::TASK.get())
                .aria_expanded(task)
                .debug_selector(|| format!("task-{}", item.id))
                .flex()
                .items_center()
                .gap(px(5.))
                .child(tr::TASK.get())
                .child(icon(mark, 11., look.dim))
                .on_click(cx.listener(move |feed, _, _, cx| feed.flip(index, cx)));
            let words = task
                .then(|| self.markdown(named(&item.id, "page"), prompt.to_owned(), cx))
                .map(|words| {
                    div()
                        .debug_selector(|| format!("asked-{}", item.id))
                        .child(words)
                });
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(4.))
                .child(head)
                .children(words)
        });
        let first = step.inner.len().saturating_sub(KIDS);
        let shown = &step.inner[first..];
        let kept = first > 0 || step.count as usize > step.inner.len();
        let last = kept.then(|| {
            let words = tr::LAST_SHOWN.with(&shown.len().to_string());
            div()
                .debug_selector(|| format!("says: {words}"))
                .text_color(look.dim)
                .child(words)
        });
        let inner = shown.iter().enumerate().map(|(n, inner)| {
            let (mark, words, path) = match &inner.what {
                InnerWhat::Says { text } => {
                    let words = acts::line(text, 400);
                    return div().py(px(3.)).child(words).into_any_element();
                }
                InnerWhat::Does(act) => {
                    let (mark, words) = acts::title(act, &self.folder);
                    let path = match act {
                        Act::Read { path } | Act::Edit { path } | Act::Write { path } => Some(path),
                        _ => None,
                    };
                    (mark, words, path.cloned())
                }
            };
            let mark = match inner.state == StepState::Runs && runs {
                true => spinner(12., look.works).into_any_element(),
                false => icon(mark, 12., look.dim).into_any_element(),
            };
            let failed = inner.state == StepState::Failed;
            div()
                .id(ElementId::NamedInteger(
                    format!("{}-kid", item.id).into(),
                    n as u64,
                ))
                .debug_selector(|| format!("inner: {words}"))
                .flex()
                .items_center()
                .gap(px(7.))
                .h(px(24.))
                .child(mark)
                .child(div().min_w_0().truncate().child(words))
                .when(failed, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .debug_selector(|| "inner-failed".into())
                            .text_color(look.dim)
                            .child(tr::FAILED.get()),
                    )
                })
                .when_some(path, |d, path| {
                    d.cursor_pointer()
                        .hover(|s| s.text_color(look.text))
                        .on_mouse_up(gpui::MouseButton::Right, Self::file_menu(path.clone(), cx))
                        .on_click(cx.listener(move |feed, _, _, cx| feed.open(&path, cx)))
                })
                .into_any_element()
        });
        let inner: Vec<_> = inner.collect();
        let report = (!runs && !step.out.trim().is_empty())
            .then(|| self.markdown(named(&item.id, "report"), step.out.clone(), cx));
        let usage = self
            .head
            .jobs
            .iter()
            .find(|j| j.item == item.id && runs)
            .and_then(|j| j.tokens)
            .map(|total| {
                let words = token_detail(total);
                div()
                    .debug_selector(|| format!("usage: {words}"))
                    .text_size(px(SMALL))
                    .text_color(look.muted)
                    .child(words)
            });
        let nothing = asked.is_none() && inner.is_empty() && report.is_none() && usage.is_none();
        let nothing = nothing.then(|| {
            let words = match runs {
                true => tr::NOTHING_DONE_YET.get(),
                false => tr::NO_REPORT.get(),
            };
            div()
                .debug_selector(|| format!("says: {words}"))
                .text_color(look.dim)
                .child(words)
        });
        div()
            .flex()
            .flex_col()
            .gap(px(9.))
            .children(asked)
            .children(usage)
            .when(!inner.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .text_color(look.muted)
                        .children(last)
                        .children(inner),
                )
            })
            .children(report)
            .children(nothing)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_report_is_told_by_its_first_words() {
        assert_eq!(
            super::first_words("\n\n## **Done**: `a.rs`\nmore"),
            "Done: a.rs"
        );
        assert_eq!(super::first_words(""), "");
    }
}
