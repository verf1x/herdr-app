//! Documents of Word and PowerPoint and notebooks, told in Markdown: their
//! words, tables and pictures, not their look on paper. After herdr-kit,
//! `src/office.rs` at a473c25 (MIT).

use crate::Why;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use regex::Regex;
use roxmltree::{Document, Node};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use zip::ZipArchive;

/// What a part of a document may take unpacked: a small file can hide gigabytes.
const PART: u64 = 64 << 20;
/// The words a step of a notebook has said, at most.
const SAID: usize = 20_000;

struct Pack {
    zip: ZipArchive<File>,
    /// Where its pictures go, for the page to show them.
    to: PathBuf,
}

/// What a part refers to by its id: an address, and whether it is outside.
type Links = HashMap<String, (String, bool)>;

impl Pack {
    fn open(path: &Path, to: &Path) -> Result<Self, Why> {
        let zip = ZipArchive::new(File::open(path)?).map_err(|_| Why::Locked)?;
        let to = to.to_owned();
        Ok(Self { zip, to })
    }

    fn bytes(&mut self, name: &str) -> Result<Vec<u8>, Why> {
        use zip::result::ZipError;
        let part = self.zip.by_name(name).map_err(|why| match why {
            ZipError::FileNotFound => Why::NotSuch,
            ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED) => Why::Locked,
            _ => Why::Damaged,
        })?;
        let size = part.size();
        if size > PART {
            return Err(Why::TooLarge);
        }
        // Never parse a prefix as the entire document. A corrupt entry can
        // also yield more data than its declared uncompressed length.
        let mut out = Vec::new();
        part.take(size + 1)
            .read_to_end(&mut out)
            .map_err(|_| Why::Damaged)?;
        if out.len() as u64 != size {
            return Err(Why::Damaged);
        }
        Ok(out)
    }

    fn text(&mut self, name: &str) -> Result<String, Why> {
        String::from_utf8(self.bytes(name)?).map_err(|_| Why::Damaged)
    }

    fn links(&mut self, part: &str) -> Links {
        let (folder, name) = part.rsplit_once('/').unwrap_or(("", part));
        let Ok(text) = self.text(&format!("{folder}/_rels/{name}.rels")) else {
            return Links::new();
        };
        let Ok(all) = Document::parse(&text) else {
            return Links::new();
        };
        let all = all.descendants().filter(|n| n.is("Relationship"));
        let link = |n: Node| {
            let (to, outside) = (n.attr("Target")?, n.attr("TargetMode") == Some("External"));
            let to = if outside {
                to.to_owned()
            } else {
                within(folder, to)
            };
            Some((n.attr("Id")?.to_owned(), (to, outside)))
        };
        all.filter_map(link).collect()
    }

    /// A picture of the document, put on the disk where the page can take it.
    fn picture(&mut self, name: &str, about: &str) -> String {
        let to = self.to.join(name.replace(['/', '\\'], "-"));
        if !to.exists() {
            let written = self.bytes(name).map(|bytes| keep(&to, &bytes));
            if written != Ok(true) {
                return String::new();
            }
        }
        format!("![{}](<{}>)", plain(about).replace('\n', " "), to.display())
    }
}

fn keep(to: &Path, bytes: &[u8]) -> bool {
    crate::preview::made(to.to_owned(), |part| Ok(fs::write(part, bytes)?)).is_ok()
}

fn within(folder: &str, to: &str) -> String {
    if let Some(to) = to.strip_prefix('/') {
        return to.into();
    }
    let mut all: Vec<&str> = folder.split('/').filter(|s| !s.is_empty()).collect();
    for part in to.split('/') {
        match part {
            ".." => _ = all.pop(),
            "." | "" => {}
            part => all.push(part),
        }
    }
    all.join("/")
}

/// Names without the prefixes the formats put before them.
trait Local<'a, 'i: 'a>: Sized {
    fn is(&self, name: &str) -> bool;
    fn attr(&self, name: &str) -> Option<&'a str>;
    fn child(&self, name: &str) -> Option<Node<'a, 'i>>;
    fn all(&self, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>>;
    /// `<w:b/>` and `<w:b w:val="1"/>`.
    fn has(&self, name: &str) -> bool;
    fn val(&self, name: &str) -> Option<&'a str>;
    fn words(&self) -> String;
}

impl<'a, 'i: 'a> Local<'a, 'i> for Node<'a, 'i> {
    fn is(&self, name: &str) -> bool {
        self.is_element() && self.tag_name().name() == name
    }

    fn attr(&self, name: &str) -> Option<&'a str> {
        let mut all = self.attributes();
        all.find(|a| a.name() == name).map(|a| a.value())
    }

    fn child(&self, name: &str) -> Option<Node<'a, 'i>> {
        self.children().find(|c| c.is(name))
    }

    fn all(&self, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
        self.children().filter(move |c| c.is(name))
    }

    fn has(&self, name: &str) -> bool {
        let off = |n: Node| matches!(n.attr("val"), Some("0" | "false" | "none"));
        self.child(name).is_some_and(|n| !off(n))
    }

    fn val(&self, name: &str) -> Option<&'a str> {
        self.child(name)?.attr("val")
    }

    fn words(&self) -> String {
        let all = self.descendants().filter(|n| n.is("t"));
        all.filter_map(|n| n.text()).collect()
    }
}

