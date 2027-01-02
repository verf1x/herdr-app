//! Draws a conversation. Each kind of row has its file here.

mod answers;
mod archive;
mod arrival;
mod bits;
mod history;
mod kid;
mod math;
mod page;
mod pictures;
mod prose;
mod rail;
mod retain;
mod said;
mod seek;
mod step;
mod turn;
mod visual;

pub use bits::{Tip, WIDTH, button, says};
pub use history::{FillingFor, ReadingMark};
pub use page::{PageMark, Under};
pub use step::change;

use crate::acts;
use crate::drawings::Drawings;
use crate::icons::{icon, spinner};
use crate::lang::{self, book as tr, running, took};
use crate::look::{Look, SMALL, TEXT, mono};
use crate::places;
use crate::prints::Prints;
use crate::rows::{Change, Part, Row, Rows, changed, time};
use crate::sheet::Picked;
use crate::words::{Piece, Words};
use bits::*;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, ElementId, EventEmitter, FollowMode, FontWeight, Hsla,
    ListAlignment, ListState, Pixels, SharedString, Size, Stateful, Subscription, Task, Window,
    canvas, div, list, px, relative, size,
};
use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};
use talk::*;

/// Screens worth measuring on either side, the reserve and the number
/// of new offscreen rows one layout can prepare.
const AHEAD: f32 = 1.6;
const RESERVE: f32 = 0.6;
const PORTION: usize = 20;
const PREPARE: Duration = Duration::from_micros(100);
/// Earlier items are asked for when so few rows are left above.
const NEAR: usize = 30;
/// So far from the end the way back to it is offered.
const AWAY: f32 = 40.;
const COPIED: Duration = Duration::from_millis(1400);

/// Actions common to a thumbnail, the large picture and a document page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PictureAction {
    Menu(gpui::Point<Pixels>),
    Copy,
    Download,
}

/// The excerpt is for the dialog only. The engine resolves the boundary
/// against the source items, regardless of what is loaded on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub through: kit::Through,
    pub excerpt: String,
}

/// What a press in the feed asks of the window.
#[derive(Clone, Debug, PartialEq)]
pub enum FeedEvent {
    /// The file, its source range or its exact position in an HTML page.
    Open(places::Place),
    Link(String),
    /// The address around a picture is independent of its own file.
    LinkMenu(gpui::Point<Pixels>, places::Leads, Option<String>),
    Picture(String, PictureAction),
    Thread(String),
    Draft(String),
    Menu(gpui::Point<Pixels>, Vec<(tr::Text, String)>, Option<Branch>),
    Branch(Branch),
    Handoff(Option<String>),
    /// What a turn changed in a file.
    Change(String),
    /// Items before the first one here.
    Older,
    History(talk::history::Read),
    ReusePrompt(talk::history::Read),
    /// The prompt index or the page around a chosen prompt.
    Outline(usize),
    Jump {
        before: usize,
        count: usize,
    },
    /// Return the keyboard to the composer when leaving the rail.
    Field,
    /// The rail and the full text search are mutually exclusive.
    FindPrompts,
    /// Go on after a turn that broke off: the same message when nothing came of
    /// it, else a word to continue.
    Again {
        /// The message that nothing came of.
        instead: Option<String>,
        text: String,
        files: Vec<String>,
    },
    Login(String),
    ContinueWith {
        agent: String,
        text: String,
        files: Vec<String>,
    },
    /// Stop work that goes on by itself.
    StopJob(String),
    /// Say something else instead of this message.
    Rewrite(Message),
    /// Go on in a copy that ends before this message, or with all of it.
    Copy {
        before: Option<String>,
    },
    /// Words of the page were selected, up to this place of the window, or no more are.
    Selected(Option<gpui::Point<Pixels>>),
    /// Comment on these lines of the page.
    Note(Picked),
}

