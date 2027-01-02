//! The ordinary history reader includes earlier pages without moving a
//! subscription or resuming an agent. One page is outstanding at a time.
use super::{disk, portable::Transcript, *};
use anyhow::{Result, ensure};
use gpui::{PromptButton, PromptLevel};
use talk::history::{Anchor, Cursor, Page as History};

const RECORDS: usize = 100_000;

pub(in crate::model) struct Export {
    row: Row,
    path: PathBuf,
    copy: Option<Transcript>,
    place: usize,
    count: Option<usize>,
    ticket: u64,
    request: u64,
    _limit: Task<()>,
}

fn consistent(old: &Row, current: Option<&Row>) -> bool {
    current.is_some_and(|r| {
        r.chat == old.chat
            && r.agent == old.agent
            && r.opened == old.opened
            && r.session == old.session
            && r.updated == old.updated
            && r.turn == old.turn
            && r.title == old.title
            && r.status == Status::Idle
            && !r.reading
            && r.terminal.is_none()
    })
}

impl Export {
    pub(in crate::model) fn matches(&self, chat: &str, ticket: u64) -> bool {
        self.row.chat == chat && self.ticket == ticket && self.copy.is_some()
    }

    pub(in crate::model) fn rejected(&self, request: u64) -> bool {
        self.request == request
    }

    fn extend(&mut self, page: Option<History>) -> Result<(Vec<Item>, Option<Cursor>)> {
        let page = page.ok_or_else(|| anyhow::anyhow!("missing page"))?;
        ensure!(
            page.start == self.place && !page.items.is_empty() && page.items.len() <= history::PAGE,
            "out of order"
        );
        self.place += page.items.len();
        let length = self.place.saturating_add(page.newer);
        ensure!(
            length <= RECORDS && *self.count.get_or_insert(length) == length,
            "size changed"
        );
        let next = (page.newer > 0)
            .then(|| Cursor::After(Anchor::here(self.place - 1, page.items.last().unwrap())));
        Ok((page.items, next))
    }
}

impl Model {
    pub(crate) fn can_export(&self, row: &Row) -> bool {
        self.home_folder().is_some()
            && self.exporting.is_none()
            && (is_view(&row.chat)
                || (self.desk.engine == Engine::Here && consistent(row, Some(row))))
    }

    pub(in crate::model) fn export_thread(
        &mut self,
        chat: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.desk.row(&chat).filter(|r| self.can_export(r)).cloned() else {
            return;
        };
        let answer = w.prompt(
            PromptLevel::Warning,
            tr::EXPORT_THREAD.get(),
            Some(tr::EXPORT_WORDS.get()),
            &[
                PromptButton::Ok(tr::PICK_ARCHIVE_FILE.get().into()),
                PromptButton::Cancel(tr::CANCEL.get().into()),
            ],
            cx,
        );
        let folder = self.home_folder().unwrap().to_owned();
        cx.spawn(async move |model, cx| {
            if !matches!(answer.await, Ok(0)) {
                return;
            }
            let Ok(path) = model.update(cx, |_, cx| {
                cx.prompt_for_new_path(&folder, Some("thread.jsonl.gz"))
            }) else {
                return;
            };
            let Ok(path) = path.await else { return };
            let _ = model.update(cx, |m, cx| match path {
                Ok(Some(path)) => m.begin_export(row, path, cx),
                Ok(None) => {}
                Err(_) => m.failure(tr::EXPORT_FAILED.get().into(), cx),
            });
        })
        .detach();
    }

