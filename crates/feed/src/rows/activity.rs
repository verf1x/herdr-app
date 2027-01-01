//! A visible run has one summary for its entire life between step updates.
// Run summaries follow KirillSachkov/herdr-kit@3fad4fe8c2d7274e0f1caa80c0284ab5d9396ae5
// (herdr/mods/kit/talk.js, MIT, licenses/herdr-kit-MIT.txt).
use super::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct Activity {
    pub label: String,
    pub count: u64,
    pub running: Option<usize>,
    pub background: bool,
}

impl Activity {
    fn new(rows: &Rows, range: Range<usize>) -> Self {
        let steps = range.filter(|&n| !rows.is_quiet(n - rows.start));
        let mut info = Self {
            label: crate::acts::summary(steps.clone().map(|n| &rows.items[n - rows.start].item)),
            ..Default::default()
        };
        for place in steps.rev() {
            info.count += 1;
            let Body::Step(step) = &rows.items[place - rows.start].item.body else {
                continue;
            };
            if step.state == StepState::Runs {
                if step.back {
                    info.background = true;
                } else {
                    info.running.get_or_insert(place);
                }
            }
        }
        info
    }
}

// Bound this independently of conversation length. Only rendered summaries
// enter it, and even a huge run keeps no command text or item references.
type LocalRun = (Range<usize>, bool);

#[derive(Default)]
pub(super) struct Runs(RefCell<HashMap<LocalRun, Arc<Activity>>>);

impl Runs {
    pub fn clear(&mut self) {
        self.0.get_mut().clear();
    }

    pub fn changed(&mut self, changed: RangeInclusive<usize>) {
        self.0
            .get_mut()
            .retain(|(range, _), _| range.end <= *changed.start() || range.start > *changed.end());
    }
}

impl Rows {
    pub(crate) fn activity(&self, row: Row) -> Arc<Activity> {
        let end = match row.part {
            Part::Group { count, .. } => row.place + count,
            Part::Worked { .. } => {
                let turn = self.turn_of(row.place - self.start);
                self.turns
                    .get(turn + 1)
                    .map_or(self.end(), |t| self.start + t.first)
            }
            _ => unreachable!("only a run or a finished turn has a summary"),
        };
        let key = (row.place..end, crate::lang::is_russian());
        let mut runs = self.runs.0.borrow_mut();
        if let Some(info) = runs.get(&key) {
            return info.clone();
        }
        if runs.len() >= 256 {
            runs.clear();
        }
        let info = Arc::new(Activity::new(self, key.0.clone()));
        runs.insert(key, info.clone());
        info
    }

    pub(crate) fn current_step(&self, row: Row, info: &Activity) -> Option<&Item> {
        if let Some(place) = info.running {
            return self.item(place);
        }
        let Part::Group { count, .. } = row.part else {
            return None;
        };
        let next = row.place + count;
        if self.works
            && self.is_last(row.place)
            && (next..self.end()).all(|n| self.is_quiet(n - self.start))
        {
            return self.item(next - 1);
        }
        None
    }
}
