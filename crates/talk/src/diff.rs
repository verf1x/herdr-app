//! What changed in a checkout, as git tells it, ready to be drawn.

use crate::{Line, Mark, Time};
use serde::{Deserialize, Serialize};
use similar::{ChangeTag, TextDiff};

/// Lines of one file that are shown; the rest is only counted.
pub const LINES: usize = 3_000;
/// Letters of a line: a minified file is one of twenty megabytes.
const LETTERS: usize = 2_000;
/// So many lines may pair up one to one for their changed words to be marked.
const PAIRS: usize = 40;

/// The state of a checkout against its repository.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Changes {
    /// None: it is on a commit and not on a branch.
    pub branch: Option<String>,
    /// What the branch began from. None: it has no commits of its own.
    pub base: Option<String>,
    /// All checkouts of the repository, the main one first.
    pub trees: Vec<Tree>,
    /// Files that no commit has as they are now.
    pub work: Vec<Changed>,
    /// Files in the commits of the branch.
    pub done: Vec<Changed>,
    /// Those of the branch, else the latest. The newest first.
    pub commits: Vec<Commit>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tree {
    pub path: String,
    pub branch: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Commit {
    pub id: String,
    pub at: Time,
    pub title: String,
}

/// A changed file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Changed {
    pub path: String,
    pub how: How,
    pub added: u32,
    pub removed: u32,
    /// Another one with every change of the file: its diff is read anew then.
    pub version: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// Git does not know it yet.
    New,
    Added,
    Changed,
    Deleted,
    Conflict,
    /// The kind of the Git entry changed, for example a file became a symlink.
    TypeChanged,
}

impl How {
    pub fn is_new(self) -> bool {
        matches!(self, How::New | How::Added)
    }
}

/// Which two sides are compared.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// What no commit has.
    Work,
    /// The commits of the branch together.
    Branch,
    Commit(String),
    /// A snapshot captured independently of the visible history.
    Turn {
        chat: String,
        id: String,
    },
}

/// A diff that is asked for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wanted {
    pub path: String,
    /// Git does not know the file.
    pub new: bool,
    /// Comes back with the answer.
    pub version: String,
}

/// Why nothing could be read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trouble {
    /// The folder is outside of git.
    NoRepository,
    /// The folder is not there.
    Gone,
    /// Git is held by something: which command, and for how many seconds.
    Slow(String, u64),
    Says(String),
}

/// The change of one file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Diff {
    /// The text of a gap is the function it is in. Tabs are spaces already.
    pub lines: Vec<Line>,
    /// Changed words, in bytes of the line of this number.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<(u32, Vec<(u32, u32)>)>,
    /// There are more lines than these.
    #[serde(default, skip_serializing_if = "crate::item::is_false")]
    pub cut: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub about: Vec<About>,
}

/// What the lines themselves do not tell.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum About {
    NoText,
    /// A new file of so many bytes: nobody reads it here.
    Big(u64),
    /// All lines end this way now: with `\r\n`, or without.
    Returns(bool),
    /// It became a program, or is one no more.
    Runs(bool),
    Failed(Trouble),
}

impl Diff {
    pub fn only(about: About) -> Self {
        Self {
            about: vec![about],
            ..Self::default()
        }
    }

    /// From what `git diff` says of one file.
    pub fn from_patch(patch: &str) -> Self {
        let mut diff = Self::default();
        let head = patch.lines().take_while(|l| !l.starts_with("@@"));
        for line in head {
            if line.starts_with("Binary files ") {
                diff.about.push(About::NoText);
            } else if let Some(mode) = line.strip_prefix("new mode ") {
                diff.about.push(About::Runs(mode.ends_with("755")));
            }
        }
        diff.about.extend(returns(patch).map(About::Returns));
        // Lines that the head of the hunk still promises.
        let (mut olds, mut news) = (0, 0);
        let (mut old, mut new) = (0, 0);
        let (mut minus, mut plus) = (vec![], vec![]);
        for line in patch.lines() {
            if olds == 0 && news == 0 {
                let Some(((o, ol), (n, nl), name)) = hunk(line) else {
                    continue;
                };
                diff.flush(&mut minus, &mut plus);
                (old, olds, new, news) = (o, ol, n, nl);
                if diff.is_full() {
                    return diff;
                }
                if !diff.lines.is_empty() || o > 1 {
                    diff.lines.push(Line {
                        mark: Mark::Gap,
                        old: None,
                        new: None,
                        text: untab(name),
                    });
                }
                continue;
            }
            let text = || untab(&crate::clip(line.get(1..).unwrap_or(""), LETTERS));
            match line.as_bytes().first() {
                Some(b'\\') => continue,
                Some(b'-') => {
                    if !plus.is_empty() {
                        diff.flush(&mut minus, &mut plus);
                    }
                    minus.push((old, text()));
                    (old, olds) = (old + 1, olds - 1);
                }
                Some(b'+') => {
                    plus.push((new, text()));
                    (new, news) = (new + 1, u32::saturating_sub(news, 1));
                }
                _ => {
                    diff.flush(&mut minus, &mut plus);
                    if diff.is_full() {
                        return diff;
                    }
                    diff.lines.push(Line {
                        mark: Mark::Same,
                        old: Some(old),
                        new: Some(new),
                        text: text(),
                    });
                    (old, olds) = (old + 1, u32::saturating_sub(olds, 1));
                    (new, news) = (new + 1, u32::saturating_sub(news, 1));
                }
            }
            if minus.len() + plus.len() + diff.lines.len() > LINES {
                diff.flush(&mut minus, &mut plus);
                diff.is_full();
                return diff;
            }
        }
        diff.flush(&mut minus, &mut plus);
        diff
    }

