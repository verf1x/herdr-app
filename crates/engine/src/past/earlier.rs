//! Open the end of a Claude session. Remember the first complete line, so
//! going back can recover the beginning, even after another turn.
use agents::Agent;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
#[cfg(unix)]
fn identity(_: &File, meta: &std::fs::Metadata) -> Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Ok((meta.dev(), meta.ino()))
}

#[cfg(windows)]
fn identity(file: &File, _: &std::fs::Metadata) -> Result<(u64, u64)> {
    Ok(client::private::identity(file)?)
}

use talk::{Event, Time};

pub(crate) const TAIL: u64 = 24 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Earlier {
    session: String,
    device: u64,
    inode: u64,
    end: u64,
    size: u64,
}

pub struct Record {
    pub events: Vec<(Time, Event)>,
    pub size: u64,
    pub earlier: Option<Earlier>,
}

fn open(session: &str) -> Result<File> {
    let Some(path) = Agent::Claude.record(session) else {
        anyhow::bail!("the conversation is not on this computer any more");
    };
    Ok(File::open(path)?)
}

impl Record {
    pub fn file(session: &str, recent: bool) -> Result<Self> {
        Self::range(
            open(session)?,
            session,
            if recent { TAIL } else { u64::MAX },
        )
    }

    fn range(mut file: File, session: &str, limit: u64) -> Result<Self> {
        let info = file.metadata()?;
        let size = info.len();
        let start = size.saturating_sub(limit);
        // Include the previous byte when the cut falls exactly between
        // records. This also skips a partial UTF-8 character without decoding.
        let seek = start.saturating_sub(1);
        file.seek(SeekFrom::Start(seek))?;
        let mut lines = BufReader::with_capacity(256 << 10, file);
        let earlier = if start > 0 {
            let end = seek + lines.by_ref().take(size - seek).skip_until(b'\n')? as u64;
            let (device, inode) = identity(lines.get_ref(), &info)?;
            Some(Earlier {
                session: session.to_owned(),
                device,
                inode,
                end,
                size,
            })
        } else {
            None
        };
        let from = earlier.as_ref().map_or(seek, |p| p.end);
        let events = parse(lines, size - from, None)?;
        Ok(Self {
            events,
            size,
            earlier,
        })
    }
}

impl Earlier {
    pub fn read(&self) -> Result<Vec<(Time, Event)>> {
        self.prefix(open(&self.session)?)
    }

    fn prefix(&self, file: File) -> Result<Vec<(Time, Event)>> {
        let info = file.metadata()?;
        ensure!(
            identity(&file, &info)? == (self.device, self.inode)
                && info.len() >= self.size
                && self.end <= self.size,
            "the session file was replaced or shortened"
        );
        // The last page can contain the result of an earlier action, or
        // replace a message in that part. Stop at the original file length
        // even if another turn was appended since we opened the thread.
        parse(
            BufReader::with_capacity(256 << 10, file),
            self.size,
            Some(self.end),
        )
    }
}

fn parse(
    mut lines: BufReader<File>,
    size: u64,
    boundary: Option<u64>,
) -> Result<Vec<(Time, Event)>> {
    let mut reads = Agent::Claude.reads();
    let mut line = Vec::new();
    let mut at = 0;
    while at < size {
        if boundary == Some(at) {
            reads.mark_tail();
        }
        let n = reads.read_line(&mut lines, size - at, &mut line)?;
        ensure!(n > 0, "the session was shortened while reading");
        ensure!(
            boundary.is_none_or(|end| end >= at + n || end <= at),
            "the session file changed while open"
        );
        at += n;
    }
    Ok(reads.end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn said(events: &[(Time, Event)]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|(_, e)| match e {
                Event::Sent(m) => Some(m.text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_result_after_the_cut_still_completes_the_earlier_command() {
        let prompt = r#"{"type":"user","uuid":"u","parentUuid":"p","message":{"content":"Order from the shop"}}"#;
        let action = r#"{"type":"assistant","uuid":"a","message":{"id":"m","content":[{"type":"tool_use","id":"t","name":"Bash","input":{"description":"Count parcels","command":"wc -l orders.txt"}}],"stop_reason":"tool_use"}}"#;
        let result = r#"{"type":"user","uuid":"r","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":"Fifteen parcels"}]}}"#;
        let answer = r#"{"type":"assistant","uuid":"b","message":{"id":"n","content":[{"type":"text","text":"Ready"}],"stop_reason":"end_turn"}}"#;
        let rewrite = r#"{"type":"user","uuid":"c","parentUuid":"p","message":{"content":"Order from the site"}}"#;
        for tail in [
            format!("{result}\n{answer}\n"),
            format!("{rewrite}\n{answer}\n"),
        ] {
            let mut f = tempfile::NamedTempFile::new().unwrap();
            write!(f, "{prompt}\n{action}\n{tail}").unwrap();
            let load = |events: Vec<(Time, Event)>| {
                let mut t = talk::Talk::default();
                for (at, event) in events {
                    t.hear(event, at);
                }
                t
            };
            let r = Record::range(f.reopen().unwrap(), "shop", tail.len() as u64).unwrap();
            let mut recent = load(r.events);
            let earlier = load(r.earlier.unwrap().prefix(f.reopen().unwrap()).unwrap());
            recent.prepend(earlier);
            let whole = load(
                Record::range(f.reopen().unwrap(), "shop", u64::MAX)
                    .unwrap()
                    .events,
            );
            assert_eq!(recent.items(), whole.items());
            if tail.starts_with(result) {
                for (text, place) in [
                    ("ORDER FROM", 0),
                    ("count PARCELS", 1),
                    ("ORDERS.txt", 1),
                    ("FIFTEEN", 1),
                    ("ready", 2),
                ] {
                    let phrase = talk::Phrase::new(text).unwrap();
                    assert!(phrase.is_said(&recent.items()[place]), "{text}");
                }
            }
        }
    }

    #[test]
    fn history_reads_each_whole_line_on_one_side_of_the_cut() {
        let first = "{\"type\":\"user\",\"uuid\":\"u1\",\"message\":{\"content\":\"café\"}}\n";
        let last = "{\"type\":\"user\",\"uuid\":\"u2\",\"message\":{\"content\":\"order\"}}\n";
        let mut f = tempfile::NamedTempFile::new().unwrap();
        write!(f, "{first}{last}").unwrap();
        for start in [first.find('é').unwrap() + 1, first.len() - 1, first.len()] {
            let r = Record::range(
                f.reopen().unwrap(),
                "shop",
                (first.len() + last.len() - start) as u64,
            )
            .unwrap();
            assert_eq!(said(&r.events), ["order"]);
            let earlier = r.earlier.unwrap();
            assert_eq!(
                said(&earlier.prefix(f.reopen().unwrap()).unwrap()),
                ["café"]
            );
            assert!(earlier.prefix(tempfile::tempfile().unwrap()).is_err());
        }
        let all = Record::range(f.reopen().unwrap(), "shop", u64::MAX).unwrap();
        assert_eq!(said(&all.events), ["café", "order"]);
        assert!(all.earlier.is_none());
        let r = Record::range(f.reopen().unwrap(), "shop", 2).unwrap();
        assert!(r.events.is_empty());
        let earlier = r.earlier.unwrap();
        writeln!(f, "{last}").unwrap();
        assert_eq!(
            said(&earlier.prefix(f.reopen().unwrap()).unwrap()),
            ["café", "order"]
        );
        f.as_file().set_len(0).unwrap();
        assert!(earlier.prefix(f.reopen().unwrap()).is_err());
    }
}