    fn begin_export(&mut self, row: Row, path: PathBuf, cx: &mut Context<Self>) {
        if !self
            .desk
            .row(&row.chat)
            .is_some_and(|r| self.can_export(r) && consistent(&row, Some(r)))
        {
            return self.failure(tr::EXPORT_FAILED.get().into(), cx);
        }
        let title = crate::words::called(&row.title);
        let mut copy = Transcript::new(&title);
        if is_view(&row.chat) {
            let Some(library) = self.library.as_ref() else {
                return;
            };
            let home = self.home_folder().unwrap().to_owned();
            let local = self.desk.kept.imported.get(&row.chat).cloned();
            let file = library.dir.join(&row.chat);
            self.finish_export(cx, move || {
                if let Some(record) = local {
                    copy = disk::saved(&home, &row.chat, &record)?;
                } else {
                    let items = disk::snapshot_items(&file)?;
                    ensure!(items.len() <= RECORDS, "oversize");
                    copy.add(&items)?;
                }
                disk::export(&path, &copy)
            });
            return;
        }
        let read = Feed::history_request(Cursor::First);
        let ticket = read.ticket;
        let request = self.request(Request::History {
            chat: row.chat.clone(),
            read,
        });
        let limit = cx.spawn(async move |m, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(60))
                .await;
            let _ = m.update(cx, |m, cx| m.cancel_export(cx));
        });
        self.exporting = Some(Box::new(Export {
            row,
            path,
            copy: Some(copy),
            place: 0,
            count: None,
            ticket,
            request,
            _limit: limit,
        }));
    }

    pub(in crate::model) fn cancel_export(&mut self, cx: &mut Context<Self>) {
        if self.exporting.take().is_some() {
            self.failure(tr::EXPORT_FAILED.get().into(), cx)
        }
    }

    pub(in crate::model) fn export_page(&mut self, page: Option<History>, cx: &mut Context<Self>) {
        let Some(out) = self.exporting.as_mut() else {
            return;
        };
        let Ok((items, next)) = out.extend(page) else {
            return self.cancel_export(cx);
        };
        let Some(mut copy) = out.copy.take() else {
            return;
        };
        let ticket = out.ticket;
        // A single page can contain megabytes. Keep unwrapping, validating
        // and copying messages off the window thread. Never queue a second
        // page before the first one has been checked.
        let work = cx.background_spawn(async move { copy.add(&items).map(|()| copy) });
        cx.spawn(async move |model, cx| {
            let result = work.await;
            let _ = model.update(cx, |m, cx| {
                let Some(out) = m.exporting.as_mut().filter(|o| o.ticket == ticket) else {
                    return;
                };
                let Ok(copy) = result else {
                    return m.cancel_export(cx);
                };
                if !consistent(&out.row, m.desk.row(&out.row.chat)) {
                    return m.cancel_export(cx);
                }
                if let Some(cursor) = next {
                    let read = Feed::history_request(cursor);
                    out.copy = Some(copy);
                    out.ticket = read.ticket;
                    out.request = (m.transport)(
                        Request::History {
                            chat: out.row.chat.clone(),
                            read,
                        },
                        None,
                    );
                } else {
                    let path = m.exporting.take().unwrap().path;
                    m.finish_export(cx, move || disk::export(&path, &copy))
                }
            });
        })
        .detach();
    }

    fn finish_export(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Result<()> + Send + 'static,
    ) {
        let work = cx.background_spawn(async move { work() });
        cx.spawn(async move |model, cx| {
            let done = work.await;
            let _ = model.update(cx, |m, cx| match done {
                Ok(()) => m.say(tr::ARCHIVE_WRITTEN.get().into(), cx),
                Err(_) => m.failure(tr::EXPORT_FAILED.get().into(), cx),
            });
        })
        .detach();
    }

    pub(crate) fn import_thread(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.home_folder().is_none() || self.importing {
            return;
        }
        let answer = w.prompt(
            PromptLevel::Info,
            tr::IMPORT_THREAD.get(),
            Some(tr::IMPORT_WORDS.get()),
            &[
                PromptButton::Ok(tr::PICK_ARCHIVE_FILE.get().into()),
                PromptButton::Cancel(tr::CANCEL.get().into()),
            ],
            cx,
        );
        cx.spawn(async move |model, cx| {
            if !matches!(answer.await, Ok(0)) {
                return;
            }
            let Ok(paths) = model.update(cx, |_, cx| {
                cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some(tr::IMPORT_THREAD.get().into()),
                })
            }) else {
                return;
            };
            let Ok(paths) = paths.await else { return };
            let _ = model.update(cx, |m, cx| match paths {
                Ok(Some(files)) if files.len() == 1 => {
                    m.begin_import(files.into_iter().next().unwrap(), cx)
                }
                Ok(None) => {}
                _ => m.failure(tr::IMPORT_FAILED.get().into(), cx),
            });
        })
        .detach();
    }

    fn begin_import(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.importing {
            return;
        }
        self.importing = true;
        let work =
            cx.background_spawn(async move { disk::read(&path).map(|copy| (copy.id(), copy)) });
        cx.spawn(async move |model, cx| {
            let result = work.await;
            let _ = model.update(cx, |m, cx| {
                m.importing = false;
                match result {
                    Ok((id, copy)) => m.install_archive(id, copy, cx),
                    Err(_) => m.failure(tr::IMPORT_FAILED.get().into(), cx),
                }
            });
        })
        .detach();
    }

    fn install_archive(&mut self, id: String, copy: Transcript, cx: &mut Context<Self>) {
        let Some(home) = self.home_folder().map(PathBuf::from) else {
            return;
        };
        let known = self.desk.kept.imported.contains_key(&id);
        let collision =
            self.desk.row(&id).is_some() || self.archived().iter().any(|r| r.chat == id);
        if !known && (collision || self.desk.kept.imported.len() >= portable::FILES) {
            return self.failure(tr::ARCHIVE_CONFLICT.get().into(), cx);
        }
        self.importing = true;
        let work = cx.background_spawn(async move { disk::install(&home, &copy) });
        cx.spawn(async move |model, cx| {
            let result = work.await;
            let _ = model.update(cx, |m, cx| {
                m.importing = false;
                let Ok(stored) = result else {
                    return m.failure(tr::IMPORT_FAILED.get().into(), cx);
                };
                if known {
                    if m.desk.kept.imported.get(&id) != Some(&stored) {
                        return m.failure(tr::ARCHIVE_CONFLICT.get().into(), cx);
                    }
                    m.show_view(id, cx);
                    m.say(tr::ALREADY_IMPORTED.get().into(), cx);
                    return;
                }
                let Some(row) = stored.row(&id) else { return };
                if m.desk.row(&id).is_some() || m.archived().iter().any(|r| r.chat == id) {
                    return m.failure(tr::ARCHIVE_CONFLICT.get().into(), cx);
                }
                let dir = m.home_folder().unwrap().join(snapshot::DIR);
                let library = m.library.get_or_insert_with(|| Library {
                    dir,
                    index: Index::default(),
                    kit: false,
                });
                library.index.rows.push(row);
                m.desk.kept.imported.insert(id.clone(), stored);
                m.show_view(id, cx);
                m.save(cx);
            });
        })
        .detach();
    }
}
