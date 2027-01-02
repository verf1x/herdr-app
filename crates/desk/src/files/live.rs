//! A page or a film that lives in the panel. The browser engine of the system
//! draws it beneath the window's own picture, so menus and cards lie over it.

mod screen;
use super::paper::act;
use feed::lang::book as tr;
use feed::look::{Look, TEXT};
use feed::places::{Leads, Place, leads};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, Global, KeyBinding,
    MouseButton, PathPromptOptions, Subscription, Task, WeakEntity, Window, actions, div, px,
};
use gpui_base::input::{Input, InputState};
use papers::Revision;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use web::{Asked, Event, Fail, Page, Question, Want};

actions!(live, [LoadAgain, SayYes, SayNo]);

/// One nobody looks at for so long is closed; it opens anew for the next look.
const IDLE: Duration = Duration::from_secs(15 * 60);
/// What comes sooner needs no word about waiting.
const SLOW: Duration = Duration::from_millis(350);

pub(super) const RELOAD: &str = if cfg!(target_os = "macos") {
    "cmd-r"
} else {
    "ctrl-r"
};

pub fn keys(cx: &mut App) {
    screen::keys(cx);
    cx.bind_keys([
        KeyBinding::new(RELOAD, LoadAgain, Some("Files")),
        KeyBinding::new("enter", SayYes, Some("LiveAsks")),
        KeyBinding::new("escape", SayNo, Some("LiveAsks")),
        // Before the field, which has them for itself.
        KeyBinding::new("enter", SayYes, Some("LiveAsks > Input")),
        KeyBinding::new("escape", SayNo, Some("LiveAsks > Input")),
    ]);
}

type Tell = Rc<dyn Fn(Event)>;

/// What opens a page: the tests put one in its place that draws nothing.
pub struct Browser(pub Rc<Opens>);

type Opens = dyn Fn(Want, Tell) -> Option<Box<dyn Page>>;

impl Global for Browser {}

pub enum Said {
    /// There is something to see, or a reason why not.
    Ready,
    /// The person went on to this file.
    Open(Place),
    Menu(Rc<web::Hit>, gpui::Point<gpui::Pixels>),
    Download {
        path: PathBuf,
        suggested: String,
    },
    Saved(PathBuf),
    Browser,
    /// The film has to be shown in another way.
    Mute,
}

#[derive(Clone, Debug, PartialEq)]
enum Fails {
    Of(Fail),
    /// Nothing here can draw a page.
    Nothing,
}

struct Open {
    view: screen::Display,
    page: Box<dyn Page>,
    zoom: f32,
    _hears: Task<()>,
}

struct Asks {
    question: Question,
    field: Option<Entity<InputState>>,
    focus: FocusHandle,
    /// The keyboard goes back there.
    back: Option<FocusHandle>,
    _sees: Option<Subscription>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Visibility {
    /// An alert can arrive before the first frame and unblock it.
    Preparing,
    Visible,
    Hidden,
}

pub struct Live {
    path: PathBuf,
    root: PathBuf,
    /// A film: where the page with its player is put.
    film: Option<PathBuf>,
    /// Only one conversion attempt per opening, after the player rejects the original.
    compatible: bool,
    movie: Option<(u32, u32)>,
    surface: Rc<Surface>,
    open: Option<Open>,
    opens: Option<Task<()>>,
    /// The version of the file that is loaded.
    version: Option<Revision>,
    /// Latest known version on disk. A live page can still contain a form
    /// the person is editing, so only an explicit reload adopts it.
    disk: Option<Revision>,
    suffix: String,
    visibility: Visibility,
    picker: Option<Task<()>>,
    dark: bool,
    is_shown: bool,
    is_slow: bool,
    fails: Option<Fails>,
    pub title: String,
    pub loads: bool,
    /// Why something it wanted to save is not there.
    not_saved: Option<String>,
    asks: Option<Asks>,
    rests: Option<Task<()>>,
}

impl EventEmitter<Said> for Live {}

// Behaviour follows herdr-kit@ee91d78220cf5ca15662f83687308ade901e33b2
// (preview.js, viewer.js, MIT, see licenses/herdr-kit-MIT.txt).
/// Each window keeps its own three previews. Papers hold weak references
/// so their navigation history cannot keep more WebKit views alive.
#[derive(Clone, Default)]
pub(super) struct Previews(Rc<std::cell::RefCell<Views>>);

#[derive(Default)]
struct Views {
    pages: Vec<Entity<Live>>,
    shown: Option<WeakEntity<Live>>,
}

impl Previews {
    pub fn page(
        &self,
        path: PathBuf,
        root: PathBuf,
        film: Option<PathBuf>,
        cx: &mut App,
    ) -> Entity<Live> {
        let mut views = self.0.borrow_mut();
        if let Some(page) = views.pages.iter().find(|p| {
            let page = p.read(cx);
            page.path == path && page.root == root && page.film == film
        }) {
            return page.clone();
        }
        let page = cx.new(|_| Live::new(path, root, film));
        if views.pages.len() == 3 {
            let at = views
                .pages
                .iter()
                .position(|p| Some(p.downgrade()) != views.shown)
                .unwrap_or_default();
            views.pages.remove(at);
        }
        views.pages.push(page.clone());
        page
    }