/// Words that Markdown would take for its own signs.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for letter in text.chars() {
        if "\\`*_[]<>|~$".contains(letter) {
            out.push('\\');
        }
        out.push(letter);
    }
    out
}

/// The same at the start of a line.
fn start(line: String) -> String {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let (number, rest) = line.split_at(digits);
    if digits > 0 && rest.starts_with(['.', ')']) {
        return format!("{number}\\{rest}");
    }
    match line.starts_with(['#', '-', '+', '=']) {
        true => format!("\\{line}"),
        false => line,
    }
}

#[derive(Clone, Copy, PartialEq, Default)]
struct Look {
    bold: bool,
    italic: bool,
    gone: bool,
}

enum Bit {
    Words {
        text: String,
        look: Look,
        link: Option<String>,
    },
    /// Markdown already.
    Ready(String),
}

/// Pieces of one line; neighbours that look the same become one.
#[derive(Default)]
struct Line(Vec<Bit>);

impl Line {
    fn add(&mut self, more: &str, look: Look, link: Option<&str>) {
        if let Some(Bit::Words {
            text,
            look: was,
            link: to,
        }) = self.0.last_mut()
            && *was == look
            && to.as_deref() == link
        {
            return text.push_str(more);
        }
        self.0.push(Bit::Words {
            text: more.into(),
            look,
            link: link.map(str::to_owned),
        });
    }

    fn ready(&mut self, text: String) {
        if !text.is_empty() {
            self.0.push(Bit::Ready(text));
        }
    }

    fn done(self) -> String {
        let bit = |bit: Bit| {
            let (text, look, link) = match bit {
                Bit::Ready(text) => return text,
                Bit::Words { text, look, link } => (text, look, link),
            };
            let body = text.trim();
            if body.is_empty() {
                return text;
            }
            // A mark beside a space is no mark.
            let (before, _) = text.split_at(text.len() - text.trim_start().len());
            let (_, after) = text.split_at(text.trim_end().len());
            let marks = [(look.gone, "~~"), (look.bold, "**"), (look.italic, "*")];
            let marks: Vec<&str> = marks.iter().filter(|m| m.0).map(|m| m.1).collect();
            let ends: String = marks.iter().rev().copied().collect();
            let inner = format!("{}{}{ends}", marks.concat(), plain(body));
            match link {
                Some(to) => {
                    let to = to.replace(['<', '>', '\n'], "");
                    format!("{before}[{inner}](<{to}>){after}")
                }
                None => format!("{before}{inner}{after}"),
            }
        };
        let all: String = self.0.into_iter().map(bit).collect();
        all.trim().to_owned()
    }
}

/// A table of ready cells; the first row is its head.
fn grid(rows: &[Vec<String>]) -> String {
    let wide = rows.iter().map(Vec::len).max().unwrap_or(0);
    if wide == 0 {
        return String::new();
    }
    let line = |row: &Vec<String>| {
        let cell = |n: usize| row.get(n).map_or(String::new(), |c| c.replace('\n', " "));
        format!(
            "| {} |",
            (0..wide).map(cell).collect::<Vec<_>>().join(" | ")
        )
    };
    let mut out = vec![line(&rows[0]), format!("|{}", " --- |".repeat(wide))];
    out.extend(rows[1..].iter().map(line));
    out.join("\n")
}

/// Whether it is an item of a list, and its Markdown.
type Block = (bool, String);

/// Blocks one under another; items of one list without a gap.
fn page(blocks: Vec<Block>) -> String {
    let (mut out, mut was) = (String::new(), false);
    for (item, text) in blocks.into_iter().filter(|b| !b.1.is_empty()) {
        if !out.is_empty() {
            out += if item && was { "\n" } else { "\n\n" };
        }
        out += &text;
        was = item;
    }
    out
}

fn joined(blocks: Vec<Block>, with: &str) -> String {
    let texts = blocks.into_iter().map(|b| b.1).filter(|t| !t.is_empty());
    texts.collect::<Vec<_>>().join(with)
}

// Word

struct Word {
    pack: Pack,
    links: Links,
    /// Styles that are headings, with their level.
    heads: HashMap<String, usize>,
    /// Styles that are items of a list: which, and how deep.
    items: HashMap<String, (String, usize)>,
    /// Lists that are counted.
    counted: HashMap<(String, usize), bool>,
    counts: HashMap<(String, usize), usize>,
}

pub fn document(path: &Path, to: &Path) -> Result<String, Why> {
    let mut pack = Pack::open(path, to)?;
    let text = pack.text("word/document.xml")?;
    let all = Document::parse(&text).map_err(|_| Why::Damaged)?;
    let mut word = Word {
        links: pack.links("word/document.xml"),
        pack,
        heads: HashMap::new(),
        items: HashMap::new(),
        counted: HashMap::new(),
        counts: HashMap::new(),
    };
    word.styles();
    word.numbers();
    let mut notes = word.notes();
    let body = all.root_element().child("body").ok_or(Why::Damaged)?;
    let mut blocks = word.blocks(body);
    notes.sort_by_key(|n| n.0.parse::<i64>().unwrap_or(0));
    if !notes.is_empty() {
        blocks.push((false, "---".into()));
        blocks.extend(
            notes
                .into_iter()
                .map(|(n, s)| (false, format!("\\[{n}\\] {s}"))),
        );
    }
    Ok(page(blocks))
}

