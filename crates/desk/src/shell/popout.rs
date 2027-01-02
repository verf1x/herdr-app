//! Each additional window is another client of the same running engine.
//! Only the main window starts the engine, mounts terminals or writes its
//! profile. A child can replace just its own draft in that profile.
mod drafts;
mod frame;

pub(crate) use drafts::{ClosingField, DraftOwner, Lost};

use super::{Model, Page, Shell};
use crate::composer::{
    chips::Chip,
    parked::{Parked, Recipient},
};
use crate::desk::{DRAFTS, Desk, Draft, Kept, Thread};
use crate::model::Transport;
use crate::model::first::FirstDrafts;
use crate::notes::Notes;
use crate::words::called;
use client::{Client, Home, Word};
use feed::lang::book as tr;
use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Context, Entity, EntityId, Subscription, Task,
    WeakEntity, Window, WindowHandle, px, size,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use talk::wire::{NextAgent, Request, Row};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct WindowDraft {
    #[serde(skip_serializing_if = "Option::is_none")]
    owner: Option<DraftOwner>,
    draft: Draft,
    #[serde(skip_serializing_if = "Option::is_none")]
    answer_for: Option<Recipient>,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_for: Option<Recipient>,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_drafts: Option<FirstDrafts>,
    chips: Vec<Chip>,
    parked: Vec<Parked>,
    next: Option<NextAgent>,
    recovered: Option<(NextAgent, Draft)>,
    #[serde(skip_serializing_if = "VecDeque::is_empty")]
    unconfirmed: VecDeque<(NextAgent, Draft)>,
    notes: Notes,
}

impl WindowDraft {
    fn capture(kept: &Kept, row: &Row, unconfirmed: VecDeque<(NextAgent, Draft)>) -> Option<Self> {
        let chat = row.chat.as_str();
        let draft = kept
            .drafts
            .iter()
            .find(|(id, _)| id == chat)
            .map(|(_, d)| d.clone())
            .unwrap_or_default();
        let parked: Vec<_> = kept
            .parked
            .iter()
            .filter(|p| p.chat == chat)
            .cloned()
            .collect();
        let recovered = kept.recovered.get(chat).cloned();
        // Never restore transient request ids on a new client. Already sent
        // comments are reminders, not drafts consuming a permanent slot.
        let mut notes = Notes::default();
        notes.begun.clone_from(&kept.notes.begun);
        notes.all.extend(
            kept.notes
                .all
                .iter()
                .filter(|n| n.waits() || notes.begun.iter().any(|b| b.id == n.id))
                .cloned(),
        );
        let saved = Self {
            owner: Some(DraftOwner::field(row, kept)),
            draft,
            answer_for: kept.answer_for.get(chat).cloned(),
            first_for: kept.first_for.get(chat).cloned(),
            first_drafts: kept
                .first_drafts
                .get(chat)
                .filter(|g| !g.is_empty())
                .map(FirstDrafts::snapshot),
            parked,
            chips: kept.chips.get(chat).cloned().unwrap_or_default(),
            next: kept.next.get(chat).cloned(),
            recovered,
            notes,
            unconfirmed,
        };
        (!saved.empty()).then_some(saved)
    }

