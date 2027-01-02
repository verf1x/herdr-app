//! A model mention is an instruction in the draft. No command is run by
//! this window. Only the engine can actually open a child for the agent.
use super::*;
use crate::model::DraftTarget;
use crate::over::{self, Place};
use gpui::{Role, WeakEntity};
use gpui_base::input::InlineToken;
use hints::{Hint, Wanted};
use talk::wire::AgentRow;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Pick {
    agent: String,
    model: String,
}

struct Review {
    composer: WeakEntity<Composer>,
    model: WeakEntity<Model>,
    controls: over::Controls,
    source: DraftTarget,
    grant: Grant,
    pick: Pick,
    wanted: Wanted,
    text: String,
}

#[derive(Clone, PartialEq)]
struct Grant {
    from: String,
    source: Access,
    level: Access,
}

/// Only modes within the parent's access ceiling can be inherited.
fn permitted(agent: &AgentRow, source: Access) -> Option<Access> {
    match &agent.acp {
        Some(info) => info.modes.iter().copied().filter(|&a| a <= source).max(),
        None => Some(source),
    }
}

fn word(id: &str, model: bool) -> bool {
    id.len() <= 256
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id.bytes().all(|c| {
            c.is_ascii_alphanumeric() || b"._-".contains(&c) || model && b"/:".contains(&c)
        })
}

impl Pick {
    fn check(&self, model: &Model) -> Result<Grant, &'static str> {
        let unavailable = tr::DELEGATE_UNAVAILABLE.get();
        if !word(&self.agent, false) || !word(&self.model, true) {
            return Err(unavailable);
        }
        let Some(target) = model
            .desk
            .agent(&self.agent)
            .filter(|a| a.installed && a.models.iter().any(|m| m.id == self.model))
        else {
            return Err(unavailable);
        };
        Self::grant(model, target)
    }

    fn grant(model: &Model, target: &AgentRow) -> Result<Grant, &'static str> {
        let denied = tr::DELEGATE_ACCESS.get();
        let Some(to) = model.schedule_target().filter(|_| model.can_insert()) else {
            return Err(denied);
        };
        if let Some(row) = model.desk.open()
            && !kit::Mode::Task.offered(row)
        {
            return Err(denied);
        }
        let source = to.settings.allows();
        if model.desk.page == Page::New && source > model.desk.in_force().allows() {
            return Err(denied);
        }
        let level = permitted(target, source).ok_or(denied)?;
        Ok(Grant {
            from: to.agent,
            source,
            level,
        })
    }

    fn label(&self) -> String {
        format!("@{}:{}", self.model, self.agent)
    }

    fn instruction(&self, words: &str) -> String {
        // The task is supplied on stdin, never interpolated into arguments.
        format!(
            "{words} `kit new --report --agent {} --model {} -`. ",
            self.agent, self.model
        )
    }

    fn id(&self, grant: &Grant) -> String {
        format!(
            "delegate:{}:{:?}:{:?}:{}:{}",
            grant.from, grant.source, grant.level, self.agent, self.model
        )
    }
}

/// Keep @file matches ahead of model mentions. Only the live catalogue is
/// consulted; typing a reference never launches a probe or changes a model.
pub(crate) fn suggestions(model: &Model, words: &str) -> Vec<Hint> {
    if words.chars().nth(1).is_none() || words.len() > 320 || !model.can_insert() {
        return Vec::new();
    }
    let lower = words.to_lowercase();
    let mut hints = vec![];
    let mut seen = HashSet::new();
    for agent in model.desk.agents.iter().filter(|a| a.installed) {
        let mut grant = None;
        for entry in &agent.models {
            if !words.contains(':')
                && !entry.id.to_lowercase().contains(&lower)
                && !acts::model_label(entry).to_lowercase().contains(&lower)
            {
                continue;
            }
            let name = format!("{}:{}", entry.id, agent.agent);
            if (words.contains(':') && !name.to_lowercase().contains(&lower))
                || !seen.insert(name.clone())
            {
                continue;
            }
            let pick = Pick {
                agent: agent.agent.clone(),
                model: entry.id.clone(),
            };
            let about = match grant.get_or_insert_with(|| Pick::grant(model, agent)) {
                Ok(grant) => format!(
                    "{} · {}",
                    tr::DELEGATE.get(),
                    crate::words::agent_access(Some(&pick.agent), grant.level).0
                ),
                Err(why) => (*why).into(),
            };
            let rank = if entry.id.eq_ignore_ascii_case(words) || name.eq_ignore_ascii_case(words) {
                0
            } else {
                1
            };
            hints.push((
                rank,
                Hint {
                    name,
                    sign: '@',
                    about,
                    action: None,
                    delegate: Some(pick),
                },
            ));
        }
    }
    if hints.is_empty()
        && let Some((id, agent)) = words.rsplit_once(':')
        && word(id, true)
        && word(agent, false)
        && (model.desk.agent(agent).is_some()
            || model
                .desk
                .agents
                .iter()
                .any(|a| a.models.iter().any(|m| m.id == id)))
    {
        // An explicit model:agent pair must not silently become an ordinary
        // send when a catalogue disappears before the person presses Enter.
        return vec![Hint {
            name: words.to_owned(),
            sign: '@',
            about: tr::DELEGATE_UNAVAILABLE.get().into(),
            action: None,
            delegate: Some(Pick {
                agent: agent.into(),
                model: id.into(),
            }),
        }];
    }
    hints.sort_by_key(|h| h.0);
    hints.into_iter().map(|(_, hint)| hint).take(12).collect()
}

