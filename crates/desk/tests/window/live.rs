//! Pages and films that live in the panel, with a browser that draws nothing.

use super::files::Files;
use super::*;
use desk::Browser;
use feed::look::Look;
use std::cell::RefCell;
use std::fs;
use std::process::Command;
use std::ptr::NonNull;
use std::rc::Rc;
use web::{Answer, Asked, Event, Fail, Page, Question, Want};

type Tell = Rc<dyn Fn(Event)>;

/// What the window did with the pages.
#[derive(Default)]
struct Log {
    opened: Vec<(Want, Tell)>,
    calls: Vec<String>,
    pauses: usize,
}

struct Blank(Rc<RefCell<Log>>);

impl Page for Blank {
    fn view(&self) -> web::View {
        web::View::Native(NonNull::dangling())
    }
    fn reload(&self) {
        self.0.borrow_mut().calls.push("reload".into());
    }
    fn dress(&self, dark: bool) {
        self.0.borrow_mut().calls.push(format!("dark {dark}"));
    }
    fn zoom(&self, factor: f32) {
        self.0.borrow_mut().calls.push(format!("zoom {factor}"));
    }
    fn pause(&self) {
        self.0.borrow_mut().pauses += 1;
    }
}

impl Drop for Blank {
    fn drop(&mut self) {
        self.0.borrow_mut().calls.push("closed".into());
    }
}

struct Pages {
    files: Files,
    log: Rc<RefCell<Log>>,
}

impl std::ops::Deref for Pages {
    type Target = Files;
    fn deref(&self) -> &Files {
        &self.files
    }
}

impl std::ops::DerefMut for Pages {
    fn deref_mut(&mut self) -> &mut Files {
        &mut self.files
    }
}

impl Pages {
    fn open(cx: &mut TestAppContext) -> Self {
        let (mut files, log) = (Files::open(cx), Rc::<RefCell<Log>>::default());
        let to = log.clone();
        let open = move |want, tell| {
            to.borrow_mut().opened.push((want, tell));
            Some(Box::new(Blank(to.clone())) as Box<dyn Page>)
        };
        files
            .cx
            .update(|_, cx| cx.set_global(Browser(Rc::new(open))));
        Self { files, log }
    }

    fn tell(&mut self, event: Event) {
        self.tell_from(self.count() - 1, event);
    }

    fn tell_from(&mut self, page: usize, event: Event) {
        let tell = self.log.borrow().opened[page].1.clone();
        tell(event);
        self.cx.run_until_parked();
    }

    fn calls(&self) -> Vec<String> {
        std::mem::take(&mut self.log.borrow_mut().calls)
    }

    fn count(&self) -> usize {
        self.log.borrow().opened.len()
    }

    /// `shop.html`, on the screen.
    fn shop(&mut self) {
        self.write_out("shop.html", "<title>Shop</title>");
        self.link("shop.html");
        assert_eq!(self.count(), 1);
        self.tell(Event::Shown);
        assert!(self.sees("live-page"));
    }

    /// As a press on the page does it: the system tells the window of it.
    fn take_keyboard(&mut self) {
        let at = self.cx.debug_bounds("live-page").unwrap().center();
        let window = self.cx.update(|window, _| window.window_handle());
        let window = self.cx.test_window(window);
        let view = window.hit_test_native_view(at).expect("the page is there");
        window.simulate_native_view_focused(view);
        self.cx.run_until_parked();
    }

    fn ask(&mut self, kind: Asked) -> Rc<RefCell<Option<Option<String>>>> {
        let said = Rc::<RefCell<_>>::default();
        let to = said.clone();
        self.tell(Event::Asks(Question {
            kind,
            words: "How many?".into(),
            answer: Answer::new(move |answer| *to.borrow_mut() = Some(answer)),
        }));
        assert!(self.sees("live-asks"));
        said
    }
}

