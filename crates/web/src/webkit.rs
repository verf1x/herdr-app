//! WebKit, as macOS has it.

use crate::{Answer, Asked, Event, Fail, Page, Question, Want};
use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSEvent, NSEventModifierFlags, NSMenu,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSKeyValueChangeKey, NSKeyValueObservingOptions,
    NSObjectNSKeyValueObserverRegistration, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
    NSURL, NSURLErrorCancelled, NSURLErrorDomain, NSURLErrorFileDoesNotExist, NSURLResponse,
};
use objc2_web_kit::{
    WKAudiovisualMediaTypes, WKContentWorld, WKDownload, WKDownloadDelegate, WKFrameInfo,
    WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate,
    WKNavigationResponse, WKNavigationResponsePolicy, WKOpenPanelParameters, WKScriptMessage,
    WKScriptMessageHandler, WKUIDelegate, WKUserContentController, WKUserScript,
    WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
    WKWindowFeatures,
};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// So long after a press or a key a page does what the person wants.
const TOUCH: Duration = Duration::from_secs(3);
/// One that ends again so soon is not started a third time.
const AGAIN: Duration = Duration::from_secs(3);
/// WebKit's own word for “the answer was no”.
const REFUSED: isize = 102;
/// What is watched of the view.
const TITLE: &str = "title";
const LOADING: &str = "loading";

type Touched = Rc<Cell<Option<Instant>>>;

define_class!(
    /// The view knows when the person has touched it.
    // SAFETY: WKWebView supports subclasses. Route editing to its own responder.
    #[unsafe(super(WKWebView))]
    #[thread_kind = MainThreadOnly]
    #[name = "HerdrNativePage"]
    #[ivars = Touched]
    struct View;

    impl View {
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.touch();
            unsafe { msg_send![super(self), mouseDown: event] }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            // The press may have been held for long; it counts when it is let go.
            self.touch();
            unsafe { msg_send![super(self), mouseUp: event] }
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self,event:&NSEvent) {
            self.touch();
            unsafe { msg_send![super(self), rightMouseDown: event] }
        }

        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, event: &NSEvent) {
            self.touch();
            unsafe { msg_send![super(self), otherMouseDown: event] }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            self.touch();
            unsafe { msg_send![super(self), keyDown: event] }
        }

        #[unsafe(method(performKeyEquivalent:))]
        fn key_equivalent(&self, event: &NSEvent) -> Bool {
            self.touch();
            if self.edit(event) {
                return Bool::YES;
            }
            unsafe { msg_send![super(self), performKeyEquivalent: event] }
        }

        #[unsafe(method(didCloseMenu:withEvent:))]
        fn menu_closed(&self, menu: &NSMenu, event: Option<&NSEvent>) {
            self.touch();
            unsafe { msg_send![super(self), didCloseMenu: menu, withEvent: event] }
        }
    }
);

impl View {
    // AppKit would normally send these actions through the Edit menu.
    // GPUI owns that menu and has a separate undo stack for its text fields.
    fn edit(&self, event: &NSEvent) -> bool {
        use NSEventModifierFlags as Mods;
        let flags = event.modifierFlags();
        if !flags.contains(Mods::Command) || flags.intersects(Mods::Option | Mods::Control) {
            return false;
        }
        let Some(key) = event.charactersIgnoringModifiers() else {
            return false;
        };
        let shift = flags.contains(Mods::Shift);
        match key.to_string().to_ascii_lowercase().as_str() {
            "z" => {
                if let Some(history) = self.undoManager() {
                    if shift && history.canRedo() {
                        history.redo();
                    } else if !shift && history.canUndo() {
                        history.undo();
                    }
                }
            }
            "a" if !shift => unsafe {
                let _: () = msg_send![self, selectAll: None::<&AnyObject>];
            },
            "c" if !shift && self.respondsToSelector(objc2::sel!(copy:)) => unsafe {
                let _: () = msg_send![self, copy: None::<&AnyObject>];
            },
            "x" if !shift && self.respondsToSelector(objc2::sel!(cut:)) => unsafe {
                let _: () = msg_send![self, cut: None::<&AnyObject>];
            },
            _ => return false,
        }
        true
    }

    fn touch(&self) {
        self.ivars().set(Some(Instant::now()));
    }
}

struct Heard {
    want: Want,
    tell: Rc<dyn Fn(Event)>,
    touched: Touched,
    /// When the process of the page ended last.
    ended: Cell<Option<Instant>>,
    /// Downloads on their way, and where each goes.
    saves: RefCell<Vec<(Retained<WKDownload>, PathBuf)>>,
}

