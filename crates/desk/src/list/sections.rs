//! Manual sections belong to a window's layout. Engine order and pin state
//! remain untouched. A pin temporarily hides an existing section assignment.
use super::{Group, Part, Row};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sections {
    next: u64,
    pub(crate) groups: Vec<Section>,
    loose: Vec<String>,
    pins: Vec<String>,
    pub(crate) previous: Group,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Section {
    pub id: u64,
    pub name: String,
    pub folded: bool,
    rows: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Arrange {
    Pick(String),
    Manual(bool),
    Create(String, String),
    Rename(u64, String),
    Dissolve(u64),
    Fold(u64, bool),
    Order(u64, u64),
    Place(String, Part),
    Beside(String, String),
}

/// One pass before painting. Unplaced rows keep their original relative order.
pub(crate) struct Positions<'a> {
    rows: BTreeMap<&'a str, (Part, usize)>,
    pins: BTreeMap<&'a str, usize>,
}

impl Positions<'_> {
    pub fn of(&self, row: &Row) -> (Part, usize) {
        if row.pinned > 0 {
            let at = self
                .pins
                .get(row.chat.as_str())
                .copied()
                .unwrap_or(usize::MAX);
            (Part::Pinned, at)
        } else {
            self.rows
                .get(row.chat.as_str())
                .copied()
                .unwrap_or((Part::Threads, usize::MAX))
        }
    }
}