/// Draws a conversation and follows its end until the person scrolls away.
pub struct Feed {
    rows: Rows,
    views: retain::Views,
    arrival: arrival::Arrival,
    answers: answers::Reading,
    margins: gpui::FocusHandle,
    list: ListState,
    history: history::History,
    selection: Option<gpui_base::TextSelectionSnapshot>,
    folder: String,
    agent: String,
    terminal: bool,
    alternative: Option<(String, String)>,
    head: Head,
    /// Messages for an agent that is only starting: one more row, after the rest.
    coming: Vec<(Time, Message)>,
    /// What was copied just now: its button says so.
    copied: Option<(SharedString, Task<()>)>,
    /// Earlier items are on their way.
    asked: bool,
    ticks: Option<Task<()>>,
    on_screen: bool,
    fonts: u64,
    math: bool,
    prose: RefCell<prose::Prose>,
    visuals: RefCell<visual::Cache>,
    large: Option<pictures::Large>,
    /// What is looked for in the conversation.
    sought: Option<Phrase>,
    /// Only open the log at the chosen result. A repeated search step
    /// can return to the same item after a manual scroll.
    log_focus: (Option<usize>, u64),
    /// The agent can go back to a message.
    goes_back: bool,
    branch: bool,
    /// It is a file and not a conversation.
    page: Option<page::Page>,
    /// The room it has.
    size: Size<Pixels>,
    rail: rail::Rail,
    /// Pictures that are read change the rows they stand in.
    _prints: Subscription,
    _drawings: Subscription,
}

/// The keys of the feed; once for the application.
pub fn keys(cx: &mut App) {
    pictures::keys(cx);
    rail::keys(cx);
    let key = if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    };
    cx.bind_keys([gpui::KeyBinding::new(
        key,
        gpui_base::input::Copy,
        Some("FeedMargins"),
    )]);
}

impl EventEmitter<FeedEvent> for Feed {}

pub fn now() -> Time {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.unwrap_or_default().as_millis() as u64
}

fn local_time(at: Time) -> jiff::ZonedDateTime {
    let at = jiff::Timestamp::from_millisecond(at as i64).unwrap_or_default();
    jiff::ZonedDateTime::new(at, jiff::tz::TimeZone::system())
}

/// The time of day, with the date when it is not today.
pub fn clock(at: Time) -> String {
    let (at, today) = (local_time(at), local_time(now()));
    let format = match at.date() == today.date() {
        true => "%H:%M",
        false => "%d.%m, %H:%M",
    };
    at.strftime(format).to_string()
}

impl Feed {
    /// `folder`: where the chat is. `agent`: how its agent is called.
    pub fn new(rows: Rows, head: Head, folder: &str, agent: &str, cx: &mut Context<Self>) -> Self {
        let coming = coming(&head, &[]);
        let count = rows.len() + !coming.is_empty() as usize;
        let list = ListState::new(count, ListAlignment::Top, px(400.))
            .with_paged_overdraw(AHEAD, RESERVE, PORTION, PREPARE);
        list.set_follow_mode(FollowMode::Tail);
        list.scroll_to_end();
        let feed = cx.entity().downgrade();
        list.set_scroll_handler(move |event, _, cx| {
            let first = event.visible_range.start;
            let _ = feed.update(cx, |feed, cx| {
                if feed.page.is_none() {
                    feed.history.stop_resume();
                    feed.history.wheel = true;
                    if !feed.rail.enabled && first < NEAR && feed.rows.start() > 0 && !feed.asked {
                        feed.asked = true;
                        cx.emit(FeedEvent::Older);
                    }
                }
                cx.notify();
            });
        });
        let (prints, drawings) = (Prints::of(cx), Drawings::of(cx));
        Self {
            margins: cx.focus_handle(),
            fonts: crate::look::font_revision(),
            math: false,
            prose: RefCell::new(prose::Prose::new(folder)),
            visuals: RefCell::default(),
            large: None,
            sought: None,
            log_focus: (None, 0),
            goes_back: false,
            branch: false,
            page: None,
            size: size(px(WIDTH), px(600.)),
            rail: Default::default(),
            _prints: cx.observe(&prints, |feed, _, cx| {
                feed.views.invalidate();
                cx.notify()
            }),
            _drawings: cx.observe(&drawings, |feed, _, cx| {
                feed.views.invalidate();
                cx.notify()
            }),
            rows,
            views: Default::default(),
            list,
            arrival: Default::default(),
            answers: Default::default(),
            folder: folder.to_owned(),
            agent: agent.to_owned(),
            terminal: false,
            alternative: None,
            head,
            coming,
            copied: None,
            asked: false,
            history: Default::default(),
            selection: None,
            ticks: None,
            on_screen: true,
        }
    }

