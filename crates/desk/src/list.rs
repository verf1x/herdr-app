//! The list of threads and projects as lines, one after another, by the look
//! that was chosen: no drawing here. The rules are herdr-kit's.

pub(crate) mod sections;

use crate::desk::{Mark, mark};
use crate::projects::{Project, Which, of, projects, rank};
use crate::shape::{Group, Kind, List, Shape, Under};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use talk::Time;
use talk::wire::{self, Row};

/// Rows of one part at first, and by how many more a press adds.
const PAGE: usize = 40;
/// However many have finished, those at work stay in sight.
const READY: usize = 8;
/// Beside the threads: the projects in use, the rest by a press.
const SOME: usize = 6;
/// Threads of a project that a press adds.
const MORE: usize = 20;
/// The fold of the part with the projects.
const FOLD: &str = "projects";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    Projects,
    Pinned,
    Section(u64),
    /// Asks something, or broke off.
    Needs,
    Done,
    Works,
    Recent,
    Threads,
    Today,
    Yesterday,
    Week,
    Older,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Head {
        part: Part,
        count: usize,
        /// None: it does not fold.
        open: Option<bool>,
    },
    Project {
        /// Its place among [`Drawn::projects`].
        at: usize,
        /// Its threads are under it. None: a press picks whose are listed.
        open: Option<bool>,
    },
    Checkout {
        project: String,
        folder: String,
        branch: Option<String>,
        main: bool,
        /// The thread on the screen is in it: the lines of it stand in one box.
        here: bool,
        /// Threads are open in it.
        used: bool,
        mark: Option<Mark>,
    },
    Thread {
        /// Its place among the rows.
        at: usize,
        kind: Kind,
        child: bool,
        children: Option<(bool, usize, Option<Mark>)>,
        /// It stands under its project.
        nested: bool,
        /// The box of the checkout it is in; `Some(true)`: it ends with this line.
        boxed: Option<bool>,
    },
    More {
        of: More,
        count: usize,
        nested: bool,
    },
    /// A project with no threads.
    Empty,
    /// The part of the live threads has none.
    Quiet,
}

/// What a press on “n more” shows more of.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum More {
    Part(Part),
    Project(String),
    Projects,
}

/// What the person did to the list, kept over a restart.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keep {
    pub shape: Shape,
    pub sections: sections::Sections,
    /// Folded by hand or unfolded, by the project.
    pub folds: BTreeMap<String, bool>,
    /// The project that is unfolded where only one can be; empty for none.
    pub one: Option<String>,
    /// The project whose threads alone are listed.
    pub only: Option<String>,
    /// Of the height, for the upper part.
    pub share: f32,
}

impl Default for Keep {
    fn default() -> Self {
        Self {
            shape: Shape::default(),
            sections: sections::Sections::default(),
            folds: BTreeMap::new(),
            one: None,
            only: None,
            share: 0.5,
        }
    }
}

impl Keep {
    pub fn fold(&mut self, fold: &str, open: bool) {
        self.folds.insert(fold.to_owned(), open);
    }

    /// `one`: only one project can be unfolded.
    pub fn unfold(&mut self, project: &str, open: bool, one: bool) {
        if one && self.shape.sound().under != Under::Trees {
            let one = if open { project } else { "" };
            self.one = Some(one.to_owned());
        } else {
            self.fold(project, open);
        }
    }
}

/// What holds until the window closes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Passing {
    /// Opened, a thread that asked for the person wants nothing any more. It
    /// stays where it was pressed, by the mark it had.
    pub held: Option<(String, Mark)>,
    shown: BTreeMap<More, usize>,
}

impl Passing {
    /// Shows more of a part that has `count` more.
    pub fn more(&mut self, of: More, shape: &Shape) {
        let (first, by) = match &of {
            More::Part(part) => (first(*part), PAGE),
            More::Project(_) => (few(shape), MORE),
            More::Projects => (0, usize::MAX),
        };
        let shown = self.shown.entry(of).or_insert(first);
        *shown = shown.saturating_add(by);
    }

    fn shown(&self, of: &More) -> Option<usize> {
        self.shown.get(of).copied()
    }
}

fn first(part: Part) -> usize {
    match part {
        Part::Done => READY,
        _ => PAGE,
    }
}

fn few(shape: &Shape) -> usize {
    match shape.few {
        0 => usize::MAX,
        few => few,
    }
}

/// The list, ready to be drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drawn {
    pub projects: Vec<Project>,
    pub upper: Vec<Line>,
    /// In two parts that scroll apart.
    pub lower: Option<Vec<Line>>,
}

impl Drawn {
    /// The threads from top to bottom, each once.
    pub fn order(&self) -> Vec<usize> {
        let mut seen = BTreeSet::new();
        let lines = self.upper.iter().chain(self.lower.iter().flatten());
        let threads = lines.filter_map(|l| match l {
            Line::Thread { at, .. } => Some(*at),
            _ => None,
        });
        threads.filter(|at| seen.insert(*at)).collect()
    }
}