    fn initial(saved: &Kept, row: &Row, slot: Option<&Self>) -> Kept {
        let mut kept = Kept {
            open: Some(row.chat.clone()),
            agent: row.agent.clone(),
            folder: row.folder.clone(),
            language: saved.language.clone(),
            disable_web_preview: saved.disable_web_preview,
            disable_terminal_resume: saved.disable_terminal_resume,
            ignore_panel_files: saved.ignore_panel_files,
            ignore_viewer_commands: saved.ignore_viewer_commands,
            window_theme: saved.window_theme,
            list_hidden: true,
            send_with_modifier: saved.send_with_modifier,
            undo_send: saved.undo_send,
            hold_long_answers: saved.hold_long_answers,
            render_math: saved.render_math,
            markdown_drafts: saved.markdown_drafts,
            per_project: saved.per_project.clone(),
            choices: saved.choices.clone(),
            // Notifications and the badge belong to the main window.
            system_notifications: Some(false),
            dock_badge: Some(false),
            ..Default::default()
        };
        if let Some(slot) = slot {
            if !slot.draft.is_empty() {
                kept.drafts.push((row.chat.clone(), slot.draft.clone()));
                if let Some(owner) = &slot.owner {
                    kept.draft_owners.insert(row.chat.clone(), owner.clone());
                }
                if let Some(to) = &slot.answer_for {
                    kept.answer_for.insert(row.chat.clone(), to.clone());
                }
                if let Some(to) = &slot.first_for {
                    kept.first_for.insert(row.chat.clone(), to.clone());
                }
            }
            if let Some(group) = &slot.first_drafts {
                kept.first_drafts.insert(row.chat.clone(), group.clone());
            }
            if !slot.chips.is_empty() {
                kept.chips.insert(row.chat.clone(), slot.chips.clone());
            }
            if let Some(next) = &slot.next {
                kept.next.insert(row.chat.clone(), next.clone());
            }
            if let Some(recovered) = &slot.recovered {
                kept.recovered.insert(row.chat.clone(), recovered.clone());
            }
            kept.notes.clone_from(&slot.notes);
            kept.parked.clone_from(&slot.parked);
        }
        kept
    }
}

struct Link {
    send: Box<Transport>,
    words: async_channel::Receiver<Word>,
}

/// A window ends on close even if the same thread is reopened later.
#[derive(Clone)]
struct Appearance {
    thread: Thread,
    opened: talk::Time,
}

impl Appearance {
    fn owns(&self, row: &Row) -> bool {
        self.opened == row.opened && self.thread.owns(row)
    }
}

struct Child {
    handle: WindowHandle<Shell>,
    model: EntityId,
    appearance: Appearance,
    slot: String,
    front: bool,
    _closed: Subscription,
    // Drop both halves of the connection on window close. A long-running
    // file operation can still have a reference to the old model.
    _reader: Task<()>,
    _send: Rc<Transport>,
}

struct Owner {
    model: WeakEntity<Model>,
    main: WindowHandle<Shell>,
    // The thread can store private attachments without a settings file.
    pasted: Option<std::path::PathBuf>,
    appearance: Appearance,
    slot: String,
    // The old connection is gone. Offer these as drafts, one by one,
    // through the existing recipient-aware recovery controls.
    remaining: VecDeque<(NextAgent, Draft)>,
    pending: BTreeMap<u64, (NextAgent, Draft)>,
}

impl Owner {
    fn offer(&mut self, kept: &mut Kept) {
        if !kept.recovered.contains_key(&self.appearance.thread.chat)
            && let Some(entry) = self.remaining.pop_front()
        {
            kept.recovered
                .insert(self.appearance.thread.chat.clone(), entry);
        }
    }
}

#[derive(Default)]
pub(crate) struct Windows {
    connect: Option<Rc<dyn Fn() -> Link>>,
    children: BTreeMap<String, Child>,
    owner: Option<Owner>,
}

impl Windows {
    pub(crate) fn enable(&mut self, home: Home) {
        self.connect = Some(Rc::new(move || {
            let (send, words) = async_channel::unbounded();
            // The main client's reconnect loop owns engine startup.
            let client = Client::window(
                home.clone(),
                || Ok(()),
                move |word| {
                    let _ = send.send_blocking(word);
                },
            );
            Link {
                send: Box::new(move |r, target| client.ask_at(r, target)),
                words,
            }
        }));
    }

    pub(crate) fn single(&self) -> bool {
        self.owner.is_some()
    }

    pub(crate) fn pasted(&self) -> Option<&std::path::Path> {
        self.owner.as_ref()?.pasted.as_deref()
    }

