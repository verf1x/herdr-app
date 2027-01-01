//! Past conversations: those begun here, in a terminal or in another program.

use crate::claude::{self, Card, Reader};
use crate::plan::Asks;
use crate::{Agent, codex, list, text};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use talk::{Event, Live, Past, Time};

const ID: &str = "past";
/// Codex tells of so many at once and no more.
const PAGE: usize = 100;
/// Began by a script: nobody spoke there.
const SCRIPT: &str = "sdk-cli";

/// Another program that has a conversation open.
pub struct Opened {
    pub agent: Agent,
    pub session: String,
    pub pid: u32,
    pub live: Live,
    /// The name it shows there.
    pub name: Option<String>,
}

/// Reads a record line by line.
pub struct Reads(Reader);

impl Reads {
    pub fn line(&mut self, line: &[u8]) {
        self.0.line(line);
    }

    /// Read one line in the original file range, including the bytes
    /// skipped when a record holds no part of the conversation.
    pub fn read_line(
        &mut self,
        file: &mut (impl std::io::BufRead + std::io::Seek),
        left: u64,
        line: &mut Vec<u8>,
    ) -> std::io::Result<u64> {
        let n = crate::record_line(file, left, line, &self.0.marks)?;
        if !line.is_empty() {
            self.line(line);
        }
        Ok(n)
    }

    /// Later lines already have a page. Read them for edits and results
    /// of earlier commands, without repeating that page.
    pub fn mark_tail(&mut self) {
        self.0.mark_tail();
    }

    /// All that was said and done, as the events a conversation is made of.
    pub fn end(self) -> Vec<(Time, Event)> {
        self.0.end()
    }
}

impl Agent {
    /// The file of a conversation, where the agent keeps one that is read here.
    /// The others are asked with [`Agent::asks_past`].
    pub fn record(self, session: &str) -> Option<PathBuf> {
        match self {
            // A name is not a path.
            Agent::Claude if !session.contains('/') => claude::file(session),
            _ => None,
        }
    }

    /// Where a conversation is cut for [`crate::Begin`], so that this turn and
    /// all after it are gone. None: the agent has no such turn there.
    pub fn cut(self, session: &str, turn: &str) -> Option<String> {
        match self {
            Agent::Claude => claude::before(&self.record(session)?, turn),
            Agent::Codex => Some(turn.to_owned()),
            Agent::Acp(_) => None,
        }
    }

    /// Whether its conversations are files that are read here.
    pub fn keeps_files(self) -> bool {
        self == Agent::Claude
    }

    pub fn reads(self) -> Reads {
        Reads(Reader::new())
    }

    /// What a file says of its conversation. None: nothing was said there.
    pub fn card(self, file: &Path) -> Option<Card> {
        claude::card(file)
    }

    /// Those that some program has open now.
    pub fn opened(self) -> Vec<Opened> {
        let Agent::Claude = self else { return vec![] };
        let all = claude::live().into_iter();
        all.map(|(session, pid, live, name)| Opened {
            agent: self,
            session,
            pid,
            live,
            name,
        })
        .collect()
    }

    /// How its program is asked for the newest conversations, `from` where the
    /// page before ended.
    pub fn asks_past(self) -> Asks {
        self.asks_threads()
    }

    /// The next question, when the answer was not all.
    pub fn asks_older(self, from: &str) -> Value {
        page(Some(from))
    }

    /// None: the line is about something else.
    pub fn listed(self, line: &Value) -> Option<Result<Page, String>> {
        let told = answer(line)?;
        Some(told.map(|told| {
            let threads = list(&told["data"]).filter_map(codex::listed).collect();
            let older = told["nextCursor"].as_str().map(str::to_owned);
            (threads, older)
        }))
    }

    pub fn asks_one(self, session: &str) -> Asks {
        let params = json!({"threadId": session, "includeTurns": true});
        let mut asks = self.asks_threads();
        asks.lines.pop();
        asks.lines
            .push(json!({"id": ID, "method": "thread/read", "params": params}));
        asks
    }

    pub fn told(self, line: &Value) -> Option<Result<Vec<(Time, Event)>, String>> {
        Some(answer(line)?.map(|told| codex::read(&told["thread"])))
    }

    fn asks_threads(self) -> Asks {
        let mut asks = Agent::Codex.asks_limits();
        asks.lines.pop();
        asks.lines.push(page(None));
        asks
    }
}

/// The conversations of an answer, and where the older ones begin.
pub type Page = (Vec<Past>, Option<String>);

impl Card {
    /// Somebody spoke there, and not a script. `ours`: a conversation of this
    /// app; a command of its agents takes the app's name with it.
    pub fn is_talk(&self, ours: bool) -> bool {
        ours || self.app != SCRIPT && self.app != claude::ENTRY
    }
}

fn page(from: Option<&str>) -> Value {
    json!({"id": ID, "method": "thread/list", "params": {"limit": PAGE, "sortKey": "updated_at", "cursor": from}})
}

fn answer(line: &Value) -> Option<Result<&Value, String>> {
    (line["id"] == ID).then(|| match line.get("error") {
        Some(error) => Err(text(error, "message").to_owned()),
        None => Ok(&line["result"]),
    })
}
