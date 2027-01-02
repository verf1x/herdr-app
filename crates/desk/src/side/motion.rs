//! Clip a run of rows as a single fold. The virtual list must see the
//! intermediate heights too, or the next row is painted and hit in two places.

use super::{Ink, Line, More, Part, Row};
use crate::desk::Desk;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

const MOVE: Duration = Duration::from_millis(190);
const LIMIT: f32 = 900.;

#[derive(PartialEq)]
enum Key {
    Head(Part),
    Project(String),
    Checkout(String, String),
    Thread(String, bool),
    More(More),
    Empty,
    Quiet,
}

pub(super) struct Saved {
    pub row: Row,
    pub console: bool,
    pub selected: bool,
}

pub(super) struct Frame {
    pub lines: Vec<Line>,
    pub ink: Ink,
    keys: Vec<Key>,
    only: Option<String>,
    // Only the visible range needs a picture to leave behind. Indices into
    // Desk are not stable when the engine adds, removes or pins a thread.
    pub visible: RefCell<BTreeMap<usize, Saved>>,
}

impl Frame {
    pub fn new(lines: Vec<Line>, ink: &Ink, desk: &Desk) -> Self {
        let keys = lines
            .iter()
            .map(|line| match line {
                Line::Head { part, .. } => Key::Head(*part),
                Line::Project { at, .. } => Key::Project(ink.projects[*at].path.clone()),
                Line::Checkout {
                    project, folder, ..
                } => Key::Checkout(project.clone(), folder.clone()),
                Line::Thread { at, .. } => match desk.rows().get(*at) {
                    Some(row) => Key::Thread(row.chat.clone(), false),
                    None => Key::Thread(desk.console_at(*at).unwrap().chat.clone(), true),
                },
                Line::More { of, .. } => Key::More(of.clone()),
                Line::Empty => Key::Empty,
                Line::Quiet => Key::Quiet,
            })
            .collect();
        Self {
            lines,
            ink: ink.clone(),
            keys,
            only: desk.kept.list.only.clone(),
            visible: RefCell::default(),
        }
    }

    pub fn remember(&self, index: usize, desk: &Desk) {
        let Line::Thread { at, .. } = self.lines[index] else {
            return;
        };
        let console = desk.console_at(at);
        let Some(row) = console.or_else(|| desk.rows().get(at)) else {
            return;
        };
        let selected = if console.is_some() {
            desk.page.terminal()
        } else {
            desk.page.chat()
        };
        self.visible.borrow_mut().insert(
            index,
            Saved {
                selected: selected == Some(row.chat.as_str()),
                console: console.is_some(),
                // No settings, question payloads or recipient lists in the picture.
                row: Row {
                    chat: row.chat.clone(),
                    agent: row.agent.clone(),
                    title: row.title.clone(),
                    folder: row.folder.clone(),
                    project: row.project.clone(),
                    branch: row.branch.clone(),
                    live: row.live.clone(),
                    parent: row.parent.clone(),
                    copy: row.copy,
                    status: row.status,
                    ended: row.ended,
                    unread: row.unread,
                    line: row.line.clone(),
                    updated: row.updated,
                    going: row.going.clone(),
                    background: row.background,
                    pinned: row.pinned,
                    ..Row::default()
                },
            },
        );
    }
}

#[derive(Default)]
pub(super) struct Motion {
    last: Option<Rc<Frame>>,
    moving: Option<Change>,
    resizing: Option<Resize>,
}

struct Resize {
    start: Instant,
    from: Vec<f32>,
}

impl Resize {
    fn height(&self, index: usize, to: f32, now: Instant) -> f32 {
        to + (self.from[index] - to) * remaining(self.start, now)
    }
}

fn remaining(start: Instant, now: Instant) -> f32 {
    let elapsed = now.duration_since(start).as_secs_f32() / MOVE.as_secs_f32();
    (1. - elapsed.min(1.)).powi(3)
}

struct Change {
    before: Rc<Frame>,
    at: usize,
    count: usize,
    start: Instant,
    opening: bool,
    from: f32,
}

impl Change {
    fn fraction(&self, now: Instant) -> f32 {
        let end = if self.opening { 1. } else { 0. };
        end + (self.from - end) * remaining(self.start, now)
    }
}