#[gpui::test]
fn each_html_extension_goes_from_live_controls_to_text_and_back(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    for (index, name) in ["shop.html", "shop.HTM", "shop.xhtml", "shop.XHTM"]
        .into_iter()
        .enumerate()
    {
        pages.write_out(name, r#"<html xmlns="http://www.w3.org/1999/xhtml"><body><button>Tea</button></body></html>"#);
        pages.link(name);
        pages.tell(Event::Shown);
        assert!(pages.sees("live-page"), "{name}");
        assert_eq!(
            pages.log.borrow().opened[index].0.path.file_name().unwrap(),
            name
        );
        pages.press("paper-text");
        assert!(!pages.sees("live-page"), "{name}");
        pages.press("paper-drawn");
        assert!(pages.sees("live-page"), "{name}");
        assert_eq!(pages.count(), index + 1);
        pages.press("paper-back");
    }
}

#[gpui::test]
fn an_html_file_is_a_page_that_goes_along_with_its_file(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.write_out("shop.html", "<title>Shop</title>");
    pages.link("shop.html");
    // Nothing white flashes up before there is something to see.
    assert!(!pages.sees("live-page") && !pages.sees("paper-opens"));
    pages
        .cx
        .executor()
        .advance_clock(Duration::from_millis(400));
    pages.cx.run_until_parked();
    assert!(pages.sees("paper-opens"));
    pages.tell(Event::Shown);
    assert!(pages.sees("live-page") && !pages.sees("paper-opens"));
    {
        let log = pages.log.borrow();
        let want = &log.opened[0].0;
        assert_eq!(want.path, want.root.join("shop.html"));
        assert_eq!(want.root.to_string_lossy(), pages.root);
        assert_eq!(want.dark, initial_look().dark);
        assert!(!want.plays);
    }
    let room = pages.cx.debug_bounds("live-page").unwrap();
    pages.tell(Event::Loading(true));
    assert!(pages.sees("paper-loading") && pages.sees("live-page"));
    assert_eq!(pages.cx.debug_bounds("live-page"), Some(room));
    pages.tell(Event::Loading(false));
    assert!(!pages.sees("paper-loading"));
    pages.tell(Event::Title("The shop".into()));
    assert!(pages.sees("about: The shop"));
    pages.tell(Event::Title("The shop (2)".into()));
    assert!(pages.sees("about: The shop (2)"));

    // Only its own file offers a reload. A live form should not lose edits.
    pages.write_out("other.txt", "tea");
    assert_eq!(pages.calls(), Vec::<String>::new());
    let file = std::path::PathBuf::from(&pages.root).join("shop.html");
    let modified = std::fs::metadata(&file).unwrap().modified().unwrap();
    let handle = std::fs::File::options().write(true).open(&file).unwrap();
    handle
        .set_modified(modified - std::time::Duration::from_secs(8))
        .unwrap();
    pages.moved();
    assert!(!pages.sees("paper-reload-changed"));
    std::fs::write(&file, "<title>Site</title>").unwrap();
    handle.set_modified(modified).unwrap();
    pages.moved();
    assert!(pages.calls().is_empty());
    assert!(pages.sees("paper-reload-changed") && pages.sees("live-page"));
    pages.press("paper-reload-changed");
    assert_eq!(pages.calls(), ["reload"]);
    assert!(pages.sees("paper-reload"));
    let next = if initial_look().dark {
        Look::light()
    } else {
        Look::dark()
    };
    let change = format!("dark {}", next.dark);
    pages.cx.update(|window, cx| {
        next.install(cx);
        window.refresh();
    });
    pages.cx.run_until_parked();
    assert_eq!(pages.calls(), [change]);

    // Its text is a switch away, and it is still the same page after that.
    pages.press("paper-text");
    assert!(!pages.sees("live-page"));
    pages.press("paper-drawn");
    assert!(pages.sees("live-page"));
    assert_eq!((pages.count(), pages.calls()), (1, vec![]));
    pages.press("paper-back");
    assert!(pages.calls().is_empty());
    pages.link("shop.html");
    assert!(pages.sees("live-page") && pages.count() == 1);
}

#[gpui::test]
fn what_leads_out_of_a_page_opens_as_from_the_chat(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.shop();
    pages.tell(Event::Link("https://shop.test/a?b=1".into()));
    assert_eq!(
        pages.cx.opened_url().as_deref(),
        Some("https://shop.test/a?b=1")
    );
    pages.tell(Event::Link("javascript:alert(1)".into()));
    assert!(pages.sees("live-page"));
    let path = std::path::Path::new(&pages.root).join("the end.txt");
    fs::write(&path, "tea").unwrap();
    let url = feed::places::file_url(&client::place::wire(&path), "");
    pages.tell(Event::Link(url));
    assert!(pages.sees("paper-body") && !pages.sees("live-page"));
    assert!(pages.sees("about: "));
    // “Back” leads to the page again.
    pages.press("paper-back");
    assert!(pages.sees("live-page"));
    // Save keeps the form and reveals this exact copy even after a later visit.
    let saved = format!("{}/list.csv", pages.root);
    fs::write(&saved, "tea,2\n").unwrap();
    pages.tell(Event::Saved(saved.clone().into()));
    assert!(pages.sees("live-page") && !pages.sees("grid"));
    let title = pages.model(|m| {
        let n = m.notice().unwrap();
        assert_eq!(n.body, saved);
        n.title.clone().unwrap()
    });
    pages.link("the end.txt");
    let button = if cfg!(target_os = "macos") {
        "notice: Copy saved · Show in Finder"
    } else if cfg!(windows) || std::env::var_os("WSL_INTEROP").is_some() {
        "notice: Copy saved · Show in Explorer"
    } else {
        "notice: Copy saved · Show in the file manager"
    };
    assert_eq!(button.strip_prefix("notice: "), Some(title.as_str()));
    pages.press(button);
    assert_eq!(pages.cx.opened_url(), Some(format!("reveal {saved}")));
    assert!(pages.sees("paper-body"));
}

#[gpui::test]
fn a_page_asks_in_a_card_over_it(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.shop();
    let said = pages.ask(Asked::Confirm);
    pages.press("live-yes");
    assert_eq!(said.take(), Some(Some(String::new())));
    assert!(!pages.sees("live-asks"));
    let said = pages.ask(Asked::Confirm);
    pages.press("live-no");
    assert_eq!(said.take(), Some(None));
    let said = pages.ask(Asked::Alert);
    assert!(!pages.sees("live-no"));
    // It does not take the keyboard from one who writes elsewhere.
    pages.keys("enter");
    assert_eq!(said.take(), None);
    pages.press("live-yes");
    assert_eq!(said.take(), Some(Some(String::new())));

    // The page has the keyboard: the card takes it over and gives it back.
    pages.take_keyboard();
    let said = pages.ask(Asked::Prompt("2".into()));
    pages.write("тр");
    pages.write("и");
    pages.keys("enter");
    assert_eq!(said.take(), Some(Some("три".into())));
    let said = pages.ask(Asked::Prompt("2".into()));
    pages.keys("escape");
    assert_eq!(said.take(), Some(None));
    assert!(pages.sees("live-page"));
    pages.keys("cmd-r");
    assert_eq!(pages.calls(), ["reload"]);

    let chosen = Rc::<RefCell<_>>::default();
    let to = chosen.clone();
    pages.tell(Event::Chooses {
        many: true,
        folders: false,
        answer: Answer::new(move |paths| *to.borrow_mut() = Some(paths)),
    });
    pages.cx.simulate_path_prompt_response(|wants| {
        assert!(wants.multiple && wants.files && !wants.directories);
        Some(vec!["/w/shop/a.txt".into()])
    });
    pages.cx.run_until_parked();
    assert_eq!(chosen.take(), Some(Some(vec!["/w/shop/a.txt".into()])));
}

#[gpui::test]
fn a_copy_button_can_write_only_from_the_visible_page(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.shop();
    pages.cx.update(|window, _| window.activate_window());
    pages.take_keyboard();
    pages.tell(Event::Copy("чай".into()));
    assert_eq!(
        pages.cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("чай")
    );
    pages.cx.deactivate_window();
    pages.cx.run_until_parked();
    pages.tell(Event::Copy("background".into()));
    assert_eq!(
        pages.cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("чай")
    );
    pages.cx.update(|window, _| window.activate_window());
    pages.cx.run_until_parked();
    pages.press("paper-text");
    pages.tell(Event::Copy("hidden".into()));
    assert_eq!(
        pages.cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("чай")
    );
}

#[gpui::test]
fn a_page_out_of_sight_goes_on_for_a_while(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.shop();
    let wait = |pages: &mut Pages, minutes: u64| {
        let time = Duration::from_secs(minutes * 60);
        pages.cx.executor().advance_clock(time);
        pages.cx.run_until_parked();
    };
    // In sight it may stay for ever.
    wait(&mut pages, 60);
    assert!(pages.calls().is_empty());
    pages.keys("cmd-shift-e");
    assert!(!pages.sees("live-page"));
    wait(&mut pages, 14);
    pages.keys("cmd-shift-e");
    assert!(pages.sees("live-page") && pages.calls().is_empty());
    wait(&mut pages, 14);
    assert!(pages.calls().is_empty());
    pages.keys("cmd-shift-e");
    wait(&mut pages, 16);
    assert_eq!(pages.calls(), ["closed"]);
    pages.keys("cmd-shift-e");
    assert_eq!(pages.count(), 2);
}

#[gpui::test]
fn a_page_that_fails_says_why(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.shop();
    pages.ask(Asked::Alert);
    pages.tell(Event::Fails(Fail::Closed));
    assert!(pages.sees("live-fails") && !pages.sees("live-asks"));
    pages.press("live-again");
    assert_eq!((pages.count(), pages.calls()), (2, vec!["closed".into()]));
    assert!(!pages.sees("live-fails"));
    pages.tell(Event::Shown);
    assert!(pages.sees("live-page"));

    for why in [Fail::Gone, Fail::Other("not readable".into())] {
        pages.tell(Event::Fails(why));
        assert!(pages.sees("live-fails") && pages.sees("live-again"));
        pages.keys("cmd-r");
        assert!(!pages.sees("live-fails"));
        pages.tell(Event::Shown);
        assert!(pages.sees("live-page"));
    }

    // A system that has nothing to draw it with.
    pages
        .cx
        .update(|_, cx| cx.set_global(Browser(Rc::new(|_, _| None))));
    pages.write_out("other.html", "tea");
    pages.link("other.html");
    assert!(pages.sees("live-fails") && !pages.sees("live-again"));
    assert!(pages.sees("live-out") && pages.sees("paper-text"));
}

#[gpui::test]
fn a_film_plays_or_is_told_in_frames(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    super::reading::option(&mut pages, "html", "settings-web-preview");
    let film = format!("{}/a.mp4", pages.root);
    let source = "testsrc=duration=5:size=320x180:rate=8";
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", source, &film])
        .status();
    // Not every computer has it, and then there are no frames.
    let has_frames = made.is_ok_and(|s| s.success());
    if !has_frames {
        fs::write(&film, b"\0\0film").unwrap();
    }
    pages.link("a.mp4");
    {
        let log = pages.log.borrow();
        let want = &log.opened[0].0;
        assert!(want.plays && want.path.ends_with("player.html"));
        assert!(
            fs::read_to_string(&want.path).unwrap().contains(&format!(
                "src=\"{}\"",
                feed::places::file_url(&film, "#t=0.001")
            ))
        );
    }
    pages.tell(Event::Shown);
    assert!(pages.sees("live-page") && !pages.sees("paper-text"));
    // The browser does not know this one. A compatible copy is for
    // playback only. Clipboard and export still refer to the original.
    pages.tell(Event::Fails(Fail::Mute));
    assert!(!pages.sees("live-page"));
    assert_eq!(pages.calls(), ["closed"]);
    if has_frames {
        if pages.count() == 2 {
            let player = pages.log.borrow().opened[1].0.path.clone();
            assert!(player.ends_with("playback/player.html"));
            assert!(fs::read_to_string(player).unwrap().contains("/preview."));
            pages.tell(Event::Shown);
            pages.take_keyboard();
            pages.keys("cmd-c");
            let board = pages.cx.read_from_clipboard().unwrap();
            let [gpui::ClipboardEntry::ExternalPaths(files)] = board.entries() else {
                panic!("original file")
            };
            assert_eq!(files.paths(), &[PathBuf::from(&film)]);
            pages.tell(Event::Fails(Fail::Mute));
            assert_eq!(pages.calls(), ["closed"]);
            assert_eq!(pages.count(), 2);
        }
        pages.wait("film-shot");
        assert!(pages.sees("film-out"));
    }
}

#[gpui::test]
#[ignore = "requires FFmpeg with the compatible preview encoder"]
fn a_rejected_avi_opens_one_playable_copy_and_can_still_return_to_the_frames(
    cx: &mut TestAppContext,
) {
    let mut pages = Pages::open(cx);
    let path = PathBuf::from(&pages.root).join("site.avi");
    let film = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=duration=2:size=128x80:rate=8",
            "-c:v",
            "rawvideo",
            "-threads",
            "1",
        ])
        .arg(&path)
        .status()
        .unwrap();
    assert!(film.success());
    pages.link("site.avi");
    pages.tell(Event::Shown);
    pages.tell(Event::Fails(Fail::Mute));
    assert_eq!(pages.count(), 2);
    let player = pages.log.borrow().opened[1].0.path.clone();
    assert!(player.ends_with("playback/player.html"));
    let prefix = if cfg!(target_os = "macos") {
        "preview.mp4"
    } else {
        "preview.webm"
    };
    assert!(player.with_file_name(prefix).is_file());
    pages.tell(Event::Movie(128, 80));
    pages.tell(Event::Shown);
    assert!(pages.sees("live-page"));
    pages.tell(Event::Fails(Fail::Mute));
    pages.wait("film-shot");
    assert_eq!(pages.count(), 2);
    assert!(pages.sees("film-out"));
}

