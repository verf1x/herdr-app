//! Only a live addition can fade. A paragraph keeps its original clock as it
//! grows, even when the final copy of the message replaces the stream.

use super::{Change, Part, Row, Rows};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use talk::Update;

const PROSE: Duration = Duration::from_millis(420);
const ITEM: Duration = Duration::from_millis(130);
const KEEP: usize = 64;

#[derive(Default)]
pub(super) struct Arrival {
    // Absolute position and, within text, starting byte. Reading older turns
    // shifts list indices without changing either of these.
    times: BTreeMap<(usize, Option<u32>), Instant>,
}

impl Arrival {
    pub fn apply(&mut self, rows: &mut Rows, update: Update, now: Instant) -> Change {
        if let Some(cut) = update.cut {
            self.times.split_off(&(cut, None));
        }
        let places = update
            .items
            .iter()
            .map(|(i, _)| *i)
            .chain(update.grown.iter().map(|g| g.place));
        let mut before = BTreeMap::new();
        for place in places.rev().take(KEEP) {
            let item = rows.item(place);
            let start = rows
                .words(place)
                .and_then(|w| w.pieces().last())
                .map(|p| p.start());
            before.insert(place, (item.is_none(), start));
        }
        let change = rows.hear(update);
        for (place, (new, last)) in before {
            if let Some(words) = rows.words(place) {
                for piece in words.pieces().iter().rev().take(KEEP) {
                    if last.is_some_and(|byte| piece.start() <= byte) {
                        break;
                    }
                    self.times
                        .entry((place, Some(piece.start())))
                        .or_insert(now);
                }
            } else if new && rows.item(place).is_some() {
                self.times.insert((place, None), now);
            }
        }
        while self.times.len() > KEEP {
            self.times.pop_first();
        }
        change
    }

    pub fn counted(&mut self, added: usize) {
        self.times = std::mem::take(&mut self.times)
            .into_iter()
            .map(|((place, byte), at)| ((place + added, byte), at))
            .collect();
    }

    pub fn advance(&mut self, now: Instant) -> bool {
        self.times
            .retain(|(_, piece), born| now.duration_since(*born) < duration(*piece));
        !self.times.is_empty()
    }

    pub fn opacity(&self, row: Row, now: Instant) -> Option<f32> {
        if self.times.is_empty() {
            return None;
        }
        let piece = match row.part {
            Part::Words { piece, .. } => Some(piece.start()),
            Part::Message { .. } | Part::Step { .. } | Part::Note | Part::Error => None,
            _ => return None,
        };
        let born = self.times.get(&(row.place, piece))?;
        let fraction = now.duration_since(*born).as_secs_f32() / duration(piece).as_secs_f32();
        (fraction < 1.).then(|| 1. - (1. - fraction).powi(3))
    }
}

fn duration(piece: Option<u32>) -> Duration {
    if piece.is_some() { PROSE } else { ITEM }
}
