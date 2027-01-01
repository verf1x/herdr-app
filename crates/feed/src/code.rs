//! Colours of code, a line at a time. A line is read once from its beginning
//! with what the line before left open, so a piece of a file of any length is
//! painted without the rest of it, within the frame that shows it. It knows
//! words, not grammar: enough to read code by, at no cost.

use std::ops::Range;
use std::sync::LazyLock;

/// What a part of a line is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
    /// A word of the language.
    Word,
    /// Quoted text.
    Text,
    Number,
    Note,
    /// A type.
    Kind,
    /// What is called.
    Call,
    /// A name with a value: of a property, an attribute, a tag, a variable.
    Name,
    Added,
    Removed,
}

/// What a line leaves open for the next one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Open {
    #[default]
    Nothing,
    /// A comment, and how many are inside each other.
    Note(u8),
    /// A text, by the number of its quotes in the language.
    Text(u8),
    /// A raw string of Rust with so many hashes.
    Raw(u8),
    /// A tag of a page.
    Tag,
    /// A script or a style inside a page.
    Inside(Inside),
    /// Code in a Markdown text.
    Fence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Inside {
    Script,
    ScriptNote,
    Style,
    StyleNote,
}

pub type Spans = Vec<(Range<usize>, Tone)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Code,
    /// `name: value` or `name = value` a line.
    Pairs,
    Json,
    Css,
    Page,
    Markdown,
    Diff,
}

/// A quote, whether it goes over lines and whether `\` keeps the next sign.
struct Quote(&'static str, bool, bool);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Lang(u8);

struct About {
    /// Names after a fence and ends of files.
    names: &'static str,
    way: Way,
    /// What begins a comment to the end of the line.
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    quotes: &'static [Quote],
    /// Apart by spaces.
    words: &'static str,
}

impl About {
    fn name(&self) -> &'static str {
        self.names.split_whitespace().next().unwrap_or("")
    }
}

const C_NOTES: Option<(&str, &str)> = Some(("/*", "*/"));
const TWO: &[Quote] = &[Quote("\"", false, true), Quote("'", false, true)];
const PLAIN: About = About {
    names: "",
    way: Way::Code,
    line: &["//"],
    block: C_NOTES,
    quotes: TWO,
    words: "",
};