#[gpui::test]
fn the_shortcut_in_a_video_copies_its_file_and_leaves_it_playing(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.write_out("price.mp4", "\0sound");
    pages.link("price.mp4");
    pages.tell(Event::Shown);
    pages.take_keyboard();
    pages.keys("cmd-c");
    let board = pages.cx.read_from_clipboard().expect("video file");
    let [gpui::ClipboardEntry::ExternalPaths(files)] = board.entries() else {
        panic!("expected one file")
    };
    assert_eq!(
        files.paths(),
        &[PathBuf::from(&pages.root).join("price.mp4")]
    );
    assert!(pages.sees("live-page") && pages.calls().is_empty());
}

#[gpui::test]
fn the_reload_key_survives_a_saving_editor_and_a_native_view(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.shop();
    pages.press("paper-text");
    pages.press("paper-body");
    pages.keys("cmd-a");
    pages.write("<title>Order</title>");
    pages.keys("cmd-s");
    pages.press("paper-drawn");
    assert!(pages.sees("live-page") && pages.sees("paper-reload-changed"));
    assert!(pages.calls().is_empty());
    pages.keys("cmd-r");
    assert_eq!(pages.calls(), ["reload"]);
    assert!(pages.sees("paper-reload"));
    pages.take_keyboard();
    pages.keys("cmd-r");
    assert_eq!(pages.calls(), ["reload"]);
}

