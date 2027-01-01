//! Window notices stay actionable above a dialog. Each expires separately.
use crate::Model;
use feed::lang::book as tr;
use feed::look::{Look, SMALL};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, MouseButton, Role, Task, Window, div, px,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

const LIFE: Duration = Duration::from_secs(5);
const LIMIT: usize = 6;

#[derive(PartialEq, Eq)]
enum Kind {
    Info,
    ThreadDraft(String),
    Warning,
    Diagnostic,
    Restart,
    Attention,
}

type Action = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct Notice {
    id: u64,
    pub title: Option<String>,
    pub body: String,
    kind: Kind,
    action: Option<Action>,
    _timer: Task<()>,
    chat: Option<crate::ChatAlert>,
}

#[derive(Default)]
pub(crate) struct Notices {
    pub(crate) system_default: bool,
    next: u64,
    pub(crate) edit_height: Rc<std::cell::Cell<gpui::Pixels>>,
    shown: Vec<Notice>,
    hits: Rc<RefCell<Vec<gpui::Bounds<gpui::Pixels>>>>,
}

impl Model {
    /// Outside presses run in the capture phase before a notice's click.
    /// A dismissal must leave an unfinished rename or search intact.
    pub(crate) fn hits_notice(&self, at: gpui::Point<gpui::Pixels>) -> bool {
        !self.notices.shown.is_empty() && self.notices.hits.borrow().iter().any(|b| b.contains(&at))
    }

    pub fn notice(&self) -> Option<&Notice> {
        self.notices.shown.last()
    }

    pub fn say(&mut self, words: String, cx: &mut Context<Self>) {
        self.post(Kind::Info, None, words, None, cx);
    }

    pub(crate) fn first_draft_notice(&mut self, chat: &str, cx: &mut Context<Self>) {
        if chat.is_empty() {
            self.warn(
                tr::DRAFT.get(),
                tr::FIRST_DRAFT_SAVED_APART.get().into(),
                cx,
            );
        } else {
            self.post(
                Kind::ThreadDraft(chat.into()),
                None,
                tr::FIRST_DRAFT_IN_THREAD.get().into(),
                None,
                cx,
            );
        }
    }

    /// A delayed refusal of New changes the destination of just that
    /// thread's drafts. Identical instructions can still apply elsewhere.
    pub(crate) fn forget_draft_notice(&mut self, chat: &str) {
        self.notices
            .shown
            .retain(|n| !matches!(&n.kind, Kind::ThreadDraft(id) if id == chat));
    }

    pub fn failure(&mut self, why: String, cx: &mut Context<Self>) {
        self.warn(tr::DIDNT_WORK.get(), why, cx);
    }

    pub fn warn(&mut self, title: &str, body: String, cx: &mut Context<Self>) {
        self.post(Kind::Warning, Some(title.into()), body, None, cx);
    }

    /// Only the tooltip may contain output from an external program.
    pub(crate) fn diagnostic(&mut self, title: &str, raw: String, cx: &mut Context<Self>) {
        let title = tr::HOVER_FOR_DETAILS.with(title.trim_end_matches('.'));
        self.post(
            Kind::Diagnostic,
            Some(title),
            feed::acts::detail(&raw),
            None,
            cx,
        );
    }

    /// The client retries unanswered requests after a restart. A new
    /// destructive command must not be queued once the loss is known.
    pub(crate) fn wait_for_engine(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.restarting() {
            return false;
        }
        self.post(
            Kind::Restart,
            Some(tr::DIDNT_WORK.get().into()),
            tr::RESTART_TRY_AGAIN.get().into(),
            None,
            cx,
        );
        true
    }

    pub(crate) fn connected(&mut self) {
        self.notices.shown.retain(|n| n.kind != Kind::Restart);
    }

    pub(crate) fn unsay(&mut self, body: &str) {
        self.notices
            .shown
            .retain(|n| n.body != body || n.action.is_some());
    }