    // Hiding a tab only pauses media. Disabling HTML must also stop
    // scripts and any pending browser launch, including cached pages.
    pub fn close_pages(&self, cx: &mut App) {
        let mut views = self.0.borrow_mut();
        let Views { pages, shown } = &mut *views;
        pages.retain(|page| {
            if page.read(cx).film.is_some() {
                return true;
            }
            if shown.as_ref() == Some(&page.downgrade()) {
                *shown = None;
            }
            page.update(cx, |live, _| {
                live.rests = None;
                live.close();
            });
            false
        });
    }

    pub fn look_at(&self, shown: Option<WeakEntity<Live>>, window: &Window, cx: &mut App) {
        let mut views = self.0.borrow_mut();
        if views.shown == shown {
            return;
        }
        let was = std::mem::replace(&mut views.shown, shown.clone());
        if let Some(at) = views
            .pages
            .iter()
            .position(|p| Some(p.downgrade()) == shown)
        {
            let page = views.pages.remove(at);
            views.pages.push(page);
        }
        drop(views);
        if let Some(was) = was {
            let _ = was.update(cx, |live, cx| {
                live.visibility = Visibility::Hidden;
                live.picker = None;
                live.asks = None;
                live.retire(cx);
            });
            // Let GPUI unmount the native view and return the keyboard first.
            // A quick round trip must not pause the page just made visible.
            window.defer(cx, move |_, cx| {
                let _ = was.update(cx, |live, cx| {
                    if live.visibility == Visibility::Hidden
                        && let Some(open) = &live.open
                    {
                        open.view.hide(cx);
                        open.page.pause();
                    }
                });
            });
        }
        if let Some(shown) = shown {
            let _ = shown.update(cx, |live, _| {
                live.rests = None;
                live.visibility = Visibility::Visible;
            });
        }
    }
}

impl Live {
    /// `film`: the folder for the page with its player, when it is one.
    pub fn new(path: PathBuf, root: PathBuf, film: Option<PathBuf>) -> Self {
        Self {
            path,
            root,
            film,
            compatible: false,
            movie: None,
            surface: Default::default(),
            open: None,
            opens: None,
            version: None,
            disk: None,
            suffix: String::new(),
            visibility: Visibility::Hidden,
            picker: None,
            dark: false,
            is_shown: false,
            is_slow: false,
            fails: None,
            title: String::new(),
            loads: false,
            not_saved: None,
            asks: None,
            rests: None,
        }
    }

    /// Includes pages that started preparing but were superseded before
    /// the first frame was ready.
    fn retire(&mut self, cx: &mut Context<Self>) {
        self.rests = Some(cx.spawn(async move |live, cx| {
            cx.background_executor().timer(IDLE).await;
            let _ = live.update(cx, |live, _| live.close());
        }));
    }

    /// Superseded before being shown. A dialog from this page would have
    /// nobody to answer it. Drop the receiver before the view is reused.
    pub(super) fn cancel_opening(&mut self) {
        if self.visibility == Visibility::Preparing {
            self.visibility = Visibility::Hidden;
            self.rests = None;
            self.close();
        }
    }