define_class!(
    /// Hears everything WebKit has to say of one page.
    // SAFETY: NSObject has no rules for those that come of it.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HerdrNativePageEars"]
    #[ivars = Heard]
    struct Ears;

    unsafe impl NSObjectProtocol for Ears {}

    impl Ears {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observed(
            &self,
            path: Option<&NSString>,
            view: Option<&WKWebView>,
            _change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
            _context: *mut c_void,
        ) {
            let (Some(path), Some(view)) = (path, view) else {
                return;
            };
            if path.to_string() == LOADING {
                self.tell(Event::Loading(unsafe { view.isLoading() }));
            } else if let Some(title) = unsafe { view.title() } {
                self.tell(Event::Title(title.to_string()));
            }
        }
    }

    #[allow(non_snake_case)]
    unsafe impl WKNavigationDelegate for Ears {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            _: &WKWebView,
            action: &WKNavigationAction,
            decide: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            decide.call((self.decides(action),));
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(
            &self,
            _: &WKWebView,
            response: &WKNavigationResponse,
            decide: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
        ) {
            decide.call((match unsafe { response.canShowMIMEType() } {
                true => WKNavigationResponsePolicy::Allow,
                false if self.touched() => WKNavigationResponsePolicy::Download,
                false => WKNavigationResponsePolicy::Cancel,
            },));
        }

        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn action_saves(&self, _: &WKWebView, _: &WKNavigationAction, download: &WKDownload) {
            unsafe { download.setDelegate(Some(ProtocolObject::from_ref(self))) };
        }

        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn response_saves(&self, _: &WKWebView, _: &WKNavigationResponse, download: &WKDownload) {
            unsafe { download.setDelegate(Some(ProtocolObject::from_ref(self))) };
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn shows(&self, _: &WKWebView, _: Option<&WKNavigation>) {
            self.tell(Event::Shown);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn fails(&self, _: &WKWebView, _: Option<&WKNavigation>, error: &NSError) {
            let domain = error.domain().to_string();
            let is_web = domain == unsafe { NSURLErrorDomain }.to_string();
            match error.code() {
                code if is_web && code == NSURLErrorCancelled => {}
                code if is_web && code == NSURLErrorFileDoesNotExist => {
                    self.tell(Event::Fails(Fail::Gone));
                }
                REFUSED if domain == "WebKitErrorDomain" => {}
                _ => {
                    let why = error.localizedDescription().to_string();
                    self.tell(Event::Fails(Fail::Other(why)));
                }
            }
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn died(&self, view: &WKWebView) {
            let heard = self.ivars();
            let last = heard.ended.replace(Some(Instant::now()));
            match last.is_some_and(|t| t.elapsed() < AGAIN) {
                true => self.tell(Event::Fails(Fail::Closed)),
                false => load(view, &heard.want),
            }
        }
    }

    unsafe impl WKUIDelegate for Ears {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn new_window(
            &self,
            _: &WKWebView,
            _: &WKWebViewConfiguration,
            action: &WKNavigationAction,
            _: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            self.link(&address(action));
            None
        }

        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn alert(&self, _: &WKWebView, words: &NSString, _: &WKFrameInfo, done: &DynBlock<dyn Fn()>) {
            let done = done.copy();
            self.ask(Asked::Alert, words, Answer::new(move |_| done.call(())));
        }

        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn confirm(&self, _: &WKWebView, words: &NSString, _: &WKFrameInfo, done: &DynBlock<dyn Fn(Bool)>) {
            let done = done.copy();
            let answer = Answer::new(move |said: Option<String>| done.call((said.is_some().into(),)));
            self.ask(Asked::Confirm, words, answer);
        }

        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn prompt(
            &self,
            _: &WKWebView,
            words: &NSString,
            first: Option<&NSString>,
            _: &WKFrameInfo,
            done: &DynBlock<dyn Fn(*mut NSString)>,
        ) {
            let done = done.copy();
            let answer = Answer::new(move |said: Option<String>| {
                let said = said.map(|s| NSString::from_str(&s));
                done.call((said.as_deref().map_or(std::ptr::null_mut(), |s| std::ptr::from_ref(s).cast_mut()),));
            });
            let first = first.map(|f| f.to_string()).unwrap_or_default();
            self.ask(Asked::Prompt(first), words, answer);
        }

        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn choose(
            &self,
            _: &WKWebView,
            wants: &WKOpenPanelParameters,
            _: &WKFrameInfo,
            done: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>,
        ) {
            let done = done.copy();
            let answer = Answer::new(move |paths: Option<Vec<PathBuf>>| {
                let urls = paths.map(|all| {
                    let all: Vec<_> = all.iter().map(|p| file(p)).collect();
                    NSArray::from_retained_slice(&all)
                });
                done.call((urls.as_deref().map_or(std::ptr::null_mut(), |u| std::ptr::from_ref(u).cast_mut()),));
            });
            let (many, folders) = unsafe { (wants.allowsMultipleSelection(), wants.allowsDirectories()) };
            self.tell(Event::Chooses { many, folders, answer });
        }
    }

    unsafe impl WKDownloadDelegate for Ears {
        #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
        fn save_where(
            &self,
            download: &WKDownload,
            response: &NSURLResponse,
            name: &NSString,
            to: &DynBlock<dyn Fn(*mut NSURL)>,
        ) {
            let want=&self.ivars().want;
            // An unshowable subframe or redirect cannot bypass the local
            // copy handler. The browser owns only non-file downloads.
            if response.URL().is_some_and(|url| url.isFileURL()) {
                to.call((std::ptr::null_mut(),));
                return;
            }
            let Some(path) = free(&want.downloads, &name.to_string()) else {
                to.call((std::ptr::null_mut(),));
                self.tell(Event::NotSaved(String::new()));
                return;
            };
            let url = file(&path);
            let id = unsafe { Retained::retain(std::ptr::from_ref(download).cast_mut()) };
            self.ivars().saves.borrow_mut().extend(id.map(|d| (d, path)));
            to.call((std::ptr::from_ref(&*url).cast_mut(),));
        }

        #[unsafe(method(downloadDidFinish:))]
        fn saved(&self, download: &WKDownload) {
            if let Some(path) = self.saves(download) {
                self.tell(Event::Saved(path));
            }
        }

        #[unsafe(method(download:didFailWithError:resumeData:))]
        fn not_saved(&self, download: &WKDownload, error: &NSError, _: Option<&AnyObject>) {
            self.saves(download);
            self.tell(Event::NotSaved(error.localizedDescription().to_string()));
        }
    }

    unsafe impl WKScriptMessageHandler for Ears {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn told(&self, _: &WKUserContentController, message: &WKScriptMessage) {
            let channel = unsafe { message.name() }.to_string();
            let body = unsafe { message.body() };
            if channel == "film" && self.ivars().want.plays {
                if let Some(size) = body.downcast_ref::<NSString>()
                    && let Some((w,h)) = size.to_string().split_once('x')
                    && let (Ok(w),Ok(h))=(w.parse::<u32>(), h.parse::<u32>())
                    && w>0 && h>0 {
                    self.tell(Event::Movie(w,h));
                }else {
                    self.tell(Event::Fails(Fail::Mute));
                }
                return;
            }
            if !self.touched() || !unsafe { message.frameInfo().isMainFrame() } {
                return;
            }
            if channel == "fileCopy" {
                if let Some(text) = body.downcast_ref::<NSString>()
                    && text.length() <= 1 << 20 && !self.ivars().want.plays {
                    self.tell(Event::Copy(text.to_string()));
                }
                return;
            }
            if channel!="filePress" {
                return;
            }
            if let Some(values)=body.downcast_ref::<NSArray>() {
                if let Some(hit)=selection(values) {
                    self.tell(Event::Menu(Rc::new(hit)));
                }
                return;
            }
            let Some(text) = body.downcast_ref::<NSString>() else {return};
            if text.length() > 32768 { return; }
            let words=text.to_string();
            let Some((address, suggested))=words.split_once('\n') else {return};
            let Some(url)=NSURL::URLWithString(&NSString::from_str(address)) else {return};
            if url.isFileURL()
                && url.host().is_none_or(|h|h.is_empty() || h.to_string().eq_ignore_ascii_case("localhost"))
                && let Some(path)=url.to_file_path()
            {
                self.tell(Event::Download {path,suggested:suggested.to_owned()});
            }
        }
    }
);

/// Only the isolated listener can post this message. Clamp its inputs
/// too, since selection text and addresses still come from the document.
fn selection(values: &NSArray) -> Option<crate::Hit> {
    if values.count() != 8 {
        return None;
    }
    let read = |index, limit: usize| {
        let value = values.objectAtIndex(index);
        let value = value.downcast_ref::<NSString>()?;
        (value.length() <= limit).then(|| value.to_string())
    };
    let fraction = |index| {
        let x = read(index, 40)?.parse::<f32>().ok()?;
        (0.0..=1.0).contains(&x).then_some(x)
    };
    let pixels = read(7, 32 << 20)?;
    Some(crate::Hit {
        position: [fraction(0)?, fraction(1)?],
        selected: read(2, 1 << 20)?,
        link: read(3, 32768)?,
        media: read(4, 32768)?,
        image: read(5, 16)? == "image",
        frame: read(6, 40)?
            .parse()
            .ok()
            .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok()),
        pixels: (!pixels.is_empty()).then(|| pixels.into()),
    })
}

impl Ears {
    fn tell(&self, event: Event) {
        (self.ivars().tell)(event);
    }

    fn ask(&self, kind: Asked, words: &NSString, answer: Answer<String>) {
        let words = words.to_string();
        self.tell(Event::Asks(Question {
            kind,
            words,
            answer,
        }));
    }

    fn touched(&self) -> bool {
        self.ivars()
            .touched
            .get()
            .is_some_and(|t| t.elapsed() < TOUCH)
    }

    /// Only the person leads out of a page; what it does by itself is nothing.
    fn link(&self, url: &str) {
        if !url.is_empty() && self.touched() {
            self.tell(Event::Link(url.to_owned()));
        }
    }

    fn decides(&self, action: &WKNavigationAction) -> WKNavigationActionPolicy {
        let url = address(action);
        if unsafe { action.shouldPerformDownload() } {
            // The isolated click listener sends local copies through
            // the same read grant and no-clobber writer as the file menu.
            return if self.touched() && !url.starts_with("file:") {
                WKNavigationActionPolicy::Download
            } else {
                WKNavigationActionPolicy::Cancel
            };
        }
        // No frame: it would be a new window, and that is asked for apart.
        let frame = unsafe { action.targetFrame() };
        if frame.is_none_or(|f| unsafe { !f.isMainFrame() }) {
            return WKNavigationActionPolicy::Allow;
        }
        let own = file(&self.ivars().want.path).absoluteString();
        let own = own.map(|s| s.to_string()).unwrap_or_default();
        let bare = |url: &str| url.split(['#', '?']).next().map(str::to_owned);
        if bare(&url) == bare(&own) {
            return WKNavigationActionPolicy::Allow;
        }
        self.link(&url);
        WKNavigationActionPolicy::Cancel
    }

    fn saves(&self, download: &WKDownload) -> Option<PathBuf> {
        let mut all = self.ivars().saves.borrow_mut();
        let at = all.iter().position(|s| std::ptr::eq(&*s.0, download))?;
        Some(all.remove(at).1)
    }
}

fn address(action: &WKNavigationAction) -> String {
    let url = unsafe { action.request() }.URL();
    let url = url.and_then(|u| u.absoluteString());
    url.map(|u| u.to_string()).unwrap_or_default()
}

fn file(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

/// A dangling symlink also occupies a name.
fn free(folder: &Path, suggestion: &str) -> Option<PathBuf> {
    let valid = !suggestion.trim().is_empty()
        && !matches!(suggestion, "." | "..")
        && !suggestion.contains(['/', '\\'])
        && !suggestion.chars().any(char::is_control);
    let name = Path::new(if valid { suggestion } else { "file" });
    let stem = name.file_stem()?;
    for n in 0..10_000 {
        let path = if n == 0 {
            folder.join(name)
        } else {
            let mut next = stem.to_owned();
            next.push(format!(" ({n})"));
            if let Some(ext) = name.extension() {
                next.push(".");
                next.push(ext);
            }
            folder.join(next)
        };
        match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(path),
            Err(_) => return None,
            Ok(_) => {}
        }
    }
    None
}

fn load(view: &WKWebView, want: &Want) {
    let root = match want.path.starts_with(&want.root) {
        true => &want.root,
        false => want.path.parent().unwrap_or(&want.path),
    };
    let local = file(&want.path);
    let at = (!want.plays
        && want.suffix.starts_with(['#', '?'])
        && !want.suffix.chars().any(char::is_control))
    .then(|| {
        let base = local.absoluteString()?;
        let address = NSString::from_str(&format!("{base}{}", want.suffix));
        NSURL::URLWithString(&address)
    })
    .flatten()
    .filter(|url| url.isFileURL() && url.to_file_path() == local.to_file_path())
    .unwrap_or(local);
    unsafe { view.loadFileURL_allowingReadAccessToURL(&at, &file(root)) };
}

struct Shown {
    view: Retained<View>,
    ears: Retained<Ears>,
}

pub fn open(want: Want, tell: Rc<dyn Fn(Event)>) -> Option<Box<dyn Page>> {
    let main = MainThreadMarker::new()?;
    let touched = Touched::default();
    let (dark, keeps, plays) = (want.dark, want.keeps, want.plays);
    let view = unsafe {
        let how = WKWebViewConfiguration::new(main);
        let store = match keeps {
            true => WKWebsiteDataStore::defaultDataStore(main),
            false => WKWebsiteDataStore::nonPersistentDataStore(main),
        };
        how.setWebsiteDataStore(&store);
        how.setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::All);
        how.preferences()
            .setJavaScriptCanOpenWindowsAutomatically(false);
        let view = View::alloc(main).set_ivars(touched.clone());
        let size = NSRect::new(NSPoint::new(0., 0.), NSSize::new(600., 600.));
        let view: Retained<View> =
            msg_send![super(view), initWithFrame: size, configuration: &*how];
        view
    };
    let heard = Heard {
        want,
        tell,
        touched,
        ended: Cell::new(None),
        saves: RefCell::default(),
    };
    let ears = Ears::alloc(main).set_ivars(heard);
    let ears: Retained<Ears> = unsafe { msg_send![super(ears), init] };
    unsafe {
        view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*ears)));
        view.setUIDelegate(Some(ProtocolObject::from_ref(&*ears)));
        for path in [TITLE, LOADING] {
            view.addObserver_forKeyPath_options_context(
                &ears,
                &NSString::from_str(path),
                NSKeyValueObservingOptions::New,
                std::ptr::null_mut(),
            );
        }
        let all = view.configuration().userContentController();
        let isolated = WKContentWorld::defaultClientWorld(main);
        let source = NSString::from_str(concat!(
            include_str!("selection.js"),
            "\n",
            include_str!("choices.js")
        ));
        let events = WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
            WKUserScript::alloc(main),
            &source,
            WKUserScriptInjectionTime::AtDocumentStart,
            true,
            &isolated,
        );
        all.addUserScript(&events);
        all.addScriptMessageHandler_contentWorld_name(
            ProtocolObject::from_ref(&*ears),
            &isolated,
            &NSString::from_str("filePress"),
        );
        if plays {
            let name = NSString::from_str("film");
            all.addScriptMessageHandler_name(ProtocolObject::from_ref(&*ears), &name);
        } else {
            // Only the isolated observer can talk to the GPUI window. The
            // document gets a write-only adapter and keeps native rich copy.
            all.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*ears),
                &isolated,
                &NSString::from_str("fileCopy"),
            );
            let observer = NSString::from_str(
                r#"
                addEventListener("herdr-write-text", e => {
                    if (navigator.userActivation?.isActive && typeof e.detail === "string" && e.detail.length <= 1048576) {
                        webkit.messageHandlers.fileCopy.postMessage(e.detail);
                    }
                });
            "#,
            );
            all.addUserScript(
                &WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                    WKUserScript::alloc(main),
                    &observer,
                    WKUserScriptInjectionTime::AtDocumentStart,
                    true,
                    &isolated,
                ),
            );
            all.addUserScript(
                &WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                    WKUserScript::alloc(main),
                    &NSString::from_str(include_str!("clipboard.js")),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    true,
                ),
            );
        }
    }
    let page = Shown { view, ears };
    page.dress(dark);
    load(&page.view, &page.ears.ivars().want);
    Some(Box::new(page))
}

