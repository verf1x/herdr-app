//! The projects a person works in: which are listed, in what order, and what
//! tells them apart. The rules are herdr-kit's.

use crate::desk::{Mark, mark};
use crate::words::name;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use talk::Time;
use talk::wire::{self, Row};

const DAY: Time = 86_400_000;
/// Where nobody has worked for so long is not in the list by itself.
const RECENT: Time = 14 * DAY;
/// How many colours projects have.
pub const HUES: usize = 8;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Project {
    pub path: String,
    pub name: String,
    /// The folder it is in, when another one has the same name.
    pub hint: Option<String>,
    pub pinned: bool,
    /// Threads of it are open.
    pub open: bool,
    /// What goes on in it, the most urgent first.
    pub marks: Vec<Mark>,
    pub threads: usize,
    pub at: Time,
}

/// Which projects are asked for.
#[derive(Clone, Copy, Debug, Default)]
pub struct Which {
    /// The pinned and the added ones alone, once there are any.
    pub mine: bool,
    /// And those with open threads, wherever: they have no other place.
    pub strays: bool,
}

/// The project of a thread.
pub fn of(row: &Row) -> &str {
    match row.project.is_empty() {
        true => &row.folder,
        false => &row.project,
    }
}

/// Pinned ones in their order, then those with something open, then by the day
/// of the last use and by name.
pub fn projects<'a>(
    rows: impl IntoIterator<Item = &'a Row>,
    told: &wire::Projects,
    now: Time,
    which: Which,
) -> Vec<Project> {
    let mut all: BTreeMap<&str, Project> = BTreeMap::new();
    let new = |path: &str| Project {
        path: path.to_owned(),
        name: name(path).to_owned(),
        ..Project::default()
    };
    for (path, at) in &told.used {
        let project = all.entry(path).or_insert_with(|| new(path));
        project.at = project.at.max(*at);
    }
    for row in rows {
        let path = of(row);
        let project = all.entry(path).or_insert_with(|| new(path));
        project.at = project.at.max(row.updated);
        project.open = true;
        project.threads += 1;
        project.marks.extend(mark(row));
    }
    for path in told.pinned.iter().chain(&told.added) {
        all.entry(path).or_insert_with(|| new(path));
    }
    let place = |list: &[String], path: &str| list.iter().position(|p| p == path);
    let mine = which.mine && !(told.pinned.is_empty() && told.added.is_empty());
    let gone = |path: &str| told.hidden.iter().any(|p| p == path);
    let listed = |p: &Project| {
        let stray = which.strays && p.open;
        if gone(&p.path) {
            return stray;
        }
        let own = p.pinned || place(&told.added, &p.path).is_some();
        own || match mine {
            true => stray,
            false => p.open || now.saturating_sub(p.at) < RECENT,
        }
    };
    let mut all: Vec<Project> = all.into_values().collect();
    for project in &mut all {
        project.pinned = place(&told.pinned, &project.path).is_some();
        project.marks.sort_by_key(|m| rank(*m));
    }
    all.retain(listed);
    all.sort_by_cached_key(|p| {
        let pinned = place(&told.pinned, &p.path).unwrap_or(usize::MAX);
        let added = place(&told.added, &p.path).filter(|_| mine);
        (
            gone(&p.path),
            pinned,
            added.unwrap_or(usize::MAX),
            !p.open,
            Reverse(p.at / DAY),
            p.name.to_lowercase(),
            p.path.clone(),
        )
    });
    let mut names: BTreeMap<String, usize> = BTreeMap::new();
    all.iter()
        .for_each(|p| *names.entry(p.name.clone()).or_default() += 1);
    for project in all.iter_mut().filter(|p| names[&p.name] > 1) {
        let above = std::path::Path::new(&project.path).parent();
        project.hint = above.and_then(|p| p.to_str()).map(|p| name(p).to_owned());
    }
    all
}

/// What wants the person comes first.
pub fn rank(mark: Mark) -> usize {
    match mark {
        Mark::Asks => 0,
        Mark::Failed => 1,
        Mark::Done => 2,
        Mark::Works => 3,
        Mark::Waits => 4,
    }
}