impl Word {
    /// Which styles are headings, by the level the document gives them.
    fn styles(&mut self) {
        let Ok(text) = self.pack.text("word/styles.xml") else {
            return;
        };
        let Ok(all) = Document::parse(&text) else {
            return;
        };
        for style in all.descendants().filter(|n| n.is("style")) {
            let Some(id) = style.attr("styleId") else {
                continue;
            };
            let name = style.val("name").unwrap_or("").to_lowercase();
            let look = style.child("pPr");
            // A list may be a style of its own.
            let item = look.and_then(|l| l.child("numPr"));
            if let Some((item, list)) = item.and_then(|i| Some((i, i.val("numId")?))) {
                let deep = item.val("ilvl").and_then(|n| n.parse().ok());
                self.items
                    .insert(id.into(), (list.into(), deep.unwrap_or(0)));
            }
            let level = match name.as_str() {
                "title" => Some(1),
                name => name.strip_prefix("heading ").and_then(|n| n.parse().ok()),
            };
            let own = || {
                look?
                    .val("outlineLvl")?
                    .parse::<usize>()
                    .ok()
                    .map(|n| n + 1)
            };
            let level = level.or_else(own).filter(|n| (1..=9).contains(n));
            if let Some(level) = level {
                self.heads.insert(id.into(), level.min(6));
            }
        }
    }

    /// Which lists are counted, by their number and depth.
    fn numbers(&mut self) {
        let Ok(text) = self.pack.text("word/numbering.xml") else {
            return;
        };
        let Ok(all) = Document::parse(&text) else {
            return;
        };
        let mut kinds: HashMap<(&str, usize), bool> = HashMap::new();
        for kind in all.descendants().filter(|n| n.is("abstractNum")) {
            for level in kind.all("lvl") {
                let marks = level.val("numFmt").unwrap_or("bullet");
                let deep = level.attr("ilvl").and_then(|n| n.parse().ok());
                if let (Some(id), Some(deep)) = (kind.attr("abstractNumId"), deep) {
                    kinds.insert((id, deep), !matches!(marks, "bullet" | "none"));
                }
            }
        }
        for list in all.descendants().filter(|n| n.is("num")) {
            let (Some(id), Some(kind)) = (list.attr("numId"), list.val("abstractNumId")) else {
                continue;
            };
            for deep in 0..9 {
                let counted = kinds.get(&(kind, deep)).copied().unwrap_or(false);
                self.counted.insert((id.into(), deep), counted);
            }
        }
    }

    fn notes(&mut self) -> Vec<(String, String)> {
        let Ok(text) = self.pack.text("word/footnotes.xml") else {
            return vec![];
        };
        let Ok(all) = Document::parse(&text) else {
            return vec![];
        };
        // Those with a type are the lines between notes and text.
        let notes = all.root_element();
        let notes = notes.all("footnote").filter(|n| n.attr("type").is_none());
        let note = |note: Node| {
            let words = page(self.blocks(note)).replace('\n', " ");
            Some((note.attr("id")?.to_owned(), words))
        };
        notes.filter_map(note).collect()
    }

    fn blocks(&mut self, at: Node) -> Vec<Block> {
        let mut out = vec![];
        for node in at.children().filter(Node::is_element) {
            match node.tag_name().name() {
                "p" => out.push(self.paragraph(node)),
                "tbl" => out.push((false, self.table(node))),
                "sdt" => {
                    if let Some(inner) = node.child("sdtContent") {
                        out.extend(self.blocks(inner));
                    }
                }
                "ins" | "smartTag" | "customXml" => out.extend(self.blocks(node)),
                _ => {}
            }
        }
        out
    }

    fn paragraph(&mut self, paragraph: Node) -> Block {
        let mut line = Line::default();
        self.words(paragraph, None, &mut line);
        let text = line.done();
        if text.is_empty() {
            return (false, text);
        }
        let look = paragraph.child("pPr");
        let style = look.and_then(|l| l.val("pStyle"));
        let own = || {
            let level = look?.val("outlineLvl")?.parse::<usize>().ok()?;
            (level < 6).then_some(level + 1)
        };
        let head = style.and_then(|s| self.heads.get(s).copied());
        if let Some(level) = head.or_else(own) {
            let text = text.replace('\n', " ").replace("**", "");
            return (false, format!("{} {text}", "#".repeat(level)));
        }
        let item = look.and_then(|l| l.child("numPr")).map(|item| {
            let deep = item.val("ilvl").and_then(|n| n.parse().ok());
            let list = item.val("numId").unwrap_or_default().to_owned();
            (list, deep.unwrap_or(0))
        });
        let item = item.or_else(|| self.items.get(style?).cloned());
        if let Some((list, deep)) = item.filter(|i| i.0 != "0") {
            let deep = deep.min(8);
            // Those below begin anew.
            self.counts.retain(|k, _| k.0 != list || k.1 <= deep);
            let key = (list, deep);
            let mark = match self.counted.get(&key).copied().unwrap_or(false) {
                true => {
                    let count = self.counts.entry(key).or_default();
                    *count += 1;
                    format!("{count}.")
                }
                false => "-".into(),
            };
            let text = text.replace('\n', " ");
            return (true, format!("{}{mark} {text}", "    ".repeat(deep)));
        }
        let lines = text.split('\n').map(|l| start(l.to_owned()));
        (false, lines.collect::<Vec<_>>().join("  \n"))
    }

