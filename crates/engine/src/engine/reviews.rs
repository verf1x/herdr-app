//! Take each baseline before the agent can receive its prompt, and finish it
//! before taking the next one. This includes queued sends, handoffs, rewrites
//! and chats that have no open window. No disk reads on the engine loop.
mod rewind;
use super::{Chat, Engine, Home, In, News};
use crate::review::{Capture, Store};
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use talk::review::{Action, Report};
use talk::{About, Diff, Scope, Trouble, Wanted};

const DELAY: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct Reviews {
    writer: Option<mpsc::SyncSender<Job>>,
    pending: BTreeMap<String, Pending>,
    moving: Option<String>,
    previews: BTreeMap<u64, rewind::Preview>,
    fork: Option<rewind::Fork>,
    later: BTreeSet<String>,
}

struct Job {
    chat: String,
    folder: String,
    pending: Pending,
    active: BTreeSet<String>,
}

#[derive(Clone)]
struct Pending {
    ticket: Capture,
    kind: Kind,
    by: Instant,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Before,
    After,
    Discard,
}

impl Job {
    fn run(&self, home: &Home) -> Result<()> {
        let Pending { ticket, kind, by } = &self.pending;
        let mut store = Store::open(home, &self.folder, &self.chat)?;
        let result = match kind {
            Kind::Before if Instant::now() < *by => store
                .abandon(&self.active)
                .and_then(|()| store.begin(ticket)),
            Kind::After if Instant::now() < *by => store.finish(ticket),
            _ => store.failed(ticket),
        };
        if result.is_err() || Instant::now() >= *by {
            let _ = store.failed(ticket);
        }
        result
    }
}

fn worker(home: Home, output: mpsc::Sender<In>) -> mpsc::SyncSender<Job> {
    // A single, lazy writer keeps simultaneous views in order and bounds
    // the total number of git processes, outstanding scans and memory use.
    let (send, jobs) = mpsc::sync_channel::<Job>(16);
    std::thread::spawn(move || {
        for job in jobs {
            let success = job.run(&home).is_ok() && Instant::now() < job.pending.by;
            if output
                .send(In::Captured {
                    chat: job.chat,
                    id: job.pending.ticket.id,
                    success,
                })
                .is_err()
            {
                break;
            }
        }
    });
    send
}

impl Reviews {
    pub(super) fn working(&self) -> bool {
        self.moving.is_some() || !self.pending.is_empty()
    }

    /// The skew between dispatching the first write and hearing its
    /// receipt still belongs to the existing turn.
    fn next(chat: &mut Chat, needed: bool) -> Option<(Kind, Capture)> {
        if let Some(ticket) = &chat.kept.capture {
            let talk = &chat.kept.talk;
            if !talk.idle() {
                return None;
            }
            if talk.turns() >= ticket.number {
                if !ticket.missed {
                    return Some((Kind::After, ticket.clone()));
                }
            } else if talk.due().is_some_and(|m| m.id == ticket.message) {
                return None;
            } else if !ticket.missed {
                return Some((Kind::Discard, ticket.clone()));
            }
            chat.set_capture(None);
        }
        if !chat.prepare_drive(needed)
            || !chat.in_repository
            || chat.kept.terminal.is_some()
            || chat.reads()
            || !chat.kept.talk.idle()
        {
            return None;
        }
        let talk = &chat.kept.talk;
        let due = talk.due()?;
        Some((
            Kind::Before,
            Capture::new(due.id.clone(), talk.turns().saturating_add(1)),
        ))
    }
}

