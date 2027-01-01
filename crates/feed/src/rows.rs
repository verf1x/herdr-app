use crate::words::{Piece, Words};
use std::collections::HashSet;
use std::ops::Range;
use talk::{Act, Body, Head, Item, Phrase, Status, Step, StepState, Time, Update};

mod activity;

/// A message longer than this shows its beginning.
const LONG: (usize, usize) = (900, 14);

/// A line of the list: which item, and what of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    /// Its place in the whole conversation; of a row about a turn, the first item of the turn.
    pub place: usize,
    /// Grows with a change of the item that may change the height of the row.
    pub version: u32,
    pub part: Part,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The person's words. `whole`: None, they are short.
    Message {
        whole: Option<bool>,
    },
    /// “Worked for 2m”: the steps of a finished turn are under it.
    Worked {
        open: bool,
    },
    /// Some actions in one line; `count` items from this one.
    Group {
        count: usize,
        open: bool,
    },
    /// A piece of the agent's words, or of its thoughts.
    Words {
        piece: Piece,
        thought: bool,
    },
    /// An action or a thought in one line.
    Step {
        open: bool,
    },
    /// What it did, unfolded. `task`: whether what a sub-agent was asked is too.
    Detail {
        task: Option<bool>,
    },
    /// Pictures the agent made, while their step is folded away.
    Pictures,
    Note,
    Error,
    /// The agent works. The place is after the last item when it has done nothing yet.
    Working,
    /// The files that a finished turn changed.
    Files {
        count: usize,
        all: bool,
    },
    /// Copy and the time, under a finished answer.
    Foot,
}

/// Which rows were replaced, and by how many.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub old: Range<usize>,
    pub new: usize,
}

/// What the person folded or unfolded, against what is usual.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Fold {
    Turn(String),
    /// The user was reading as a reply ended. Its fold control goes
    /// below the displayed content until the user folds it.
    Inspected(String),
    Group(String),
    Step(String),
    Message(String),
    Files(String),
    Task(String),
}

struct Held {
    /// Without its text, when it has `words`.
    item: Item,
    words: Option<Words>,
    version: u32,
}

impl Held {
    fn new(mut item: Item, version: u32) -> Self {
        let words = text(&mut item).map(|t| Words::new(&t));
        Self {
            item,
            words,
            version,
        }
    }

    fn same(&self, item: &Item) -> bool {
        let Some(words) = &self.words else {
            return &self.item == item;
        };
        let old = &self.item;
        let raw = match (&old.body, &item.body) {
            (Body::Text { .. }, Body::Text { text })
            | (Body::Thought { .. }, Body::Thought { text }) => text,
            _ => return false,
        };
        old.id == item.id
            && old.at == item.at
            && old.end == item.end
            && old.over == item.over
            && words.all() == raw
    }

    /// Whether a turn begins or ends with it.
    fn edge(&self) -> (bool, bool) {
        (matches!(self.item.body, Body::User(_)), self.item.over)
    }
}

/// Takes the agent's words out of an item.
fn text(item: &mut Item) -> Option<String> {
    match &mut item.body {
        Body::Text { text } | Body::Thought { text } => Some(std::mem::take(text)),
        _ => None,
    }
}

/// A message and what the agent did after it, up to the next one.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Turn {
    /// Of `items`.
    first: usize,
    row: usize,
}

/// A conversation as rows. Everything that happens to it answers with the one
/// change the list has to hear.
#[derive(Default)]
pub struct Rows {
    /// Plain text from a portable file has no live links or actions.
    pub(crate) archive: bool,
    /// The place of the first item here: earlier ones are asked for as the person scrolls.
    start: usize,
    /// The record also has an uncounted prefix on disk.
    uncounted: bool,
    items: Vec<Held>,
    turns: Vec<Turn>,
    rows: Vec<Row>,
    /// The agent works on the last turn.
    works: bool,
    flipped: HashSet<Fold>,
    runs: activity::Runs,
    version: u32,
}

impl Rows {
    /// Receives only imported messages, with no executable parts.
    pub fn archive(items: Vec<Item>) -> Self {
        let items = items
            .into_iter()
            .filter_map(|mut item| {
                let words = match &mut item.body {
                    Body::User(said) if said.files.is_empty() => None,
                    Body::Text { text } => Some(Words::plain(std::mem::take(text))),
                    _ => return None,
                };
                Some(Held {
                    item,
                    words,
                    version: 0,
                })
            })
            .collect();
        let mut rows = Self {
            items,
            archive: true,
            ..Self::default()
        };
        rows.lay(0);
        rows
    }

