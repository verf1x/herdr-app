//! The list of changed files and their diffs as rows with heights: what is
//! drawn, in which order, how tall. Nothing here draws.

use crate::notes::{Note, Spot};
use crate::words::{file_name, trouble};
use feed::code::{Lang, Open, Spans};
use feed::lang::book as tr;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use talk::{About, Changed, Changes, Diff, How, Mark, Scope};

/// A line of code.
pub fn line_height() -> f32 {
    feed::look::code_size() + 7.
}
pub const HEAD: f32 = 34.;
pub const NAME: f32 = 28.;
/// Over and under what a comment says, with the space to the next line.
pub const CARD: f32 = 22.;
/// The line over its words.
pub const ABOUT: f32 = 17.;
/// The tallest a picture stands.
const PICTURE: f32 = 420.;
/// Diffs after so many files begin folded, and those with so many changed lines.
const MANY: usize = 50;
const LONG: u32 = 800;

/// What the person looks at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum View {
    /// All that is not in the default branch yet.
    #[default]
    All,
    Work,
    /// One commit, and its title.
    Commit(String, String),
    /// No selected id while the list is loading.
    Turn {
        chat: String,
        id: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub scope: Scope,
    pub title: &'static str,
    pub files: Vec<Changed>,
}

/// A file in a section.
pub type Key = (Scope, String);

impl Section {
    pub fn key(&self, file: usize) -> Key {
        (self.scope.clone(), self.files[file].path.clone())
    }
}

/// The parts of a checkout with files in them. `commit`: the files of the chosen one.
pub fn sections(
    changes: &Changes,
    view: &View,
    commit: Option<&[Changed]>,
    tree: bool,
) -> Vec<Section> {
    let own = |base: &str| base.split_once('/').map(|b| b.1) == changes.branch.as_deref();
    let done = match changes.base.as_deref().is_some_and(own) {
        true => tr::COMMITTED_NOT_PUSHED.get(),
        false => tr::COMMITS_OF_BRANCH.get(),
    };
    let work = (Scope::Work, tr::NOT_COMMITTED.get(), &changes.work[..]);
    let all = match view {
        View::All => vec![work, (Scope::Branch, done, &changes.done[..])],
        View::Work => vec![work],
        View::Commit(id, _) => vec![(Scope::Commit(id.clone()), "", commit.unwrap_or_default())],
        View::Turn { chat, id: Some(id) } => vec![(
            Scope::Turn {
                chat: chat.clone(),
                id: id.clone(),
            },
            "",
            commit.unwrap_or_default(),
        )],
        View::Turn { id: None, .. } => vec![],
    };
    let all = all.into_iter().filter(|s| !s.2.is_empty());
    all.map(|(scope, title, files)| Section {
        scope,
        title,
        // Diffs in a row go in the order of the list.
        files: match tree {
            true => folders(files, |_| false)
                .into_iter()
                .filter_map(|n| Some(files[n.file?].clone()))
                .collect(),
            false => files.to_vec(),
        },
    })
    .collect()
}