/// Terminals participate in sorting, grouping and paging without entering
/// the engine's chat collection or copying the conversation metadata.
pub struct Entries<'a>(pub &'a [Row], pub &'a [Row]);

/// Child replies normally belong under their parent. The inbox also
/// surfaces them when that parent or its project is folded away.
pub(crate) fn inbox_mark(row: &Row) -> Option<Mark> {
    match mark(row) {
        Some(Mark::Works) => None,
        Some(Mark::Asks) => Some(Mark::Asks),
        _ if row.unread && row.ended == talk::Ended::Broken => Some(Mark::Failed),
        _ if row.unread => Some(Mark::Done),
        _ => None,
    }
}

impl Entries<'_> {
    pub(crate) fn inbox(&self) -> Drawn {
        let mut pending = Vec::new();
        let mut replies = Vec::new();
        for (at, row) in self.indexed() {
            let Some(state) = inbox_mark(row) else {
                continue;
            };
            let group = if state == Mark::Done {
                &mut replies
            } else {
                &mut pending
            };
            group.push((state, Reverse(row.updated), at));
        }
        let mut list = Drawn::default();
        for (part, mut rows) in [(Part::Needs, pending), (Part::Done, replies)] {
            if rows.is_empty() {
                continue;
            }
            rows.sort_unstable();
            list.upper.push(Line::Head {
                part,
                count: rows.len(),
                open: None,
            });
            list.upper
                .extend(rows.into_iter().map(|(_, _, at)| Line::Thread {
                    at,
                    kind: Kind::Card,
                    child: false,
                    children: None,
                    nested: false,
                    boxed: None,
                }));
        }
        list
    }

    /// Keep the original indices. View selection, paging and motion all use
    /// the two underlying slices even when a session has moved to a terminal.
    pub(crate) fn indexed(&self) -> impl Iterator<Item = (usize, &Row)> {
        self.0
            .iter()
            .chain(self.1.iter())
            .enumerate()
            .filter(|(index, row)| {
                *index >= self.0.len()
                    || row.session.is_none()
                    || !self
                        .1
                        .iter()
                        .any(|console| console.agent == row.agent && console.session == row.session)
            })
    }
    fn iter(&self) -> impl Iterator<Item = &Row> {
        self.indexed().map(|(_, r)| r)
    }
    fn is_empty(&self) -> bool {
        self.0.is_empty() && self.1.is_empty()
    }
}
impl std::ops::Index<usize> for Entries<'_> {
    type Output = Row;
    fn index(&self, i: usize) -> &Row {
        self.0.get(i).unwrap_or_else(|| &self.1[i - self.0.len()])
    }
}

/// What the list is made of.
pub struct Source<'a> {
    pub rows: Entries<'a>,
    pub told: &'a wire::Projects,
    pub keep: &'a Keep,
    pub passing: &'a Passing,
    /// The thread on the screen.
    pub here: Option<&'a str>,
    /// The project a new thread begins in.
    pub chosen: &'a str,
    pub now: Time,
}

#[derive(Default)]
struct Families {
    kids: BTreeMap<usize, Vec<usize>>,
    nested: BTreeSet<usize>,
}

impl Families {
    fn any(&self, parent: usize, matches: impl Fn(usize) -> bool) -> bool {
        matches(parent)
            || self
                .kids
                .get(&parent)
                .is_some_and(|kids| kids.iter().copied().any(matches))
    }
}

