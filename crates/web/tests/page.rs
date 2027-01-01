//! Real pages in WebKit, in a window nobody sees. It needs the main thread, so
//! it is a program of its own.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    let only = std::env::args().skip(1).find(|a| !a.starts_with('-'));
    let mut count = 0;
    // The local suite uses a private pasteboard. Only a disposable hosted
    // runner can exercise the OS shortcuts against the general one.
    let hosted = std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
        && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted")
        && std::env::var("RUNNER_OS").as_deref() == Ok("macOS");
    for (name, test) in mac::TESTS.iter().chain(hosted.then_some(&mac::CLIPBOARD)) {
        if only.as_ref().is_some_and(|o| !name.contains(o)) {
            continue;
        }
        println!("test {name}");
        test();
        count += 1;
    }
    println!("{count} passed");
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent,
        NSEventModifierFlags, NSEventType, NSWindow, NSWindowStyleMask,
    };
    use objc2_foundation::{NSDate, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize, NSString};
    use objc2_web_kit::WKWebView;
    use std::cell::RefCell;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::{Duration, Instant};
    use web::{Asked, Event, Fail, Page, Want};

    pub const TESTS: &[(&str, fn())] = &[
        ("a_page_is_shown_and_hears_the_mouse_and_the_keys", hears),
        (
            "htm_and_xhtml_are_interactive_in_their_own_document_format",
            formats,
        ),
        ("a_page_asks_and_waits_for_the_answer", asks),
        ("a_gesture_stays_with_its_page_through_a_resize", gesture),
        (
            "a_form_takes_a_replacement_from_a_private_pasteboard",
            pasteboard,
        ),
        (
            "a_copy_button_requires_a_real_press_in_the_current_view",
            copy_button,
        ),
        (
            "modified_and_middle_presses_open_the_link_menu_only",
            modified,
        ),
        (
            "a_page_edits_with_words_and_lines_using_the_system_commands",
            editing,
        ),
        (
            "a_list_preserves_groups_and_skips_disabled_choices",
            choices,
        ),
        (
            "a_popup_stays_in_the_panel_and_only_commits_a_chosen_value",
            popup,
        ),
        ("two_temporary_browsers_do_not_share_page_storage", stores),
        (
            "closing_a_page_stops_callbacks_even_if_the_view_outlives_it",
            closing,
        ),
        (
            "the_editor_hears_navigation_and_text_in_both_themes",
            typing,
        ),
        (
            "changing_scale_keeps_the_form_and_the_pointer_on_target",
            scales,
        ),
        (
            "a_hidden_form_survives_a_file_change_until_reload",
            keep_form,
        ),
        ("only_the_person_leads_out_of_a_page", leads_out),
        (
            "a_file_query_and_fragment_keep_their_escaped_name",
            location,
        ),
        (
            "right_clicks_distinguish_a_selection_a_link_and_its_picture",
            context,
        ),
        (
            "a_playing_film_reports_its_size_and_the_frame_at_the_press",
            film_menu,
        ),
        ("a_page_reads_its_folder_and_nothing_else", reads),
        ("leaving_a_changed_page_does_not_block_reload", leaving),
        ("a_page_cannot_download_on_an_old_press", expired),
        ("what_a_page_saves_goes_to_the_downloads", saves),
        ("a_page_that_is_not_there_or_has_died_says_so", fails),
        ("a_film_that_cannot_be_played_says_so", films),
    ];

    struct Rig {
        folder: tempfile::TempDir,
        page: Option<Box<dyn Page>>,
        window: Retained<NSWindow>,
        heard: Rc<RefCell<Vec<Event>>>,
    }

    fn turn() {
        let till = NSDate::dateWithTimeIntervalSinceNow(0.01);
        NSRunLoop::mainRunLoop().runUntilDate(&till);
    }

    impl Rig {
        fn new() -> Self {
            let main = MainThreadMarker::new().unwrap();
            let app = NSApplication::sharedApplication(main);
            app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
            let place = NSRect::new(NSPoint::new(-20000., -20000.), NSSize::new(600., 600.));
            let window = unsafe {
                NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(main),
                    place,
                    NSWindowStyleMask::Borderless,
                    NSBackingStoreType::Buffered,
                    false,
                )
            };
            unsafe { window.setReleasedWhenClosed(false) };
            Self {
                folder: tempfile::tempdir().unwrap(),
                page: None,
                window,
                heard: Rc::default(),
            }
        }

        fn put(&self, name: &str, words: impl AsRef<[u8]>) -> PathBuf {
            let path = self.path(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, words).unwrap();
            path
        }

        fn path(&self, name: &str) -> PathBuf {
            self.folder.path().join(name)
        }

        fn want(&self, path: &Path, root: &Path) -> Want {
            Want {
                path: path.to_owned(),
                suffix: String::new(),
                root: root.to_owned(),
                dark: false,
                downloads: self.path("downloads"),
                keeps: false,
                plays: false,
            }
        }

        fn open(&mut self, want: Want) {
            self.page = None;
            self.heard.borrow_mut().clear();
            let heard = self.heard.clone();
            let page = web::open(want, Rc::new(move |e| heard.borrow_mut().push(e))).unwrap();
            self.page = Some(page);
            self.window.setContentView(Some(&self.view()));
        }

        /// One with these words in its body, on the screen.
        fn body(&mut self, words: &str) {
            let words = format!("<!doctype html><meta charset=utf-8><body>{words}");
            let path = self.put("site/a b #1 чай.html", words);
            self.open(self.want(&path, &self.path("site")));
            self.wait(|e| matches!(e, Event::Loading(false)));
        }

        fn view(&self) -> Retained<WKWebView> {
            let web::View::Native(view) = self.page.as_ref().unwrap().view() else {
                panic!("expected WebKit")
            };
            let view = view.cast::<WKWebView>();
            unsafe { Retained::retain(view.as_ptr()) }.unwrap()
        }

        /// Takes the event that has come, or comes in a while.
        fn wait(&self, is: impl Fn(&Event) -> bool) -> Event {
            let till = Instant::now() + Duration::from_secs(20);
            loop {
                let at = self.heard.borrow().iter().position(&is);
                if let Some(at) = at {
                    return self.heard.borrow_mut().remove(at);
                }
                assert!(
                    Instant::now() < till,
                    "it did not come: {:?}",
                    self.heard.borrow()
                );
                turn();
            }
        }

        fn is_told(&self, is: impl Fn(&Event) -> bool) -> bool {
            self.heard.borrow().iter().any(is)
        }

        fn rest(&self, time: Duration) {
            let till = Instant::now() + time;
            while Instant::now() < till {
                turn();
            }
        }

        fn js(&self, code: &str) -> String {
            Self::eval(&self.view(), code)
        }

        fn eval(view: &WKWebView, code: &str) -> String {
            let said = Rc::new(RefCell::new(None));
            let to = said.clone();
            let done = block2::RcBlock::new(move |value: *mut AnyObject, _| {
                let value = unsafe { value.as_ref() };
                let words = value.and_then(|v| v.downcast_ref::<NSString>());
                *to.borrow_mut() = Some(words.map(|w| w.to_string()).unwrap_or_default());
            });
            let code = NSString::from_str(&format!("String({code})"));
            unsafe { view.evaluateJavaScript_completionHandler(&code, Some(&done)) };
            let till = Instant::now() + Duration::from_secs(20);
            while said.borrow().is_none() {
                assert!(Instant::now() < till, "no answer to {code}");
                turn();
            }
            said.take().unwrap()
        }

        fn until(&self, code: &str, is: &str) {
            self.wait_in(&self.view(), code, is)
        }
        fn wait_in(&self, view: &WKWebView, code: &str, is: &str) {
            let till = Instant::now() + Duration::from_secs(20);
            loop {
                let said = Self::eval(view, code);
                if said == is {
                    return;
                }
                assert!(Instant::now() < till, "{code} is {said}, not {is}");
                self.rest(Duration::from_millis(20));
            }
        }

        /// Presses in the middle of what the selector finds.
        fn press(&self, what: &str) {
            self.click(what, false);
        }

        fn menu(&self, what: &str) -> Rc<web::Hit> {
            self.click(what, true);
            match self.wait(|e| matches!(e, Event::Menu(_))) {
                Event::Menu(hit) => hit,
                _ => unreachable!(),
            }
        }

        fn click(&self, what: &str, right: bool) {
            let place = self.js(&format!(
                "(r => r.x + r.width / 2 + ' ' + (r.y + r.height / 2))\
                 (document.querySelector('{what}').getBoundingClientRect())"
            ));
            let (x, y) = place.split_once(' ').unwrap();
            let at = NSPoint::new(x.parse().unwrap(), 600. - y.parse::<f64>().unwrap());
            let button = if right {
                [NSEventType::RightMouseDown, NSEventType::RightMouseUp]
            } else {
                [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp]
            };
            for kind in button {
                self.mouse(at, kind, 1);
            }
        }

        fn mouse(&self, at: NSPoint, kind: NSEventType, count: isize) {
            let view = self.view();
            if matches!(
                kind,
                NSEventType::OtherMouseDown | NSEventType::OtherMouseUp
            ) {
                use objc2_core_graphics::{CGEvent, CGEventType, CGMouseButton};
                let down = kind == NSEventType::OtherMouseDown;
                let kind = if down {
                    CGEventType::OtherMouseDown
                } else {
                    CGEventType::OtherMouseUp
                };
                let cg = CGEvent::new_mouse_event(
                    None,
                    kind,
                    NSPoint::new(0., 0.),
                    CGMouseButton::Center,
                )
                .unwrap();
                let origin = NSEvent::eventWithCGEvent(&cg).unwrap().locationInWindow();
                CGEvent::set_location(Some(&cg), NSPoint::new(at.x, origin.y - at.y));
                let event = NSEvent::eventWithCGEvent(&cg).unwrap();
                assert_eq!(event.buttonNumber(), 2);
                return if down {
                    view.otherMouseDown(&event)
                } else {
                    view.otherMouseUp(&event)
                };
            }
            let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                    kind, at, NSEventModifierFlags(0), 0., self.window.windowNumber(), None, 0, count, 1.,
                ).unwrap();
            match kind {
                NSEventType::RightMouseDown => view.rightMouseDown(&event),
                NSEventType::RightMouseUp => view.rightMouseUp(&event),
                NSEventType::LeftMouseDown => view.mouseDown(&event),
                NSEventType::LeftMouseUp => view.mouseUp(&event),
                NSEventType::LeftMouseDragged => view.mouseDragged(&event),
                _ => unreachable!(),
            }
        }

        fn key(&self, letter: &str) {
            self.stroke(letter, 0, NSEventModifierFlags(0));
        }

        fn stroke(&self, letter: &str, code: u16, flags: NSEventModifierFlags) {
            self.window.makeFirstResponder(Some(&self.view()));
            let letter = NSString::from_str(letter);
            for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
                let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                    kind, NSPoint::new(0., 0.), flags, NSProcessInfo::processInfo().systemUptime(), self.window.windowNumber(), None, &letter, &letter, false, code,
                ).unwrap();
                match kind {
                    NSEventType::KeyDown => {
                        if !flags.contains(NSEventModifierFlags::Command)
                            || !self.view().performKeyEquivalent(&event)
                        {
                            self.view().keyDown(&event);
                        }
                    }
                    _ => self.view().keyUp(&event),
                }
            }
        }
    }

    fn formats() {
        let mut rig = Rig::new();
        for (ext, mime) in [
            ("html", "text/html"),
            ("HTM", "text/html"),
            ("xhtml", "application/xhtml+xml"),
        ] {
            let path = rig.put(&format!("site/shop.{ext}"), include_str!("site.xhtml"));
            for dark in [false, true] {
                let mut want = rig.want(&path, &rig.path("site"));
                want.dark = dark;
                rig.open(want);
                rig.wait(|event| matches!(event, Event::Loading(false)));
                assert_eq!(rig.js("document.title"), "Shop", "{ext}");
                rig.press("button");
                rig.until("document.title", mime);
            }
        }
    }

    fn modified() {
        let mut rig = Rig::new();
        for dark in [false, true] {
            rig.body("<style>a {position:absolute; left:0; top:0; width:160px; height:120px}</style><a href='shop.html#cart' download>Cart</a>");
            rig.page.as_ref().unwrap().dress(dark);
            let at = NSPoint::new(40., 500.);
            for flags in [
                Some(NSEventModifierFlags::Shift),
                Some(NSEventModifierFlags::Command),
                None,
            ] {
                if let Some(flags) = flags {
                    for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
                        let event=NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                            kind,at,flags,0.,rig.window.windowNumber(),None,0,1,1.).unwrap();
                        if kind == NSEventType::LeftMouseDown {
                            rig.view().mouseDown(&event)
                        } else {
                            rig.view().mouseUp(&event)
                        }
                    }
                } else {
                    rig.mouse(at, NSEventType::OtherMouseDown, 1);
                    rig.mouse(at, NSEventType::OtherMouseUp, 1);
                }
                rig.rest(Duration::from_millis(220));
                let signals = rig.heard.take();
                assert!(
                    !signals
                        .iter()
                        .any(|e| matches!(e, Event::Link(_) | Event::Download { .. })),
                    "{flags:?} {signals:?}"
                );
                assert!(
                    signals.iter().any(
                        |e| matches!(e,Event::Menu(hit) if hit.link.ends_with("shop.html#cart"))
                    ),
                    "{flags:?} {signals:?}"
                );
            }
        }
    }

    fn gesture() {
        use objc2_core_graphics::{CGEvent, CGScrollEventUnit};
        let mut rig = Rig::new();
        for dark in [false, true] {
            rig.body(r#"<style>body{height:2500px;margin:0;user-select:none;cursor:col-resize}</style>
                <script>
                window.events=[];
                document.onmousedown=e=>events.push('down'+e.button);
                document.onmouseup=e=>events.push('up'+e.button);
                document.ondblclick=e=>events.push('double');
                document.onmousemove=e=>{ if(e.clientX>innerWidth)events.push('outside') };
                document.addEventListener('wheel',e=>{events.push(e.deltaY>0?'wheel':'back');e.preventDefault()}, {passive:false});
                </script>"#);
            rig.page.as_ref().unwrap().dress(dark);
            let at = NSPoint::new(40., 500.);
            let mouse = |kind, count| rig.mouse(at, kind, count);
            for count in 1..=2 {
                mouse(NSEventType::LeftMouseDown, count);
                mouse(NSEventType::LeftMouseUp, count);
            }
            rig.until("events.join(' ')", "down0 up0 down0 up0 double");
            rig.js("events.length=0");
            mouse(NSEventType::OtherMouseDown, 1);
            mouse(NSEventType::OtherMouseUp, 1);
            rig.until("events.join(' ')", "down1 up1");
            rig.js("events.length=0");
            mouse(NSEventType::LeftMouseDown, 1);
            rig.view().setFrameSize(NSSize::new(500., 600.));
            rig.until("innerWidth", "500");
            let out = NSPoint::new(530., 500.);
            rig.mouse(out, NSEventType::LeftMouseDragged, 1);
            rig.mouse(out, NSEventType::LeftMouseUp, 1);
            rig.until("events.join(' ')", "down0 outside up0");
            rig.view().setFrameSize(NSSize::new(600., 600.));
            rig.until("innerWidth", "600");
            // Deliver to this view only, without posting any system input.
            rig.js("events.length=0");
            for dy in [-16, 24] {
                let cg =
                    CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 1, dy, 0, 0)
                        .unwrap();
                CGEvent::set_location(Some(&cg), NSPoint::new(0., 0.));
                let origin = NSEvent::eventWithCGEvent(&cg).unwrap().locationInWindow();
                CGEvent::set_location(Some(&cg), NSPoint::new(at.x, origin.y - at.y));
                let event = NSEvent::eventWithCGEvent(&cg).unwrap();
                rig.view().scrollWheel(&event);
            }
            rig.until("events.join(' ')", "wheel back");
        }
    }

    fn editing() {
        use NSEventModifierFlags as Mods;
        let mut rig = Rig::new();
        for dark in [false, true] {
            rig.body("<textarea id='edit'>tea with milk</textarea>");
            rig.page.as_ref().unwrap().dress(dark);
            rig.press("#edit");
            rig.js("edit.setSelectionRange(13,13)");
            let arrows = Mods::Function | Mods::NumericPad;
            let position = "edit.selectionStart+' '+edit.selectionEnd";
            rig.stroke("\u{f702}", 123, arrows | Mods::Option);
            rig.until(position, "9 9");
            rig.stroke("\u{f703}", 124, arrows | Mods::Shift | Mods::Option);
            rig.until(position, "9 13");
            rig.stroke("\u{f702}", 123, arrows | Mods::Command);
            rig.until(position, "0 0");
            rig.stroke("\u{f703}", 124, arrows | Mods::Shift | Mods::Command);
            rig.until(position, "0 13");
            rig.stroke("\u{f703}", 124, arrows);
            rig.stroke("\u{7f}", 51, Mods::Option);
            rig.until("edit.value", "tea with ");
            rig.stroke("\u{7f}", 51, Mods::Command);
            rig.until("edit.value", "");
            rig.stroke("z", 6, Mods::Command);
            rig.until("edit.value", "tea with ");
            rig.stroke("Z", 6, Mods::Command | Mods::Shift);
            rig.until("edit.value", "");
            rig.stroke("z", 6, Mods::Command);
            rig.until("edit.value", "tea with ");
            rig.stroke("a", 0, Mods::Command);
            rig.until(position, "0 9");
        }
    }

    fn choices() {
        let mut rig = Rig::new();
        for dark in [false, true] {
            rig.body(r#"<select id="flavour" size="5" onchange="document.title=this.value">
                <optgroup label="Tea"><option selected>Black</option><option disabled>White</option><option>Green</option></optgroup>
                <option>Milk</option></select>"#);
            rig.page.as_ref().unwrap().dress(dark);
            rig.js("flavour.focus()");
            rig.stroke(
                "\u{f701}",
                125,
                NSEventModifierFlags::Function | NSEventModifierFlags::NumericPad,
            );
            rig.until("document.title", "Green");
            // The physical key, its text and its time must agree for type-ahead.
            rig.js("flavour.onkeydown=e=>document.body.dataset.key=e.key");
            rig.stroke("m", 46, NSEventModifierFlags(0));
            rig.until("document.body.dataset.key", "m");
            rig.until("flavour.value", "Milk");
            rig.js("flavour.blur()");
            rig.until("document.title", "Milk");
            rig.until("flavour.options[0].parentNode.label", "Tea");
        }
    }

    fn popup() {
        let mut rig = Rig::new();
        let arrows = NSEventModifierFlags::Function | NSEventModifierFlags::NumericPad;
        for dark in [false, true] {
            rig.body(r#"<select id="flavour" style="position:fixed;left:8px;top:8px;width:200px;height:30px"
                oninput="document.title+='i'" onchange="document.title+='c'+this.value">
                <optgroup label="Tea"><option selected>Black</option><option disabled>White</option></optgroup>
                <optgroup disabled label="Sold out"><option>Yellow</option></optgroup>
                <optgroup hidden label="Winter"><option>Mint</option></optgroup>
                <option>Green</option><option>Milk</option></select>"#);
            rig.page.as_ref().unwrap().dress(dark);
            let expanded = "flavour.getAttribute('aria-expanded')";
            rig.press("#flavour");
            rig.until(expanded, "true");
            rig.until(
                "document.elementFromPoint(32,56) === document.documentElement.lastElementChild",
                "true",
            );
            rig.stroke("\u{f701}", 125, arrows);
            rig.stroke("\u{1b}", 53, NSEventModifierFlags(0));
            rig.until(expanded, "null");
            assert_eq!(rig.js("flavour.value"), "Black");
            assert_eq!(rig.js("document.title"), "");
            rig.js("flavour.style.cssText+=';top:auto;bottom:8px'");
            rig.press("#flavour");
            rig.until(expanded, "true");
            rig.until("document.elementFromPoint(32,innerHeight-56) === document.documentElement.lastElementChild","true");
            rig.stroke("\u{f701}", 125, arrows);
            rig.stroke("\r", 36, NSEventModifierFlags(0));
            rig.until("document.title", "icGreen");
            rig.press("#flavour");
            rig.until(expanded, "true");
            rig.stroke("m", 46, NSEventModifierFlags(0));
            rig.stroke("\r", 36, NSEventModifierFlags(0));
            rig.until("document.title", "icGreenicMilk");
            rig.until(expanded, "null");
        }
    }

    fn closing() {
        let mut rig = Rig::new();
        for dark in [false, true] {
            rig.body("<button onclick='document.title=this.textContent'>Shop</button>");
            rig.page.as_ref().unwrap().dress(dark);
            rig.press("button");
            rig.wait(|e| matches!(e,Event::Title(text) if text=="Shop"));
            // AppKit can keep a view for another frame after its tab closes.
            let view = rig.view();
            // SAFETY: this test runs on the main thread with the view retained.
            unsafe {
                assert!(view.navigationDelegate().is_some() && view.UIDelegate().is_some());
                rig.page = None;
                assert!(view.navigationDelegate().is_none() && view.UIDelegate().is_none());
                assert!(!view.isLoading());
            }
            rig.heard.borrow_mut().clear();
            assert_eq!(Rig::eval(&view, "document.title='Closed'"), "Closed");
            rig.rest(Duration::from_millis(100));
            assert!(rig.heard.borrow().is_empty(), "{:?}", rig.heard.borrow());
        }
    }

    fn stores() {
        let mut rig = Rig::new();
        rig.body("<input>");
        let page = rig.page.as_ref().unwrap();
        rig.js("localStorage.setItem('checkout','tea')");
        page.reload();
        rig.wait(|e| matches!(e, Event::Loading(false)));
        rig.until("localStorage.getItem('checkout')", "tea");
        rig.body("<input>");
        rig.until("localStorage.getItem('checkout')", "null");
        rig.until("typeof webkit", "undefined");
    }

    fn copy_button() {
        let mut rig = Rig::new();
        for dark in [false, true] {
            rig.body(r#"<button onclick="navigator.clipboard.writeText('чай')">Copy</button>
                <script>
                    if (navigator.clipboard?.writeText.toString().includes('herdr-write-text'))
                        navigator.clipboard.writeText('page load').catch(e => document.title=e.name);
                </script>"#);
            rig.page.as_ref().unwrap().dress(dark);
            // Never exercise a real general pasteboard from a test program.
            assert_eq!(
                rig.js("navigator.clipboard?.writeText.toString().includes('herdr-write-text')"),
                "true"
            );
            let copied = |e: &Event| matches!(e, Event::Copy(_));
            rig.until("document.title", "NotAllowedError");
            assert!(!rig.is_told(copied));
            rig.press("button");
            assert!(matches!(rig.wait(copied),Event::Copy(text) if text=="чай"));
            rig.page.as_ref().unwrap().pause();
            rig.js("dispatchEvent(new CustomEvent('herdr-write-text',{detail:'hidden'}))");
            rig.rest(Duration::from_millis(50));
            assert!(!rig.is_told(copied));
        }
    }

    pub const CLIPBOARD: (&str, fn()) = ("the_system_receives_copy_and_cut", clipboard);

    fn clipboard() {
        use NSEventModifierFlags as Mods;
        use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
        let board = NSPasteboard::generalPasteboard();
        // SAFETY: constant defined by the operating system.
        let text = unsafe { NSPasteboardTypeString };
        let mut rig = Rig::new();
        for dark in [false, true] {
            rig.body("<textarea id='edit'>чёрный чай</textarea>");
            rig.page.as_ref().unwrap().dress(dark);
            rig.press("#edit");
            rig.window.makeFirstResponder(Some(&rig.view()));
            rig.stroke("a", 0, Mods::Command);
            rig.until("edit.selectionStart+' '+edit.selectionEnd", "0 10");
            for (key, code, left) in [("c", 8, "чёрный чай"), ("x", 7, "")] {
                board.clearContents();
                rig.stroke(key, code, Mods::Command);
                rig.until("edit.value", left);
                let till = Instant::now() + Duration::from_secs(10);
                while board
                    .stringForType(text)
                    .is_none_or(|s| s.to_string() != "чёрный чай")
                {
                    assert!(
                        Instant::now() < till,
                        "Command-{key} did not transfer the selection"
                    );
                    turn();
                }
            }
        }
        board.clearContents();
    }

    fn pasteboard() {
        use objc2::runtime::Bool;
        use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
        use objc2_foundation::NSObjectProtocol as _;
        struct Private(Retained<NSPasteboard>);
        impl Drop for Private {
            fn drop(&mut self) {
                // SAFETY: only release our own uniquely named pasteboard.
                unsafe {
                    let _: () = objc2::msg_send![&*self.0, releaseGlobally];
                }
            }
        }
        let private = Private(NSPasteboard::pasteboardWithUniqueName());
        let board = &*private.0;
        // SAFETY: constant defined by the operating system.
        let text = unsafe { NSPasteboardTypeString };
        let mut rig = Rig::new();
        for dark in [false, true] {
            rig.body("<p id='edit' contenteditable>чёрный чай</p>");
            rig.page.as_ref().unwrap().dress(dark);
            rig.press("#edit");
            rig.window.makeFirstResponder(Some(&rig.view()));
            let arrows = NSEventModifierFlags::Function | NSEventModifierFlags::NumericPad;
            rig.stroke("\u{f703}", 124, arrows | NSEventModifierFlags::Command);
            rig.stroke(
                "\u{f702}",
                123,
                arrows | NSEventModifierFlags::Option | NSEventModifierFlags::Shift,
            );
            rig.until("String(getSelection())", "чай");
            let view = rig.view();
            assert!(view.respondsToSelector(objc2::sel!(copy:)));
            assert!(view.respondsToSelector(objc2::sel!(cut:)));
            assert!(view.respondsToSelector(objc2::sel!(readSelectionFromPasteboard:)));
            assert!(view.respondsToSelector(objc2::sel!(writeSelectionToPasteboard:types:)));
            // WebKit's Services writer checks the legacy type for plain text.
            // The resulting selection can be read with NSPasteboardTypeString.
            let plain = NSString::from_str("NSStringPboardType");
            let types = objc2_foundation::NSArray::from_slice(&[&*plain]);
            board.clearContents();
            // SAFETY: exercise the native selection writer without using the
            // user's general pasteboard, using the NSServicesMenuRequestor ABI.
            let wrote: Bool = unsafe {
                objc2::msg_send![&*view, writeSelectionToPasteboard: board, types: &*types]
            };
            assert!(wrote.as_bool());
            assert_eq!(board.stringForType(text).unwrap().to_string(), "чай");
            board.clearContents();
            assert!(board.setString_forType(&NSString::from_str("кофе"), text));
            // SAFETY: AppKit's NSServicesMenuRequestor signature, verified above.
            let read: Bool = unsafe { objc2::msg_send![&*view,readSelectionFromPasteboard:board] };
            assert!(read.as_bool());
            rig.until("edit.textContent", "чёрный кофе");
        }
    }

    fn typing() {
        use NSEventModifierFlags as Mods;
        let mut rig = Rig::new();
        for dark in [false, true] {
            rig.body(r#"<textarea id="edit" rows="4" cols="32"></textarea>
                <script>window.pressed=[]; edit.onkeydown=e=>{
                if(e.key.length>1&&!['Backspace','ArrowLeft','ArrowRight'].includes(e.key)) {pressed.push(e.key);e.preventDefault()}
                }</script>"#);
            rig.page.as_ref().unwrap().dress(dark);
            rig.press("#edit");
            rig.stroke("S", 1, Mods::Shift);
            rig.stroke(" ", 49, Mods(0));
            rig.key("ж");
            rig.stroke("π", 35, Mods::Option);
            rig.until("edit.value", "S жπ");
            rig.stroke("\u{7f}", 51, Mods(0));
            rig.until("edit.value", "S ж");
            let arrows = Mods::Function | Mods::NumericPad;
            rig.stroke("\u{f702}", 123, arrows | Mods::Shift);
            rig.until("edit.selectionStart+' '+edit.selectionEnd", "2 3");
            rig.stroke("\u{f703}", 124, arrows);
            rig.until("edit.selectionStart+' '+edit.selectionEnd", "3 3");
            for (letter, code) in [
                ('\u{f729}', 115),
                ('\u{f72b}', 119),
                ('\u{f72c}', 116),
                ('\u{f72d}', 121),
            ] {
                rig.stroke(&letter.to_string(), code, Mods::Function);
            }
            let mut keys = String::from("Home End PageUp PageDown");
            for (i, code) in [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111]
                .iter()
                .enumerate()
            {
                let letter = char::from_u32(0xf704 + i as u32).unwrap();
                rig.stroke(&letter.to_string(), *code, Mods::Function);
                keys.push_str(&format!(" F{}", i + 1));
            }
            rig.until("pressed.join(' ')", &keys);
        }
    }

    fn hears() {
        let mut rig = Rig::new();
        rig.body(
            "<title>Tea</title><input id=name><button onclick='document.title = \"Jam\"'>Go</button>",
        );
        rig.wait(|e| matches!(e, Event::Shown));
        rig.wait(|e| matches!(e, Event::Title(t) if t == "Tea"));
        rig.press("button");
        rig.wait(|e| matches!(e, Event::Title(t) if t == "Jam"));
        rig.press("#name");
        rig.until("document.activeElement.id", "name");
        rig.key("ч");
        rig.until("document.querySelector('#name').value", "ч");

        let page = rig.page.as_ref().unwrap();
        page.dress(true);
        rig.until("matchMedia('(prefers-color-scheme: dark)').matches", "true");
        rig.page.as_ref().unwrap().dress(false);
        rig.until(
            "matchMedia('(prefers-color-scheme: dark)').matches",
            "false",
        );

        // What is on the disk now, at the place where the person was.
        rig.put(
            "site/a b #1 чай.html",
            "<title>New</title><body><p style='height:5000px'>",
        );
        rig.js("(document.body.style.height = '5000px', scrollTo(0, 900))");
        rig.until("scrollY", "900");
        rig.page.as_ref().unwrap().reload();
        rig.wait(|e| matches!(e, Event::Title(t) if t == "New"));
        rig.until("scrollY", "900");
    }

    fn scales() {
        let mut rig = Rig::new();
        for dark in [false, true] {
            rig.body("<style>body{margin:0}</style><input id=x style='width:90px'><a id=a href='help.html' style='position:absolute;left:100px;top:80px;width:80px;height:40px'>Help</a>");
            let page = rig.page.as_ref().unwrap();
            page.dress(dark);
            rig.press("#x");
            rig.key("ж");
            rig.until("x.value", "ж");
            for (scale, width) in [(1.5, "400"), (2., "300"), (0.75, "800"), (1., "600")] {
                page.zoom(scale);
                rig.until("innerWidth", width);
                rig.until("x.value", "ж");
                let at = NSPoint::new(140. * f64::from(scale), 600. - 100. * f64::from(scale));
                rig.mouse(at, NSEventType::RightMouseDown, 1);
                rig.mouse(at, NSEventType::RightMouseUp, 1);
                let Event::Menu(hit) = rig.wait(|e| matches!(e, Event::Menu(_))) else {
                    unreachable!()
                };
                assert!(hit.link.ends_with("help.html"));
                let [x, y] = hit.position;
                assert!((x * 600. - 140. * scale).abs() <= 2.);
                assert!((y * 600. - 100. * scale).abs() <= 2.);
            }
        }
    }

    fn keep_form() {
        let mut rig = Rig::new();
        for dark in [false, true] {
            rig.body("<input id=name><p style='height:2000px'>Shop");
            rig.wait(|e| matches!(e, Event::Shown));
            rig.page.as_ref().unwrap().dress(dark);
            rig.until(
                "matchMedia('(prefers-color-scheme: dark)').matches",
                if dark { "true" } else { "false" },
            );
            rig.press("#name");
            rig.until("document.activeElement.id", "name");
            rig.key("ж");
            rig.until("document.querySelector('#name').value", "ж");
            let view = rig.view();
            let first = rig.page.take().unwrap();
            rig.window.makeFirstResponder(None);
            rig.window.setContentView(None);
            first.pause();
            let next = rig.put("site/next.html", "<input id=amount>");
            rig.open(rig.want(&next, &rig.path("site")));
            rig.wait(|e| matches!(e, Event::Shown));
            rig.page.as_ref().unwrap().dress(dark);
            rig.press("#amount");
            rig.until("document.activeElement.id", "amount");
            rig.key("2");
            rig.until("document.querySelector('#amount').value", "2");
            rig.put("site/a b #1 чай.html", "<p id=changed>New</p>");
            rig.window.makeFirstResponder(None);
            rig.window.setContentView(Some(&view));
            rig.page = Some(first);
            rig.until("document.querySelector('#name').value", "ж");
            rig.page.as_ref().unwrap().reload();
            rig.until("document.querySelector('#changed')?.innerText", "New");
        }
    }

    fn asks() {
        let mut rig = Rig::new();
        rig.body("<p id=said>");
        let ask = |rig: &Rig, code: &str| {
            rig.js(&format!(
                "setTimeout(() => {{ said.textContent = {code} }}, 0)"
            ));
            match rig.wait(|e| matches!(e, Event::Asks(_))) {
                Event::Asks(question) => question,
                _ => unreachable!(),
            }
        };
        let asked = ask(&rig, "alert('Tea?')");
        assert_eq!((asked.kind, &*asked.words), (Asked::Alert, "Tea?"));
        drop(asked.answer);
        let asked = ask(&rig, "confirm('More?')");
        assert_eq!(asked.kind, Asked::Confirm);
        asked.answer.give(String::new());
        rig.until("said.textContent", "true");
        drop(ask(&rig, "confirm('More?')"));
        rig.until("said.textContent", "false");
        let asked = ask(&rig, "prompt('How many?', '2')");
        assert_eq!(asked.kind, Asked::Prompt("2".into()));
        asked.answer.give("три".into());
        rig.until("said.textContent", "три");

        rig.body("<input type=file multiple style='width:300px;height:80px'>");
        rig.press("input");
        let chosen = rig.put("site/list.txt", "tea");
        match rig.wait(|e| matches!(e, Event::Chooses { .. })) {
            Event::Chooses { many, answer, .. } => {
                assert!(many);
                answer.give(vec![chosen]);
            }
            _ => unreachable!(),
        }
        rig.until("document.querySelector('input').files[0]?.name", "list.txt");
    }

    fn location() {
        let mut rig = Rig::new();
        let path = rig.put(
            "site/a #1 чай.html",
            "<!doctype html><meta charset=utf-8><p id=orders>shop</p>",
        );
        for suffix in ["?view=tax%20included#orders", "#orders", "?mode=screen"] {
            let mut want = rig.want(&path, &rig.path("site"));
            want.suffix = suffix.into();
            rig.open(want);
            rig.wait(|e| matches!(e, Event::Shown));
            rig.until("location.search + location.hash", suffix);
            rig.until(
                "decodeURIComponent(location.pathname).split('/').pop().normalize('NFC')",
                "a #1 чай.html",
            );
            rig.until("location.protocol", "file:");
        }
        let mut want = rig.want(&path, &rig.path("site"));
        want.suffix = "/../site.html?here".into();
        rig.open(want);
        rig.wait(|e| matches!(e, Event::Shown));
        rig.until("location.search + location.hash", "");
        rig.until("document.body.innerText.trim()", "shop");
    }

    fn leads_out() {
        let mut rig = Rig::new();
        let is_link = |e: &Event| matches!(e, Event::Link(_));
        // One that is not there is not even asked for.
        rig.put("site/next one.html", "next");
        rig.body(
            "<a href='#end'>end</a><script>\
             open('https://shop.test/by-itself');\
             setTimeout(() => { location.href = 'https://shop.test/later' }, 50)</script>\
             <button id=open onclick='window.open(\"https://shop.test/new\")'>open</button>\
             <a id=site href='https://shop.test/a'>site</a>\
             <a id=next href='next%20one.html?q=a#end'>next</a><p id=end>",
        );
        rig.rest(Duration::from_millis(400));
        assert!(!rig.is_told(is_link), "{:?}", rig.heard.borrow());
        rig.press("a");
        rig.until("location.hash", "#end");
        assert!(!rig.is_told(is_link));
        for (what, to) in [
            ("#open", "https://shop.test/new"),
            ("#site", "https://shop.test/a"),
            ("#next", "/site/next%20one.html?q=a#end"),
        ] {
            rig.press(what);
            match rig.wait(is_link) {
                Event::Link(url) => assert!(url.ends_with(to), "{url}"),
                _ => unreachable!(),
            }
        }
        // It is still the same page.
        rig.until("location.hash", "#end");
        rig.until("typeof webkit", "undefined");
    }

    fn context() {
        let mut rig = Rig::new();
        rig.put("site/a.svg",r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"><rect width="100" height="80" fill="red"/></svg>"#);
        rig.body(
            r#"<a id="local" href="next.html?cart=1#item">Tea price</a>
            <a href="https://shop.test/tea"><img id="image" src="a.svg"></a>
            <img id="inline" width="80" height="80">
            <script>const surface=document.createElement("canvas");
                surface.width=surface.height=4;surface.getContext("2d").fillRect(0,0,4,4);
                document.getElementById("inline").src=surface.toDataURL();
                window.getSelection = () => "not selected";
            </script>"#,
        );
        rig.until("typeof webkit", "undefined");
        rig.until("document.getElementById('inline').naturalWidth", "4");
        rig.js("document.querySelector('#local').dispatchEvent(new MouseEvent('contextmenu',{bubbles:true}))");
        rig.rest(Duration::from_millis(50));
        assert!(!rig.is_told(|e| matches!(e, Event::Menu(_))));
        rig.js("document.getSelection().selectAllChildren(document.getElementById('local'))");
        let text = rig.menu("#local");
        assert!(text.link.ends_with("next.html?cart=1#item"), "{text:?}");
        assert_eq!(text.selected, "Tea price");
        let image = rig.menu("#image");
        assert!(
            image.image && image.media.ends_with("/site/a.svg"),
            "{image:?}"
        );
        assert_eq!(image.link, "https://shop.test/tea");
        assert!(image.position[0] > text.position[0] && image.pixels.is_none());
        let inline = rig.menu("#inline");
        assert!(inline.image && inline.media.is_empty());
        assert!(
            inline
                .pixels
                .as_deref()
                .is_some_and(|s| s.starts_with("iVBOR"))
        );
        assert!(!rig.is_told(|e| matches!(e, Event::Link(_))));
    }

    fn film_menu() {
        let mut rig = Rig::new();
        let path = rig.path("shop.mp4");
        let Ok(result) = std::process::Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=2:size=320x180:rate=4",
                "-threads",
                "1",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&path)
            .status()
        else {
            return;
        };
        assert!(result.success());
        let wrapper = include_str!("../../papers/src/player.html").replace("FILM", "shop.mp4");
        let index = rig.put("player.html", wrapper);
        for dark in [false, true] {
            let mut want = rig.want(&index, index.parent().unwrap());
            want.plays = true;
            want.dark = dark;
            rig.open(want);
            rig.wait(|e| matches!(e, Event::Movie(320, 180)));
            rig.until("document.querySelector('video').readyState >= 2 && !document.querySelector('video').seeking", "true");
            rig.until(
                "document.querySelector('video').paused && document.querySelector('video').controls",
                "true",
            );
            rig.js("document.querySelector('video').currentTime = 1");
            rig.until("document.querySelector('video').seeking", "false");
            rig.rest(Duration::from_millis(150));
            assert_eq!(rig.js("document.querySelector('video').currentTime"), "1");
            let pressed = rig.menu("video");
            assert!(pressed.media.contains("shop.mp4"));
            assert_eq!(pressed.frame, Some(Duration::from_secs(1)));
            rig.js("document.querySelector('video').currentTime = 1.125");
            rig.until("document.querySelector('video').seeking", "false");
            let later = rig.menu("video");
            let at = later.frame.unwrap().as_secs_f64();
            assert!((1.0..1.25).contains(&at));
            assert_eq!(pressed.frame, Some(Duration::from_secs(1)));
            rig.js("film.loop = true; film.muted = true");
            rig.press("video");
            rig.until(
                "!film.paused && Math.abs(film.currentTime - 1.125) > 0.1",
                "true",
            );
            rig.press("video");
            rig.until("film.paused", "true");
            rig.press("video");
            rig.until("film.paused", "false");
            let view = rig.view();
            rig.page = None;
            rig.wait_in(&view, "document.querySelector('video').paused", "true");
        }
    }

    fn reads() {
        let mut rig = Rig::new();
        for path in ["https://shop.test", "javascript:void(0)", "next.html"] {
            let want = rig.want(Path::new(path), &rig.path("site"));
            assert!(web::open(want, Rc::new(|_| {})).is_none());
        }
        rig.put("site/look/a.js", "document.title = 'read'");
        rig.put("secret/b.js", "document.title = 'too much'");
        rig.body(
            "<script src='look/a.js'></script><script src='../secret/b.js' onerror='document.title += \" and no more\"'></script>",
        );
        rig.wait(|e| matches!(e, Event::Title(t) if t == "read and no more"));
    }

    fn leaving() {
        let mut rig = Rig::new();
        rig.body("<input id=name><script>window.onbeforeunload=event=>{event.preventDefault();event.returnValue='ask'}</script>");
        rig.press("#name");
        rig.key("ж");
        rig.until("document.querySelector('#name').value", "ж");
        rig.put("site/a b #1 чай.html", "<title>Cart</title>");
        rig.page.as_ref().unwrap().reload();
        let event = rig
            .wait(|e| matches!(e, Event::Asks(_)) || matches!(e, Event::Title(t) if t == "Cart"));
        assert!(matches!(event, Event::Title(_)), "{event:?}");
    }

    fn expired() {
        let mut rig = Rig::new();
        fs::create_dir(rig.path("downloads")).unwrap();
        rig.body(
            "<button id=press>Press</button><a id=make download='amount.csv'>amount</a>\
             <a id=open href='https://shop.test/end'>open</a>\
             <script>make.href=URL.createObjectURL(new Blob(['tea;2']))</script>",
        );
        rig.press("#press");
        rig.rest(Duration::from_millis(3100));
        rig.js("document.querySelector('#make').click()");
        rig.js("document.querySelector('#open').click()");
        rig.rest(Duration::from_millis(350));
        assert!(
            !rig.is_told(|e| matches!(e, Event::Link(_) | Event::Saved(_) | Event::NotSaved(_)))
        );
        assert!(!rig.path("downloads/amount.csv").exists());
    }

    fn saves() {
        let mut rig = Rig::new();
        fs::create_dir(rig.path("downloads")).unwrap();
        rig.put("downloads/list.csv", "old");
        rig.put("site/b.txt", "tea");
        rig.body(
            "<a id=make download='list.csv'>make</a><a id=here download href='b.txt'>here</a>\
             <script>make.href = URL.createObjectURL(new Blob(['tea;2']))</script>",
        );
        rig.press("#make");
        match rig.wait(|e| matches!(e, Event::Saved(_) | Event::NotSaved(_))) {
            Event::Saved(path) => {
                assert_eq!(path, rig.path("downloads/list (1).csv"));
                assert_eq!(fs::read_to_string(path).unwrap(), "tea;2");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            fs::read_to_string(rig.path("downloads/list.csv")).unwrap(),
            "old"
        );
        rig.press("#here");
        let download = |expected: &str| {
            let event = rig.wait(|e| {
                matches!(
                    e,
                    Event::Download { .. } | Event::Link(_) | Event::Saved(_) | Event::NotSaved(_)
                )
            });
            match event {
                Event::Download { path, suggested } => {
                    assert!(path.ends_with("site/b.txt"));
                    assert_eq!(suggested, expected);
                }
                other => panic!("{other:?}"),
            }
        };
        download("");
        rig.until("typeof webkit", "undefined");
        for name in ["receipt.txt", "run.command", "../test.txt"] {
            rig.js(&format!("here.download = '{name}'"));
            rig.press("#here");
            download(name);
        }
        rig.js("here.removeAttribute('download')");
        rig.press("#here");
        rig.wait(|e| matches!(e, Event::Link(url) if url.ends_with("/site/b.txt")));
        // A press on a page that is no longer visible is not consent for
        // another automatic download, even if the press was recent.
        rig.page.as_ref().unwrap().pause();
        rig.js("document.querySelector('#make').click()");
        rig.js("document.querySelector('#here').click()");
        rig.rest(Duration::from_millis(300));
        assert!(
            !rig.is_told(|e| matches!(e, Event::Link(_) | Event::Saved(_) | Event::NotSaved(_)))
        );
        assert!(!rig.path("downloads/list (2).csv").exists());
    }

    fn fails() {
        let mut rig = Rig::new();
        let path = rig.path("site/none.html");
        rig.open(rig.want(&path, &rig.path("site")));
        rig.wait(|e| matches!(e, Event::Fails(Fail::Gone)));

        rig.body("<title>Tea</title>");
        let end = |rig: &Rig| {
            let id: i32 = unsafe { objc2::msg_send![&*rig.view(), _webProcessIdentifier] };
            assert!(id > 0);
            // The process of this very page.
            std::process::Command::new("kill")
                .args(["-9", &id.to_string()])
                .status()
                .unwrap();
        };
        rig.heard.borrow_mut().clear();
        end(&rig);
        rig.wait(|e| matches!(e, Event::Loading(false)));
        assert!(!rig.is_told(|e| matches!(e, Event::Fails(_))));
        end(&rig);
        rig.wait(|e| matches!(e, Event::Fails(Fail::Closed)));
    }

    fn films() {
        let mut rig = Rig::new();
        rig.put("shop.mkv", "a torn movie");
        let wrapper = include_str!("../../papers/src/player.html").replace("FILM", "shop.mkv");
        let path = rig.put("film.html", wrapper);
        for dark in [false, true] {
            let want = Want {
                plays: true,
                dark,
                ..rig.want(&path, path.parent().unwrap())
            };
            rig.open(want);
            rig.wait(|e| matches!(e, Event::Fails(Fail::Mute)));
        }
    }
}
