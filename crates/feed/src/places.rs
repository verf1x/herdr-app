// Behaviour adapted from KirillSachkov/herdr-kit@0fe9b6676509f299e2064c234807dfd3fac2f44e
// (talk.js, actions.js and markdown.js, MIT, see licenses/herdr-kit-MIT.txt).
//! Where the links of a text lead, and which of its words are links: paths that
//! an agent writes as code, addresses, sources Codex cites, pictures.

use std::borrow::Cow;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};

/// Where a link leads, whoever wrote it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Leads {
    /// A site.
    Page(String),
    File(Place),
    /// Another program: a letter, for example.
    Out(String),
}

/// A file as it is written, and the line in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub path: String,
    pub line: Option<u32>,
    /// Up to this one.
    pub to: Option<u32>,
    /// Original query and fragment of an HTML link, separate from the disk path.
    pub suffix: String,
}

impl Place {
    /// An actual filename need not obey URL syntax. A '#' or '?' can be part
    /// of the name itself. Only a parsed link can supply a page suffix.
    pub fn file(path: String, lines: Option<(u32, u32)>) -> Self {
        Self {
            path,
            line: lines.map(|(start, _)| start),
            to: lines.and_then(|(start, end)| (end > start).then_some(end)),
            suffix: String::new(),
        }
    }

    /// An address for the browser and the clipboard with the original fragment or range.
    pub fn as_url(&self) -> String {
        let suffix = if self.suffix.is_empty() {
            self.line
                .map(|start| match self.to {
                    Some(to) if to > start => format!("#L{start}-L{to}"),
                    _ => format!("#L{start}"),
                })
                .unwrap_or_default()
        } else {
            self.suffix.clone()
        };
        file_url(&self.path, &suffix)
    }

    /// Its lines, both ends included.
    pub fn lines(&self) -> Option<(u32, u32)> {
        let from = self.line?;
        Some((from, self.to.unwrap_or(from).max(from)))
    }
}

/// Schemes that carry a page of their own or run something.
const NEVER: [&str; 9] = [
    "javascript",
    "data",
    "about",
    "blob",
    "chrome",
    "view-source",
    "vbscript",
    "devtools",
    "chrome-extension",
];
/// `vscode://file/a/b.js:12`
const FILE_EDITORS: [&str; 8] = [
    "vscode",
    "vscode-insiders",
    "vscodium",
    "cursor",
    "windsurf",
    "zed",
    "antigravity",
    "trae",
];
/// `idea://open?file=/a/b.js&line=12`
const OPEN_EDITORS: [&str; 7] = [
    "kiro", "idea", "webstorm", "pycharm", "txmt", "subl", "mvim",
];

