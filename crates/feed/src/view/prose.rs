//! The words of the agent: Markdown, code, tables, with their links and pictures.

use super::bits::*;
use super::pictures::Shot;
use super::*;
use crate::code::{self, Lang, Open};
use crate::drawings::{self, Drawing, Drawings};
use crate::places::{Leads, Picture};
use crate::prints::{Prints, Room, Seen};
use crate::rows::beginning;
use crate::words::{Of, is_table};
use gpui::{ElementId, HighlightStyle, ImageSource, StyleRefinement};
use gpui_base::text::{CodeBlock, TextView, TextViewMotion, TextViewState};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

/// Items whose words are kept ready; more are not on a screen at once.
const KEPT: usize = 200;
/// A path that was not on the disk is looked for again.
const AGAIN: Duration = Duration::from_secs(15);
/// Around a diagram.
const AIR: f32 = 16.;
const FADE: Duration = Duration::from_millis(420);

type Highlighter = Arc<dyn Fn(&CodeBlock) -> Vec<(Range<usize>, HighlightStyle)> + Send + Sync>;

/// What the pieces on screen look like: made once, not at every frame.
pub(super) struct Prose {
    /// Addresses that links of a page name.
    named: String,
    items: HashMap<String, HashMap<u32, Shown>>,
    /// What each piece of a code block goes on from.
    opens: HashMap<String, HashMap<u32, Open>>,
    paints: HashMap<(Lang, Open, bool), Highlighter>,
    places: Places,
    /// Large replies must use the same parsed document in the hidden
    /// measurement and the first visible frame, despite different view ids.
    pub(super) measuring: bool,
    prepared: HashMap<ElementId, Prepared>,
}

struct Prepared {
    text: SharedString,
    state: gpui::Entity<TextViewState>,
    _changed: Subscription,
    seen: bool,
}

#[derive(Clone)]
pub(super) enum Bit {
    /// And where they begin in the piece.
    Words(
        SharedString,
        usize,
        Option<Arc<Source>>,
        Option<Arc<super::math::Syntax>>,
    ),
    Pictures(Vec<Picture>),
}

/// Extra bytes before a file offset, in order. Even a paragraph with
/// links uses the original file as its only source for quotations.
pub(super) struct Source {
    pub len: usize,
    additions: Vec<(usize, usize)>,
}

impl Source {
    pub fn file(&self, range: Range<usize>) -> Range<usize> {
        let back = |mut at: usize| {
            for &(start, extra) in &self.additions {
                if at <= start {
                    break;
                }
                at -= extra.min(at - start);
            }
            at.min(self.len)
        };
        back(range.start)..back(range.end)
    }

    pub fn view(&self, range: Range<usize>) -> Range<usize> {
        // Exclude the additions at the boundaries of the highlight.
        let shift = |at: usize, end: bool| {
            let extra: usize = self
                .additions
                .iter()
                .take_while(|&&(n, _)| n < at || (n == at && !end))
                .map(|&(_, len)| len)
                .sum();
            at + extra
        };
        shift(range.start, false)..shift(range.end, true)
    }
}

struct Shown {
    len: usize,
    bits: Arc<[Bit]>,
    /// Paths in it that are not known to be on the disk: it is made anew when
    /// more of them are found, or after a while.
    waits: Option<(u32, Instant)>,
}

/// Which paths of the text are on the disk.
struct Places {
    folder: String,
    /// Of a page: its project, where "/" of a link is looked for first.
    root: Option<String>,
    known: HashMap<String, Option<places::Place>>,
    /// To be looked for.
    asked: HashSet<String>,
    looks: bool,
    /// Grows as more are found.
    found: u32,
}

impl Places {
    /// The whole path, if it is known. `waits`: whether it is not.
    fn stands(&mut self, words: &str, waits: &mut bool) -> Option<places::Place> {
        if let Some(Some(path)) = self.known.get(words) {
            return Some(path.clone());
        }
        *waits = true;
        self.asked.insert(words.to_owned());
        None
    }
}

/// Where a path of a page is: beside it, or in its project, where "/" of a site begins.
fn find_from(folder: &str, root: Option<&str>, path: &str) -> Option<String> {
    if places::windows_path(path) {
        return find(folder, path);
    }
    let in_root = || {
        let whole = places::resolve(root?, path.trim_start_matches('/'));
        std::path::Path::new(&whole).exists().then_some(whole)
    };
    match path.starts_with('/') {
        true => in_root().or_else(|| find(folder, path)),
        false => find(folder, path).or_else(in_root),
    }
}

/// Where a path of an answer is: in the folder of the thread, in the root of
/// its checkout, or from the home folder.
pub(super) fn find(folder: &str, path: &str) -> Option<String> {
    let there = |folder: &str| {
        let whole = places::resolve(folder, path);
        std::path::Path::new(&whole).exists().then_some(whole)
    };
    if places::absolute(path) || path.starts_with("~/") {
        return there("/");
    }
    there(folder).or_else(|| {
        let mut above = std::path::Path::new(folder).ancestors();
        let root = above.find(|f| f.join(".git").exists())?;
        there(root.to_str().filter(|r| *r != folder)?)
    })
}

impl Prose {
    pub(super) fn visual_links(&mut self, source: &str) -> String {
        let mut waits = false;
        places::with_links(
            places::citations(source),
            |words| self.places.stands(words, &mut waits),
            |_, _| {},
            &[],
        )
        .into_owned()
    }
    pub(super) fn retire(&mut self) {
        self.prepared
            .retain(|_, entry| std::mem::take(&mut entry.seen));
    }