    fn words(&mut self, at: Node, link: Option<&str>, line: &mut Line) {
        for node in at.children().filter(Node::is_element) {
            match node.tag_name().name() {
                "r" => self.run(node, link, line),
                "hyperlink" => {
                    let to = node.attr("id").and_then(|id| self.links.get(id));
                    let to = to.filter(|l| l.1).map(|l| l.0.clone());
                    self.words(node, to.as_deref().or(link), line);
                }
                "oMath" | "oMathPara" => {
                    let look = Look {
                        italic: true,
                        ..Look::default()
                    };
                    line.add(&node.words(), look, None);
                }
                "pPr" | "del" | "moveFrom" => {}
                _ => self.words(node, link, line),
            }
        }
    }

    fn run(&mut self, run: Node, link: Option<&str>, line: &mut Line) {
        let is = |name: &str| run.child("rPr").is_some_and(|l| l.has(name));
        let look = Look {
            bold: is("b"),
            italic: is("i"),
            gone: is("strike"),
        };
        for node in run.children().filter(Node::is_element) {
            match node.tag_name().name() {
                "t" => line.add(node.text().unwrap_or(""), look, link),
                "tab" => line.add(" ", look, link),
                "br" | "cr" => line.add("\n", Look::default(), None),
                "noBreakHyphen" => line.add("-", look, link),
                "footnoteReference" => {
                    if let Some(id) = node.attr("id") {
                        line.ready(format!("\\[{id}\\]"));
                    }
                }
                "drawing" | "pict" | "object" => self.drawing(node, line),
                "AlternateContent" => {
                    if let Some(choice) = node.child("Choice") {
                        self.drawing(choice, line);
                    }
                }
                _ => {}
            }
        }
    }

    /// Pictures, and the words of text boxes.
    fn drawing(&mut self, at: Node, line: &mut Line) {
        if let Some(inner) = at.descendants().find(|n| n.is("txbxContent")) {
            let text = joined(self.blocks(inner), "\n");
            if !text.is_empty() {
                line.ready(format!("\n{text}\n"));
            }
            return;
        }
        let about = at.descendants().filter(|n| n.is("docPr"));
        let about = about.filter_map(|n| n.attr("descr")).next().unwrap_or("");
        let pictures = at.descendants();
        for picture in pictures.filter(|n| n.is("blip") || n.is("imagedata")) {
            let id = picture.attr("embed").or_else(|| picture.attr("id"));
            let link = id.and_then(|id| self.links.get(id));
            if let Some((to, false)) = link.cloned() {
                line.ready(self.pack.picture(&to, about));
            }
        }
    }

    fn table(&mut self, table: Node) -> String {
        let mut rows = vec![];
        for row in table.all("tr") {
            let mut cells = vec![];
            for cell in row.all("tc") {
                cells.push(joined(self.blocks(cell), " "));
                let span = cell.child("tcPr").and_then(|l| l.val("gridSpan"));
                let span: usize = span.and_then(|n| n.parse().ok()).unwrap_or(1);
                cells.extend((1..span.min(60)).map(|_| String::new()));
            }
            rows.push(cells);
        }
        // A frame around words is no table.
        match &mut rows[..] {
            [one] if one.len() == 1 => one.remove(0),
            rows => grid(rows),
        }
    }
}

// PowerPoint

pub fn slides(path: &Path, to: &Path) -> Result<String, Why> {
    let mut pack = Pack::open(path, to)?;
    let text = pack.text("ppt/presentation.xml")?;
    let all = Document::parse(&text).map_err(|_| Why::Damaged)?;
    let links = pack.links("ppt/presentation.xml");
    let slides = all.descendants().filter(|n| n.is("sldId"));
    // It has an id of its own as well, without a prefix.
    let link = |n: Node| {
        let mut ids = n.attributes().filter(|a| a.name() == "id");
        let id = ids.find(|a| a.namespace().is_some())?;
        Some(links.get(id.value())?.0.clone())
    };
    let mut out = vec![];
    for (n, name) in slides.filter_map(link).enumerate() {
        let text = match pack.text(&name) {
            Ok(text) => text,
            Err(Why::TooLarge) => return Err(Why::TooLarge),
            Err(_) => continue,
        };
        let Ok(slide) = Document::parse(&text) else {
            continue;
        };
        let links = pack.links(&name);
        let mut told = Slide::default();
        if let Some(shapes) = slide.descendants().find(|n| n.is("spTree")) {
            told.shapes(&mut pack, &links, shapes);
        }
        if n > 0 {
            out.push((false, "---".into()));
        }
        let title = told.title.replace('\n', " ");
        out.push((
            false,
            format!("## {}. {title}", n + 1).trim_end().to_owned(),
        ));
        out.extend(told.blocks);
        // What the speaker meant to say.
        let notes = links.values().find(|l| l.0.contains("notesSlide"));
        let notes = notes.and_then(|l| pack.text(&l.0).ok());
        if let Some(Ok(notes)) = notes.as_deref().map(Document::parse) {
            let shapes = notes.descendants().filter(|n| n.is("sp"));
            let shapes = shapes.filter(|n| place(*n) == Some("body"));
            let lines = shapes.flat_map(|n| lines(n, &links));
            let lines: Vec<_> = lines.map(|l| format!("> {}", l.1)).collect();
            out.push((false, lines.join("\n>\n")));
        }
    }
    match out.is_empty() {
        true => Err(Why::Empty),
        false => Ok(page(out)),
    }
}