pub fn leads(url: &str) -> Option<Leads> {
    if url.chars().any(|c| c.is_ascii_control()) {
        return None;
    }
    let url = url.trim();
    let small = url.to_ascii_lowercase();
    if small.starts_with("http://") || small.starts_with("https://") {
        return Some(Leads::Page(url.to_owned()));
    }
    let is_here = ["localhost", "127.0.0.1", "0.0.0.0", "[::1]"]
        .iter()
        .filter_map(|host| small.strip_prefix(host))
        .any(|rest| {
            let port = rest
                .strip_prefix(':')
                .map(|p| p.trim_start_matches(|c: char| c.is_ascii_digit()));
            port.unwrap_or(rest)
                .chars()
                .next()
                .is_none_or(|c| "/?#".contains(c))
        });
    if is_here {
        return Some(Leads::Page(format!("http://{url}")));
    }
    if let Some(site) = small.strip_prefix("www.") {
        let host = site.split('/').next().unwrap_or("");
        if host.split_once('.').is_some_and(|(name, end)| {
            !name.is_empty() && end.starts_with(|c: char| c.is_ascii_alphabetic())
        }) {
            return Some(Leads::Page(format!("https://{url}")));
        }
    }
    if let Some((scheme, rest)) = url.split_once("://") {
        let scheme = scheme.to_ascii_lowercase();
        if FILE_EDITORS.contains(&&*scheme) || scheme == "kiro" {
            let path = rest.strip_prefix("file").unwrap_or(rest);
            if path.starts_with('/') {
                let place = place(path);
                return (!place.path.is_empty()).then_some(Leads::File(place));
            }
        }
        if OPEN_EDITORS.contains(&&*scheme) {
            let query = rest
                .strip_prefix("open")
                .map(|r| r.trim_start_matches('/'))
                .and_then(|r| r.strip_prefix('?'));
            return query.and_then(asked_for).map(Leads::File);
        }
    }
    let scheme = small.split_once(':').filter(|(s, _)| {
        s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    if let Some((scheme, rest)) = scheme
        && !drive(url)
        && scheme != "file"
        && !is_line(rest)
    {
        return (!NEVER.contains(&scheme)).then(|| Leads::Out(url.to_owned()));
    }
    // A file link with a host is not a local path.
    if let Some(after) = small.strip_prefix("file://")
        && !after.starts_with('/')
        && !after.starts_with("localhost/")
    {
        return None;
    }
    let place = place(url);
    (!place.path.is_empty()).then_some(Leads::File(place))
}

/// `file=/a/b.js&line=12` of a link that opens an editor.
fn asked_for(query: &str) -> Option<Place> {
    let of = |name: &str| {
        let all = query.split('&').filter_map(|p| p.split_once('='));
        all.filter(|(k, _)| *k == name)
            .map(|(_, v)| decoded(v))
            .next()
    };
    let mut place = place(&of("file").or_else(|| of("url"))?);
    if let Some(line) = of("line").and_then(|l| l.parse().ok()) {
        place.line = Some(line);
    }
    (!place.path.is_empty()).then_some(place)
}

/// `12`, `12:3` or `12-20`: what stands after the colon of a path.
fn is_line(text: &str) -> bool {
    let mut parts = text.splitn(2, [':', '-']);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    parts.next().is_some_and(digits) && parts.next().is_none_or(digits)
}

/// `/a/b.js:12`, `b.js#L12-L20`, `b.md#part`, `file:///a%20b.js`.
pub fn place(url: &str) -> Place {
    let url = if url
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("file:"))
    {
        let path = &url[5..];
        let path = path.strip_prefix("//").unwrap_or(path);
        if path
            .get(..10)
            .is_some_and(|s| s.eq_ignore_ascii_case("localhost/"))
        {
            &path[9..]
        } else {
            path
        }
    } else {
        url
    };
    let split = url.find(['?', '#']).unwrap_or(url.len());
    let (path, suffix) = url.split_at(split);
    let at = path
        .match_indices(':')
        .find(|(i, _)| is_line(&path[i + 1..]));
    let (path, numbers) = at.map_or((path, ""), |(i, _)| (&path[..i], &path[i + 1..]));
    let path = decoded(path);
    if path.chars().any(|c| c.is_ascii_control()) {
        return Place::default();
    }
    let path = if path.strip_prefix('/').is_some_and(drive) {
        path[1..].to_string()
    } else {
        path
    };
    let number = |n: &str| n.parse::<u32>().ok().filter(|n| *n > 0);
    let hash_line = suffix
        .strip_prefix('#')
        .and_then(|s| s.strip_prefix(['L', 'l']))
        .unwrap_or_default();
    let hash_range = hash_line
        .split_once('-')
        .map_or((hash_line, None), |(n, rest)| {
            (n, Some(rest.strip_prefix(['L', 'l']).unwrap_or(rest)))
        });
    let (line, to) = if let Some(lo) = number(hash_range.0)
        && hash_range.1.is_none_or(|s| number(s).is_some())
    {
        (Some(lo), hash_range.1.and_then(number))
    } else {
        let line = numbers.split([':', '-']).next().and_then(number);
        (line, numbers.split_once('-').and_then(|(_, hi)| number(hi)))
    };
    let suffix = if line.is_none() && is_page(&path) {
        suffix.to_owned()
    } else if line.is_none()
        && is_markdown(&path)
        && let Some(at) = suffix.find('#')
    {
        suffix[at..].to_owned()
    } else {
        String::new()
    };
    Place {
        path,
        line,
        to,
        suffix,
    }
}

fn drive(path: &str) -> bool {
    matches!(path.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic())
}

fn share(path: &str) -> bool {
    let Some(rest) = path.strip_prefix(r"\\").or_else(|| path.strip_prefix("//")) else {
        return false;
    };
    let mut parts = rest.split(['/', '\\']);
    matches!((parts.next(), parts.next()), (Some(host), Some(name))
        if !matches!(host, "" | "." | ".." | "?") && !matches!(name, "" | "." | ".."))
}

/// A link can describe another computer's path, regardless of the window's OS.
pub fn absolute(path: &str) -> bool {
    path.starts_with('/') || windows_path(path)
}

pub fn windows_path(path: &str) -> bool {
    drive(path) || share(path)
}

/// Keep Unix backslashes literal. Imported Windows paths use the same
/// separator as paths returned by Git and the tree.
pub fn slash(path: &str) -> Cow<'_, str> {
    if path.contains('\\') && (cfg!(windows) || windows_path(path)) {
        Cow::Owned(path.replace('\\', "/"))
    } else {
        Cow::Borrowed(path)
    }
}