    fn is_full(&mut self) -> bool {
        self.cut |= self.lines.len() >= LINES;
        if self.cut {
            self.lines.truncate(LINES);
            self.words.retain(|w| (w.0 as usize) < LINES);
        }
        self.cut
    }

    /// Words are marked only where lines pair up one to one; else they are noise.
    fn flush(&mut self, minus: &mut Vec<(u32, String)>, plus: &mut Vec<(u32, String)>) {
        let first = self.lines.len();
        if minus.len() == plus.len() && minus.len() <= PAIRS {
            let (mut olds, mut news) = (vec![], vec![]);
            for (n, (a, b)) in minus.iter().zip(&*plus).enumerate() {
                let (old, new) = words(&a.1, &b.1);
                let at = |n: usize| (first + n) as u32;
                olds.extend(Some((at(n), old)).filter(|w| !w.1.is_empty()));
                news.extend(Some((at(minus.len() + n), new)).filter(|w| !w.1.is_empty()));
            }
            self.words.extend(olds.into_iter().chain(news));
        }
        self.lines.extend(minus.drain(..).map(|(n, text)| Line {
            mark: Mark::Removed,
            old: Some(n),
            new: None,
            text,
        }));
        self.lines.extend(plus.drain(..).map(|(n, text)| Line {
            mark: Mark::Added,
            old: None,
            new: Some(n),
            text,
        }));
    }
}

type Side = (u32, u32);

/// `@@ -3,4 +3,5 @@ fn main`: where each side begins, how many lines it has and what it is in.
fn hunk(line: &str) -> Option<(Side, Side, &str)> {
    let (sides, name) = line.strip_prefix("@@ -")?.split_once(" @@")?;
    let (old, new) = sides.split_once(" +")?;
    let side = |s: &str| match s.split_once(',') {
        Some((at, len)) => Some((at.parse().ok()?, len.parse().ok()?)),
        None => Some((s.parse().ok()?, 1)),
    };
    Some((side(old)?, side(new)?, name.trim()))
}

/// Changed words of two lines in bytes, none when they have little in common.
fn words(a: &str, b: &str) -> (Vec<Side>, Vec<Side>) {
    if a.len() + b.len() > 2_000 {
        return Default::default();
    }
    let diff = TextDiff::from_words(a, b);
    if diff.ratio() < 0.4 {
        return Default::default();
    }
    let (mut old, mut new) = (vec![], vec![]);
    let (mut x, mut y) = (0, 0);
    let put = |all: &mut Vec<Side>, at: u32, len: u32| match all.last_mut() {
        Some(last) if last.1 == at => last.1 += len,
        _ => all.push((at, at + len)),
    };
    for change in diff.iter_all_changes() {
        let len = change.value().len() as u32;
        match change.tag() {
            ChangeTag::Equal => (x, y) = (x + len, y + len),
            ChangeTag::Delete => {
                put(&mut old, x, len);
                x += len;
            }
            ChangeTag::Insert => {
                put(&mut new, y, len);
                y += len;
            }
        }
    }
    (old, new)
}

/// When every changed line got another end: the same text goes and comes then.
fn returns(patch: &str) -> Option<bool> {
    let of = |sign: char| {
        let lines = patch.split('\n').skip_while(|l| !l.starts_with("@@"));
        let mut lines = lines.filter(|l| l.starts_with(sign)).peekable();
        lines.peek()?;
        let (mut all, mut any) = (true, false);
        lines.for_each(|l| match l.ends_with('\r') {
            true => any = true,
            false => all = false,
        });
        Some((all, any))
    };
    match (of('-')?, of('+')?) {
        ((_, false), (true, _)) => Some(true),
        ((true, _), (_, false)) => Some(false),
        _ => None,
    }
}