const LANGS: &[About] = &[
    About {
        names: "js javascript ts typescript tsx jsx mjs cjs mts cts",
        quotes: &[
            Quote("\"", false, true),
            Quote("'", false, true),
            Quote("`", true, true),
        ],
        words: "abstract any as asserts async await boolean break case catch class const continue \
            debugger declare default delete do else enum export extends false finally for from \
            function get if implements import in infer instanceof interface is keyof let \
            namespace never new null number of override private protected public readonly return \
            satisfies set static string super switch this throw true try type typeof undefined \
            unknown using var void while with yield",
        ..PLAIN
    },
    About {
        names: "rs rust",
        quotes: &[Quote("\"", true, true)],
        words: "Self as async await bool box break char const continue crate dyn else enum extern \
            f32 f64 false fn for i128 i16 i32 i64 i8 if impl in isize let loop match mod move \
            mut pub ref return self static str struct super trait true type u128 u16 u32 u64 u8 \
            union unsafe use usize where while",
        ..PLAIN
    },
    About {
        names: "go golang",
        quotes: &[
            Quote("\"", false, true),
            Quote("'", false, true),
            Quote("`", true, false),
        ],
        words: "any bool break byte case chan const continue default defer else error fallthrough \
            false float64 for func go goto if import int int64 interface iota map nil package \
            range return rune select string struct switch true type uint uint64 var",
        ..PLAIN
    },
    About {
        names: "py python pyi starlark bzl",
        line: &["#"],
        block: None,
        quotes: &[
            Quote("\"\"\"", true, true),
            Quote("'''", true, true),
            Quote("\"", false, true),
            Quote("'", false, true),
        ],
        words: "False None True and as assert async await break case class continue def del elif \
            else except finally for from global if import in is lambda match nonlocal not or \
            pass raise return self try while with yield",
        ..PLAIN
    },
    About {
        names: "c h cpp cc cxx hpp hh m mm c++ objc glsl wgsl metal cu",
        words: "alignas auto bool break case catch char class const constexpr continue default \
            delete do double else enum explicit extern false final float fn for friend goto if \
            inline int let long namespace new noexcept nullptr operator override private \
            protected public register return short signed sizeof static struct switch template \
            this throw true try typedef typename union unsigned using var virtual void volatile \
            while",
        ..PLAIN
    },
    About {
        names: "java groovy gradle",
        words: "abstract assert boolean break byte case catch char class continue def default do \
            double else enum extends false final finally float for if implements import \
            instanceof int interface long native new null package permits private protected \
            public record return sealed short static super switch synchronized this throw throws \
            true try var void volatile while yield",
        ..PLAIN
    },
    About {
        names: "cs csharp c# razor",
        words: "abstract as async await base bool break byte case catch char class const continue \
            decimal default delegate do double else enum event explicit false finally float for \
            foreach get if in init int interface internal is lock long namespace new null object \
            operator out override params partial private protected public readonly record ref \
            required return sealed set static string struct switch this throw true try typeof \
            using var virtual void when where while yield",
        ..PLAIN
    },
    About {
        names: "kt kotlin kts swift scala dart zig proto graphql gql sol prisma",
        line: &["//", "#"],
        quotes: &[
            Quote("\"\"\"", true, true),
            Quote("\"", false, true),
            Quote("'", false, true),
        ],
        words: "abstract as async await break case catch class comptime const continue data def \
            default defer do else enum export extends extension false final fn for fragment fun \
            func guard if implements import in init input interface internal is late lazy let \
            match message model mutating mutation new nil null object open optional orelse \
            override package private protocol pub public query repeated required return rpc \
            sealed self service static struct super suspend switch syntax this throw throws \
            trait true try type union val var void when where while with yield",
        ..PLAIN
    },
    About {
        names: "php",
        line: &["//", "#"],
        words: "abstract array as break case catch class const continue default do echo else elseif \
            enum extends false final finally fn for foreach function global if implements \
            include instanceof interface match namespace new null private protected public \
            readonly require return self static switch this throw trait true try use var while \
            yield",
        ..PLAIN
    },
    About {
        names: "rb ruby ex exs elixir cr gemfile rake jl julia r perl pl",
        line: &["#"],
        block: None,
        words: "alias and begin break case class cond def defmodule defp do else elsif end ensure \
            false fn for function if import in module my next nil not or private raise require \
            rescue return self struct sub super then true undef unless until use when while with \
            yield",
        ..PLAIN
    },
    About {
        names: "sh bash zsh shell fish console shellscript ps1 powershell dockerfile docker makefile \
            make mk",
        line: &["#"],
        block: None,
        quotes: &[Quote("\"", true, true), Quote("'", true, false)],
        words: "ADD ARG CMD COPY ENTRYPOINT ENV EXPOSE FROM HEALTHCHECK RUN USER VOLUME WORKDIR \
            break case continue declare do done elif else end esac exit export fi for function \
            if in local param readonly return select set shift source then trap unset until \
            while",
        ..PLAIN
    },
    About {
        names: "sql psql mysql sqlite plsql",
        line: &["--"],
        quotes: &[Quote("'", true, false), Quote("\"", false, false)],
        words: "add all alter and as asc begin between bigint boolean by cascade case check column \
            commit constraint create cross default delete desc distinct drop else end exists \
            false foreign from full group having if in index inner insert integer into is join \
            json jsonb key left like limit not null numeric offset on or order outer over \
            partition primary references returning right rollback select set table text then \
            timestamp timestamptz true union unique update using uuid values varchar view when \
            where with",
        ..PLAIN
    },
    About {
        names: "lua hs haskell elm nix",
        line: &["--", "#"],
        block: None,
        words: "and as case class data do else elseif end false for forall function goto if import \
            in inherit instance let local module newtype nil not null of or rec repeat return \
            then true type until where while with",
        ..PLAIN
    },
    About {
        names: "json jsonc json5 jsonl ndjson webmanifest",
        way: Way::Json,
        words: "false null true",
        ..PLAIN
    },
    About {
        names: "yaml yml toml ini conf cfg env properties editorconfig gitconfig tf hcl lock",
        way: Way::Pairs,
        line: &["#", ";"],
        block: None,
        quotes: &[
            Quote("\"\"\"", true, true),
            Quote("'''", true, false),
            Quote("\"", false, true),
            Quote("'", false, false),
        ],
        words: "false no null off on true yes",
    },
    About {
        names: "css scss less sass",
        way: Way::Css,
        line: &[],
        ..PLAIN
    },
    About {
        names: "html htm xml vue svelte svg astro plist xaml csproj xhtml rss",
        way: Way::Page,
        line: &[],
        block: Some(("<!--", "-->")),
        ..PLAIN
    },
    About {
        names: "md markdown mdx",
        way: Way::Markdown,
        line: &[],
        block: None,
        ..PLAIN
    },
    About {
        names: "diff patch",
        way: Way::Diff,
        line: &[],
        block: None,
        ..PLAIN
    },
];

/// The words of each language in alphabetical order.
static WORDS: LazyLock<Vec<Vec<&str>>> = LazyLock::new(|| {
    let all = LANGS.iter().map(|about| {
        let mut words: Vec<&str> = about.words.split_whitespace().collect();
        words.sort_unstable();
        words
    });
    all.collect()
});

/// Kit code.js measures a single line in UTF-16 units. Most lines need no count.
const PLAIN_FROM: usize = 2_000;

