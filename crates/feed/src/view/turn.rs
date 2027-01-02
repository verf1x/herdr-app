//! What stands around the work of a turn: how it goes, how it ended, what it changed.

use super::bits::*;
use super::*;

// Kit leaves 30 px between turns. Keep 10 in the list after the controls
// so the last turn also has breathing room above the composer.
const AFTER: f32 = 10.;
pub(super) const BEFORE_MESSAGE: f32 = 30. - AFTER;
const CONTROL: f32 = 24.;

/// Status and actions trade places without moving the answer. Kit's
/// 12 px piece gap minus 4 includes the answer's 6 px bottom padding.
pub(super) fn action_line() -> gpui::Div {
    let above = 12. - 4. - 6.;
    div()
        .flex()
        .items_center()
        .pt(px(above))
        .pb(px(AFTER))
        .h(px(above + CONTROL + AFTER))
}

impl Feed {
    pub(super) fn working(&self, row: Row, look: Look) -> AnyElement {
        let line = action_line()
            .gap(px(8.))
            .text_size(px(SMALL))
            .text_color(look.dim);
        if self.head.status == Status::Blocked {
            let words = tr::NEEDS_YOU.get();
            return line
                .id("waiting-for-answer")
                .role(gpui::Role::Status)
                .aria_label(words)
                .debug_selector(|| "works: asks".into())
                .child(icon("is-blocked", 15., look.asks))
                .tooltip(says(words.into()))
                .into_any_element();
        }
        if let Some(hold) = &self.head.hold {
            let words = acts::hold(hold, now());
            let color = match hold {
                Hold::Retry { .. } | Hold::Silent => look.bad,
                Hold::Compact => look.dim,
            };
            let tip = match hold {
                Hold::Retry { why, detail, .. } => {
                    acts::detail(detail.as_deref().unwrap_or_else(|| acts::retry_reason(why)))
                }
                _ => words.clone(),
            };
            let mark = match hold {
                Hold::Retry { .. } => icon("is-failed", 15., color).into_any_element(),
                _ => spinner(15., color).into_any_element(),
            };
            return line
                .id("turn-hold")
                .role(gpui::Role::Status)
                .aria_label(words.clone())
                .aria_description(tip.clone())
                .tooltip(says(tip))
                .debug_selector(|| format!("works: {words}"))
                .child(mark)
                .child(div().min_w_0().truncate().text_color(color).child(words))
                .into_any_element();
        }
        // From the message; an answer that began by itself, from its first step.
        let last = row.place.saturating_sub(1);
        let mut since = self.head.since;
        for place in (self.rows.start()..=last).rev() {
            let Some(item) = self.rows.item(place) else {
                break;
            };
            if item.over {
                break;
            }
            since = item.at;
            if matches!(item.body, Body::User(_)) {
                break;
            }
        }
        let ms = now().saturating_sub(since);
        let words = (ms >= 2_000).then(|| running(ms));
        line.debug_selector(|| format!("works: {}", words.as_deref().unwrap_or("")))
            .id("turn-progress")
            .role(gpui::Role::Status)
            .aria_label(tr::WORKING.get())
            .child(spinner(15., look.works))
            .children(words)
            .into_any_element()
    }