/// What place of the slide a shape takes: “title”, “body”… None: it stands on
/// its own.
fn place<'a>(shape: Node<'a, '_>) -> Option<&'a str> {
    let about = shape.child("nvSpPr")?;
    let place = about.descendants().find(|n| n.is("ph"))?;
    Some(place.attr("type").unwrap_or("body"))
}

/// Paragraphs of a shape or a cell, with their depth.
fn lines(at: Node, links: &Links) -> Vec<(usize, String)> {
    let paragraph = |paragraph: Node| {
        let mut line = Line::default();
        for run in paragraph.children().filter(Node::is_element) {
            match run.tag_name().name() {
                "r" | "fld" => {
                    let look = run.child("rPr");
                    let is = |name: &str| {
                        let value = look.and_then(|l| l.attr(name));
                        value.is_some_and(|v| v != "0" && v != "noStrike")
                    };
                    let to = look.and_then(|l| l.child("hlinkClick")?.attr("id"));
                    let to = to.and_then(|id| links.get(id)).filter(|l| l.1);
                    let look = Look {
                        bold: is("b"),
                        italic: is("i"),
                        gone: is("strike"),
                    };
                    line.add(&run.words(), look, to.map(|l| l.0.as_str()));
                }
                "br" => line.add(" ", Look::default(), None),
                _ => {}
            }
        }
        let deep = paragraph.child("pPr").and_then(|l| l.attr("lvl"));
        let deep = deep.and_then(|n| n.parse().ok()).unwrap_or(0);
        Some((deep, line.done())).filter(|l| !l.1.is_empty())
    };
    let all = at.descendants().filter(|n| n.is("p"));
    all.filter_map(paragraph).collect()
}

#[derive(Default)]
struct Slide {
    title: String,
    blocks: Vec<Block>,
}

impl Slide {
    fn shapes(&mut self, pack: &mut Pack, links: &Links, at: Node) {
        for node in at.children().filter(Node::is_element) {
            match node.tag_name().name() {
                "sp" => self.shape(node, lines(node, links)),
                "pic" => {
                    let about = node.descendants().find(|n| n.is("cNvPr"));
                    let about = about.and_then(|n| n.attr("descr")).unwrap_or("");
                    let picture = node.descendants().find(|n| n.is("blip"));
                    let link = picture.and_then(|n| links.get(n.attr("embed")?));
                    if let Some((to, false)) = link {
                        self.blocks.push((false, pack.picture(to, about)));
                    }
                }
                "graphicFrame" => {
                    if let Some(table) = node.descendants().find(|n| n.is("tbl")) {
                        let cell = |cell| {
                            let lines = lines(cell, links).into_iter().map(|l| l.1);
                            lines.collect::<Vec<_>>().join(" ")
                        };
                        let rows = table.all("tr").map(|r| r.all("tc").map(cell).collect());
                        let rows: Vec<Vec<String>> = rows.collect();
                        self.blocks.push((false, grid(&rows)));
                    }
                }
                "grpSp" => self.shapes(pack, links, node),
                "AlternateContent" => {
                    if let Some(choice) = node.child("Choice") {
                        self.shapes(pack, links, choice);
                    }
                }
                _ => {}
            }
        }
    }

    fn shape(&mut self, shape: Node, lines: Vec<(usize, String)>) {
        let texts = lines.iter().map(|l| l.1.replace("**", ""));
        match place(shape) {
            Some("title" | "ctrTitle") if self.title.is_empty() => {
                self.title = texts.collect::<Vec<_>>().join(" ");
            }
            Some("sldNum" | "dt" | "ftr" | "hdr") => {}
            Some("body" | "obj") if lines.len() > 1 => {
                let item = |(deep, text)| (true, format!("{}- {text}", "    ".repeat(deep)));
                self.blocks.extend(lines.into_iter().map(item));
            }
            _ => {
                let lines = lines.into_iter().map(|l| (false, start(l.1)));
                self.blocks.extend(lines);
            }
        }
    }
}

// Notebooks

fn fence(language: &str, text: &str) -> String {
    let mut marks = "```".to_owned();
    while text.contains(&marks) {
        marks.push('`');
    }
    format!("{marks}{language}\n{}\n{marks}", text.trim_end())
}

/// Text comes as lines or in one piece.
fn text_of(value: &Value) -> String {
    match value {
        Value::Array(all) => all.iter().filter_map(Value::as_str).collect(),
        value => value.as_str().unwrap_or("").to_owned(),
    }
}

