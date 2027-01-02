use serde::{Deserialize, Serialize};
use similar::TextDiff;

/// How many lines of a change are kept to be shown; the rest is only counted.
const LINES: usize = 600;

/// What became of one file in a step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edit {
    pub path: String,
    pub added: u32,
    pub removed: u32,
    pub lines: Vec<Line>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub mark: Mark,
    /// Its number in the old file and in the new one, where it is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<u32>,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    Same,
    Added,
    Removed,
    /// Lines between this and the one before are left out.
    Gap,
}

impl Edit {
    /// From the texts before and after, or the pieces of them an agent told.
    pub fn of(path: &str, old: &str, new: &str) -> Self {
        Self::from_patch(
            path,
            &TextDiff::from_lines(old, new)
                .unified_diff()
                .context_radius(2)
                .to_string(),
        )
    }

    /// From a unified diff of one file.
    pub fn from_patch(path: &str, patch: &str) -> Self {
        let mut edit = Self {
            path: path.to_owned(),
            added: 0,
            removed: 0,
            lines: vec![],
        };
        // Lines the header of the current hunk still promises: “--- x” inside is a removed “-- x”.
        let (mut old_left, mut new_left) = (0, 0);
        let (mut old, mut new) = (0, 0);
        for line in patch.lines() {
            if old_left == 0 && new_left == 0 {
                if let Some(((o, ol), (n, nl))) = hunk(line) {
                    if !edit.lines.is_empty() {
                        edit.push(Line {
                            mark: Mark::Gap,
                            old: None,
                            new: None,
                            text: String::new(),
                        });
                    }
                    (old, old_left, new, new_left) = (o, ol, n, nl);
                }
                continue;
            }
            let text = line.get(1..).unwrap_or("").to_owned();
            let row = match line.as_bytes().first() {
                Some(b'+') => {
                    edit.added += 1;
                    Line {
                        mark: Mark::Added,
                        old: None,
                        new: Some(new),
                        text,
                    }
                }
                Some(b'-') => {
                    edit.removed += 1;
                    Line {
                        mark: Mark::Removed,
                        old: Some(old),
                        new: None,
                        text,
                    }
                }
                Some(b'\\') => continue,
                _ => Line {
                    mark: Mark::Same,
                    old: Some(old),
                    new: Some(new),
                    text,
                },
            };
            if row.old.is_some() {
                (old, old_left) = (old + 1, u32::saturating_sub(old_left, 1));
            }
            if row.new.is_some() {
                (new, new_left) = (new + 1, u32::saturating_sub(new_left, 1));
            }
            edit.push(row);
        }
        edit
    }

    /// Another change of the same file.
    pub fn join(mut self, other: Self) -> Self {
        (self.added, self.removed) = (self.added + other.added, self.removed + other.removed);
        if !self.lines.is_empty() && !other.lines.is_empty() {
            self.push(Line {
                mark: Mark::Gap,
                old: None,
                new: None,
                text: String::new(),
            });
        }
        other.lines.into_iter().for_each(|l| self.push(l));
        self
    }

    fn push(&mut self, line: Line) {
        if self.lines.len() < LINES {
            self.lines.push(line);
        }
    }
}

/// `@@ -3,4 +3,5 @@`: where each side begins and how many lines it has.
fn hunk(line: &str) -> Option<((u32, u32), (u32, u32))> {
    let (old, new) = line
        .strip_prefix("@@ -")?
        .split_once(" @@")?
        .0
        .split_once(" +")?;
    let side = |s: &str| match s.split_once(',') {
        Some((at, len)) => Some((at.parse().ok()?, len.parse().ok()?)),
        None => Some((s.parse().ok()?, 1)),
    };
    Some((side(old)?, side(new)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(e: &Edit) -> String {
        let mark = |m| match m {
            Mark::Same => ' ',
            Mark::Added => '+',
            Mark::Removed => '-',
            Mark::Gap => '~',
        };
        let number = |n: Option<u32>| n.map_or("·".into(), |n| n.to_string());
        e.lines
            .iter()
            .map(|l| {
                format!(
                    "{}{}/{} {}\n",
                    mark(l.mark),
                    number(l.old),
                    number(l.new),
                    l.text
                )
            })
            .collect()
    }

    #[test]
    fn a_change_is_told_by_lines_with_their_numbers() {
        let old: String = (1..=12).map(|n| format!("{n}\n")).collect();
        let new = old.replace("2\n3\n", "2\nx\ny\n").replace("11\n", "");
        let e = Edit::of("a.rs", &old, &new);
        assert_eq!((e.added, e.removed), (2, 2));
        assert_eq!(
            told(&e),
            " 1/1 1\n 2/2 2\n-3/· 3\n+·/3 x\n+·/4 y\n 4/5 4\n 5/6 5\n~·/· \n 9/10 9\n 10/11 10\n-11/· 11\n 12/12 12\n"
        );
    }

    #[test]
    fn lines_that_look_like_a_patch_are_lines() {
        let e = Edit::of("a.sql", "-- old\n@@ -1 +1 @@\n", "++ new\n@@ -1 +1 @@\n");
        assert_eq!((e.added, e.removed), (1, 1));
        assert_eq!(told(&e), "-1/· -- old\n+·/1 ++ new\n 2/2 @@ -1 +1 @@\n");
    }

    #[test]
    fn a_new_file_and_one_without_an_end_of_line() {
        let e = Edit::of("a", "", "one\ntwo");
        assert_eq!(
            (e.added, e.removed, told(&e).as_str()),
            (2, 0, "+·/1 one\n+·/2 two\n")
        );
        assert_eq!(Edit::of("a", "same", "same").lines, []);
    }

    #[test]
    fn a_huge_change_is_counted_whole_and_kept_in_part() {
        let e = Edit::of("a", "", &"x\n".repeat(5_000)).join(Edit::of("a", "y\n", ""));
        assert_eq!((e.added, e.removed, e.lines.len()), (5_000, 1, LINES));
    }
}