/// Encode the name, then append the link's original query and fragment.
/// A literal '#' in a name must never turn into a fragment.
pub fn file_url(path: &str, suffix: &str) -> String {
    use std::fmt::Write;
    let unc = share(path);
    let drive = drive(path);
    let mut result = String::from(if drive {
        "file:///"
    } else if unc {
        "file:"
    } else {
        "file://"
    });
    for (i, b) in path.bytes().enumerate() {
        if b.is_ascii_alphanumeric() || b"/-_.!~*'()".contains(&b) || drive && i == 1 {
            result.push(b as char);
        } else if (unc || drive) && b == b'\\' {
            result.push('/');
        } else {
            write!(result, "%{b:02X}").unwrap();
        }
    }
    result.push_str(suffix);
    result
}

/// Only the address component supplies the suggested name of a picture.
/// The caller still checks that decoding did not introduce a path.
pub fn resource_name(address: &str) -> Option<String> {
    let path = address.split(['?', '#']).next()?.split_once("://")?.1;
    let (_, name) = path.rsplit_once('/')?;
    (!name.is_empty()).then(|| decoded(name))
}

/// `%20` is a space.
fn decoded(text: &str) -> String {
    if !text.contains('%') {
        return text.to_owned();
    }
    let (bytes, mut out, mut at) = (text.as_bytes(), vec![], 0);
    while at < bytes.len() {
        let code = (bytes[at] == b'%')
            .then(|| text.get(at + 1..at + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(code.unwrap_or(bytes[at]));
        at += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// A path as it is written in a folder, without `.` and `..`.
pub fn resolve(folder: &str, path: &str) -> String {
    if !path.starts_with("~/") && (windows_path(folder) || windows_path(path)) {
        let joined;
        let whole = if absolute(path) {
            path
        } else {
            joined = format!("{folder}/{path}");
            &joined
        };
        // A network share and a drive are roots even when the answer comes
        // from a different OS. Neither can be removed by a parent component.
        let unc = share(whole);
        let drive = drive(whole);
        let floor = if unc { 2 } else { usize::from(drive) };
        let mut parts = Vec::new();
        for part in whole.split(['/', '\\']) {
            match part {
                "" | "." => {}
                ".." if parts.len() > floor => {
                    parts.pop();
                }
                ".." => {}
                _ => parts.push(part),
            }
        }
        let mut out = if unc {
            "//"
        } else if drive {
            ""
        } else {
            "/"
        }
        .to_string();
        out.push_str(&parts.join("/"));
        if drive && parts.len() == 1 {
            out.push('/');
        }
        return out;
    }
    let whole = match path.strip_prefix("~/") {
        Some(rest) => std::env::home_dir().unwrap_or_default().join(rest),
        None => Path::new(folder).join(path),
    };
    let mut clean = PathBuf::new();
    for part in whole.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            part => clean.push(part),
        }
    }
    let clean = clean.to_string_lossy();
    slash(&clean).into_owned()
}

/// Whether words written as code may be the path of a file.
fn may_be_path(text: &str) -> bool {
    if text.len() >= 400 || text.starts_with('-') || text.trim_matches('/').is_empty() {
        return false;
    }
    let path = match text
        .match_indices(':')
        .find(|(at, _)| is_line(&text[at + 1..]))
    {
        Some((at, _)) => &text[..at],
        None => text,
    };
    // Check a drive path like a Unix absolute path, keeping the original
    // spelling for lookup. A one-letter URL scheme is not a drive.
    let normalized;
    let bare = if drive(path) {
        normalized = slash(path);
        let rest = &normalized[2..];
        if rest.starts_with("//") || rest == "/" {
            return false;
        }
        rest
    } else {
        path.strip_prefix("~/").unwrap_or(path)
    };
    if bare.is_empty() || matches!(bare, "." | "..") {
        return false;
    }
    if bare.contains(|c: char| c.is_whitespace() || "`'\"<>|*?(){}[]$;,=\\:".contains(c)) {
        return false;
    }
    let end = bare.rsplit_once('.').map(|(_, end)| end.split('#').next().unwrap_or_default());
    bare.contains('/')
        || path.starts_with("~/")
        || end.is_some_and(|e| {
            e.len() <= 9
                && e.starts_with(|c: char| c.is_ascii_alphabetic())
                && e.chars().all(|c| c.is_ascii_alphanumeric())
        })
}

/// What a Markdown text has in it that is not plain words.
enum Bit {
    /// The whole span with its ticks, and the words in it.
    Code(Range<usize>, Range<usize>),
    Dollar(usize),
    Picture(Range<usize>, Picture),
}

/// A picture in a text: its path as it is written.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    pub path: String,
    pub about: String,
    /// A link around the image. Never the source of the pixels.
    pub link: Option<String>,
    /// The width the text asks for.
    pub wide: Option<f32>,
}

fn bits(text: &str) -> Vec<Bit> {
    let bytes = text.as_bytes();
    let run = |at: usize| bytes[at..].iter().take_while(|&&b| b == b'`').count();
    let (mut out, mut at, mut word) = (vec![], 0, 0);
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 1 + text[at + 1..].chars().next().map_or(0, char::len_utf8),
            b'`' => {
                let n = run(at);
                let (from, mut to) = (at + n, at + n);
                let end = loop {
                    let Some(next) = text[to..].find('`').map(|k| to + k) else {
                        break None;
                    };
                    match run(next) {
                        m if m == n => break Some(next),
                        m => to = next + m,
                    }
                };
                at = match end {
                    Some(end) => {
                        out.push(Bit::Code(at..end + n, from..end));
                        end + n
                    }
                    None => from,
                };
            }
            b'$' => {
                // Addresses keep theirs.
                if !text[word..at].contains("://") {
                    out.push(Bit::Dollar(at));
                }
                at += 1;
            }
            b'[' | b'!' | b'<' => match picture(&text[at..]) {
                Some((len, picture)) => {
                    out.push(Bit::Picture(at..at + len, picture));
                    at += len;
                }
                None => at += 1,
            },
            b if b.is_ascii_whitespace() => {
                at += 1;
                word = at;
            }
            _ => at += 1,
        }
    }
    out
}