impl Sections {
    pub(crate) fn positions(&self) -> Positions<'_> {
        let mut rows = BTreeMap::new();
        for (i, chat) in self.loose.iter().enumerate() {
            rows.insert(chat.as_str(), (Part::Threads, i));
        }
        for group in &self.groups {
            for (i, chat) in group.rows.iter().enumerate() {
                rows.insert(chat.as_str(), (Part::Section(group.id), i));
            }
        }
        let pins = self
            .pins
            .iter()
            .enumerate()
            .map(|(i, s)| (s.as_str(), i))
            .collect();
        Positions { rows, pins }
    }

    pub(crate) fn group(&self, id: u64) -> Option<&Section> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub(crate) fn named(&self, name: &str) -> Option<u64> {
        self.groups.iter().find(|g| g.name == name).map(|g| g.id)
    }

    pub(crate) fn valid(name: &str) -> bool {
        !name.is_empty() && name.chars().count() <= 80 && !name.chars().any(char::is_control)
    }

    pub(crate) fn top(row: &Row) -> bool {
        row.parent.is_none() && !talk::snapshot::is_view(&row.chat)
    }

    /// Check the current rows when the action lands. A drag can outlive
    /// either endpoint, or turn into a pin while in flight.
    pub(crate) fn apply(&mut self, edit: Arrange, rows: &[Row]) -> bool {
        use Arrange::*;
        let row = |chat: &str| rows.iter().find(|r| r.chat == chat && Self::top(r));
        let at = |id| self.groups.iter().position(|g| g.id == id);
        match edit {
            Pick(_) | Manual(_) => return false,
            Fold(id, folded) => {
                let Some(i) = at(id) else { return false };
                self.groups[i].folded = folded;
            }
            Order(id, to) => {
                let (Some(i), Some(j)) = (at(id), at(to)) else {
                    return false;
                };
                let group = self.groups.remove(i);
                self.groups.insert(j, group);
            }
            Rename(id, name) => {
                let Some(i) = at(id) else { return false };
                if !Self::valid(&name) || self.named(&name).is_some() {
                    return false;
                }
                self.groups[i].name = name;
            }
            Dissolve(id) => {
                let Some(i) = at(id) else { return false };
                let removed = self.groups.remove(i);
                self.loose.splice(..0, removed.rows);
            }
            Create(chat, name) => {
                if row(&chat).is_none_or(|r| r.pinned > 0)
                    || !Self::valid(&name)
                    || self.named(&name).is_some()
                {
                    return false;
                }
                let Some(id) = self.next.checked_add(1) else {
                    return false;
                };
                self.next = id;
                self.groups.push(Section {
                    id,
                    name,
                    folded: false,
                    rows: vec![],
                });
                return self.place(chat, Part::Section(id), None, rows);
            }
            Place(chat, to) => {
                let Some(src) = row(&chat) else { return false };
                if src.pinned > 0 || to == Part::Pinned {
                    return false;
                }
                if self.positions().of(src).0 == to {
                    return true;
                }
                return self.place(chat, to, None, rows);
            }
            Beside(chat, anchor) => {
                let (Some(src), Some(dst)) = (row(&chat), row(&anchor)) else {
                    return false;
                };
                if chat == anchor || (src.pinned > 0) != (dst.pinned > 0) {
                    return false;
                }
                let to = self.positions().of(dst).0;
                return self.place(chat, to, Some(&anchor), rows);
            }
        }
        true
    }

    fn place(&mut self, chat: String, to: Part, anchor: Option<&str>, rows: &[Row]) -> bool {
        let into_group = match to {
            Part::Section(id) => {
                let Some(i) = self.groups.iter().position(|g| g.id == id) else {
                    return false;
                };
                Some(i)
            }
            Part::Threads | Part::Pinned => None,
            _ => return false,
        };
        // Materialise the default order only on the first move and when
        // new rows arrive. A filtered view never discards the hidden rows.
        if into_group.is_none() {
            let positions = self.positions();
            let chats: Vec<_> = rows
                .iter()
                .filter(|r| Self::top(r) && positions.of(r).0 == to)
                .map(|r| r.chat.as_str())
                .collect();
            drop(positions);
            let order = if to == Part::Pinned {
                &mut self.pins
            } else {
                &mut self.loose
            };
            let live: BTreeSet<_> = chats.iter().copied().collect();
            order.retain(|s| live.contains(s.as_str()));
            let saved: BTreeSet<_> = order.iter().map(String::as_str).collect();
            let added: Vec<_> = chats
                .into_iter()
                .filter(|s| !saved.contains(s))
                .map(String::from)
                .collect();
            order.extend(added);
        }
        if to != Part::Pinned {
            for (i, group) in self.groups.iter_mut().enumerate() {
                if Some(i) != into_group {
                    group.rows.retain(|s| s != &chat);
                }
            }
        }
        let order = if let Some(i) = into_group {
            self.loose.retain(|s| s != &chat);
            self.groups[i].folded = false;
            &mut self.groups[i].rows
        } else if to == Part::Pinned {
            &mut self.pins
        } else {
            &mut self.loose
        };
        let target = anchor.and_then(|id| order.iter().position(|s| s == id));
        order.retain(|s| s != &chat);
        let at = target.unwrap_or(order.len()).min(order.len());
        order.insert(at, chat);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Entries, Keep, Line, More, Passing, Source};
    use super::*;

    fn row(id: &str) -> Row {
        Row {
            chat: id.into(),
            project: "/work/shop".into(),
            folder: "/work/shop".into(),
            ..Row::default()
        }
    }

    fn lines(rows: &[Row], keep: &Keep, passing: &Passing, here: Option<&str>) -> Vec<Line> {
        Source {
            rows: Entries(rows, &[]),
            told: &Default::default(),
            keep,
            passing,
            here,
            chosen: "",
            now: 0,
        }
        .draw()
        .upper
    }

    fn order(rows: &[Row], keep: &Keep) -> Vec<String> {
        lines(rows, keep, &Passing::default(), None)
            .into_iter()
            .filter_map(|line| match line {
                Line::Thread { at, .. } => Some(rows[at].chat.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn names_order_and_folds_survive_activity_restarts_pins_and_filters() {
        use Arrange::*;
        let mut rows = ["a", "b", "c", "d", "e", "child"].map(row);
        rows[1].project = "/work/site".into();
        rows[5].parent = Some("d".into());
        let mut keep = Keep::default();
        assert!(
            keep.sections
                .apply(Create("c".into(), "Shop".into()), &rows)
        );
        assert!(
            keep.sections
                .apply(Create("b".into(), "Site".into()), &rows)
        );
        assert!(
            keep.sections
                .apply(Place("d".into(), Part::Section(1)), &rows)
        );
        assert!(keep.sections.apply(Beside("a".into(), "e".into()), &rows));
        // The layout is dormant until the manual view is chosen.
        assert_eq!(order(&rows, &keep), ["a", "b", "c", "d", "child", "e"]);
        keep.shape.group = Group::Manual;
        rows[0].updated = 9999;
        assert_eq!(order(&rows, &keep), ["c", "d", "child", "b", "e", "a"]);
        assert!(keep.sections.apply(Order(2, 1), &rows));
        assert!(keep.sections.apply(Rename(2, "Site tasks".into()), &rows));
        assert!(keep.sections.apply(Fold(2, true), &rows));
        let mut keep: Keep = serde_json::from_slice(&serde_json::to_vec(&keep).unwrap()).unwrap();
        assert_eq!(keep.sections.named("Site tasks"), Some(2));
        assert_eq!(order(&rows, &keep), ["c", "d", "child", "e", "a"]);
        assert!(keep.sections.apply(Fold(2, false), &rows));
        rows[3].pinned = 1;
        assert_eq!(order(&rows, &keep), ["d", "child", "b", "c", "e", "a"]);
        rows[3].pinned = 0;
        assert_eq!(order(&rows, &keep), ["b", "c", "d", "child", "e", "a"]);
        keep.shape.list = crate::shape::List::Both;
        keep.only = Some("/work/shop".into());
        assert_eq!(order(&rows, &keep), ["c", "d", "child", "e", "a"]);
        keep.only = None;
        assert!(keep.sections.apply(Dissolve(1), &rows));
        assert_eq!(order(&rows, &keep), ["b", "c", "d", "child", "e", "a"]);
    }

    #[test]
    fn stale_targets_and_children_leave_every_section_untouched() {
        use Arrange::*;
        let mut rows = ["a", "b", "pin", "child"].map(row);
        rows[2].pinned = 1;
        rows[3].parent = Some("a".into());
        let mut groups = Sections::default();
        assert!(groups.apply(Create("b".into(), "Shop".into()), &rows));
        let before = groups.clone();
        for edit in [
            Create("a".into(), "Shop".into()),
            Create("a".into(), "bad\nname".into()),
            Rename(1, "x".repeat(81)),
            Place("a".into(), Part::Section(9)),
            Place("child".into(), Part::Section(1)),
            Place("pin".into(), Part::Section(1)),
            Beside("a".into(), "gone".into()),
            Beside("a".into(), "pin".into()),
            Dissolve(41),
        ] {
            assert!(!groups.apply(edit, &rows));
            assert_eq!(groups, before);
        }
    }

    #[test]
    fn each_custom_section_is_paged_and_the_current_thread_stays_visible() {
        let rows: Vec<_> = (0..51).map(|id| row(&format!("shop-{id}"))).collect();
        let mut keep = Keep::default();
        keep.shape.group = Group::Manual;
        let part = Part::Section(1);
        assert!(
            keep.sections
                .apply(Arrange::Create(rows[0].chat.clone(), "Shop".into()), &rows)
        );
        for r in &rows[1..] {
            assert!(
                keep.sections
                    .apply(Arrange::Place(r.chat.clone(), part), &rows)
            );
        }
        let mut passing = Passing::default();
        let first = lines(&rows, &keep, &passing, Some("shop-50"));
        assert!(
            first
                .iter()
                .any(|l| matches!(l, Line::Thread { at: 50, .. }))
        );
        assert!(
            first
                .iter()
                .any(|l| matches!(l,Line::More{of:More::Part(id),count:10,..} if *id==part))
        );
        passing.more(More::Part(part), &keep.shape);
        let next = lines(&rows, &keep, &passing, None);
        assert!(!next.iter().any(|l| matches!(l, Line::More { .. })));
        assert_eq!(
            next.iter()
                .filter(|l| matches!(l, Line::Thread { .. }))
                .count(),
            51
        );
    }
}