impl Engine {
    pub(super) fn preparing(&mut self, chat: &str, needed: bool) -> bool {
        if self.reviews.pending.contains_key(chat) {
            return true;
        }
        let Some(current) = self.chats.get_mut(chat) else {
            return true;
        };
        if self.reviews.moving.as_deref() == Some(current.checkout()) {
            self.reviews.later.insert(chat.to_owned());
            return true;
        }
        let Some((kind, ticket)) = Reviews::next(current, needed) else {
            return false;
        };
        let folder = current.checkout().to_owned();
        let pending = Pending {
            ticket,
            kind,
            by: Instant::now() + DELAY,
        };
        let active = if kind == Kind::Before {
            self.reviews.changed(&folder);
            self.chats
                .values()
                .filter_map(|c| c.kept.capture.as_ref().map(|t| t.id.clone()))
                .chain(self.reviews.pending.values().map(|p| p.ticket.id.clone()))
                .collect()
        } else {
            BTreeSet::new()
        };
        let writer = self
            .reviews
            .writer
            .get_or_insert_with(|| worker(self.home.clone(), self.to_me.clone()));
        let job = Job {
            folder,
            chat: chat.to_string(),
            pending: pending.clone(),
            active,
        };
        self.reviews.pending.insert(chat.to_owned(), pending);
        if let Err(e) = writer.try_send(job) {
            let job = match e {
                mpsc::TrySendError::Full(j) | mpsc::TrySendError::Disconnected(j) => j,
            };
            let _ = self.to_me.send(In::Captured {
                chat: job.chat,
                id: job.pending.ticket.id,
                success: false,
            });
        }
        true
    }

    pub(super) fn captured(&mut self, chat: String, id: String, success: bool) {
        let Some(p) = self.reviews.pending.get(&chat) else {
            return;
        };
        if p.ticket.id != id {
            return;
        }
        let Some(mut pending) = self.reviews.pending.remove(&chat) else {
            return;
        };
        let Some(current) = self.chats.get_mut(&chat) else {
            return;
        };
        match pending.kind {
            Kind::Before => {
                pending.ticket.missed = !success;
                current.set_capture(Some(pending.ticket));
            }
            Kind::After | Kind::Discard => {
                if current.kept.capture.as_ref().is_some_and(|t| t.id == id) {
                    current.set_capture(None);
                }
                self.refresh_reviews(&chat);
            }
        }
        self.touched.insert(chat);
        self.save_now = true;
    }

    pub(super) fn review_deadline(&mut self, now: Instant) -> Option<Instant> {
        self.reviews.expire(now);
        let late: Vec<_> = self
            .reviews
            .pending
            .iter()
            .filter(|(_, job)| job.by <= now)
            .map(|(chat, job)| (chat.clone(), job.ticket.id.clone()))
            .collect();
        for (chat, id) in late {
            self.captured(chat, id, false)
        }
        self.reviews.pending.values().map(|p| p.by).min()
    }

    fn refresh_reviews(&self, chat: &str) {
        if let Some(c) = self.chats.get(chat) {
            self.clients.tell_all(
                &c.watchers,
                &News::Review {
                    chat: chat.to_owned(),
                    tag: 0,
                    answer: Ok(Report::Refresh),
                },
            );
        }
    }