#[gpui::test]
fn page_queries_reach_links_back_and_the_browser(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.shop();
    let next = format!("{}/part #2.html", pages.root);
    fs::write(&next, "<title>Part</title>").unwrap();
    let suffix = "?total=5#order";
    let address = feed::places::file_url(&next, suffix);
    let before = pages.cx.debug_bounds("live-page").unwrap();
    pages.tell(Event::Link(address.clone()));
    assert_eq!(pages.count(), 2);
    // Previous view is still visible until WebKit reports the new page.
    assert!(pages.sees("about: ") && pages.sees("live-page"));
    pages.tell(Event::Shown);
    assert_eq!(pages.cx.debug_bounds("live-page"), Some(before));
    {
        let log = pages.log.borrow();
        let want = &log.opened[1].0;
        assert_eq!(want.suffix, suffix);
        assert_eq!(want.path, PathBuf::from(&next));
    }
    pages.press("paper-more");
    pages.press("asset-link");
    assert_eq!(
        pages.cx.read_from_clipboard().unwrap().text(),
        Some(address.clone())
    );
    pages.press("paper-out");
    assert_eq!(pages.cx.opened_url(), Some(crate::host_url(&next, suffix)));
    pages.press("paper-back");
    assert!(pages.sees("live-page") && pages.count() == 2);
    // The second page has become hidden. A late event from it cannot navigate.
    pages.tell_from(1, Event::Link(feed::places::file_url(&next, "#other")));
    assert_eq!(pages.count(), 2);
    pages.tell_from(0, Event::Link(feed::places::file_url(&next, "#other")));
    assert_eq!(pages.count(), 3);
    assert_eq!(pages.log.borrow().opened[2].0.suffix, "#other");
    pages.tell(Event::Shown);
    pages.press("paper-back");
    pages.tell_from(0, Event::Link(feed::places::file_url(&next, "#L1")));
    assert!(pages.sees("paper-body") && !pages.sees("live-page"));
    assert_eq!(pages.count(), 3);
}

#[gpui::test]
fn a_new_page_can_ask_before_it_has_painted(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.shop();
    let path = format!("{}/price.html", pages.root);
    fs::write(&path, "Shop").unwrap();
    pages.tell(Event::Link(feed::places::file_url(&path, "")));
    let answer = pages.ask(Asked::Confirm);
    assert!(pages.sees("live-asks") && !pages.sees("paper-opens"));
    pages.press("live-no");
    assert_eq!(*answer.borrow(), Some(None));
    pages.tell(Event::Shown);
    assert!(pages.sees("live-page"));
}

#[gpui::test]
fn the_three_recent_pages_keep_their_state_and_evict_only_a_hidden_view(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.shop();
    for name in ["a", "b", "c"] {
        let path = format!("{}/{name}.html", pages.root);
        fs::write(&path, "Shop").unwrap();
        pages.tell(Event::Link(feed::places::file_url(&path, "")));
        pages.tell(Event::Shown);
        pages.tell(Event::Title(name.into()));
    }
    assert_eq!(pages.calls(), ["closed"]);
    assert!(pages.sees("about: c"));
    pages.press("paper-back");
    assert!(pages.sees("about: b"));
    pages.press("paper-back");
    assert!(pages.sees("about: a"));
    assert_eq!(pages.count(), 4);
    pages.press("paper-back");
    assert_eq!(pages.count(), 5);
    assert!(pages.sees("about: a"));
    pages.tell(Event::Shown);
    pages.tell(Event::Title("first".into()));
    assert!(pages.sees("about: first") && !pages.sees("about: a"));
}