impl Source<'_> {
    pub fn draw(&self) -> Drawn {
        self.draw_with(|_| true)
    }

    pub(crate) fn draw_with(&self, show: impl FnMut(&mut Project) -> bool) -> Drawn {
        let shape = self.keep.shape.sound();
        let which = Which {
            mine: shape.mine,
            // Where the threads have no list of their own.
            strays: shape.list == List::Projects,
        };
        let mut projects = projects(self.rows.iter(), self.told, self.now, which);
        projects.retain_mut(show);
        let is_here = |only: &&str| projects.iter().any(|p| p.path == **only);
        let only = self.keep.only.as_deref();
        let only = only.filter(|_| shape.picks()).filter(is_here);
        if self.rows.is_empty()
            && projects.is_empty()
            && (shape.group != Group::Manual || self.keep.sections.groups.is_empty())
        {
            return Drawn::default();
        }
        let threads = || self.threads(&shape, only);
        let (upper, lower) = match shape.list {
            List::Threads => (threads(), None),
            List::Projects => (self.tree(&projects, &shape), None),
            List::Both => {
                let mut lines = self.beside(&projects, &shape, only);
                lines.extend(threads());
                (lines, None)
            }
            List::Split => {
                let above = match shape.picks() {
                    true => self.beside(&projects, &shape, only),
                    false => self.tree(&projects, &shape),
                };
                let mut threads = threads();
                if threads.is_empty() {
                    threads.push(Line::Quiet);
                }
                match shape.threads_first {
                    true => (threads, Some(above)),
                    false => (above, Some(threads)),
                }
            }
        };
        Drawn {
            projects,
            upper,
            lower,
        }
    }

    fn is_open(&self, fold: &str) -> Option<bool> {
        self.keep.folds.get(fold).copied()
    }

    fn is_here(&self, row: &Row) -> bool {
        self.here == Some(row.chat.as_str())
    }

    /// The mark it had when it was pressed, while it has nothing newer to say.
    fn mark(&self, row: &Row) -> Option<Mark> {
        let held = self.passing.held.as_ref().filter(|h| h.0 == row.chat);
        match mark(row) {
            None | Some(Mark::Waits) => held.map(|h| h.1).or(mark(row)),
            mark => mark,
        }
    }

    fn part(&self, row: &Row, group: Group, today: Time) -> Part {
        const DAY: Time = 86_400_000;
        if row.pinned > 0 {
            return Part::Pinned;
        }
        match group {
            Group::None | Group::Manual => Part::Threads,
            Group::Status => match self.mark(row) {
                Some(Mark::Asks | Mark::Failed) => Part::Needs,
                Some(Mark::Done) => Part::Done,
                Some(Mark::Works | Mark::Waits) => Part::Works,
                None => Part::Recent,
            },
            Group::Time => match row.updated {
                at if at >= today => Part::Today,
                at if at + DAY >= today => Part::Yesterday,
                at if at + 6 * DAY >= today => Part::Week,
                _ => Part::Older,
            },
        }
    }

    fn families(&self, allowed: impl Fn(&Row) -> bool) -> Families {
        let mut families = Families::default();
        if self.rows.iter().all(|row| row.parent.is_none()) {
            return families;
        }
        let mut roots = self
            .rows
            .indexed()
            .filter(|(_, row)| row.parent.is_none() && allowed(row))
            .map(|(i, row)| (row.chat.as_str(), i))
            .collect::<BTreeMap<_, _>>();
        for terminal in self.rows.1.iter().filter(|r| r.session.is_some()) {
            if let Some(at) = roots.get(terminal.chat.as_str()).copied()
                && let Some(original) = self
                    .rows
                    .0
                    .iter()
                    .find(|r| r.agent == terminal.agent && r.session == terminal.session)
            {
                roots.insert(&original.chat, at);
            }
        }
        for (at, row) in self.rows.indexed() {
            if row.pinned == 0
                && allowed(row)
                && let Some(parent) = row.parent.as_deref().and_then(|id| roots.get(id))
            {
                families.kids.entry(*parent).or_default().push(at);
                families.nested.insert(at);
            }
        }
        for children in families.kids.values_mut() {
            children.sort_by_key(|at| self.rows[*at].opened);
        }
        families
    }

    fn family_lines(&self, lines: Vec<Line>, shape: &Shape, families: &Families) -> Vec<Line> {
        if families.kids.is_empty() {
            return lines;
        }
        let mut out = Vec::with_capacity(lines.len());
        for mut line in lines {
            if let Line::Thread {
                at,
                children,
                nested,
                boxed,
                ..
            } = &mut line
                && let Some(kids) = families.kids.get(at)
            {
                let parent = &self.rows[*at];
                let open = self.is_open(&format!("children:{}", parent.chat)) != Some(false);
                let urgent = kids
                    .iter()
                    .filter_map(|i| self.mark(&self.rows[*i]))
                    .min_by_key(|m| rank(*m));
                *children = Some((open, kids.len(), urgent));
                if open {
                    let end = *boxed;
                    let tree = *nested;
                    *boxed = end.map(|_| false);
                    out.push(line);
                    for (n, &i) in kids.iter().enumerate() {
                        let same = of(&self.rows[i]) == of(parent);
                        let mut item = self.thread(i, shape, tree.then_some(None));
                        if let Line::Thread {
                            child,
                            nested,
                            boxed,
                            ..
                        } = &mut item
                        {
                            *child = true;
                            *nested = same;
                            *boxed = end.map(|last| last && n + 1 == kids.len());
                        }
                        out.push(item);
                    }
                    continue;
                }
            }
            out.push(line);
        }
        out
    }

    fn active(&self, at: usize) -> bool {
        // A terminal remains open even at a quiet shell prompt.
        let row = &self.rows[at];
        at >= self.rows.0.len() || row.pinned > 0 || self.is_here(row) || self.mark(row).is_some()
    }

    fn threads(&self, shape: &Shape, only: Option<&str>) -> Vec<Line> {
        let families = self.families(|r| only.is_none_or(|path| of(r) == path));
        let live = shape.list == List::Split && !shape.all_threads;
        let today = today(self.now);
        let sections = &self.keep.sections;
        let manual = (shape.group == Group::Manual).then(|| sections.positions());
        let mut parts: BTreeMap<Part, Vec<usize>> = BTreeMap::new();
        for (at, row) in self.rows.indexed() {
            if families.nested.contains(&at)
                || only.is_some_and(|only| of(row) != only)
                || live && !families.any(at, |i| self.active(i))
            {
                continue;
            }
            let part = match &manual {
                Some(positions) => positions.of(row).0,
                None => self.part(row, shape.group, today),
            };
            parts.entry(part).or_default().push(at);
        }
        let mut lines = vec![];
        let mut draw = |part, mut all: Vec<usize>, open| {
            let updated = |at: &usize| Reverse(self.rows[*at].updated);
            match (&manual, part) {
                (Some(positions), _) => {
                    all.sort_by_cached_key(|at| positions.of(&self.rows[*at]).1);
                }
                // In one piece every thread keeps its place.
                (
                    _,
                    Part::Pinned | Part::Section(_) | Part::Threads | Part::Works | Part::Projects,
                ) => {}
                (_, Part::Needs | Part::Done) => all.sort_by_key(|at| {
                    let mark = self.mark(&self.rows[*at]);
                    (mark.map_or(usize::MAX, rank), updated(at))
                }),
                _ => all.sort_by_key(updated),
            }
            let of = More::Part(part);
            let shown = self.passing.shown(&of).unwrap_or(first(part));
            lines.push(Line::Head {
                part,
                count: all.len(),
                open,
            });
            if open == Some(false) {
                return;
            }
            let before = lines.len();
            let rows = all.iter().enumerate();
            let rows = rows.filter(|(n, at)| {
                *n < shown || families.any(**at, |i| self.is_here(&self.rows[i]))
            });
            lines.extend(rows.map(|(_, &at)| self.thread(at, shape, None)));
            let left = all.len() - (lines.len() - before);
            if left > 0 {
                lines.push(Line::More {
                    of,
                    count: left.min(PAGE),
                    nested: false,
                });
            }
        };
        if manual.is_some() && !sections.groups.is_empty() {
            if let Some(rows) = parts.remove(&Part::Pinned) {
                draw(Part::Pinned, rows, None);
            }
            for group in &sections.groups {
                let part = Part::Section(group.id);
                draw(
                    part,
                    parts.remove(&part).unwrap_or_default(),
                    Some(!group.folded),
                );
            }
            parts.entry(Part::Threads).or_default();
        }
        for (part, all) in parts {
            draw(part, all, None);
        }
        self.family_lines(lines, shape, &families)
    }

    /// `nested`: under its project, in the box of a checkout or in none.
    fn thread(&self, at: usize, shape: &Shape, nested: Option<Option<bool>>) -> Line {
        let calm = mark(&self.rows[at]).is_none();
        let kind = match (nested, shape.nest_two) {
            _ if calm && shape.calm_line => Kind::Line,
            (None, _) => shape.row,
            (_, true) => Kind::Two,
            (_, false) => Kind::Line,
        };
        Line::Thread {
            at,
            kind,
            child: false,
            children: None,
            nested: nested.is_some(),
            boxed: nested.flatten(),
        }
    }

    /// Projects above the threads; a press leaves only the threads of one.
    fn beside(&self, projects: &[Project], shape: &Shape, only: Option<&str>) -> Vec<Line> {
        let open = self.is_open(FOLD) != Some(false);
        let mut lines = vec![Line::Head {
            part: Part::Projects,
            count: projects.len(),
            open: Some(open),
        }];
        if !open {
            return lines;
        }
        let all = shape.mine
            || shape.list == List::Split
            || self.passing.shown(&More::Projects).is_some();
        let some = projects
            .iter()
            .enumerate()
            .filter(|(at, p)| all || *at < SOME || p.pinned || only == Some(p.path.as_str()));
        lines.extend(some.map(|(at, _)| Line::Project { at, open: None }));
        let left = projects.len() + 1 - lines.len();
        if left > 0 {
            lines.push(Line::More {
                of: More::Projects,
                count: left,
                nested: false,
            });
        }
        lines
    }

    /// Whether a project shows its threads: as the person left it, else when
    /// something goes on in it.
    pub fn unfolded(&self, project: &Project) -> bool {
        let shape = self.keep.shape.sound();
        let kept = self.is_open(&project.path);
        if shape.under == Under::Trees {
            return kept != Some(false);
        }
        if shape.one {
            let one = self.keep.one.as_deref().unwrap_or(self.chosen);
            return one == project.path;
        }
        // Under the live threads what goes on in it is already above.
        let below = shape.list == List::Split && shape.threads_first;
        kept.unwrap_or(!below && project.open)
    }

    fn tree(&self, projects: &[Project], shape: &Shape) -> Vec<Line> {
        // Page whole families. A child above a page boundary must not
        // appear on its own or cost its parent a place on the next page.
        let families = if self.rows.iter().any(|r| r.parent.is_some()) {
            let open: BTreeSet<_> = projects
                .iter()
                .filter(|p| self.unfolded(p))
                .map(|p| p.path.as_str())
                .collect();
            self.families(|row| open.contains(of(row)))
        } else {
            Families::default()
        };
        let mut lines = vec![Line::Head {
            part: Part::Projects,
            count: projects.len(),
            open: None,
        }];
        for (at, project) in projects.iter().enumerate() {
            let open = self.unfolded(project);
            lines.push(Line::Project {
                at,
                open: Some(open),
            });
            if open {
                match shape.under {
                    Under::Trees if !project.path.starts_with("hc://") => {
                        self.checkouts(project, shape, &mut lines)
                    }
                    _ => self.under(project, shape, &families, &mut lines),
                }
            }
        }
        if shape.under == Under::Trees && !families.nested.is_empty() {
            lines.retain(
                |line| !matches!(line, Line::Thread { at, .. } if families.nested.contains(at)),
            );
        }
        self.family_lines(lines, shape, &families)
    }

    fn of(&self, project: &Project) -> Vec<usize> {
        let rows = self.rows.indexed();
        let own = rows.filter(|(_, r)| of(r) == project.path);
        own.map(|r| r.0).collect()
    }

    fn under(&self, project: &Project, shape: &Shape, families: &Families, lines: &mut Vec<Line>) {
        let mut own = self.of(project);
        own.retain(|at| !families.nested.contains(at));
        if own.is_empty() {
            return lines.push(Line::Empty);
        }
        let more = More::Project(project.path.clone());
        let shown = self.passing.shown(&more).unwrap_or(few(shape));
        // What wants something stays in sight, however many there are.
        let rows = own.iter().enumerate();
        let rows: Vec<usize> = rows
            .filter(|(n, at)| *n < shown || families.any(**at, |i| self.active(i)))
            .map(|r| *r.1)
            .collect();
        let left = own.len() - rows.len();
        lines.extend(rows.iter().map(|at| self.thread(*at, shape, Some(None))));
        if left > 0 {
            lines.push(Line::More {
                of: more,
                count: left.min(MORE),
                nested: true,
            });
        }
    }

    /// The main checkout always, a worktree while a thread in it is open.
    fn checkouts(&self, project: &Project, shape: &Shape, lines: &mut Vec<Line>) {
        let mut all: Vec<(&str, Vec<usize>)> = vec![(&project.path, vec![])];
        for at in self.of(project) {
            let row = &self.rows[at];
            let folder = match row.checkout.is_empty() {
                true => of(row),
                false => &row.checkout,
            };
            match all.iter_mut().find(|c| c.0 == folder) {
                Some(checkout) => checkout.1.push(at),
                None => all.push((folder, vec![at])),
            }
        }
        for (folder, rows) in all {
            let of = || rows.iter().map(|at| &self.rows[*at]);
            let here = of().any(|r| self.is_here(r));
            lines.push(Line::Checkout {
                project: project.path.clone(),
                folder: folder.to_owned(),
                branch: of().find_map(|r| r.branch.clone()),
                main: folder == project.path,
                here,
                used: !rows.is_empty(),
                mark: of().filter_map(mark).min_by_key(|m| rank(*m)),
            });
            let last = rows.len();
            lines.extend(rows.iter().enumerate().map(|(n, at)| {
                let boxed = here.then_some(n + 1 == last);
                self.thread(*at, shape, Some(boxed))
            }));
        }
    }
}