fn reviewable(input: &TextareaState, wanted: &Wanted) -> bool {
    input.selected_range() == (wanted.range.end..wanted.range.end)
        && input
            .value()
            .get(wanted.range.clone())
            .and_then(|s| s.strip_prefix('@'))
            == Some(&wanted.words)
}

impl Composer {
    pub(super) fn review_delegate(
        &mut self,
        wanted: Wanted,
        pick: Pick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_hints(cx);
        if !reviewable(self.field.read(cx), &wanted) {
            return;
        }
        let model = self.model.read(cx);
        let Some(source) = model.draft_target() else {
            return;
        };
        let grant = match pick.check(model) {
            Ok(grant) => grant,
            Err(why) => {
                self.model.update(cx, |m, cx| m.say(why.into(), cx));
                return;
            }
        };
        let composer = cx.entity().downgrade();
        let text = self.field.read(cx).value().to_string();
        over::open(
            &self.model,
            "delegate-review",
            Place::Center,
            window,
            cx,
            |_, _| Review {
                composer,
                model: self.model.downgrade(),
                controls: Default::default(),
                source,
                grant,
                pick,
                wanted,
                text,
            },
        );
    }

    /// The chip remains editable as a single reference. Re-check it when
    /// sending, including after switching access or restoring a saved draft.
    pub(super) fn delegation_ok(&self, cx: &mut Context<Self>) -> bool {
        let mut error = None;
        for span in self.field.read(cx).tokens() {
            let token = span.token();
            let Some(id) = token.id().strip_prefix("delegate:") else {
                continue;
            };
            let Some((agent, name)) = id
                .splitn(4, ':')
                .nth(3)
                .and_then(|rest| rest.split_once(':'))
            else {
                error = Some(tr::DELEGATE_UNAVAILABLE.get());
                break;
            };
            let pick = Pick {
                agent: agent.to_owned(),
                model: name.to_owned(),
            };
            match pick.check(self.model.read(cx)) {
                Ok(grant)
                    if pick.id(&grant) == token.id().as_str()
                        && [tr::DELEGATE_TASK.en, tr::DELEGATE_TASK.ru]
                            .into_iter()
                            .any(|words| pick.instruction(words) == token.text().as_str()) => {}
                Ok(_) => error = Some(tr::DELEGATE_ACCESS.get()),
                Err(why) => error = Some(why),
            }
        }
        if let Some(why) = error {
            self.model.update(cx, |m, cx| m.say(why.into(), cx));
            return false;
        }
        true
    }
}

impl Review {
    fn finish(&mut self, add: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self.model.upgrade().filter(|m| {
            m.read(cx)
                .over
                .as_ref()
                .is_some_and(|o| o.contains(cx.entity_id()))
        }) else {
            return;
        };
        over::close(&model, window, cx);
        if !add {
            return;
        }
        let current = model.read(cx);
        if current.draft_target().as_ref() != Some(&self.source)
            || self.pick.check(current).as_ref() != Ok(&self.grant)
        {
            model.update(cx, |m, cx| m.say(tr::DELEGATE_ACCESS.get().into(), cx));
            return;
        }
        let _ = self.composer.update(cx, |c, cx| {
            let field = c.field.read(cx);
            if field.value().as_str() != self.text || !reviewable(field, &self.wanted) {
                return;
            }
            let token = InlineToken::new(
                self.pick.id(&self.grant),
                self.pick.instruction(tr::DELEGATE_TASK.get()),
            )
            .with_label(self.pick.label());
            if c.field
                .update(cx, |field, cx| {
                    field.replace_range_with_token(self.wanted.range.clone(), token, window, cx)
                })
                .is_ok()
            {
                c.typed(window, cx);
                c.focus(window, cx);
            }
        });
    }
}

impl Render for Review {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let access = crate::words::agent_access(Some(&self.pick.agent), self.grant.level).0;
        div()
            .flex()
            .flex_col()
            .p(px(15.))
            .gap(px(10.))
            .w(px(450.).min(window.viewport_size().width - px(20.)))
            .text_size(px(SMALL))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{} · {access}", self.pick.label())),
            )
            .child(div().text_color(look.muted).child(tr::DELEGATE_NOTE.get()))
            .child(
                div()
                    .bg(look.hover)
                    .rounded(px(7.))
                    .p(px(9.))
                    .child(self.pick.instruction(tr::DELEGATE_TASK.get())),
            )
            .child(
                div().flex().justify_end().gap(px(8.)).children(
                    [
                        ("delegate-cancel", tr::CANCEL, false),
                        ("delegate-add", tr::DELEGATE_ADD, true),
                    ]
                    .into_iter()
                    .map(|(id, label, add)| {
                        self.controls
                            .item(id, look, cx)
                            .debug_selector(|| id.into())
                            .role(Role::Button)
                            .aria_label(label.get())
                            .cursor_pointer()
                            .rounded(px(7.))
                            .px(px(11.))
                            .py(px(7.))
                            .when(add, |d| d.bg(look.focus).text_color(look.over))
                            .hover(|s| s.opacity(0.9))
                            .child(label.get())
                            .on_click(
                                cx.listener(move |v, _, window, cx| v.finish(add, window, cx)),
                            )
                    }),
                ),
            )
    }
}
