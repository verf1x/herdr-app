//! Comments of the person on lines of code: they wait beside the code and go to
//! the agent with a message. Where a line has moved to, what the agent reads.

use feed::lang::book as tr;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use talk::{Line, Mark, Time};

/// How long one that was sent stays as a reminder.
pub(crate) const KEPT: Time = 3 * 86_400_000;
/// Lines of code that the agent reads again with a comment.
const QUOTE: usize = 14;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Note {
    pub id: String,
    /// The checkout, and the file in it.
    pub root: String,
    pub path: String,
    /// Lines from 1, both ends included.
    pub from: u32,
    pub to: u32,
    pub quote: String,
    /// They are numbers of the file as it was: the lines are deleted.
    pub old: bool,
    pub text: String,
    /// 0: it waits.
    pub sent: Time,
}

/// Where the lines of a comment are now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub from: u32,
    pub to: u32,
    /// They were changed: the numbers are the old ones.
    pub lost: bool,
}

impl Note {
    pub fn waits(&self) -> bool {
        self.sent == 0
    }

    /// Its file on the disk.
    pub fn file(&self) -> PathBuf {
        Path::new(&self.root).join(&self.path)
    }

    pub fn spot(&self) -> Spot {
        Spot {
            from: self.from,
            to: self.to,
            lost: false,
        }
    }

    /// Edits above move the lines, an edit inside loses them. `line`: by its
    /// number from 0, None where it is not known.
    fn find<'a>(
        &self,
        candidates: impl Iterator<Item = usize>,
        line: impl Fn(usize) -> Option<&'a str>,
    ) -> Spot {
        if self.quote.trim().is_empty() {
            return self.spot();
        }
        let want: Vec<String> = self.quote.split('\n').map(plain).collect();
        let last = want.len() - 1;
        let is_at = |at: usize| {
            want.iter().enumerate().all(|(n, want)| {
                let Some(line) = line(at + n).map(plain) else {
                    return false;
                };
                match n {
                    // A part of one line is quoted as it was chosen.
                    0 if last == 0 => line.contains(want),
                    0 => line.ends_with(want),
                    n if n == last => line.starts_with(want),
                    _ => line == *want,
                }
            })
        };
        for at in candidates {
            if is_at(at) {
                return Spot {
                    from: at as u32 + 1,
                    to: (at + last) as u32 + 1,
                    lost: false,
                };
            }
        }
        Spot {
            lost: true,
            ..self.spot()
        }
    }

    /// In the text of the file.
    pub fn locate(&self, text: &str) -> Spot {
        let lines: Vec<&str> = text.split('\n').collect();
        self.locate_among(&lines)
    }

    fn locate_among(&self, lines: &[&str]) -> Spot {
        let first = (self.from.saturating_sub(1) as usize).min(lines.len().saturating_sub(1));
        let near = (0..lines.len()).flat_map(|far| {
            let up = first.checked_sub(far);
            let down = (far > 0 && first + far < lines.len()).then_some(first + far);
            up.into_iter().chain(down)
        });
        self.find(near, |n| lines.get(n).copied())
    }

    /// In a diff, which has some lines of the file. None: these are not among them.
    pub fn locate_in(&self, diff: &[Line]) -> Option<Spot> {
        let number = |l: &Line| match self.old {
            true => (l.mark == Mark::Removed).then_some(l.old).flatten(),
            false => l.new,
        };
        // A three-line hunk can start millions of lines into a file. Build the
        // index from just those lines, keeping the nearest match, earlier on a tie.
        let lines: HashMap<_, _> = diff
            .iter()
            .filter_map(|line| {
                let n = number(line)?.checked_sub(1)?;
                Some((n as usize, line.text.as_str()))
            })
            .collect();
        let first = self.from.saturating_sub(1) as usize;
        let mut near: Vec<_> = lines.keys().copied().collect();
        near.sort_unstable_by_key(|&n| (n.abs_diff(first), n));
        let spot = self.find(near.into_iter(), |n| lines.get(&n).copied());
        lines
            .contains_key(&(spot.from.saturating_sub(1) as usize))
            .then_some(spot)
    }

    /// Which lines it is about.
    pub fn lines(&self, spot: Spot) -> String {
        let (a, b) = (spot.from, spot.to);
        match (a == b, self.old) {
            (true, false) => format!("{} {a}", tr::LINE.get()),
            (true, true) => format!("{} {a}", tr::DELETED_LINE.get()),
            (false, false) => format!("{} {a}–{b}", tr::LINES.get()),
            (false, true) => format!("{} {a}–{b}", tr::DELETED_LINES.get()),
        }
    }

    /// What stands over its words. `named`: it is away from its lines and names them.
    pub fn about(&self, spot: Spot, named: bool) -> String {
        let lines = named.then(|| self.lines(spot));
        let lost = spot.lost.then(|| tr::CODE_HAS_CHANGED.get().into());
        let sent = (!self.waits()).then(|| tr::SENT.get().into());
        let all: Vec<String> = [lines, lost, sent].into_iter().flatten().collect();
        all.join(" · ")
    }
}