/// A picture that a text begins with: `![about](path)`, the same inside a link,
/// or an `<img>`. Those of the web are not drawn.
fn picture(text: &str) -> Option<(usize, Picture)> {
    let Some(inner) = text.strip_prefix('[') else {
        return bare_picture(text);
    };
    let (len, mut pic) = bare_picture(inner.trim_start())?;
    let rest = inner.trim_start()[len..].trim_start().strip_prefix("](")?;
    let (used, url) = destination(rest)?;
    if leads(url).is_some() || (url.starts_with('#') && url.len() > 1) {
        pic.link = Some(url.to_owned());
    }
    Some((text.len() - rest.len() + used, pic))
}

fn bare_picture(text: &str) -> Option<(usize, Picture)> {
    let (len, about, url, wide) = if text.starts_with('<') {
        let small = text.get(..4)?.to_ascii_lowercase();
        if small != "<img" || !text[4..].starts_with(|c: char| c.is_whitespace() || c == '/') {
            return None;
        }
        let end = text.find('>')? + 1;
        let tag = &text[..end];
        let wide = attribute(tag, "width");
        let wide = wide
            .and_then(|w| w.trim().trim_end_matches("px").parse::<u32>().ok())
            .filter(|&w| w > 0)
            .map(|w| w as f32);
        (
            end,
            attribute(tag, "alt").unwrap_or_default(),
            attribute(tag, "src")?,
            wide,
        )
    } else {
        let (len, about, url) = marked(text)?;
        (len, about, url, None)
    };
    let path = picture_path(&url)?;
    Some((
        len,
        Picture {
            path,
            about,
            wide,
            link: None,
        },
    ))
}

/// Resolve only file images. A network address must never reach an
/// image loader, even in a table cell handled by the Markdown renderer.
pub(crate) fn picture_path(url: &str) -> Option<String> {
    let url = url.split(['?', '#']).next()?.trim();
    if url.starts_with("//") || !is_picture(url) {
        return None;
    }
    let Leads::File(p) = leads(url)? else {
        return None;
    };
    Some(p.path)
}

/// Text files that have their own rendered page and heading links.
pub fn is_markdown(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| {
        ["md", "markdown", "mdx"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e))
    })
}

/// Documents that the viewer can also hand to a browser.
pub fn is_page(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| {
        ["htm", "html", "xhtm", "xhtml"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e))
    })
}

/// By the end of its name.
pub fn is_picture(path: &str) -> bool {
    let ends = [
        "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "svg",
    ];
    let end = path.rsplit_once('.').map_or("", |(_, e)| e);
    ends.iter().any(|e| e.eq_ignore_ascii_case(end))
}

/// `![about](path "title")`
fn marked(text: &str) -> Option<(usize, String, String)> {
    let inner = text.strip_prefix("![")?;
    let about = inner.find(']')?;
    let link = inner[about..].strip_prefix("](")?;
    let (used, url) = destination(link)?;
    Some((
        2 + about + 2 + used,
        inner[..about].to_owned(),
        url.to_owned(),
    ))
}