    fn close(&mut self) {
        self.compatible = false;
        self.fails = None;
        self.picker = None;
        self.title.clear();
        self.not_saved = None;
        self.movie = None;
        self.surface = Default::default();
        (self.open, self.opens, self.asks) = (None, None, None);
        (self.is_shown, self.loads, self.is_slow) = (false, false, false);
    }

    pub fn ready(&self) -> bool {
        self.is_shown || self.is_slow || self.asks.is_some() || self.fails.is_some()
    }

    pub fn changed(&self) -> bool {
        self.open.is_some() && self.version != self.disk
    }

    /// Keep a form or a scrolled page intact on ordinary file notifications.
    /// A different address is a new navigation even when the file is unchanged.
    pub fn of(
        &mut self,
        version: Option<Revision>,
        suffix: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.suffix != suffix {
            self.close();
            self.suffix = suffix.to_owned();
        }
        if self.disk != version {
            self.disk = version;
            if self.film.is_some() || self.fails.is_some() {
                self.close();
            }
            cx.notify();
        }
        self.start(window, cx);
    }

    pub(super) fn again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.not_saved = None;
        self.version.clone_from(&self.disk);
        match (self.fails.take(), &self.open) {
            (None, Some(open)) => open.page.reload(),
            _ => {
                self.close();
                self.start(window, cx);
            }
        }
        cx.notify();
    }

    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_some() || self.opens.is_some() || self.fails.is_some() {
            return;
        }
        self.version.clone_from(&self.disk);
        if self.visibility == Visibility::Hidden {
            self.retire(cx);
            self.visibility = Visibility::Preparing;
        }
        let slow = cx.spawn(async move |live, cx| {
            cx.background_executor().timer(SLOW).await;
            let _ = live.update(cx, |live: &mut Self, cx| {
                live.is_slow = !live.is_shown;
                cx.emit(Said::Ready);
                cx.notify();
            });
        });
        let (path, all) = (self.path.clone(), self.film.clone());
        let stamp = match &self.version {
            Some(Revision::Metadata(stamp)) => Some(*stamp),
            _ => None,
        };
        let slots = crate::preview_slots(cx);
        // The native player uses a generated file. Chromium serves the
        // controls from memory and grants access to the selected film only.
        let make_player = cfg!(target_os = "macos") || cx.has_global::<Browser>();
        let compatible = self.compatible;
        let player = cx.background_spawn(async move {
            let Some(all) = all else {
                return Ok(None);
            };
            if !make_player && !compatible {
                return Ok(None);
            }
            let _slot = slots.preparing().await;
            if compatible {
                let clip = papers::playable(&path, &all, stamp)?;
                if !make_player {
                    return Ok(Some(clip));
                }
                let parts = clip.parent().ok_or(papers::Why::Gone)?;
                return papers::player(&clip, parts).map(Some);
            }
            let parts = papers::parts(&all, &path, stamp.unwrap_or_default())?;
            papers::player(&path, &parts).map(Some)
        });
        self.opens = Some(cx.spawn_in(window, async move |live, cx| {
            let player = player.await;
            let _ = live.update_in(cx, |live, window, cx| match player {
                Ok(player) => live.open(player, window, cx),
                Err(_) if compatible => {
                    live.close();
                    cx.emit(Said::Mute);
                    cx.notify();
                }
                Err(why) => {
                    let why = match why {
                        papers::Why::Gone => Fail::Gone,
                        why => Fail::Other(super::why(&why)),
                    };
                    live.fail(Fails::Of(why), cx);
                }
            });
            // It is told apart by whether something is shown when its time comes.
            slow.await;
        }));
        cx.notify();
    }

    fn open(&mut self, player: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let home = std::env::home_dir().unwrap_or_default();
        self.dark = Look::of(cx).dark;
        let want = Want {
            plays: self.film.is_some(),
            // Its film lies elsewhere, and the page is this app's own.
            root: match player.is_some() {
                true => PathBuf::from("/"),
                false => self.root.clone(),
            },
            suffix: self.suffix.clone(),
            path: player.unwrap_or_else(|| self.path.clone()),
            dark: self.dark,
            downloads: home.join("Downloads"),
            keeps: true,
        };
        let (tell, hears) = async_channel::unbounded();
        let tell: Tell = Rc::new(move |event| _ = tell.try_send(event));
        let page = match cx.try_global::<Browser>().map(|b| b.0.clone()) {
            Some(open) => open(want, tell.clone()),
            None => web::open(want, tell.clone()),
        };
        let Some(page) = page else {
            return self.fail(Fails::Nothing, cx);
        };
        let Some(view) = screen::Display::from(page.view(), self.film.is_some(), tell, window, cx)
        else {
            return self.fail(Fails::Nothing, cx);
        };
        let hears = cx.spawn_in(window, async move |live, cx| {
            while let Ok(event) = hears.recv().await {
                let heard = live.update_in(cx, |live, window, cx| live.hear(event, window, cx));
                if heard.is_err() {
                    return;
                }
            }
        });
        self.open = Some(Open {
            view,
            page,
            zoom: 1.,
            _hears: hears,
        });
    }

    fn fail(&mut self, why: Fails, cx: &mut Context<Self>) {
        self.asks = None;
        self.fails = Some(why);
        cx.emit(Said::Ready);
        cx.notify();
    }

    fn hear(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Copy(text) => {
                if self.visibility == Visibility::Visible
                    && self.is_shown
                    && self.film.is_none()
                    && self.asks.is_none()
                    && window.is_window_active()
                {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
                return;
            }
            Event::Movie(w, h) => {
                if w > 0 && h > 0 && self.film.is_some() {
                    self.movie = Some((w, h));
                }
            }
            Event::Menu(hit) => {
                let area = self.surface.bounds.get();
                if self.visibility != Visibility::Visible
                    || self.asks.is_some()
                    || !self.is_shown
                    || area.is_empty()
                    || hit.position.iter().any(|v| !(0.0..=1.0).contains(v))
                {
                    return;
                }
                let at = area.origin
                    + gpui::point(
                        area.size.width * hit.position[0],
                        area.size.height * hit.position[1],
                    );
                cx.emit(Said::Menu(hit, at));
                return;
            }
            Event::Shown => {
                (self.is_shown, self.is_slow) = (true, false);
                cx.emit(Said::Ready);
            }
            Event::Title(title) => self.title = title,
            Event::Loading(loads) => self.loads = loads,
            Event::Asks(_) if self.visibility == Visibility::Hidden => return,
            Event::Link(_) | Event::Chooses { .. } | Event::Saved(_) | Event::Download { .. }
                if self.visibility != Visibility::Visible =>
            {
                return;
            }
            Event::Link(url) => match leads(&url) {
                Some(Leads::Page(url) | Leads::Out(url)) => cx.open_url(&url),
                Some(Leads::File(place)) => cx.emit(Said::Open(place)),
                None => {}
            },
            Event::Asks(question) => {
                self.ask(question, window, cx);
                cx.emit(Said::Ready);
            }
            Event::Chooses {
                many,
                folders,
                answer,
            } => {
                let paths = cx.prompt_for_paths(PathPromptOptions {
                    files: !folders,
                    directories: folders,
                    multiple: many,
                    prompt: None,
                });
                self.picker = Some(cx.spawn(async move |_, _| {
                    if let Ok(Ok(Some(paths))) = paths.await {
                        answer.give(paths);
                    }
                }));
            }
            Event::Download { path, suggested } if self.film.is_none() => {
                cx.emit(Said::Download { path, suggested })
            }
            Event::Download { .. } => return,
            Event::Saved(path) => cx.emit(Said::Saved(path)),
            Event::NotSaved(why) => self.not_saved = Some(why),
            Event::Fails(Fail::NoBrowser) if self.film.is_some() => {
                self.close();
                cx.emit(Said::Mute);
            }
            Event::Fails(Fail::Mute) if self.film.is_some() && !self.compatible => {
                self.close();
                if self.visibility == Visibility::Hidden {
                    return;
                }
                self.compatible = true;
                self.start(window, cx);
            }
            Event::Fails(Fail::Mute) => {
                self.close();
                cx.emit(Said::Mute);
            }
            Event::Fails(why) => self.fail(Fails::Of(why), cx),
        }
        cx.notify();
    }

    fn ask(&mut self, question: Question, window: &mut Window, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        let field = match &question.kind {
            Asked::Prompt(first) => Some(cx.new(|cx| {
                let mut field = InputState::new(window, cx);
                field.set_value(first.clone(), window, cx);
                field.set_selected_range(0..first.len(), cx);
                field
            })),
            _ => None,
        };
        // Who writes elsewhere goes on writing there.
        let own = self.open.as_ref().map(|o| o.view.focus_handle(cx));
        let back = own.filter(|own| own.is_focused(window));
        if back.is_some() {
            match &field {
                Some(field) => field.focus_handle(cx).focus(window, cx),
                None => focus.focus(window, cx),
            }
        }
        let sees = field
            .as_ref()
            .map(|field| cx.observe(field, |_, _, cx| cx.notify()));
        self.asks = Some(Asks {
            question,
            field,
            focus,
            back,
            _sees: sees,
        });
    }

    fn reply(&mut self, yes: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(asks) = self.asks.take() else {
            return;
        };
        if yes {
            let words = asks.field.map(|f| f.read(cx).value().to_string());
            asks.question.answer.give(words.unwrap_or_default());
        }
        if let Some(back) = asks.back {
            back.focus(window, cx);
        }
        cx.notify();
    }

    fn card(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let asks = self.asks.as_ref()?;
        let no = (asks.question.kind != Asked::Alert).then(|| {
            act("live-no", tr::CANCEL.get(), false, look)
                .on_click(cx.listener(|live, _, window, cx| live.reply(false, window, cx)))
        });
        let yes = act("live-yes", "OK", true, look)
            .on_click(cx.listener(|live, _, window, cx| live.reply(true, window, cx)));
        let field = asks.field.as_ref().map(|field| {
            div()
                .px(px(10.))
                .py(px(6.))
                .rounded(px(9.))
                .border_1()
                .border_color(look.border)
                .bg(look.back)
                .child(Input::new(field))
        });
        let card = div()
            .id("live-asks")
            .debug_selector(|| "live-asks".into())
            .key_context("LiveAsks")
            .track_focus(&asks.focus)
            .w(px(380.))
            .max_w_full()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .rounded(px(12.))
            .border_1()
            .border_color(look.border)
            .bg(look.over)
            .shadow_lg()
            .text_size(px(TEXT))
            .on_action(cx.listener(|live, _: &SayYes, window, cx| live.reply(true, window, cx)))
            .on_action(cx.listener(|live, _: &SayNo, window, cx| live.reply(false, window, cx)))
            .child(
                div()
                    .id("live-said")
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .child(asks.question.words.clone()),
            )
            .children(field)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(6.))
                    .children(no)
                    .child(yes),
            );
        let layer = div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(48.))
            .px(px(16.))
            .bg(gpui::black().opacity(0.33))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(card);
        Some(layer.into_any_element())
    }

    fn told(&self, why: &Fails, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let words = match why {
            Fails::Nothing => tr::PAGES_CANT_BE_SHOWN_HERE_ON.get().to_owned(),
            Fails::Of(Fail::NoBrowser) => tr::PAGES_NEED_BROWSER.get().to_owned(),
            Fails::Of(Fail::Gone) => tr::FILE_IS_NO_LONGER_THERE.get().to_owned(),
            Fails::Of(Fail::Other(why)) => {
                let words = tr::PAGE_COULD_NOT_BE_OPENED.get();
                format!("{words}: {why}")
            }
            Fails::Of(Fail::Closed | Fail::Mute) => tr::PAGE_PROCESS_ENDED.get().to_owned(),
        };
        let again = (*why != Fails::Nothing).then(|| {
            act("live-again", tr::TRY_AGAIN.get(), true, look)
                .on_click(cx.listener(|live, _, window, cx| live.again(window, cx)))
        });
        let out = act("live-out", tr::OPEN_IN_BROWSER.get(), false, look).on_click(cx.listener(
            |_, _, _, cx| {
                cx.emit(Said::Browser);
            },
        ));
        div()
            .debug_selector(|| "live-fails".into())
            .size_full()
            .child(crate::changes::empty(words, look))
            .child(
                div()
                    .px(px(14.))
                    .flex()
                    .gap(px(6.))
                    .children(again)
                    .child(out),
            )
            .into_any_element()
    }
}