    /// Closing this window ends its connection before the engine replies.
    /// Let the main client receive the result, with this field's identity.
    pub(crate) fn close_copy(
        &self,
        row: Box<Row>,
        request: Request,
        cx: &mut Context<Model>,
    ) -> bool {
        let Some(owner) = &self.owner else {
            return false;
        };
        let id = cx.entity_id();
        owner
            .model
            .update(cx, |main, cx| {
                if !owner.appearance.owns(&row)
                    || !matches!(&request, Request::CloseIf {expected,..} if *expected == main.target_opening(&row.chat))
                    || main
                        .windows
                        .children
                        .get(&row.chat)
                        .is_none_or(|c| c.model != id)
                    || main.desk.row(&row.chat).is_none_or(|r| {
                        !owner.appearance.owns(r) || r.opening != row.opening || !r.copy
                    })
                    || main.wait_for_engine(cx)
                {
                    return false;
                }
                main.request_close(row, request, Some(owner.slot.clone()), cx);
                true
            })
            .unwrap_or(false)
    }

    pub(crate) fn showing(&self, row: &Row) -> bool {
        self.children
            .get(&row.chat)
            .is_some_and(|c| c.appearance.owns(row))
    }

    pub(crate) fn visible(&self, chat: &str, opened: talk::Time) -> bool {
        self.children
            .get(chat)
            .is_some_and(|child| child.front && child.appearance.opened == opened)
    }

    /// Only the main model delivers notifications. Retire a notice there
    /// as soon as its separate window receives focus, even without new rows.
    pub(crate) fn activation(&self, front: bool, cx: &mut Context<Model>) {
        let Some(owner) = &self.owner else { return };
        let id = cx.entity_id();
        let _ = owner.model.update(cx, |main, cx| {
            if let Some(child) = main.windows.children.get_mut(&owner.appearance.thread.chat)
                && child.model == id
                && child.front != front
            {
                child.front = front;
                cx.notify();
            }
        });
    }

    pub(crate) fn pending(&mut self, id: u64, chat: &str, draft: &Draft, desk: &Desk) {
        if self.owner.is_none() || draft.is_empty() {
            return;
        }
        let Some(row) = desk.row(chat) else { return };
        let next = desk.next_agent().cloned().unwrap_or_else(|| NextAgent {
            agent: row.agent.clone(),
            settings: row.settings.clone(),
        });
        self.unconfirmed(id, chat, next, draft.clone());
    }

    /// Of a separate window: words to offer again if it closes before the
    /// engine answers this request.
    pub(crate) fn unconfirmed(&mut self, id: u64, chat: &str, next: NextAgent, draft: Draft) {
        if let Some(owner) = &mut self.owner
            && owner.appearance.thread.chat == chat
        {
            owner.pending.insert(id, (next, draft));
        }
    }

    pub(crate) fn receipt(&mut self, id: u64) -> bool {
        self.owner
            .as_mut()
            .is_some_and(|o| o.pending.remove(&id).is_some())
    }