impl Page for Shown {
    fn view(&self) -> crate::View {
        crate::View::Native(NonNull::from(&*self.view).cast())
    }

    fn reload(&self) {
        let is_here = unsafe { self.view.URL() }.is_some();
        match is_here {
            true => drop(unsafe { self.view.reloadFromOrigin() }),
            false => load(&self.view, &self.ears.ivars().want),
        }
    }

    fn dress(&self, dark: bool) {
        let name = unsafe {
            match dark {
                true => NSAppearanceNameDarkAqua,
                false => NSAppearanceNameAqua,
            }
        };
        self.view
            .setAppearance(NSAppearance::appearanceNamed(name).as_deref());
    }

    fn zoom(&self, factor: f32) {
        if factor.is_finite() {
            unsafe { self.view.setPageZoom(f64::from(factor.clamp(0.5, 3.))) };
        }
    }

    fn pause(&self) {
        self.ears.ivars().touched.set(None);
        unsafe { self.view.pauseAllMediaPlaybackWithCompletionHandler(None) };
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        unsafe {
            self.view.setNavigationDelegate(None);
            self.view.setUIDelegate(None);
            for path in [TITLE, LOADING] {
                self.view
                    .removeObserver_forKeyPath(&self.ears, &NSString::from_str(path));
            }
            let all = self.view.configuration().userContentController();
            all.removeAllScriptMessageHandlers();
            // The window can still retain the view until the next layout.
            // Stop callbacks before cancelling the load and any playback.
            self.pause();
            self.view.stopLoading();
        }
    }
}