/// The last midnight.
fn today(now: Time) -> Time {
    let at = jiff::Timestamp::from_millisecond(now as i64).unwrap_or_default();
    let day = at.to_zoned_datetime(jiff::tz::TimeZone::system());
    let start = day.start_of_day().map(|d| d.timestamp().as_millisecond());
    start.map_or(now, |at| at as Time)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::ready;
    use talk::{Ended, Status};

    const HOUR: Time = 3_600_000;

    fn afternoon() -> Time {
        today(1_798_000_000_000) + 15 * HOUR
    }

    /// `hours`: since the last word of it.
    fn row(chat: &str, hours: Time) -> Row {
        Row {
            chat: chat.into(),
            project: "/w/shop".into(),
            updated: afternoon() - hours * HOUR,
            ..Row::default()
        }
    }

    fn with(mut row: Row, mark: Mark) -> Row {
        match mark {
            Mark::Asks => row.status = Status::Blocked,
            Mark::Works => row.status = Status::Working,
            Mark::Failed => (row.ended, row.unread) = (Ended::Broken, true),
            Mark::Done => (row.ended, row.unread) = (Ended::Done, true),
            Mark::Waits => row.going = Some("tests".into()),
        }
        row
    }

    fn on(mut row: Row, project: &str) -> Row {
        (row.project, row.checkout) = (project.into(), project.into());
        row
    }

    struct Rig {
        rows: Vec<Row>,
        told: wire::Projects,
        keep: Keep,
        passing: Passing,
        here: Option<&'static str>,
    }

    fn rig(rows: Vec<Row>) -> Rig {
        Rig {
            rows,
            told: wire::Projects::default(),
            keep: Keep::default(),
            passing: Passing::default(),
            here: None,
        }
    }

    impl Rig {
        fn look(mut self, id: &str) -> Self {
            let look = ready().into_iter().find(|r| r.id == id).unwrap();
            self.keep.shape = look.of(self.keep.shape);
            self
        }

        fn source(&self) -> Source<'_> {
            Source {
                rows: Entries(&self.rows, &[]),
                told: &self.told,
                keep: &self.keep,
                passing: &self.passing,
                here: self.here,
                chosen: "",
                now: afternoon(),
            }
        }

        fn draw(&self) -> Drawn {
            self.source().draw()
        }

        fn say(&self, lines: &[Line], projects: &[Project]) -> String {
            let words = lines.iter().map(|line| match line {
                Line::Head { part, count, open } => {
                    let fold = open.map_or("", |o| if o { "-" } else { "+" });
                    format!("[{part:?} {count}{fold}]")
                }
                Line::Project { at, open } => {
                    let fold = open.map_or("?", |o| if o { "-" } else { "+" });
                    format!("{}{fold}", projects[*at].name)
                }
                Line::Checkout { folder, here, .. } => {
                    let name = crate::words::name(folder);
                    format!("{}{name}", if *here { "=" } else { "~" })
                }
                Line::Thread { at, .. } => self.rows[*at].chat.clone(),
                Line::More { count, .. } => format!("+{count}"),
                Line::Empty => "empty".into(),
                Line::Quiet => "quiet".into(),
            });
            words.collect::<Vec<_>>().join(" ")
        }

        fn upper(&self) -> String {
            let drawn = self.draw();
            self.say(&drawn.upper, &drawn.projects)
        }

        fn lower(&self) -> String {
            let drawn = self.draw();
            self.say(&drawn.lower.unwrap(), &drawn.projects)
        }
    }

    fn all_kinds() -> Vec<Row> {
        let pin = Row {
            pinned: 1,
            ..with(row("pin", 1), Mark::Works)
        };
        vec![
            pin,
            with(row("busy", 1), Mark::Works),
            row("old", 300),
            with(row("ask", 50), Mark::Asks),
            with(row("broke", 1), Mark::Failed),
            with(row("ready", 1), Mark::Done),
            row("eve", 20),
        ]
    }

    #[test]
    fn every_group_keeps_children_with_the_parent_and_remembers_folding() {
        for group in [Group::None, Group::Status, Group::Time] {
            for list in [List::Threads, List::Both, List::Split, List::Projects] {
                let mut r = rig(vec![
                    Row {
                        parent: Some("parent".into()),
                        ended: talk::Ended::Done,
                        ..row("kid", 1)
                    },
                    row("parent", 100),
                ]);
                r.keep.shape.list = list;
                r.keep.shape.all_threads = true;
                r.keep.shape.group = group;
                r.keep.fold("/w/shop", true);
                assert_eq!(r.draw().order(), [1, 0]);
                r.keep.fold("children:parent", false);
                r.keep = serde_json::from_slice(&serde_json::to_vec(&r.keep).unwrap()).unwrap();
                assert_eq!(r.draw().order(), [1]);
            }
        }
    }

    #[test]
    fn a_child_only_repeats_the_project_when_it_is_different() {
        for kind in [Kind::Line, Kind::Two, Kind::Card] {
            let child = |name| Row {
                parent: Some("parent".into()),
                ..row(name, 1)
            };
            let mut r = rig(vec![
                row("parent", 3),
                child("same"),
                on(child("other"), "/w/site"),
            ]);
            r.keep.shape.row = kind;
            let list = r.draw();
            for (at, same) in [(1, true), (2, false)] {
                assert!(list.upper.iter().any(|l| matches!(l,Line::Thread{at:i, child:true, nested, ..} if *i==at && *nested==same)));
            }
        }
    }

    #[test]
    fn children_follow_their_parent_unless_pinned_or_alone() {
        let child = |name, opened| Row {
            parent: Some("parent".into()),
            opened,
            ..row(name, 1)
        };
        let mut r = rig(vec![
            child("later", 3),
            row("other", 4),
            row("parent", 5),
            with(child("first", 1), Mark::Asks),
            with(child("middle", 2), Mark::Failed),
        ]);
        assert_eq!(r.upper(), "[Threads 2] other parent first middle later");
        assert_eq!(mark(&r.rows[4]), None);
        r.keep.fold("children:parent", false);
        assert_eq!(r.upper(), "[Threads 2] other parent");
        assert!(matches!(
            r.draw().upper.last(),
            Some(Line::Thread {
                children: Some((false, 3, Some(Mark::Asks))),
                ..
            })
        ));
        r.rows[0].pinned = 1;
        assert_eq!(r.upper(), "[Pinned 1] later [Threads 2] other parent");
        r.rows.remove(2);
        assert_eq!(r.upper(), "[Pinned 1] later [Threads 3] other first middle");
    }

    #[test]
    fn the_list_is_cut_by_what_it_wants_by_time_or_not_at_all() {
        let mut rig = rig(all_kinds());
        assert_eq!(
            rig.upper(),
            "[Pinned 1] pin [Threads 6] busy old ask broke ready eve"
        );
        rig.keep.shape.group = Group::Status;
        assert_eq!(
            rig.upper(),
            "[Pinned 1] pin [Needs 2] ask broke [Done 1] ready [Works 1] busy [Recent 2] eve old"
        );
        // Just opened, it has nothing more to say and stays where it was.
        rig.passing.held = Some(("eve".into(), Mark::Failed));
        assert!(rig.upper().contains("[Needs 3] ask broke eve"));
        rig.passing.held = Some(("busy".into(), Mark::Done));
        assert!(rig.upper().contains("[Works 1] busy"));
        rig.passing.held = None;
        rig.keep.shape.group = Group::Time;
        assert_eq!(
            rig.upper(),
            "[Pinned 1] pin [Today 3] busy broke ready [Yesterday 1] eve [Week 1] ask [Older 1] old"
        );
    }

    #[test]
    fn a_long_part_is_shown_by_pages_with_the_open_thread_in_sight() {
        let rows = (0..100).map(|n| row(&n.to_string(), 0)).collect();
        let mut rig = rig(rows);
        rig.here = Some("70");
        let drawn = rig.draw();
        assert_eq!(drawn.order().len(), 41);
        assert!(rig.upper().ends_with("38 39 70 +40"));
        let shape = rig.keep.shape;
        rig.passing.more(More::Part(Part::Threads), &shape);
        rig.passing.more(More::Part(Part::Threads), &shape);
        assert_eq!(rig.draw().order().len(), 100);
        // Of the finished ones a few are enough.
        let done = (0..20).map(|n| with(row(&n.to_string(), n), Mark::Done));
        let mut rig = self::rig(done.collect());
        rig.keep.shape.group = Group::Status;
        assert!(rig.upper().ends_with("6 7 +12"));
    }

    #[test]
    fn a_page_never_splits_a_family_or_counts_a_visible_child_as_another_match() {
        let child = Row {
            parent: Some("parent".into()),
            ..row("child", 0)
        };
        let mut rows = vec![child];
        rows.extend((0..40).map(|i| row(&i.to_string(), 0)));
        rows.push(row("parent", 0));
        let mut rig = rig(rows);
        rig.here = Some("child");
        assert!(rig.upper().ends_with("39 parent child"), "{}", rig.upper());
        rig.here = None;
        assert!(rig.upper().ends_with("39 +1"));
        let mut rig = rig.look("tree");
        rig.keep.shape.few = 3;
        assert_eq!(rig.upper(), "[Projects 1] shop- 0 1 2 +20");
        rig.rows[0].status = Status::Blocked;
        assert_eq!(rig.upper(), "[Projects 1] shop- 0 1 2 parent child +20");
        let step = More::Project("/w/shop".into());
        rig.passing.more(step.clone(), &rig.keep.shape);
        assert!(rig.upper().ends_with("22 parent child +17"));
        rig.passing.more(step, &rig.keep.shape);
        assert!(rig.upper().ends_with("39 parent child"));
        assert_eq!(rig.draw().order().len(), 42);
    }

    #[test]
    fn a_live_part_keeps_a_quiet_terminal_and_a_parent_with_a_working_child() {
        let child = Row {
            parent: Some("parent".into()),
            ..with(row("child", 0), Mark::Works)
        };
        let rig = rig(vec![row("idle", 1), child, row("parent", 0)]).look("desk");
        let shells = [row("terminal", 0)];
        let mut source = rig.source();
        source.rows.1 = &shells;
        assert_eq!(source.draw().order(), [2, 1, 3]);
    }

    #[test]
    fn the_live_part_has_only_what_goes_on() {
        let mut rig = rig(all_kinds()).look("desk");
        rig.here = Some("eve");
        assert_eq!(
            rig.upper(),
            "[Pinned 1] pin [Threads 5] busy ask broke ready eve"
        );
        // Projects under the live threads unfold only when asked.
        assert_eq!(rig.lower(), "[Projects 1] shop+");
        rig.keep.folds.insert("/w/shop".into(), true);
        assert_eq!(
            rig.lower(),
            "[Projects 1] shop- pin busy old ask broke ready eve"
        );
        let mut quiet = self::rig(vec![row("a", 1)]).look("desk");
        assert_eq!(quiet.upper(), "quiet");
        quiet.keep.shape.all_threads = true;
        assert_eq!(quiet.upper(), "[Threads 1] a");
    }

    #[test]
    fn a_press_on_a_project_leaves_its_threads_alone() {
        let rows = vec![on(row("a", 1), "/w/shop"), on(row("b", 1), "/w/site")];
        let mut rig = rig(rows);
        rig.keep.shape.list = List::Both;
        assert_eq!(rig.upper(), "[Projects 2-] shop? site? [Threads 2] a b");
        rig.keep.only = Some("/w/site".into());
        assert_eq!(rig.upper(), "[Projects 2-] shop? site? [Threads 1] b");
        rig.keep.folds.insert(FOLD.into(), false);
        assert_eq!(rig.upper(), "[Projects 2+] [Threads 1] b");
        // One that is not listed any more picks nothing.
        rig.keep.only = Some("/w/gone".into());
        assert_eq!(rig.upper(), "[Projects 2+] [Threads 2] a b");
        rig.keep.folds.clear();
        let used = (0..9).map(|n| (format!("/w/p{n}"), afternoon()));
        rig.told.used = used.collect();
        rig.told.pinned = vec!["/w/zoo".into()];
        rig.keep.only = Some("/w/p8".into());
        let shown = "[Projects 12-] zoo? shop? site? p0? p1? p2? p8? +5";
        assert!(rig.upper().starts_with(shown), "{}", rig.upper());
        let shape = rig.keep.shape;
        rig.passing.more(More::Projects, &shape);
        assert!(rig.upper().ends_with("p7? p8?"));
        // Herdr's own look has them all.
        let herdr = rig.look("herdr");
        assert!(herdr.upper().ends_with("p7? p8?"));
        assert_eq!(herdr.lower(), "quiet");
    }

    #[test]
    fn a_tree_unfolds_where_something_is_open() {
        let mut rows: Vec<Row> = (0..8)
            .map(|n| on(row(&n.to_string(), n), "/w/shop"))
            .collect();
        rows[7] = with(rows[7].clone(), Mark::Asks);
        let mut rig = rig(rows).look("tree");
        rig.told.used = vec![("/w/site".into(), afternoon())];
        assert_eq!(rig.upper(), "[Projects 2] shop- 0 1 2 3 4 7 +2 site+");
        let shape = rig.keep.shape;
        rig.passing.more(More::Project("/w/shop".into()), &shape);
        assert_eq!(rig.upper(), "[Projects 2] shop- 0 1 2 3 4 5 6 7 site+");
        rig.keep.folds = [("/w/shop".into(), false), ("/w/site".into(), true)].into();
        assert_eq!(rig.upper(), "[Projects 2] shop+ site- empty");
        // Folded rows are not walked through.
        assert!(rig.draw().order().is_empty());
        rig.keep.shape.one = true;
        rig.keep.one = Some("/w/shop".into());
        rig.keep.shape.few = 0;
        assert_eq!(rig.upper(), "[Projects 2] shop- 0 1 2 3 4 5 6 7 site+");
        rig.keep.one = Some(String::new());
        assert_eq!(rig.upper(), "[Projects 2] shop+ site+");
    }

    #[test]
    fn a_checkout_stands_with_its_threads() {
        let at = |chat: &str, checkout: &str, branch: &str| Row {
            checkout: checkout.into(),
            branch: Some(branch.into()),
            ..row(chat, 1)
        };
        let fix = with(at("a", "/t/fix", "fix"), Mark::Works);
        let mut rig = rig(vec![fix, at("b", "/w/shop", "main")]).look("orca");
        rig.here = Some("a");
        assert_eq!(rig.upper(), "[Projects 1] shop- ~shop b =fix a");
        assert_eq!(rig.lower(), "[Threads 2] a b");
        assert_eq!(rig.draw().order(), [1, 0]);
        let Line::Checkout {
            branch, main, mark, ..
        } = &rig.draw().upper[4]
        else {
            panic!("a checkout");
        };
        assert_eq!(
            (branch.as_deref(), *main, *mark),
            (Some("fix"), false, Some(Mark::Works))
        );
        let works = with(at("a", "/t/fix", "fix"), Mark::Works);
        let asks = with(at("b", "/t/fix", "fix"), Mark::Asks);
        let mut more =
            super::tests::rig(vec![works, asks, at("c", "/w/shop", "main")]).look("orca");
        more.here = Some("b");
        let drawn = more.draw();
        assert!(matches!(
            &drawn.upper[4],
            Line::Checkout {
                mark: Some(Mark::Asks),
                here: true,
                ..
            }
        ));
        assert!(matches!(
            &drawn.upper[2],
            Line::Checkout {
                mark: None,
                here: false,
                used: true,
                ..
            }
        ));
    }

    #[test]
    fn the_quiet_ones_can_take_one_line() {
        let rig = rig(vec![with(row("a", 1), Mark::Works), row("b", 1)]).look("focus");
        let kinds = |rig: &Rig| {
            let lines = rig.draw().upper.into_iter();
            let kinds = lines.filter_map(|l| match l {
                Line::Thread { kind, .. } => Some(kind),
                _ => None,
            });
            kinds.collect::<Vec<_>>()
        };
        assert_eq!(kinds(&rig), [Kind::Two, Kind::Line]);
        assert_eq!(kinds(&rig.look("t3")), [Kind::Card, Kind::Card]);
    }

    #[test]
    fn with_nothing_at_all_there_are_no_lines() {
        for look in ready() {
            assert_eq!(rig(vec![]).look(look.id).draw(), Drawn::default());
        }
    }
}