impl Lang {
    /// By the word after a fence.
    pub fn of(name: &str) -> Option<Self> {
        let name = name
            .split([' ', ',', '{', ':'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let name = name.trim_start_matches('.');
        let at = LANGS
            .iter()
            .position(|l| l.names.split_whitespace().any(|n| n == name))?;
        Some(Self(at as u8))
    }

    /// By the name of a file.
    pub fn of_file(path: &str) -> Option<Self> {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let end = name.rsplit_once('.').map_or(name, |(_, end)| end);
        Self::of(end).or_else(|| Self::of(name.split('.').next().unwrap_or(name)))
    }

    fn about(self) -> &'static About {
        &LANGS[self.0 as usize]
    }

    /// Adds the painted parts of a line in their order. `open`: what the line
    /// before left open. Gives what this one leaves open.
    pub fn line(self, line: &str, open: Open, out: &mut Spans) -> Open {
        if line.len() >= PLAIN_FROM
            && (line.len() >= 3 * PLAIN_FROM
                || line.is_ascii()
                || line.encode_utf16().nth(PLAIN_FROM - 1).is_some())
        {
            return open;
        }
        let about = self.about();
        let mut pen = Pen {
            about,
            words: &WORDS[self.0 as usize],
            line,
            at: 0,
            out,
        };
        match about.way {
            Way::Code => pen.code(open, line.len()),
            Way::Json => pen.json(open),
            Way::Pairs => pen.pairs(open),
            Way::Css => pen.css(open == Open::Note(1)),
            Way::Page => pen.page(open),
            Way::Markdown => pen.markdown(open),
            Way::Diff => pen.diff(),
        }
    }

    /// The painted parts of some lines, by their bytes in the text, and what they leave open.
    pub fn text(self, text: &str, mut open: Open) -> (Spans, Open) {
        let (mut all, mut some, mut at) = (vec![], vec![], 0);
        for line in text.split('\n') {
            open = self.line(line, open, &mut some);
            // The chat keeps lines containing double-width glyphs plain. Still
            // scan comments and strings that might continue on the next line.
            if !line.is_ascii()
                && line
                    .chars()
                    .any(|c| unicode_width::UnicodeWidthChar::width(c) == Some(2))
            {
                some.clear();
            } else {
                all.extend(some.drain(..).map(|(r, t)| (r.start + at..r.end + at, t)));
            }
            at += line.len() + 1;
        }
        (all, open)
    }
}

struct Pen<'a> {
    about: &'static About,
    words: &'static [&'static str],
    line: &'a str,
    at: usize,
    out: &'a mut Spans,
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