fn destination(link: &str) -> Option<(usize, &str)> {
    let (mut deep, mut end) = (0, None);
    for (at, c) in link.char_indices() {
        match c {
            '\n' => return None,
            '(' => deep += 1,
            ')' if deep == 0 => {
                end = Some(at);
                break;
            }
            ')' => deep -= 1,
            _ => {}
        }
    }
    let end = end?;
    let mut url = link[..end].trim();
    if let Some(at) = url.find(" \"").filter(|_| url.ends_with('"')) {
        url = url[..at].trim_end();
    }
    let url = url.trim_start_matches('<').trim_end_matches('>');
    Some((end + 1, url))
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let small = tag.to_ascii_lowercase();
    let mut from = 0;
    loop {
        let at = from + small[from..].find(name)?;
        from = at + name.len();
        let before = tag.as_bytes()[at - 1];
        let rest = tag[from..].trim_start();
        if let Some(value) = rest
            .strip_prefix('=')
            .filter(|_| before.is_ascii_whitespace())
        {
            let value = value.trim_start();
            let quote = value.chars().next().filter(|c| "\"'".contains(*c));
            let value = value.trim_start_matches(['"', '\'']);
            let end = match quote {
                Some(quote) => value.find(quote)?,
                None => value.find(|c: char| c.is_whitespace() || c == '>')?,
            };
            return Some(value[..end].to_owned());
        }
    }
}

fn escape_name(path: &str) -> String {
    path.replace('%', "%25").replace('#', "%23").replace('?', "%3F")
}

/// A code span names a file, not a percent-encoded URL. Prefer its literal
/// spelling before interpreting a final fragment as a line or page anchor.
pub(crate) fn code_place(words: &str, find: impl Fn(&str) -> Option<String>) -> Option<Place> {
    let mut literal = place(&escape_name(words));
    if let Some(path) = find(&literal.path) {
        literal.path = path;
        return Some(literal);
    }
    let (name, fragment) = words.rsplit_once('#')?;
    // Code spans are file hints. Don't turn a missing child path into a
    // link to an unrelated page. Explicit Markdown URLs keep their routes.
    if fragment.contains(['/', '\\']) {
        return None;
    }
    let mut anchor = place(&format!("{}#{fragment}", escape_name(name)));
    if anchor.line.is_none() && anchor.suffix.is_empty() {
        return None;
    }
    anchor.path = find(&anchor.path)?;
    Some(anchor)
}

/// The words of a text with links in them: paths written as code that stand on
/// the disk, and addresses. `stands`: the whole path of one, where there is.
/// A dollar stays a dollar: by itself it would begin a formula.
pub fn linked(text: &str, mut stands: impl FnMut(&str) -> Option<String>) -> Cow<'_, str> {
    with_links(
        citations(text),
        |words| {
            let path = stands(words)?;
            Some(Place { path, ..place(words) })
        },
        |_, _| {},
        &[],
    )
}

pub(crate) fn citations(text: &str) -> Cow<'_, str> {
    match text.contains(CITED) {
        true => cited(text).into(),
        false => text.into(),
    }
}

/// Keep citations in a file verbatim. Each insertion is described by
/// the byte it precedes in that file and the length of the inserted text.
pub(crate) fn with_links<'a>(
    text: Cow<'a, str>,
    mut stands: impl FnMut(&str) -> Option<Place>,
    mut inserted: impl FnMut(usize, usize),
    unescaped: &[usize],
) -> Cow<'a, str> {
    if !text.contains(['`', '$']) {
        return text;
    }
    let (mut out, mut from) = (String::with_capacity(text.len() + 64), 0);
    for bit in bits(&text) {
        match bit {
            Bit::Dollar(at) => {
                if unescaped.binary_search(&at).is_ok() {
                    continue;
                }
                out += &text[from..at];
                out.push('\\');
                inserted(at, 1);
                from = at;
            }
            Bit::Code(span, inner) => {
                let words = text[inner].trim();
                let is_link =
                    text[span.end..].starts_with("](") || text[..span.start].ends_with('[');
                if is_link || words.contains('\n') {
                    continue;
                }
                let url = match words.strip_prefix("http") {
                    Some(rest) if rest.starts_with("://") || rest.starts_with("s://") => {
                        (!words.contains([' ', '<', '>'])).then(|| words.to_owned())
                    }
                    _ => may_be_path(words)
                        .then(|| stands(words))
                        .flatten()
                        .map(|target| {
                            let line = target.lines().map(|l| match l {
                                (from, to) if from == to => format!(":{from}"),
                                (from, to) => format!(":{from}-{to}"),
                            });
                            escape_name(&target.path) + &line.unwrap_or(target.suffix)
                        }),
                };
                if let Some(url) = url {
                    out += &text[from..span.start];
                    out += &format!("[{}](<{url}>)", &text[span.clone()]);
                    inserted(span.start, 1);
                    inserted(span.end, url.len() + 5);
                    from = span.end;
                }
            }
            Bit::Picture(..) => {}
        }
    }
    if out.is_empty() {
        return text;
    }
    out += &text[from..];
    out.into()
}