    pub(super) fn error(
        &self,
        row: Row,
        item: &Item,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Body::Error(problem) = &item.body else {
            return div().into_any_element();
        };
        let (words, reason) = acts::problem_card(problem, &self.agent, now(), false);
        let last = self.rows.item(row.place + 1).is_none();
        let again = (last && self.head.status == Status::Idle).then(|| {
            let (mut said, mut worked) = (None, false);
            for item in self.rows.turn_of_item(row.place) {
                match &item.body {
                    Body::User(message) if !message.mid => said = Some((&item.id, message)),
                    Body::Error(_) => {}
                    _ => worked = true,
                }
            }
            let said = said.filter(|_| !worked);
            let words = match said {
                Some(_) => tr::TRY_AGAIN.get(),
                None => tr::CONTINUE.get(),
            };
            let go_on = tr::GO_ON_FROM_WHERE_YOU_STOPPED.get();
            let again = FeedEvent::Again {
                instead: said
                    .filter(|(_, said)| self.can_forget(row, said))
                    .map(|s| s.0.to_owned()),
                text: said.map_or(go_on.to_owned(), |(_, s)| s.text.clone()),
                files: said.map_or(vec![], |(_, s)| s.files.clone()),
            };
            let action = |name: &'static str, label: String| {
                div()
                    .id(named(&item.id, name))
                    .role(gpui::Role::Button)
                    .aria_label(label.clone())
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(27.))
                    .px(px(11.))
                    .rounded(px(8.))
                    .bg(look.hover)
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .hover(|s| s.bg(look.selected))
                    .child(label)
            };
            let another = self.alternative.as_ref().map(|(id, name)| {
                let target = id.clone();
                let event = FeedEvent::ContinueWith {
                    agent: id.clone(),
                    text: said.map_or_else(|| go_on.to_owned(), |(_, s)| s.text.clone()),
                    files: said.map_or_else(Vec::new, |(_, s)| s.files.clone()),
                };
                let label = format!("{} {name}", tr::CONTINUE_WITH.get());
                action("continue", label)
                    .debug_selector(move || format!("continue-with-{target}"))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(event.clone())))
            });
            let handoff = (self.branch && matches!(problem.why, Why::Limit { .. })).then(|| {
                let other = self.alternative.as_ref().map(|(id, _)| id.clone());
                button(
                    named(&item.id, "handoff"),
                    "arrow-right",
                    tr::CONTINUE_IN_NEW_SESSION.get(),
                    look,
                )
                .debug_selector(|| "limit-handoff".into())
                .on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(FeedEvent::Handoff(other.clone()))),
                )
            });
            let retry =
                match &problem.why {
                    Why::SignIn { agent, .. } if self.terminal => {
                        let agent = agent.clone();
                        action("login", tr::LOG_IN.get().into())
                            .debug_selector(|| "agent-login".into())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(FeedEvent::Login(agent.clone()))
                            }))
                    }
                    _ => action("again", words.into())
                        .debug_selector(|| format!("again: {words}"))
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(again.clone()))),
                };
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .min_w_0()
                .gap(px(10.))
                .children(handoff)
                .children(another)
                .child(retry)
        });
        div()
            .debug_selector(|| format!("fault: {words}"))
            .py(px(6.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(px(10.))
                    .pl(px(13.))
                    .pr(px(8.))
                    .py(px(7.))
                    .rounded(px(11.))
                    .border_1()
                    .border_color(look.border)
                    .child(
                        div()
                            .flex()
                            .flex_grow(1.)
                            .flex_basis(px(200.))
                            .min_w_0()
                            .items_center()
                            .gap(px(10.))
                            .id(named(&item.id, "failure-text"))
                            .role(gpui::Role::Status)
                            .aria_label(words.clone())
                            .when_some(reason, |d, why| {
                                d.debug_selector(|| "failure-details".into())
                                    .aria_description(why.clone())
                                    .tooltip(says(why))
                            })
                            .child(icon("is-failed", 14., look.bad))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .py(px(4.))
                                    .line_height(px(19.))
                                    .child(words),
                            ),
                    )
                    .children(again),
            )
            .into_any_element()
    }

    /// Whether the agent can go on as if a message had not been sent: it knows
    /// the turn, or has heard nothing before it.
    fn can_forget(&self, row: Row, said: &Said) -> bool {
        let first = row.place + 1 - self.rows.turn_of_item(row.place).count();
        let heard = |place| {
            self.rows.item(place).is_some_and(|i| match &i.body {
                Body::User(said) => said.reached == Reached::Taken,
                body => !matches!(body, Body::Error(_) | Body::Note(_)),
            })
        };
        let is_first = !self.rows.uncounted() && self.rows.start() == 0 && !(0..first).any(heard);
        self.goes_back && (said.turn.is_some() || is_first)
    }

    pub(super) fn files(
        &self,
        index: usize,
        row: Row,
        all: bool,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let files = changed(self.rows.turn(row.place));
        let shown = if all { files.len() } else { files.len().min(4) };
        let rest = files.len() - shown;
        let count = |color: Hsla, mark: &str, n: u32| {
            (n > 0).then(|| div().text_color(color).child(format!("{mark}{n}")))
        };
        let chips = files[..shown].iter().map(|(path, added, removed)| {
            let open = (*path).to_owned();
            chip(
                ("changed", index * 1000 + added_id(path)).into(),
                acts::name(path),
                look,
            )
            .children(count(look.good, "+", *added))
            .children(count(look.bad, "−", *removed))
            .debug_selector(|| format!("changed: {path} +{added} −{removed}"))
            .on_mouse_up(gpui::MouseButton::Right, Self::file_menu(open.clone(), cx))
            .on_click(cx.listener(move |feed, _, _, cx| {
                let path = places::resolve(&feed.folder, &open);
                cx.emit(FeedEvent::Change(path));
            }))
        });
        let chips: Vec<_> = chips.collect();
        let more = (rest > 0).then(|| {
            let label = format!("{} {rest}", tr::MORE_LABEL.get());
            quiet(("more-files", index), look)
                .aria_label(label.clone())
                .debug_selector(|| "more-files".into())
                .child(label)
                .on_click(cx.listener(move |feed, _, _, cx| feed.flip(index, cx)))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .py(px(6.))
            .children(chips)
            .children(more)
            .into_any_element()
    }

    /// The words after the last step of the turn that begins at a place.
    pub(super) fn answer(&self, from: usize) -> String {
        let mut words = vec![];
        for place in from.. {
            // The answer: what was said after the last step.
            match self.rows.item(place) {
                None => break,
                Some(i) if place > from && matches!(i.body, Body::User(_)) => break,
                Some(i) if matches!(i.body, Body::Step(_) | Body::Thought { .. }) => words.clear(),
                Some(i) if matches!(i.body, Body::Text { .. }) => {
                    words.extend(self.rows.words(place).map(|w| w.all()));
                    if i.over {
                        break;
                    }
                }
                _ => {}
            }
        }
        words.join("\n\n")
    }

    pub(super) fn foot(
        &self,
        row: Row,
        item: &Item,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key: SharedString = format!("{}-answer", item.id).into();
        let at = time(self.rows.turn(row.place)).map_or(0, |t| t.1);
        let at = local_time(at);
        let short = at.strftime("%H:%M").to_string();
        let full = at.strftime("%d.%m.%Y, %H:%M").to_string();
        let from = row.place;
        // A copy ends where the next turn begins; a message on the way began none.
        let next = self.rows.item(from + self.rows.turn(from).count());
        let before = match next.map(|i| (&i.id, &i.body)) {
            None => Some(None),
            Some((id, Body::User(said))) if !said.mid && said.turn.is_some() => {
                Some(Some(id.clone()))
            }
            Some(_) => None,
        };
        let copy = before.filter(|_| self.goes_back).map(|before| {
            let tip = match before {
                None => tr::CONTINUE_IN_COPY.get(),
                Some(_) => tr::CONTINUE_FROM_HERE_IN_COPY.get(),
            };
            button(named(&item.id, "branch"), "git-branch", tip, look)
                .size(px(CONTROL))
                .debug_selector(|| format!("copy-{}", item.id))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(FeedEvent::Copy {
                        before: before.clone(),
                    })
                }))
        });
        let tip = tr::COPY_ANSWER.get();
        action_line()
            .gap(px(1.))
            .ml(px(-5.))
            .when(
                self.history.live.is_some() || !self.rows.is_last(row.place),
                |d| d.opacity(0.6),
            )
            .child(
                self.copy_button(key, tip, look, cx, move |feed| feed.answer(from))
                    .size(px(CONTROL)),
            )
            .children(copy)
            .child(
                small(look)
                    .ml(px(5.))
                    .id(named(&item.id, "answer-time"))
                    .role(gpui::Role::Label)
                    .aria_label(full.clone())
                    .tooltip(says(full))
                    .debug_selector(|| format!("foot-{}: {short}", item.id))
                    .child(short),
            )
            .into_any_element()
    }
}

/// Apart from the others of one turn, whatever comes and goes before it.
pub(super) fn added_id(path: &str) -> usize {
    path.bytes().fold(7, |n, b| (n * 31 + b as usize) % 997)
}

pub(super) fn note(item: &Item, look: Look) -> AnyElement {
    let Body::Note(note) = &item.body else {
        return div().into_any_element();
    };
    let rule = || div().flex_1().h(px(1.)).bg(look.border);
    small(look)
        .debug_selector(|| format!("note: {}", acts::note(note)))
        .flex()
        .items_center()
        .gap(px(10.))
        .py(px(8.))
        .child(rule())
        .child(
            div()
                .max_w(relative(0.8))
                .text_center()
                .child(acts::note(note)),
        )
        .child(rule())
        .into_any_element()
}