    pub(super) fn parsing(&self, cx: &App) -> Option<gpui::Entity<TextViewState>> {
        self.prepared
            .values()
            .find(|e| e.seen && e.state.read(cx).awaiting_document())
            .map(|e| e.state.clone())
    }

    fn long_text(
        &mut self,
        id: &ElementId,
        text: &SharedString,
        cx: &mut Context<Feed>,
    ) -> Option<TextView> {
        if let Some(entry) = self.prepared.get_mut(id) {
            if &entry.text == text {
                entry.seen = true;
                return Some(TextView::new(&entry.state));
            }
            self.prepared.remove(id);
        }
        if !self.measuring {
            return None;
        }
        let state = cx.new(|cx| TextViewState::markdown(text, cx));
        let view = TextView::new(&state);
        self.prepared.insert(
            id.clone(),
            Prepared {
                text: text.clone(),
                _changed: cx.observe(&state, |_, _, cx| cx.notify()),
                state,
                seen: true,
            },
        );
        Some(view)
    }

    /// Of a page, whose project is `root`.
    pub(super) fn page(folder: &str, root: &str) -> Self {
        let mut prose = Self::new(folder);
        prose.places.root = Some(root.to_owned());
        prose
    }

    /// Another text stands in place of the one before.
    pub(super) fn turn(&mut self, named: String) {
        self.items.clear();
        self.opens.clear();
        self.named = named;
    }

    pub(super) fn new(folder: &str) -> Self {
        Self {
            named: String::new(),
            measuring: false,
            prepared: HashMap::new(),
            items: HashMap::new(),
            opens: HashMap::new(),
            paints: HashMap::new(),
            places: Places {
                folder: folder.to_owned(),
                root: None,
                known: HashMap::new(),
                asked: HashSet::new(),
                looks: false,
                found: 0,
            },
        }
    }

    pub(super) fn clear_words(&mut self) {
        self.items.clear();
        self.prepared.clear();
    }

    /// `len`: of what `text` gives; it is asked for only when that is new.
    pub(super) fn bits<'a>(
        &mut self,
        id: &str,
        start: u32,
        len: usize,
        marker: Option<usize>,
        math: bool,
        text: impl FnOnce() -> Cow<'a, str>,
    ) -> Arc<[Bit]> {
        let found = self.places.found;
        let shown = self.items.get(id).and_then(|i| i.get(&start));
        let shown = shown.filter(|s| {
            let is_new = |(rev, until): (u32, Instant)| rev == found && Instant::now() < until;
            s.len == len && s.waits.is_none_or(is_new)
        });
        if let Some(shown) = shown {
            return shown.bits.clone();
        }
        let text = &*text();
        let (mut waits, places, named) = (false, &mut self.places, &self.named);
        let mut words = |text: &str, at: usize| {
            let mut adds = Vec::new();
            let page = places.root.is_some();
            let known = |words: &str| places.stands(words, &mut waits);
            let raw = if page {
                Cow::Borrowed(text)
            } else {
                places::citations(text)
            };
            let dollars = if math {
                super::math::dollars(&raw)
            } else {
                vec![]
            };
            let linked = if page {
                let marker = marker.filter(|_| at == 0);
                if let Some(n) = marker {
                    adds.push((n, 1));
                }
                places::with_links(
                    raw,
                    known,
                    |pos, bytes| {
                        let before = usize::from(marker.is_some_and(|m| m < pos));
                        adds.push((pos - before, bytes));
                    },
                    &dollars,
                )
            } else {
                places::with_links(raw, known, |_, _| {}, &dollars)
            };
            let linked = match text.contains('[') && !named.is_empty() {
                true => format!("{linked}\n\n{named}"),
                false => linked.into_owned(),
            };
            let skipped = usize::from(marker.is_some_and(|m| m < at));
            let inserted = usize::from(at == 0 && marker.is_some());
            let len = text.len() - inserted;
            let source = (page && linked.len() != len).then(|| {
                Arc::new(Source {
                    len,
                    additions: adds,
                })
            });
            let linked = linked.into();
            let syntax = if math {
                super::math::Syntax::new(&linked, !dollars.is_empty()).map(Arc::new)
            } else {
                None
            };
            Bit::Words(linked, at - skipped, source, syntax)
        };
        let parts = (!is_table(text)).then(|| places::parts(text)).flatten();
        let bits: Arc<[Bit]> = match parts {
            None => [words(text, 0)].into(),
            Some(parts) => parts
                .into_iter()
                .map(|part| match part {
                    places::Part::Words(range) => words(&text[range.clone()], range.start),
                    places::Part::Pictures(row) => Bit::Pictures(row),
                })
                .collect(),
        };
        let shown = Shown {
            len,
            bits: bits.clone(),
            waits: waits.then(|| (found, Instant::now() + AGAIN)),
        };
        self.keep(id, start, shown);
        bits
    }

    /// Code as Markdown again, in a fence of its own.
    fn fenced(
        &mut self,
        id: &str,
        start: u32,
        text: &str,
        language: &str,
    ) -> (SharedString, Option<Arc<Source>>) {
        let shown = self.items.get(id).and_then(|i| i.get(&start));
        if let Some(shown) = shown.filter(|s| s.len == text.len())
            && let [Bit::Words(words, _, offsets, _)] = &*shown.bits
        {
            return (words.clone(), offsets.clone());
        }
        // Longer than any fence in the code itself.
        let fence = "`".repeat(longest_run(text, '`').max(2) + 1);
        let mut offsets = self.places.root.as_ref().map(|_| Source {
            len: text.len(),
            additions: vec![(0, fence.len() + language.len() + 1)],
        });
        let expanded = code::expanded(text, |at, bytes| {
            if let Some(source) = &mut offsets {
                source.additions.push((at, bytes));
            }
        });
        let offsets = offsets.map(Arc::new);
        let source = format!("{fence}{language}\n{expanded}\n{fence}");
        let source = SharedString::from(source);
        let shown = Shown {
            len: text.len(),
            bits: [Bit::Words(source.clone(), 0, offsets.clone(), None)].into(),
            waits: None,
        };
        self.keep(id, start, shown);
        (source, offsets)
    }

    fn keep(&mut self, id: &str, start: u32, shown: Shown) {
        if self.items.len() >= KEPT && !self.items.contains_key(id) {
            self.items.clear();
        }
        let item = self.items.entry(id.to_owned()).or_default();
        item.insert(start, shown);
    }

    /// What the lines before a piece of a code block leave open.
    fn open(&mut self, id: &str, words: &Words, piece: Piece, lang: Lang) -> Open {
        if piece.code.is_none_or(|c| c.1) {
            return Open::default();
        }
        if !self.opens.contains_key(id) {
            self.opens.insert(id.to_owned(), HashMap::new());
        }
        let known = self.opens.get_mut(id).expect("just put there");
        if let Some(open) = known.get(&piece.start()) {
            return *open;
        }
        let pieces = words.pieces();
        let at = pieces.partition_point(|p| p.start() < piece.start());
        // From the last piece that is known, or from the beginning of the block.
        let from = (0..at).rev().find(|&n| {
            pieces[n].code.is_none_or(|c| c.1) || known.contains_key(&pieces[n].start())
        });
        let from = from.unwrap_or(0);
        let first = known.get(&pieces[from].start());
        let mut open = first.copied().unwrap_or_default();
        for n in from..at {
            // Not the tabs filled: they are never inside of what goes over lines.
            open = lang.text(words.text(pieces[n]), open).1;
            known.insert(pieces[n + 1].start(), open);
        }
        open
    }

    fn paint(&mut self, lang: Lang, open: Open, look: Look) -> Highlighter {
        let paint = self
            .paints
            .entry((lang, open, look.dark))
            .or_insert_with(|| {
                Arc::new(move |block: &CodeBlock| {
                    let (spans, _) = lang.text(&block.code(), open);
                    let color = |tone| HighlightStyle::color(look.tone(tone));
                    spans
                        .into_iter()
                        .map(|(r, tone)| (r, color(tone)))
                        .collect()
                })
            });
        paint.clone()
    }
}