/// A quote of a diff has spaces for tabs and a file may end its lines another
/// way: to find a place both are the same.
fn plain(line: &str) -> String {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        match c {
            ' ' | '\t' if out.ends_with(' ') => {}
            ' ' | '\t' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// What the agent reads. `home`: where it works, paths there are short.
pub fn told(notes: &[(Note, Spot)], home: &str) -> String {
    let mut notes: Vec<_> = notes.iter().collect();
    notes.sort_by(|a, b| a.0.path.cmp(&b.0.path).then(a.1.from.cmp(&b.1.from)));
    let one = |(note, spot): &&(Note, Spot)| {
        let path = match note.root == home || Path::new(&note.path).is_absolute() {
            true => note.path.clone(),
            false => format!("{}/{}", note.root, note.path),
        };
        let mut head = format!("{path}:{}", spot.from);
        if spot.to > spot.from {
            head += &format!("-{}", spot.to);
        }
        if note.old {
            head += tr::DELETED_LINES_SUFFIX.get();
        }
        if spot.lost {
            head += tr::LINE_NUMBERS_CHANGED.get();
        }
        let lines = note.quote.split('\n');
        let more = lines.clone().nth(QUOTE).map(|_| "> …\n".to_owned());
        let quote = lines.take(QUOTE).map(|l| format!("> {l}\n"));
        let quote: String = quote.chain(more).collect();
        let word = tr::COMMENT_NOUN.get();
        format!("{head}\n{quote}\n{word}: {}", note.text)
    };
    let all: Vec<String> = notes.iter().map(one).collect();
    all.join("\n\n")
}

pub type Located = Vec<(Note, Spot)>;

/// Read one file at a time and split its lines just once for all its comments.
/// Deleted lines refer to the old file, even if identical text still exists.
fn positions(notes: &[Note], end: Instant) -> Vec<Spot> {
    let mut files: HashMap<PathBuf, Vec<usize>> = HashMap::new();
    let mut spots = Vec::with_capacity(notes.len());
    for (i, note) in notes.iter().enumerate() {
        spots.push(note.spot());
        if !note.old {
            files.entry(note.file()).or_default().push(i);
        }
    }
    for (path, group) in files {
        if Instant::now() >= end {
            break;
        }
        let Ok(Some(text)) = papers::disk::whole_text(&path, 16 << 20) else {
            continue;
        };
        let lines: Vec<_> = text.split('\n').collect();
        for i in group {
            if Instant::now() >= end {
                return spots;
            }
            spots[i] = notes[i].locate_among(&lines);
        }
    }
    spots
}

/// Keep the original numbers on timeout. Neither the file nor the deadline
/// may hold a frame, including a frame in another window of the same app.
pub fn as_now(
    notes: Vec<Note>,
    work: &gpui::BackgroundExecutor,
) -> impl Future<Output = Located> + 'static {
    const LIMIT: Duration = Duration::from_millis(400);
    let end = Instant::now() + LIMIT;
    let notes = Arc::new(notes);
    let files = Arc::clone(&notes);
    let read = work.spawn(async move { positions(&files, end) });
    let timeout = work.timer(LIMIT);
    async move {
        let spots = before(read, timeout).await;
        Arc::unwrap_or_clone(notes)
            .into_iter()
            .enumerate()
            .map(|(i, note)| {
                let at = spots.as_ref().map_or_else(|| note.spot(), |s| s[i]);
                (note, at)
            })
            .collect()
    }
}

async fn before<T>(read: impl Future<Output = T>, timeout: impl Future<Output = ()>) -> Option<T> {
    let mut read = std::pin::pin!(read);
    let mut timeout = std::pin::pin!(timeout);
    std::future::poll_fn(|cx| {
        if let std::task::Poll::Ready(result) = read.as_mut().poll(cx) {
            return std::task::Poll::Ready(Some(result));
        }
        timeout.as_mut().poll(cx).map(|_| None)
    })
    .await
}

/// The words of a message with comments after them.
pub fn with(text: &str, notes: &[(Note, Spot)], home: &str) -> String {
    if notes.is_empty() {
        return text.to_owned();
    }
    let head = tr::COMMENTS_ON_CODE_HEADING.get();
    let notes = format!("{head}\n\n{}", told(notes, home));
    match text.is_empty() {
        true => notes,
        false => format!("{text}\n\n{notes}"),
    }
}

/// All comments, and those that were begun and left, one for a file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notes {
    pub all: Vec<Note>,
    pub begun: Vec<Note>,
    /// Only a receipt makes a comment sent. A restart loses no waiting text.
    #[serde(skip)]
    pending: HashMap<String, u64>,
}