type Area = gpui::Bounds<gpui::Pixels>;
type Size = gpui::Size<gpui::Pixels>;

/// Keep the right edge fixed and clip the previous layout while a
/// splitter moves. Only its last width should reflow a live document.
#[derive(Default)]
struct Surface {
    layout: std::cell::Cell<Size>,
    bounds: std::cell::Cell<Area>,
    pending: std::cell::RefCell<Option<(Size, Task<()>)>>,
}

impl Surface {
    fn place(&self, mut area: Area, live: WeakEntity<Live>, cx: &App) -> Area {
        let last = self.layout.get();
        let mut pending = self.pending.borrow_mut();
        if last == Size::default() || last == area.size {
            *pending = None;
        } else if cx.has_active_drag() || pending.is_some() {
            if pending.as_ref().is_none_or(|(size, _)| *size != area.size) {
                let size = area.size;
                let task = cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(90))
                        .await;
                    let _ = live.update(cx, |page, cx| {
                        page.surface.pending.take();
                        page.surface.layout.set(Size::default());
                        cx.notify();
                    });
                });
                *pending = Some((size, task));
            }
            area.origin.x = area.right() - last.width;
            area.size = last;
        }
        self.layout.set(area.size);
        area
    }
}

// Player dimensions follow KirillSachkov/herdr-kit@0fe9b6676509f299e2064c234807dfd3fac2f44e
// (preview.js, MIT, see licenses/herdr-kit-MIT.txt). Empty margins belong
// to the panel. Keep room for the native controls on a narrow film.
fn player(area: Area, movie: Option<(u32, u32)>) -> Area {
    let Some((w, h)) = movie else { return area };
    let width = f32::from(area.size.width);
    let height = f32::from(area.size.height);
    let scale = (width / w as f32).min(height / h as f32);
    let target = gpui::size(
        px((w as f32 * scale).round().max(300.).min(width)),
        px((h as f32 * scale).round().max(160.).min(height)),
    );
    let origin = area.origin
        + gpui::point(
            (area.size.width - target.width) * 0.5,
            (area.size.height - target.height) * 0.5,
        );
    gpui::Bounds::new(origin, target)
}