#[gpui::test]
fn hiding_a_page_cancels_its_picker_and_late_links(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.shop();
    pages.take_keyboard();
    let window = pages.cx.update(|window, _| window.window_handle());
    let window = pages.cx.test_window(window);
    assert!(window.focused_native_view().is_some());
    let received = Rc::<RefCell<Option<Option<Vec<PathBuf>>>>>::default();
    let to = received.clone();
    pages.tell(Event::Chooses {
        many: true,
        folders: false,
        answer: Answer::new(move |paths| *to.borrow_mut() = Some(paths)),
    });
    assert!(received.borrow().is_none());
    pages.press("paper-text");
    assert_eq!(*received.borrow(), Some(None));
    assert!(window.focused_native_view().is_none());
    assert_eq!(pages.log.borrow().pauses, 1);
    let rejected = Rc::<RefCell<Option<Option<String>>>>::default();
    let to = rejected.clone();
    pages.tell(Event::Asks(Question {
        kind: Asked::Alert,
        words: "Late".into(),
        answer: Answer::new(move |words| *to.borrow_mut() = Some(words)),
    }));
    assert_eq!(*rejected.borrow(), Some(None));
    assert!(!pages.sees("live-asks"));
    pages
        .cx
        .simulate_path_prompt_response(|_| Some(vec![PathBuf::from("late.txt")]));
    pages.cx.run_until_parked();
    pages.tell(Event::Link("https://shop.example/late".into()));
    assert!(pages.cx.opened_url().is_none());
    assert_eq!(*received.borrow(), Some(None));
    pages.press("paper-drawn");
    assert!(pages.sees("live-page") && pages.count() == 1);
}

#[gpui::test]
fn a_newer_file_wins_while_the_previous_preview_is_still_opening(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.shop();
    pages.write_out("next.html", "<title>Next</title>");
    pages.link("next.html");
    assert_eq!(pages.count(), 2);
    pages.link("src/cart.rs");
    assert!(pages.sees("paper-body") && !pages.sees("live-page"));
    pages.tell(Event::Shown);
    pages.tell(Event::Link("https://shop.example/late".into()));
    let received = Rc::<RefCell<Option<Option<String>>>>::default();
    let to = received.clone();
    pages.tell(Event::Asks(Question {
        kind: Asked::Confirm,
        words: "Late".into(),
        answer: Answer::new(move |words| *to.borrow_mut() = Some(words)),
    }));
    assert_eq!(*received.borrow(), Some(None));
    pages.frame(400);
    assert!(pages.cx.opened_url().is_none());
    assert!(pages.sees("paper-body") && !pages.sees("live-page"));
    pages.press("paper-back");
    assert!(pages.sees("leaf-0"));
}

#[gpui::test]
fn the_same_local_address_reaches_preview_from_chat_markdown_and_its_menu(cx: &mut TestAppContext) {
    use super::files::links::{right_on_link, words};
    let mut pages = Pages::open(cx);
    pages.write_out("part #2.html", "<p>site</p>");
    words(&mut pages, "[Checkout](part%20%232.html?q=p#checkout)");
    let at = right_on_link(&mut pages, "message-menu-1");
    pages.keys("escape");
    pages.cx.simulate_click(at, Modifiers::default());
    pages.cx.run_until_parked();
    pages.tell(Event::Shown);
    let path = PathBuf::from(&pages.root).join("part #2.html");
    {
        let log = pages.log.borrow();
        assert_eq!(log.opened[0].0.suffix, "?q=p#checkout");
        assert_eq!(log.opened[0].0.path, path);
    }
    pages.press("paper-back");
    pages.write_out("notes.md", "[Open shop](part%20%232.html?q=b#orders)");
    pages.link("notes.md");
    right_on_link(&mut pages, "part-1");
    pages.press("asset-here");
    pages.tell(Event::Shown);
    {
        let log = pages.log.borrow();
        assert_eq!(log.opened[1].0.suffix, "?q=b#orders");
        assert_eq!(log.opened[1].0.path, path);
    }
    pages.press("paper-back");
    assert!(pages.sees("part-1"));
    let at = right_on_link(&mut pages, "part-1");
    pages.keys("escape");
    pages.cx.simulate_click(at, Modifiers::default());
    pages.cx.run_until_parked();
    assert!(pages.sees("live-page") && pages.count() == 2);
    pages.press("paper-out");
    assert_eq!(
        pages.cx.opened_url(),
        Some(crate::host_url(path.to_str().unwrap(), "?q=b#orders"))
    );
}

#[gpui::test]
fn the_previous_page_stands_until_a_failure_or_the_loading_deadline(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.shop();
    pages.frame(300);
    pages.tell(Event::Title("Cart".into()));
    pages.write_out("next.html", "<title>Next</title>");
    pages.link("next.html");
    pages.frame(349);
    assert!(pages.sees("about: Cart") && pages.sees("live-page"));
    assert!(!pages.sees("paper-opens"));
    pages.frame(1);
    assert!(pages.sees("paper-opens") && !pages.sees("live-page"));
    pages.tell(Event::Shown);
    assert!(pages.sees("live-page") && !pages.sees("paper-opens"));
    pages.tell(Event::Title("Next".into()));
    pages.write_out("last.html", "shop");
    pages.link("last.html");
    assert!(pages.sees("about: Next"));
    pages.tell(Event::Fails(Fail::Gone));
    assert!(pages.sees("live-fails") && !pages.sees("about: Next"));
    pages.press("live-again");
    pages.tell(Event::Shown);
    assert!(pages.sees("live-page"));
}

