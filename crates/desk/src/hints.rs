//! What the field offers while the person writes: the agent's commands on `/`,
//! files of the folder on `@`. Which, from where and in what order; the field
//! draws it. The rules are herdr-kit's.

use crate::commands::{Action, Options};
use std::ops::Range;
use std::rc::Rc;
use talk::Command;

/// Rows of one list.
pub(crate) const MOST: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Command,
}

/// What the word before the cursor asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    pub kind: Kind,
    pub prefix: char,
    pub words: String,
    /// The sign and the letters after it.
    pub range: Range<usize>,
    /// Nothing stands before it in the message.
    pub first: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hint {
    pub name: String,
    pub about: String,
    pub sign: char,
    pub action: Option<Action>,
    pub(crate) delegate: Option<crate::composer::delegate::Pick>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ready,
    /// The first time in this folder.
    Waits,
    /// The agent could not tell.
    Fell,
}

/// An open list.
#[derive(Clone, Debug)]
pub struct List {
    pub wanted: Wanted,
    pub rows: Rc<[Hint]>,
    source: Option<Source>,
    pub at: usize,
    moved: bool,
    pub state: State,
}

#[derive(Clone, Debug)]
struct Source {
    options: Options,
    russian: bool,
    commands: Option<Rc<[Command]>>,
}

impl List {
    /// `was`: the list before this letter. In the same place its rows stay
    /// until there are new ones, so that nothing blinks.
    pub fn new(wanted: Wanted, was: Option<List>) -> Self {
        let same =
            |l: &List| l.wanted.kind == wanted.kind && l.wanted.range.start == wanted.range.start;
        let (rows, state) = match was.filter(same) {
            Some(was) => (was.rows, was.state),
            None => (Default::default(), State::Ready),
        };
        Self {
            wanted,
            rows,
            at: 0,
            moved: false,
            source: None,
            state,
        }
    }