    pub(crate) fn copy(
        &self,
        of: &str,
        expected: talk::wire::Opening,
        before: Option<String>,
        question: Option<&str>,
        cx: &mut Context<Model>,
    ) -> bool {
        let Some(owner) = &self.owner else {
            return false;
        };
        // The two clients can receive different lists in the same frame.
        // Dispatch against the source seen in the invoking window.
        let id = cx.entity_id();
        let sent = owner
            .model
            .update(cx, |model, cx| {
                if model.windows.children.get(of).is_none_or(|c| c.model != id)
                    || model
                        .desk
                        .row(of)
                        .is_none_or(|row| !owner.appearance.owns(row))
                    || model.target_opening(of) != expected
                    || model.wait_for_engine(cx)
                {
                    return false;
                }
                model.copy_with_question(of, before, question.map(str::to_owned), cx);
                true
            })
            .unwrap_or(false);
        if !sent {
            return false;
        }
        let main = owner.main;
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, window, _| window.activate_window());
        });
        true
    }

    fn room(&self, kept: &Kept, slot: &str) -> bool {
        // Reserve a draft slot for every open window, even while empty.
        // Never evict another unsent draft to make room.
        kept.window_drafts.contains_key(slot)
            || kept.window_drafts.len()
                + self
                    .children
                    .values()
                    .filter(|child| !kept.window_drafts.contains_key(&child.slot))
                    .count()
                < DRAFTS
    }

    fn reserve(&self, kept: &Kept, row: &Row) -> String {
        if let Some(key) = kept.window_slot(row) {
            return key.clone();
        }
        // Keep the old profile format. A recycled name can have more than
        // one owner, so the map key alone never authorizes a read or write.
        let mut key = row.chat.clone();
        while kept.window_drafts.contains_key(&key)
            || self.children.values().any(|child| child.slot == key)
        {
            key.push('#');
        }
        key
    }

    pub(crate) fn redirect(&self, page: &Page, cx: &mut Context<Model>) -> bool {
        let Some(owner) = &self.owner else {
            return false;
        };
        if page.chat() == Some(&owner.appearance.thread.chat) {
            return false;
        }
        let page = page.clone();
        let main = owner.main;
        cx.defer(move |cx| focus(main, page, cx));
        true
    }
}

fn focus(main: WindowHandle<Shell>, page: Page, cx: &mut App) {
    let _ = main.update(cx, |shell, window, cx| {
        if let Some(id) = page.chat() {
            let m = shell.model.read(cx);
            if let Some(child) = m.windows.children.get(id).map(|c| c.handle)
                && child.update(cx, |_, w, _| w.activate_window()).is_ok()
            {
                return;
            }
            if shell.model.read(cx).desk.row(id).is_none() {
                return;
            }
        }
        window.activate_window();
        shell.model.update(cx, |m, cx| m.go(page, cx));
    });
}

impl Model {
    // The main profile is the only writer. A detached chat gets a copy
    // of these preferences, but never saves its layout over the main one.
    fn change_preference(&mut self, update: impl Fn(&mut Kept) + Copy, cx: &mut Context<Self>) {
        if let Some(owner) = &self.windows.owner
            && owner
                .model
                .update(cx, |main, cx| main.change_preference(update, cx))
                .is_ok()
        {
            return;
        }
        let ignored = self.desk.kept.ignore_viewer_commands;
        update(&mut self.desk.kept);
        if ignored != self.desk.kept.ignore_viewer_commands {
            // Viewer aliases read the profile on every invocation, even in running sessions.
            self.save_and_report(cx);
        } else {
            self.save(cx);
        }
        cx.notify();
    }

    pub(crate) fn choose_window_theme(
        &mut self,
        theme: crate::launch::WindowTheme,
        cx: &mut Context<Self>,
    ) {
        self.change_preference(|k| k.window_theme = theme, cx);
    }

    pub(crate) fn toggle_web_preview(&mut self, cx: &mut Context<Self>) {
        self.change_preference(|k| k.disable_web_preview = !k.disable_web_preview, cx);
    }

    pub(crate) fn toggle_terminal_resume(&mut self, cx: &mut Context<Self>) {
        self.change_preference(|k| k.disable_terminal_resume = !k.disable_terminal_resume, cx);
    }

    pub(crate) fn toggle_viewer_commands(&mut self, cx: &mut Context<Self>) {
        self.change_preference(|k| k.ignore_viewer_commands = !k.ignore_viewer_commands, cx);
    }

    pub(crate) fn toggle_panel_files(&mut self, cx: &mut Context<Self>) {
        self.change_preference(|k| k.ignore_panel_files = !k.ignore_panel_files, cx);
    }