#[gpui::test]
fn explicit_downloads_leave_the_page_and_its_file_in_place(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.shop();
    let base = std::path::PathBuf::from(&pages.root);
    let path = base.join("receipt.txt");
    fs::write(&path, "tea").unwrap();
    let saved = base.join("Downloads");
    for (name, actual) in [
        ("new.txt", "new.txt"),
        ("site.command", "receipt.txt"),
        ("../other.txt", "receipt (1).txt"),
    ] {
        pages.tell(Event::Download {
            path: path.clone(),
            suggested: name.into(),
        });
        assert!(pages.sees("live-page"));
        assert_eq!(fs::read_to_string(saved.join(actual)).unwrap(), "tea");
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "tea");
    assert!(!saved.join("site.command").exists() && !base.join("other.txt").exists());
    pages.link("receipt.txt");
    pages.tell(Event::Download {
        path,
        suggested: "hidden.txt".into(),
    });
    assert!(!saved.join("hidden.txt").exists());
    assert!(pages.sees("paper-body"));
}

fn context(pages: &mut Pages, hit: &web::Hit) {
    let point = pages.cx.debug_bounds("live-page").unwrap().center();
    let (right, mods) = (gpui::MouseButton::Right, Modifiers::default());
    pages.cx.simulate_mouse_down(point, right, mods);
    pages.cx.simulate_mouse_up(point, right, mods);
    pages.tell(Event::Menu(Rc::new(hit.clone())));
    assert!(pages.model(|m| m.menu.is_some()));
}

#[gpui::test]
fn selected_page_text_reaches_the_agent_only_after_sending(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.write("Draft");
    assert_eq!(pages.field(), "Draft");
    pages.shop();
    let hit = web::Hit {
        position: [0.5, 0.5],
        selected: "Tea\nЦена".into(),
        ..Default::default()
    };
    context(&mut pages, &hit);
    assert!(pages.sees("asset-selected"));
    pages.press("quote-selection");
    assert_eq!(pages.field(), "Draft\n\n> Tea\n> Цена\n\n");
    assert!(pages.sent().is_empty());
    pages.write("Explain");
    pages.keys("enter");
    assert_eq!(pages.sent(), [("Draft\n\n> Tea\n> Цена\n\nExplain".into(), false)]);
}

#[gpui::test]
fn the_page_menu_keeps_selected_text_link_and_original_image_address(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.shop();
    let picture=web::Hit{
        position:[0.5,0.5],selected:"Tea".into(),link:"https://shop.example/cart".into(),
        media:"https://shop.example/tea%20cup.jpeg?id=20#x".into(),image:true,
        pixels:Some("iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAAEUlEQVR4nGMUMgn7z8DAwAAACQ0BnfdmzRUAAAAASUVORK5CYII=".into()),
        ..Default::default()
    };
    for (action, want) in [
        ("asset-selected", &picture.selected),
        ("asset-linked", &picture.link),
        ("asset-resource", &picture.media),
    ] {
        context(&mut pages, &picture);
        assert!(pages.sees("asset-image") && !pages.sees("asset-file"));
        pages.press(action);
        assert_eq!(
            pages.cx.read_from_clipboard().unwrap().text().as_ref(),
            Some(want)
        );
    }
    context(&mut pages, &picture);
    pages.press("asset-image");
    let board = pages.cx.read_from_clipboard().unwrap();
    let [gpui::ClipboardEntry::Image(img)] = board.entries() else {
        panic!("expected image")
    };
    let dir = std::path::Path::new(&pages.root).join("Downloads");
    fs::create_dir(&dir).unwrap();
    context(&mut pages, &picture);
    pages.press("asset-download");
    assert_eq!(fs::read(dir.join("tea cup.png")).unwrap(), img.bytes);
    assert!(pages.sees("live-page"));
    let file = std::path::Path::new(&pages.root).join("tea.png");
    fs::write(&file, &img.bytes).unwrap();
    let local = web::Hit {
        media: feed::places::file_url(file.to_str().unwrap(), ""),
        pixels: None,
        ..picture.clone()
    };
    context(&mut pages, &local);
    assert!(pages.sees("asset-file") && pages.sees("asset-follow"));
    // The combined selection, link and image actions exceed the menu height.
    pages.wheel_over("asset-follow", -9999.);
    pages.press("asset-path");
    assert_eq!(
        pages.cx.read_from_clipboard().unwrap().text().as_deref(),
        Some(client::place::wire(&file).as_str())
    );
    context(&mut pages, &local);
    pages.press("asset-follow");
    assert_eq!(
        pages.cx.opened_url().as_deref(),
        Some(picture.link.as_str())
    );
    let cart = web::Hit {
        link: feed::places::file_url(&format!("{}/src/cart.rs", pages.root), "#L1"),
        position: [0.8, 0.1],
        ..Default::default()
    };
    context(&mut pages, &cart);
    pages.press("asset-here");
    assert!(pages.sees("paper-body") && !pages.sees("live-page"));
    pages.tell(Event::Menu(Rc::new(picture)));
    assert!(pages.model(|m| m.menu.is_none()));
    pages.press("paper-back");
    assert!(pages.sees("live-page"));
}