    /// The window can receive many updates while the person browses the
    /// same catalogue. Reuse its ranked rows until the inputs change.
    pub fn show_commands(&mut self, known: Option<Option<&Rc<[Command]>>>, options: Options) {
        let state = match known {
            None => State::Waits,
            Some(None) => State::Fell,
            Some(Some(_)) => State::Ready,
        };
        let russian = feed::lang::is_russian();
        let commands = known.flatten();
        let same = self.source.as_ref().is_some_and(|s| {
            s.options == options
                && s.russian == russian
                && match (&s.commands, commands) {
                    (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                    (None, None) => true,
                    _ => false,
                }
        });
        if !same {
            self.put(offered(
                commands.map_or(&[], |c| c.as_ref()),
                &self.wanted,
                options,
            ));
            self.source = Some(Source {
                options,
                russian,
                commands: commands.cloned(),
            });
        }
        self.state = state;
    }

    pub fn put(&mut self, rows: Vec<Hint>) {
        // An exact match from a late catalogue can displace a prefix.
        // Follow a deliberate arrow selection by name and prefix.
        self.at = self
            .rows
            .get(self.at)
            .filter(|_| self.moved)
            .and_then(|chosen| {
                rows.iter().position(|row| {
                    row.name == chosen.name
                        && row.sign == chosen.sign
                        && row.delegate == chosen.delegate
                })
            })
            .unwrap_or(0);
        (self.state, self.rows) = (State::Ready, rows.into());
    }

    /// There is something to choose: the arrows and Enter belong to the list.
    pub fn is_open(&self) -> bool {
        !self.rows.is_empty()
    }

    pub fn is_seen(&self) -> bool {
        self.state != State::Ready || !self.rows.is_empty()
    }

    pub fn step(&mut self, by: isize) {
        let count = self.rows.len() as isize;
        if count > 0 {
            self.moved = true;
            self.at = (self.at as isize + by).rem_euclid(count) as usize;
        }
    }

    /// What takes the place of the letters, when `rest` stands after them.
    pub fn text(&self, row: usize, rest: &str) -> Option<String> {
        let Hint { name, sign, .. } = self.rows.get(row)?;
        let apart = |c: char| c.is_whitespace() || ",.;:!?)]»”\"".contains(c);
        let space = if rest.starts_with(apart) { "" } else { " " };
        Some(format!("{sign}{name}{space}"))
    }
}

/// `mark`: what the agent calls a command with.
pub fn wanted(text: &str, cursor: usize, mark: char) -> Option<Wanted> {
    let head = text.get(..cursor)?;
    let word = head.rfind(char::is_whitespace);
    let word = word.map_or(0, |at| {
        at + head[at..].chars().next().map_or(0, char::len_utf8)
    });
    let mut before = None;
    for (at, sign) in head[word..].char_indices() {
        let opens = before.is_none_or(|c| "([{«“„\"'".contains(c));
        before = Some(sign);
        let start = word + at;
        let words = &head[start + sign.len_utf8()..];
        if !opens || !matches!(sign, '/' | '$' | '@') || !is_name(words) {
            continue;
        }
        let kind = match sign {
            '@' => Kind::File,
            // A path is no command, and a price is none either.
            _ if words.contains('/') || sign == '$' && mark != '$' => return None,
            _ => Kind::Command,
        };
        return Some(Wanted {
            kind,
            prefix: sign,
            words: words.to_owned(),
            range: start..cursor,
            first: sign != '$' && head[..start].trim().is_empty(),
        });
    }
    None
}

/// The beginning of a name: a sign inside belongs to a path at most.
fn is_name(words: &str) -> bool {
    let plain = words.split(['/', '.']).next().unwrap_or("");
    !words.contains('@') && !plain.contains('$')
}

/// Keep the prefix as part of the key. Codex may have a $compact skill
/// beside /compact. Never turn a skill or an agent's own command into a local action.
pub fn offered(all: &[Command], wanted: &Wanted, options: Options) -> Vec<Hint> {
    let words = wanted.words.to_lowercase();
    let mut hits = vec![];
    let mut seen = std::collections::HashSet::new();
    if wanted.first {
        for (name, about, action) in options.actions() {
            if let Some(place) = rank(name, &words) {
                seen.insert(('/', name));
                hits.push((
                    place,
                    Hint {
                        name: name.into(),
                        about: about.into(),
                        sign: '/',
                        action: Some(action),
                        delegate: None,
                    },
                ));
            }
        }
    }
    for c in all {
        if c.name.is_empty() || c.first && !wanted.first || c.name == "compact" && !options.compact
        {
            continue;
        }
        let sign = if options.dollar && !c.first { '$' } else { '/' };
        if let Some(place) = rank(&c.name.to_lowercase(), &words)
            && seen.insert((sign, c.name.as_str()))
        {
            hits.push((
                place,
                Hint {
                    name: c.name.clone(),
                    about: c.about.lines().next().unwrap_or("").into(),
                    sign,
                    action: None,
                    delegate: None,
                },
            ));
        }
    }
    hits.sort_by_key(|h| h.0);
    hits.into_iter().map(|(_, hint)| hint).collect()
}

/// Names that start with the letters, then those with a word that does, then the rest that have them.
fn rank(name: &str, words: &str) -> Option<u8> {
    let mut parts = name.split(['-', ':', '_', ' ']);
    match () {
        _ if name == words => Some(0),
        _ if name.starts_with(words) => Some(1),
        _ if parts.any(|p| p.starts_with(words)) => Some(2),
        _ if name.contains(words) => Some(3),
        _ => None,
    }
}

pub fn files(found: &[String]) -> Vec<Hint> {
    let hint = |path: &String| Hint {
        name: path.clone(),
        sign: '@',
        action: None,
        about: String::new(),
        delegate: None,
    };
    let mut seen = std::collections::HashSet::new();
    found
        .iter()
        .filter(|path| seen.insert(*path))
        .take(MOST)
        .map(hint)
        .collect()
}

/// Where a text of `min` letters and more came in at once, in the new text.
pub fn pasted(was: &str, now: &str, min: usize) -> Option<Range<usize>> {
    // A replacement may be long enough even if the buffer shrank.
    if now.len() < min {
        return None;
    }
    let same = |(a, b): &((usize, char), char)| a.1 == *b;
    let start: usize = now
        .char_indices()
        .zip(was.chars())
        .take_while(same)
        .map(|((_, c), _)| c.len_utf8())
        .sum();
    let end: usize = now[start..]
        .chars()
        .rev()
        .zip(was[start..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let range = start..now.len() - end;
    (now[range.clone()].chars().count() >= min).then_some(range)
}

/// The way back through what the person said, with the arrows.
#[derive(Debug, Default)]
pub struct Recall {
    /// How far back, and the words that were put into the field.
    at: Option<(usize, String)>,
}

impl Recall {
    /// The arrows bring messages: the field is empty or holds one as it was said.
    pub fn is_on(&self, field: &str) -> bool {
        match &self.at {
            Some((_, words)) => words == field,
            None => field.is_empty(),
        }
    }

    pub fn changed(&mut self, field: &str) {
        self.at.take_if(|(_, words)| words != field);
    }

    /// `said`: the last one first. None: there is nothing further that way.
    pub fn step(&mut self, back: bool, said: &[&str]) -> Option<String> {
        let next = match (&self.at, back) {
            (None, true) => Some(0),
            (None, false) => return None,
            (Some((n, _)), true) => Some(n + 1),
            (Some((n, _)), false) => n.checked_sub(1),
        };
        let words = match next {
            Some(n) => (*said.get(n)?).to_owned(),
            None => String::new(),
        };
        self.at = next.map(|n| (n, words.clone()));
        Some(words)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asks(text: &str, mark: char) -> Option<(Kind, String, usize, bool)> {
        let w = wanted(text, text.len(), mark)?;
        assert_eq!(w.range.end, text.len());
        Some((w.kind, w.words, w.range.start, w.first))
    }

    fn command(name: &str, first: bool) -> Command {
        Command {
            name: name.into(),
            about: "One\nTwo".into(),
            first,
        }
    }

    #[test]
    fn a_sign_at_the_start_of_a_word_asks_for_a_list() {
        use Kind::*;
        let some = |kind, words: &str, start, first| Some((kind, words.to_owned(), start, first));
        assert_eq!(asks("/rev", '/'), some(Command, "rev", 0, true));
        assert_eq!(asks("fix /rev", '/'), some(Command, "rev", 4, false));
        assert_eq!(asks("skill /a, yes? /", '/'), some(Command, "", 15, false));
        for (text, is) in [
            ("one\n/", true),
            ("(/", true),
            ("«/", true),
            ("и/", false),
            ("1/", false),
            ("http:/", false),
            ("/usr/bin", false),
            ("cost $5", false),
            ("a@b.com", false),
        ] {
            assert_eq!(asks(text, '/').is_some(), is, "{text}");
        }
        assert_eq!(asks("do $rev", '$'), some(Command, "rev", 3, false));
        assert_eq!(asks("do /rev", '$'), some(Command, "rev", 3, false));
        assert_eq!(asks("see @src/ap", '/'), some(File, "src/ap", 4, false));
        // What stands after the cursor is no part of it.
        let middle = wanted("see @src/ap and", 11, '/').unwrap();
        assert_eq!((middle.words.as_str(), middle.range), ("src/ap", 4..11));
    }

    #[test]
    fn streaming_updates_reuse_the_ranked_list_until_the_agent_or_options_change() {
        let all: Rc<[Command]> = (0..1000)
            .map(|i| command(&format!("shop-{i}"), false))
            .collect();
        let mut list = List::new(wanted("/", 1, '/').unwrap(), None);
        let options = Options::default();
        list.show_commands(Some(Some(&all)), options);
        let rows = list.rows.clone();
        list.step(-1);
        for _ in 0..100 {
            list.show_commands(Some(Some(&all)), options);
            assert!(Rc::ptr_eq(&rows, &list.rows));
        }
        list.show_commands(
            Some(Some(&all)),
            Options {
                compact: true,
                ..options
            },
        );
        assert!(!Rc::ptr_eq(&rows, &list.rows));
        assert_eq!(list.rows[list.at].name, "shop-999");
        list.show_commands(None, options);
        assert!(list.rows.iter().all(|h| h.action.is_some()));
        assert_eq!(list.state, State::Waits);
        list.show_commands(Some(None), options);
        assert_eq!(list.state, State::Fell);
    }

    #[test]
    fn commands_stand_by_how_well_they_match() {
        let offered = |all: &[Command], w: &Wanted| offered(all, w, Options::default());
        let all = ["code-review", "review", "preview", "x"].map(|n| command(n, false));
        let names = |all: &[Command], text: &str| -> Vec<String> {
            let hints = offered(all, &wanted(text, text.len(), '/').unwrap());
            hints.into_iter().map(|h| h.name).collect()
        };
        assert_eq!(names(&all, "/REV"), ["review", "code-review", "preview"]);
        // Its own commands work only at the start.
        let all = [command("clear", true), command("review", false)];
        let names_at_start = names(&all, " /");
        assert_eq!(names_at_start.iter().filter(|n| *n == "clear").count(), 1);
        assert!(names_at_start.contains(&"review".to_owned()));
        assert_eq!(names(&all, "do /"), ["review"]);
        assert_eq!(
            offered(&all, &wanted("/review", 7, '/').unwrap())[0].about,
            "One"
        );
        let many: Vec<_> = (0..60).map(|n| command(&format!("c{n}"), false)).collect();
        assert_eq!(names(&many, "do /c").len(), 60);
    }

    #[test]
    fn a_list_goes_around_and_keeps_its_rows_until_new_ones_come() {
        let of = |text: &str, was| List::new(wanted(text, text.len(), '/').unwrap(), was);
        let mut list = of("@a", None);
        assert!(!list.is_seen());
        list.put(files(&["a.rs".into(), "b/a.rs".into()]));
        list.step(-1);
        assert_eq!(list.at, 1);
        list.step(1);
        assert_eq!(list.at, 0);
        assert_eq!(list.text(1, "").as_deref(), Some("@b/a.rs "));
        assert_eq!(list.text(0, ", and").as_deref(), Some("@a.rs"));
        assert_eq!(list.text(0, "x").as_deref(), Some("@a.rs "));
        assert_eq!(list.text(2, ""), None);
        let more = of("@a.", Some(list.clone()));
        assert!(more.is_open());
        // Another word is another list.
        assert!(!of("@a @b", Some(list.clone())).is_seen());
        assert!(!of("/a", Some(list)).is_seen());
        let mut commands = List::new(wanted("$r", 2, '$').unwrap(), None);
        commands.put(vec![Hint {
            name: "review".into(),
            sign: '$',
            action: None,
            about: String::new(),
            delegate: None,
        }]);
        assert_eq!(commands.text(0, "").as_deref(), Some("$review "));
    }

    #[test]
    fn a_long_paste_is_told_from_typing() {
        assert_eq!(pasted("ab", "axxxb", 3), Some(1..4));
        assert_eq!(pasted("", "xxx", 3), Some(0..3));
        assert_eq!(pasted("aa", "aaaaa", 3), Some(2..5));
        assert_eq!(pasted("a", "ab", 3), None);
        assert_eq!(pasted("яю", "яжжжю", 3), Some(2..8));
        // Three bytes are not three letters.
        assert_eq!(pasted("", "яя", 3), None);
        // In the place of what was chosen.
        assert_eq!(pasted("one two", "one xxxxxxxxxx", 5), Some(4..14));
        assert_eq!(pasted("old stock", "xxx", 3), Some(0..3));
    }

    #[test]
    fn arrows_bring_back_what_was_said() {
        let said = ["third", "second", "first"];
        let mut recall = Recall::default();
        assert!(recall.is_on("") && !recall.is_on("x"));
        assert_eq!(recall.step(false, &said), None);
        assert_eq!(recall.step(true, &said).as_deref(), Some("third"));
        assert!(recall.is_on("third"));
        assert_eq!(recall.step(true, &said).as_deref(), Some("second"));
        assert_eq!(recall.step(true, &said).as_deref(), Some("first"));
        assert_eq!(recall.step(true, &said), None);
        assert_eq!(recall.step(false, &said).as_deref(), Some("second"));
        assert_eq!(recall.step(false, &said).as_deref(), Some("third"));
        assert_eq!(recall.step(false, &said).as_deref(), Some(""));
        assert!(recall.is_on(""));
        // After an edit the arrows move the cursor.
        recall.step(true, &said);
        recall.changed("third, but");
        assert!(!recall.is_on("third, but"));
        recall.changed("");
        assert_eq!(recall.step(true, &said).as_deref(), Some("third"));
    }
}
