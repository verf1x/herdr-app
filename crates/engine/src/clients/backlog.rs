//! The engine serializes each broadcast once. A writer can combine sidebar
//! rows and, when its window is slow, catch up on other state changes.
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use talk::{
    Body, Grown, Head, Item, Update,
    wire::{News, Row},
};

const BEHIND: usize = 32 * 1024;
const BATCH: usize = 2 * 1024 * 1024;

/// Complete snapshots. A later one replaces an earlier one on the same
/// topic, in place so the agent picker keeps the order of the catalogue.
#[derive(PartialEq)]
enum Topic<'a> {
    Language,
    Projects,
    Agent(&'a str),
    Plans,
    Work,
    Tokens(&'a [talk::Time]),
    Terminals(u64),
    Folder(&'a str),
}

fn topic(news: &News) -> Option<Topic<'_>> {
    Some(match news {
        News::Language { .. } => Topic::Language,
        News::Agent(row) => Topic::Agent(&row.agent),
        News::Projects(_) => Topic::Projects,
        News::Plans { .. } => Topic::Plans,
        News::Work(_) => Topic::Work,
        News::Tokens { days, .. } => Topic::Tokens(days),
        News::TerminalSessions { generation, .. } => Topic::Terminals(*generation),
        News::Moved { folder } => Topic::Folder(folder),
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Event,
    State,
    Rows(Option<Instant>),
}

#[derive(Clone)]
pub(super) struct Frame {
    bytes: Arc<[u8]>,
    kind: Kind,
}
impl Frame {
    pub fn new(news: &News) -> Self {
        let mut line = serde_json::to_vec(news).expect("plain data");
        line.push(b'\n');
        let kind = match news {
            News::Rows { gone, .. } if gone.is_empty() => Kind::Rows(None),
            News::Update { .. } | News::Chat { .. } => Kind::State,
            _ if topic(news).is_some() => Kind::State,
            _ => Kind::Event,
        };
        Self {
            bytes: line.into(),
            kind,
        }
    }

    /// The first changed row sets the deadline. More changes never extend it.
    pub fn sidebar(&mut self) {
        if let Kind::Rows(deadline) = &mut self.kind {
            *deadline = Some(Instant::now() + Duration::from_millis(60));
        }
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn write(
        self,
        out: &mut impl Write,
        lines: &mpsc::Receiver<Frame>,
        waiting: usize,
    ) -> io::Result<usize> {
        let mut bytes = self.len();
        let slow = waiting.saturating_sub(bytes) >= BEHIND;
        let deadline = match self.kind {
            Kind::Rows(due) if !slow => due,
            _ => None,
        };
        if self.kind == Kind::Event || (!slow && deadline.is_none()) || bytes > BATCH {
            out.write_all(&self.bytes)?;
            return Ok(bytes);
        }
        let mut batch = vec![self];
        let mut after = None;
        while bytes < BATCH && batch.len() < 512 {
            let next = if let Some(till) = deadline {
                let Some(wait) = till.checked_duration_since(Instant::now()) else {
                    break;
                };
                let Ok(next) = lines.recv_timeout(wait) else {
                    break;
                };
                next
            } else {
                let Ok(next) = lines.try_recv() else { break };
                next
            };
            bytes += next.len();
            // Never merge across a reply, removal, history page or user event.
            // A live chat frame cuts the sidebar wait short, even on a quiet link.
            if next.kind == Kind::Event
                || bytes > BATCH
                || (deadline.is_some() && next.kind == Kind::State)
            {
                after = Some(next);
                break;
            }
            let urgent = deadline.is_some() && next.kind == Kind::Rows(None);
            batch.push(next);
            if urgent {
                break;
            }
        }
        if batch.len() == 1 {
            out.write_all(&batch[0].bytes)?;
        } else {
            let mut pending = Pending::default();
            for frame in &batch {
                match serde_json::from_slice(&frame.bytes) {
                    Ok(news) => pending.push(news),
                    Err(_) => {
                        // If a future wire type cannot be read back, keep
                        // the original packet and preserve its position.
                        pending.write(out)?;
                        out.write_all(&frame.bytes)?;
                    }
                }
            }
            pending.write(out)?;
        }
        if let Some(frame) = after {
            out.write_all(&frame.bytes)?;
        }
        Ok(bytes)
    }
}

#[derive(Default)]
struct Pending {
    latest: Vec<News>,
    chats: BTreeMap<String, Changes>,
    revision: Option<[u64; 2]>,
    rows: BTreeMap<String, Row>,
}
impl Pending {
    fn push(&mut self, news: News) {
        match news {
            News::Chat {
                chat,
                start,
                items,
                head,
            } => {
                self.chats.insert(
                    chat,
                    Changes {
                        snapshot: Some((start, items, head)),
                        ..Default::default()
                    },
                );
            }
            News::Update { chat, update } => self.chats.entry(chat).or_default().append(*update),
            News::Rows { revision, rows, .. } => {
                self.revision = Some(revision);
                for r in rows {
                    self.rows.insert(r.chat.clone(), r);
                }
            }
            snapshot => {
                let key = topic(&snapshot);
                debug_assert!(key.is_some());
                if let Some(old) = self.latest.iter_mut().find(|n| topic(n) == key) {
                    *old = snapshot;
                } else {
                    self.latest.push(snapshot);
                }
            }
        }
    }

    fn write(&mut self, out: &mut impl Write) -> io::Result<()> {
        let mut send = |news: News| out.write_all(&Frame::new(&news).bytes);
        for snapshot in self.latest.drain(..) {
            send(snapshot)?;
        }
        // Deliver the final words before a sidebar row can indicate completion.
        for (chat, mut changes) in std::mem::take(&mut self.chats) {
            if let Some((start, items, head)) = changes.snapshot.take() {
                send(News::Chat {
                    chat: chat.clone(),
                    start,
                    items,
                    head,
                })?;
            }
            let update = changes.finish();
            if !update.is_empty() {
                send(News::Update {
                    chat,
                    update: Box::new(update),
                })?;
            }
        }
        if let Some(revision) = self.revision.take() {
            let rows = std::mem::take(&mut self.rows).into_values().collect();
            send(News::Rows {
                revision,
                rows,
                gone: vec![],
            })?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Changes {
    snapshot: Option<(usize, Vec<Item>, Box<Head>)>,
    cut: Option<usize>,
    whole: BTreeMap<usize, Item>,
    more: BTreeMap<usize, String>,
    head: Option<Head>,
}
impl Changes {
    fn append(&mut self, next: Update) {
        if let Some(cut) = next.cut {
            self.cut = Some(self.cut.map_or(cut, |was| was.min(cut)));
            self.whole.split_off(&cut);
            self.more.split_off(&cut);
        }
        for (n, item) in next.items {
            self.more.remove(&n);
            self.whole.insert(n, item);
        }
        for g in next.grown {
            match self.whole.get_mut(&g.place).map(|i| &mut i.body) {
                Some(Body::Text { text } | Body::Thought { text }) => text.push_str(&g.more),
                None => self.more.entry(g.place).or_default().push_str(&g.more),
                _ => {}
            }
        }
        if next.head.is_some() {
            self.head = next.head;
        }
    }
    fn finish(self) -> Update {
        Update {
            cut: self.cut,
            head: self.head,
            items: self.whole.into_iter().collect(),
            grown: self
                .more
                .into_iter()
                .map(|(place, more)| Grown { place, more })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use talk::Status;

    fn item(n: usize, s: &str) -> Item {
        Item {
            id: n.to_string(),
            at: 1,
            body: Body::Text { text: s.into() },
            over: false,
            end: None,
        }
    }
    fn change(update: Update) -> News {
        News::Update {
            chat: "a".into(),
            update: Box::new(update),
        }
    }
    fn grow(at: usize, words: &str) -> News {
        change(Update {
            grown: vec![Grown {
                place: at,
                more: words.into(),
            }],
            ..Default::default()
        })
    }
    fn rows(index: u64, status: Status) -> News {
        News::Rows {
            revision: [1, index],
            gone: vec![],
            rows: vec![Row {
                chat: "a".into(),
                status,
                ..Default::default()
            }],
        }
    }
    fn drain(input: Vec<News>) -> Vec<News> {
        drain_frames(input.iter().map(Frame::new))
    }
    fn drain_frames(input: impl IntoIterator<Item = Frame>) -> Vec<News> {
        let (tx, rx) = mpsc::channel();
        let mut waiting = 0;
        for frame in input {
            waiting += frame.len();
            tx.send(frame).unwrap();
        }
        drop(tx);
        let mut out = vec![];
        while let Ok(frame) = rx.recv() {
            let bytes = frame.write(&mut out, &rx, waiting).unwrap();
            waiting -= bytes;
        }
        assert_eq!(waiting, 0);
        std::str::from_utf8(&out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    #[test]
    fn the_newest_catalog_projects_and_usage_wait_in_order_around_replies() {
        let agent = |id: &str, n: usize| {
            News::Agent(talk::wire::AgentRow {
                agent: id.into(),
                name: format!("{id} {n}"),
                installed: true,
                can: Default::default(),
                models: vec![],
                usual: Default::default(),
                acp: None,
            })
        };
        let projects = |n: usize| {
            News::Projects(talk::wire::Projects {
                pinned: vec![format!("/shop/{n}")],
                ..Default::default()
            })
        };
        let plans = |n: usize| News::Plans {
            plans: vec![],
            asking: !n.is_multiple_of(2),
        };
        let moved = |path: &str| News::Moved {
            folder: path.into(),
        };
        let reply = News::Reply { to: 2, error: None };
        let mut input = vec![];
        for n in 0..50 {
            input.extend([
                agent("codex", n),
                agent("claude", n),
                plans(n),
                projects(n),
                moved("/shop"),
                moved("/site"),
            ]);
            input.push(grow(0, &"x".repeat(1024)));
        }
        input.extend([reply.clone(), agent("claude", 50), moved("/site")]);
        let got = drain(input);
        assert_eq!(got.len(), 10);
        assert_eq!(
            got,
            [
                agent("codex", 49),
                agent("claude", 49),
                plans(49),
                projects(49),
                moved("/shop"),
                moved("/site"),
                grow(0, &"x".repeat(50 * 1024)),
                reply,
                agent("claude", 50),
                moved("/site")
            ]
        );
    }

    #[test]
    fn only_a_sidebar_waits_for_the_latest_rows_and_never_across_a_barrier() {
        let sidebar = |index| {
            let mut line = Frame::new(&rows(index, Status::Working));
            line.sidebar();
            line
        };
        let ask = rows(3, Status::Blocked);
        let reply = News::Reply { to: 4, error: None };
        let gone = News::Rows {
            revision: [1, 7],
            rows: vec![],
            gone: vec!["a".into()],
        };
        let chat = grow(0, "live");
        let later = |index| rows(index, Status::Working);
        let got = drain_frames([
            sidebar(1),
            sidebar(2),
            Frame::new(&ask),
            sidebar(4),
            Frame::new(&reply),
            sidebar(5),
            sidebar(6),
            Frame::new(&gone),
            sidebar(8),
            Frame::new(&chat),
            Frame::new(&later(9)),
            sidebar(10),
        ]);
        assert_eq!(
            got,
            [
                ask,
                later(4),
                reply,
                later(6),
                gone,
                later(8),
                chat,
                later(9),
                later(10)
            ]
        );
    }

    #[test]
    fn a_quiet_sidebar_uses_its_first_deadline_even_while_connected() {
        let (_tx, rx) = mpsc::channel();
        let mut first = Frame::new(&rows(1, Status::Working));
        let size = first.len();
        first.sidebar();
        let Kind::Rows(Some(until)) = first.kind else {
            panic!("no sidebar deadline")
        };
        // Keep the sender open. No second update is needed to flush the first.
        let mut out = vec![];
        assert_eq!(first.write(&mut out, &rx, size).unwrap(), size);
        assert!(Instant::now() >= until);
        assert_eq!(
            serde_json::from_slice::<News>(&out).unwrap(),
            rows(1, Status::Working)
        );
    }

    #[test]
    fn slow_windows_receive_the_latest_rows_after_the_last_words() {
        let mut input = vec![rows(1, Status::Working)];
        for i in 2..80 {
            input.push(grow(0, &"x".repeat(1024)));
            input.push(rows(i, Status::Working));
        }
        input.push(change(Update {
            items: vec![(0, item(0, "final"))],
            ..Default::default()
        }));
        input.push(grow(0, " words"));
        input.push(rows(80, Status::Idle));
        let reply = News::Reply { to: 1, error: None };
        input.push(reply.clone());
        input.push(rows(81, Status::Working));
        let got = drain(input);
        assert_eq!(
            got,
            vec![
                change(Update {
                    items: vec![(0, item(0, "final words"))],
                    ..Default::default()
                }),
                rows(80, Status::Idle),
                reply,
                rows(81, Status::Working)
            ]
        );
    }

    #[test]
    fn a_new_snapshot_supersedes_waiting_deltas_and_keeps_only_subsequent_changes() {
        let snapshot = News::Chat {
            chat: "a".into(),
            start: 42,
            items: vec![item(42, "new")],
            head: Box::default(),
        };
        let got = drain(vec![
            grow(42, "old"),
            grow(42, &"x".repeat(BEHIND)),
            snapshot.clone(),
            grow(42, " text"),
            grow(42, "."),
        ]);
        assert_eq!(got, vec![snapshot, grow(42, " text.")]);
    }

    #[test]
    fn joining_growth_replacements_and_cuts_matches_applying_each_in_order() {
        let mut changes = Changes::default();
        let mut original = (0..4).map(|i| item(i, "start")).collect::<Vec<_>>();
        let mut separate = original.clone();
        let mut head = Head::default();
        for n in 0..128 {
            let at = n % 4;
            let update = Update {
                cut: (n % 9 == 0).then_some(at),
                items: if n % 5 == 1 || n % 9 == 0 {
                    (at..4).map(|i| (i, item(i, &n.to_string()))).collect()
                } else {
                    vec![]
                },
                grown: vec![Grown {
                    place: at,
                    more: format!("+{n}"),
                }],
                head: (n % 7 == 0).then_some(Head {
                    since: n as u64,
                    ..Default::default()
                }),
            };
            update.clone().apply(&mut separate, &mut head);
            changes.append(update);
        }
        let mut joined = Head::default();
        changes.finish().apply(&mut original, &mut joined);
        assert_eq!((original, joined), (separate, head));
    }
}