pub fn notebook(book: &[u8], to: &Path) -> Result<String, Why> {
    let book: Value = serde_json::from_slice(book).map_err(|_| Why::Damaged)?;
    let colours = Regex::new("\u{1b}\\[[0-9;]*[A-Za-z]").expect("a pattern");
    let about = &book["metadata"];
    let language = about["kernelspec"]["language"].as_str();
    let language = language.or(about["language_info"]["name"].as_str());
    let language = language.unwrap_or("python");
    // Read every worksheet of an older notebook in order. A modern file
    // may also have a stale copy of the sheets alongside its top-level cells.
    let cells = book["cells"].as_array();
    let older = book["worksheets"].as_array().filter(|_| cells.is_none());
    let older = older
        .into_iter()
        .flatten()
        .filter_map(|s| s["cells"].as_array());
    let mut sheets = cells.into_iter().chain(older).peekable();
    sheets.peek().ok_or(Why::NotSuch)?;
    let (mut out, mut count) = (vec![], 0);
    for cell in sheets.flatten() {
        let source = match &cell["source"] {
            Value::Null => text_of(&cell["input"]),
            source => text_of(source),
        };
        if cell["cell_type"] != "code" {
            out.push((false, source.trim().to_owned()));
            continue;
        }
        if !source.trim().is_empty() {
            out.push((false, fence(language, &source)));
        }
        for told in cell["outputs"].as_array().into_iter().flatten() {
            let data = match told["data"].is_object() {
                true => &told["data"],
                false => told,
            };
            let picture = drawn(data, to, &mut count);
            let text = || said(told, data, &colours);
            out.push((false, picture.unwrap_or_else(text)));
        }
    }
    Ok(page(out))
}

/// A picture that a step has made, put on the disk.
fn drawn(data: &Value, to: &Path, count: &mut usize) -> Option<String> {
    let kinds = [
        ("image/png", "png"),
        ("image/jpeg", "jpg"),
        ("image/svg+xml", "svg"),
        ("png", "png"),
    ];
    let (kind, end) = kinds.into_iter().find(|(k, _)| !data[*k].is_null())?;
    let text = text_of(&data[kind]);
    let bytes = match end {
        "svg" => text.into_bytes(),
        _ => STANDARD
            .decode(text.split_whitespace().collect::<String>())
            .ok()?,
    };
    *count += 1;
    let file = to.join(format!("{count}.{end}"));
    let there = file.exists() || keep(&file, &bytes);
    there.then(|| format!("![](<{}>)", file.display()))
}