    pub(super) fn review(&mut self, client: u64, chat: &str, tag: u64, action: &Action) {
        // Even a refused apply consumes the old preview. A retry needs
        // a fresh file list after a concurrent turn or checkout restore.
        let preview = match action {
            Action::Rewind { .. } | Action::RewindApply { .. } => {
                self.reviews.previews.remove(&client)
            }
            _ => None,
        };
        let fail = |why: &str| {
            self.clients.tell(
                client,
                &News::Review {
                    chat: chat.to_owned(),
                    tag,
                    answer: Err(Trouble::Says(why.into())),
                },
            )
        };
        let Some(c) = self.chats.get(chat).filter(|c| c.visible()) else {
            return fail("This conversation is closed");
        };
        let moving = matches!(action, Action::Apply { .. } | Action::RewindApply { .. });
        if (moving || matches!(action, Action::Preview { .. } | Action::Rewind { .. }))
            && (self.reviews.moving.is_some()
                || self.chats.iter().any(|(id, other)| {
                    other.checkout() == c.checkout()
                        && (!other.is_quiet()
                            || other.kept.terminal.is_some()
                            || other.kept.capture.is_some()
                            || self.reviews.pending.contains_key(id))
                }))
        {
            return fail("Wait for the other work in this checkout to finish");
        }
        if matches!(action, Action::Rewind { .. } | Action::RewindApply { .. }) {
            let result = match action {
                Action::Rewind { through } => self.preview_rewind(client, chat, tag, through),
                Action::RewindApply { token, copy } => {
                    self.apply_rewind(client, chat, tag, token, copy, preview)
                }
                _ => unreachable!(),
            };
            if let Err(why) = result {
                self.clients.tell(
                    client,
                    &News::Review {
                        chat: chat.to_owned(),
                        tag,
                        answer: Err(Trouble::Says(why.to_string())),
                    },
                );
            }
            return;
        }
        if moving {
            self.reviews.changed(c.checkout());
            self.reviews.moving = Some(c.checkout().to_owned());
        }
        let folder = c.checkout().to_owned();
        let home = self.home.clone();
        let chat = chat.to_owned();
        let action = action.clone();
        let holder = format!("{}:{client}", self.revision[0]);
        let output = self.to_me.clone();
        std::thread::spawn(move || {
            let read = || -> Result<Report> {
                let store = Store::open(&home, &folder, &chat)?;
                match &action {
                    Action::List => Ok(Report::List(store.list()?)),
                    Action::Files { id } => store.files(id),
                    Action::Preview { id, undo } => store.preview(&holder, id, *undo),
                    Action::Apply { token } => store.apply(&holder, token),
                    Action::Rewind { .. } | Action::RewindApply { .. } => {
                        unreachable!("handled with the current conversation")
                    }
                }
            };
            let answer = read().map_err(|why| Trouble::Says(why.to_string()));
            let news = News::Review { chat, tag, answer };
            let _ = output.send(if moving {
                In::Restored(client, news)
            } else {
                In::Ready(client, news)
            });
        });
    }

    pub(super) fn restored(&mut self, client: u64, news: News) {
        self.reviews.moving = None;
        self.touched.extend(std::mem::take(&mut self.reviews.later));
        if let News::Review { ref chat, .. } = news {
            self.refresh_reviews(chat)
        }
        if let Some(fork) = self.reviews.fork.take() {
            if matches!(&news,News::Review{answer:Ok(Report::Rewound{copy}),..} if copy==&fork.copy.kept.id)
            {
                let id = fork.copy.kept.id.clone();
                self.chats.insert(id.clone(), fork.copy);
                self.touched.insert(id);
                self.touched.insert(fork.source);
                self.save_now = true;
            }
            // Publish the result after the new conversation has been saved.
            self.replies.push((client, news));
        } else {
            self.clients.tell(client, &news);
        }
    }

    pub(super) fn turn_diffs(&self, client: u64, folder: &str, scope: &Scope, files: &[Wanted]) {
        let Scope::Turn { chat, id } = scope else {
            return;
        };
        let allowed = self
            .chats
            .get(chat)
            .is_some_and(|c| c.visible() && c.checkout() == folder);
        let (home, folder, chat, id, scope, files) = (
            self.home.clone(),
            folder.to_owned(),
            chat.clone(),
            id.clone(),
            scope.clone(),
            files.to_vec(),
        );
        self.aside(client, move |tell| {
            let store = allowed
                .then(|| Store::open(&home, &folder, &chat).ok())
                .flatten();
            for batch in files.chunks(4) {
                let diffs = batch
                    .iter()
                    .map(|file| {
                        let diff = store
                            .as_ref()
                            .and_then(|s| s.diff(&id, &file.path).ok())
                            .unwrap_or_else(|| {
                                Diff::only(About::Failed(Trouble::Says(
                                    "No saved change for this file".into(),
                                )))
                            });
                        (file.path.clone(), file.version.clone(), diff)
                    })
                    .collect();
                tell(News::Diffs {
                    folder: folder.clone(),
                    scope: scope.clone(),
                    diffs,
                });
            }
        });
    }
}