/// A row of the list of files.
#[derive(Clone, Debug, PartialEq)]
pub struct Name {
    pub name: String,
    /// The folder beside it, or the whole path of a folder.
    pub about: String,
    pub depth: usize,
    /// None: a folder.
    pub file: Option<usize>,
    pub open: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Listed {
    Section(usize),
    Name(usize, Name),
}

/// Files as a tree: folders first, and one that holds only a folder shares its row.
fn folders(files: &[Changed], closed: impl Fn(&str) -> bool) -> Vec<Name> {
    #[derive(Default)]
    struct Folder<'a> {
        // By the name without regard to the case.
        folders: BTreeMap<(String, &'a str), Folder<'a>>,
        files: Vec<(usize, &'a str)>,
    }
    fn walk(
        at: &Folder,
        before: &str,
        depth: usize,
        closed: &dyn Fn(&str) -> bool,
        out: &mut Vec<Name>,
    ) {
        for ((_, name), mut folder) in &at.folders {
            let mut name = (*name).to_owned();
            while folder.files.is_empty()
                && folder.folders.len() == 1
                && let Some(((_, next), inner)) = folder.folders.first_key_value()
            {
                name = format!("{name}/{next}");
                folder = inner;
            }
            let path = format!("{before}{name}");
            let open = !closed(&path);
            out.push(Name {
                name,
                about: path.clone(),
                depth,
                file: None,
                open,
            });
            if open {
                walk(folder, &format!("{path}/"), depth + 1, closed, out);
            }
        }
        out.extend(at.files.iter().map(|(n, name)| Name {
            name: (*name).to_owned(),
            about: String::new(),
            depth,
            file: Some(*n),
            open: false,
        }));
    }
    let mut top = Folder::default();
    for (n, file) in files.iter().enumerate() {
        let mut at = &mut top;
        let mut parts = file.path.split('/').peekable();
        while let Some(part) = parts.next() {
            match parts.peek() {
                Some(_) => {
                    let key = (part.to_lowercase(), part);
                    at = at.folders.entry(key).or_default();
                }
                None => at.files.push((n, part)),
            }
        }
    }
    let mut out = vec![];
    walk(&top, "", 0, &closed, &mut out);
    out
}

/// The list of files, flat or as a tree. Parts are named only when there are two.
pub fn names(sections: &[Section], tree: bool, closed: &HashSet<(Scope, String)>) -> Vec<Listed> {
    let mut out = vec![];
    for (n, section) in sections.iter().enumerate() {
        if sections.len() > 1 {
            out.push(Listed::Section(n));
        }
        let rows = match tree {
            true => folders(&section.files, |path| {
                closed.contains(&(section.scope.clone(), path.to_owned()))
            }),
            false => {
                let flat = section.files.iter().enumerate().map(|(n, file)| {
                    let name = file_name(&file.path);
                    let about = file.path[..file.path.len() - name.len()].trim_end_matches('/');
                    Name {
                        name: name.to_owned(),
                        about: about.to_owned(),
                        depth: 0,
                        file: Some(n),
                        open: false,
                    }
                });
                flat.collect()
            }
        };
        out.extend(rows.into_iter().map(|r| Listed::Name(n, r)));
    }
    out
}

/// A diff ready to be drawn.
#[derive(Debug, Default, PartialEq)]
pub struct Shown {
    pub version: String,
    pub diff: Diff,
    /// Colours of the code, by the line.
    pub tones: Vec<Spans>,
    /// The longest line in bytes: most diffs need no look for where to break.
    longest: usize,
}

impl Shown {
    pub fn new(path: &str, version: String, diff: Diff) -> Self {
        let lang = Lang::of_file(path);
        // What the file before leaves open is no matter of the file after.
        let (mut old, mut new) = (Open::Nothing, Open::Nothing);
        let tones = diff.lines.iter().map(|line| {
            let mut spans = vec![];
            let Some(lang) = lang else { return spans };
            match line.mark {
                Mark::Gap => (old, new) = Default::default(),
                Mark::Removed => old = lang.line(&line.text, old, &mut spans),
                Mark::Added => new = lang.line(&line.text, new, &mut spans),
                Mark::Same => {
                    new = lang.line(&line.text, new, &mut spans);
                    old = new;
                }
            }
            spans
        });
        Self {
            tones: tones.collect(),
            longest: diff.lines.iter().map(|l| l.text.len()).max().unwrap_or(0),
            version,
            diff,
        }
    }

    pub fn is_binary(&self) -> bool {
        self.diff.about.contains(&About::NoText)
    }

    pub fn words(&self, line: usize) -> &[(u32, u32)] {
        let words = &self.diff.words;
        let at = words.binary_search_by_key(&(line as u32), |w| w.0);
        at.map_or(&[], |at| &words[at].1)
    }

    /// The first line that is new, for going to it.
    pub fn first_added(&self) -> Option<u32> {
        let mut lines = self.diff.lines.iter();
        lines.find(|l| l.mark == Mark::Added).and_then(|l| l.new)
    }
}

/// Where a line breaks to fit into so many letters: at a space where there is
/// one in its second half. The ends of the rows in bytes.
pub fn breaks(text: &str, cols: usize) -> Vec<usize> {
    let mut ends = vec![];
    let mut start = 0;
    // Fewer bytes than letters fit is the usual case.
    while text.len() - start > cols {
        let rest = &text[start..];
        let Some((full, _)) = rest.char_indices().nth(cols) else {
            break;
        };
        let half = rest.char_indices().nth(cols / 2).map_or(0, |c| c.0);
        let space = rest[..full].rfind(' ').filter(|at| *at > half);
        start += space.map_or(full, |at| at + 1);
        ends.push(start);
    }
    ends.push(text.len());
    ends
}

/// A file whose lines nobody reads one by one, or one of too many.
fn is_dull(file: &Changed, nth: usize) -> bool {
    const LOCKS: [&str; 9] = [
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lock",
        "Cargo.lock",
        "uv.lock",
        "poetry.lock",
        "go.sum",
        "composer.lock",
    ];
    const ENDS: [&str; 4] = [".min.js", ".min.css", ".map", ".svg"];
    LOCKS.contains(&file_name(&file.path))
        || ENDS.iter().any(|e| file.path.ends_with(e))
        || file.added + file.removed > LONG
        || nth >= MANY
}

pub fn is_folded(folds: &HashMap<Key, bool>, key: &Key, file: &Changed, nth: usize) -> bool {
    folds
        .get(key)
        .copied()
        .unwrap_or_else(|| is_dull(file, nth))
}

/// The file whose diff is open: the one that was picked, else the first.
pub fn chosen(sections: &[Section], active: Option<&Key>) -> Option<(usize, usize)> {
    let picked = active.and_then(|(scope, path)| {
        let section = sections.iter().position(|s| s.scope == *scope)?;
        let file = sections[section]
            .files
            .iter()
            .position(|f| f.path == *path)?;
        Some((section, file))
    });
    picked.or_else(|| sections.first().map(|_| (0, 0)))
}

/// Whether a changed file can be shown as a picture as it is now: the one of a
/// commit is not on the disk.
pub fn is_pictured(scope: &Scope, file: &Changed) -> bool {
    let here = matches!(scope, Scope::Work | Scope::Branch) && file.how != How::Deleted;
    here && talk::is_picture(&file.path) && !file.path.ends_with(".svg")
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Pad,
    Section(usize),
    /// The head of a file when all stand in a row.
    File {
        section: usize,
        file: usize,
        folded: bool,
        /// Comments that nobody sees while it is folded.
        notes: usize,
    },
    /// A line of the diff of this number in [`Items::diffs`].
    Line(usize, usize),
    Gap(usize, usize),
    Say(String, Option<String>),
    Picture(usize, usize),
    /// A comment by its number, and whether it names its lines.
    Note(usize, Spot, bool),
    /// The field where one is written.
    Field,
}

#[derive(Debug, Default)]
pub struct Items {
    pub all: Vec<(f32, What)>,
    pub diffs: Vec<(Key, Rc<Shown>)>,
    /// Whose the heads are.
    heads: HashMap<usize, Key>,
}

/// What tells a row from the others whatever is laid out around it: the diff,
/// and the line in it; None: the head.
pub type Told = (Key, Option<(Option<u32>, Option<u32>)>);

impl Items {
    pub fn told(&self, n: usize) -> Option<Told> {
        match self.all[n].1 {
            What::Line(diff, line) => {
                let (key, shown) = &self.diffs[diff];
                let line = &shown.diff.lines[line];
                Some((key.clone(), Some((line.old, line.new))))
            }
            What::File { .. } => Some((self.heads.get(&n)?.clone(), None)),
            _ => None,
        }
    }

    /// How much stands over it.
    pub fn above(&self, told: &Told) -> Option<f32> {
        let mut above = 0.;
        for (n, (high, what)) in self.all.iter().enumerate() {
            let is = match what {
                What::Line(diff, _) if self.diffs[*diff].0 != told.0 => false,
                What::Line(..) if told.1.is_none() => false,
                What::File { .. } if told.1.is_some() => false,
                _ => self.told(n).as_ref() == Some(told),
            };
            if is {
                return Some(above);
            }
            above += high;
        }
        None
    }
}

/// The comment that is being written.
pub struct Begun<'a> {
    pub key: &'a Key,
    pub note: &'a Note,
    pub high: f32,
}

pub struct Source<'a> {
    pub sections: &'a [Section],
    pub diffs: &'a HashMap<Key, Rc<Shown>>,
    pub folds: &'a HashMap<Key, bool>,
    /// All comments of the checkout.
    pub notes: &'a [Note],
    /// Every file in a row, else the open one.
    pub all: bool,
    pub active: Option<&'a Key>,
    pub begun: Option<Begun<'a>>,
    /// Why nothing more comes.
    pub error: Option<&'a talk::Trouble>,
    /// Letters in a line.
    pub cols: usize,
    /// The width there is for a picture, and its size once it is known.
    pub width: f32,
    pub picture: &'a dyn Fn(&Changed) -> Option<(f32, f32)>,
    /// How high the words of a comment stand.
    pub high: &'a dyn Fn(&str) -> f32,
}