    /// Offers to say a message anew and to go on in a copy.
    pub fn goes_back(mut self, can: bool) -> Self {
        self.goes_back = can;
        self
    }

    pub fn speakers(
        &mut self,
        agent: &str,
        can: bool,
        terminal: bool,
        branch: bool,
        alternative: Option<(&str, &str)>,
        cx: &mut Context<Self>,
    ) {
        if self.branch != branch
            || self.agent != agent
            || self.terminal != terminal
            || self.goes_back != can
            || self
                .alternative
                .as_ref()
                .map(|(id, name)| (id.as_str(), name.as_str()))
                != alternative
        {
            self.agent = agent.into();
            self.branch = branch;
            self.terminal = terminal;
            self.goes_back = can;
            self.alternative = alternative.map(|(id, name)| (id.into(), name.into()));
            cx.notify();
        }
    }

    pub fn list(&self) -> &ListState {
        &self.list
    }

    /// Nothing was said here, and nothing is on its way.
    pub fn is_empty(&self) -> bool {
        !self.rows.uncounted() && self.rows.is_empty() && self.coming.is_empty()
    }

    pub fn rows(&self) -> &Rows {
        &self.rows
    }

    /// Apply a fresh snapshot without discarding the scroll anchor,
    /// unfolded steps or measurements of an unchanged conversation.
    pub fn reconnect(&mut self, items: Vec<Item>, head: &Head, cx: &mut Context<Self>) {
        self.refresh_tail(self.latest().start(), items, head, cx);
    }

    pub fn refresh_tail(
        &mut self,
        start: usize,
        items: Vec<Item>,
        head: &Head,
        cx: &mut Context<Self>,
    ) {
        self.arrival = Default::default();
        self.asked = false;
        let resume = self.history.resume.take();
        self.history.cancel();
        self.rail.reconnect();
        let mut update = self.latest().difference(start, items);
        if &self.head != head {
            update.head = Some(head.clone());
        }
        if !update.is_empty() {
            self.apply(update, false, cx);
        }
        // Even an identical snapshot completes the return. A later update
        // belongs to the current visit.
        self.history.returning = false;
        if let Some(mark) = resume {
            self.restore_reading(mark, cx);
        }
    }

    /// Brings the conversation up to date.
    pub fn hear(&mut self, update: Update, cx: &mut Context<Self>) {
        let _cost = crate::perf::sample("updates", cx);
        self.apply(update, true, cx);
    }

