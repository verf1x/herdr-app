//! Text brought back from a conversation is always editable before sending.
use super::*;

impl Model {
    pub(super) fn cancel_recall(&mut self, chat: &str) {
        self.recall.take_if(|(id, _)| id == chat);
    }

    pub(super) fn take_recall(
        &mut self,
        chat: &str,
        ticket: u64,
    ) -> Option<(String, history::Read)> {
        self.recall
            .take_if(|(id, read)| id == chat && read.ticket == ticket)
    }

    pub(super) fn reuse_prompt(
        &mut self,
        chat: &str,
        read: &history::Read,
        cx: &mut Context<Self>,
    ) {
        self.recall = None;
        if !self.can_append(chat) {
            return;
        }
        let Some(open) = self.here() else { return };
        let Some(place) = read.anchor().and_then(|a| a.hint) else {
            return;
        };
        let feed = open.feed.read(cx);
        let local = feed
            .rows()
            .item(place)
            .or_else(|| feed.latest().item(place));
        if local.is_some() || !open.head.paged {
            let text = prompt_text(read, local);
            self.insert_prompt(chat, text, cx);
        } else {
            // Read only the chosen message. Do not fetch a page of tool
            // output, move the viewport or reuse the one-line index text.
            let id = self.request(Request::History {
                chat: chat.into(),
                read: read.clone(),
            });
            self.asked
                .insert(id, Asked::History(chat.into(), read.ticket));
            self.recall = Some((chat.into(), read.clone()));
        }
    }

    pub(super) fn prompt_text(
        &mut self,
        chat: &str,
        read: &history::Read,
        item: Option<&Item>,
        cx: &mut Context<Self>,
    ) {
        self.insert_prompt(chat, prompt_text(read, item), cx)
    }

    fn insert_prompt(&mut self, chat: &str, text: Option<String>, cx: &mut Context<Self>) {
        if !self.can_append(chat) {
            return;
        }
        if let Some(text) = text {
            cx.emit(Happened::Append(Draft {
                text,
                files: vec![],
            }));
        } else {
            self.say(tr::PROMPT_TEXT_UNAVAILABLE.get().into(), cx);
        }
    }

    pub(super) fn note_side(&mut self, of: &str, chat: &str) {
        let Some(row) = self.desk.row(of) else { return };
        let side = SideQuestion {
            source: row.chat.clone(),
            session: row.session.clone(),
            agent: row.agent.clone(),
            folder: row.folder.clone(),
            opened: row.opened,
            question: new_id(),
        };
        self.desk.sides.insert(chat.to_owned(), side);
    }

    pub(crate) fn side_source(&self, cx: &gpui::App) -> Option<&Row> {
        let chat = self.desk.page.chat()?;
        let side = self.desk.sides.get(chat)?;
        let row = self.desk.open()?;
        let source = self.desk.row(&side.source)?;
        let page = self.here()?;
        if row.ended != Ended::Done
            || row.status != Status::Idle
            || row.copy
            || page.head.status != Status::Idle
            || source.session != side.session
            || source.agent != side.agent
            || source.opened != side.opened
            || source.folder != side.folder
            || source.reading
            || source.status == Status::Blocked
            || self.editing(&source.chat)
            || page
                .feed
                .read(cx)
                .latest()
                .reply_to(&side.question)
                .is_none()
            || self.waiting_question(&source.chat)
        {
            return None;
        }
        Some(source)
    }

    pub(crate) fn use_side(&mut self, chat: &str, cx: &mut Context<Self>) {
        if self.desk.page.chat() != Some(chat) {
            return;
        }
        let Some(source) = self.side_source(cx).map(|row| row.chat.clone()) else {
            return;
        };
        let side = &self.desk.sides[chat];
        let Some(answer) = self
            .here()
            .and_then(|o| o.feed.read(cx).latest().reply_to(&side.question))
        else {
            return;
        };
        let draft = quoted(&answer.collect::<Vec<_>>().join("\n\n"));
        self.desk.sides.remove(chat);
        self.go(Page::Chat(source), cx);
        cx.emit(Happened::Append(draft));
    }

    fn waiting_question(&self, chat: &str) -> bool {
        self.open
            .iter()
            .any(|o| o.chat == chat && !o.head.asks.is_empty())
            || self
                .desk
                .rows()
                .iter()
                .any(|r| r.parent.as_deref() == Some(chat) && !r.child_asks.is_empty())
    }

    pub(crate) fn can_append(&self, chat: &str) -> bool {
        !snapshot::is_view(chat)
            && self.desk.page.chat() == Some(chat)
            && self.desk.row(chat).is_some()
            && self.edit().is_none()
            && self.here().is_some()
            && !self.waiting_question(chat)
    }

    pub(super) fn quote(&mut self, chat: &str, text: &str, cx: &mut Context<Self>) {
        if self.can_append(chat) && !text.trim().is_empty() {
            cx.emit(Happened::Append(quoted(text)));
        }
    }
}

fn prompt_text(read: &history::Read, item: Option<&Item>) -> Option<String> {
    let item = item?;
    if !read.anchor()?.matches(item) {
        return None;
    }
    prompts::own_words(item).map(str::to_owned)
}

fn quoted(text: &str) -> Draft {
    let mut quote = String::with_capacity(text.len() + 4);
    for line in text.lines() {
        quote.push_str("> ");
        quote.push_str(line);
        quote.push('\n');
    }
    // Leave the caret on a new paragraph outside the Markdown quotation.
    quote.push('\n');
    Draft {
        text: quote,
        files: vec![],
    }
}