impl Feed {
    /// Looks for the paths that the rows just drawn have named.
    pub(super) fn look_for_places(&self, cx: &mut Context<Self>) {
        let places = &mut self.prose.borrow_mut().places;
        if places.asked.is_empty() || places.looks {
            return;
        }
        places.looks = true;
        let asked = std::mem::take(&mut places.asked);
        let (folder, root) = (places.folder.clone(), places.root.clone());
        let found = cx.background_spawn(async move {
            let find = |words: String| {
                let path = places::code_place(&words, |path| {
                    find_from(&folder, root.as_deref(), path)
                });
                (words, path)
            };
            asked.into_iter().map(find).collect::<Vec<_>>()
        });
        cx.spawn(async move |feed, cx| {
            let found = found.await;
            let _ = feed.update(cx, |feed, cx| {
                let changed = {
                    let mut prose = feed.prose.borrow_mut();
                    let places = &mut prose.places;
                    places.looks = false;
                    let mut changed = false;
                    let mut stale = false;
                    for (words, path) in found {
                        let previous = places.known.get(&words).and_then(Option::as_ref);
                        if previous != path.as_ref() {
                            changed = true;
                            stale |= previous.is_some();
                        }
                        places.known.insert(words, path);
                    }
                    if changed {
                        places.found += 1;
                    }
                    if stale {
                        // Pieces that already contained a link do not wait
                        // for the next path revision.
                        prose.clear_words();
                    }
                    changed
                };
                // Drain requests from later rows even if nothing changed.
                feed.look_for_places(cx);
                if changed {
                    feed.views.invalidate();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn file_path(&self, path: &str) -> String {
        find(&self.folder, path).unwrap_or_else(|| places::resolve(&self.folder, path))
    }

    /// Only a site-style path can mean the root of the project. File URIs
    /// and editor links always name a path on the disk.
    fn link_path(&self, url: &str, path: &str) -> String {
        let prose = self.prose.borrow();
        let Some(root) = prose.places.root.as_deref() else {
            return self.file_path(path);
        };
        let disk = places::resolve(&self.folder, path);
        if !url.starts_with('/') || std::path::Path::new(path).starts_with(root) {
            return disk;
        }
        let site = places::resolve(root, path.trim_start_matches('/'));
        if std::path::Path::new(&site).exists() || !std::path::Path::new(&disk).exists() {
            site
        } else {
            disk
        }
    }

    pub(super) fn target(&self, url: &str) -> Option<Leads> {
        let mut target = places::leads(url)?;
        if let Leads::File(place) = &mut target {
            place.path = self.link_path(url, &place.path);
        }
        Some(target)
    }

    /// The link gets the release before the surrounding message or thread.
    pub(super) fn follow(&mut self, url: &str, event: &gpui::ClickEvent, cx: &mut Context<Self>) {
        let at = match event {
            gpui::ClickEvent::Mouse(click) if click.up.button == gpui::MouseButton::Right => {
                Some(click.up.position)
            }
            _ => None,
        };
        if let Some(part) = url.strip_prefix('#') {
            if at.is_none() {
                self.turn_to_part(part, cx);
            }
            return;
        }
        let Some(target) = self.target(url) else {
            return;
        };
        if let Some(at) = at {
            if self.large.is_none() {
                cx.emit(FeedEvent::LinkMenu(at, target, None));
            }
            return;
        }
        match target {
            Leads::Page(url) | Leads::Out(url) => cx.emit(FeedEvent::Link(url)),
            Leads::File(place) => cx.emit(FeedEvent::Open(place)),
        }
    }

    /// Markdown with links that lead somewhere.
    pub(super) fn markdown(
        &self,
        id: ElementId,
        text: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> TextView {
        self.paragraph(id, text.into(), None, cx)
    }

    pub(super) fn paragraph(
        &self,
        id: ElementId,
        mut text: SharedString,
        syntax: Option<(&super::math::Syntax, f32)>,
        cx: &mut Context<Self>,
    ) -> TextView {
        let feed = cx.entity().downgrade();
        let lit = self.lit(&text, cx);
        let maths = syntax.map(|(s, width)| {
            text = s.text.clone();
            s.extensions(width)
        });
        let prepared = TextViewState::parses_in_background(text.len())
            .then(|| self.prose.borrow_mut().long_text(&id, &text, cx))
            .flatten();
        let view = prepared
            .unwrap_or_else(|| TextView::markdown(id, text))
            .when_some(maths, |view, extensions| {
                view.markdown_extensions(extensions)
            });
        lit.into_iter()
            .fold(view, |view, (range, color)| {
                view.highlight_source_range(range, color)
            })
            .selectable(true)
            .markdown_raw_html(false)
            .on_link_click(move |url, event, _, cx| {
                let _ = feed.update(cx, |feed, cx| feed.follow(url, event, cx));
            })
    }

    pub(super) fn selection_in(&self, item: &str, view: TextView) -> TextView {
        if self.page.is_some() {
            return view;
        }
        view.message_selection(item.to_owned())
    }

    /// The words of a message. `whole`: of a long one, all of it or its beginning.
    pub(super) fn told(
        &self,
        item: &str,
        id: &str,
        text: &str,
        whole: Option<bool>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let part = whole == Some(false);
        let bits = {
            let mut prose = self.prose.borrow_mut();
            prose.bits(id, part as u32, text.len(), None, false, || {
                let text = match part {
                    true => format!("{}…", beginning(text)).into(),
                    false => Cow::from(text),
                };
                said::hard_breaks(&text).into()
            })
        };
        let words = bits.iter().enumerate().filter_map(|(n, bit)| match bit {
            Bit::Words(text, _, _, _) => {
                let key = named(id, &format!("said{}-{n}", part as u32));
                Some(self.selection_in(item, self.markdown(key, text.clone(), cx)))
            }
            Bit::Pictures(_) => None,
        });
        div().children(words.collect::<Vec<_>>()).into_any_element()
    }

    pub(super) fn words(
        &self,
        index: usize,
        item: &Item,
        row: Row,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (Part::Words { piece, thought }, Some(words)) = (row.part, self.rows.words(row.place))
        else {
            return div().into_any_element();
        };
        if piece.code.is_some() {
            return self.code(item, (index, row.place), piece, words, look, cx);
        }
        let text = words.text(piece);
        if let Some(Of::Row { table, n, last, .. }) = piece.of {
            return self.table_row(item, piece, text, (row.place, table, n, last), look, cx);
        }
        let bits = self.prose.borrow_mut().bits(
            &item.id,
            piece.start(),
            text.len(),
            None,
            self.math,
            || text.into(),
        );
        // The words that come now.
        let fresh = self.rows.item(row.place + 1).is_none()
            && self.head.status == Status::Working
            && words.pieces().last() == Some(&piece);
        let motion = TextViewMotion::default().with_stream_fade(FADE);
        let folder = self.folder.clone();
        let at = item.at;
        let mut parts: Vec<_> = bits
            .iter()
            .enumerate()
            .map(|(n, bit)| match bit {
                Bit::Pictures(row) => {
                    let row = row.iter().map(|p| Shot::in_text(p, &self.folder));
                    self.shots(row.collect(), at, 420., cx)
                }
                Bit::Words(text, from, source, syntax) => {
                    let folder = folder.clone();
                    let id = named(&item.id, &format!("w{}-{n}", piece.start()));
                    let view = self.selection_in(
                        &item.id,
                        self.paragraph(
                            id,
                            text.clone(),
                            syntax.as_deref().map(|s| (s, self.column())),
                            cx,
                        )
                        // Only ATX and Setext candidates need a separate style.
                        .when(
                            !thought && self.page.is_none() && text.contains(['#', '-']),
                            |v| v.style(Look::answer(cx)),
                        ),
                    );
                    self.told_of(
                        view,
                        text,
                        piece.start() as usize + from,
                        source.clone(),
                        cx,
                    )
                    .image_source(move |url| in_cell(&folder, url, at))
                    .when(fresh, |v| v.motion(motion.clone()))
                    .into_any_element()
                }
            })
            .collect();
        let body = if parts.len() == 1 {
            parts.remove(0)
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(parts)
                .into_any_element()
        };
        let (top, bottom) = padding(piece, thought, self.page.is_some());
        div()
            .pt(px(top))
            .pb(px(bottom))
            .line_height(relative(1.6))
            .when(thought, |d| {
                d.pl(px(21.)).text_size(px(13.)).text_color(look.muted)
            })
            .child(body)
            .into_any_element()
    }

    /// A piece of a code block. The pieces of one share a frame, drawn here.
    fn code(
        &self,
        item: &Item,
        (index, place): (usize, usize),
        piece: Piece,
        words: &Words,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (_, first, last) = piece.code.unwrap_or_default();
        let (language, start) = (words.language(piece), piece.start());
        let fails = match piece.of {
            Some(Of::Visual { closed: false }) => {
                return visual::pending(
                    named(&item.id, &format!("drawing-{start}")),
                    words.text(piece),
                    look,
                    cx,
                );
            }
            Some(Of::Visual { closed: true }) => match self.visual(
                format!("{}-v-{start}", item.id),
                index,
                words.text(piece),
                look,
                cx,
            ) {
                Ok(view) => return view,
                Err(why) => Some(why),
            },
            _ if first && language == "visual" && self.page.is_none() => {
                Some(crate::visual::too_big())
            }
            Some(Of::Drawing) => match Drawings::see(words.text(piece), look, cx) {
                Drawing::None(why) => Some(why),
                drawing => return self.drawing(item, place, piece, drawing, look, cx),
            },
            _ if first && drawings::is_diagram(language) => {
                let is_big = drawings::is_too_big(words.code(piece));
                is_big.then(|| drawings::too_big().to_owned())
            }
            _ => None,
        };
        let ((source, offsets), paint) = {
            let mut prose = self.prose.borrow_mut();
            let source = prose.fenced(&item.id, start, words.text(piece), language);
            let paint = Lang::of(language).map(|lang| {
                let open = prose.open(&item.id, words, piece, lang);
                prose.paint(lang, open, look)
            });
            (source, paint)
        };
        let bare = StyleRefinement::default()
            .font_features(crate::look::code_features())
            .text_size(px(crate::look::code_size()))
            .line_height(px(crate::look::code_size() + 7.))
            .border_0()
            .px_0()
            .py_0()
            .bg(gpui::transparent_black());
        let lit = self.lit(&source, cx);
        let copied = source.clone();
        let key = named(&item.id, &format!("c{start}"));
        let typeset = self.math
            && first
            && last
            && language == "math"
            && piece.span().end < words.all().len();
        let view = self.selection_in(
            &item.id,
            TextView::markdown(key, source).when(typeset, |v| {
                v.markdown_extensions(super::math::fence(self.column()))
            }),
        );
        let view = lit
            .into_iter()
            .fold(view, |v, (range, color)| {
                v.highlight_source_range(range, color)
            })
            .selectable(true);
        let view = self
            .told_of(view, &copied, start as usize, offsets, cx)
            // The language stands in the frame's head, so not here as well.
            .code_block_actions(|_, _, _| gpui::Empty)
            .style(Look::words(cx).with_code_block(bare));
        let view = match paint {
            Some(paint) => view.shared_code_block_highlighter(paint),
            None => view,
        };
        let mut fails = fails;
        let problem = if language == "visual" {
            fails.take().map(|why| {
                let key = named(&item.id, &format!("fix-{start}"));
                visual::failure(key, &why, look, cx).pt(px(6.))
            })
        } else {
            None
        };
        let head = first.then(|| {
            let key = format!("{}-code-{start}", item.id).into();
            let tip = tr::COPY.get();
            let copy = self.copy_button(key, tip, look, cx, move |feed| {
                feed.rows.words(place).map_or("", |w| w.code(piece)).into()
            });
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(30.))
                .text_size(px(SMALL))
                .text_color(look.dim)
                .gap(px(10.))
                .debug_selector(|| format!("source: {language}"))
                .child(language.to_owned())
                .children(fails.map(|why| div().flex_1().min_w_0().truncate().child(why)))
                .child(copy)
        });
        let frame = div()
            .bg(look.raised)
            .px(px(14.))
            .text_size(px(crate::look::code_size()))
            .line_height(px(crate::look::code_size() + 7.))
            .font_family(mono())
            .when(first, |d| d.rounded_t(px(10.)))
            .when(last, |d| d.pb(px(12.)).rounded_b(px(10.)))
            .children(head)
            .child(view);
        div()
            .when(first, |d| d.pt(px(6.)))
            .when(last, |d| d.pb(px(6.)))
            .child(frame)
            .children(problem)
            .into_any_element()
    }

    /// A diagram, or the place where it will stand.
    fn drawing(
        &self,
        item: &Item,
        place: usize,
        piece: Piece,
        drawing: Drawing,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picture = match drawing {
            Drawing::Here(path) => {
                let row = Arc::new(vec![Shot::of(&path)]);
                let room = (self.column() - 2. * AIR, 460.);
                self.shot(&row, 0, 0, room, cx)
            }
            _ => {
                let words = tr::DRAWING_DIAGRAM.get();
                small(look).child(words).into_any_element()
            }
        };
        let key = format!("{}-code-{}", item.id, piece.start()).into();
        let tip = tr::COPY_SOURCE_OF_DIAGRAM.get();
        let copy = self.copy_button(key, tip, look, cx, move |feed| {
            feed.rows.words(place).map_or("", |w| w.code(piece)).into()
        });
        let frame = div()
            .debug_selector(|| "diagram".into())
            .group("diagram")
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .min_h(px(90.))
            .p(px(AIR))
            .rounded(px(10.))
            .border_1()
            .border_color(look.border)
            .child(picture)
            .child(
                div()
                    .absolute()
                    .top(px(4.))
                    .right(px(4.))
                    .rounded(px(7.))
                    .bg(look.back)
                    .invisible()
                    .group_hover("diagram", |s| s.visible())
                    .child(copy),
            );
        div().py(px(6.)).child(frame).into_any_element()
    }
}

/// A picture inside a table, from the same shelf as the others.
pub(super) fn in_cell(folder: &str, url: &str, at: Time) -> ImageSource {
    let Some(path) = places::picture_path(url) else {
        return ImageSource::Custom(Arc::new(|_, _| None));
    };
    let path = places::resolve(folder, &path);
    ImageSource::Custom(Arc::new(move |_, cx| {
        match Prints::see(&path, at, Room::Cell, cx) {
            Seen::Here(print) => Some(Ok(print.image)),
            _ => None,
        }
    }))
}

fn longest_run(text: &str, mark: char) -> usize {
    let runs = text.split(|c| c != mark).map(|run| run.chars().count());
    runs.max().unwrap_or(0)
}

/// Kit's spaceUnder measures the whole gap. Leave the outside edges of
/// an answer alone and charge only the remainder to the following row.
fn padding(piece: Piece, thought: bool, page: bool) -> (f32, f32) {
    if thought || piece.of == Some(Of::List) {
        return (2., 2.);
    }
    if page {
        return (6., 6.);
    }
    const OVER: [f32; 6] = [28., 30., 22.7, 20., 18.7, 18.7];
    const STACKED: [f32; 6] = [6., 4.7, 4., 3.3, 3.3, 3.3];
    const UNDER: [f32; 6] = [8.7, 6.7, 5.3, 4.7, 4.7, 4.7];
    let top = match piece.spacing.above {
        None => 6.,
        Some((0, 0)) => 10. - 6.,
        Some((0, n)) => OVER[n as usize - 1] - 6.,
        Some((n, 0)) => (UNDER[n as usize - 1] - 6.).max(0.),
        Some((a, b)) => UNDER[a as usize - 1] + STACKED[b as usize - 1] - 6.,
    };
    // H3–H6 followed by a paragraph need less than the usual 6 px.
    let bottom = piece.spacing.tight_below.map_or(6., |n| UNDER[n as usize - 1]);
    (top, bottom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answer_gaps_include_both_sides_of_each_boundary() {
        let text = "One.\n\nTwo.\n\n## H2\nBody.\n\n# H1\n### H3\nNext.\n\n###### H6\nEnd.";
        let words = Words::new(text);
        let rows: Vec<_> = words.pieces().iter().map(|&p| padding(p, false, false)).collect();
        assert_eq!(rows.first().unwrap().0, 6.);
        assert_eq!(rows.last().unwrap().1, 6.);
        let gaps = [10., 30., 6.7, 28., 12.7, 5.3, 18.7, 4.7];
        assert_eq!(rows.len(), gaps.len() + 1);
        for (pair, gap) in rows.windows(2).zip(gaps) {
            assert!((pair[0].1 + pair[1].0 - gap).abs() < 0.001, "{pair:?}");
        }
        for &piece in words.pieces() {
            assert_eq!(padding(piece, true, false), (2., 2.));
        }
        for &piece in Words::page(text).pieces() {
            assert_eq!(padding(piece, false, true), (6., 6.));
        }
    }

    #[test]
    fn a_streaming_heading_recovers_its_padding_before_a_list_or_code() {
        let mut words = Words::new("#### Title\n\n1");
        assert_eq!(padding(words.pieces()[0], false, false), (6., 4.7));
        words.push(". list\n\n### Next\n\n```rs\nwork\n```\n\nEnd.");
        assert_eq!(words.pieces(), Words::new(words.all()).pieces());
        for &piece in words.pieces() {
            assert_eq!(padding(piece, false, false), (6., 6.));
        }
    }

    #[test]
    fn additions_do_not_shift_the_source_of_a_selection_or_a_mark() {
        let text = "$15 за `корзина.rs:2` и `https://shop.example`, $2";
        let mut source = Source {
            len: text.len(),
            additions: Vec::new(),
        };
        let shown = places::with_links(
            text.into(),
            |_| Some(places::place("/shop/корзина.rs:2")),
            |at, len| source.additions.push((at, len)),
            &[],
        );
        assert_eq!(source.additions.len(), 6);
        for words in [
            "$15",
            "`корзина.rs:2`",
            " и ",
            "https://shop.example",
            ", ",
            "$2",
        ] {
            let at = text.find(words).unwrap();
            let original = at..at + words.len();
            let view = source.view(original.clone());
            assert_eq!(&shown[view.clone()], words);
            assert_eq!(source.file(view), original);
        }
        let from = shown.find("корзина").unwrap();
        let end = shown.find("example").unwrap() + "example".len();
        assert_eq!(
            &text[source.file(from..end)],
            "корзина.rs:2` и `https://shop.example"
        );
        let inserted = shown.find("/shop/").unwrap();
        assert!(source.file(inserted..inserted + 6).is_empty());
        assert_eq!(source.file(0..shown.len()), 0..text.len());
    }

    #[test]
    fn the_visible_line_and_its_file_agree_across_an_added_fence_and_tabs() {
        let mut page = Prose::page("/shop", "/shop");
        let text = "\tlet x = 1;\n\tlet y = x\t+ 1;";
        let (fenced, offsets) = page.fenced("page", 9, text, "rust");
        let offsets = offsets.unwrap();
        for word in ["let x", "let y", "+ 1;"] {
            let at = text.find(word).unwrap();
            let original = at..at + word.len();
            let shown = offsets.view(original.clone());
            assert_eq!(&fenced[shown.clone()], word);
            assert_eq!(offsets.file(shown), original);
        }
        let at = fenced.find("y =").unwrap();
        assert_eq!(&text[offsets.file(at..fenced.len())], "y = x\t+ 1;");
    }

    #[test]
    fn a_table_is_known_by_its_second_line() {
        assert!(is_table("| a | b |\n|---|:-:|\n| 1 | 2 |"));
        assert!(is_table("a | b\n--|--"));
        assert!(!is_table("a\n---"));
        assert!(!is_table("a | b\nc | d"));
        assert_eq!(longest_run("a `` b ```` c", '`'), 4);
    }

    /// A comment that goes over many pieces is one in all of them.
    #[test]
    fn a_piece_of_code_goes_on_from_the_one_before() {
        let text = format!("```rust\n/*\n{}*/\nfn a() {{}}\n```\n", "x\n".repeat(200));
        let words = Words::new(&text);
        let (mut prose, lang) = (Prose::new("/w/shop"), Lang::of("rust").unwrap());
        let pieces = words.pieces().to_vec();
        assert!(pieces.len() > 4);
        // Whatever is seen first.
        let opens: Vec<_> = [3, 1, 4, 0]
            .map(|n| prose.open("a", &words, pieces[n], lang))
            .into();
        assert_eq!(
            opens,
            [Open::Note(1), Open::Note(1), Open::Note(1), Open::Nothing]
        );
    }

    #[test]
    fn a_path_from_the_root_is_looked_for_in_the_project_first() {
        let shop = tempfile::tempdir().unwrap();
        let root = shop.path().to_str().unwrap();
        std::fs::create_dir(shop.path().join("etc")).unwrap();
        std::fs::write(shop.path().join("etc/a.md"), "").unwrap();
        let from = |path: &str| find_from(&format!("{root}/etc"), Some(root), path);
        assert_eq!(from("/etc/a.md"), Some(format!("{root}/etc/a.md")));
        // There is none in the project.
        assert_eq!(from("/etc/hosts").as_deref(), Some("/etc/hosts"));
        assert_eq!(from("a.md"), Some(format!("{root}/etc/a.md")));
        assert_eq!(from("/etc/none"), None);
    }

    #[gpui::test]
    fn code_paths_keep_literal_hash_percent_and_line_ranges(cx: &mut gpui::TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        std::fs::create_dir(root.join("C#")).unwrap();
        for path in ["C", "C#/a.cs", "a%41.rs", "aA.rs", "bB.rs", "index.html", "page.rs"] {
            std::fs::write(root.join(path), "one\ntwo\nthree\n").unwrap();
        }
        cx.update(gpui_base::init);
        let feed = cx.new(|cx| {
            let head = Head::default();
            let rows = Rows::new(0, vec![], &head);
            Feed::new(rows, head, root.to_str().unwrap(), "Claude Code", cx)
        });
        let absolute = root.join("C#").join("a.cs");
        let absolute = absolute.to_str().unwrap();
        let cases = [
            (format!("{absolute}:2-3"), "C#/a.cs", Some((2, 3)), ""),
            ("C#/a.cs:2".into(), "C#/a.cs", Some((2, 2)), ""),
            ("a%41.rs".into(), "a%41.rs", None, ""),
            ("index.html#intro".into(), "index.html", None, "#intro"),
            ("page.rs#L1-L3".into(), "page.rs", Some((1, 3)), ""),
        ];
        feed.update(cx, |feed, cx| {
            for (words, ..) in &cases {
                feed.prose.borrow_mut().visual_links(&format!("`{words}`"));
            }
            for missing in ["b%42.rs", "index.html#old/report.pdf"] {
                feed.prose.borrow_mut().visual_links(&format!("`{missing}`"));
            }
            feed.look_for_places(cx);
        });
        cx.run_until_parked();
        feed.read_with(cx, |feed, _| {
            for (words, name, lines, suffix) in cases {
                let shown = feed.prose.borrow_mut().visual_links(&format!("`{words}`"));
                let url = shown.split_once("](<").unwrap().1.strip_suffix(">)").unwrap();
                let Some(Leads::File(place)) = feed.target(url) else {
                    panic!("expected a file for {words}");
                };
                assert_eq!(std::path::Path::new(&place.path), root.join(name), "{words}");
                assert_eq!(place.lines(), lines, "{words}");
                assert_eq!(place.suffix, suffix, "{words}");
            }
            for missing in ["b%42.rs", "index.html#old/report.pdf"] {
                let text = format!("`{missing}`");
                assert_eq!(feed.prose.borrow_mut().visual_links(&text), text);
            }
        });
    }

    #[gpui::test]
    fn missing_paths_do_not_redraw_the_feed_or_strand_queued_links(cx: &mut gpui::TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("found.js"), "").unwrap();
        cx.update(gpui_base::init);
        let feed = cx.new(|cx| {
            let head = Head::default();
            let rows = Rows::new(0, vec![], &head);
            Feed::new(
                rows,
                head,
                folder.path().to_str().unwrap(),
                "Claude Code",
                cx,
            )
        });
        cx.run_until_parked();
        let notices = cx.new(|cx| {
            cx.observe(&feed, |n: &mut usize, _, _| *n += 1).detach();
            0
        });

        feed.update(cx, |feed, cx| {
            let mut waits = false;
            feed.prose
                .borrow_mut()
                .places
                .stands("missing.js", &mut waits);
            feed.look_for_places(cx);
        });
        cx.run_until_parked();
        feed.read_with(cx, |feed, _| {
            let places = &feed.prose.borrow().places;
            assert_eq!(places.known.get("missing.js"), Some(&None));
            assert!(!places.looks);
        });
        assert_eq!(notices.read_with(cx, |n, _| *n), 0);

        // A second row asks for a real link before the missing one returns.
        feed.update(cx, |feed, cx| {
            for path in ["absent.js", "found.js"] {
                let mut waits = false;
                feed.prose.borrow_mut().places.stands(path, &mut waits);
                feed.look_for_places(cx);
            }
        });
        cx.run_until_parked();
        feed.read_with(cx, |feed, _| {
            let places = &feed.prose.borrow().places;
            assert!(places.known["found.js"].is_some());
            assert!(places.asked.is_empty() && !places.looks);
            assert_eq!(places.found, 1);
        });
        assert_eq!(notices.read_with(cx, |n, _| *n), 1);
    }

    #[gpui::test]
    fn a_queued_lookup_retires_a_link_after_the_file_is_removed(cx: &mut gpui::TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("gone.js");
        std::fs::write(&file, "").unwrap();
        cx.update(gpui_base::init);
        let feed = cx.new(|cx| {
            let head = Head::default();
            let rows = Rows::new(0, vec![], &head);
            Feed::new(
                rows,
                head,
                folder.path().to_str().unwrap(),
                "Claude Code",
                cx,
            )
        });
        cx.run_until_parked();

        let source = "See `gone.js`.";
        let render = |feed: &Feed| {
            let bits = feed
                .prose
                .borrow_mut()
                .bits("a", 0, source.len(), None, false, || source.into());
            match &*bits {
                [Bit::Words(words, _, _, _)] => words.to_string(),
                _ => panic!("only words"),
            }
        };
        feed.update(cx, |feed, cx| {
            assert_eq!(render(feed), source);
            feed.look_for_places(cx);
        });
        cx.run_until_parked();
        feed.read_with(cx, |feed, _| {
            assert!(render(feed).starts_with("See [`gone.js`](<"));
        });

        let notices = cx.new(|cx| {
            cx.observe(&feed, |n: &mut usize, _, _| *n += 1).detach();
            0
        });
        std::fs::remove_file(file).unwrap();
        feed.update(cx, |feed, cx| {
            // A second row queued this lookup before the first result arrived.
            feed.prose
                .borrow_mut()
                .places
                .asked
                .insert("gone.js".into());
            feed.look_for_places(cx);
        });
        cx.run_until_parked();
        feed.read_with(cx, |feed, _| {
            assert_eq!(feed.prose.borrow().places.known.get("gone.js"), Some(&None));
            assert_eq!(render(feed), source);
        });
        assert_eq!(notices.read_with(cx, |n, _| *n), 1);
    }

    #[test]
    fn a_path_is_a_link_once_it_is_found() {
        let folder = tempfile::tempdir().unwrap();
        let shop = folder.path().join("app");
        std::fs::create_dir_all(folder.path().join(".git")).unwrap();
        std::fs::create_dir_all(&shop).unwrap();
        std::fs::write(shop.join("a.js"), "").unwrap();
        std::fs::write(folder.path().join("b.js"), "").unwrap();
        let shop = shop.to_str().unwrap();
        // In the folder of the thread, else in the root of its checkout.
        assert!(find(shop, "a.js").unwrap().ends_with("/app/a.js"));
        let b = find(shop, "b.js").unwrap();
        assert!(!b.contains("/app/") && find(shop, "c.js").is_none());

        let mut prose = Prose::new(shop);
        let of = |prose: &mut Prose| match &*prose
            .bits("a", 0, 13, None, false, || "See `b.js:3`.".into())
        {
            [Bit::Words(words, _, _, _)] => words.to_string(),
            _ => panic!("only words"),
        };
        assert_eq!(of(&mut prose), "See `b.js:3`.");
        assert_eq!(prose.places.asked.len(), 1);
        prose.places.known.insert(
            "b.js:3".into(),
            Some(places::Place::file(b.clone(), Some((3, 3)))),
        );
        prose.places.found += 1;
        assert_eq!(of(&mut prose), format!("See [`b.js:3`](<{b}:3>)."));
    }
}
