//! A message boundary and its file history form one reviewed operation.
//! Only the engine resolves and writes the range. No context or send is queued.
use super::*;
use crate::files::FilesView;
use gpui::{App, WeakEntity};
use talk::review::{Action, Report};

mod dialog;

/// The message, conversation and checkout visible when opening the menu.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    chat: String,
    folder: String,
    root: String,
    agent: String,
    session: Option<String>,
    turn: u64,
    branch: Option<String>,
    cut: feed::Branch,
    place: usize,
    before: bool,
    version: u64,
}

fn version(item: &Item) -> Option<(bool, u64)> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut stamp = DefaultHasher::new();
    let before = match &item.body {
        Body::User(said) if !said.mid && said.reached == Reached::Taken => {
            said.text.hash(&mut stamp);
            said.files.hash(&mut stamp);
            said.turn.hash(&mut stamp);
            true
        }
        Body::Text { text } if item.over => {
            text.hash(&mut stamp);
            false
        }
        _ => return None,
    };
    Some((before, stamp.finish()))
}

impl Source {
    pub(crate) fn capture(m: &Model, chat: String, cut: feed::Branch, cx: &App) -> Option<Self> {
        if !m.can_rewind(&chat) {
            return None;
        }
        let row = m.desk.open()?;
        let rows = m.here()?.feed.read(cx).rows();
        let place = rows.place_of(&cut.through.id)?;
        let item = rows.item(place).filter(|i| cut.through.matches(i))?;
        let (before, version) = version(item)?;
        Some(Self {
            chat,
            folder: row.folder.clone(),
            root: m.root()?,
            agent: row.agent.clone(),
            session: row.session.clone(),
            branch: row.branch.clone(),
            turn: row.turn,
            cut,
            place,
            before,
            version,
        })
    }

    fn current(&self, m: &Model, cx: &App) -> bool {
        m.can_rewind(&self.chat)
            && m.root().as_ref() == Some(&self.root)
            && m.desk.open().is_some_and(|row| {
                row.folder == self.folder
                    && row.session == self.session
                    && row.turn == self.turn
                    && row.agent == self.agent
                    && row.branch == self.branch
            })
            && m.here()
                .and_then(|open| open.feed.read(cx).rows().item(self.place))
                .is_some_and(|i| {
                    self.cut.through.matches(i) && version(i) == Some((self.before, self.version))
                })
    }
}

struct Ticket {
    tag: u64,
    request: u64,
}

struct Plan {
    turns: usize,
    files: Vec<Changed>,
    blocked: Vec<String>,
    token: Option<String>,
    dirty: Option<String>,
}

impl Plan {
    fn allowed(&self) -> bool {
        self.dirty.is_none()
            && self.blocked.is_empty()
            && self.token.as_ref().is_some_and(|v| !v.is_empty())
    }
}

enum Step {
    Checking(Ticket),
    Preview(Plan),
    Applying(Ticket, String),
    WaitingForRow(String),
    Refused(Trouble),
    Failed(String),
}

impl Step {
    fn pending(&self) -> Option<&Ticket> {
        match self {
            Self::Checking(t) | Self::Applying(t, _) => Some(t),
            _ => None,
        }
    }
}

pub(super) struct Dialog {
    model: WeakEntity<Model>,
    controls: over::Controls,
    source: Source,
    step: Step,
    returned: Option<Row>,
}

impl Model {
    pub(crate) fn can_rewind(&self, chat: &str) -> bool {
        !self.windows.single()
            && self.review_chat().as_deref() == Some(chat)
            && self.desk.open().is_some_and(|row| {
                kit::can_branch(row)
                    && !row.copy
                    && row.status == Status::Idle
                    && row.going.is_none()
                    && row.background.is_none_or(|b| b == (0, 0))
            })
            && self.here().is_some_and(|o| {
                o.head.status == Status::Idle
                    && o.head.queue.is_empty()
                    && o.head.asks.is_empty()
                    && !o.head.has_schedule()
            })
    }

    fn request_rewind(&mut self, chat: &str, action: Action) -> Ticket {
        let tag = self.next_review_tag();
        let request = self.request(Request::Review {
            chat: chat.into(),
            tag,
            action,
        });
        Ticket { tag, request }
    }