impl Pen<'_> {
    fn rest(&self) -> &str {
        &self.line[self.at..]
    }

    fn byte(&self, at: usize) -> u8 {
        self.line.as_bytes().get(at).copied().unwrap_or(0)
    }

    fn put(&mut self, from: usize, to: usize, tone: Tone) {
        if from < to {
            self.out.push((from..to, tone));
        }
        self.at = to;
    }

    /// To the end of what is open, or of the line. Whether it ended.
    fn until(&mut self, from: usize, end: &str, escapes: bool, to: usize, tone: Tone) -> bool {
        let bytes = self.line.as_bytes();
        while self.at < to {
            if escapes && bytes[self.at] == b'\\' {
                self.at = (self.at + 2).min(to);
            } else if bytes[self.at..to].starts_with(end.as_bytes()) {
                self.put(from, self.at + end.len(), tone);
                return true;
            } else {
                self.at += 1;
            }
        }
        // A sign of two bytes may stand after the slash.
        while !self.line.is_char_boundary(self.at) {
            self.at += 1;
        }
        self.put(from, self.at, tone);
        false
    }

    fn note(&mut self, from: usize, mut deep: u8, to: usize) -> Open {
        let (begin, end) = self.about.block.unwrap_or(("/*", "*/"));
        let nests = self.about.name() == "rs";
        while self.at < to {
            if self.rest().starts_with(end) {
                self.at += end.len();
                deep -= 1;
                if deep == 0 {
                    self.put(from, self.at, Tone::Note);
                    return Open::Nothing;
                }
            } else if nests && self.rest().starts_with(begin) {
                self.at += begin.len();
                deep = deep.saturating_add(1);
            } else {
                self.at += 1;
                while !self.line.is_char_boundary(self.at) {
                    self.at += 1;
                }
            }
        }
        self.put(from, to, Tone::Note);
        Open::Note(deep)
    }

    /// A quoted text that begins here.
    fn quoted(&mut self, to: usize) -> Option<Open> {
        let quotes = self.about.quotes;
        let n = quotes.iter().position(|q| self.rest().starts_with(q.0))?;
        let from = self.at;
        self.at += quotes[n].0.len();
        Some(self.text(from, n, to))
    }

    /// The rest of a text of a kind of quotes.
    fn text(&mut self, from: usize, kind: usize, to: usize) -> Open {
        let Quote(quote, lines, escapes) = self.about.quotes[kind];
        if quote == "`" && escapes {
            return self.template(from, kind, to);
        }
        let ended = self.until(from, quote, escapes, to, Tone::Text);
        match ended || !lines || to < self.line.len() {
            true => Open::Nothing,
            false => Open::Text(kind as u8),
        }
    }

    /// `a ${b} c`: what is in the braces is code.
    fn template(&mut self, mut from: usize, kind: usize, to: usize) -> Open {
        while self.at < to {
            match self.byte(self.at) {
                b'\\' => self.at = (self.at + 2).min(to),
                b'`' => {
                    self.put(from, self.at + 1, Tone::Text);
                    return Open::Nothing;
                }
                b'$' if self.byte(self.at + 1) == b'{' => {
                    let begin = self.at + 2;
                    let mut deep = 1;
                    let end = self.line[begin..to].bytes().position(|b| {
                        deep += (b == b'{') as i32 - (b == b'}') as i32;
                        deep == 0
                    });
                    let Some(end) = end else {
                        self.at = begin;
                        continue;
                    };
                    self.put(from, begin, Tone::Text);
                    self.code(Open::Nothing, begin + end);
                    (from, self.at) = (begin + end, begin + end + 1);
                }
                _ => self.at += 1,
            }
        }
        while !self.line.is_char_boundary(self.at) {
            self.at += 1;
        }
        self.put(from, self.at, Tone::Text);
        Open::Text(kind as u8)
    }

    fn raw(&mut self, from: usize, hashes: u8) -> Open {
        let end = format!("\"{}", "#".repeat(hashes as usize));
        match self.until(from, &end, false, self.line.len(), Tone::Text) {
            true => Open::Nothing,
            false => Open::Raw(hashes),
        }
    }

    fn begins_note(&self) -> bool {
        let before = self.at.checked_sub(1).map(|at| self.byte(at));
        self.about.line.iter().any(|mark| {
            self.rest().starts_with(mark)
                && match *mark {
                    // The two slashes of an address, a `$#` or `a#b` of a shell.
                    "//" => before != Some(b':'),
                    "#" | ";" => before.is_none_or(|b| b.is_ascii_whitespace()),
                    _ => true,
                }
        })
    }

    fn number(&mut self) -> bool {
        let from = self.at;
        let is_number = self.byte(from).is_ascii_digit()
            && from.checked_sub(1).is_none_or(|b| !is_word(self.byte(b)));
        if !is_number {
            return false;
        }
        let mut to = from + 1;
        while is_word(self.byte(to))
            || self.byte(to) == b'.' && self.byte(to + 1).is_ascii_digit()
            || matches!(self.byte(to), b'+' | b'-')
                && matches!(self.byte(to - 1), b'e' | b'E')
                && !self.line[from..to].starts_with("0x")
        {
            to += 1;
        }
        self.put(from, to, Tone::Number);
        true
    }

    /// The word that begins here, and where it ends.
    fn word(&self) -> usize {
        let bytes = self.line.as_bytes();
        let more = bytes[self.at..].iter().take_while(|b| is_word(**b)).count();
        self.at + more
    }

    fn code(&mut self, open: Open, to: usize) -> Open {
        let open = match open {
            Open::Note(deep) => self.note(self.at, deep.max(1), to),
            Open::Text(kind) if (kind as usize) < self.about.quotes.len() => {
                self.text(self.at, kind as usize, to)
            }
            Open::Raw(hashes) => self.raw(self.at, hashes),
            _ => Open::Nothing,
        };
        if open != Open::Nothing {
            return open;
        }
        let name = self.about.name();
        let (rust, script, shell) = (name == "rs", name == "js", name == "sh");
        let sql = name == "sql";
        // The last sign that is no space: what may stand after it.
        let mut before = b'\n';
        while self.at < to {
            let (from, b) = (self.at, self.byte(self.at));
            if b == b' ' || b == b'\t' {
                self.at += 1;
                continue;
            }
            if self.begins_note() {
                self.put(from, to, Tone::Note);
                break;
            }
            if let Some((begin, _)) = self.about.block
                && self.rest().starts_with(begin)
            {
                self.at += begin.len();
                let open = self.note(from, 1, to);
                if open != Open::Nothing {
                    return open;
                }
                continue;
            }
            if rust && b == b'r' && matches!(self.byte(from + 1), b'"' | b'#') {
                let hashes = self.line[from + 1..]
                    .bytes()
                    .take_while(|b| *b == b'#')
                    .count();
                if self.byte(from + 1 + hashes) == b'"' {
                    self.at = from + 2 + hashes;
                    let open = self.raw(from, hashes as u8);
                    if open != Open::Nothing {
                        return open;
                    }
                    before = b'"';
                    continue;
                }
            }
            if rust && b == b'\'' {
                // A sign or a lifetime.
                let mut signs = self.line[from + 1..].char_indices();
                let end = match signs.next() {
                    Some((_, '\\')) => {
                        let rest = self.line.get(from + 3..).unwrap_or("");
                        rest.find('\'').map(|e| from + e + 4)
                    }
                    _ => signs.next().filter(|s| s.1 == '\'').map(|s| from + s.0 + 2),
                };
                self.at += 1;
                match end {
                    Some(end) => self.put(from, end, Tone::Text),
                    None => {
                        let end = self.word();
                        self.put(from, end, Tone::Kind);
                    }
                }
                before = b'\'';
                continue;
            }
            if let Some(open) = self.quoted(to) {
                if open != Open::Nothing {
                    return open;
                }
                before = b'"';
                continue;
            }
            if script && b == b'/' && self.regex(before, to) {
                before = b'"';
                continue;
            }
            if self.number() {
                before = b'0';
                continue;
            }
            if is_word(b) && b != b'$' || b == b'$' && script {
                let end = self.word().min(to);
                let word = &self.line[from..end];
                let next = self.line[end..to].trim_start().bytes().next().unwrap_or(0);
                let is_ours = |word: &str| self.words.binary_search(&word).is_ok();
                let of_the_language = match sql {
                    true => is_ours(&word.to_ascii_lowercase()),
                    // `a.type` is a name.
                    false => is_ours(word) && (before != b'.' || self.byte(from - 1) != b'.'),
                };
                let is_macro = rust && next == b'!' && self.byte(end) == b'!';
                let tone =
                    if of_the_language && !(shell && before != b'\n' && !after_command(before)) {
                        Some(Tone::Word)
                    } else if script && before == b'<'
                        || script && before == b'/' && self.line[..from].ends_with("</")
                    {
                        Some(Tone::Name)
                    } else if next == b'(' && !shell || is_macro {
                        Some(Tone::Call)
                    } else if is_kind(word) && !shell && !sql {
                        Some(Tone::Kind)
                    } else {
                        None
                    };
                match tone {
                    Some(tone) => self.put(from, end, tone),
                    None => self.at = end,
                }
                before = b'a';
                // What goes on after `return` begins anew.
                if of_the_language && script {
                    before = b'(';
                }
                continue;
            }
            if b == b'$' {
                let brace = self.byte(from + 1) == b'{';
                self.at += 1 + brace as usize;
                let end = self.word().max(self.at);
                self.put(from, (end + brace as usize).min(to), Tone::Name);
                before = b'a';
                continue;
            }
            if b == b'@' && is_word(self.byte(from + 1)) || rust && self.rest().starts_with("#[") {
                self.at += 1;
                let end = match b {
                    b'#' => self.line[from..to].rfind(']').map_or(to, |e| from + e + 1),
                    _ => self.word(),
                };
                self.put(from, end, Tone::Name);
                before = b'\n';
                continue;
            }
            before = b;
            self.at += 1;
        }
        self.at = to;
        Open::Nothing
    }

    /// A pattern of JavaScript, where a division cannot stand.
    fn regex(&mut self, before: u8, to: usize) -> bool {
        if !b"\n(,=:[!&|?{};+".contains(&before) || self.byte(self.at + 1) == b'/' {
            return false;
        }
        let (from, mut at, mut set) = (self.at, self.at + 1, false);
        while at < to {
            match self.byte(at) {
                b'\\' => at += 1,
                b'[' => set = true,
                b']' => set = false,
                b'/' if !set => {
                    self.at = at + 1;
                    let end = self.word().min(to);
                    self.put(from, end, Tone::Text);
                    return true;
                }
                _ => {}
            }
            at += 1;
        }
        false
    }

    fn json(&mut self, mut open: Open) -> Open {
        if let Open::Note(deep) = open {
            open = self.note(0, deep, self.line.len());
        }
        while self.at < self.line.len() && open == Open::Nothing {
            let from = self.at;
            if self.begins_note() {
                self.put(from, self.line.len(), Tone::Note);
            } else if self.rest().starts_with("/*") {
                self.at += 2;
                open = self.note(from, 1, self.line.len());
            } else if self.quoted(self.line.len()).is_some() {
                if self.rest().trim_start().starts_with(':')
                    && let Some(last) = self.out.last_mut()
                {
                    last.1 = Tone::Name;
                }
            } else if !self.number() {
                self.value();
            }
        }
        open
    }

    /// A word of the language, or whatever stands here.
    fn value(&mut self) {
        let (from, end) = (self.at, self.word());
        if from == end {
            self.at += 1;
            return;
        }
        let word = self.line[from..end].to_ascii_lowercase();
        let is_ours = self.words.binary_search(&&*word).is_ok()
            && !matches!(self.byte(end), b'-' | b'.' | b'/')
            && from
                .checked_sub(1)
                .is_none_or(|b| !matches!(self.byte(b), b'-' | b'.' | b'/'));
        match is_ours {
            true => self.put(from, end, Tone::Word),
            false => {
                let rest = self.line.as_bytes()[from..].iter();
                let more = rest.take_while(|b| is_word(**b) || b"-./".contains(b));
                self.at = from + more.count();
            }
        }
    }

    fn pairs(&mut self, mut open: Open) -> Open {
        let len = self.line.len();
        if let Open::Text(kind) = open {
            open = self.text(0, kind as usize, len);
        } else {
            open = Open::Nothing;
            let from = len - self.line.trim_start().len();
            let from = from + self.line[from..].len()
                - self.line[from..]
                    .trim_start_matches("- ")
                    .trim_start()
                    .len();
            let line = &self.line[from..];
            if line.starts_with('[') && line.trim_end().ends_with(']') && !line.contains(',') {
                self.put(from, len, Tone::Kind);
                return open;
            }
            // The name before the first colon or sign of equality.
            let quoted = line.starts_with(['"', '\'']);
            let ends = |(at, b): (usize, u8)| {
                (b == b'=' || b == b':' && matches!(line.as_bytes().get(at + 1), None | Some(b' ')))
                    .then_some(at)
            };
            let end = line.bytes().enumerate().find_map(ends);
            if let Some(end) = end.filter(|&e| e > 0 && !line.starts_with(['#', ';']))
                && (quoted || !line[..end].trim_end().contains([' ', '"', '\'', '{']))
            {
                self.put(from, from + line[..end].trim_end().len(), Tone::Name);
                self.at = from + end + 1;
            }
        }
        while self.at < len && open == Open::Nothing {
            let from = self.at;
            if self.begins_note() {
                self.put(from, len, Tone::Note);
            } else if let Some(more) = self.quoted(len) {
                open = more;
            } else if !self.number() {
                self.value();
            }
        }
        open
    }

    fn css(&mut self, mut in_note: bool) -> Open {
        let len = self.line.len();
        // `name: value`, unless it is the selector of what opens here.
        let is_pair = !self.line.trim_end().ends_with(['{', ',']) || self.line.contains("{ ");
        while self.at < len {
            let (from, b) = (self.at, self.byte(self.at));
            if in_note || self.rest().starts_with("/*") {
                if self.note(from, 1, len) != Open::Nothing {
                    return Open::Note(1);
                }
                in_note = false;
            } else if self.rest().starts_with("//") && self.byte(from.wrapping_sub(1)) != b':' {
                self.put(from, len, Tone::Note);
            } else if self.quoted(len).is_some() || self.number() {
                if self.byte(self.at) == b'%' {
                    self.at += 1;
                }
            } else if b == b'#' || b == b'.' {
                self.at += 1;
                let end = self.name();
                let is_color = b == b'#'
                    && matches!(end - from, 4 | 5 | 7 | 9)
                    && self.line[from + 1..end]
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit());
                let tone = if is_color { Tone::Number } else { Tone::Kind };
                self.put(from, end, tone);
            } else if b == b'@' || self.rest().starts_with("!important") {
                self.at += 1;
                let end = self.name();
                self.put(from, end, Tone::Word);
            } else if is_word(b) || b == b'-' {
                let end = self.name();
                let next = self.line[end..].trim_start().bytes().next();
                match next {
                    Some(b':') if is_pair => self.put(from, end, Tone::Name),
                    Some(b'(') => self.put(from, end, Tone::Call),
                    _ => self.at = end.max(from + 1),
                }
            } else {
                self.at += 1;
            }
        }
        Open::Nothing
    }

    /// A name that may have dashes in it.
    fn name(&self) -> usize {
        let rest = self.line.as_bytes()[self.at..].iter();
        self.at + rest.take_while(|b| is_word(**b) || **b == b'-').count()
    }

    fn page(&mut self, mut open: Open) -> Open {
        let len = self.line.len();
        while self.at < len {
            open = match open {
                Open::Note(_) => self.note(self.at, 1, len),
                Open::Tag => self.tag(),
                Open::Inside(inside) => self.inside(inside),
                _ => {
                    let Some(at) = self.rest().find('<').map(|at| self.at + at) else {
                        break;
                    };
                    self.at = at;
                    if self.rest().starts_with("<!--") {
                        self.at += 4;
                        self.note(at, 1, len)
                    } else if self.rest()[1..]
                        .starts_with(|c: char| c.is_ascii_alphabetic() || "/!?".contains(c))
                    {
                        self.at += 2;
                        let end = self.line[self.at..]
                            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                            .map_or(len, |e| self.at + e);
                        self.put(at + 1, end, Tone::Word);
                        self.tag()
                    } else {
                        self.at += 1;
                        Open::Nothing
                    }
                }
            };
        }
        open
    }

    /// The rest of a tag. A script or a style begins after its own.
    fn tag(&mut self) -> Open {
        while self.at < self.line.len() {
            let (from, b) = (self.at, self.byte(self.at));
            if b == b'>' {
                self.at += 1;
                let before = self.line[..from].to_ascii_lowercase();
                let tag = before.rsplit('<').next().unwrap_or("");
                let is = |name: &str| {
                    tag.strip_prefix(name)
                        .is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_alphanumeric()))
                        && !tag.ends_with('/')
                };
                return match () {
                    () if is("script") => Open::Inside(Inside::Script),
                    () if is("style") => Open::Inside(Inside::Style),
                    () => Open::Nothing,
                };
            }
            if self.quoted(self.line.len()).is_some() {
                continue;
            }
            let is_name = |b: u8| is_word(b) || b"-:@.#".contains(&b);
            if is_name(b) {
                let rest = self.line.as_bytes()[from..].iter();
                let end = from + rest.take_while(|b| is_name(**b)).count();
                self.put(from, end, Tone::Name);
            } else {
                self.at += 1;
            }
        }
        Open::Tag
    }

    /// What stands between the tags of a script or a style, in its own language.
    fn inside(&mut self, inside: Inside) -> Open {
        let (name, end, was) = match inside {
            Inside::Script => ("js", "</script", Open::Nothing),
            Inside::ScriptNote => ("js", "</script", Open::Note(1)),
            Inside::Style => ("css", "</style", Open::Nothing),
            Inside::StyleNote => ("css", "</style", Open::Note(1)),
        };
        let from = self.at;
        let small = self.rest().to_ascii_lowercase();
        let to = small.find(end).map_or(self.line.len(), |e| from + e);
        let lang = Lang::of(name).expect("one of ours");
        let mut some = vec![];
        let open = lang.line(&self.line[from..to], was, &mut some);
        let some = some.into_iter();
        self.out
            .extend(some.map(|(r, t)| (r.start + from..r.end + from, t)));
        self.at = to;
        if to < self.line.len() {
            return Open::Nothing;
        }
        Open::Inside(match (name, matches!(open, Open::Note(_))) {
            ("js", false) => Inside::Script,
            ("js", true) => Inside::ScriptNote,
            (_, false) => Inside::Style,
            (_, true) => Inside::StyleNote,
        })
    }

    fn markdown(&mut self, open: Open) -> Open {
        let (len, line) = (self.line.len(), self.line.trim_start());
        let from = len - line.len();
        let fence = line.starts_with("```") || line.starts_with("~~~");
        if open == Open::Fence || fence {
            self.put(from, len, Tone::Text);
            return if (open == Open::Fence) == fence {
                Open::Nothing
            } else {
                Open::Fence
            };
        }
        if line.starts_with('#') {
            self.put(from, len, Tone::Word);
            return Open::Nothing;
        }
        if line.starts_with('>') {
            self.put(from, len, Tone::Note);
            return Open::Nothing;
        }
        let mark = line.split(' ').next().unwrap_or("");
        let number = mark.strip_suffix(['.', ')']);
        if matches!(mark, "-" | "*" | "+") || number.is_some_and(|n| n.parse::<u32>().is_ok()) {
            self.put(from, from + mark.len(), Tone::Name);
        }
        while self.at < len {
            let from = self.at;
            let end = |s: &Self, mark: &str| {
                let rest = &s.line[from + mark.len()..];
                rest.find(mark).map(|e| from + e + 2 * mark.len())
            };
            match self.byte(from) {
                b'`' => match end(self, "`") {
                    Some(end) => self.put(from, end, Tone::Text),
                    None => self.at += 1,
                },
                b'*' if self.byte(from + 1) == b'*' => match end(self, "**") {
                    Some(end) => self.put(from, end, Tone::Kind),
                    None => self.at += 2,
                },
                b'(' if from > 0 && self.byte(from - 1) == b']' => {
                    let end = self.rest().find(')').map_or(len, |e| from + e + 1);
                    self.put(from, end, Tone::Call);
                }
                _ => self.at += 1,
            }
        }
        Open::Nothing
    }

    fn diff(&mut self) -> Open {
        let tone = match self.line {
            l if l.starts_with("+++") || l.starts_with("---") || l.starts_with("diff ") => {
                Some(Tone::Word)
            }
            l if l.starts_with("@@") || l.starts_with("index ") => Some(Tone::Note),
            l if l.starts_with('+') => Some(Tone::Added),
            l if l.starts_with('-') => Some(Tone::Removed),
            _ => None,
        };
        if let Some(tone) = tone {
            self.put(0, self.line.len(), tone);
        }
        Open::Nothing
    }
}