impl Source<'_> {
    pub fn items(&self) -> Items {
        let mut out = Items::default();
        // One set for all diffs of a file: what the first of them has drawn the
        // next does not.
        let mut left: HashMap<&str, Vec<usize>> = HashMap::new();
        for (n, note) in self.notes.iter().enumerate() {
            left.entry(&note.path).or_default().push(n);
        }
        if !self.all {
            let Some((s, f)) = chosen(self.sections, self.active) else {
                return out;
            };
            out.all.push((4., What::Pad));
            let path = self.sections[s].files[f].path.as_str();
            let mut left = left.remove(path).unwrap_or_default();
            self.one(&mut out, s, f, &mut left, false);
            return out;
        }
        let mut nth = 0;
        for (s, section) in self.sections.iter().enumerate() {
            if self.sections.len() > 1 {
                out.all.push((HEAD, What::Section(s)));
            }
            for (f, file) in section.files.iter().enumerate() {
                let folded = is_folded(self.folds, &section.key(f), file, nth);
                nth += 1;
                let left = left.entry(&file.path).or_default();
                let head = What::File {
                    section: s,
                    file: f,
                    folded,
                    notes: left.len(),
                };
                out.heads.insert(out.all.len(), section.key(f));
                out.all.push((HEAD, head));
                if !folded {
                    let later = self.sections[s + 1..].iter();
                    let mut later = later.flat_map(|s| &s.files);
                    let again = later.any(|o| o.path == file.path);
                    self.one(&mut out, s, f, left, again);
                }
            }
        }
        out
    }

    /// One diff with its comments. `again`: the file has another one below.
    fn one(&self, out: &mut Items, s: usize, f: usize, left: &mut Vec<usize>, again: bool) {
        let (section, key) = (&self.sections[s], self.sections[s].key(f));
        let file = &section.files[f];
        let say = |words: String| (HEAD, What::Say(words, None));
        let Some(shown) = self.diffs.get(&key) else {
            let pending = match self.error {
                Some(why) => (HEAD, What::Say(trouble(why), crate::words::git_detail(why))),
                None => say(tr::LOADING.get().into()),
            };
            return out.all.push(pending);
        };
        if shown.is_binary() && is_pictured(&section.scope, file) {
            let high = match (self.picture)(file) {
                Some((w, h)) => PICTURE.min(h).min(h * self.width / w.max(1.)).round(),
                None => 160.,
            };
            return out.all.push((high + 24., What::Picture(s, f)));
        }
        let about: Vec<String> = shown.diff.about.iter().map(about).collect();
        if !about.is_empty() {
            let detail = shown.diff.about.iter().find_map(|note| match note {
                About::Failed(why) => crate::words::git_detail(why),
                _ => None,
            });
            out.all.push((HEAD, What::Say(about.join(" · "), detail)));
        } else if shown.diff.lines.is_empty() {
            let words = tr::CONTENTS_ARE_SAME.get();
            out.all.push(say(words.into()));
        }
        if shown.diff.lines.is_empty() {
            return;
        }
        let at = out.diffs.len();
        out.diffs.push((key.clone(), shown.clone()));
        let begun = self.begun.as_ref().filter(|b| *b.key == key);
        let field = |out: &mut Items| {
            let high = begun.map_or(0., |b| b.high);
            out.all.push((high + 10., What::Field));
        };
        let edited = |n: usize| {
            begun.is_some_and(|b| !b.note.id.is_empty() && b.note.id == self.notes[n].id)
        };
        let card = |out: &mut Items, n: usize, spot: Spot, named: bool| {
            if edited(n) {
                return field(out);
            }
            let note = &self.notes[n];
            let over = if note.about(spot, named).is_empty() {
                0.
            } else {
                ABOUT
            };
            out.all.push((
                (self.high)(&note.text) + over + CARD,
                What::Note(n, spot, named),
            ));
        };
        // Where each stands in this diff.
        let spots = left
            .iter()
            .map(|n| (*n, self.notes[*n].locate_in(&shown.diff.lines)));
        let mut spots: Vec<(usize, Option<Spot>)> = spots.collect();
        let new = begun.filter(|b| b.note.id.is_empty());
        let mut drawn = new.is_none();
        for (n, line) in shown.diff.lines.iter().enumerate() {
            if line.mark == Mark::Gap {
                out.all.push((line_height() + 6., What::Gap(at, n)));
                continue;
            }
            let rows = match shown.longest > self.cols {
                true => breaks(&line.text, self.cols).len(),
                false => 1,
            };
            out.all
                .push((line_height() * rows as f32, What::Line(at, n)));
            let is = |old: bool, last: u32| match old {
                true => line.mark == Mark::Removed && line.old == Some(last),
                false => line.new == Some(last),
            };
            spots.retain(|(n, spot)| match spot {
                Some(spot) if !spot.lost && is(self.notes[*n].old, spot.to) => {
                    card(out, *n, *spot, false);
                    left.retain(|l| l != n);
                    false
                }
                _ => true,
            });
            if new.is_some_and(|b| !drawn && is(b.note.old, b.note.to)) {
                field(out);
                drawn = true;
            }
        }
        // The line is gone, the words are not.
        if !drawn {
            field(out);
        }
        if shown.diff.cut {
            let words = tr::FIRST_3_000_LINES_ARE_SHOWN.get();
            out.all.push(say(words.into()));
        }
        // Outside of the diff a comment still has to be seen, and says where it belongs.
        if !again {
            let mut rest: Vec<(usize, Spot)> = spots
                .into_iter()
                .map(|(n, spot)| (n, spot.unwrap_or(self.notes[n].spot())))
                .collect();
            rest.sort_by_key(|r| r.1.from);
            for (n, spot) in rest {
                card(out, n, spot, true);
                left.retain(|l| *l != n);
            }
        }
    }
}