#[gpui::test]
fn a_movie_uses_only_its_player_and_exports_the_frame_chosen_by_the_mouse(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    let path = std::path::Path::new(&pages.root).join("video.mp4");
    let made = Command::new("ffmpeg")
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
            "-c:v",
            "mpeg4",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&path)
        .status();
    let frames = made.as_ref().is_ok_and(|s| s.success());
    if !frames {
        fs::write(&path, b"broken").unwrap();
    }
    pages.link("video.mp4");
    pages.tell(Event::Shown);
    pages.tell(Event::Movie(320, 180));
    let area = pages.cx.debug_bounds("live-page").unwrap();
    let window = pages.cx.update(|window, _| window.window_handle());
    let window = pages.cx.test_window(window);
    let view = window.hit_test_native_view(area.center()).unwrap();
    assert!(area.size.width > area.size.height);
    let above = gpui::point(area.center().x, area.top() - gpui::px(4.));
    assert!(window.hit_test_native_view(above).is_none());
    pages.tell(Event::Movie(180, 320));
    let vertical = pages.cx.debug_bounds("live-page").unwrap();
    assert!(vertical.size.height > area.size.height);
    assert_eq!(window.hit_test_native_view(above), Some(view));
    pages.tell(Event::Movie(320, 180));
    let hit = web::Hit {
        position: [0.5, 0.5],
        media: feed::places::file_url(path.to_str().unwrap(), "#t=0.001"),
        frame: Some(Duration::from_secs(1)),
        ..Default::default()
    };
    if frames {
        let dir = path.parent().unwrap().join("Downloads");
        fs::create_dir(&dir).unwrap();
        context(&mut pages, &hit);
        assert!(pages.sees("asset-save-frame") && pages.sees("asset-file"));
        pages.press("asset-copy-frame");
        let board = pages.cx.read_from_clipboard().unwrap();
        let [gpui::ClipboardEntry::Image(img)] = board.entries() else {
            panic!("expected pixels")
        };
        let decoded = image::load_from_memory(&img.bytes).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (320, 180));
        assert_eq!(
            img.bytes,
            papers::frame(&path, Duration::from_secs(1)).unwrap()
        );
        context(&mut pages, &hit);
        pages.press("asset-save-frame");
        assert_eq!(fs::read(dir.join("frame-1000ms.png")).unwrap(), img.bytes);
    }
    fs::write(&path, b"broken").unwrap();
    context(&mut pages, &hit);
    pages.press("asset-copy-frame");
    assert!(pages.model(|m| m.notice().is_some()));
    assert!(pages.sees("live-page"));
    pages.take_keyboard();
    pages.keys("cmd-r");
    assert!(pages.calls().contains(&"reload".to_owned()));
}

#[gpui::test]
fn the_splitter_clips_a_live_page_until_it_settles_and_zoom_keeps_the_view(
    cx: &mut TestAppContext,
) {
    use gpui::{point, px};
    let mut pages = Pages::open(cx);
    pages.cx.simulate_resize(gpui::size(px(1700.), px(900.)));
    pages.shop();
    pages.pass(300);
    let room = pages.cx.debug_bounds("live-page").unwrap();
    let window = pages.cx.update(|w, _| w.window_handle());
    let window = pages.cx.test_window(window);
    let id = window.hit_test_native_view(room.center()).unwrap();
    let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::default());
    let from = pages.cx.debug_bounds("pull-panel").unwrap().center();
    let to = from + point(px(100.), px(0.));
    pages.cx.simulate_mouse_down(from, left, none);
    for dx in [10., 30., 70., 100.] {
        pages
            .cx
            .simulate_mouse_move(from + point(px(dx), px(0.)), left, none);
        pages.pass(35);
    }
    // The original layout is clipped at the moving splitter. A click
    // on the exposed chat can no longer target the underlying page.
    assert_eq!(pages.cx.debug_bounds("live-page").unwrap().size, room.size);
    let covered = point(from.x + px(42.), room.center().y);
    assert!(window.hit_test_native_view(covered).is_none());
    assert_eq!(window.hit_test_native_view(room.center()), Some(id));
    pages.cx.simulate_mouse_up(to, left, none);
    pages.pass(40);
    assert_eq!(pages.cx.debug_bounds("live-page").unwrap().size, room.size);
    pages.pass(20);
    let now = pages.cx.debug_bounds("live-page").unwrap();
    assert!((f32::from(room.size.width - now.size.width) - 100.).abs() < 3.);
    assert_eq!(window.hit_test_native_view(now.center()), Some(id));
    for zoom in [1.5, 0.8, 1.] {
        pages.cx.update(|w, cx| {
            w.set_content_zoom(zoom, cx);
            w.bounds_changed(cx);
        });
        pages.cx.run_until_parked();
        assert_eq!(pages.calls(), [format!("zoom {zoom}")]);
        assert_eq!(pages.count(), 1);
    }
}