    pub fn new(start: usize, items: Vec<Item>, head: &Head) -> Self {
        Self::default().section(start, items, head)
    }

    /// A file in place of a conversation, a row for each piece of it.
    pub(crate) fn page(words: Words, at: Time) -> Self {
        let item = Item {
            id: "page".into(),
            at,
            end: None,
            over: true,
            body: Body::Text {
                text: String::new(),
            },
        };
        let row = |piece: &Piece| Row {
            place: 0,
            version: 0,
            part: Part::Words {
                piece: *piece,
                thought: false,
            },
        };
        Self {
            rows: words.pieces().iter().map(row).collect(),
            items: vec![Held {
                item,
                words: Some(words),
                version: 0,
            }],
            ..Self::default()
        }
    }

    /// One past the last absolute item place here.
    pub fn end(&self) -> usize {
        self.start + self.items.len()
    }

    /// Keep explicit folds when moving from one section to another.
    pub(crate) fn section(&self, start: usize, items: Vec<Item>, head: &Head) -> Self {
        let mut next = Self {
            start,
            items: items.into_iter().map(|item| Held::new(item, 0)).collect(),
            flipped: self.flipped.clone(),
            uncounted: head.earlier,
            works: head.status != Status::Idle,
            ..Default::default()
        };
        next.lay(0);
        next
    }

    pub(crate) fn folds_from(&mut self, from: &Rows) {
        if self.flipped != from.flipped {
            self.flipped.clone_from(&from.flipped);
            self.lay(0);
        }
    }