    fn apply(&mut self, update: Update, live: bool, cx: &mut Context<Self>) {
        let words = live
            && update.cut.is_none()
            && update.items.is_empty()
            && !update.grown.is_empty()
            && update.head.is_none();
        let head = update.head.clone();
        // An empty chat can lose its feed element as soon as the last job
        // ends. It will not get another render to retire the timer.
        if head.as_ref().is_some_and(|h| !has_clock(h)) {
            self.ticks = None;
        }
        if let Some(cut) = update.cut {
            self.history.cancel();
            if self.history.live.is_some() && cut < self.rows.end() {
                self.return_live();
            }
        }
        let reindex = self.rail.changes(self.latest(), &update);
        let following = self.list.is_following_tail();
        let finish = self.answers.enabled && self.finished_here(&update, following);
        self.note_unread(&update, live, following);
        if let Some(tail) = &mut self.history.live {
            tail.hear(update);
            if let Some(from) = reindex {
                self.rail.refresh(tail, from);
            }
            if let Some(head) = head {
                self.coming = coming(&head, &self.coming);
                self.head = head;
            }
            cx.notify();
            return;
        }
        if !following
            && self.page.is_none()
            && (!live
                || head.as_ref().is_some_and(|h| h.status == Status::Idle)
                || update.items.iter().any(|(place, i)| {
                    (i.over || matches!(i.body, Body::User(_))) && self.rows.is_last(*place)
                }))
        {
            self.rows.inspecting();
        }
        let change = if live && following && self.page.is_none() && !cx.reduce_motion() {
            self.arrival
                .apply(&mut self.rows, update, cx.background_executor().now())
        } else {
            self.arrival = Default::default();
            self.rows.hear(update)
        };
        if words {
            self.views.growing(change.old.start);
        } else {
            self.views.invalidate();
        }
        self.tell(change);
        if let Some(from) = reindex {
            self.rail.refresh(&self.rows, from);
        }
        if let Some(head) = head {
            let (coming, at) = (coming(&head, &self.coming), self.rows.len());
            if coming != self.coming {
                let was = !self.coming.is_empty() as usize;
                self.list.splice(at..at + was, !coming.is_empty() as usize);
            }
            (self.head, self.coming) = (head, coming);
        }
        if finish {
            self.begin_answer(cx);
        }
        cx.notify();
    }

    /// Goes back to the end and follows it.
    pub fn to_end(&mut self, cx: &mut Context<Self>) {
        self.arrival = Default::default();
        self.history.cancel();
        self.read_through();
        self.history.wheel = false;
        self.history.down = false;
        self.return_live();
        self.list.set_follow_mode(FollowMode::Tail);
        self.list.scroll_to_end();
        cx.notify();
    }

    pub fn flip(&mut self, index: usize, cx: &mut Context<Self>) {
        // What was pressed stays under the pointer.
        self.list.set_follow_mode(FollowMode::Normal);
        self.views.invalidate();
        let change = self.rows.flip(index);
        self.tell(change);
        cx.notify();
    }

    /// Selection is shared by the window. Only pause the conversation in
    /// which the drag began, and only on a new selection. A deliberate trip
    /// to the bottom can leave the text highlighted.
    fn pause_for_selection(&mut self, window: &Window, cx: &App) {
        if self.page.is_some() {
            return;
        }
        let selection = gpui_base::TextSelection::snapshot(window, cx);
        let old = std::mem::replace(&mut self.selection, selection);
        if self.list.is_following_tail()
            && let Some(s) = selection
            && s.anchor() != s.cursor()
            && old.is_none_or(|o| o.anchor() != s.anchor() || o.cursor() != s.cursor())
            && let Some(points) = s.window_points()
            && self.list.viewport_bounds().contains(&points.anchor())
        {
            self.list.set_follow_mode(FollowMode::Normal);
        }
    }

    /// Tells the list which rows are others now.
    fn tell(&mut self, Change { old, new }: Change) {
        if old.is_empty() && new == 0 {
            return;
        }
        // A row that only grew keeps its place and its height until it is measured again.
        let same = old.len().min(new);
        if same > 0 {
            self.list.remeasure_items(old.start..old.start + same);
        }
        if old.len() != new {
            self.list.splice(old.start + same..old.end, new - same);
        }
    }

    /// Whether the end is out of sight.
    pub fn is_away(&self) -> bool {
        let (all, at) = (
            self.list.max_offset_for_scrollbar().y,
            self.list.scroll_px_offset_for_scrollbar().y,
        );
        self.page.is_none()
            && !self.list.is_following_tail()
            && (self.history.live.is_some() || self.history.news || all + at > px(AWAY))
    }

