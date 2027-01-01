//! One versioned JSON Lines member in gzip. This is intentionally a small,
//! inert format. Never deserialize a peer's Row, Item, URL or file name.
use anyhow::{Result, ensure};
use flate2::{Compression, bufread::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use talk::{Body, Item, Reached, Said, Time, Title, kit::Letter, snapshot, wire::Row};

pub(super) const BYTES: usize = 8 * 1024 * 1024;
pub(super) const FILES: usize = 64;
const FORMAT: &str = "herdr-thread-v1";
const MESSAGES: usize = 20_000;
const MESSAGE: usize = 128 * 1024;
const TITLE: usize = 160;
const END: Time = 253_402_300_799_999;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    format: String,
    title: String,
    messages: usize,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Author {
    Person,
    Agent,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Line {
    author: Author,
    at: Time,
    text: String,
}

pub(super) struct Transcript {
    title: String,
    lines: Vec<Line>,
    bytes: usize,
}

/// Just enough for the local title index. The body is loaded on demand.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Stored {
    title: String,
    at: Time,
}

// No C0/C1 controls, bidi overrides, zero-width spaces or embedded BOM.
// Ordinary newlines, tabs, Unicode scripts and emoji joiners are preserved.
fn visible(c: char) -> bool {
    !c.is_control()
        && !matches!(c,'\u{ad}'|'\u{61c}'|'\u{200b}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')
}
fn printable(c: char) -> bool {
    visible(c) || matches!(c, '\n' | '\t' | '\r')
}

fn heading(raw: &str) -> String {
    raw.chars()
        .take(TITLE)
        .map(|c| {
            if visible(c) && !matches!(c, '/' | '\\' | ':') {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn valid_title(title: &str) -> bool {
    !matches!(title, "" | "." | "..") && title == heading(title)
}

impl Stored {
    pub(super) fn row(&self, chat: &str) -> Option<Row> {
        if !snapshot::is_view(chat) || !valid_title(&self.title) || self.at > END {
            return None;
        }
        Some(Row {
            chat: chat.to_owned(),
            title: Title::Words(self.title.clone()),
            agent: "archive".into(),
            opened: self.at.max(1),
            updated: self.at,
            ..Row::default()
        })
    }
}

impl Transcript {
    pub(super) fn new(title: &str) -> Self {
        let title = heading(title);
        Self {
            title: if valid_title(&title) {
                title
            } else {
                "Thread".into()
            },
            lines: Vec::new(),
            bytes: 0,
        }
    }

    /// The visible conversation only. No question ids, agent session,
    /// transitions, tool output, thoughts, attachments or hidden Kit envelope.
    pub(super) fn add(&mut self, items: &[Item]) -> Result<()> {
        for item in items {
            let (author, text) = match &item.body {
                Body::User(said) => (Author::Person, Letter::visible(&said.text)),
                Body::Text { text } => (Author::Agent, text.as_str()),
                _ => continue,
            };
            if text.trim().is_empty() {
                continue;
            }
            ensure!(text.len() <= MESSAGE, "message too large");
            let text = text
                .chars()
                .map(|c| if printable(c) { c } else { ' ' })
                .collect();
            self.push(Line {
                author,
                at: item.at,
                text,
            })?;
        }
        Ok(())
    }

    fn push(&mut self, line: Line) -> Result<()> {
        ensure!(
            self.lines.len() < MESSAGES && line.at <= END,
            "invalid message"
        );
        ensure!(
            line.text.len() <= MESSAGE
                && !line.text.trim().is_empty()
                && line.text.chars().all(printable)
                && line.text.lines().take(4097).count() <= 4096,
            "invalid text"
        );
        ensure!(
            line.author != Author::Person || Letter::parse(&line.text).is_none(),
            "hidden envelope"
        );
        self.bytes += line.text.len();
        ensure!(self.bytes <= BYTES, "transcript too large");
        self.lines.push(line);
        Ok(())
    }

    pub(super) fn stored(&self) -> Stored {
        Stored {
            title: self.title.clone(),
            at: self.lines.last().map_or(0, |l| l.at),
        }
    }

    /// A locally assigned identity. Editing the label or recompressing the
    /// same transcript must not produce another copy.
    pub(super) fn id(&self) -> String {
        let mut digest = Sha256::new();
        for line in &self.lines {
            digest.update([u8::from(line.author == Author::Person)]);
            digest.update(line.at.to_be_bytes());
            digest.update((line.text.len() as u64).to_be_bytes());
            digest.update(line.text.as_bytes());
        }
        let hash = format!("{:x}", digest.finalize());
        format!("{}{}", snapshot::PREFIX, &hash[..32])
    }

    pub(super) fn same(&self, other: &Self) -> bool {
        self.lines == other.lines
    }

    pub(super) fn items(self) -> Vec<Item> {
        self.lines
            .into_iter()
            .enumerate()
            .map(|(i, line)| {
                let body = match line.author {
                    Author::Person => Body::User(Said {
                        text: line.text,
                        files: Vec::new(),
                        transition: None,
                        turn: None,
                        mid: false,
                        reached: Reached::Taken,
                    }),
                    Author::Agent => Body::Text { text: line.text },
                };
                Item {
                    id: format!("archive-{i}"),
                    at: line.at,
                    end: None,
                    over: line.author == Author::Agent,
                    body,
                }
            })
            .collect()
    }

    pub(super) fn encode(&self) -> Result<Vec<u8>> {
        ensure!(!self.lines.is_empty(), "no messages");
        let header = Header {
            format: FORMAT.into(),
            title: self.title.clone(),
            messages: self.lines.len(),
        };
        let mut bytes = serde_json::to_vec(&header)?;
        bytes.push(b'\n');
        for entry in &self.lines {
            serde_json::to_writer(&mut bytes, entry)?;
            bytes.push(b'\n');
            ensure!(bytes.len() <= BYTES, "transcript too large");
        }
        let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
        gzip.write_all(&bytes)?;
        let packed = gzip.finish()?;
        ensure!(packed.len() <= BYTES, "compressed file too large");
        Ok(packed)
    }

    pub(super) fn decode(packed: &[u8]) -> Result<Self> {
        ensure!(packed.len() <= BYTES, "compressed file too large");
        let mut gzip = GzDecoder::new(packed);
        let mut raw = Vec::new();
        gzip.by_ref().take(BYTES as u64 + 1).read_to_end(&mut raw)?;
        ensure!(
            raw.len() <= BYTES && gzip.get_ref().is_empty(),
            "trailing data or oversized file"
        );
        let data = std::str::from_utf8(&raw)?;
        let mut lines = data.split_terminator('\n');
        let first = lines.next().unwrap_or_default();
        ensure!(
            first.starts_with('{') && first.len() <= 2048,
            "invalid header"
        );
        let header: Header = serde_json::from_str(first)?;
        ensure!(
            header.format == FORMAT
                && valid_title(&header.title)
                && (1..=MESSAGES).contains(&header.messages),
            "unsupported header"
        );
        let mut result = Self::new(&header.title);
        for line in lines {
            ensure!(
                line.starts_with('{')
                    && line.len() <= MESSAGE * 6 + 128
                    && result.lines.len() < header.messages,
                "invalid line"
            );
            result.push(serde_json::from_str(line)?)?;
        }
        ensure!(
            result.lines.len() == header.messages,
            "truncated transcript"
        );
        Ok(result)
    }
}