impl Render for Live {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        self.rests = None;
        self.visibility = Visibility::Visible;
        self.start(window, cx);
        if let Some(open) = &mut self.open {
            if self.dark != look.dark {
                open.page.dress(look.dark);
                self.dark = look.dark;
            }
            if open.zoom != window.content_zoom() {
                open.zoom = window.content_zoom();
                open.page.zoom(open.zoom);
            }
        }
        let body = match (&self.fails, &self.open) {
            (Some(why), _) => {
                let why = why.clone();
                Some(self.told(&why, look, cx))
            }
            (None, Some(open)) if self.is_shown => {
                let layer = open.view.element(look, cx);
                let movie = self.film.as_ref().map(|_| self.movie.unwrap_or((16, 9)));
                let surface = self.surface.clone();
                let live = cx.weak_entity();
                let mut view = div()
                    .debug_selector(|| "live-page".into())
                    .size_full()
                    .child(layer)
                    .into_any_element();
                Some(
                    gpui::canvas(
                        move |area, window, cx| {
                            let place = player(surface.place(area, live, cx), movie);
                            surface.bounds.set(place);
                            window.with_content_mask(
                                Some(gpui::ContentMask { bounds: area }),
                                |window| {
                                    view.prepaint_as_root(
                                        place.origin,
                                        place.size.map(gpui::AvailableSpace::Definite),
                                        window,
                                        cx,
                                    );
                                },
                            );
                            view
                        },
                        |area, mut view, window, cx| {
                            window.with_content_mask(
                                Some(gpui::ContentMask { bounds: area }),
                                |window| view.paint(window, cx),
                            );
                        },
                    )
                    .size_full()
                    .into_any_element(),
                )
            }
            _ => self.is_slow.then(|| super::opening(look)),
        };
        let bar = self.not_saved.as_ref().map(|why| {
            let words = tr::IT_COULD_NOT_BE_SAVED.get();
            let text = if why.is_empty() {
                words.to_owned()
            } else {
                format!("{words}: {why}")
            };
            super::foot(look).child(text)
        });
        div()
            .key_context("Live")
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(|live, _: &LoadAgain, window, cx| live.again(window, cx)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .children(body)
                    .children(self.card(look, cx)),
            )
            .children(bar)
    }
}