/// Where a word of a shell may begin a command.
fn after_command(before: u8) -> bool {
    b"|&;({!".contains(&before)
}

/// `Cart` and `HashMap`, not `MAX`.
fn is_kind(word: &str) -> bool {
    let mut signs = word.bytes();
    signs.next().is_some_and(|b| b.is_ascii_uppercase())
        && (word.len() == 1 || signs.any(|b| b.is_ascii_lowercase()))
}

/// Fills tabs up to the next stop of four: a tab draws as nothing.
pub fn untab(text: &str) -> std::borrow::Cow<'_, str> {
    expanded(text, |_, _| {})
}

/// Report extra spaces in file coordinates so a click can find its tab.
pub(crate) fn expanded(
    text: &str,
    mut added: impl FnMut(usize, usize),
) -> std::borrow::Cow<'_, str> {
    if !text.contains('\t') {
        return text.into();
    }
    let (mut out, mut cell) = (String::with_capacity(text.len() + 32), 0);
    for (at, c) in text.char_indices() {
        match c {
            '\t' => {
                let n = 4 - cell % 4;
                if n > 1 {
                    added(at, n - 1);
                }
                out.extend(std::iter::repeat_n(' ', n));
                cell += n;
            }
            c => {
                cell = if c == '\n' {
                    0
                } else {
                    cell + unicode_width::UnicodeWidthChar::width(c).unwrap_or_default()
                };
                out.push(c);
            }
        }
    }
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `word:Tone` of the painted parts.
    fn seen(lang: &str, text: &str) -> String {
        let (spans, _) = Lang::of(lang).unwrap().text(text, Open::Nothing);
        let mut end = 0;
        let mut all = vec![];
        for (range, tone) in spans {
            assert!(range.start >= end && range.end <= text.len(), "{range:?}");
            end = range.end;
            all.push(format!("{}:{tone:?}", &text[range]));
        }
        all.join(" ")
    }

    #[test]
    fn a_minified_line_stops_at_two_thousand_utf16_units() {
        let lang = Lang::of("js").unwrap();
        for line in [
            format!("const value = '{}';", "a".repeat(1_982)),
            format!("const value = '{}';", "茶".repeat(1_982)),
            format!("const value = '{}';", "🍵".repeat(991)),
        ] {
            assert_eq!(line.encode_utf16().count(), 1_999);
            let mut out = Spans::new();
            lang.line(&line, Open::Nothing, &mut out);
            assert!(!out.is_empty());
            out.clear();
            lang.line(&(line + " "), Open::Nothing, &mut out);
            assert!(out.is_empty());
            lang.line("const more = 3", Open::Nothing, &mut out);
            assert!(!out.is_empty());
        }
    }

    #[test]
    fn a_language_is_known_by_its_names() {
        let of = |path| Lang::of_file(path).map(|l| l.about().name());
        assert_eq!(of("/w/shop/src/a.tsx"), Some("js"));
        assert_eq!(of("Dockerfile"), Some("sh"));
        assert_eq!(of("Dockerfile.dev"), Some("sh"));
        assert_eq!(of("notes.txt"), None);
        assert_eq!(Lang::of("ts {1,3}"), Lang::of("js"));
    }

    #[test]
    fn script_has_templates_patterns_and_tags() {
        assert_eq!(
            seen("ts", "const n: Cart = sum(`a ${x + 1} b`) // $"),
            "const:Word Cart:Kind sum:Call `a ${:Text 1:Number } b`:Text // $:Note"
        );
        assert_eq!(
            seen("js", "a.replace(/[/\"]+/g, '') / 2; x.type"),
            "replace:Call /[/\"]+/g:Text '':Text 2:Number"
        );
        assert_eq!(
            seen("tsx", "return <Row wide={2}>it's</Row>"),
            "return:Word Row:Name 2:Number 's</Row>:Text"
        );
        assert_eq!(seen("js", "`a\nb` + 'c'"), "`a:Text b`:Text 'c':Text");
        assert_eq!(
            seen("js", "see https://a.b /* x\ny */ if"),
            "/* x:Note y */:Note if:Word"
        );
    }

    #[test]
    fn rust_has_lifetimes_and_raw_strings() {
        assert_eq!(
            seen(
                "rust",
                "#[test]\nfn a<'a>(c: &'a str) -> char { '\\'' ; 'ж' }"
            ),
            "#[test]:Name fn:Word a:None".replace(
                " a:None",
                " 'a:Kind 'a:Kind str:Word char:Word '\\'':Text 'ж':Text"
            )
        );
        assert_eq!(
            seen("rs", "r#\"a\"b\n\"# /* a /* b */ c\n*/ vec![1u8]"),
            "r#\"a\"b:Text \"#:Text /* a /* b */ c:Note */:Note vec:Call 1u8:Number"
        );
    }

    #[test]
    fn a_shell_has_variables_and_notes_at_a_word() {
        assert_eq!(
            seen(
                "sh",
                "for f in a; do echo \"$f\" ${x} a#b; done # end\necho if"
            ),
            "for:Word do:Word \"$f\":Text ${x}:Name done:Word # end:Note"
        );
    }

    #[test]
    fn data_has_names_and_values() {
        assert_eq!(
            seen("json", "{\"a\": \"b\", \"n\": -1.5e3, \"t\": true}"),
            "\"a\":Name \"b\":Text \"n\":Name 1.5e3:Number \"t\":Name true:Word"
        );
        assert_eq!(
            seen("yaml", "- name: a-1 # x\n  on: true\nurl: http://a#b"),
            "name:Name # x:Note on:Name true:Word url:Name"
        );
        assert_eq!(
            seen("toml", "[a.b]\nx = \"y\"\nn = 3"),
            "[a.b]:Kind x:Name \"y\":Text n:Name 3:Number"
        );
        assert_eq!(
            seen("sql", "SELECT id FROM t WHERE a = 'x' -- y"),
            "SELECT:Word FROM:Word WHERE:Word 'x':Text -- y:Note"
        );
    }

    #[test]
    fn a_page_has_its_script_and_style() {
        assert_eq!(
            seen(
                "html",
                "<a href=\"x\" on>if</a><!-- n\nm --><script>\nlet a = 1;\n</script>"
            ),
            "a:Word href:Name \"x\":Text on:Name /a:Word <!-- n:Note m -->:Note script:Word let:Word 1:Number /script:Word"
        );
        assert_eq!(
            seen(
                "css",
                "@media x {\n.a, #b {\n  color: #fff; width: calc(1px + 2%); }"
            ),
            "@media:Word .a:Kind #b:Kind color:Name #fff:Number width:Name calc:Call 1px:Number 2:Number"
        );
    }

    #[test]
    fn texts_and_changes_are_told_by_their_lines() {
        assert_eq!(
            seen("md", "# A\n- `b` and **c**\n```\nif\n```\nd"),
            "# A:Word -:Name `b`:Text **c**:Kind ```:Text if:Text ```:Text"
        );
        assert_eq!(
            seen("diff", "@@ 1 @@\n+a\n-b\n c"),
            "@@ 1 @@:Note +a:Added -b:Removed"
        );
    }

    /// Whatever stands in a file, the parts are in order and on whole signs.
    #[test]
    fn no_text_breaks_it() {
        let signs = [
            "'", "\"", "`", "\\", "${", "}", "/*", "*/", "//", "#", "<", ">", "ж", "a", "1", " ",
            "\n", "r#\"", "\"#", "<script>", "<!--", ":", "=", "/", "[", "$", "é", "**", "e-",
        ];
        let mut seed = 7u64;
        for about in LANGS {
            for _ in 0..300 {
                let text: String = (0..24)
                    .map(|_| {
                        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                        signs[(seed >> 33) as usize % signs.len()]
                    })
                    .collect();
                seen(about.name(), &text);
            }
        }
    }

    #[test]
    fn wide_lines_stay_plain_and_do_not_change_the_next_lines_language() {
        let lang = Lang::of("rust").unwrap();
        let text = "let 漢 = 1; /*\ncaption\n*/\nlet имя = 2;";
        let (spans, open) = lang.text(text, Open::Nothing);
        let rest = &text[text.find('\n').unwrap() + 1..];
        let offset = text.len() - rest.len();
        assert_eq!(open, Open::Nothing);
        assert!(spans.iter().all(|(r, _)| r.start >= offset));
        assert!(spans.iter().any(|(r, _)| &text[r.clone()] == "caption"));
        assert!(spans.iter().any(|(r, _)| &text[r.clone()] == "let"));
        assert_eq!(untab("漢\tx\na\u{301}\tx"), "漢  x\na\u{301}   x");
    }

    #[test]
    fn a_tab_fills_to_the_next_stop() {
        assert_eq!(untab("\ta\tb\nжж\tc"), "    a   b\nжж  c");
    }
}
