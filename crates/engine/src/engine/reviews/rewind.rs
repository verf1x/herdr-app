//! The user keeps the original chat. A new copy becomes visible only after
//! the shared checkout is back at the requested boundary. A completed file
//! move has its own durable undo even if the engine dies before saving the copy.
use super::{Chat, Engine, In, News, Report, Reviews, Store, Trouble};
use crate::review::rewind::{Permit, Span};
use anyhow::{Context, Result, ensure};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use talk::kit::{Through, can_branch};
use talk::{Body, Reached};

#[derive(PartialEq, Eq)]
struct Source {
    chat: String,
    folder: String,
    checkout: String,
    agent: String,
    session: Option<String>,
    opened: u64,
    through: Through,
    span: Span,
}

pub(super) struct Preview {
    source: Source,
    permit: Arc<OnceLock<Permit>>,
    until: Instant,
}

pub(super) struct Fork {
    pub source: String,
    pub copy: Chat,
}

impl Reviews {
    pub(in crate::engine) fn forget(&mut self, client: u64) {
        self.previews.remove(&client);
    }

    pub(in crate::engine) fn reserved(&self, id: &str) -> bool {
        self.fork.as_ref().is_some_and(|f| f.copy.kept.id == id)
    }

    pub(in crate::engine) fn locked(&self, id: &str) -> bool {
        self.fork.as_ref().is_some_and(|f| f.source == id)
    }

    pub(super) fn changed(&mut self, checkout: &str) {
        self.previews.retain(|_, p| p.source.checkout != checkout);
    }

    pub(super) fn expire(&mut self, now: Instant) {
        self.previews.retain(|_, p| p.until > now);
    }
}

impl Engine {
    fn source_for_rewind(&mut self, chat: &str, through: &Through) -> Result<Source> {
        ensure!(self.fill(chat)?, "the original conversation is unavailable");
        let original = self.chats.get(chat).context("closed conversation")?;
        let row = original.row();
        let kept = &original.kept;
        let talk = &kept.talk;
        let head = talk.head();
        ensure!(
            original.visible()
                && original.is_quiet()
                && original.in_repository
                && kept.earlier.is_none()
                && kept.capture.is_none()
                && !self.closing.contains_key(chat)
                && can_branch(&row)
                && !row.copy
                && row.going.is_none()
                && row.background.is_none_or(|b| b == (0, 0))
                && head.queue.is_empty()
                && head.asks.is_empty()
                && head.later.is_none(),
            "choose an idle local conversation in a Git checkout"
        );
        let items = talk.items();
        let at = items
            .iter()
            .position(|item| through.matches(item))
            .context("message changed")?;
        let before = match &items[at].body {
            Body::User(said) if !said.mid && said.reached == Reached::Taken => true,
            Body::Text { .. } if items[at].over => false,
            _ => anyhow::bail!("choose a delivered prompt or a finished answer"),
        };
        // A text block may be followed by more tool results in that turn.
        // Cut only at the next actual prompt, never in the middle of a turn.
        let mut messages = Vec::new();
        for item in &items[at..] {
            if let Body::User(said) = &item.body
                && !said.mid
            {
                ensure!(said.reached == Reached::Taken, "a message has no receipt");
                ensure!(
                    messages.len() < crate::review::MAX_TURNS as usize,
                    "too many turns"
                );
                messages.push(Through {
                    id: item.id.clone(),
                    at: item.at,
                });
            }
        }
        ensure!(!messages.is_empty(), "there are no later turns");
        let first = talk
            .turns()
            .checked_sub(messages.len() as u64)
            .context("missing earlier turns")?
            + 1;
        Ok(Source {
            chat: chat.to_owned(),
            folder: kept.folder.clone(),
            checkout: original.checkout().to_owned(),
            agent: kept.agent.clone(),
            session: row.session,
            opened: kept.created,
            through: through.clone(),
            span: Span {
                before,
                first,
                messages,
            },
        })
    }

    pub(super) fn preview_rewind(
        &mut self,
        client: u64,
        chat: &str,
        tag: u64,
        through: &Through,
    ) -> Result<()> {
        let source = self.source_for_rewind(chat, through)?;
        let permit = Arc::new(OnceLock::new());
        let folder = source.checkout.clone();
        let span = source.span.clone();
        self.reviews.previews.insert(
            client,
            Preview {
                source,
                permit: permit.clone(),
                until: Instant::now() + Duration::from_secs(60),
            },
        );
        let (home, chat) = (self.home.clone(), chat.to_owned());
        self.aside(client, move |tell| {
            let answer = Store::open(&home, &folder, &chat)
                .and_then(|store| store.preview_range(&span, &permit))
                .map_err(|why| Trouble::Says(why.to_string()));
            tell(News::Review { chat, tag, answer });
        });
        Ok(())
    }

    pub(super) fn apply_rewind(
        &mut self,
        client: u64,
        chat: &str,
        tag: u64,
        token: &str,
        copy: &str,
        preview: Option<Preview>,
    ) -> Result<()> {
        let preview = preview.context("preview expired")?;
        let source = preview.source;
        ensure!(
            source.chat == chat
                && preview.until > Instant::now()
                && preview.permit.get().is_some_and(|p| p.token == token),
            "preview expired"
        );
        ensure!(
            source == self.source_for_rewind(chat, &source.through)?,
            "the conversation changed"
        );
        ensure!(
            !copy.is_empty()
                && copy.len() <= 128
                && copy
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                && !talk::snapshot::is_view(copy)
                && !self.chats.contains_key(copy)
                && !self.journal.contains(copy)?,
            "choose a new conversation id"
        );
        let original = self.chats.get(chat).context("closed conversation")?;
        let boundary = &source.span.messages[0].id;
        let mut branch = original
            .rewind_copy(copy.to_owned(), boundary)
            .map_err(|_| anyhow::anyhow!("could not copy the earlier conversation"))?;
        branch.update();
        let chat = chat.to_owned();
        self.reviews.fork = Some(Fork {
            source: chat.clone(),
            copy: branch,
        });
        self.reviews.changed(&source.checkout);
        self.reviews.moving = Some(source.checkout.clone());
        let output = self.to_me.clone();
        let (home, copy) = (self.home.clone(), copy.to_owned());
        std::thread::spawn(move || {
            let answer = Store::open(&home, &source.checkout, &chat)
                .and_then(|store| {
                    let permit = preview.permit.get().context("preview expired")?;
                    store.apply_range(&source.span, permit)
                })
                .map(|()| Report::Rewound { copy })
                .map_err(|why| Trouble::Says(why.to_string()));
            let _ = output.send(In::Restored(client, News::Review { chat, tag, answer }));
        });
        Ok(())
    }
}