/// How many of each; `marks` in the order of [`rank`].
pub fn tally(marks: &[Mark]) -> Vec<(Mark, usize)> {
    let parts = marks.chunk_by(|a, b| a == b);
    parts.map(|p| (p[0], p.len())).collect()
}

/// Two letters and one of the colours.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Badge {
    pub text: String,
    pub hue: usize,
}

/// The same number for a project every time.
fn hue(path: &str) -> usize {
    let hash = name(path)
        .encode_utf16()
        .fold(0_u32, |n, c| n.wrapping_mul(31).wrapping_add(u32::from(c)));
    hash as usize % HUES
}

fn parts(path: &str) -> Vec<Vec<char>> {
    let words = name(path).split(|c: char| !c.is_alphanumeric());
    let words = words.filter(|w| !w.is_empty());
    words.map(|w| w.to_uppercase().chars().collect()).collect()
}

fn initials(path: &str) -> String {
    match &parts(path)[..] {
        [] => name(path).chars().take(2).collect(),
        [word] => word.iter().take(2).collect(),
        [first, second, ..] => [first[0], second[0]].iter().collect(),
    }
}

/// The person's `own` projects never share a colour while there are enough, and
/// two that start alike differ where their names do.
pub fn badges<'a>(own: &[String], rest: impl Iterator<Item = &'a str>) -> BTreeMap<String, Badge> {
    let mut all = BTreeMap::new();
    let mut taken = BTreeSet::new();
    let mut alike: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let own = own.iter().map(|p| (p.as_str(), true));
    for (path, own) in own.chain(rest.map(|p| (p, false))) {
        if all.contains_key(path) {
            continue;
        }
        let mut hue = hue(path);
        if own {
            while taken.contains(&hue) && taken.len() < HUES {
                hue = (hue + 1) % HUES;
            }
            taken.insert(hue);
        }
        let text = initials(path);
        alike.entry(text.clone()).or_default().push(path.to_owned());
        all.insert(path.to_owned(), Badge { text, hue });
    }
    for paths in alike.values().filter(|p| p.len() > 1) {
        let last = paths.iter().map(|p| parts(p).pop().unwrap_or_default());
        let last: Vec<Vec<char>> = last.collect();
        let at = |n: usize| {
            let texts = last.iter().map(|w| w.first().into_iter().chain(w.get(n)));
            texts.map(String::from_iter).collect::<Vec<String>>()
        };
        let differ = |texts: &Vec<String>| {
            let set: BTreeSet<&String> = texts.iter().collect();
            set.len() == texts.len()
        };
        let Some(texts) = (1..20).map(at).find(differ) else {
            continue;
        };
        if texts.iter().all(|x| !alike.contains_key(x)) {
            for (path, text) in paths.iter().zip(texts) {
                all.get_mut(path).expect("just put in").text = text;
            }
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use talk::Status;

    const NOW: Time = 1_798_000_000_000;

    fn row(chat: &str, project: &str, status: Status) -> Row {
        Row {
            chat: chat.into(),
            folder: format!("{project}/src"),
            project: project.into(),
            status,
            updated: NOW,
            ..Row::default()
        }
    }

    fn told(
        pinned: &[&str],
        added: &[&str],
        hidden: &[&str],
        used: &[(&str, Time)],
    ) -> wire::Projects {
        let all = |l: &[&str]| l.iter().map(|p| p.to_string()).collect();
        wire::Projects {
            pinned: all(pinned),
            added: all(added),
            hidden: all(hidden),
            used: used.iter().map(|u| (u.0.to_owned(), u.1)).collect(),
        }
    }

    fn names(all: &[Project]) -> String {
        let names = all.iter().map(|p| p.name.as_str());
        names.collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn the_pinned_come_first_then_what_is_open_then_the_recent() {
        let rows = [
            row("1", "/w/shop", Status::Working),
            row("2", "/w/shop", Status::Blocked),
        ];
        let used = [
            ("/w/lib", NOW),
            ("/w/atlas", NOW - DAY),
            ("/w/old", NOW - 30 * DAY),
            ("/w/zoo", NOW),
        ];
        let told = told(&["/w/pin", "/w/lib"], &[], &[], &used);
        let all = projects(&rows, &told, NOW, Which::default());
        assert_eq!(names(&all), "pin lib shop zoo atlas");
        assert_eq!((all[2].open, all[2].threads), (true, 2));
        assert_eq!(all[2].marks, [Mark::Asks, Mark::Works]);
        assert_eq!(tally(&all[2].marks), [(Mark::Asks, 1), (Mark::Works, 1)]);
    }

    #[test]
    fn the_fourteenth_day_drops_only_unlisted_idle_projects() {
        let edge = NOW - 14 * DAY;
        let told = told(
            &["/w/home"],
            &["/w/added"],
            &[],
            &[
                ("/w/home", edge),
                ("/w/added", edge),
                ("/w/last", edge + 1),
                ("/w/out", edge),
                ("/w/today", NOW),
                ("/w/also", NOW - 1),
            ],
        );
        let rows = [row("a", "/w/open", Status::Idle)];
        assert_eq!(
            names(&projects(&rows, &told, NOW, Which::default())),
            "home open also today added last"
        );
    }

    #[test]
    fn the_persons_own_list_keeps_its_order_and_leaves_the_rest_out() {
        let rows = [
            row("1", "/w/stray", Status::Working),
            row("2", "/w/b", Status::Idle),
        ];
        let own = ["/w/home", "/w/z", "/w/b"];
        let of = |mine, strays, hidden: &[&str]| {
            let own = own.iter().filter(|p| !hidden.contains(p)).copied();
            let own: Vec<&str> = own.collect();
            let told = told(&["/w/home"], &own, hidden, &[("/w/quiet", NOW)]);
            names(&projects(&rows, &told, NOW, Which { mine, strays }))
        };
        assert_eq!(of(true, false, &[]), "home z b");
        assert_eq!(of(true, true, &[]), "home z b stray");
        // Taken out it is gone wherever somebody works, but while its threads
        // have no other place it stands at the very end.
        assert_eq!(of(true, false, &["/w/z"]), "home b");
        assert_eq!(of(false, false, &["/w/stray", "/w/quiet"]), "home b z");
        assert_eq!(of(true, true, &["/w/stray"]), "home z b stray");
        assert_eq!(of(false, true, &["/w/stray", "/w/quiet"]), "home b z stray");
        let told = told(&[], &[], &[], &[("/w/quiet", NOW)]);
        let which = Which {
            mine: true,
            strays: false,
        };
        assert_eq!(names(&projects(&rows, &told, NOW, which)), "b stray quiet");
    }

    #[test]
    fn two_of_one_name_say_where_they_are() {
        let told = told(&["/a/x/shop", "/a/y/shop", "/a/site"], &[], &[], &[]);
        let all = projects(&[], &told, NOW, Which::default());
        let hints: Vec<_> = all.iter().map(|p| p.hint.as_deref()).collect();
        assert_eq!(hints, [Some("x"), Some("y"), None]);
    }

    #[test]
    fn letters_and_colours_tell_projects_apart() {
        let own = [
            "home",
            "app-products",
            "simple-posts",
            "blue-stage",
            "vector-kit",
            "app-notes-bot",
            "style-list",
        ];
        let own = own.map(|p| format!("/w/{p}"));
        let rest = ["/w/app-platform", "/w/app-studio"];
        let all = badges(&own, own.iter().map(String::as_str).chain(rest));
        let text = |p: &str| all[p].text.as_str();
        let texts: Vec<_> = own.iter().map(|p| text(p)).chain(rest.map(text)).collect();
        let wanted = ["HO", "PR", "SP", "BS", "VK", "AN", "SL", "PL", "AS"];
        assert_eq!(texts, wanted);
        let hues: BTreeSet<_> = own.iter().map(|p| all[p].hue).collect();
        assert_eq!(hues.len(), own.len());
        let same = badges(&[], ["/a/home", "/b/home"].into_iter());
        assert!(same.values().all(|b| b.text == "HO"));
        assert_eq!(hue("/x/shop"), hue("/y/shop"));
    }
}