    fn copy(&mut self, key: SharedString, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let until = cx.spawn(async move |feed, cx| {
            cx.background_executor().timer(COPIED).await;
            let _ = feed.update(cx, |feed, cx| {
                feed.views.invalidate();
                feed.copied = None;
                cx.notify();
            });
        });
        self.views.invalidate();
        self.copied = Some((key, until));
        cx.notify();
    }

    /// A file that a step, a message or a turn names.
    fn open(&mut self, path: &str, cx: &mut Context<Self>) {
        let path = self.file_path(path);
        cx.emit(FeedEvent::Open(places::Place::file(path, None)));
    }

    fn file_menu(
        path: String,
        cx: &Context<Self>,
    ) -> impl Fn(&gpui::MouseUpEvent, &mut Window, &mut App) + 'static {
        Self::picture_menu(path, None, cx)
    }

    fn picture_menu(
        path: String,
        link: Option<String>,
        cx: &Context<Self>,
    ) -> impl Fn(&gpui::MouseUpEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |feed, event: &gpui::MouseUpEvent, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
            if feed.large.is_none() {
                let to = places::Place {
                    path: feed.file_path(&path),
                    ..Default::default()
                };
                let link = link
                    .as_deref()
                    .and_then(|url| feed.target(url))
                    .map(|target| match target {
                        places::Leads::File(p) => p.as_url(),
                        places::Leads::Page(url) | places::Leads::Out(url) => url,
                    });
                cx.emit(FeedEvent::LinkMenu(
                    event.position,
                    places::Leads::File(to),
                    link,
                ));
            }
        })
    }

    /// A recently visited conversation can still be drawn for a frame
    /// while the next one opens. Leave its exact position and stop its clocks.
    pub fn on_screen(&mut self, here: bool, cx: &mut Context<Self>) {
        if !here && self.on_screen && self.list.is_following_tail() {
            self.read_through();
            self.history.returning = true;
        }
        self.on_screen = here;
        if here {
            self.ready_prompts(cx);
        } else {
            self.ticks = None;
            self.leave_prompts(cx);
        }
    }

    /// The clocks move once a second, while it is drawn.
    fn tick(&mut self, cx: &mut Context<Self>) {
        // Work in the background has a clock of its own.
        if !has_clock(&self.head) || !self.on_screen {
            self.ticks = None;
        } else if self.ticks.is_none() {
            self.ticks = Some(cx.spawn(async move |feed, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if feed.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
        }
    }

    fn row(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        if let Some(page) = &self.page
            && let Some(more) = page.more(index, self.rows.len(), look, cx)
        {
            return more;
        }
        if index >= self.rows.len() {
            let said = self.coming.iter().map(|(at, message)| {
                let said = Said {
                    transition: None,
                    text: message.text.clone(),
                    files: message.files.clone(),
                    mid: false,
                    reached: Reached::Sent,
                    turn: None,
                };
                self.said(index, &message.id, *at, &said, None, cx)
            });
            let wait = div().h(px(34.)).flex().items_center();
            let wait = wait.child(spinner(14., look.works));
            return wide(div().children(said).child(wait));
        }
        let row = self.rows.get(index);
        let item = self.rows.item(row.place);
        let part = match (row.part, item) {
            (_, Some(item)) if self.rows.archive => self.archived(index, item, row, look, cx),
            (Part::Working, _) => self.working(row, look),
            (_, None) => div().into_any_element(),
            (Part::Message { whole }, Some(item)) => self.message(index, item, whole, cx),
            (Part::Worked { open }, _) => self.worked(index, row, open, look, cx),
            (Part::Group { open, .. }, _) => self.group(index, row, open, look, cx),
            (Part::Words { .. }, Some(item)) => self.words(index, item, row, look, cx),
            (Part::Step { open }, Some(item)) => self.step(index, item, open, look, cx),
            (Part::Detail { task }, Some(item)) => self.detail(index, item, task, look, window, cx),
            (Part::Pictures, Some(item)) => self.made(item, cx),
            (Part::Note, Some(item)) => turn::note(item, look),
            (Part::Error, Some(item)) => self.error(row, item, look, cx),
            (Part::Files { all, .. }, _) => self.files(index, row, all, look, cx),
            (Part::Foot, Some(item)) => self.foot(row, item, look, cx),
        };
        let part = match self.arrival.opacity(row, cx.background_executor().now()) {
            Some(alpha) => div()
                .debug_selector(|| format!("arriving-{index}"))
                .opacity(alpha)
                .child(part)
                .into_any_element(),
            None => part,
        };
        if self.page.is_none()
            && matches!(
                row.part,
                Part::Message { .. } | Part::Words { thought: false, .. }
            )
        {
            let code = matches!(row.part,Part::Words{piece,..} if piece.code.is_some());
            let message = with_margin(
                div()
                    .debug_selector(|| {
                        format!(
                            "{}-{}",
                            if code { "code-menu" } else { "message-menu" },
                            row.place
                        )
                    })
                    .on_mouse_up(
                        gpui::MouseButton::Right,
                        cx.listener(move |feed, event: &gpui::MouseUpEvent, window, cx| {
                            feed.context_menu(Some(row), event, window, cx);
                        }),
                    )
                    .child(part),
            );
            return self.with_divider(index, message, look);
        }
        match (&self.page, row.part) {
            (Some(page), Part::Words { piece, .. }) => {
                self.leaf_row(index, page, piece, part, look, window, cx)
            }
            _ => self.with_divider(index, wide(part), look),
        }
    }

    fn context_menu(
        &self,
        row: Option<Row>,
        event: &gpui::MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page.is_some() || self.large.is_some() {
            return;
        }
        let mut copies = vec![];
        let mut branch = None;
        if let Some(row) = row
            && let Some(item) = self.rows.item(row.place)
        {
            let pick = gpui_base::TextSelection::selected_message(&item.id, window, cx);
            if !pick.trim().is_empty() {
                copies.push((tr::COPY_SELECTION, pick));
            }
            let message = match (&item.body, row.part) {
                (Body::User(s), _) => {
                    kit::Letter::parse(&s.text).map_or(s.text.as_str(), |l| l.text)
                }
                (Body::Text { .. }, Part::Words { piece, .. }) => {
                    let Some(words) = self.rows.words(row.place) else {
                        return;
                    };
                    if piece.code.is_some() {
                        copies.push((tr::COPY_CODE, words.code(piece).to_owned()));
                    }
                    words.all()
                }
                _ => "",
            };
            if self.branch && matches!(item.body, Body::User(_) | Body::Text { .. }) {
                branch = Some(Branch {
                    through: kit::Through {
                        id: item.id.clone(),
                        at: item.at,
                    },
                    excerpt: prompts::single_line(message, 200),
                });
            }
            if !message.is_empty() {
                copies.push((tr::COPY_MESSAGE, message.to_owned()));
            }
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.emit(FeedEvent::Menu(event.position, copies, branch));
    }

    fn message(
        &self,
        index: usize,
        item: &Item,
        whole: Option<bool>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match &item.body {
            Body::User(said) => {
                let body = self.said(index, &item.id, item.at, said, whole, cx);
                let Some(change) = said.transition.as_deref() else {
                    return body;
                };
                let look = Look::of(cx);
                let name = |id: &str| {
                    let mut text = id.to_owned();
                    if let Some(first) = text.get_mut(..1) {
                        first.make_ascii_uppercase();
                    }
                    text
                };
                let (old, new) = change;
                let mark = div()
                    .flex()
                    .gap(px(6.))
                    .items_center()
                    .mt(px(12.))
                    .text_size(px(12.))
                    .text_color(look.muted)
                    .debug_selector(|| "agent-transition".into())
                    .child(crate::icons::glyph(
                        crate::icons::agent_mark(old),
                        14.,
                        look.dim,
                        look,
                    ))
                    .child(name(old))
                    .child(icon("chevron-right", 12., look.dim))
                    .child(crate::icons::glyph(
                        crate::icons::agent_mark(new),
                        14.,
                        look.muted,
                        look,
                    ))
                    .child(name(new));
                div().child(mark).child(body).into_any_element()
            }
            _ => div().into_any_element(),
        }
    }

    fn copy_button(
        &self,
        key: SharedString,
        tip: &str,
        look: Look,
        cx: &mut Context<Self>,
        text: impl Fn(&Self) -> String + 'static,
    ) -> Stateful<gpui::Div> {
        let done = self.copied.as_ref().is_some_and(|c| c.0 == key);
        let id = ElementId::Name(format!("copy-{key}").into());
        let tip = match done {
            true => tr::COPIED.get(),
            false => tip,
        };
        button(id, if done { "check" } else { "copy" }, tip, look)
            .debug_selector(|| format!("{}-{key}", if done { "copied" } else { "copy" }))
            .on_click(cx.listener(move |feed, _, _, cx| {
                let text = text(feed);
                feed.copy(key.clone(), text, cx);
            }))
    }
}

/// Messages that begin a turn as soon as their agent is there.
fn coming(head: &Head, previous: &[(Time, Message)]) -> Vec<(Time, Message)> {
    let waits = head.status == Status::Idle;
    let first = head.queue.iter().take_while(|m| m.now && waits);
    // The picture cache distinguishes versions by message time. A timestamp
    // taken during paint would start a fresh read on every image notification.
    first
        .enumerate()
        .map(|(i, m)| {
            let same = |old: &&(Time, Message)| old.1.id == m.id && old.1.files == m.files;
            let old = previous
                .get(i)
                .filter(same)
                .or_else(|| previous.iter().find(same));
            (old.map_or_else(now, |(at, _)| *at), m.clone())
        })
        .collect()
}

fn has_clock(head: &Head) -> bool {
    head.status == Status::Working || !head.jobs.is_empty()
}

impl Render for Feed {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _cost = crate::perf::sample("feed", cx);
        self.pause_for_selection(window, cx);
        if cx.reduce_motion() || !self.list.is_following_tail() {
            self.arrival = Default::default();
        } else if self.arrival.advance(cx.background_executor().now()) {
            window.request_animation_frame();
        }
        if let Some(page) = &mut self.page {
            page.keep_rows(&self.list, window, cx);
        }
        self.continue_page(window, cx);
        self.tick(cx);
        let fonts = crate::look::font_revision();
        if self.fonts != fonts {
            self.fonts = fonts;
            self.list.remeasure_items(0..self.list.item_count());
        }
        let look = Look::of(cx);
        self.prose.get_mut().retire();
        self.prose.get_mut().measuring = self.answers.settling;
        self.place_divider();
        self.ready_views(look, window, cx);
        let feed = cx.entity();
        let sized = feed.clone();
        let had_button = self.is_away();
        let news = self.history.news;
        let label = if news {
            tr::NEW_MESSAGES.get()
        } else {
            tr::TO_LAST_MESSAGE.get()
        };
        let back = had_button.then(|| {
            div()
                .absolute()
                .bottom(px(10.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("to-end")
                        .role(gpui::Role::Button)
                        .aria_label(label)
                        .debug_selector(|| "to-end".into())
                        // Do not let the row under this floating button take
                        // focus just before the history page is detached.
                        .block_mouse_except_scroll()
                        .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(px(32.))
                        .when(news, |d| {
                            d.px(px(12.)).gap(px(6.)).text_size(px(13.)).child(label)
                        })
                        .when(!news, |d| d.w(px(32.)))
                        .rounded_full()
                        .border_1()
                        .border_color(look.border)
                        .bg(look.over)
                        .shadow_md()
                        .cursor_pointer()
                        .child(icon("arrow-down", 15., look.muted))
                        .tooltip(move |_, cx| cx.new(|_| Tip(label.to_owned().into())).into())
                        .on_click(cx.listener(|feed, _, _, cx| feed.to_end(cx))),
                )
        });
        let measured = feed.clone();
        let progress = self.progress(look, cx);
        let content = div()
            .size_full()
            .relative()
            .track_focus(&self.margins)
            .key_context("FeedMargins")
            .on_scroll(cx.listener(|feed, event: &gpui::ScrollEvent, _, _| {
                if feed.page.is_none() {
                    let delta = event.delta.pixel_delta(px(20.)).y;
                    if delta > px(0.) {
                        feed.list.set_follow_mode(FollowMode::Normal);
                    }
                    if delta != px(0.) {
                        feed.history.stop_resume();
                        feed.history.down = delta < px(0.);
                    }
                }
            }))
            .on_mouse_move(
                cx.listener(|feed, event: &gpui::MouseMoveEvent, window, cx| {
                    if event.dragging() {
                        feed.pause_for_selection(window, cx);
                    }
                }),
            )
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|feed, event: &gpui::MouseUpEvent, window, cx| {
                    feed.pause_for_selection(window, cx);
                    // A word selected with a double click has no drag
                    // endpoints. Check the participant under this click.
                    if event.click_count >= 2
                        && feed.page.is_none()
                        && feed.list.is_following_tail()
                        && gpui_base::TextSelection::is_selectable_at(event.position, window, cx)
                        && gpui_base::TextSelection::has_selection(window, cx)
                    {
                        feed.list.set_follow_mode(FollowMode::Normal);
                    }
                }),
            )
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|feed, event: &gpui::MouseDownEvent, window, cx| {
                    if !window.default_prevented()
                        && !gpui_base::TextSelection::is_selectable_at(event.position, window, cx)
                    {
                        feed.margins.focus(window, cx);
                    }
                }),
            )
            .on_action(|_: &gpui_base::input::Copy, window, cx| {
                let text = gpui_base::TextSelection::selected_text(window, cx);
                if text.trim().is_empty() {
                    cx.propagate();
                } else {
                    // Match a copy started directly on the first letter.
                    let text = text.trim_end_matches('\n').to_owned();
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            })
            .on_mouse_up(
                gpui::MouseButton::Right,
                cx.listener(|feed, event, window, cx| feed.context_menu(None, event, window, cx)),
            )
            .bg(look.back)
            .text_color(look.text)
            .text_size(px(TEXT))
            // Laid out before the rows, which ask for it.
            .child(
                canvas(
                    move |bounds, _, cx| {
                        sized.update(cx, |feed, cx| {
                            if feed.size != bounds.size {
                                feed.size = bounds.size;
                                if feed.rail.enabled {
                                    let me = cx.weak_entity();
                                    cx.defer(move |cx| {
                                        let _ = me.update(cx, |_, cx| cx.notify());
                                    });
                                }
                            }
                        })
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                list(self.list.clone(), move |index, window, cx| {
                    feed.update(cx, |feed, cx| feed.part_view(index, window, cx))
                })
                // Match Kit's 14 px text and 1.5 line spacing for wheel input.
                .when(self.page.is_none(), |list| {
                    list.with_scroll_line_height(px(TEXT * 1.5))
                })
                .size_full(),
            )
            .child(
                canvas(
                    move |_, _, cx| {
                        measured.update(cx, |feed, cx| feed.measured(had_button, cx));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when(self.page.is_some(), |view| {
                view.child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(gpui_base::Scrollbar::vertical(&self.list)),
                )
            })
            .children(progress)
            .children(back)
            .children(self.message_rail(look, window, cx))
            .children(self.large(cx));
        // A page and the conversation beside it each have their own reading
        // order. Drags below the last paragraph stay with the original pane.
        gpui_base::TextSelection::boundary(cx.entity_id(), content)
    }
}