const CITED: &str = ":codex-file-citation{";

/// Codex names its sources with a mark of its own app: here it is a link to the file.
fn cited(text: &str) -> String {
    let (mut out, mut rest) = (String::with_capacity(text.len()), text);
    while let Some(at) = rest.find(CITED) {
        out += &rest[..at];
        let inner = &rest[at + CITED.len()..];
        let Some(end) = inner.find('}') else {
            rest = &rest[at..];
            break;
        };
        let path = inner[..end].split_once("path=\"");
        if let Some(path) = path.and_then(|(_, p)| p.split('"').next()) {
            out += &format!("[{}](<{path}>)", crate::acts::name(path));
        }
        rest = &inner[end + 1..];
    }
    out + rest
}

/// A part of a text that has pictures in it.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Words(Range<usize>),
    /// Pictures that go one after another stand side by side.
    Pictures(Vec<Picture>),
}

/// A text with pictures of this disk in it, in parts. None: it has none.
pub fn parts(text: &str) -> Option<Vec<Part>> {
    if !text.contains("![") && !text.contains('<') {
        return None;
    }
    // Tags around a picture, or the mark of the list it stands in.
    let is_bare = |words: &str| {
        let mut rest = words.trim();
        let mark = rest.split(' ').next().unwrap_or("");
        if ["-", "*", "+", ">"].contains(&mark)
            || mark.trim_end_matches(['.', ')']).parse::<u32>().is_ok()
        {
            rest = rest[mark.len()..].trim_start();
        }
        while let Some(end) = rest.strip_prefix('<').and_then(|r| r.find('>')) {
            rest = rest[end + 2..].trim_start();
        }
        rest.is_empty()
    };
    let (mut out, mut from) = (vec![], 0);
    let words = |out: &mut Vec<Part>, range: Range<usize>| {
        let some = &text[range.clone()];
        if !is_bare(some) {
            let skip = some.len() - some.trim_start().len();
            out.push(Part::Words(
                range.start + skip..range.start + some.trim_end().len(),
            ));
        }
    };
    for bit in bits(text) {
        let Bit::Picture(range, picture) = bit else {
            continue;
        };
        words(&mut out, from..range.start);
        match out.last_mut() {
            Some(Part::Pictures(row)) => row.push(picture),
            _ => out.push(Part::Pictures(vec![picture])),
        }
        from = range.end;
    }
    if from == 0 {
        return None;
    }
    words(&mut out, from..text.len());
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_leads_to_a_site_a_file_or_another_program() {
        let page = |url: &str| Some(Leads::Page(url.into()));
        let file = |path: &str, line| {
            let path = path.into();
            Some(Leads::File(Place {
                path,
                line,
                to: None,
                ..Default::default()
            }))
        };
        let lines = |path: &str, from, to| {
            let path = path.into();
            Some(Leads::File(Place {
                path,
                line: Some(from),
                to: Some(to),
                ..Default::default()
            }))
        };
        for (url, to) in [
            ("https://a.b/c", page("https://a.b/c")),
            ("localhost:3000", page("http://localhost:3000")),
            ("localhost:3000/x?y", page("http://localhost:3000/x?y")),
            ("127.0.0.1", page("http://127.0.0.1")),
            ("www.site.org/x", page("https://www.site.org/x")),
            ("localhosts.md", file("localhosts.md", None)),
            ("a.js:12", file("a.js", Some(12))),
            ("a.js:12:3", file("a.js", Some(12))),
            ("a.js:12-20", lines("a.js", 12, 20)),
            ("a.js#L12-L20", lines("a.js", 12, 20)),
            (
                "docs/a.md#part",
                Some(Leads::File(Place {
                    path: "docs/a.md".into(),
                    suffix: "#part".into(),
                    ..Default::default()
                })),
            ),
            ("docs/a.md#L4", file("docs/a.md", Some(4))),
            ("file:///w/a%20b.js", file("/w/a b.js", None)),
            ("FILE://LOCALHOST/w/a.js", file("/w/a.js", None)),
            ("file:/w/a.js", file("/w/a.js", None)),
            ("file://localhosts.md", None),
            ("vscode://file/w/a.js:7", file("/w/a.js", Some(7))),
            ("zed://file/w/a.js", file("/w/a.js", None)),
            ("idea://open?file=/w/a.js&line=3", file("/w/a.js", Some(3))),
            (
                "txmt://open/?url=file:///w/a.js&line=3",
                file("/w/a.js", Some(3)),
            ),
            ("mailto:a@b.c", Some(Leads::Out("mailto:a@b.c".into()))),
            ("javascript:alert(1)", None),
            ("data:text/html,x", None),
            ("view-source:x", None),
            ("#part", None),
        ] {
            assert_eq!(leads(url), to, "{url}");
        }
    }

    #[test]
    fn file_urls_keep_names_separate_from_lines_and_web_locations() {
        let name = "/shop/size %? #2/été.html";
        let suffix = "?size=2#item/price";
        let url = file_url(name, suffix);
        assert_eq!(
            url,
            "file:///shop/size%20%25%3F%20%232/%C3%A9t%C3%A9.html?size=2#item/price"
        );
        let p = place(&url);
        assert_eq!((p.path.as_str(), p.suffix.as_str()), (name, suffix));
        assert_eq!(p.lines(), None);
        assert_eq!(place("a.js?raw#L2").path, "a.js");
        assert_eq!(place("a.js#l2-l4").lines(), Some((2, 4)));
        assert_eq!(place("a.js%3A4").path, "a.js:4");
        assert_eq!(place("a.js%23L2").path, "a.js#L2");
        assert_eq!(place("a.js#L2-source").line, None);
        assert_eq!(place("shop.html:9?size=2").line, Some(9));
        let win = r"C:\site\a #.html";
        assert!(matches!(leads(win), Some(Leads::File(_))));
        let url = file_url(win, "#item");
        assert_eq!(url, "file:///C:/site/a%20%23.html#item");
        assert_eq!(place(&url).path, "C:/site/a #.html");
    }

    #[test]
    fn links_cannot_use_controls_remote_file_hosts_or_private_schemes() {
        for url in [
            "vbscript:run",
            "devtools:open",
            "chrome-extension://shop/site",
            "file://site/other",
            "file:///site/one%00two",
            "vscode://file/site/a%00b",
            "idea://open?file=/site/a%00b",
            "file:///shop/%0a",
            "\tfile:///site/one",
            "https://shop.example/\nsite",
            "file://localhost.example/one",
        ] {
            assert_eq!(leads(url), None, "{url}");
        }
        assert_eq!(
            place("file://localhost/shop/a%23b.js?raw=1").path,
            "/shop/a#b.js"
        );
    }

    #[test]
    fn a_path_in_a_folder_is_whole() {
        assert_eq!(resolve("/w/shop", "src/./a.js"), "/w/shop/src/a.js");
        assert_eq!(resolve("/w/shop", "../site/a.js"), "/w/site/a.js");
        assert_eq!(resolve("/w/shop", "/x/a.js"), "/x/a.js");
    }

    #[test]
    fn windows_drives_and_shares_are_roots_even_on_another_system() {
        for (folder, path, expected) in [
            (r"D:\shop\src", r"..\pages\a.ts", "D:/shop/pages/a.ts"),
            ("D:/shop", "C:/site/readme.md", "C:/site/readme.md"),
            ("C:/", "../../shop", "C:/shop"),
            ("C:/shop", "../..", "C:/"),
            (r"\\server\share\dir", "../../shop", "//server/share/shop"),
            (
                "//server/share/dir",
                r"..\..\Чай с мятой",
                "//server/share/Чай с мятой",
            ),
            ("/work", r"\\server\share\shop", "//server/share/shop"),
        ] {
            assert!(absolute(folder) && absolute(expected));
            assert_eq!(resolve(folder, path), expected);
        }
        for relative in [r"C:shop", r"\site", r"\\server", "1:/shop", "shop/file"] {
            assert!(!absolute(relative), "{relative}");
        }
        assert_eq!(
            file_url("//server/share/tea #.html", "#a"),
            "file://server/share/tea%20%23.html#a"
        );
        assert_eq!(slash(r"C:\Shop tools\a"), "C:/Shop tools/a");
        #[cfg(unix)]
        assert_eq!(slash(r"/shop/tea\milk"), r"/shop/tea\milk");
    }

    #[test]
    fn paths_written_as_code_become_links() {
        let stands = |s: &str| {
            let path = place(s).path;
            (!s.starts_with("nope")).then(|| format!("/r/100%/{}", path.trim_start_matches("~/")))
        };
        assert_eq!(
            linked(
                "Done: `docs/a.md:12-20`, `~/out/b.pdf`, `npm test`, `x = 1`, `nope.md` and [`c.js`](c.js).",
                stands
            ),
            "Done: [`docs/a.md:12-20`](</r/100%25/docs/a.md:12-20>), [`~/out/b.pdf`](</r/100%25/out/b.pdf>), \
             `npm test`, `x = 1`, `nope.md` and [`c.js`](c.js)."
        );
        let mut asked = vec![];
        let text = "`https://a.b/c` `--flag` `..` `/` `v1.2.3` `a.b.c` `/tmp/x` `Makefile`";
        let shown = linked(text, |s| {
            asked.push(s.to_owned());
            None
        });
        assert!(shown.starts_with("[`https://a.b/c`](<https://a.b/c>) `--flag`"));
        assert_eq!(asked, ["a.b.c", "/tmp/x"]);
    }

    #[test]
    fn windows_documents_in_chat_keep_the_drive_and_line_range() {
        let text = r#"`C:\site\index.html` `D:/src/page.rs:4-7` `C:relative.html` `x://host/file`"#;
        let shown = linked(text, |words| Some(resolve("E:/chat", &place(words).path)));
        assert_eq!(
            shown,
            r#"[`C:\site\index.html`](<C:/site/index.html>) [`D:/src/page.rs:4-7`](<D:/src/page.rs:4-7>) `C:relative.html` `x://host/file`"#
        );
    }

    #[test]
    fn a_dollar_is_no_formula() {
        let of = |text: &str| linked(text, |_| None).into_owned();
        assert_eq!(
            of("**$15** and $4,577, `$HOME` and ``a`$b``, \\$1 https://a.b/$x"),
            "**\\$15** and \\$4,577, `$HOME` and ``a`$b``, \\$1 https://a.b/$x"
        );
        assert_eq!(of("$15"), "\\$15");
        assert_eq!(of("```sh\necho $A\n```\n$2"), "```sh\necho $A\n```\n\\$2");
        assert_eq!(of("не `закрыт $5"), "не `закрыт \\$5");
    }

    #[test]
    fn only_a_final_html_extension_is_a_browser_document() {
        for name in ["index.html", "notes.HTM", "x.xhtm", "/w/shop/x.XHTML"] {
            assert!(is_page(name));
        }
        for name in [
            "index.html.rs",
            "site.htm/notes",
            "html",
            "x.md",
            "x.html?foo",
        ] {
            assert!(!is_page(name));
        }
    }

    #[test]
    fn a_source_that_codex_cites_is_a_link() {
        assert_eq!(
            linked(
                "See :codex-file-citation{path=\"/w/a.js\" line=\"3\"} and :codex-file-citation{x}.",
                |_| None
            ),
            "See [a.js](</w/a.js>) and ."
        );
    }

    #[test]
    fn a_link_and_its_local_picture_are_different_addresses() {
        for (markup, outer, width) in [
            (
                r#"[![tea](cup.png "hot")](cart(1).md:2-5 "open")"#,
                Some("cart(1).md:2-5"),
                None,
            ),
            (
                r#"[ <iMg src="cup.png?mode=1" width="90px"> ](<order form.md#total>)"#,
                Some("order form.md#total"),
                Some(90.),
            ),
            (
                "[![tea](cup.png)](https://shop.example/cart)",
                Some("https://shop.example/cart"),
                None,
            ),
            ("[![tea](cup.png)](javascript:show(3))", None, None),
            ("<img width='NaN' src='cup.png'>", None, None),
            ("<img width=0 src='cup.png'>", None, None),
        ] {
            let parts = parts(markup).unwrap();
            let [Part::Pictures(row)] = parts.as_slice() else {
                panic!("{parts:?}")
            };
            assert_eq!(row.len(), 1);
            assert_eq!(row[0].path, "cup.png");
            assert_eq!(row[0].link.as_deref(), outer);
            assert_eq!(row[0].wide, width);
        }
        for address in [
            "https://shop.example/a.png",
            "//shop.example/a.png",
            "data:image/png,a.png",
            "file://shop.example/a.png",
        ] {
            assert_eq!(picture_path(address), None);
            assert!(parts(&format!("[![]({address})](cart.rs)")).is_none());
        }
    }

    #[test]
    fn pictures_stand_apart_from_words() {
        let of = |text: &str| {
            let parts = parts(text).unwrap_or_default().into_iter();
            parts
                .map(|p| match p {
                    Part::Words(range) => text[range].to_owned(),
                    Part::Pictures(row) => {
                        let row = row.iter().map(|p| match p.wide {
                            Some(wide) => format!("{}@{wide}", p.path),
                            None => p.path.clone(),
                        });
                        format!("[{}]", row.collect::<Vec<_>>().join(" "))
                    }
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            of("Before\n![one](a.png) ![](<b c.png>)\nafter `![](x.png)`"),
            ["Before", "[a.png b c.png]", "after `![](x.png)`"]
        );
        assert_eq!(
            of("- <p align=\"center\"><img src='shot (1).png' width=\"300\" alt=x></p>"),
            ["[shot (1).png@300]"]
        );
        assert_eq!(
            of("[![a](a.png \"t\")](https://x.y) end"),
            ["[a.png]", "end"]
        );
        // Those of the web are left to the words.
        assert_eq!(of("![](https://x.y/a.png)"), Vec::<String>::new());
        assert_eq!(parts("no pictures"), None);
    }
}