#[gpui::test]
fn the_frame_view_routes_drag_keys_wheel_clipboard_and_parking(cx: &mut TestAppContext) {
    use gpui::{ClipboardItem, MouseButton, ScrollDelta, ScrollEvent, point, px};
    use web::frames::{Button, Delivery, Frames, Gesture, Input, Update};
    let mut files = Files::open(cx);
    let (to, stream) = async_channel::bounded::<Delivery>(32);
    let (events, seen) = std::sync::mpsc::channel();
    files.cx.update(|_, cx| {
        cx.set_global(Browser(Rc::new(move |_, _| {
            let events = events.clone();
            Some(Box::new(Frames::new(stream.clone(), move |input| {
                events.send(input).unwrap()
            })))
        })))
    });
    files.write_out("shop.html", "shop");
    files.link("shop.html");
    to.try_send(Box::new(|| Update::Picture(image::RgbaImage::new(2, 2))))
        .unwrap();
    to.try_send(Box::new(|| Update::Page(Event::Shown)))
        .unwrap();
    files.cx.run_until_parked();
    assert!(files.sees("live-pixels"));
    let initial = seen.try_iter().collect::<Vec<_>>();
    assert!(
        initial
            .iter()
            .any(|e| matches!(e,Input::Resize{width,height,..} if *width>50 && *height>100)),
        "{initial:?}"
    );
    let left = MouseButton::Left;
    for zoom in [1.5, 0.8, 1.] {
        files.cx.update(|w, cx| {
            w.set_content_zoom(zoom, cx);
            w.bounds_changed(cx);
        });
        files.cx.run_until_parked();
        let bounds = files.cx.debug_bounds("live-pixels").unwrap();
        let at = (bounds.origin + point(px(24.), px(48.))).map(|p| p * zoom);
        let outside = (bounds.origin + point(px(-25.), px(22.))).map(|p| p * zoom);
        files.cx.simulate_mouse_down(at, left, Modifiers::default());
        files
            .cx
            .simulate_mouse_move(outside, Some(left), Modifiers::default());
        files
            .cx
            .simulate_mouse_up(outside, left, Modifiers::default());
        files.cx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.), px(-30. * zoom))),
            ..Default::default()
        });
        files.cx.run_until_parked();
        let sent: Vec<_> = seen.try_iter().collect();
        let pointer = |target: [f32; 2], what: Gesture| {
            sent.iter().any(|e|matches!(e,Input::Mouse{at,gesture,..} if (at[0]-target[0]).abs()<1.&&(at[1]-target[1]).abs()<1. && *gesture==what))
        };
        assert!(
            sent.iter().any(|e| matches!(
                e,
                Input::Mouse {
                    button: Button::Left,
                    gesture: Gesture::Press(_),
                    ..
                }
            )),
            "{sent:?}"
        );
        assert!(pointer([24., 48.], Gesture::Press(1)), "{sent:?}");
        assert!(pointer([-25., 22.], Gesture::Move), "{sent:?}");
        assert!(pointer([-25., 22.], Gesture::Release(1)), "{sent:?}");
        assert!(pointer([24., 48.], Gesture::Wheel([0., 30.])), "{sent:?}");
    }
    files.press("live-pixels");
    files
        .cx
        .update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("чай".into())));
    files.keys("a cmd-v cmd-c cmd-r");
    let keys = seen.try_iter().collect::<Vec<_>>();
    assert_eq!(
        keys.iter()
            .filter(|e| matches!(e,Input::Key{key,..} if key=="a"))
            .count(),
        1,
        "{keys:?}"
    );
    assert!(keys.contains(&Input::Paste("чай".into())), "{keys:?}");
    assert!(
        keys.iter()
            .any(|e| matches!(e,Input::Key{key,..} if key=="c")),
        "{keys:?}"
    );
    assert!(keys.contains(&Input::Reload), "{keys:?}");
    assert!(files.field().is_empty());
    to.try_send(Box::new(|| Update::Copy("coffee".into())))
        .unwrap();
    files.cx.run_until_parked();
    assert_eq!(
        files.cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("coffee")
    );
    files.press("paper-text");
    assert!(seen.try_iter().any(|e| e == Input::Pause));
    to.try_send(Box::new(|| Update::Copy("hidden".into())))
        .unwrap();
    files.cx.run_until_parked();
    assert_eq!(
        files.cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("coffee")
    );
    files.press("paper-drawn");
    assert!(seen.try_iter().any(|e| matches!(e, Input::Resize { .. })));
}

#[gpui::test]
fn a_missing_browser_can_be_added_without_closing_the_file(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.write_out("site.html", "site");
    pages.link("site.html");
    pages.tell(Event::Fails(Fail::NoBrowser));
    assert!(pages.sees("live-out") && pages.sees("live-again") && pages.sees("paper-text"));
    pages.press("live-again");
    assert_eq!(pages.count(), 2);
    pages.tell(Event::Shown);
    assert!(pages.sees("live-page"));
}

#[gpui::test]
fn preview_switch_keeps_html_as_text_until_enabled(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    let toggle = |pages: &mut Pages| {
        super::reading::option(pages, "html", "settings-web-preview");
    };
    toggle(&mut pages);
    pages.write_out("shop.html", "<title>Shop</title>");
    pages.link("shop.html");
    assert_eq!(pages.count(), 0);
    assert!(!pages.sees("paper-drawn"));
    pages.press("paper-out");
    let path = format!("{}/shop.html", pages.root);
    let url = pages.cx.opened_url().unwrap();
    assert_eq!(url, crate::host_url(&path, ""));
    toggle(&mut pages);
    assert_eq!(pages.count(), 1);
    pages.tell(Event::Shown);
    assert!(pages.sees("live-page"));
    toggle(&mut pages);
    assert!(!pages.sees("live-page"));
    assert!(pages.calls().iter().any(|call| call == "closed"));
    toggle(&mut pages);
    assert_eq!(pages.count(), 2);
}

#[gpui::test]
fn the_reload_key_follows_the_html_setting_across_native_and_editor_focus(cx: &mut TestAppContext) {
    let mut pages = Pages::open(cx);
    pages.keys("cmd-l");
    pages.write("keep this draft");
    pages.shop();
    let toggle = |pages: &mut Pages| {
        pages.keys("cmd-,");
        assert_eq!(over(pages), Some("app-settings"));
        pages.press("search-settings");
        pages.write("html");
        pages.press("settings-web-preview");
        pages.keys("escape");
    };

    pages.take_keyboard();
    pages.keys("cmd-r");
    assert_eq!(pages.calls(), ["reload"]);
    toggle(&mut pages);
    assert!(pages.sees("paper-body") && !pages.sees("live-page"));
    assert!(pages.calls().iter().any(|call| call == "closed"));
    pages.press("paper-body");
    pages.keys("cmd-r");
    assert_eq!(pages.count(), 1);
    assert!(pages.calls().is_empty());
    assert!(!pages.sees("paper-reload"));

    toggle(&mut pages);
    assert_eq!(pages.count(), 2);
    pages.tell(Event::Shown);
    // A delayed navigation from the closed page cannot take over its replacement.
    let old = feed::places::file_url(&format!("{}/notes.md", pages.root), "");
    pages.tell_from(0, Event::Link(old));
    assert!(pages.sees("live-page"));
    pages.take_keyboard();
    pages.keys("cmd-r");
    assert_eq!(pages.calls(), ["reload"]);
    assert_eq!(pages.count(), 2);
    assert_eq!(pages.field(), "keep this draft");
}
