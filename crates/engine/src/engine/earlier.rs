//! Load the beginning of a large Claude record only for requests that need
//! it. Deserializing lines, rebuilding steps and saving attachments take place
//! outside the engine loop. There is at most one reader per conversation.
use super::{Engine, Home, In, News, Refusal, Request, Result, VERSION};
use crate::past::earlier::Earlier;
use talk::Talk;
use talk::kit::Kit;
use talk::wire::WindowCall as Call;

#[derive(Default)]
pub(super) struct Loading {
    // None while the initial read is still deciding whether a prefix exists.
    source: Option<Earlier>,
    waiting: Vec<(u64, Call)>,
}

impl Loading {
    pub fn remove(&mut self, client: u64) {
        self.waiting.retain(|(id, _)| *id != client);
    }
}

pub(super) fn prefix(source: &Earlier, home: &Home) -> Result<Talk> {
    let mut talk = Talk::default();
    for (at, event) in source.read()? {
        talk.hear(crate::chat::filed(event, home), at);
    }
    Ok(talk)
}

impl Engine {
    fn needs_earlier(&self, request: &Request) -> Option<String> {
        match request {
            Request::History { chat, read } => {
                let talk = &self.chats.get(chat)?.kept.talk;
                read.needs_prefix(read.anchor().and_then(|key| talk.locate(key)))
                    .then(|| chat.clone())
            }
            Request::Older {
                chat,
                before,
                count,
            } if before < count => Some(chat.clone()),
            Request::Outline { chat, .. } => Some(chat.clone()),
            Request::Look { chat, words } if !words.trim().is_empty() => Some(chat.clone()),
            Request::Pass { chat, .. }
            | Request::Rewrite { chat, .. }
            | Request::Terminal {
                chat,
                version: VERSION,
                ..
            } => Some(chat.clone()),
            Request::Copy { of, .. } => Some(of.clone()),
            Request::Review {
                chat,
                action: talk::review::Action::Rewind { .. },
                ..
            } => Some(chat.clone()),
            Request::Kit {
                command: Kit::Read { target, .. },
                version: VERSION,
                ..
            }
            | Request::Kit {
                command: Kit::Transfer { .. },
                caller: Some(target),
                version: VERSION,
                ..
            } => self.target(target).ok().flatten(),
            _ => None,
        }
    }

    pub(super) fn request(&mut self, client: u64, mut call: Call) -> Result<()> {
        if !self.may_submit(client, &call) {
            return Ok(());
        }
        if let Request::Pass { chat, .. } = &call.request {
            self.reopen(chat)?;
        }
        if let Some(id) = self.needs_earlier(&call.request)
            && let Some(chat) = self.chats.get(&id)
            && (chat.kept.earlier.is_some() || chat.recent_only() && chat.reads())
        {
            let loading = self.earlier.entry(id.clone()).or_default();
            if loading.waiting.len() >= 128 {
                self.no_prefix(client, call);
                return Ok(());
            }
            // Resolve session aliases only once. A session can move to a
            // different thread while the file is being read.
            if let Request::Kit {
                caller, command, ..
            } = &mut call.request
            {
                match command {
                    Kit::Read { target, .. } => target.clone_from(&id),
                    Kit::Transfer { .. } => *caller = Some(id.clone()),
                    _ => {}
                }
            }
            loading.waiting.push((client, call));
            if loading.source.is_none()
                && !chat.reads()
                && let Some(source) = chat.kept.earlier.clone()
            {
                loading.source = Some(source.clone());
                let (home, to_me) = (self.home.clone(), self.to_me.clone());
                std::thread::spawn(move || {
                    let result = prefix(&source, &home).map(Box::new);
                    let _ = to_me.send(In::Earlier {
                        chat: id,
                        source,
                        result,
                    });
                });
            }
            return Ok(());
        }
        let (id, mark) = (call.id, call.mark);
        let closing = call.request.closing().is_some();
        let error = self.asked_checked(client, call, vec![])?;
        // A successful close has already saved its receipt with the deletion.
        self.complete(
            client,
            id,
            mark.filter(|_| !closing || error.is_some()),
            error,
        );
        Ok(())
    }

    // A copy or search can arrive before the first page itself.
    pub(super) fn after_read(&mut self, chat: &str) -> Result<()> {
        if self
            .earlier
            .get(chat)
            .is_some_and(|job| job.source.is_none())
            && let Some(job) = self.earlier.remove(chat)
        {
            for (client, call) in job.waiting {
                if self.clients.get(client).is_some() {
                    self.request(client, call)?;
                }
            }
        }
        Ok(())
    }

    fn no_prefix(&mut self, client: u64, call: Call) {
        if !self.may_submit(client, &call) {
            return;
        }
        // Complete the outstanding UI operation even when the file is gone.
        match call.request {
            Request::History { chat, read } => self.clients.tell(
                client,
                &News::History {
                    chat,
                    ticket: read.ticket,
                    page: None,
                },
            ),
            Request::Older { chat, before, .. } => self.clients.tell(
                client,
                &News::Older {
                    chat,
                    start: before,
                    items: vec![],
                },
            ),
            Request::Outline { chat, before } => self.clients.tell(
                client,
                &News::Outline {
                    chat,
                    before,
                    first: None,
                    prompts: vec![],
                },
            ),
            Request::Look { chat, words } => self.clients.tell(
                client,
                &News::Looked {
                    chat,
                    words,
                    places: vec![],
                },
            ),
            Request::Kit { .. } => self.replies.push((
                client,
                News::Printed {
                    result: Err("Could not read the beginning of this conversation".into()),
                },
            )),
            _ => {}
        }
        self.complete(client, call.id, call.mark, Some(Refusal::NoReturn));
    }

    pub(super) fn got_earlier(
        &mut self,
        id: &str,
        source: Earlier,
        result: Result<Box<Talk>>,
    ) -> Result<()> {
        let Some(Loading { waiting, .. }) = self.earlier.remove(id) else {
            return Ok(());
        };
        if waiting.is_empty() {
            return Ok(());
        }
        let same = self
            .chats
            .get(id)
            .is_some_and(|c| c.kept.earlier.as_ref() == Some(&source) && !c.reads());
        // Finish updates with the previous places before shifting them.
        self.save()?;
        let Some(earlier) = result.ok().filter(|_| same) else {
            for (client, call) in waiting {
                self.no_prefix(client, call);
            }
            return Ok(());
        };
        if !self.fill(id)? {
            for (client, call) in waiting {
                self.no_prefix(client, call);
            }
            return Ok(());
        }
        let chat = self.chats.get_mut(id).expect("filled");
        let added = chat.prepend(*earlier);
        self.touched.insert(id.to_owned());
        self.commit_changes(None)?;
        let chat = &self.chats[id];
        self.clients.tell_all(
            &chat.watchers,
            &News::Counted {
                chat: id.to_owned(),
                added,
            },
        );
        for (client, mut call) in waiting {
            if self.clients.get(client).is_none() {
                continue;
            }
            if let Request::Older { before, .. } | Request::Outline { before, .. } =
                &mut call.request
            {
                *before = before.saturating_add(added);
            }
            if let Request::History { read, .. } = &mut call.request
                && let talk::history::Cursor::At(place) = &mut read.cursor
            {
                *place = place.saturating_add(added);
            }
            self.request(client, call)?;
        }
        Ok(())
    }
}