fn said(told: &Value, data: &Value, colours: &Regex) -> String {
    let ready = text_of(&data["text/markdown"]);
    if !ready.is_empty() {
        return ready;
    }
    let text = match (&told["traceback"], &told["text"]) {
        (Value::Array(lines), _) => {
            let lines: Vec<_> = lines.iter().filter_map(Value::as_str).collect();
            lines.join("\n")
        }
        (_, Value::Null) => text_of(&data["text/plain"]),
        (_, text) => text_of(text),
    };
    if text.trim().is_empty() {
        return String::new();
    }
    let text = colours.replace_all(&text, "");
    match text.char_indices().nth(SAID) {
        Some((end, _)) => fence("", &format!("{}\n…", &text[..end])),
        None => fence("", &text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;
    use tempfile::{TempDir, tempdir};
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    fn pack(root: &TempDir, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let path = root.path().join(name);
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        for (name, text) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    const NAMES: &str = "xmlns:w='w' xmlns:r='r' xmlns:a='a' xmlns:wp='wp' xmlns:m='m'";

    fn run(text: &str) -> String {
        format!("<w:r><w:t xml:space='preserve'>{text}</w:t></w:r>")
    }

    fn line(text: &str) -> String {
        format!("<w:p>{}</w:p>", run(text))
    }

    fn styled(look: &str, text: &str) -> String {
        format!("<w:p><w:pPr>{look}</w:pPr>{}</w:p>", run(text))
    }

    #[test]
    fn a_word_document_keeps_its_headings_lists_tables_and_pictures() {
        let root = tempdir().unwrap();
        let cell = |look: &str, text: &str| format!("<w:tc>{look}{}</w:tc>", line(text));
        let item = |deep: usize, text: &str| {
            let look = format!("<w:numPr><w:ilvl w:val='{deep}'/><w:numId w:val='1'/></w:numPr>");
            styled(&look, text)
        };
        let body = [
            styled("<w:pStyle w:val='H'/>", "Report"),
            format!(
                "<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Al</w:t></w:r>\
                 <w:r><w:rPr><w:b/></w:rPr><w:t xml:space='preserve'>l </w:t></w:r>{}\
                 <w:hyperlink r:id='l'>{}</w:hyperlink>\
                 <w:del><w:r><w:delText>gone</w:delText></w:r></w:del></w:p>",
                run("2*3 and "),
                run("the site"),
            ),
            item(0, "one"),
            item(1, "deep"),
            styled("<w:pStyle w:val='L'/>", "two"),
            format!(
                "<w:tbl><w:tr>{}{}</w:tr><w:tr>{}</w:tr></w:tbl>",
                cell("", "a"),
                cell("", "b|c"),
                cell("<w:tcPr><w:gridSpan w:val='2'/></w:tcPr>", "1"),
            ),
            // A frame, not a table.
            format!("<w:tbl><w:tr>{}</w:tr></w:tbl>", cell("", "framed")),
            "<w:p><w:r><w:drawing><wp:docPr descr='A plan'/><a:blip r:embed='p'/>\
             </w:drawing></w:r></w:p>"
                .into(),
            line("1. no list"),
            "<w:p><m:oMath><m:r><m:t>x=1</m:t></m:r></m:oMath>\
             <w:r><w:footnoteReference w:id='2'/></w:r></w:p>"
                .into(),
        ];
        let body = body.concat();
        let numbers = "<w:abstractNum w:abstractNumId='7'>\
             <w:lvl w:ilvl='0'><w:numFmt w:val='decimal'/></w:lvl></w:abstractNum>\
             <w:num w:numId='1'><w:abstractNumId w:val='7'/></w:num>";
        let styles = "<w:style w:styleId='H'><w:name w:val='heading 1'/></w:style>\
             <w:style w:styleId='L'><w:name w:val='List Number'/><w:pPr><w:numPr>\
             <w:numId w:val='1'/></w:numPr></w:pPr></w:style>";
        let path = pack(
            &root,
            "a.docx",
            &[
                (
                    "word/document.xml",
                    &format!("<w:document {NAMES}><w:body>{body}</w:body></w:document>"),
                ),
                (
                    "word/styles.xml",
                    &format!("<w:styles {NAMES}>{styles}</w:styles>"),
                ),
                (
                    "word/numbering.xml",
                    &format!("<w:numbering {NAMES}>{numbers}</w:numbering>"),
                ),
                (
                    "word/footnotes.xml",
                    &format!(
                        "<w:footnotes {NAMES}><w:footnote w:id='2'>{}</w:footnote></w:footnotes>",
                        line("a note")
                    ),
                ),
                (
                    "word/_rels/document.xml.rels",
                    "<R><Relationship Id='l' Target='https://a.b' TargetMode='External'/>\
                     <Relationship Id='p' Target='media/i.png'/></R>",
                ),
                ("word/media/i.png", "png"),
            ],
        );
        let to = root.path().join("parts");
        fs::create_dir(&to).unwrap();
        let picture = to.join("word-media-i.png");
        assert_eq!(
            document(&path, &to).unwrap(),
            format!(
                "# Report\n\n**All** 2\\*3 and [the site](<https://a.b>)\n\n\
                 1. one\n    - deep\n2. two\n\n\
                 | a | b\\|c |\n| --- | --- |\n| 1 |  |\n\nframed\n\n\
                 ![A plan](<{}>)\n\n1\\. no list\n\n*x=1*\\[2\\]\n\n---\n\n\\[2\\] a note",
                picture.display()
            )
        );
        assert_eq!(fs::read(picture).unwrap(), b"png");
        let other = pack(&root, "b.docx", &[("x", "")]);
        assert_eq!(document(&other, &to), Err(Why::NotSuch));
        let broken = pack(&root, "c.docx", &[("word/document.xml", "<w")]);
        assert_eq!(document(&broken, &to), Err(Why::Damaged));
        let locked = root.path().join("d.docx");
        fs::write(&locked, b"\xd0\xcf\x11\xe0").unwrap();
        assert_eq!(document(&locked, &to), Err(Why::Locked));
    }

    #[test]
    fn slides_come_in_the_order_of_the_show() {
        let root = tempdir().unwrap();
        let slide = |title: &str| {
            format!(
                "<p:sld xmlns:p='p' xmlns:a='a'><p:cSld><p:spTree>\
                 <p:sp><p:nvSpPr><p:nvPr><p:ph type='title'/></p:nvPr></p:nvSpPr>\
                 <p:txBody><a:p><a:r><a:t>{title}</a:t></a:r></a:p></p:txBody></p:sp>\
                 <p:sp><p:nvSpPr><p:nvPr><p:ph idx='1'/></p:nvPr></p:nvSpPr><p:txBody>\
                 <a:p><a:r><a:t>one</a:t></a:r></a:p>\
                 <a:p><a:pPr lvl='1'/><a:r><a:t>two</a:t></a:r></a:p></p:txBody></p:sp>\
                 </p:spTree></p:cSld></p:sld>"
            )
        };
        let notes = "<p:notes xmlns:p='p' xmlns:a='a'><p:sp><p:nvSpPr><p:nvPr>\
             <p:ph type='body'/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>say it</a:t>\
             </a:r></a:p></p:txBody></p:sp></p:notes>";
        let path = pack(
            &root,
            "a.pptx",
            &[
                (
                    "ppt/presentation.xml",
                    "<p:presentation xmlns:p='p' xmlns:r='r'><p:sldIdLst>\
                     <p:sldId id='256' r:id='b'/><p:sldId id='257' r:id='a'/>\
                     </p:sldIdLst></p:presentation>",
                ),
                (
                    "ppt/_rels/presentation.xml.rels",
                    "<R><Relationship Id='a' Target='slides/slide1.xml'/>\
                     <Relationship Id='b' Target='/ppt/slides/slide2.xml'/></R>",
                ),
                (
                    "ppt/slides/_rels/slide2.xml.rels",
                    "<R><Relationship Id='n' Target='../notesSlides/notesSlide1.xml'/></R>",
                ),
                ("ppt/notesSlides/notesSlide1.xml", notes),
                ("ppt/slides/slide1.xml", &slide("The end")),
                ("ppt/slides/slide2.xml", &slide("The start")),
            ],
        );
        assert_eq!(
            slides(&path, root.path()).unwrap(),
            "## 1. The start\n\n- one\n    - two\n\n> say it\n\n---\n\n\
             ## 2. The end\n\n- one\n    - two"
        );
    }

    #[test]
    fn an_old_notebook_keeps_every_sheet_in_order() {
        let home = tempdir().unwrap();
        let data = json!({"worksheets":[
            {"cells":[{"cell_type":"code","input":["price = 20"],"outputs":[{"text":"20"}]}]},
            {"cells":[]},
            {"cells":[{"cell_type":"markdown","source":"# Market"},{"cell_type":"code","input":"price = 100","outputs":[{"text":"100"}]}]}
        ]});
        let page = notebook(data.to_string().as_bytes(), home.path()).unwrap();
        assert_eq!(
            page,
            "```python\nprice = 20\n```\n\n```\n20\n```\n\n# Market\n\n```python\nprice = 100\n```\n\n```\n100\n```"
        );
        let modern = json!({"cells":[{"cell_type":"markdown","source":"# New"}],"worksheets":data["worksheets"]});
        assert_eq!(
            notebook(modern.to_string().as_bytes(), home.path()).unwrap(),
            "# New"
        );
    }

    #[test]
    fn a_text_box_keeps_its_literal_words_and_ignores_deleted_runs() {
        let root = tempdir().unwrap();
        let text = format!(
            "<w:document {NAMES}><w:body><w:p><w:r><w:pict><w:txbxContent>{}</w:txbxContent></w:pict></w:r></w:p><w:p><w:r><w:rPr><w:i/></w:rPr><w:t>coffee </w:t></w:r><w:del>{}</w:del><w:r><w:rPr><w:strike/></w:rPr><w:t>220</w:t></w:r></w:p></w:body></w:document>",
            line("1. *2*"),
            run("old")
        );
        let path = pack(&root, "shop.docm", &[("word/document.xml", &text)]);
        assert_eq!(
            document(&path, root.path()).unwrap(),
            "1\\. \\*2\\*\n\n*coffee* ~~220~~"
        );
    }

    #[test]
    fn a_large_part_is_rejected_before_it_can_be_parsed_as_a_document() {
        let root = tempdir().unwrap();
        let path = root.path().join("shop.docx");
        let mut archive = zip::ZipWriter::new(File::create(&path).unwrap());
        archive
            .start_file(
                "word/document.xml",
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
        let body = format!(
            "<w:document {NAMES}><w:body>{}</w:body></w:document>",
            line("just the prefix")
        );
        archive.write_all(body.as_bytes()).unwrap();
        std::io::copy(
            &mut std::io::repeat(b' ').take(PART + 1 - body.len() as u64),
            &mut archive,
        )
        .unwrap();
        archive.finish().unwrap();
        assert!(path.metadata().unwrap().len() < 1 << 20);
        assert_eq!(document(&path, root.path()), Err(Why::TooLarge));
    }

    #[test]
    fn a_notebook_shows_its_code_and_what_it_said() {
        let root = tempdir().unwrap();
        let path = root.path().join("a.ipynb");
        let book = json!({
            "metadata": {"kernelspec": {"language": "python"}},
            "cells": [
                {"cell_type": "markdown", "source": ["# Study\n", "text"]},
                {"cell_type": "code", "source": "print(1)", "outputs": [
                    {"output_type": "stream", "text": ["1\n"]},
                    {"output_type": "display_data",
                     "data": {"image/png": "cG5n\n", "text/plain": "<Figure>"}},
                    {"output_type": "error", "traceback": ["\u{1b}[31mValueError\u{1b}[0m"]},
                    {"output_type": "stream", "text": "a".repeat(SAID + 1)},
                ]},
            ],
        });
        fs::write(&path, book.to_string()).unwrap();
        let told = notebook(&fs::read(&path).unwrap(), root.path()).unwrap();
        let picture = root.path().join("1.png");
        let start = format!(
            "# Study\ntext\n\n```python\nprint(1)\n```\n\n```\n1\n```\n\n\
             ![](<{}>)\n\n```\nValueError\n```\n\n```\na",
            picture.display()
        );
        assert!(told.starts_with(&start), "{told:.300}");
        assert!(told.ends_with("a\n…\n```"));
        assert_eq!(fs::read(picture).unwrap(), b"png");
        // The older kind.
        let book = json!({"worksheets": [{"cells": [
            {"cell_type": "code", "input": ["a = 1"], "outputs": []},
        ]}]});
        fs::write(&path, book.to_string()).unwrap();
        let told = notebook(&fs::read(&path).unwrap(), root.path()).unwrap();
        assert_eq!(told, "```python\na = 1\n```");
        fs::write(&path, "{}").unwrap();
        assert_eq!(
            notebook(&fs::read(&path).unwrap(), root.path()),
            Err(Why::NotSuch)
        );
    }
}