    pub(crate) fn save_window_draft(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = &mut self.windows.owner else {
            return;
        };
        // Closing the only thread also clears its editor. Do not copy
        // this incidental empty field over the last saved message.
        if self
            .desk
            .row(&owner.appearance.thread.chat)
            .is_none_or(|r| !owner.appearance.owns(r))
        {
            return;
        }
        owner.offer(&mut self.desk.kept);
        let id = cx.entity_id();
        let chat = &owner.appearance.thread.chat;
        let pending = owner
            .remaining
            .iter()
            .chain(owner.pending.values())
            .cloned()
            .collect();
        let row = self.desk.row(chat).expect("same opening");
        let slot = WindowDraft::capture(&self.desk.kept, row, pending);
        let key = &owner.slot;
        let _ = owner.model.update(cx, |main, cx| {
            if main
                .windows
                .children
                .get(chat)
                .is_none_or(|c| c.model != id)
            {
                return;
            }
            let drafts = &mut main.desk.kept.window_drafts;
            if drafts.get(key) == slot.as_ref() {
                // Structural equality only means there is no profile to
                // write. A field with identical text can have a new owner
                // version that an earlier close must not consume.
                if let (Some(saved), Some(slot)) = (drafts.get_mut(key), slot) {
                    saved.owner = slot.owner;
                }
                return;
            }
            if let Some(slot) = slot {
                drafts.insert(key.clone(), slot);
            } else {
                drafts.remove(key);
            }
            main.save(cx);
        });
    }

    pub(crate) fn thread_window(
        &mut self,
        chat: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(owner) = &self.windows.owner {
            if owner.appearance.thread.chat == chat {
                let main = owner.main;
                window.remove_window();
                cx.defer(move |cx| {
                    let _ = main.update(cx, |shell, window, cx| {
                        window.activate_window();
                        if shell.model.read(cx).desk.row(&chat).is_some() {
                            shell.model.update(cx, |m, cx| m.go(Page::Chat(chat), cx));
                        }
                    });
                });
            }
            return;
        }
        let Some(main) = window.window_handle().downcast::<Shell>() else {
            return;
        };
        let model = cx.entity();
        cx.defer(move |cx| {
            if let Err(e) = open(&model, main, chat, cx) {
                model.update(cx, |model, cx| {
                    model.diagnostic(tr::WINDOW_FAILED.get(), e.to_string(), cx)
                });
            }
        });
    }
}