/// Every tab filled up to the next stop of four; the end of a line that git leaves is taken off.
fn untab(line: &str) -> String {
    let line = line.strip_suffix('\r').unwrap_or(line);
    if !line.contains('\t') {
        return line.to_owned();
    }
    let mut out = String::with_capacity(line.len() + 16);
    let mut at = 0;
    for c in line.chars() {
        let wide = if c == '\t' { 4 - at % 4 } else { 1 };
        match c {
            '\t' => out.extend(std::iter::repeat_n(' ', wide)),
            c => out.push(c),
        }
        at += wide;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(diff: &Diff) -> Vec<String> {
        let number = |n: Option<u32>| n.map_or("·".into(), |n| n.to_string());
        let line = |l: &Line| {
            let mark = match l.mark {
                Mark::Same => ' ',
                Mark::Added => '+',
                Mark::Removed => '-',
                Mark::Gap => return format!("~{}", l.text),
            };
            format!("{mark}{}/{} {}", number(l.old), number(l.new), l.text)
        };
        diff.lines.iter().map(line).collect()
    }

    #[test]
    fn a_patch_becomes_lines_with_changed_words() {
        let patch = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n\
            @@ -3,3 +3,4 @@ fn main() {\n one\n-\tlet a = two;\n+\tlet a = three;\n+-- x\n four\n\
            @@ -20 +21 @@\n-x\n\\ No newline at end of file\n+y\n";
        let diff = Diff::from_patch(patch);
        assert_eq!(
            told(&diff),
            [
                "~fn main() {",
                " 3/3 one",
                "-4/·     let a = two;",
                "+·/4     let a = three;",
                "+·/5 -- x",
                " 5/6 four",
                "~",
                "-20/· x",
                "+·/21 y"
            ]
        );
        // One line became two: nothing pairs up. The last pair has no word in common.
        assert_eq!(diff.words, []);
        let patch = "@@ -1 +1 @@\n-let a = two;\n+let a = three;\n";
        let diff = Diff::from_patch(patch);
        assert_eq!(diff.words, [(0, vec![(8, 12)]), (1, vec![(8, 14)])]);
        assert_eq!(told(&diff).len(), 2);
    }

    #[test]
    fn many_lines_or_long_ones_get_no_marks_and_are_cut() {
        let side = |sign: char, n: usize, word: &str| -> String {
            let line = |k: usize| format!("{sign}let name{k} = {word} + one;\n");
            (0..n).map(line).collect()
        };
        let of = |n: usize| {
            let (a, b) = (side('-', n, "two"), side('+', n, "three"));
            Diff::from_patch(&format!("@@ -1,{n} +1,{n} @@\n{a}{b}"))
        };
        assert_eq!((of(40).words.len(), of(41).words.len()), (80, 0));
        assert_eq!(words("one", "two"), (vec![], vec![]));
        let line = |word, n| format!("{} {word}", "я".repeat(n));
        assert!(!words(&line("a", 499), &line("b", 499)).0.is_empty());
        assert_eq!(words(&line("a", 500), &line("b", 499)), (vec![], vec![]));
        let diff = of(5_000);
        assert_eq!((diff.lines.len(), diff.cut), (LINES, true));
        let long = format!("@@ -0,0 +1 @@\n+{}\n", "я".repeat(3_000));
        assert_eq!(
            Diff::from_patch(&long).lines[0].text.chars().count(),
            LETTERS + 1
        );
    }

    #[test]
    fn what_the_lines_do_not_tell_is_told() {
        let of = |patch: &str| Diff::from_patch(patch).about;
        let ends = "@@ -1,2 +1,2 @@\n-a\n-b\n+a\r\n+b\r\n";
        assert_eq!(of(ends), [About::Returns(true)]);
        assert_eq!(of("@@ -1 +1 @@\n-a\r\n+a\n"), [About::Returns(false)]);
        assert_eq!(of("@@ -1,2 +1,2 @@\n-a\n-b\n+a\r\n+c\n"), []);
        let mode = "diff --git a/x b/x\nold mode 100644\nnew mode 100755\n";
        assert_eq!(of(mode), [About::Runs(true)]);
        let binary = "diff --git a/x b/x\nindex 1..2 100644\nBinary files a/x and b/x differ\n";
        assert_eq!(of(binary), [About::NoText]);
    }
}