    pub fn attention(
        &mut self,
        title: String,
        body: String,
        action: impl Fn(&mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.attention_for(None, title, body, action, cx);
    }

    /// An in-app card follows the same turn and visibility as its system
    /// counterpart. Two cards can have identical words and different owners.
    pub fn attention_for(
        &mut self,
        chat: Option<crate::ChatAlert>,
        title: String,
        body: String,
        action: impl Fn(&mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.post(
            Kind::Attention,
            Some(title),
            body,
            Some(Rc::new(action)),
            cx,
        )
        .chat = chat;
    }

    pub(crate) fn retire_chat_notices(&mut self, cx: &mut Context<Self>) {
        if self.notices.shown.is_empty() {
            return;
        }
        let mut shown = std::mem::take(&mut self.notices.shown);
        let before = shown.len();
        shown.retain(|n| n.chat.as_ref().is_none_or(|chat| chat.current(self)));
        self.notices.shown = shown;
        if self.notices.shown.len() != before {
            cx.notify();
        }
    }

    fn post(
        &mut self,
        kind: Kind,
        title: Option<String>,
        body: String,
        action: Option<Action>,
        cx: &mut Context<Self>,
    ) -> &mut Notice {
        let stack = &mut self.notices;
        if action.is_none() {
            stack
                .shown
                .retain(|n| n.kind != kind || n.title != title || n.body != body);
        }
        if stack.shown.len() == LIMIT {
            stack.shown.remove(0);
        }
        stack.next += 1;
        let id = stack.next;
        let timer = cx.spawn(async move |model, cx| {
            cx.background_executor().timer(LIFE).await;
            let _ = model.update(cx, |m, cx| {
                m.dismiss(id, cx);
            });
        });
        stack.shown.push(Notice {
            id,
            title,
            body,
            kind,
            action,
            _timer: timer,
            chat: None,
        });
        cx.notify();
        stack.shown.last_mut().expect("just pushed")
    }

    fn dismiss(&mut self, id: u64, cx: &mut Context<Self>) -> Option<Action> {
        let stack = &mut self.notices.shown;
        let index = stack.iter().position(|n| n.id == id)?;
        let action = stack.remove(index).action;
        cx.notify();
        action
    }
}

fn card(n: &Notice, model: Entity<Model>, look: Look) -> impl IntoElement {
    let title = n.title.as_deref().unwrap_or(&n.body);
    let detail = n
        .title
        .as_ref()
        .filter(|_| n.kind != Kind::Diagnostic)
        .map(|_| n.body.clone())
        .unwrap_or_default();
    let label = format!("notice: {title}");
    let id = n.id;
    let dot = match n.kind {
        Kind::Diagnostic | Kind::Warning | Kind::Restart => look.works,
        Kind::Attention => look.asks,
        Kind::Info | Kind::ThreadDraft(_) => look.focus,
    };
    let text = |s: &str| s.lines().next().unwrap_or_default().to_owned();
    let tip = if n.kind == Kind::Diagnostic {
        n.body.clone()
    } else if detail.is_empty() {
        title.to_owned()
    } else {
        format!("{title}\n{detail}")
    };
    div()
        .id(("notice", id))
        .debug_selector(move || label)
        .role(Role::Button)
        .aria_label(title.to_owned())
        .aria_description(detail.clone())
        .occlude()
        .cursor_pointer()
        .flex()
        .flex_none()
        .items_center()
        .w_full()
        .min_h(px(70.))
        .gap(px(12.))
        .px(px(18.))
        .py(px(12.))
        .rounded(px(11.))
        .border_1()
        .border_color(look.border)
        .bg(look.over)
        .shadow_lg()
        .hover(|s| s.border_color(look.focus))
        .child(div().size(px(8.)).flex_none().rounded_full().bg(dot))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .when(detail.is_empty(), |d| d.line_clamp(3))
                        .when(!detail.is_empty(), |d| d.truncate())
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(look.text)
                        .child(text(title)),
                )
                .when(!detail.is_empty(), |d| {
                    d.child(
                        div()
                            .line_clamp(3)
                            .text_size(px(SMALL))
                            .text_color(look.muted)
                            .child(text(&detail)),
                    )
                }),
        )
        .tooltip(move |_, cx| cx.new(|_| feed::Tip(tip.clone().into())).into())
        .on_mouse_down(MouseButton::Left, |_, w, cx| {
            w.prevent_default();
            cx.stop_propagation();
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            if let Some(action) = model.update(cx, |m, cx| m.dismiss(id, cx)) {
                action(window, cx);
            }
        })
}

pub(crate) fn draw(model: &Entity<Model>, window: &Window, cx: &App) -> Option<AnyElement> {
    let owner = model.read(cx);
    let notes = &owner.notices.shown;
    let hits = owner.notices.hits.clone();
    if notes.is_empty() {
        return None;
    }
    let look = Look::of(cx);
    let room = window.viewport_size();
    // The edit can include several rows of attachments. Leave its
    // cancel button and the Send button available after a refusal.
    let bottom = if owner.desk.page.terminal().is_some() {
        px(16.)
    } else if owner.edit().is_some() {
        owner
            .notices
            .edit_height
            .get()
            .max(px(158.))
            .min(room.height - px(110.))
    } else {
        px(88.).min(room.height / 4.)
    };
    Some(
        div()
            .absolute()
            .right(px(4.))
            .bottom((bottom - px(12.)).max(px(0.)))
            .on_children_prepainted(move |children, w, _| {
                let clip = w.content_mask().bounds;
                let mut hits = hits.borrow_mut();
                hits.clear();
                hits.extend(children.iter().map(|b| b.intersect(&clip)));
            })
            .id("notices")
            .p(px(12.))
            .w((room.width - px(8.)).clamp(px(1.), px(364.)))
            .max_h((room.height - bottom - px(16.)).max(px(1.)))
            .flex()
            .flex_col()
            .gap(px(8.))
            .overflow_y_scroll()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .children(notes.iter().rev().map(|n| card(n, model.clone(), look)))
            .into_any_element(),
    )
}