fn open(
    model: &Entity<Model>,
    main: WindowHandle<Shell>,
    chat: String,
    cx: &mut App,
) -> anyhow::Result<()> {
    let source = model.read(cx);
    let Some(connect) = source.windows.connect.as_ref() else {
        return Ok(());
    };
    let Some(row) = source
        .desk
        .row(&chat)
        .filter(|_| !talk::snapshot::is_view(&chat))
    else {
        return Ok(());
    };
    if let Some(child) = source.windows.children.get(&chat) {
        let handle = child.handle;
        let _ = handle.update(cx, |_, w, _| w.activate_window());
        return Ok(());
    }
    let unavailable = source.file_edits.borrow().unavailable();
    if let Some(reason) = unavailable {
        model.update(cx, |m, cx| m.say(reason, cx));
        return Ok(());
    }
    let slot = source.windows.reserve(&source.desk.kept, row);
    if !source.windows.room(&source.desk.kept, &slot) {
        model.update(cx, |m, cx| m.say(tr::WINDOW_DRAFT_LIMIT.get().into(), cx));
        return Ok(());
    }
    let title = called(&row.title);
    let appearance = Appearance {
        thread: Thread::of(row),
        opened: row.opened,
    };
    let edits = match source.file_edits.borrow_mut().try_separate(row) {
        Ok(edits) => edits,
        Err(deleting) => {
            let expected = source.target_opening(&chat);
            let done = cx.background_spawn(async move { deleting.wait() });
            cx.spawn(async move |cx| {
                done.await;
                let _ = main.update(cx, |shell, window, cx| {
                    if window.is_window_active()
                        && shell.model.read(cx).target_opening(&chat) == expected
                    {
                        shell
                            .model
                            .update(cx, |m, cx| m.thread_window(chat, window, cx));
                    }
                });
            })
            .detach();
            return Ok(());
        }
    };
    let profile = source.desk.profile.clone();
    let saved = source.desk.kept.window_drafts.get(&slot);
    let mut kept = WindowDraft::initial(&source.desk.kept, row, saved);
    let remaining = saved.map(|w| w.unconfirmed.clone()).unwrap_or_default();
    let warn = !remaining.is_empty();
    let mut owner = Owner {
        model: model.downgrade(),
        main,
        pasted: source.pasted(),
        appearance: appearance.clone(),
        slot: slot.clone(),
        remaining,
        pending: BTreeMap::new(),
    };
    owner.offer(&mut kept);
    let Link { send, words } = connect();
    let send = Rc::<Transport>::from(send);
    let weak_send = Rc::downgrade(&send);
    let child = cx.new(|cx| {
        let mut child = Model::with_transport(
            move |request, target| weak_send.upgrade().map_or(0, |f| f(request, target)),
            None,
            || kept,
            cx,
        );
        child.windows.owner = Some(owner);
        cx.observe(model, |child, main, cx| {
            let theme = main.read(cx).desk.kept.window_theme;
            if child.desk.kept.window_theme != theme {
                child.desk.kept.window_theme = theme;
                cx.notify();
            }
            let ignore = main.read(cx).desk.kept.ignore_viewer_commands;
            if child.desk.kept.ignore_viewer_commands != ignore {
                child.desk.kept.ignore_viewer_commands = ignore;
                cx.notify();
            }
            let ignore = main.read(cx).desk.kept.ignore_panel_files;
            if child.desk.kept.ignore_panel_files != ignore {
                child.desk.kept.ignore_panel_files = ignore;
                cx.notify();
            }
            let disabled = main.read(cx).desk.kept.disable_web_preview;
            if child.desk.kept.disable_web_preview != disabled {
                child.desk.kept.disable_web_preview = disabled;
                cx.notify();
            }
            let disabled = main.read(cx).desk.kept.disable_terminal_resume;
            if child.desk.kept.disable_terminal_resume != disabled {
                child.desk.kept.disable_terminal_resume = disabled;
                cx.notify();
            }
        })
        .detach();
        child.file_edits = edits;
        // Classify private workspaces without making this window a writer
        // of the main window's settings.
        child.desk.profile = profile;
        if warn {
            child.say(tr::WINDOW_UNCONFIRMED.get().into(), cx)
        }
        child
    });
    let recipient = child.downgrade();
    let reader = cx.spawn(async move |cx| {
        while let Ok(first) = words.recv().await {
            let rest = std::iter::from_fn(|| words.try_recv().ok()).take(1_000);
            let batch = std::iter::once(first).chain(rest);
            if recipient.update(cx, |m, cx| m.hear(batch, cx)).is_err() {
                break;
            }
        }
    });
    let child_id = child.entity_id();
    let bounds = Bounds::centered(None, size(px(920.), px(730.)), cx);
    let handle = cx.open_window(crate::launch::window_options(bounds), |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| Shell::new(child, window, cx))
    })?;
    let front = handle.update(cx, |_, w, _| w.is_window_active())?;
    let parent_id = AnyWindowHandle::from(main).window_id();
    let popup_id = AnyWindowHandle::from(handle).window_id();
    let weak = model.downgrade();
    let key = chat.clone();
    let closed = cx.on_window_closed(move |cx, id| {
        if id == parent_id {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, w, _| w.remove_window());
            });
        } else if id == popup_id {
            let _ = weak.update(cx, |m, cx| {
                if m.windows
                    .children
                    .get(&key)
                    .is_some_and(|win| win.model == child_id)
                {
                    m.windows.children.remove(&key);
                    cx.notify();
                }
            });
        }
    });
    model.update(cx, |m, cx| {
        m.windows.children.insert(
            chat,
            Child {
                handle,
                model: child_id,
                appearance,
                slot,
                front,
                _closed: closed,
                _reader: reader,
                _send: send,
            },
        );
        cx.notify();
    });
    Ok(())
}

#[cfg(test)]
mod tests;