/// A reorder or a replacement is a different view, not an insertion.
fn splice<T: PartialEq>(a: &[T], b: &[T]) -> Option<(usize, usize, bool)> {
    if a.len() == b.len() {
        return None;
    }
    let opening = b.len() > a.len();
    let (short, long) = if opening { (a, b) } else { (b, a) };
    let count = long.len() - short.len();
    let at = short.iter().zip(long).take_while(|(l, r)| l == r).count();
    (short[at..] == long[at + count..]).then_some((at, count, opening))
}

pub(super) struct Slot {
    pub index: usize,
    pub height: f32,
    pub old: bool,
    pub opacity: f32,
}

pub(super) struct Layout {
    pub now: Rc<Frame>,
    pub before: Option<Rc<Frame>>,
    pub slots: Vec<Slot>,
    pub moving: bool,
}

impl Motion {
    pub fn layout(&mut self, frame: impl Into<Rc<Frame>>, animate: bool, now: Instant) -> Layout {
        let frame = frame.into();
        let previous = self.last.take();
        self.last = animate.then(|| frame.clone());
        let same = previous
            .filter(|old| animate && old.ink.shape == frame.ink.shape && old.only == frame.only);
        let sizes = frame.ink.size;
        let reuse = same.as_ref().is_some_and(|old| Rc::ptr_eq(old, &frame));
        if let Some(old) = &same
            && (reuse || old.keys == frame.keys)
        {
            if !reuse
                && old
                    .lines
                    .iter()
                    .zip(&frame.lines)
                    .any(|(l, r)| sizes.line(l) != sizes.line(r))
            {
                let from = old
                    .lines
                    .iter()
                    .enumerate()
                    .map(|(i, l)| {
                        let h = sizes.line(l);
                        self.resizing.as_ref().map_or(h, |r| r.height(i, h, now))
                    })
                    .collect();
                self.resizing = Some(Resize { start: now, from });
            }
        } else {
            self.resizing = None;
        }
        if self
            .resizing
            .as_ref()
            .is_some_and(|r| now.duration_since(r.start) >= MOVE)
        {
            self.resizing = None;
        }
        match same {
            None => self.moving = None,
            Some(old) if !reuse && old.keys != frame.keys => {
                let reverse = self.moving.take().filter(|c| c.before.keys == frame.keys);
                self.moving = splice(&old.keys, &frame.keys).map(|(at, count, opening)| {
                    let from = reverse.map_or(if opening { 0. } else { 1. }, |c| c.fraction(now));
                    Change {
                        before: old,
                        at,
                        count,
                        opening,
                        start: now,
                        from,
                    }
                });
            }
            _ => {}
        }
        if self
            .moving
            .as_ref()
            .is_some_and(|c| now.duration_since(c.start) >= MOVE)
        {
            self.moving = None;
        }
        let mut slots = Vec::with_capacity(frame.lines.len());
        let change = self.moving.as_ref();
        let before = change.map(|c| c.before.clone());
        let mut room = 0.;
        let mut fraction = 1.;
        let mut run = 0..0;
        let mut source = &frame;
        let mut closing = false;
        if let Some(c) = change {
            run = c.at..c.at + c.count;
            closing = !c.opening;
            if closing {
                source = &c.before;
            }
            fraction = c.fraction(now);
            room = source.lines[run.clone()]
                .iter()
                .map(|l| sizes.line(l))
                .sum::<f32>()
                .min(LIMIT)
                * fraction;
        }
        for (i, line) in source.lines.iter().enumerate() {
            if run.contains(&i) {
                let height = sizes.line(line).min(room);
                room -= height;
                if height >= 0.5 {
                    slots.push(Slot {
                        index: i,
                        height,
                        old: closing,
                        opacity: fraction,
                    });
                }
            } else {
                let index = if closing && i >= run.end {
                    i - run.len()
                } else {
                    i
                };
                let height = sizes.line(&frame.lines[index]);
                slots.push(Slot {
                    index,
                    height: self
                        .resizing
                        .as_ref()
                        .map_or(height, |r| r.height(index, height, now)),
                    old: false,
                    opacity: 1.,
                });
            }
        }
        Layout {
            now: frame,
            moving: change.is_some() || self.resizing.is_some(),
            before,
            slots,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Size;
    use super::*;
    use crate::shape::{Kind, Shape};

    fn frame(count: usize, kind: Kind) -> Frame {
        let shape = Shape::default();
        let ink = Ink {
            look: feed::look::Look::light(),
            shape,
            size: Size::of(&shape),
            badges: Default::default(),
            projects: Default::default(),
            digits: Default::default(),
        };
        let mut desk = Desk::new(Default::default());
        let lines = (0..count)
            .map(|at| {
                desk.born(Row {
                    chat: format!("{at:03}"),
                    ..Row::default()
                });
                Line::Thread {
                    at,
                    kind,
                    child: false,
                    children: None,
                    nested: true,
                    boxed: None,
                }
            })
            .collect();
        Frame::new(lines, &ink, &desk)
    }

    #[test]
    fn only_a_single_run_is_clipped_and_never_taller_than_the_limit() {
        assert_eq!(splice(&[1, 2, 4], &[1, 2, 3, 4]), Some((2, 1, true)));
        assert_eq!(splice(&[1, 2, 3, 4], &[1, 4]), Some((1, 2, false)));
        assert_eq!(splice(&[1, 2], &[1, 3, 4]), None);
        assert_eq!(splice(&[1, 2], &[2, 1]), None);
        let mut m = Motion::default();
        let t = Instant::now();
        let draw = |m: &mut Motion, count, ms| {
            m.layout(
                frame(count, Kind::Card),
                true,
                t + Duration::from_millis(ms),
            )
        };
        let height = |l: Layout| l.slots.iter().map(|s| s.height).sum::<f32>();
        let all = height(draw(&mut m, 80, 0));
        assert!(all > LIMIT);
        assert_eq!(height(draw(&mut m, 0, 1)), LIMIT);
        let middle = height(draw(&mut m, 0, 50));
        assert!(middle > 0. && middle < LIMIT);
        assert!((height(draw(&mut m, 80, 50)) - middle).abs() < 0.01);
        assert!(height(draw(&mut m, 80, 190)) <= LIMIT);
        assert_eq!(height(draw(&mut m, 80, 250)), all);
        assert!(m.moving.is_none());
    }

    #[test]
    fn a_row_opens_from_zero_and_closes_from_full_until_motion_is_reduced() {
        let mut motion = Motion::default();
        let now = Instant::now();
        let mut draw = |count, ms, animate| {
            motion.layout(
                frame(count, Kind::Card),
                animate,
                now + Duration::from_millis(ms),
            )
        };
        let first = draw(1, 0, true);
        assert!(!first.moving);
        assert_eq!(first.slots[0].opacity, 1.);
        let height = first.slots[0].height;
        assert_eq!(draw(2, 1, true).slots.len(), 1);
        let growing = draw(2, 50, true);
        assert_eq!(growing.slots.len(), 2);
        let added = &growing.slots[1];
        assert!(!added.old && added.opacity > 0. && added.opacity < 1.);
        assert!((added.height - height * added.opacity).abs() < 0.001);
        let full = draw(2, 191, true);
        assert!(!full.moving);
        assert_eq!(full.slots[1].opacity, 1.);
        let leaving = draw(1, 192, true);
        assert!(leaving.slots[1].old && leaving.before.is_some());
        assert_eq!(leaving.slots[1].opacity, 1.);
        let fading = draw(1, 232, true);
        assert!(fading.slots[1].opacity > 0. && fading.slots[1].opacity < 1.);
        let still = draw(1, 233, false);
        assert!(!still.moving && still.before.is_none());
        assert_eq!(still.slots.len(), 1);
        let next = draw(2, 234, false);
        assert!(!next.moving);
        assert_eq!(next.slots[1].opacity, 1.);
    }

    #[test]
    fn resizing_a_row_keeps_its_identity_and_reverses_without_a_jump() {
        let mut m = Motion::default();
        let t = Instant::now();
        let mut draw = |kind, ms| {
            let l = m.layout(frame(1, kind), true, t + Duration::from_millis(ms));
            assert!(l.before.is_none());
            assert_eq!(l.slots.len(), 1);
            l.slots[0].height
        };
        let short = draw(Kind::Line, 0);
        assert_eq!(draw(Kind::Card, 1), short);
        let middle = draw(Kind::Card, 66);
        assert!(middle > short);
        assert!((draw(Kind::Line, 66) - middle).abs() < 0.01);
        assert_eq!(draw(Kind::Line, 300), short);
        assert!(m.resizing.is_none());
    }
}