    pub(super) fn rewind(&mut self, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        let model = cx.entity();
        window.defer(cx, move |w, cx| {
            if model.read(cx).over.is_some() {
                return;
            }
            if !source.current(model.read(cx), cx) {
                model.update(cx, |m, cx| {
                    m.failure(tr::REWIND_UNAVAILABLE.get().into(), cx)
                });
                return;
            }
            let through = source.cut.through.clone();
            over::open(
                &model,
                "rewind",
                Place::Center,
                w,
                cx,
                |_, cx: &mut Context<Dialog>| {
                    let view = cx.weak_entity();
                    let ticket = model.update(cx, |m, _| {
                        m.rewind = Some(view);
                        m.request_rewind(&source.chat, Action::Rewind { through })
                    });
                    cx.observe(&model, |_, _, cx| cx.notify()).detach();
                    Dialog {
                        model: model.downgrade(),
                        controls: Default::default(),
                        source,
                        step: Step::Checking(ticket),
                        returned: None,
                    }
                },
            );
        });
    }

    fn rewind_dialog(&self) -> Option<Entity<Dialog>> {
        let view = self.rewind.as_ref()?.upgrade()?;
        self.over
            .as_ref()?
            .contains(view.entity_id())
            .then_some(view)
    }

    pub(super) fn expects_rewind(&self, chat: &str, tag: u64, cx: &App) -> bool {
        self.rewind_dialog().is_some_and(|view| {
            let d = view.read(cx);
            d.source.chat == chat && d.step.pending().is_some_and(|t| t.tag == tag)
        })
    }

    pub(super) fn rewind_came(&mut self, answer: Result<Report, Trouble>, cx: &mut Context<Self>) {
        let Some(view) = self.rewind_dialog() else {
            return;
        };
        view.update(cx, |d, cx| {
            d.step = match (&d.step, answer) {
                (_, Err(why)) => Step::Refused(why),
                (
                    Step::Checking(_),
                    Ok(Report::Rewind {
                        before,
                        turns,
                        files,
                        blocked,
                        token,
                    }),
                ) if before == d.source.before && d.source.current(self, cx) => {
                    let dirty = FilesView::review_conflict(&self.desk, &d.source.root, &files, cx);
                    Step::Preview(Plan {
                        turns,
                        files,
                        blocked,
                        token,
                        dirty,
                    })
                }
                (Step::Applying(_, expected), Ok(Report::Rewound { copy }))
                    if *expected == copy =>
                {
                    Step::WaitingForRow(copy)
                }
                _ => Step::Failed(tr::REWIND_UNAVAILABLE.get().into()),
            };
            cx.notify();
        });
        self.follow_rewind(cx);
    }

    /// An empty fork is normally discarded before the first send. Keep just
    /// this request's row in the dialog in case it arrives before the receipt.
    pub(super) fn rewind_rows(&self, rows: &[Row], gone: &[String], cx: &mut Context<Self>) {
        let Some(view) = self.rewind_dialog() else {
            return;
        };
        let (Step::Applying(_, copy) | Step::WaitingForRow(copy)) = &view.read(cx).step else {
            return;
        };
        if gone.contains(copy) {
            view.update(cx, |dialog, cx| {
                dialog.returned = None;
                dialog.step = Step::Failed(tr::REWIND_UNKNOWN.get().into());
                cx.notify();
            });
        } else if let Some(row) = rows.iter().find(|r| r.chat == *copy) {
            view.update(cx, |dialog, _| dialog.returned = Some(row.clone()));
        }
    }

    pub(super) fn follow_rewind(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.rewind_dialog() else {
            return;
        };
        let dialog = view.read(cx);
        let Step::WaitingForRow(copy) = &dialog.step else {
            return;
        };
        let Some(row) = dialog.returned.as_ref() else {
            return;
        };
        // A fork can start with the agent that was active before the cut.
        if row.chat != *copy
            || row.folder != dialog.source.folder
            || self.desk.page.chat() != Some(dialog.source.chat.as_str())
        {
            view.update(cx, |d, cx| {
                d.step = Step::Failed(tr::REWIND_UNKNOWN.get().into());
                cx.notify()
            });
            return;
        }
        let root = dialog.source.root.clone();
        let page = Page::Chat(copy.clone());
        if self.desk.row(copy).is_none() {
            self.desk.received_copy(row.clone())
        }
        self.go(page, cx);
        self.moved(&root, cx);
    }

    pub(super) fn failed_rewind(&mut self, request: Option<u64>, cx: &mut Context<Self>) -> bool {
        let Some(view) = self.rewind_dialog() else {
            return false;
        };
        let step = &view.read(cx).step;
        if let Some(id) = request
            && step.pending().is_none_or(|t| t.request != id)
        {
            return false;
        }
        if matches!(step, Step::Failed(_) | Step::Refused(_)) {
            return false;
        }
        let label = if matches!(step, Step::Applying(..) | Step::WaitingForRow(_)) {
            tr::REWIND_UNKNOWN
        } else {
            tr::REWIND_UNAVAILABLE
        };
        view.update(cx, |d, cx| {
            d.step = Step::Failed(label.get().into());
            cx.notify()
        });
        true
    }
}