    /// Join the live tail without decoding its Markdown twice. All shared
    /// places belong to the live view, including the answer still streaming.
    pub(crate) fn join(&mut self, live: Rows) -> Change {
        debug_assert!(self.start <= live.start && self.end() >= live.start);
        self.items.truncate(live.start - self.start);
        self.items.extend(live.items);
        self.keep_front(live.start - self.start);
        self.uncounted = live.uncounted;
        self.works = live.works;
        self.version = self.version.max(live.version);
        self.runs.clear();
        self.lay(0)
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn get(&self, index: usize) -> Row {
        self.rows[index]
    }

    /// How many items there are before the first one here.
    pub fn start(&self) -> usize {
        self.start
    }

    pub fn item(&self, place: usize) -> Option<&Item> {
        Some(&self.items.get(place.checked_sub(self.start)?)?.item)
    }

    pub fn words(&self, place: usize) -> Option<&Words> {
        let held = self.items.get(place.checked_sub(self.start)?)?;
        held.words.as_ref()
    }

    /// What the person said, the last first.
    pub fn said(&self) -> impl Iterator<Item = &str> {
        self.items
            .iter()
            .rev()
            .filter_map(|h| talk::prompts::own_words(&h.item))
    }

    /// The items of the turn that begins at a place.
    pub fn turn(&self, place: usize) -> impl Iterator<Item = &Item> {
        let first = place.saturating_sub(self.start);
        let n = self.turns.partition_point(|t| t.first <= first);
        let end = self.turns.get(n).map_or(self.items.len(), |t| t.first);
        self.items[first.min(end)..end].iter().map(|h| &h.item)
    }

    /// All the items of the turn that a place is in.
    pub fn turn_of_item(&self, place: usize) -> impl Iterator<Item = &Item> {
        let turn = self
            .turns
            .get(self.turn_of(place.saturating_sub(self.start)));
        self.turn(self.start + turn.map_or(0, |t| t.first))
    }

    /// Whether it is the last turn.
    pub fn is_last(&self, place: usize) -> bool {
        self.turns
            .last()
            .is_none_or(|t| t.first + self.start <= place)
    }

    /// Compare a snapshot of the same range, including the text stored
    /// outside each item. The caller verifies the range and item IDs.
    pub(crate) fn difference(&self, start: usize, items: Vec<Item>) -> Update {
        let end = start + items.len();
        let cut = (end < self.end()).then_some(end);
        let items = items
            .into_iter()
            .enumerate()
            .filter_map(|(n, item)| {
                if self
                    .items
                    .get(start + n - self.start)
                    .is_some_and(|held| held.same(&item))
                {
                    return None;
                }
                Some((start + n, item))
            })
            .collect();
        Update {
            cut,
            items,
            ..Default::default()
        }
    }

    /// Brings the conversation up to date.
    pub fn hear(&mut self, update: Update) -> Change {
        self.version += 1;
        let (start, version) = (self.start, self.version);
        let last = self.items.len().checked_sub(1);
        let saying = self.works
            && self
                .items
                .last()
                .is_some_and(|h| !h.item.over && matches!(h.item.body, Body::Text { .. }));
        // The first turn that is not as it was, the last one, and whether the
        // turns after it have to be found anew.
        let (mut from, mut to, mut anew) = (usize::MAX, 0, false);
        let mut touch = |n: usize| (from, to) = (from.min(n), to.max(n));
        if let Some(cut) = update.cut {
            let n = cut.saturating_sub(start).min(self.items.len());
            // All that is here is gone, and maybe some of what is not here.
            self.start = start.min(cut);
            if n < self.items.len() {
                self.items.truncate(n);
                touch(n);
                anew = true;
            }
        }
        let start = self.start;
        for (place, mut item) in update.items {
            let Some(n) = place.checked_sub(start) else {
                continue;
            };
            touch(n);
            let Some(held) = self.items.get_mut(n) else {
                self.items.push(Held::new(item, version));
                anew = true;
                continue;
            };
            let edge = held.edge();
            let words = text(&mut item);
            let goes_on = match (&words, &mut held.words) {
                // The words that were streamed come once more whole.
                (Some(all), Some(words)) => held.item.id == item.id && words.go_on(all),
                _ => false,
            };
            if goes_on {
                held.item = item;
            } else {
                let words = words.map(|t| Words::new(&t));
                *held = Held {
                    item,
                    words,
                    version,
                };
            }
            anew |= edge != held.edge();
        }
        for grown in update.grown {
            let held = grown
                .place
                .checked_sub(start)
                .and_then(|n| self.items.get_mut(n));
            if let Some(held) = held
                && let Some(words) = &mut held.words
            {
                words.push(&grown.more);
                touch(grown.place - start);
            }
        }
        if let Some(head) = update.head {
            self.uncounted = head.earlier;
            let works = head.status != Status::Idle;
            if works != self.works {
                self.works = works;
                touch(self.items.len().saturating_sub(1));
                anew = true;
            }
        }
        if from == usize::MAX {
            return self.nothing();
        }
        // A growing paragraph cannot change any earlier step, even in a
        // turn with thousands of unfolded commands. Only its pieces move.
        if saying
            && !anew
            && Some(from) == last
            && to == from
            && matches!(self.items[from].item.body, Body::Text { .. })
        {
            let end = self.rows.len() - 1; // Working
            let pieces = self.rows[..end]
                .iter()
                .rev()
                .take_while(|r| r.place == start + from && matches!(r.part, Part::Words { .. }))
                .count();
            let mut rows = vec![];
            self.pieces(from, false, &mut rows);
            return self.replace(end - pieces..end, rows);
        }
        self.runs.changed(start + from..=start + to);
        if anew {
            // The turn before may turn out to go on, or to have ended.
            let n = self.turn_of(from.saturating_sub(1));
            return self.lay(n);
        }
        let (from, to) = (self.turn_of(from), self.turn_of(to));
        self.relay(from..to + 1)
    }

    pub(crate) fn uncounted(&self) -> bool {
        self.uncounted
    }

    /// The item IDs, folds and row heights are unchanged. Only positions
    /// relative to the beginning of the file need to move.
    pub(crate) fn counted(&mut self, added: usize) {
        self.uncounted = false;
        self.start += added;
        self.runs.clear();
        for row in &mut self.rows {
            row.place += added;
        }
    }

    /// Items before those here.
    pub fn older(&mut self, start: usize, items: Vec<Item>) -> Change {
        if start + items.len() != self.start {
            return self.nothing();
        }
        let boundary = self.start - start;
        self.start = start;
        self.runs.clear();
        let more = items.into_iter().map(|i| Held::new(i, 0));
        self.items.splice(0..0, more);
        self.keep_front(boundary);
        self.lay(0)
    }

    /// A page can begin halfway through a group or even a live reply.
    /// Carry the disclosure choice to its newly discovered beginning.
    fn keep_front(&mut self, boundary: usize) {
        if self.flipped.is_empty() || boundary == 0 || boundary >= self.items.len() {
            return;
        }
        let mut first = boundary;
        while first > 0 && !self.items[first].edge().0 && !self.items[first - 1].item.over {
            first -= 1;
        }
        if first == boundary {
            return;
        }
        for fold in [Fold::Turn, Fold::Inspected] {
            if self.is_flipped(fold, boundary) {
                self.flipped.insert(fold(self.items[first].item.id.clone()));
            }
        }
        let Some(old) = (boundary..self.items.len()).find(|&n| !self.is_quiet(n)) else {
            return;
        };
        if self.is_grouped(old) && self.is_flipped(Fold::Group, old) {
            let mut start = old;
            for n in (first..boundary).rev() {
                if self.is_quiet(n) {
                    continue;
                }
                if !self.is_grouped(n) {
                    break;
                }
                start = n;
            }
            if start != old {
                self.flipped
                    .insert(Fold::Group(self.items[start].item.id.clone()));
            }
        }
    }

    /// Save the reply that is currently mounted, before an over marker
    /// can create an empty continuation or a new message can replace it.
    pub(crate) fn inspecting(&mut self) {
        let Some(turn) = self.turns.last().filter(|_| self.works) else {
            return;
        };
        if self.rows[turn.row..]
            .iter()
            .any(|row| matches!(row.part, Part::Group { .. } | Part::Step { .. }))
        {
            let id = &self.items[turn.first].item.id;
            self.flipped.insert(Fold::Turn(id.clone()));
            self.flipped.insert(Fold::Inspected(id.clone()));
        }
    }

    /// Folds or unfolds what a row is about.
    pub fn flip(&mut self, index: usize) -> Change {
        let Row { place, part, .. } = self.rows[index];
        let id = match self.item(place) {
            Some(item) => item.id.clone(),
            None => return self.nothing(),
        };
        let fold = match part {
            Part::Message { whole: Some(_) } => Fold::Message(id),
            Part::Worked { .. } => {
                self.flipped.remove(&Fold::Inspected(id.clone()));
                Fold::Turn(id)
            }
            Part::Group { .. } => Fold::Group(id),
            Part::Step { open } => {
                // A lone step may grow into a group while its detail is
                // being read. The new header inherits that explicit choice.
                let turn = self.turn_of(place - self.start);
                let grouped = self.rows_of(turn).any(|i| {
                    let row = self.rows[i];
                    matches!(row.part, Part::Group { count, .. } if (row.place..row.place+count).contains(&place))
                });
                if self.is_grouped(place - self.start) && !grouped {
                    if open {
                        self.flipped.remove(&Fold::Group(id.clone()));
                    } else {
                        self.flipped.insert(Fold::Group(id.clone()));
                    }
                }
                Fold::Step(id)
            }
            Part::Files { .. } => Fold::Files(id),
            Part::Detail { task: Some(_) } => Fold::Task(id),
            _ => return self.nothing(),
        };
        let turn = self.turn_of(place - self.start);
        if !self.flipped.remove(&fold) {
            self.flipped.insert(fold);
        }
        if self.works
            && turn + 1 == self.turns.len()
            && matches!(part, Part::Step { .. } | Part::Group { .. })
        {
            let first = self.turns[turn].first;
            let turn_key = Fold::Turn(self.items[first].item.id.clone());
            let open = self.rows[self.rows_of(turn)].iter().any(|r| {
                if *r == self.rows[index] {
                    matches!(
                        r.part,
                        Part::Step { open: false } | Part::Group { open: false, .. }
                    )
                } else {
                    matches!(
                        r.part,
                        Part::Step { open: true } | Part::Group { open: true, .. }
                    )
                }
            });
            if open {
                self.flipped.insert(turn_key);
            } else {
                self.flipped.remove(&turn_key);
            }
        }
        self.relay(turn..turn + 1)
    }

    /// The place of an item, by its id.
    pub fn place_of(&self, id: &str) -> Option<usize> {
        let at = self.items.iter().rposition(|h| h.item.id == id)?;
        Some(self.start + at)
    }

    /// Only the finished prose of the requested exchange. A copied
    /// prefix or a later question must never supply its answer.
    pub fn reply_to(&self, id: &str) -> Option<impl Iterator<Item = &str>> {
        let ask = self
            .items
            .iter()
            .rposition(|h| matches!(h.item.body, Body::User(_)))?;
        let item = &self.items[ask].item;
        if item.id != id
            || !matches!(&item.body, Body::User(s) if s.reached == talk::Reached::Taken)
        {
            return None;
        }
        let turn = &self.items[ask + 1..];
        if !turn.last()?.item.over {
            return None;
        }
        let after = turn
            .iter()
            .rposition(|h| matches!(h.item.body, Body::Step(_) | Body::Thought { .. }))
            .map_or(0, |i| i + 1);
        let mut reply = turn[after..]
            .iter()
            .filter_map(|h| h.words.as_ref().map(Words::all))
            .filter(|text| !text.trim().is_empty())
            .peekable();
        reply.peek()?;
        Some(reply)
    }

    /// Unfolds what hides these words of an item, or all of it. Gives what
    /// changed and the row they stand in.
    pub fn reveal(
        &mut self,
        place: usize,
        phrase: Option<&Phrase>,
    ) -> (Vec<Change>, Option<usize>) {
        let mut changes = vec![];
        // The turn, the group in it, the step itself, the task of a sub-agent.
        for _ in 0..8 {
            let Some(n) = place.checked_sub(self.start) else {
                break;
            };
            if n >= self.items.len() {
                break;
            }
            let turn = self.turn_of(n);
            let rows = self.rows_of(turn);
            let hides = rows.clone().find(|&k| {
                let Row {
                    place: at, part, ..
                } = self.rows[k];
                match part {
                    Part::Message { whole: Some(false) } => {
                        at == place && phrase.is_none_or(|p| !p.is_in(self.beginning(n)))
                    }
                    Part::Step { open: false } => {
                        at == place && phrase.is_none_or(|p| !self.in_title(n, p))
                    }
                    Part::Detail { task: Some(false) } => {
                        at == place && phrase.is_some_and(|p| p.is_in(task(&self.items[n].item)))
                    }
                    Part::Group { count, open: false } => (at..at + count).contains(&place),
                    Part::Worked { open: false } => {
                        !rows.clone().any(|k| self.shows(self.rows[k], place))
                    }
                    _ => false,
                }
            });
            match hides {
                Some(index) => changes.push(self.flip(index)),
                None => {
                    let mut own = rows.filter(|&k| self.shows(self.rows[k], place));
                    let first = own.clone().next();
                    // The very piece of a long answer, or the output of a step.
                    let row = own.find(|&k| match self.rows[k].part {
                        Part::Words { piece, .. } => {
                            let words = self.items[n].words.as_ref();
                            let is_in = |w: &Words| phrase.is_none_or(|p| p.is_in(w.text(piece)));
                            words.is_some_and(is_in)
                        }
                        Part::Step { .. } => phrase.is_none_or(|p| self.in_title(n, p)),
                        _ => true,
                    });
                    return (changes, row.or(first));
                }
            }
        }
        (changes, None)
    }

    /// Recover a reading position after prepending the start of a partial
    /// turn. Its header, group boundaries and folds may all have changed.
    pub(crate) fn anchor(&mut self, old: Row) -> (Vec<Change>, Option<usize>) {
        let Some(n) = old
            .place
            .checked_sub(self.start)
            .filter(|n| *n < self.items.len())
        else {
            return (vec![], None);
        };
        let turn = self.turn_of(n);
        let exact = |this: &Self| this.rows_of(turn).find(|&i| this.rows[i] == old);
        if let Some(i) = exact(self) {
            return (vec![], Some(i));
        }
        if matches!(
            old.part,
            Part::Worked { .. } | Part::Foot | Part::Files { .. } | Part::Group { .. }
        ) {
            let at = self.rows_of(turn).find(|&i| {
                let r = self.rows[i];
                match (old.part, r.part) {
                    (Part::Group { .. }, Part::Group { count, .. }) => {
                        (r.place..r.place + count).contains(&old.place)
                    }
                    _ => std::mem::discriminant(&old.part) == std::mem::discriminant(&r.part),
                }
            });
            return (vec![], at);
        }
        let (changes, shown) = self.reveal(old.place, None);
        (changes, exact(self).or(shown))
    }

    fn rows_of(&self, turn: usize) -> Range<usize> {
        let end = self.turns.get(turn + 1);
        self.turns[turn].row..end.map_or(self.rows.len(), |t| t.row)
    }

    /// First visible piece after the last operation in the finished turn.
    /// A note or a footer refers to the turn but is not part of its answer.
    pub(crate) fn answer_row(&self) -> Option<usize> {
        if self.works || !matches!(self.rows.last()?.part, Part::Foot) {
            return None;
        }
        let first = self.turns.last()?.first;
        let items = &self.items[first..];
        let starts = items
            .iter()
            .rposition(|h| {
                matches!(
                    h.item.body,
                    Body::Step(_) | Body::Thought { .. } | Body::Error(_)
                )
            })
            .map_or(0, |i| i + 1);
        let answer = items[starts..].iter().position(|h| {
            matches!(h.item.body, Body::Text { .. })
                && h.words.as_ref().is_some_and(|w| !w.all().trim().is_empty())
        })?;
        let n = self.unread_row(self.start + first + starts + answer, 0)?;
        matches!(self.rows[n].part, Part::Words { thought: false, .. }).then_some(n)
    }

    /// The first newly visible row. Do not put a divider through a
    /// paragraph being read. The next paragraph or item gets the line.
    pub(crate) fn unread_row(&self, place: usize, bytes: usize) -> Option<usize> {
        self.item(place)?;
        let turn = self.turn_of(place - self.start);
        let range = self.rows_of(turn);
        let rows = &self.rows[range.clone()];
        // The footer points back at the start of the turn. Everything
        // before it is in item order, including nested groups.
        let mut count = rows.len();
        while count > 0
            && matches!(
                rows[count - 1].part,
                Part::Worked { .. } | Part::Files { .. } | Part::Foot | Part::Working
            )
        {
            count -= 1;
        }
        let n = rows[..count].partition_point(|row| {
            if let Part::Group { open: false, count } = row.part {
                return row.place + count <= place;
            }
            if row.place == place && bytes > 0 {
                return !matches!(row.part, Part::Words { piece, .. } if piece.start() as usize >= bytes);
            }
            row.place < place
        });
        if n < count {
            Some(range.start + n)
        } else {
            (range.end < self.rows.len()).then_some(range.end)
        }
    }

    /// Whether a row is of an item itself, not of its turn.
    fn shows(&self, row: Row, place: usize) -> bool {
        row.place == place
            && matches!(
                row.part,
                Part::Message { .. } | Part::Words { .. } | Part::Step { .. } | Part::Detail { .. }
            )
    }

    fn in_title(&self, n: usize, phrase: &Phrase) -> bool {
        match &self.items[n].item.body {
            Body::Step(step) => phrase.is_in(&crate::acts::title(&step.act, "").1),
            _ => false,
        }
    }

    /// What of a long message is in sight while it is folded.
    fn beginning(&self, n: usize) -> &str {
        match &self.items[n].item.body {
            Body::User(said) => {
                talk::kit::Letter::parse(&said.text).map_or_else(|| beginning(&said.text), |_| "")
            }
            _ => "",
        }
    }

    fn nothing(&self) -> Change {
        Change { old: 0..0, new: 0 }
    }

    /// The turn an item is of.
    fn turn_of(&self, n: usize) -> usize {
        let after = self.turns.partition_point(|t| t.first <= n);
        after.saturating_sub(1)
    }

    /// Finds the turns from this one on and lays them out.
    fn lay(&mut self, turn: usize) -> Change {
        let from = self.turns.get(turn).map_or(0, |t| t.first);
        let row = self.turns.get(turn).map_or(0, |t| t.row);
        let mut firsts = vec![from.min(self.items.len())];
        let mut over = false;
        for (n, held) in self.items.iter().enumerate().skip(from) {
            let said = !matches!(held.item.body, Body::Note(_) | Body::Error(_));
            if n > from && (held.edge().0 || over && said) {
                firsts.push(n);
                over = false;
            }
            over |= held.item.over;
        }
        // At work again with nothing to show yet: the answer before is final all the same.
        if over && self.works {
            firsts.push(self.items.len());
        }
        if self.items.is_empty() && !self.works {
            firsts.clear();
        }
        self.turns.truncate(turn);
        self.turns
            .extend(firsts.into_iter().map(|first| Turn { first, row }));
        let old = row..self.rows.len();
        self.put(turn..self.turns.len(), old)
    }

    /// Lays turns out that are the same items as before.
    fn relay(&mut self, turns: Range<usize>) -> Change {
        let end = self.turns.get(turns.end).map_or(self.rows.len(), |t| t.row);
        let old = self.turns[turns.start].row..end;
        self.put(turns, old)
    }

    fn put(&mut self, turns: Range<usize>, old: Range<usize>) -> Change {
        let mut new = vec![];
        for n in turns.clone() {
            self.turns[n].row = old.start + new.len();
            self.turn_rows(n, &mut new);
        }
        for turn in &mut self.turns[turns.end..] {
            turn.row = turn.row + old.start + new.len() - old.end;
        }
        self.replace(old, new)
    }

    fn replace(&mut self, old: Range<usize>, mut new: Vec<Row>) -> Change {
        // The list hears only of what is another row than before.
        let was = &self.rows[old.clone()];
        let alike = |(a, b): &(&Row, &Row)| a == b;
        let head = was.iter().zip(&new).take_while(alike).count();
        let ends = was[head..].iter().rev().zip(new[head..].iter().rev());
        let tail = ends.take_while(alike).count();
        let change = Change {
            old: old.start + head..old.end - tail,
            new: new.len() - head - tail,
        };
        let count = new.len() - tail;
        self.rows.splice(change.old.clone(), new.drain(head..count));
        change
    }

    fn is_flipped(&self, fold: fn(String) -> Fold, n: usize) -> bool {
        !self.flipped.is_empty() && self.flipped.contains(&fold(self.items[n].item.id.clone()))
    }

    fn turn_rows(&mut self, turn: usize, rows: &mut Vec<Row>) {
        let first = self.turns[turn].first;
        let last = turn + 1 == self.turns.len();
        let end = self
            .turns
            .get(turn + 1)
            .map_or(self.items.len(), |t| t.first);
        let live = last && self.works;
        let place = self.start + first;
        let about = |part| Row {
            place,
            version: 0,
            part,
        };
        let mut from = first;
        if let Some(Body::User(said)) = self.items[first..end].first().map(|h| &h.item.body) {
            let whole = match talk::kit::Letter::parse(&said.text).filter(|_| said.files.is_empty())
            {
                Some(letter) => Some(letter.expanded() ^ self.is_flipped(Fold::Message, first)),
                None => is_long(&said.text).then(|| self.is_flipped(Fold::Message, first)),
            };
            rows.push(self.row(first, Part::Message { whole }));
            from += 1;
        }
        let all: Vec<usize> = (from..end).filter(|&n| !self.is_quiet(n)).collect();
        // The answer is what was said once the last step was done.
        let does = |n: &usize| {
            matches!(
                self.items[*n].item.body,
                Body::Step(_) | Body::Thought { .. }
            )
        };
        let steps = all.iter().rposition(does).map_or(0, |at| at + 1);
        let says = |n: &usize| matches!(self.items[*n].item.body, Body::Text { .. });
        let said = all[steps..].iter().any(says);
        let mut held = false;
        let answer = if said && !live && steps > 0 {
            let open = self.is_flipped(Fold::Turn, first);
            held = open && self.is_flipped(Fold::Inspected, first);
            if !held {
                rows.push(about(Part::Worked { open }));
            }
            if open {
                self.parts(&all[..steps], rows);
            } else {
                let made = all[..steps].iter().filter(|&&n| self.has_picture(n));
                rows.extend(made.map(|&n| self.row(n, Part::Pictures)));
            }
            &all[steps..]
        } else {
            &all[..]
        };
        self.parts(answer, rows);
        if held {
            rows.push(about(Part::Worked { open: true }));
        }
        if live {
            return rows.push(Row {
                place: self.start + end,
                ..about(Part::Working)
            });
        }
        let files = changed(self.items[first..end].iter().map(|h| &h.item)).len();
        if files > 0 {
            rows.push(about(Part::Files {
                count: files,
                all: self.is_flipped(Fold::Files, first),
            }));
        }
        if said {
            rows.push(about(Part::Foot));
        }
    }

    /// Each unfolded action gets its own virtual row. GPUI measures
    /// only the viewport and its overscan, even in a very long turn.
    fn parts(&self, mut items: &[usize], rows: &mut Vec<Row>) {
        while let Some(&first) = items.first() {
            if !self.is_grouped(first) {
                self.alone(first, rows);
                items = &items[1..];
                continue;
            }
            let length = items.iter().take_while(|&&n| self.is_grouped(n)).count();
            let (group, rest) = items.split_at(length);
            items = rest;
            if group.len() == 1 {
                self.step(first, rows);
                continue;
            }
            let open = self.is_flipped(Fold::Group, first);
            let count = group[length - 1] + 1 - first;
            rows.push(Row {
                version: 0,
                ..self.row(first, Part::Group { count, open })
            });
            if open {
                group.iter().for_each(|&n| self.step(n, rows));
            }
        }
    }

    fn alone(&self, n: usize, rows: &mut Vec<Row>) {
        let held = &self.items[n];
        match &held.item.body {
            Body::Text { .. } => self.pieces(n, false, rows),
            Body::Step(_) => self.step(n, rows),
            Body::Note(_) => rows.push(self.row(n, Part::Note)),
            Body::Error(_) => rows.push(self.row(n, Part::Error)),
            Body::User(_) | Body::Thought { .. } => {}
        }
    }

    fn pieces(&self, n: usize, thought: bool, rows: &mut Vec<Row>) {
        let pieces = self.items[n].words.iter().flat_map(|w| w.pieces());
        rows.extend(pieces.map(|&piece| self.row(n, Part::Words { piece, thought })));
    }

    fn step(&self, n: usize, rows: &mut Vec<Row>) {
        // A plan is there to be read.
        let is_plan =
            matches!(&self.items[n].item.body, Body::Step(s) if matches!(s.act, Act::Plan { .. }));
        let open = self.is_flipped(Fold::Step, n) != is_plan;
        rows.push(Row {
            version: 0,
            ..self.row(n, Part::Step { open })
        });
        if matches!(self.items[n].item.body, Body::Thought { .. }) {
            if open {
                self.pieces(n, true, rows);
            }
        } else if open {
            let task =
                (!task(&self.items[n].item).is_empty()).then(|| self.is_flipped(Fold::Task, n));
            rows.push(self.row(n, Part::Detail { task }));
        } else if self.has_picture(n) {
            rows.push(self.row(n, Part::Pictures));
        }
    }

    fn row(&self, n: usize, part: Part) -> Row {
        // What a text says is told by its pieces.
        let version = match part {
            Part::Words { .. } => 0,
            _ => self.items[n].version,
        };
        Row {
            place: self.start + n,
            version,
            part,
        }
    }

    /// The list of tasks has a place of its own.
    fn is_quiet(&self, n: usize) -> bool {
        matches!(&self.items[n].item.body, Body::Step(s) if s.act == Act::Tasks && s.state != StepState::Failed)
    }

    fn is_grouped(&self, n: usize) -> bool {
        match &self.items[n].item.body {
            Body::Thought { .. } => true,
            Body::Step(s) => !matches!(s.act, Act::Agent { .. } | Act::Plan { .. }),
            _ => false,
        }
    }

    fn has_picture(&self, n: usize) -> bool {
        matches!(&self.items[n].item.body, Body::Step(Step { act: Act::Picture { .. }, pictures, .. }) if !pictures.is_empty())
    }
}

/// What a sub-agent was asked.
fn task(item: &Item) -> &str {
    match &item.body {
        Body::Step(Step {
            act: Act::Agent { prompt, .. },
            ..
        }) => prompt,
        _ => "",
    }
}

/// The part of a long message that is shown at first.
pub(crate) fn beginning(text: &str) -> &str {
    let line = text.match_indices('\n').nth(11).map_or(text.len(), |m| m.0);
    let sign = text.char_indices().nth(800).map_or(text.len(), |c| c.0);
    text[..line.min(sign)].trim_end()
}

/// Whether only the beginning of a message is shown at first.
fn is_long(text: &str) -> bool {
    text.chars().nth(LONG.0).is_some() || text.lines().nth(LONG.1).is_some()
}

/// Files that steps changed, with the lines added and taken away, in their order.
pub fn changed<'a>(items: impl Iterator<Item = &'a Item>) -> Vec<(&'a str, u32, u32)> {
    let mut files: Vec<(&str, u32, u32)> = vec![];
    for item in items {
        let Body::Step(step) = &item.body else {
            continue;
        };
        if step.state != StepState::Done {
            continue;
        }
        for edit in &step.edits {
            match files.iter_mut().find(|f| f.0 == edit.path) {
                Some(f) => (f.1, f.2) = (f.1 + edit.added, f.2 + edit.removed),
                None => files.push((&edit.path, edit.added, edit.removed)),
            }
        }
    }
    files
}

/// How long a turn took and when it ended, from the message to its last item.
pub fn time<'a>(mut items: impl Iterator<Item = &'a Item>) -> Option<(u64, Time)> {
    let first = items.next()?;
    let last = items.last().unwrap_or(first);
    let end = last.end.unwrap_or(last.at);
    Some((end.saturating_sub(first.at), end))
}

#[cfg(test)]
mod tests;