fn about(about: &About) -> String {
    match about {
        About::NoText => tr::THIS_ISNT_TEXT.get().into(),
        About::Big(size) => format!(
            "{} {} {}",
            tr::NEW_FILE.get(),
            size.div_ceil(1 << 20),
            tr::MB_SUCH_FILES_ARENT_SHOWN_HERE.get()
        ),
        About::Returns(on) => {
            let words = tr::LINE_ENDINGS_ARE_NOW.get();
            format!("{words} {}", if *on { "CRLF" } else { "LF" })
        }
        About::Runs(true) => tr::FILE_IS_NOW_EXECUTABLE.get().into(),
        About::Runs(false) => tr::FILE_IS_NO_LONGER_EXECUTABLE.get().into(),
        About::Failed(why) => trouble(why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, added: u32) -> Changed {
        Changed {
            path: path.into(),
            how: How::Changed,
            added,
            removed: 0,
            version: "1".into(),
        }
    }

    fn told(list: &[Listed]) -> Vec<String> {
        let one = |l: &Listed| match l {
            Listed::Section(n) => format!("# {n}"),
            Listed::Name(_, n) => {
                let mark = match (n.file, n.open) {
                    (Some(_), _) => "",
                    (None, true) => "v ",
                    (None, false) => "> ",
                };
                format!("{}{mark}{} {}", "  ".repeat(n.depth), n.name, n.about)
            }
        };
        list.iter().map(|l| one(l).trim_end().to_owned()).collect()
    }

    fn changes() -> Changes {
        Changes {
            branch: Some("fix".into()),
            base: Some("main".into()),
            work: vec![
                file("README.md", 1),
                file("crates/a/src/lib.rs", 1),
                file("crates/a/src/x/y.rs", 1),
                file("Web/app.ts", 1),
            ],
            done: vec![file("README.md", 2)],
            ..Changes::default()
        }
    }

    #[test]
    fn files_stand_in_a_list_or_in_a_tree() {
        let of = |view: &View, tree| sections(&changes(), view, None, tree);
        let flat = of(&View::All, false);
        assert_eq!(
            told(&names(&flat, false, &HashSet::new())),
            [
                "# 0",
                "README.md",
                "lib.rs crates/a/src",
                "y.rs crates/a/src/x",
                "app.ts Web",
                "# 1",
                "README.md"
            ]
        );
        let tree = of(&View::Work, true);
        let order: Vec<_> = tree[0].files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            order,
            [
                "crates/a/src/x/y.rs",
                "crates/a/src/lib.rs",
                "Web/app.ts",
                "README.md"
            ]
        );
        let closed = HashSet::from([(Scope::Work, "crates/a/src/x".to_owned())]);
        assert_eq!(
            told(&names(&tree, true, &closed)),
            [
                "v crates/a/src crates/a/src",
                "  > x crates/a/src/x",
                "  lib.rs",
                "v Web Web",
                "  app.ts",
                "README.md"
            ]
        );
        // On the default branch itself they are the ones not pushed.
        let own = Changes {
            branch: Some("main".into()),
            base: Some("origin/main".into()),
            ..changes()
        };
        assert_eq!(
            sections(&own, &View::All, None, false)[1].title,
            "Committed, not pushed"
        );
        let one = View::Commit("ab".into(), "x".into());
        assert_eq!(of(&one, false), []);
        let files = [file("b", 1)];
        let one = sections(&changes(), &one, Some(&files), false);
        assert_eq!(one[0].key(0), (Scope::Commit("ab".into()), "b".to_owned()));
    }

    #[test]
    fn a_long_line_breaks_at_a_space() {
        let of = |text: &str, cols| {
            let mut at = 0;
            let rows = breaks(text, cols).into_iter().map(|end| {
                let row = text[at..end].to_owned();
                at = end;
                row
            });
            rows.collect::<Vec<_>>()
        };
        assert_eq!(of("one two three", 20), ["one two three"]);
        assert_eq!(of("one two three", 9), ["one two ", "three"]);
        assert_eq!(of("a bbbbbbbbbbb", 6), ["a bbbb", "bbbbbb", "b"]);
        assert_eq!(of("слово слово", 7), ["слово ", "слово"]);
        assert_eq!(of("", 7), [""]);
    }

    fn shown(patch: &str) -> Rc<Shown> {
        Rc::new(Shown::new("a.rs", "1".into(), Diff::from_patch(patch)))
    }

    fn rows(items: &Items) -> Vec<String> {
        let one = |(high, what): &(f32, What)| match what {
            What::Pad => "pad".into(),
            What::Section(n) => format!("section {n}"),
            What::File {
                file,
                folded,
                notes,
                ..
            } => format!("file {file} {folded} {notes}"),
            What::Line(_, n) => format!("line {n} {}", high / line_height()),
            What::Gap(..) => "gap".into(),
            What::Say(words, _) => words.clone(),
            What::Picture(..) => format!("picture {high}"),
            What::Note(n, spot, named) => format!("note {n} {}-{} {named}", spot.from, spot.to),
            What::Field => format!("field {high}"),
        };
        items.all.iter().map(one).collect()
    }

    fn note(path: &str, line: u32, quote: &str, old: bool) -> Note {
        Note {
            id: format!("{path}{line}"),
            path: path.into(),
            from: line,
            to: line,
            quote: quote.into(),
            old,
            text: "x".into(),
            ..Note::default()
        }
    }

    #[test]
    fn comments_stand_under_their_lines_and_each_once() {
        let sections = sections(&changes(), &View::All, None, false);
        let readme = |scope| (scope, "README.md".to_owned());
        let diffs = HashMap::from([
            (
                readme(Scope::Work),
                shown("@@ -1,2 +1,2 @@\n one\n-two\n+three\n"),
            ),
            (readme(Scope::Branch), shown("@@ -8 +8 @@\n-x\n+eight\n")),
        ]);
        let notes = [
            note("README.md", 5, "one", false),
            note("README.md", 2, "two", true),
            note("README.md", 8, "eight", false),
            note("README.md", 40, "elsewhere", false),
        ];
        let begun = Note {
            id: String::new(),
            ..note("README.md", 2, "three", false)
        };
        let key = readme(Scope::Work);
        let folds = sections[0].files[1..].iter();
        let folds = folds
            .map(|f| ((Scope::Work, f.path.clone()), true))
            .collect();
        let source = |all, begun| Source {
            sections: &sections,
            diffs: &diffs,
            folds: &folds,
            notes: &notes,
            all,
            active: None,
            begun,
            error: None,
            cols: 4,
            width: 400.,
            picture: &|_| None,
            high: &|_| 20.,
        };
        let field = Begun {
            key: &key,
            note: &begun,
            high: 30.,
        };
        assert_eq!(
            rows(&source(true, Some(field)).items()),
            [
                "section 0",
                "file 0 false 4",
                "line 0 1",
                "note 0 1-1 false",
                "line 1 1",
                "note 1 2-2 false",
                "line 2 2",
                "field 40",
                "file 1 true 0",
                "file 2 true 0",
                "file 3 true 0",
                "section 1",
                "file 0 false 2",
                "gap",
                "line 1 1",
                "line 2 2",
                "note 2 8-8 false",
                "note 3 40-40 true"
            ]
        );
        // A line is found again whatever has come over it.
        let items = source(true, None).items();
        let line = items.told(4).unwrap();
        assert_eq!(line, (key.clone(), Some((Some(2), None))));
        assert_eq!(
            items.above(&line),
            Some(items.all[..4].iter().map(|r| r.0).sum())
        );
        let head = items.told(1).unwrap();
        assert_eq!(items.above(&head), Some(HEAD));
        // One that is changed turns into a field in its place.
        let field = Begun {
            key: &key,
            note: &notes[1],
            high: 30.,
        };
        let items = rows(&source(false, Some(field)).items());
        assert_eq!(
            items[..5],
            [
                "pad",
                "line 0 1",
                "note 0 1-1 false",
                "line 1 1",
                "field 40"
            ]
        );
        assert_eq!(items[6..], ["note 2 8-8 true", "note 3 40-40 true"]);
    }

    #[test]
    fn what_cannot_be_drawn_says_why_and_dull_files_begin_folded() {
        let mut files = vec![
            file("Cargo.lock", 1),
            file("a.min.js", 1),
            file("big.rs", 801),
        ];
        files.extend((0..50).map(|n| file(&format!("{n}.rs"), 1)));
        let none = HashMap::new();
        let folded = files
            .iter()
            .enumerate()
            .map(|(n, f)| is_folded(&none, &(Scope::Work, f.path.clone()), f, n));
        assert_eq!(folded.filter(|f| *f).count(), 6);
        let sections = [Section {
            scope: Scope::Work,
            title: "",
            files: vec![
                file("a.png", 0),
                file("b.bin", 0),
                file("c", 0),
                file("d", 0),
            ],
        }];
        let only = |about| Rc::new(Shown::new("", "1".into(), Diff::only(about)));
        let key = |path: &str| (Scope::Work, path.to_owned());
        let diffs = HashMap::from([
            (key("a.png"), only(About::NoText)),
            (key("b.bin"), only(About::NoText)),
            (key("c"), only(About::Big(5 << 20))),
        ]);
        let of = |active: &str| {
            let key = key(active);
            let source = Source {
                sections: &sections,
                diffs: &diffs,
                folds: &none,
                notes: &[],
                all: false,
                active: Some(&key),
                begun: None,
                error: None,
                cols: 80,
                width: 400.,
                picture: &|_| Some((800., 600.)),
                high: &|_| 20.,
            };
            rows(&source.items()).remove(1)
        };
        assert_eq!(of("a.png"), "picture 324");
        let mut picture = file("a.png", 0);
        assert!(is_pictured(&Scope::Branch, &picture));
        assert!(!is_pictured(&Scope::Commit("abc".into()), &picture));
        picture.how = How::Deleted;
        assert!(!is_pictured(&Scope::Work, &picture));
        assert!(!is_pictured(&Scope::Branch, &picture));
        assert!(!is_dull(&file("src/shop.rs", 800), 49));
        assert!(is_dull(&file("src/shop.rs", 800), 50));
        for path in [
            "public/shop.min.css",
            "shop.svg",
            "app.js.map",
            "Cargo.lock",
        ] {
            assert!(is_dull(&file(path, 1), 0), "{path}");
        }
        assert_eq!(of("b.bin"), "This isn't text");
        assert_eq!(of("c"), "A new file, 5 MB. Such files aren't shown here");
        assert_eq!(of("d"), "Loading…");
    }
}
