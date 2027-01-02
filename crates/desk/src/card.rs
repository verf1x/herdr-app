//! The card over the field: what the agent asks of the person.

use crate::composer::Composer;
use feed::icons::icon;
use feed::lang::book as tr;
use feed::look::{Look, SMALL};
use feed::{
    acts::{self, always_words, right},
    change,
};
use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, FontWeight, Stateful, Window, div, px, relative};
use gpui_base::text::TextView;
use talk::*;

/// Changed lines that a card shows.
const LINES: usize = 200;

pub fn draw(
    composer: &Composer,
    look: Look,
    window: &mut Window,
    cx: &mut Context<Composer>,
) -> Option<AnyElement> {
    let ask = composer.ask(cx)?.clone();
    let model = composer.model.read(cx);
    let open = model.here()?;
    let child = composer.child().and_then(|id| model.desk.row(id));
    let folder = child
        .or_else(|| model.desk.open())
        .map(|r| r.folder.clone())
        .unwrap_or_default();
    let more = child
        .map_or(open.head.asks.len(), |r| r.child_asks.len())
        .saturating_sub(1);
    let link = |row: &talk::wire::Row, id: &'static str, words: String| {
        let chat = row.chat.clone();
        div()
            .id(id)
            .debug_selector(|| id.into())
            .role(gpui::Role::Link)
            .aria_label(words.clone())
            .cursor_pointer()
            .text_size(px(SMALL))
            .text_color(look.muted)
            .hover(|s| s.underline())
            .truncate()
            .child(words)
            .on_click(cx.listener(move |composer, _, _, cx| {
                composer
                    .model
                    .update(cx, |m, cx| m.go(crate::Page::Chat(chat.clone()), cx))
            }))
    };
    let from = ask.from.as_ref().map(|job| {
        let job = open
            .head
            .jobs
            .iter()
            .find(|j| child.is_none() && j.id == *job);
        job.map_or(tr::A_SUBAGENT.get().to_owned(), |j| {
            acts::line(&j.title, 60)
        })
    });
    let source = child.map(|row| {
        link(
            row,
            "child-title",
            format!(
                "{} {}",
                tr::CHILD_THREAD_ASKS.get(),
                crate::words::called(&row.title)
            ),
        )
    });
    let reply_in_child = child.map(|row| {
        link(
            row,
            "child-words",
            tr::ANSWER_IN_WORDS_IN_ITS_THREAD.get().to_owned(),
        )
    });
    let (title, body, buttons) = match &ask.what {
        AskWhat::Leave {
            act,
            edits,
            why,
            always,
            only_no,
            choices,
            rights,
        } => {
            let (_, name) = acts::title(act, &folder);
            let title = match act {
                Act::Run { .. } => tr::RUN_THIS_COMMAND.get().to_owned(),
                _ => format!("{}?", name),
            };
            let mut body = vec![];
            if let Act::Run { command, .. } = act {
                body.push(mono(command, look));
            }
            if let Act::Other { input, .. } = act {
                body.push(mono(input, look));
            }
            let mut left = LINES;
            for edit in edits {
                body.push(
                    change(edit, &folder, look, left)
                        .flex_none()
                        .into_any_element(),
                );
                left = left.saturating_sub(edit.lines.len());
            }
            if !why.is_empty() {
                body.push(small(why, look));
            }
            body.extend(rights.iter().map(|r| small(&right(r), look)));
            let mut buttons = vec![];
            if !choices.is_empty() {
                for (i, (key, label)) in choices.iter().enumerate() {
                    let answer = Answer::Chosen([("permission".into(), vec![key.clone()])].into());
                    buttons.push(say(format!("grant-{i}"), label, i == 0, answer, look, cx));
                }
            } else if !only_no {
                buttons.push(say("allow", tr::ALLOW.get(), true, Answer::Allow, look, cx));
                if let Some(grants) = always {
                    body.extend(always_words(grants).map(|w| small(&w, look)));
                    let words = acts::always(grants);
                    buttons.push(say("always", words, false, Answer::Always, look, cx));
                }
            }
            buttons.push(say(
                "deny",
                tr::DENY.get(),
                false,
                Answer::Deny(String::new()),
                look,
                cx,
            ));
            (title, body, buttons)
        }
        AskWhat::Rights { rights, why } => {
            let mut body: Vec<AnyElement> = rights.iter().map(|r| small(&right(r), look)).collect();
            if !why.is_empty() {
                body.insert(0, small(why, look));
            }
            let buttons = vec![
                say("allow", tr::ALLOW.get(), true, Answer::Allow, look, cx),
                say(
                    "always",
                    tr::FOR_WHOLE_SESSION.get(),
                    false,
                    Answer::Always,
                    look,
                    cx,
                ),
                say(
                    "deny",
                    tr::DENY.get(),
                    false,
                    Answer::Deny(String::new()),
                    look,
                    cx,
                ),
            ];
            (tr::GIVE_MORE_ACCESS.get().to_owned(), body, buttons)
        }
        AskWhat::Plan { text } => {
            let id = ElementId::Name(format!("plan-{}", ask.id).into());
            let plan = TextView::markdown(id, text.clone())
                .selectable(true)
                .into_any_element();
            let buttons = vec![
                say(
                    "accept",
                    tr::ACCEPT_PLAN.get(),
                    true,
                    Answer::Allow,
                    look,
                    cx,
                ),
                say(
                    "plan-on",
                    tr::KEEP_PLANNING.get(),
                    false,
                    Answer::Deny(String::new()),
                    look,
                    cx,
                ),
            ];
            (tr::PLAN_IS_READY.get().to_owned(), vec![plan], buttons)
        }
        AskWhat::Questions { questions } => question(composer, questions, look, cx)?,
    };
    let head = div()
        .id("prompt-title")
        .role(gpui::Role::Heading)
        .aria_label(title.clone())
        .flex()
        .items_start()
        .gap(px(9.))
        .child(div().pt(px(2.)).child(icon("is-blocked", 14., look.asks)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .debug_selector(|| format!("asks: {title}"))
                .font_weight(FontWeight::MEDIUM)
                .child(title.clone())
                .children(from.map(|f| small(&f, look))),
        )
        .when(more > 0, |d| {
            let words = format!("{} {more}", tr::AND_MORE_LOWER.get());
            let more = div().debug_selector(|| format!("asks: {words}"));
            d.child(more.text_size(px(SMALL)).text_color(look.dim).child(words))
        });
    let tall = window.viewport_size().height * 0.34;
    // A scroll position belongs to just one page of this question.
    let walk = composer.walk.as_ref()?;
    let page = format!(
        "asked-{}-{}-{}-{}",
        walk.card.chat, walk.card.turn, walk.card.ask.id, walk.at
    );
    let card = div()
        .p(px(14.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .text_size(px(13.5))
        .children(source)
        .child(head)
        .when(!body.is_empty(), |d| {
            d.child(
                div()
                    .id(ElementId::Name(page.into()))
                    .debug_selector(|| "asked".into())
                    .max_h(tall)
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .children(body),
            )
        })
        .children(reply_in_child)
        .when(!buttons.is_empty(), |d| {
            d.child(div().flex().flex_wrap().gap(px(7.)).children(buttons))
        });
    Some(card.into_any_element())
}

type Parts = (String, Vec<AnyElement>, Vec<Stateful<gpui::Div>>);

fn question(
    composer: &Composer,
    questions: &[Question],
    look: Look,
    cx: &mut Context<Composer>,
) -> Option<Parts> {
    let walk = composer.walk.as_ref()?;
    let question = questions.get(walk.at)?;
    let mut body = vec![];
    if questions.len() > 1 {
        let words = format!("{} {} {}", walk.at + 1, tr::OF.get(), questions.len());
        let words = match question.header.is_empty() {
            true => words,
            false => format!("{} · {words}", question.header),
        };
        body.push(small(&words, look));
    } else if !question.header.is_empty() && question.header != question.text {
        body.push(small(&question.header, look));
    }
    for (n, option) in question.options.iter().enumerate() {
        let on = walk.ticked.contains(&n);
        let mark = match question.many {
            true => div()
                .size(px(15.))
                .mt(px(2.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .border_1()
                .border_color(if on { look.text } else { look.dim })
                .when(on, |d| d.bg(look.text).child(icon("check", 11., look.back))),
            false => div()
                .size(px(19.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .bg(look.selected)
                .text_size(px(11.))
                .text_color(look.muted)
                .child((n + 1).to_string()),
        };
        body.push(
            div()
                .id(("option", walk.at * 100 + n))
                .role(if question.many {
                    gpui::Role::CheckBox
                } else {
                    gpui::Role::RadioButton
                })
                .aria_label(option.label.clone())
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .when(!option.about.is_empty(), |d| {
                    d.aria_description(option.about.clone())
                })
                .debug_selector(|| format!("option-{n}"))
                .flex()
                .flex_none()
                .items_start()
                .gap(px(10.))
                .px(px(9.))
                .py(px(7.))
                .rounded(px(10.))
                .border_1()
                .border_color(if on { look.focus } else { look.border })
                .cursor_pointer()
                .hover(|s| s.bg(look.hover))
                .child(mark.flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(option.label.clone())
                        .when(!option.about.is_empty(), |d| {
                            d.child(small(&option.about, look))
                        }),
                )
                .on_click(cx.listener(move |composer, _, _, cx| composer.pick(Some(n), cx)))
                .into_any_element(),
        );
    }
    let mut buttons = vec![];
    let words = if walk.at + 1 == questions.len() {
        tr::REPLY.get()
    } else {
        tr::NEXT.get()
    };
    let mut attached = false;
    let step = composer.answer_step(cx).map(std::rc::Rc::new);
    // A previous file can disappear before the final answer is accepted.
    // Keep a way to repair that step even on a choice-only last question.
    if let (Some(step), Some(files)) = (&step, &walk.files) {
        let mut index = 0usize;
        for (number, earlier) in questions[..walk.at].iter().enumerate() {
            let names = files.paths(&earlier.id).iter().map(Some);
            for name in names.chain(files.missing(&earlier.id).then_some(None)) {
                let (change, label) = match name {
                    Some(name) => (
                        step.replace(&earlier.id, name),
                        format!("{} {} · {name}", tr::ANSWER_REPLACE.get(), number + 1),
                    ),
                    None => (
                        step.reselect(&earlier.id),
                        format!("{} {}", tr::ANSWER_ATTACH.get(), number + 1),
                    ),
                };
                body.push(
                    div()
                        .id(("answer-replace", index))
                        .debug_selector(|| format!("answer-replace-{index}"))
                        .role(gpui::Role::Button)
                        .aria_label(label.clone())
                        .tooltip(feed::says(label.clone()))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(7.))
                        .flex_none()
                        .text_color(look.muted)
                        .cursor_pointer()
                        .hover(|s| s.bg(look.hover))
                        .truncate()
                        .child(label)
                        .on_click(
                            cx.listener(move |c, _, w, cx| c.choose_answer_files(&change, w, cx)),
                        )
                        .into_any_element(),
                );
                index += 1;
            }
        }
    }
    if let Some(step) = step.filter(|_| question.attachments) {
        let current = walk
            .files
            .as_ref()
            .map(|f| f.paths(&question.id))
            .unwrap_or_default();
        attached = !current.is_empty();
        let loading = composer.reading_answer == Some(composer.model.read(cx).field_action);
        body.push(small(
            if loading {
                tr::ANSWER_PENDING_FILE.get()
            } else {
                tr::ANSWER_PATHS.get()
            },
            look,
        ));
        for (index, name) in current.iter().enumerate() {
            let step = step.clone();
            let path = name.clone();
            body.push(
                div()
                    .id(("answer-file", index))
                    .debug_selector(|| format!("answer-file-{index}"))
                    .role(gpui::Role::Button)
                    .aria_label(format!("{} {name}", tr::REMOVE.get()))
                    .tooltip(feed::says(name.clone()))
                    .px(px(8.))
                    .py(px(4.))
                    .flex()
                    .gap(px(5.))
                    .items_center()
                    .rounded(px(7.))
                    .flex_none()
                    .bg(look.selected)
                    .cursor_pointer()
                    .hover(|s| s.bg(look.hover))
                    .child(icon("file-text", 14., look.dim))
                    .child(div().min_w_0().flex_1().truncate().child(name.clone()))
                    .child(icon("x", 14., look.text))
                    .on_click(cx.listener(move |composer, _, _, cx| {
                        composer.remove_answer_file(&step, &path, cx)
                    }))
                    .into_any_element(),
            );
        }
        let choose = step.clone();
        buttons.push(
            action("answer-attach", tr::ANSWER_ATTACH.get(), false, look)
                .when(loading, |d| d.opacity(0.45))
                .on_click(cx.listener(move |c, _, w, cx| c.choose_answer_files(&choose, w, cx))),
        );
        if composer.model.read(cx).has_paste_folder() {
            let paste = step.clone();
            buttons.push(
                action("answer-paste", tr::PASTE_IMAGE.get(), false, look)
                    .when(loading, |d| d.opacity(0.45))
                    .on_click(cx.listener(move |c, _, w, cx| c.paste_answer_image(&paste, w, cx))),
            );
        }
        if attached {
            let label = if composer.draft(cx).files.is_empty() {
                words
            } else {
                tr::ANSWER_ONLY_FILES.get()
            };
            buttons.push(
                action("next", label, true, look)
                    .when(loading, |d| d.opacity(0.45))
                    .on_click(cx.listener(move |c, _, w, cx| c.answer_with_files(&step, w, cx))),
            );
        }
    }
    if question.many && !attached {
        buttons.push(
            action("next", words, true, look)
                .when(walk.ticked.is_empty(), |d| d.opacity(0.45))
                .on_click(cx.listener(|composer, _, _, cx| composer.pick(None, cx))),
        );
    }
    Some((question.text.clone(), body, buttons))
}

fn say(
    id: impl Into<gpui::SharedString>,
    words: &str,
    first: bool,
    answer: Answer,
    look: Look,
    cx: &mut Context<Composer>,
) -> Stateful<gpui::Div> {
    action(id, words, first, look)
        .on_click(cx.listener(move |composer, _, _, cx| composer.say(answer.clone(), cx)))
}

pub fn action(
    id: impl Into<gpui::SharedString>,
    words: &str,
    first: bool,
    look: Look,
) -> Stateful<gpui::Div> {
    let id = id.into();
    div()
        .id(id.clone())
        .role(gpui::Role::Button)
        .aria_label(words.to_owned())
        .debug_selector(|| id.to_string())
        .flex()
        .items_center()
        .h(px(30.))
        .px(px(13.))
        .rounded(px(9.))
        .cursor_pointer()
        .text_size(px(13.))
        .map(|d| match first {
            true => d
                .bg(look.text)
                .text_color(look.back)
                .hover(|s| s.opacity(0.88)),
            false => d
                .border_1()
                .border_color(look.border)
                .hover(|s| s.bg(look.hover)),
        })
        .child(words.to_owned())
}

fn mono(text: &str, look: Look) -> AnyElement {
    div()
        .flex_none()
        .w_full()
        .p(px(10.))
        .rounded(px(9.))
        .bg(look.raised)
        .debug_selector(|| format!("asked: {text}"))
        .font_family(feed::look::mono())
        .text_size(px(feed::look::code_size()))
        .line_height(px(feed::look::code_size() + 6.))
        .child(text.to_owned())
        .into_any_element()
}

fn small(text: &str, look: Look) -> AnyElement {
    div()
        .flex_none()
        .debug_selector(|| format!("asked: {text}"))
        .text_size(px(SMALL))
        .line_height(relative(1.45))
        .font_weight(FontWeight::NORMAL)
        .text_color(look.muted)
        .child(text.to_owned())
        .into_any_element()
}