impl Notes {
    /// A card being edited still holds the field. Its draft must outlive
    /// the reminder, even if the app restarts while the edit is open.
    pub(crate) fn reminders(&mut self, now: Time) -> Option<Time> {
        let mut next = None;
        self.all.retain(|note| {
            if note.waits() || self.begun.iter().any(|b| b.id == note.id) {
                return true;
            }
            let at = note.sent.saturating_add(KEPT);
            if now >= at {
                return false;
            }
            next = Some(at.min(next.unwrap_or(at)));
            true
        });
        next
    }

    pub fn put(&mut self, note: Note, now: Time) {
        self.pending.remove(&note.id);
        self.reminders(now);
        match self.all.iter_mut().find(|n| n.id == note.id) {
            Some(old) => *old = note,
            None => self.all.push(note),
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.pending.remove(id);
        self.all.retain(|n| n.id != id);
    }

    /// Those of a checkout that are not sent.
    pub fn waiting(&self, root: &str) -> impl Iterator<Item = &Note> {
        self.all
            .iter()
            .filter(move |n| n.waits() && n.root == root && !self.pending.contains_key(&n.id))
    }

    pub(crate) fn hold(&mut self, request: u64, ids: &[String]) {
        self.pending
            .extend(ids.iter().cloned().map(|id| (id, request)));
    }

    pub(crate) fn finish(&mut self, request: u64, sent: Option<Time>) -> bool {
        let before = self.pending.len();
        if before == 0 {
            return false;
        }
        if let Some(now) = sent {
            for note in &mut self.all {
                if self.pending.get(&note.id) == Some(&request) {
                    note.sent = now;
                }
            }
        }
        self.pending.retain(|_, id| *id != request);
        self.pending.len() != before
    }

    pub fn sent(&mut self, ids: &[String], now: Time) {
        let sent = self.all.iter_mut().filter(|n| ids.contains(&n.id));
        sent.for_each(|n| n.sent = now);
        self.all.retain(|n| n.waits() || now < n.sent + KEPT);
    }

    pub fn leave(&mut self, note: Note) {
        self.take_begun(&note.root, &note.path);
        self.begun.push(note);
    }

    pub fn begun(&self, root: &str, path: &str) -> Option<&Note> {
        self.begun.iter().find(|n| n.root == root && n.path == path)
    }

    pub fn take_begun(&mut self, root: &str, path: &str) -> Option<Note> {
        let mut begun = self.begun.iter();
        let at = begun.position(|n| n.root == root && n.path == path)?;
        Some(self.begun.remove(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(from: u32, quote: &str) -> Note {
        Note {
            id: format!("n{from}"),
            root: "/w/shop".into(),
            path: "src/a.rs".into(),
            from,
            to: from + quote.matches('\n').count() as u32,
            quote: quote.into(),
            text: "why?".into(),
            ..Note::default()
        }
    }

    fn at(spot: Spot) -> (u32, u32, bool) {
        (spot.from, spot.to, spot.lost)
    }

    #[test]
    fn a_comment_follows_its_lines() {
        let text = "a\nb\n\tlet x = 1;\r\nc\nd";
        assert_eq!(at(note(1, "    let x = 1;\nc").locate(text)), (3, 4, false));
        assert_eq!(at(note(5, "b").locate(text)), (2, 2, false));
        // Some words of a line, the end of one and the start of another.
        assert_eq!(at(note(3, "x = 1").locate(text)), (3, 3, false));
        assert_eq!(at(note(3, "= 1;\nc").locate(text)), (3, 4, false));
        assert_eq!(at(note(2, "gone").locate(text)), (2, 2, true));
        assert_eq!(at(note(9, "").locate(text)), (9, 9, false));
        // The nearest of those that look the same.
        assert_eq!(at(note(4, "x").locate("x\n\n\n\nx\nx")), (5, 5, false));
        assert_eq!(at(note(40, "x").locate("x\n\nx")), (3, 3, false));
    }

    #[test]
    fn in_a_diff_a_comment_is_found_among_the_lines_that_are_there() {
        let line = |mark, old, new, text: &str| Line {
            mark,
            old,
            new,
            text: text.into(),
        };
        let diff = [
            line(Mark::Same, Some(10), Some(10), "a"),
            line(Mark::Removed, Some(11), None, "b"),
            line(Mark::Added, None, Some(11), "c"),
            line(Mark::Same, Some(12), Some(12), "d"),
        ];
        let of = |note: Note| note.locate_in(&diff).map(at);
        assert_eq!(of(note(9, "c")), Some((11, 11, false)));
        assert_eq!(of(note(11, "b")), Some((11, 11, true)));
        let old = |from, quote: &str| Note {
            old: true,
            ..note(from, quote)
        };
        assert_eq!(of(old(11, "b")), Some((11, 11, false)));
        // Its lines are in a part that is not shown.
        assert_eq!(of(note(3, "x")), None);
        assert_eq!(of(old(12, "x")), None);
        assert_eq!(of(note(3, "")), None);
        let end = u32::MAX;
        let sparse = [
            line(Mark::Added, None, Some(0), "skip"),
            line(Mark::Added, None, Some(end - 2), "shop"),
            line(Mark::Added, None, Some(end), "shop"),
        ];
        let near = |n: Note| n.locate_in(&sparse).map(at);
        assert_eq!(near(note(end - 1, "shop")), Some((end - 2, end - 2, false)));
        assert_eq!(near(note(1, "shop\nshop")), None);
        assert_eq!(
            at(note(end - 1, "shop").locate("shop\nx\nshop")),
            (3, 3, false)
        );
    }

    #[test]
    fn locations_use_the_current_decoded_text_and_leave_deleted_lines_alone() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().to_str().unwrap();
        let at_file = |path: &str, quote: &str| Note {
            root: root.into(),
            path: path.into(),
            ..note(1, quote)
        };
        let wide = b"\xff\xfea\0\n\0h\0i\0";
        std::fs::write(home.path().join("wide"), wide).unwrap();
        std::fs::write(home.path().join("old"), b"x\r\ny\r\n\t\xe4\xe0\r\n").unwrap();
        let notes = [
            at_file("wide", "hi"),
            at_file("wide", "gone"),
            at_file("old", "    да"),
            Note {
                old: true,
                ..at_file("wide", "hi")
            },
            at_file("missing", "unknown"),
        ];
        let spots = positions(&notes, Instant::now() + Duration::from_secs(10));
        assert_eq!(
            spots.into_iter().map(at).collect::<Vec<_>>(),
            [
                (2, 2, false),
                (1, 1, true),
                (3, 3, false),
                (1, 1, false),
                (1, 1, false),
            ]
        );
        assert_eq!(
            positions(&notes, Instant::now()),
            notes.iter().map(Note::spot).collect::<Vec<_>>()
        );
    }

    #[test]
    fn the_deadline_does_not_wait_for_a_stalled_lookup() {
        use std::{
            future::{pending, ready},
            task::{Context, Poll, Waker},
        };
        let mut cx = Context::from_waker(Waker::noop());
        let mut late = std::pin::pin!(before(pending::<u32>(), ready(())));
        assert_eq!(late.as_mut().poll(&mut cx), Poll::Ready(None));
        let mut fast = std::pin::pin!(before(ready(7), pending()));
        assert_eq!(fast.as_mut().poll(&mut cx), Poll::Ready(Some(7)));
    }

    #[test]
    fn the_agent_reads_where_and_what() {
        let long: String = (0..20).map(|n| format!("{n}\n")).collect();
        let other = Note {
            root: "/w/site".into(),
            path: "b.md".into(),
            ..note(7, "x")
        };
        let deleted = Note {
            old: true,
            ..note(2, "one\ntwo")
        };
        let all = [
            (other.clone(), other.spot()),
            (note(1, "gone"), note(1, "gone").locate("x")),
            (deleted.clone(), deleted.spot()),
        ];
        assert_eq!(
            told(&all, "/w/shop"),
            "/w/site/b.md:7\n> x\n\nComment: why?\n\n\
             src/a.rs:1 (the code here has changed since, the numbers are old)\n> gone\n\nComment: why?\n\n\
             src/a.rs:2-3 (deleted lines)\n> one\n> two\n\nComment: why?"
        );
        let long = note(1, long.trim_end());
        let text = told(&[(long.clone(), long.spot())], "/w/shop");
        assert_eq!(text.lines().filter(|l| l.starts_with('>')).count(), 15);
        assert!(text.contains("> 13\n> …\n"));
        assert_eq!(with("words", &[], ""), "words");
        assert!(
            with("words", &all, "/")
                .starts_with("words\n\nComments on the code:\n\n/w/site/b.md:7")
        );
    }

    #[test]
    fn the_next_reminder_expires_on_its_own_and_never_takes_an_edit() {
        let mut notes = Notes::default();
        for n in 1..=4 {
            notes.put(note(n, "a"), 0);
        }
        notes.sent(&["n2".into()], 100);
        notes.sent(&["n3".into()], 200);
        notes.sent(&["n4".into()], 300);
        notes.leave(notes.all[2].clone());
        assert_eq!(notes.reminders(KEPT + 99), Some(KEPT + 100));
        assert_eq!(notes.reminders(KEPT + 100), Some(KEPT + 300));
        assert_eq!(notes.reminders(KEPT + 300), None);
        assert_eq!(
            notes.all.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(),
            ["n1", "n3"]
        );
        notes.take_begun("/w/shop", "src/a.rs");
        notes.reminders(KEPT + 300);
        assert_eq!(notes.all, [note(1, "a")]);
    }

    #[test]
    fn one_that_was_sent_stays_for_three_days() {
        let mut notes = Notes::default();
        notes.put(note(1, "a"), 0);
        notes.put(note(2, "b"), 0);
        notes.sent(&["n1".into()], 1_000);
        assert_eq!(notes.waiting("/w/shop").count(), 1);
        assert_eq!(notes.waiting("/w/site").count(), 0);
        let sent = notes.all[0].clone();
        assert_eq!(sent.about(sent.spot(), true), "Line 1 · sent");
        // Changed, it waits again.
        notes.put(Note { sent: 0, ..sent }, 2_000);
        assert_eq!(notes.waiting("/w/shop").count(), 2);
        notes.sent(&["n1".into()], 3_000);
        notes.put(note(3, "c"), 3_000 + KEPT);
        assert_eq!(notes.all.len(), 2);
        notes.leave(note(4, "x"));
        notes.leave(note(5, "y"));
        assert_eq!(notes.begun.len(), 1);
        assert_eq!(notes.take_begun("/w/shop", "src/a.rs").unwrap().from, 5);
        assert_eq!(notes.begun("/w/shop", "src/a.rs"), None);
    }
}
