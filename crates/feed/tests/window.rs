//! The feed as the person meets it, in a window without a screen.

use feed::look::Look;
use feed::{Feed, FeedEvent, Rows};
use gpui::prelude::*;
use gpui::{Context, Entity, Modifiers, TestAppContext, VisualTestContext, Window, div, point, px};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use talk::*;

struct Root(Entity<Feed>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(gpui_base::TextSelectionLayer)
            .child(self.0.clone())
    }
}

struct Scene {
    cx: VisualTestContext,
    feed: Entity<Feed>,
    heard: Rc<RefCell<Vec<FeedEvent>>>,
}

fn item(id: &str, body: Body) -> Item {
    Item {
        id: id.into(),
        at: 1_798_000_000_000,
        end: None,
        over: false,
        body,
    }
}

fn text(id: &str, text: &str) -> Item {
    item(id, Body::Text { text: text.into() })
}

fn test_look() -> Look {
    if std::env::var_os("HERDR_TEST_DARK").is_some() {
        Look::dark()
    } else {
        Look::light()
    }
}

impl Scene {
    fn new(cx: &mut TestAppContext, folder: &Path, items: Vec<Item>) -> Self {
        cx.update(|cx| {
            gpui_base::init(cx);
            feed::keys(cx);
            test_look().install(cx);
        });
        let folder = folder.to_str().unwrap().to_owned();
        let head = Head::default();
        let window = cx.add_window(|_, cx| {
            let rows = Rows::new(0, items, &head);
            Root(cx.new(|cx| Feed::new(rows, head, &folder, "Claude Code", cx)))
        });
        let root = window.root(cx).unwrap();
        let feed = root.read_with(cx, |r, _| r.0.clone());
        let heard = Rc::new(RefCell::new(vec![]));
        let to = heard.clone();
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.update(|_, cx| {
            let told = move |_: Entity<Feed>, event: &FeedEvent, _: &mut gpui::App| {
                to.borrow_mut().push(event.clone());
            };
            cx.subscribe(&feed, told).detach();
        });
        let mut scene = Self { cx, feed, heard };
        scene.rest();
        scene
    }

    /// What one frame asked for is there in the next.
    fn rest(&mut self) {
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        self.cx.run_until_parked();
    }

    /// Presses so far from the corner of a row's words.
    fn press(&mut self, row: usize, right: f32, down: f32) {
        let at = self.at(row, right, down);
        self.cx.simulate_click(at, Modifiers::default());
        self.rest();
    }

    fn at(&mut self, row: usize, right: f32, down: f32) -> gpui::Point<gpui::Pixels> {
        let feed = &self.feed;
        let bounds = feed.read_with(&self.cx, |f, _| f.list().bounds_for_item(row));
        let bounds = bounds.expect("the row is on the screen");
        let column = bounds.size.width.min(px(feed::WIDTH));
        let left = bounds.left() + (bounds.size.width - column) / 2. + px(16.);
        point(left + px(right), bounds.top() + px(down))
    }
}

#[gpui::test]
fn a_path_in_an_answer_opens_the_file_at_its_line(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("cart.js"), "").unwrap();
    let answer = [
        text("a", "`cart.js:12` is done"),
        text("b", "`none.js:12` is not here"),
        text("c", "[Cart](cart.js#L7-L9) and more"),
        text("d", "[Run](javascript:alert) is no link"),
        text("e", "[Site](www.site.org) too"),
    ];
    let mut scene = Scene::new(cx, folder.path(), answer.into());
    for row in 0..5 {
        scene.press(row, 12., 16.);
    }
    let path = folder.path().join("cart.js").to_str().unwrap().to_owned();
    assert_eq!(
        scene.heard.take(),
        [
            FeedEvent::Open(feed::places::Place::file(path.clone(), Some((12, 12)))),
            FeedEvent::Open(feed::places::Place::file(path, Some((7, 9)))),
            FeedEvent::Link("https://www.site.org".into()),
        ]
    );
}

#[gpui::test]
fn a_step_that_read_a_file_opens_it(cx: &mut TestAppContext) {
    let path = "/w/shop/cart.js".to_owned();
    let mut step = Step::new(Act::Read { path: path.clone() });
    step.state = StepState::Done;
    let items = vec![item("a", Body::Step(step))];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    let rows = |scene: &Scene| scene.feed.read_with(&scene.cx, |f, _| f.rows().len());
    let before = rows(&scene);
    scene.press(0, 30., 12.);
    assert_eq!(
        scene.heard.take(),
        [FeedEvent::Open(feed::places::Place::file(path, None))]
    );
    assert_eq!(rows(&scene), before);
}

#[gpui::test]
fn a_picture_is_shown_large_and_paged_through(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    for name in ["a.png", "b.png"] {
        let picture = image::RgbaImage::from_pixel(400, 300, image::Rgba([9, 9, 9, 255]));
        picture.save(folder.path().join(name)).unwrap();
    }
    let answer = text("a", "Before:\n![one](a.png) ![two](b.png)");
    let mut scene = Scene::new(cx, folder.path(), vec![answer]);
    let shown = |scene: &Scene| {
        scene.feed.read_with(&scene.cx, |f, _| {
            let shown = f.enlarged()?;
            Some(shown.0.rsplit('/').next()?.to_owned())
        })
    };
    let is = |name: &str| Some(name.to_owned());
    scene.press(0, 40., 80.);
    assert_eq!(shown(&scene), is("a.png"));
    assert!(scene.sees("picture: 1 of 2") && !scene.sees("large-left"));
    scene.click("large-right");
    assert!(scene.sees("picture: 2 of 2") && !scene.sees("large-right"));
    scene.click("large-left");
    assert_eq!(shown(&scene), is("a.png"));
    // It does not go around at the ends.
    for (key, name) in [("left", "a.png"), ("right", "b.png"), ("right", "b.png")] {
        scene.cx.simulate_keystrokes(key);
        scene.rest();
        assert_eq!(shown(&scene), is(name), "{key}");
    }
    scene.cx.simulate_keystrokes("escape");
    scene.rest();
    assert_eq!(shown(&scene), None);
    // A press beside it closes it too.
    scene.press(0, 40., 80.);
    assert_eq!(shown(&scene), is("a.png"));
    scene.press(0, 2., 400.);
    assert_eq!((shown(&scene), scene.heard.take()), (None, vec![]));
}

#[gpui::test]
fn message_pictures_shrink_when_there_are_two_and_open_in_the_panel(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let mut files = vec![];
    for name in ["order.png", "total.png"] {
        let path = folder.path().join(name);
        image::RgbaImage::from_pixel(100, 300, image::Rgba([41, 46, 76, 255]))
            .save(&path)
            .unwrap();
        files.push(path.to_str().unwrap().to_string());
    }
    let question = |count: usize| {
        let mut u = said("u", "See these.");
        if let Body::User(q) = &mut u.body {
            q.files = files[..count].to_vec();
        }
        u
    };
    let mut scene = Scene::new(cx, folder.path(), vec![question(1)]);
    for (n, height) in [(1, 220.), (2, 140.)] {
        if n > 1 {
            scene.hear(Update {
                items: vec![(0, question(n))],
                ..Default::default()
            });
        }
        let picture = scene.cx.debug_bounds("shot-0").unwrap();
        assert_eq!(picture.size.height, px(height));
        assert!(picture.bottom() < scene.cx.debug_bounds("bubble-u").unwrap().top());
        scene.click("shot-0");
        assert!(scene.sees("large-picture"));
        scene.click("large-close");
        assert!(!scene.sees("large-picture"));
    }
    scene.click("shot-1");
    assert!(scene.sees("picture: 2 of 2"));
    scene.click("large-open");
    assert!(!scene.sees("large-picture"));
    assert!(
        matches!(scene.heard.borrow().last(),Some(FeedEvent::Open(place)) if place.path==files[1] && place.line.is_none())
    );
}

#[gpui::test]
fn words_are_selected_over_paragraphs(cx: &mut TestAppContext) {
    let answer = vec![text("a", "One two.\n\nThree four.\n\nFive six.")];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), answer);
    let (from, to) = (scene.at(0, 0., 16.), scene.at(2, 300., 16.));
    let (button, none) = (gpui::MouseButton::Left, Modifiers::default());
    scene.cx.simulate_mouse_down(from, button, none);
    scene.cx.simulate_mouse_move(to, button, none);
    scene.rest();
    let selection = |s: &mut Scene| {
        s.cx.update(|window, cx| gpui_base::TextSelection::snapshot(window, cx))
            .unwrap()
    };
    let active = selection(&mut scene);
    assert!(active.is_selecting());
    let points = active.window_points().unwrap();
    assert!(points.anchor().y < points.cursor().y);
    scene.cx.simulate_mouse_up(to, button, none);
    scene.rest();
    assert!(!selection(&mut scene).is_selecting());
    let copy = match cfg!(target_os = "macos") {
        true => "cmd-c",
        false => "ctrl-c",
    };
    scene.cx.simulate_keystrokes(copy);
    let copied = scene.cx.read_from_clipboard().and_then(|c| c.text());
    let copied = copied.unwrap_or_default();
    let words: Vec<_> = copied.split_whitespace().collect();
    assert_eq!(words, ["One", "two.", "Three", "four.", "Five", "six."]);
}

impl Scene {
    fn sees(&mut self, what: &str) -> bool {
        self.cx
            .debug_bounds(what.to_owned().leak())
            .is_some_and(|b| b.size.height > px(0.))
    }

    fn click(&mut self, what: &str) {
        let bounds = self.cx.debug_bounds(what.to_owned().leak());
        let bounds = bounds.unwrap_or_else(|| panic!("{what} is not on the screen"));
        self.cx
            .simulate_click(bounds.center(), Modifiers::default());
        self.rest();
    }

    fn head(&mut self, head: Head) {
        self.hear(Update {
            head: Some(head),
            ..Update::default()
        });
    }

    fn hear(&mut self, update: Update) {
        let feed = self.feed.clone();
        self.cx
            .update(|_, cx| feed.update(cx, |feed, cx| feed.hear(update, cx)));
        self.rest();
    }

    /// The engine tells anew of what follows the first message.
    fn tell(&mut self, item: Item) {
        self.hear(Update {
            items: vec![(1, item)],
            ..Update::default()
        });
    }

    fn copied(&self) -> String {
        let copied = self.cx.read_from_clipboard().and_then(|c| c.text());
        copied.unwrap_or_default()
    }
}

const AT: Time = 1_798_000_000_000;

fn said(id: &str, words: &str) -> Item {
    let said = Said {
        transition: None,
        text: words.into(),
        files: vec![],
        mid: false,
        reached: Reached::Taken,
        turn: Some(id.into()),
    };
    item(id, Body::User(said))
}

fn step(act: Act, state: StepState) -> Step {
    Step {
        state,
        ..Step::new(act)
    }
}

fn run(command: &str) -> Act {
    Act::Run {
        command: command.into(),
        about: String::new(),
    }
}

/// The answer is over, two minutes and five seconds after the message.
fn over(mut item: Item) -> Item {
    (item.at, item.end, item.over) = (AT + 9_000, Some(AT + 125_000), true);
    item
}

#[gpui::test]
fn message_actions_sit_beside_the_bubble_without_a_blank_row_before_the_answer(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![said("u", "request"), over(text("a", "## Response\n\nDetails"))],
    );
    let bubble = scene.cx.debug_bounds("bubble-u").unwrap();
    let row = scene.cx.debug_bounds("said-u").unwrap();
    scene.cx
        .simulate_mouse_move(bubble.center(), None, Modifiers::default());
    scene.rest();
    let copy = scene.cx.debug_bounds("copy-u-said").unwrap();
    assert!(copy.right() <= bubble.left());
    assert!(copy.top() >= bubble.top() && copy.bottom() <= bubble.bottom());
    assert!(row.bottom() - bubble.bottom() <= px(10.));
    assert_eq!(scene.cx.debug_bounds("said-u").unwrap(), row);
    scene.click("copy-u-said");
    assert_eq!(scene.copied(), "request");
}

#[gpui::test]
fn a_second_level_answer_heading_uses_the_kit_markdown_line_height(cx: &mut TestAppContext) {
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![text("a", "## Response"), text("b", "Response")],
    );
    let heading = scene.cx.debug_bounds("message-menu-0").unwrap();
    let body = scene.cx.debug_bounds("message-menu-1").unwrap();
    // GPUI Markdown uses 4/3 of the 14px body at 1.35 line height for H2.
    // Subtract the ordinary line to cancel the common padding of both rows.
    let extra = heading.size.height - body.size.height;
    assert!((px(2.)..=px(4.)).contains(&extra), "{extra:?}");
}

#[gpui::test]
fn answer_rows_charge_only_the_remaining_gap_above_each_block(cx: &mut TestAppContext) {
    let items = vec![
        text("a", "One.\n\nTwo.\n\n## Title\n\nThree.\n\nFour."),
        text("b", "## Title"),
        text("c", "End."),
    ];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    let mut height = |n| scene.at(n + 1, 0., 0.).y - scene.at(n, 0., 0.).y;
    // Compare identical line heights to cancel platform font differences.
    // Outside edges are 6 + 6, consecutive paragraphs 10, H2 30 above and 6.7 below.
    let plain = height(0);
    assert!((px(1.)..=px(3.)).contains(&(plain - height(1))));
    assert!((px(17.)..=px(19.)).contains(&(height(2) - height(5))));
    assert!((px(4.)..=px(7.)).contains(&(plain - height(3))));
}

#[gpui::test]
fn a_long_bubble_grows_up_to_its_column_and_copies_the_whole_message(cx: &mut TestAppContext) {
    let words = (1..=16)
        .map(|i| format!("Line {i} of the delivery and pickup details"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut message = said("u", &words);
    if let Body::User(u) = &mut message.body {
        u.files = vec!["/w/shop/cart.md".into()];
    }
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![message]);
    let bubble = |s: &mut Scene| s.cx.debug_bounds("bubble-u").unwrap();
    let bounds = bubble(&mut scene);
    let row = scene
        .feed
        .read_with(&scene.cx, |f, _| f.list().bounds_for_item(0).unwrap());
    assert!(bounds.size.width <= row.size.width.min(px(feed::WIDTH)) * 0.82 + px(1.));
    assert!(bounds.center().x > row.center().x);
    scene.click("long-message-u");
    assert!(bubble(&mut scene).size.height > bounds.size.height);
    scene.click("long-message-u");
    assert_eq!(bubble(&mut scene).size.height, bounds.size.height);
    let at = scene.cx.debug_bounds("said-u").unwrap().center();
    scene.cx.simulate_mouse_move(at, None, Modifiers::default());
    scene.rest();
    scene.click("copy-u-said");
    assert_eq!(scene.copied(), words);
    scene.click("message-file-0");
    assert!(
        matches!(scene.heard.borrow().last(),Some(FeedEvent::Open(place)) if place.path=="/w/shop/cart.md")
    );
}

#[gpui::test]
fn narrow_message_attachments_stay_reachable_before_and_after_delivery(cx: &mut TestAppContext) {
    let words = "Please read the attached delivery plan. ".repeat(5);
    let with_file = |words: &str, reached| {
        let mut message = said("u", words);
        let Body::User(said) = &mut message.body else { unreachable!() };
        said.files.push("/w/shop/cart.md".into());
        said.reached = reached;
        message
    };
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![with_file("", Reached::Sent)]);
    scene.cx.simulate_resize(gpui::size(px(280.), px(560.)));
    scene.rest();
    let fits = |scene: &mut Scene, selector| {
        let row = scene.cx.debug_bounds("said-u").unwrap();
        let element = scene.cx.debug_bounds(selector).unwrap();
        assert!(element.left() >= row.left() && element.right() <= row.right(), "{selector}");
        element
    };
    fits(&mut scene, "message-file-0");
    assert!(!scene.sees("bubble-u"));
    scene.click("message-file-0");
    assert!(matches!(scene.heard.borrow().last(), Some(FeedEvent::Open(place)) if place.path == "/w/shop/cart.md"));

    scene.hear(Update { items: vec![(0, with_file(&words, Reached::Sent))], ..Update::default() });
    let pending = fits(&mut scene, "bubble-u");
    scene.cx.simulate_mouse_move(pending.center(), None, Modifiers::default());
    scene.rest();
    assert!(!scene.sees("copy-u-said"));

    scene.hear(Update { items: vec![(0, with_file(&words, Reached::Taken))], ..Update::default() });
    let delivered = fits(&mut scene, "bubble-u");
    fits(&mut scene, "message-file-0");
    scene.cx.simulate_mouse_move(delivered.center(), None, Modifiers::default());
    scene.rest();
    let copy = fits(&mut scene, "copy-u-said");
    assert!(copy.right() <= delivered.left());
    scene.click("copy-u-said");
    assert_eq!(scene.copied(), words);
}

#[gpui::test]
fn a_finished_turn_folds_its_steps_under_the_time_it_took(cx: &mut TestAppContext) {
    let done = step(run("make"), StepState::Done);
    let items = vec![
        said("u", "build it"),
        item("s", Body::Step(done)),
        over(text("a", "It is built.")),
    ];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    let (fold, line) = ("worked: Worked for 2m 5s", "line: make");
    assert!(scene.sees(fold) && !scene.sees(line));
    scene.click(fold);
    assert!(scene.sees(line));
    scene.click(fold);
    assert!(!scene.sees(line));
    // Under it: all its words to copy, and when it was.
    let at = jiff::Timestamp::from_millisecond((AT + 125_000) as i64)
        .unwrap()
        .to_zoned_datetime(jiff::tz::TimeZone::system());
    assert!(scene.sees(&format!("foot-u: {}", at.strftime("%H:%M"))));
    scene.click("copy-u-answer");
    assert_eq!(scene.copied(), "It is built.");
    assert!(scene.sees("copied-u-answer"));
    scene
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(1500));
    scene.rest();
    assert!(scene.sees("copy-u-answer") && !scene.sees("copied-u-answer"));
}

#[gpui::test]
fn answer_actions_keep_the_status_height_and_leave_thirty_pixels_to_the_next_turn(
    cx: &mut TestAppContext,
) {
    let items = vec![
        said("u", "first"),
        over(text("a", "Ready.")),
        said("v", "second"),
        text("b", "## Changes\n\nTwo files."),
    ];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    scene.head(Head {
        status: Status::Working,
        ..Head::default()
    });
    let row = |scene: &Scene, index| {
        scene.feed.read_with(&scene.cx, |f, _| {
            f.list().bounds_for_item(index).unwrap()
        })
    };
    let copy = scene.cx.debug_bounds("copy-u-answer").unwrap();
    let bubble = scene.cx.debug_bounds("bubble-v").unwrap();
    assert_eq!(copy.size.height, px(24.));
    assert_eq!(copy.top() - row(&scene, 1).bottom(), px(2.));
    assert_eq!(bubble.top() - copy.bottom(), px(30.));
    assert_eq!(bubble.size.height, px(40.));
    assert!(!scene.sees("copy-v-answer"));
    let status = row(&scene, 6);
    scene.hear(Update {
        items: vec![(3, over(text("b", "## Changes\n\nTwo files.")))],
        head: Some(Head::default()),
        ..Update::default()
    });
    let finished = scene.cx.debug_bounds("copy-v-answer").unwrap();
    assert_eq!(row(&scene, 6), status);
    assert_eq!(finished.top() - status.top(), px(2.));
    assert_eq!(finished.size.height, copy.size.height);
    assert_eq!(scene.cx.debug_bounds("bubble-v").unwrap(), bubble);
}

#[gpui::test]
fn answer_actions_keep_the_clock_six_pixels_after_the_last_button(cx: &mut TestAppContext) {
    let items = vec![said("u", "go"), over(text("a", "Ready."))];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    let at = jiff::Timestamp::from_millisecond((AT + 125_000) as i64)
        .unwrap()
        .to_zoned_datetime(jiff::tz::TimeZone::system());
    let label: &'static str = format!("foot-u: {}", at.strftime("%H:%M")).leak();
    let left = scene.at(0, 0., 0.).x;
    let copy = scene.cx.debug_bounds("copy-u-answer").unwrap();
    assert_eq!(copy.left(), left - px(5.));
    assert_eq!(copy.size.width, px(24.));
    assert_eq!(scene.cx.debug_bounds(label).unwrap().left(), copy.right() + px(6.));

    let feed = scene.feed.clone();
    scene.cx.update(|_, cx| {
        feed.update(cx, |feed, cx| {
            feed.speakers("Claude Code", true, false, false, None, cx)
        })
    });
    scene.rest();
    let branch = scene.cx.debug_bounds("copy-u").unwrap();
    assert_eq!(branch.left(), copy.right() + px(1.));
    assert_eq!(branch.size.width, px(24.));
    assert_eq!(scene.cx.debug_bounds(label).unwrap().left(), branch.right() + px(6.));
}

#[gpui::test]
fn an_old_answer_shows_local_time_and_keeps_the_date_on_hover(cx: &mut TestAppContext) {
    let end = 946_685_280_000;
    let mut answer = over(text("a", "Ready."));
    answer.at = end - 1_000;
    answer.end = Some(end);
    let mut user = said("u", "go");
    user.at = end - 2_000;
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![user, answer]);
    let local = jiff::Timestamp::from_millisecond(end as i64)
        .unwrap()
        .to_zoned_datetime(jiff::tz::TimeZone::system());
    let label = format!("foot-u: {}", local.strftime("%H:%M"));
    let tip = format!("tip: {}", local.strftime("%d.%m.%Y, %H:%M"));
    assert!(!scene.sees(&tip));
    let at = scene.cx.debug_bounds(label.leak()).expect("short local time").center();
    scene.cx.simulate_mouse_move(at, None, Modifiers::default());
    scene.rest();
    scene.cx.executor().advance_clock(std::time::Duration::from_millis(780));
    scene.rest();
    assert!(scene.sees(&tip), "{tip}");
}

#[gpui::test]
fn changing_agent_marks_the_first_message_of_the_next_part(cx: &mut TestAppContext) {
    let mut next = said("u2", "site");
    let Body::User(s) = &mut next.body else {
        unreachable!()
    };
    s.transition = Some(Box::new(("claude".into(), "codex".into())));
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![said("u1", "shop"), over(text("a", "done")), next],
    );
    assert!(scene.sees("agent-transition"));
    assert!(scene.sees("bubble-u2"));
}

#[gpui::test]
fn a_step_says_how_it_ended_and_what_goes_on(cx: &mut TestAppContext) {
    let mut works = step(run("make"), StepState::Runs);
    works.out = "one\ntwo\n\n".into();
    let mut back = step(run("serve"), StepState::Runs);
    back.back = true;
    let mut edits = step(
        Act::Edit {
            path: "/w/shop/a.rs".into(),
        },
        StepState::Done,
    );
    let lines = |n: usize| "x\n".repeat(n);
    edits.edits = vec![Edit::of("/w/shop/a.rs", "", &lines(70))];
    let items = vec![
        said("u", "go"),
        item("f", Body::Step(step(run("false"), StepState::Failed))),
        item("b", Body::Step(back)),
        item("e", Body::Step(edits)),
        item("r", Body::Step(works)),
    ];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    let working = Head {
        status: Status::Working,
        ..Head::default()
    };
    scene.head(working);
    assert!(scene.sees("steps: 4 steps"));
    scene.click("line: make");
    for words in [
        "tail: failed",
        "tail: in the background",
        "tail: +70",
        "news: two",
    ] {
        assert!(scene.sees(words), "{words}");
    }
    // What it did, or that there is nothing to see.
    scene.click("line: false");
    assert!(scene.sees("says: No output"));
    scene.click("line: false");
    scene.click("line: serve");
    assert!(scene.sees("says: Still running"));
    scene.click("line: serve");
    scene.click("line: Edit a.rs");
    assert!(scene.sees("says: More lines: 10"));
}

#[gpui::test]
fn what_the_turn_waits_for_is_told_under_it(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![said("u", "go")]);
    let head = |status, hold| Head {
        status,
        hold,
        since: feed::now(),
        ..Head::default()
    };
    // Since the message, which was long ago; no word says that it works.
    scene.head(head(Status::Working, None));
    assert!(!scene.sees("works: ") && !scene.sees("works: asks"));
    let retry = Hold::Retry {
        detail: Some("Too many connections to shop".into()),
        why: RetryWhy::TooMany,
        count: Some(2),
        max: Some(9),
        until: None,
    };
    scene.head(head(Status::Working, Some(retry.clone())));
    assert!(scene.sees("works: Too many requests. Attempt 2 of 9"));
    let at = scene
        .cx
        .debug_bounds("works: Too many requests. Attempt 2 of 9")
        .unwrap()
        .center();
    scene.cx.simulate_mouse_move(at, None, Modifiers::default());
    scene.rest();
    scene
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(780));
    scene.rest();
    assert!(scene.sees("tip: Too many connections to shop"));
    // A question is what holds it up, whatever was tried before.
    scene.head(head(Status::Blocked, Some(retry)));
    assert!(scene.sees("works: asks"));
    assert!(!scene.sees("tip: Too many connections to shop"));
    // The end of an answer moves nothing: the row under it is as high.
    let high = |scene: &mut Scene, row| {
        let of = scene
            .feed
            .read_with(&scene.cx, |f, _| f.list().bounds_for_item(row));
        of.unwrap().size.height
    };
    let works = high(&mut scene, 1);
    let mut end = Update {
        items: vec![(1, over(text("a", "Done.")))],
        ..Update::default()
    };
    end.head = Some(Head::default());
    scene.hear(end);
    assert_eq!(high(&mut scene, 2), works);
}

#[gpui::test]
fn the_agent_names_a_failure_but_a_limit_is_a_note(cx: &mut TestAppContext) {
    let fault = |id: &str, text: &str| {
        item(
            id,
            Body::Error(Problem {
                why: Why::Other,
                text: text.into(),
            }),
        )
    };
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![
            said("u1", "first"),
            item("n1", Body::Note(Note::AnswerLimit)),
            said("u2", "second"),
            item("n2", Body::Note(Note::StepLimit)),
        ],
    );
    assert!(scene.sees("note: The answer is cut off: it's longer than the model can give at once"));
    assert!(scene.sees("note: The agent stopped by itself: the turn had too many steps"));
    assert!(!scene.sees("again: Try again"));
    for (n, (words, label)) in [
        ("", "Claude Code: the turn ended with an error"),
        (
            "Stopped. Try again later",
            "Claude Code: the turn ended with an error. Hover to see the details",
        ),
        ("The model refused to answer", "The model refused to answer"),
    ]
    .into_iter()
    .enumerate()
    {
        let start = 4 + 2 * n;
        scene.hear(Update {
            items: vec![
                (start, said(&format!("u{start}"), "ask")),
                (start + 1, fault(&format!("x{start}"), words)),
            ],
            ..Update::default()
        });
        assert!(scene.sees(&format!("fault: {label}")), "{label}");
        if n == 1 {
            assert!(!scene.sees("fault: Stopped. Try again later"));
            scene.point_to("failure-details");
            assert!(scene.sees("tip: Stopped. Try again later"));
        }
        scene.click("again: Try again");
        assert!(matches!(scene.heard.take().as_slice(),
            [FeedEvent::Again {text, ..}] if text=="ask"));
    }
}

#[gpui::test]
fn continue_does_not_repeat_a_follow_up_or_an_answer_in_progress(cx: &mut TestAppContext) {
    let mut follow = said("q2", "check this too");
    let Body::User(message) = &mut follow.body else {
        unreachable!()
    };
    message.mid = true;
    let fault = || {
        Body::Error(Problem {
            why: Why::Other,
            text: "busy".into(),
        })
    };
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![said("q1", "first"), follow, item("x1", fault())],
    );
    scene.click("again: Continue");
    scene.hear(Update {
        items: vec![
            (3, said("q3", "next")),
            (
                4,
                item(
                    "thinking",
                    Body::Thought {
                        text: "checking".into(),
                    },
                ),
            ),
            (5, item("x2", fault())),
        ],
        ..Update::default()
    });
    scene.click("again: Continue");
    assert_eq!(
        scene.heard.take(),
        vec![
            FeedEvent::Again {
                text: "Go on from where you stopped".into(),
                files: vec![],
                instead: None,
            };
            2
        ]
    );
}

#[gpui::test]
fn a_turn_that_broke_off_is_gone_on_with(cx: &mut TestAppContext) {
    let reset = feed::now() + 60_000;
    let fault = |id: &str| {
        let problem = Problem {
            why: Why::Limit { until: Some(reset) },
            text: String::new(),
        };
        item(id, Body::Error(problem))
    };
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![said("u", "go"), fault("x")]);
    let clock = feed::clock(reset);
    let at = jiff::Timestamp::from_millisecond(reset as i64)
        .unwrap()
        .to_zoned_datetime(jiff::tz::TimeZone::system());
    let words = if clock.contains(',') {
        format!(
            "fault: The limit of Claude Code is used up. It resets on {} at {}.",
            feed::lang::day(at.date()),
            at.strftime("%H:%M")
        )
    } else {
        format!("fault: The limit of Claude Code is used up. It resets at {clock}.")
    };
    assert!(scene.sees(&words), "{words}");
    scene.click("again: Try again");
    let again = |instead: Option<&str>, text: &str| FeedEvent::Again {
        instead: instead.map(str::to_owned),
        text: text.into(),
        files: vec![],
    };
    // Its agent cannot go back: the message is sent once more.
    assert_eq!(scene.heard.take(), [again(None, "go")]);
    // After some work it is only told to go on, and only the last one offers it.
    let more = vec![
        (2, said("v", "and this")),
        (3, text("t", "I begin")),
        (4, fault("y")),
    ];
    scene.hear(Update {
        items: more,
        ..Update::default()
    });
    assert!(!scene.sees("again: Try again"));
    scene.click("again: Continue");
    let go_on = again(None, "Go on from where you stopped");
    assert_eq!(scene.heard.take(), [go_on]);
    scene.head(Head {
        status: Status::Working,
        ..Head::default()
    });
    assert!(!scene.sees("again: Continue"));
}

#[gpui::test]
fn changed_files_open_what_was_changed(cx: &mut TestAppContext) {
    let mut items = vec![said("u", "go")];
    for n in 1..7 {
        let path = format!("/w/shop/{n}.rs");
        let mut edit = step(Act::Edit { path: path.clone() }, StepState::Done);
        edit.edits = vec![Edit::of(&path, "a\n", "b\nc\n")];
        items.push(item(&format!("e{n}"), Body::Step(edit)));
    }
    items.push(over(text("a", "Done.")));
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    let chip = |n: usize| format!("changed: /w/shop/{n}.rs +2 −1");
    assert!(scene.sees(&chip(4)) && !scene.sees(&chip(5)));
    scene.click("more-files");
    assert!(scene.sees(&chip(6)));
    let at = scene.cx.debug_bounds(chip(2).leak()).unwrap().center();
    let (right, none) = (gpui::MouseButton::Right, Modifiers::default());
    scene.cx.simulate_mouse_down(at, right, none);
    scene.cx.simulate_mouse_up(at, right, none);
    scene.rest();
    let file = feed::places::Place {
        path: "/w/shop/2.rs".into(),
        ..Default::default()
    };
    assert_eq!(
        scene.heard.take(),
        [FeedEvent::LinkMenu(
            at,
            feed::places::Leads::File(file),
            None
        )]
    );
    scene.click(&chip(2));
    let change = FeedEvent::Change("/w/shop/2.rs".into());
    assert_eq!(scene.heard.take(), [change]);
}

#[gpui::test]
fn the_end_is_followed_until_the_person_goes_away_from_it(cx: &mut TestAppContext) {
    let long = |id: &str| over(text(id, &"Words and words.\n\n".repeat(60)));
    let items = vec![said("u", "go"), long("a"), said("v", "more"), long("b")];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    assert!(!scene.sees("to-end"));
    let wheel = |scene: &mut Scene, by: f32| {
        let position = scene.cx.update(|w, _| w.viewport_size());
        let position = point(position.width / 2., position.height / 2.);
        scene.cx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(by))),
            ..Default::default()
        });
        scene.rest();
    };
    let at = |scene: &Scene| {
        scene.feed.read_with(&scene.cx, |f, _| {
            let top = f.list().logical_scroll_top();
            (top.item_ix, top.offset_in_item)
        })
    };
    let grow = |scene: &mut Scene, place, id: &str| {
        scene.hear(Update {
            items: vec![(place, long(id))],
            ..Update::default()
        });
    };
    let end = at(&scene);
    grow(&mut scene, 4, "c");
    assert!(at(&scene) > end && !scene.sees("to-end"));
    // Far enough from the end it stays where the person is, and offers the way back.
    wheel(&mut scene, 300.);
    let read = at(&scene);
    assert!(scene.sees("to-end"));
    grow(&mut scene, 5, "d");
    assert_eq!(at(&scene), read);
    scene.click("to-end");
    assert!(!scene.sees("to-end") && at(&scene) > read);
    // Near the end it is followed again.
    wheel(&mut scene, 300.);
    wheel(&mut scene, -258.);
    scene
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(130));
    scene.rest();
    assert!(scene.sees("to-end"));
    wheel(&mut scene, -12.);
    scene
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(130));
    scene.rest();
    assert!(!scene.sees("to-end"));
    let near = at(&scene);
    grow(&mut scene, 6, "e");
    assert_eq!(
        at(&scene),
        near,
        "even 30 pixels of upward reading stop following"
    );
    assert!(scene.sees("to-end"));
    scene.click("to-end");
    wheel(&mut scene, 5.);
    wheel(&mut scene, -2.);
    let at_bottom = at(&scene);
    grow(&mut scene, 7, "f");
    assert!(at(&scene) > at_bottom && !scene.sees("to-end"));
    wheel(&mut scene, 3.);
    let just_above = at(&scene);
    grow(&mut scene, 8, "g");
    assert_eq!(at(&scene), just_above);
    assert!(scene.sees("to-end"));
}

#[gpui::test]
fn a_plan_is_read_at_once_and_a_thought_when_it_is_unfolded(cx: &mut TestAppContext) {
    let plan = Act::Plan {
        text: "# First\n\n- look".into(),
    };
    let thought = Body::Thought {
        text: "It may be **the cart**.".into(),
    };
    let compacted = Note::Compacted {
        from: Some(182_000),
        to: Some(21_000),
    };
    let items = vec![
        said("u", "go"),
        item("t", thought),
        item("s", Body::Step(step(run("ls"), StepState::Done))),
        item("p", Body::Step(step(plan, StepState::Done))),
        item("n", Body::Note(compacted)),
    ];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    let rows = |scene: &Scene| scene.feed.read_with(&scene.cx, |f, _| f.rows().len());
    // The thought and command share one header. A plan always stands alone.
    assert_eq!(rows(&scene), 5);
    scene.click("line: 1 command");
    assert_eq!(rows(&scene), 7);
    assert!(scene.sees("note: Context compacted: 182K → 21K"));
    scene.click("line: Thinking");
    assert_eq!(rows(&scene), 8);
    scene.click("line: Plan");
    assert_eq!(rows(&scene), 7);
}

#[gpui::test]
fn long_compaction_notices_wrap_between_short_ones(cx: &mut TestAppContext) {
    let short = Note::Compacted {
        from: None,
        to: None,
    };
    let long = Note::CompactFailed {
        why: "The agent refused this request. ".repeat(12),
    };
    let items = vec![
        item("n1", Body::Note(short.clone())),
        item("n2", Body::Note(long)),
        item("n3", Body::Note(short)),
    ];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    for theme in [Look::light(), Look::dark()] {
        scene.cx.update(|_, cx| theme.install(cx));
        scene.rest();
        let top = |n| {
            scene
                .feed
                .read_with(&scene.cx, |f, _| f.list().bounds_for_item(n).unwrap().top())
        };
        assert!(top(2) - top(1) > top(1) - top(0));
    }
}

#[gpui::test]
fn opening_a_thought_at_the_tail_keeps_the_pointer_on_it(cx: &mut TestAppContext) {
    let items = vec![
        said("u", "go"),
        text("a", &"One paragraph.\n\n".repeat(90)),
        item(
            "t",
            Body::Thought {
                text: "Think.\n\n".repeat(50),
            },
        ),
        text("b", "answer"),
    ];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items.clone());
    let head = Head {
        status: Status::Working,
        ..Head::default()
    };
    scene.head(head.clone());
    let at = |s: &mut Scene| s.cx.debug_bounds("line: Thinking").unwrap().top();
    let before = at(&mut scene);
    assert!(
        scene
            .feed
            .read_with(&scene.cx, |f, _| f.list().is_following_tail())
    );
    scene.click("line: Thinking");
    assert_eq!(at(&mut scene), before);
    assert!(
        !scene
            .feed
            .read_with(&scene.cx, |f, _| f.list().is_following_tail())
    );
    let mut snapshot = items;
    snapshot.push(text("c", &"Next.\n\n".repeat(20)));
    let feed = scene.feed.clone();
    scene
        .cx
        .update(|_, cx| feed.update(cx, |f, cx| f.reconnect(snapshot, &head, cx)));
    scene.rest();
    assert_eq!(at(&mut scene), before);
    scene.click("line: Thinking");
    assert_eq!(at(&mut scene), before);
}

#[gpui::test]
fn markup_of_a_page_is_only_words(cx: &mut TestAppContext) {
    let answer = vec![text("a", "Say <b>bold</b> <script>x()</script> here.")];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), answer);
    let (from, to) = (scene.at(0, 0., 16.), scene.at(0, 700., 16.));
    let (button, none) = (gpui::MouseButton::Left, Modifiers::default());
    scene.cx.simulate_mouse_down(from, button, none);
    scene.cx.simulate_mouse_move(to, button, none);
    scene.cx.simulate_mouse_up(to, button, none);
    scene.rest();
    let copy = match cfg!(target_os = "macos") {
        true => "cmd-c",
        false => "ctrl-c",
    };
    scene.cx.simulate_keystrokes(copy);
    let words = "Say <b>bold</b> <script>x()</script> here.";
    assert_eq!(scene.copied().trim(), words);
}

#[gpui::test]
fn what_is_read_stays_where_it_is(cx: &mut TestAppContext) {
    let long = |id: &str| over(text(id, &"Words and words.\n\n".repeat(60)));
    let edit = |n: usize| {
        item(
            &format!("e{n}"),
            Body::Step(step(run("make"), StepState::Done)),
        )
    };
    let mut items: Vec<Item> = (0..6).map(edit).collect();
    items.insert(0, said("u", "go"));
    items.push(long("a"));
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![]);
    let feed = scene.feed.clone();
    let head = Head::default();
    let at = |scene: &mut Scene, row| {
        let of = scene
            .feed
            .read_with(&scene.cx, |f, _| f.list().bounds_for_item(row));
        of.map(|b| b.top())
    };
    // Earlier items come above without a jump.
    scene.cx.update(|_, cx| {
        feed.update(cx, |feed, cx| {
            *feed = Feed::new(
                Rows::new(8, items, &head),
                head.clone(),
                "/w/shop",
                "Claude",
                cx,
            );
            feed.list().scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            });
            cx.notify();
        })
    });
    scene.rest();
    let (before, rows) = (
        at(&mut scene, 1),
        scene.feed.read_with(&scene.cx, |f, _| f.rows().len()),
    );
    assert!(before.is_some());
    let older: Vec<Item> = (0..4)
        .flat_map(|n| [said(&format!("o{n}"), "x"), long(&format!("q{n}"))])
        .collect();
    scene
        .cx
        .update(|_, cx| feed.update(cx, |feed, cx| feed.older(0, older, cx)));
    scene.rest();
    let more = scene.feed.read_with(&scene.cx, |f, _| f.rows().len()) - rows;
    assert!(more > 100);
    assert_eq!(at(&mut scene, 1 + more), before);
    // What is unfolded grows down from the place that was pressed.
    let place = scene.cx.debug_bounds("worked: Worked for 2m 5s").unwrap();
    scene.click("worked: Worked for 2m 5s");
    assert_eq!(
        scene.cx.debug_bounds("worked: Worked for 2m 5s"),
        Some(place)
    );
}

#[gpui::test]
fn a_subagent_tells_what_it_does_and_unfolds(cx: &mut TestAppContext) {
    let act = Act::Agent {
        about: "Count the totals".into(),
        prompt: "Look at **every** cart".into(),
    };
    let mut kid = Step::new(act);
    let does = |n: usize| Inner {
        id: format!("i{n}"),
        what: InnerWhat::Does(Act::Read {
            path: format!("/w/shop/f{n}.rs"),
        }),
        state: StepState::Done,
    };
    kid.inner = (0..45).map(does).collect();
    kid.inner[43].state = StepState::Failed;
    kid.count = 45;
    let mut row = item("k", Body::Step(kid.clone()));
    row.at = feed::now() - 65_000;
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![said("u", "go"), row.clone()]);
    let job = Job {
        id: "j".into(),
        item: "k".into(),
        agent: true,
        title: "Count the totals".into(),
        now: String::new(),
        since: row.at,
        back: true,
        tokens: None,
        log: None,
    };
    let head = |status, jobs| Head {
        status,
        jobs,
        ..Head::default()
    };
    scene.head(head(Status::Working, vec![job.clone()]));
    for words in ["kid: Subagent", "kid: 45 steps", "news: Read f44.rs"] {
        assert!(scene.sees(words), "{words}");
    }
    assert!(scene.sees("kid: 1m 5s") || scene.sees("kid: 1m 6s"));
    let mut progress = job.clone();
    progress.tokens = Some(137);
    progress.now = "Check tax".into();
    scene.head(head(Status::Working, vec![progress.clone()]));
    assert!(scene.sees("kid: Tokens · 137") && scene.sees("news: Check tax"));
    progress.tokens = Some(12_345);
    scene.head(head(Status::Working, vec![progress]));
    assert!(scene.sees("kid: Tokens · 12K") && !scene.sees("kid: Tokens · 137"));
    // A press on its button stops it and unfolds nothing.
    scene.click("stop-j");
    assert_eq!(scene.heard.take(), [FeedEvent::StopJob("j".into())]);
    assert!(!scene.sees("task-k"));
    // Its task is folded, its last steps are not, and one with a file opens it.
    scene.click("line: Count the totals");
    assert!(scene.sees("task-k") && !scene.sees("asked-k"));
    assert!(scene.sees("usage: Tokens · 12345"));
    assert!(scene.sees("says: The last 40 are shown"));
    let feed = scene.feed.clone();
    feed.update(&mut scene.cx, |feed, cx| feed.to_end(cx));
    scene.rest();
    assert!(scene.sees("inner: Read f44.rs") && !scene.sees("inner: Read f4.rs"));
    assert!(scene.sees("inner-failed"));
    scene.click("inner: Read f44.rs");
    let opened = FeedEvent::Open(feed::places::Place::file("/w/shop/f44.rs".into(), None));
    assert_eq!(scene.heard.take(), [opened]);
    // With an end it has a report, and the row says how the report begins.
    kid.state = StepState::Done;
    kid.out = "## Done\n\nAll of them add up.".into();
    (kid.inner, kid.count) = (vec![does(1)], 1);
    row.end = Some(row.at + 70_000);
    row.body = Body::Step(kid);
    scene.tell(row.clone());
    scene.head(head(Status::Working, vec![]));
    for words in ["news: Done", "kid: 1 step", "kid: 1m 10s"] {
        assert!(scene.sees(words), "{words}");
    }
    assert!(!scene.sees("stop-j") && !scene.sees("says: The last 1 are shown"));
    assert!(!scene.sees("kid: Tokens · 12K") && !scene.sees("usage: Tokens · 12345"));
    scene.click("task-k");
    assert!(scene.sees("asked-k"));
}

#[gpui::test]
fn a_subagent_with_nothing_says_so(cx: &mut TestAppContext) {
    let act = || Act::Agent {
        about: "Look".into(),
        prompt: String::new(),
    };
    let kid = |state| {
        let mut kid = Step::new(act());
        kid.state = state;
        item("k", Body::Step(kid))
    };
    let first = vec![said("u", "go"), kid(StepState::Runs)];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), first);
    let works = Head {
        status: Status::Working,
        ..Head::default()
    };
    scene.head(works);
    scene.click("line: Look");
    assert!(scene.sees("says: Nothing done yet") && !scene.sees("task-k"));
    scene.tell(kid(StepState::Stopped));
    assert!(scene.sees("says: No report") && scene.sees("news: Stopped"));
    scene.tell(kid(StepState::Failed));
    assert!(scene.sees("news: Error"));
}

#[gpui::test]
fn older_turns_keep_independent_clocks_until_their_own_jobs_end(cx: &mut TestAppContext) {
    let now = feed::now();
    let turn = |id: &str, ago: u64, took: u64| {
        let mut user = said(&format!("u{id}"), "serve");
        user.at = now - ago;
        let mut step = step(run(id), StepState::Runs);
        step.back = true;
        let mut started = item(id, Body::Step(step));
        started.at = user.at;
        let mut reply = text(&format!("a{id}"), "Ready");
        (reply.at, reply.over) = (user.at + took, true);
        let job = Job {
            id: id.into(),
            item: id.into(),
            agent: false,
            title: id.into(),
            now: String::new(),
            since: user.at,
            back: true,
            tokens: None,
            log: None,
        };
        (vec![user, started, reply], job)
    };
    let (mut items, first) = turn("shop", 125_000, 3_000);
    let (second_turn, second) = turn("site", 65_000, 7_000);
    items.extend(second_turn);
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    let idle = |jobs| Head {
        jobs,
        ..Default::default()
    };
    scene.head(idle(vec![first, second.clone()]));
    let feed = scene.feed.clone();
    let counter = scene.cx.update(|_, cx| {
        cx.new(|cx| {
            cx.observe(&feed, |n: &mut usize, _, _| *n += 1).detach();
            0
        })
    });
    let count = |s: &Scene| counter.read_with(&s.cx, |n, _| *n);
    let tick = |scene: &mut Scene| {
        let before = count(scene);
        scene
            .cx
            .executor()
            .advance_clock(std::time::Duration::from_secs(1));
        scene.rest();
        count(scene) - before
    };
    let running = |scene: &mut Scene, minutes| {
        (5..=6).any(|s| scene.sees(&format!("worked: Works for {minutes}m {s}s")))
    };
    assert!(running(&mut scene, 2) && running(&mut scene, 1));
    assert_eq!(tick(&mut scene), 1);
    let finish = |pos, id: &str, jobs| Update {
        items: vec![(pos, item(id, Body::Step(step(run(id), StepState::Done))))],
        head: Some(idle(jobs)),
        ..Default::default()
    };
    scene.hear(finish(1, "shop", vec![second]));
    assert!(scene.sees("worked: Worked for 3s") && running(&mut scene, 1));
    assert_eq!(tick(&mut scene), 1);
    scene.hear(finish(4, "site", vec![]));
    assert!(scene.sees("worked: Worked for 3s") && scene.sees("worked: Worked for 7s"));
    assert_eq!(tick(&mut scene), 0);
}

#[gpui::test]
fn a_turn_whose_work_goes_on_keeps_its_clock(cx: &mut TestAppContext) {
    let mut serve = step(run("serve"), StepState::Runs);
    serve.back = true;
    let mut first = said("u", "go");
    first.at = feed::now() - 125_000;
    let mut answer = text("a", "It is up");
    (answer.at, answer.over) = (first.at + 3_000, true);
    let mut done = serve.clone();
    let items = vec![
        first.clone(),
        item("s", Body::Step(serve)),
        answer,
        said("u2", "and more"),
        text("b", "Yes"),
    ];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    assert!(scene.sees("worked: Works for 2m 5s") || scene.sees("worked: Works for 2m 6s"));
    done.state = StepState::Done;
    scene.tell(item("s", Body::Step(done)));
    assert!(scene.sees("worked: Worked for 3s"));
}

impl Scene {
    fn select(&mut self, a: (usize, f32), b: (usize, f32), click_count: usize) -> String {
        let (from, to) = (self.at(a.0, a.1, 16.), self.at(b.0, b.1, 16.));
        let button = gpui::MouseButton::Left;
        let modifiers = Modifiers::default();
        self.cx.simulate_event(gpui::MouseDownEvent {
            button,
            position: from,
            modifiers,
            click_count,
            first_mouse: false,
        });
        self.cx.simulate_mouse_move(to, button, modifiers);
        self.cx.simulate_event(gpui::MouseUpEvent {
            button,
            position: to,
            modifiers,
            click_count,
        });
        self.rest();
        self.cx
            .write_to_clipboard(gpui::ClipboardItem::new_string("cleared".into()));
        self.cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-c"
        } else {
            "ctrl-c"
        });
        self.copied()
    }

    fn copies_at(&mut self, row: usize) -> Vec<String> {
        let at = self.at(row, 10., 16.);
        self.cx
            .simulate_mouse_down(at, gpui::MouseButton::Right, Modifiers::default());
        self.cx
            .simulate_mouse_up(at, gpui::MouseButton::Right, Modifiers::default());
        self.rest();
        self.heard
            .take()
            .into_iter()
            .find_map(|e| match e {
                FeedEvent::Menu(_, copies, _) => {
                    Some(copies.into_iter().map(|(_, text)| text).collect())
                }
                _ => None,
            })
            .expect("a context menu")
    }
}

#[gpui::test]
fn changing_agent_explains_the_two_record_failures(cx: &mut TestAppContext) {
    let notice = |id: &str, missing| {
        item(
            id,
            Body::Note(Note::SessionUnavailable {
                agent: "Codex".into(),
                missing,
            }),
        )
    };
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![text("a", "shop"), notice("b", true), notice("c", false)],
    );
    for look in [Look::light(), Look::dark()] {
        scene.cx.update(|_, cx| {
            look.install(cx);
            cx.refresh_windows();
        });
        scene.rest();
        assert!(scene.sees(
            "note: Codex – Session not found. The transcript is here. Retry to start a new session."
        ));
        assert!(scene.sees("note: Codex – Cannot read the session. The transcript is here. Check access before retrying."));
    }
}

#[gpui::test]
fn selection_from_a_margin_copies_visible_text(cx: &mut TestAppContext) {
    let source = "First **второй**.\n\n[Касса](https://shop.example) 🛍️\n\nThird fourth";
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![text("a", source)]);
    let copied = scene.select((0, -8.), (2, 300.), 1);
    assert_eq!(copied, "First второй.\n\nКасса 🛍️\n\nThird fourth");
    assert_eq!(scene.copies_at(1), [copied, source.to_owned()]);
}

#[gpui::test]
fn selection_by_word_survives_reversing_and_replacing(cx: &mut TestAppContext) {
    let source = "First second\n\n**Второй** 🛍️\n\nThird fourth";
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![text("a", source), text("b", "Another message")],
    );
    let (a, b) = ((0, 10.), (2, 10.));
    for (from, to) in [(a, b), (b, a)] {
        let copied = scene.select(from, to, 2);
        assert_eq!(copied, "First second\n\nВторой 🛍️\n\nThird");
        assert_eq!(scene.copies_at(0), [copied, source.to_owned()]);
        assert_eq!(scene.copies_at(3), ["Another message"]);
    }
    assert_eq!(scene.select(b, (3, 10.), 2), "Third fourth\n\nAnother");
    assert_eq!(scene.copies_at(2), ["Third fourth", source]);
    assert_eq!(scene.copies_at(3), ["Another", "Another message"]);
    assert_eq!(scene.select((3, 10.), (3, 10.), 2), "Another");
    assert_eq!(scene.copies_at(0), [source]);
    assert_eq!(scene.copies_at(3), ["Another", "Another message"]);
}

fn drawing(cx: &mut TestAppContext, source: &str) -> Scene {
    let dir = tempfile::tempdir().unwrap();
    Scene::new(
        cx,
        dir.path(),
        vec![
            said("u", "show"),
            text("a", &format!("~~~visual\n{source}\n~~~")),
        ],
    )
}

#[gpui::test]
fn visual_inputs_tabs_steps_and_drafts_in_both_themes(cx: &mut TestAppContext) {
    let mut scene = drawing(
        cx,
        r#"{
        "inputs":[{"id":"k","value":2,"max":10},{"id":"show","value":false},{"id":"tier","options":["A","B"]}],
        "let":{"total":"=k*3"},
        "body":[{"type":"stats","items":[{"value":"=total","unit":"$","delta":-2,"good":"down"}]},
            {"type":"steps","if":"show","items":[{"title":"Build","text":"**details**","status":"now"}]},
            {"type":"tabs","items":[{"title":"Shop","body":[{"type":"ask","items":["Choose {tier} {total}"]}]},{"title":"Site","body":[{"type":"cards","items":[{"title":"Box","ask":"Box {tier}","pick":true}]}]}]}]
    }"#,
    );
    assert!(scene.sees("stat: $6"));
    scene.click("visual: B");
    scene.click("switch: show");
    scene.click("step: Build");
    assert!(scene.sees("detail: 0"));
    scene.click("slider: k");
    assert!(scene.sees("stat: $15"));
    scene.click("visual: Choose B 15");
    scene.cx.update(|_, cx| Look::dark().install(cx));
    scene.rest();
    scene.click("visual: Site");
    scene.click("visual: Choose");
    scene.click("visual: Shop");
    assert!(scene.sees("visual: Choose B 15") && scene.sees("detail: 0"));
    let heard = scene.heard.borrow();
    assert!(heard.contains(&FeedEvent::Draft("Choose B 15".into())));
    assert!(heard.contains(&FeedEvent::Draft("Box B".into())));
}

#[gpui::test]
fn visual_hover_legend_table_and_copy_have_the_same_points(cx: &mut TestAppContext) {
    let mut scene = drawing(
        cx,
        r#"{"type":"chart","kind":"bar","stack":true,"x":["a","b","c"],"series":[{"name":"shop","values":[7,-2,3]},{"name":"site","values":[4,1,null]}],"lines":[{"at":4,"label":"Goal"}]}"#,
    );
    let at = scene.cx.debug_bounds("plot: 1").unwrap().center();
    scene.cx.simulate_mouse_move(at, None, Modifiers::default());
    scene.rest();
    assert!(scene.sees("tip: b"));
    scene.click("series: shop true");
    scene.click("series: site true");
    assert!(scene.sees("series: shop false") && scene.sees("series: site true"));
    scene.click("visual: Table");
    assert!(scene.sees("cell: 0 7"));
    scene.click("sort: shop");
    scene.click("sort: shop");
    assert!(scene.sees("cell: 0 −2"));
    scene.click("sort: shop");
    assert!(scene.sees("cell: 0 7"));
    scene.click("copy-a-v-10-1-table");
    assert!(scene.copied().contains("| a | 7 | 4 |"));
    scene.click("visual: Chart");
    assert!(scene.sees("series: shop false"));
}
#[gpui::test]
fn visual_fence_grows_and_errors_offer_a_draft(cx: &mut TestAppContext) {
    let mut scene = drawing(cx, "[]");
    scene.click("visual: Ask to fix it");
    assert!(
        scene
            .heard
            .borrow()
            .iter()
            .any(|e| matches!(e,FeedEvent::Draft(s) if s.contains("No blocks")))
    );
    scene.tell(text("a", "~~~visual\n{\"title\":\"Shop\""));
    assert!(scene.sees("visual-pending"));
    scene.tell(text(
        "a",
        "~~~visual\n[{\"type\":\"bad\"},{\"type\":\"ask\",\"items\":[\"Test\"]}]\n~~~",
    ));
    assert!(
        !scene.sees("visual-pending")
            && scene.sees("visual: Ask to fix it")
            && scene.sees("visual: Test")
    );
}

#[gpui::test]
fn visual_gallery_draws_with_a_pointer_in_light_and_dark(cx: &mut TestAppContext) {
    let mut scene = drawing(cx, r#"{"type":"text","text":"**Shop**"}"#);
    for theme in [Look::light(), Look::dark()] {
        scene.cx.update(|_, cx| theme.install(cx));
        for kind in ["line", "area", "bar", "rows", "scatter"] {
            let values = if kind == "scatter" {
                "[[0,1],[3,4]]"
            } else {
                "[1,null,3,7]"
            };
            let block = format!(
                r#"{{"type":"chart","kind":"{kind}","x":[0,1,2,4],"series":[{{"values":{values}}}]}}"#
            );
            scene.tell(text("a", &format!("~~~visual\n{block}\n~~~")));
            assert!(scene.sees("block: chart"));
            scene.click("visual: Table");
            scene.click("visual: Chart");
        }
        let block = r#"[{"type":"columns","items":[{"type":"heat","x":["x"],"y":["y"],"values":[[3]]},{"type":"share","items":[{"label":"Yes","value":3}]}]},
        {"type":"spans","items":[{"from":5,"to":2,"label":"Review"}]},
        {"type":"flow","nodes":[{"id":"a","title":"Shop","text":"hello"},"b","c"],"edges":[["a","b"],["b","c"],["c","a"]]}]"#;
        scene.tell(text("a", &format!("~~~visual\n{block}\n~~~")));
        for kind in ["columns", "heat", "share", "spans", "flow"] {
            assert!(scene.sees(&format!("block: {kind}")))
        }
        let at = scene.cx.debug_bounds("plot: 2").unwrap().center();
        scene.cx.simulate_mouse_move(at, None, Modifiers::default());
        scene.rest();
        assert!(scene.sees("tip: y, x"));
        scene.click("visual: Shop");
        assert!(scene.sees("node: 0"));
        scene.click("visual: Shop");
        assert!(!scene.sees("node: 0"));
    }
}

#[gpui::test]
fn visual_file_links_and_table_order_survive_redraw(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cart.js");
    std::fs::write(&path, "").unwrap();
    let source = r#"~~~visual
[{"type":"text","text":"`cart.js:12`"},{"type":"table","columns":["Name",{"name":"Cost","bar":true}],"rows":[["Shop",null],["Site",4],["Box",8]]}]
~~~"#;
    let mut scene = Scene::new(cx, dir.path(), vec![text("a", source)]);
    scene.press(0, 14., 20.);
    assert_eq!(
        scene.heard.take(),
        [FeedEvent::Open(feed::places::Place::file(
            path.to_string_lossy().into_owned(),
            Some((12, 12))
        ))]
    );
    scene.click("sort: Cost");
    assert!(scene.sees("cell: 0 8") && scene.sees("cell: 2 –"));
    scene.click("sort: Cost");
    assert!(scene.sees("cell: 0 4") && scene.sees("cell: 2 –"));
    scene.click("sort: Name");
    assert!(scene.sees("cell: 0 Box"));
    scene.cx.update(|_, cx| Look::dark().install(cx));
    scene.rest();
    assert!(scene.sees("cell: 0 Box"));
}

#[gpui::test]
fn changing_fonts_remeasures_code_already_open(cx: &mut TestAppContext) {
    use feed::look::{MONO, SANS, code_size, font_revision, use_fonts};
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![text("a", "```rs\nlet a = 1;\nlet b = 2;\n```")],
    );
    let high = |s: &Scene| {
        s.feed.read_with(&s.cx, |f, _| {
            f.list().bounds_for_item(0).unwrap().size.height
        })
    };
    let before = high(&scene);
    let revision = font_revision();
    use_fonts(SANS.into(), MONO.into(), 14.);
    assert_eq!(font_revision(), revision);
    for size in [24., 8.] {
        use_fonts(SANS.into(), MONO.into(), size);
        scene.cx.update(|_, cx| {
            Look::of(cx).install(cx);
            cx.refresh_windows();
        });
        scene.rest();
        if size > 14. {
            assert!(high(&scene) > before);
        } else {
            assert_eq!(code_size(), 11.);
            assert!(high(&scene) < before);
        }
    }
    use_fonts(SANS.into(), MONO.into(), 14.);
}

#[gpui::test]
fn a_reader_of_a_growing_turn_keeps_the_same_part_under_the_pointer(cx: &mut TestAppContext) {
    let part = |i: usize| text(&format!("t{i}"), &format!("Part {i}."));
    let mut scene = Scene::new(cx, Path::new("/w/shop"), (0..40).map(part).collect());
    let append = |s: &mut Scene, range: std::ops::Range<usize>| {
        s.hear(Update {
            head: Some(Head {
                status: Status::Working,
                ..Default::default()
            }),
            items: range.map(|i| (i, part(i))).collect(),
            ..Default::default()
        })
    };
    let first = |s: &Scene| s.feed.read_with(&s.cx, |f, _| f.rows().get(1).place);
    append(&mut scene, 40..80);
    assert_eq!(first(&scene), 1);
    append(&mut scene, 80..81);
    assert_eq!(first(&scene), 1);
    scene.cx.simulate_event(gpui::ScrollEvent {
        position: point(px(300.), px(270.)),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(266.))),
        ..Default::default()
    });
    scene.rest();
    let top = |s: &Scene| {
        s.feed.read_with(&s.cx, |f, _| {
            let at = f.list().logical_scroll_top();
            (f.rows().get(at.item_ix).place, at.offset_in_item)
        })
    };
    let was = top(&scene);
    assert!(scene.sees("to-end"));
    append(&mut scene, 81..175);
    assert_eq!(first(&scene), 1);
    assert_eq!(top(&scene), was);
    scene.click("to-end");
    append(&mut scene, 175..176);
    assert_eq!(first(&scene), 1);
}

#[gpui::test]
fn every_step_of_an_expanded_group_is_reachable_by_wheel(cx: &mut TestAppContext) {
    let mut items: Vec<_> = (0..125)
        .map(|i| {
            item(
                &format!("s{i}"),
                Body::Step(step(run(&format!("test {i}")), StepState::Done)),
            )
        })
        .collect();
    items.push(over(text("a", "Done")));
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    scene.click("worked: Worked for 2m 5s");
    scene.click("line: 125 commands");
    for _ in 0..20 {
        if scene.sees("line: test 124") {
            break;
        }
        scene.cx.simulate_event(gpui::ScrollEvent {
            position: point(px(300.), px(270.)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-300.))),
            ..Default::default()
        });
        scene.rest();
    }
    assert!(scene.sees("line: test 124"));
    for _ in 0..20 {
        if scene.sees("line: test 0") {
            break;
        }
        scene.cx.simulate_event(gpui::ScrollEvent {
            position: point(px(300.), px(270.)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(300.))),
            ..Default::default()
        });
        scene.rest();
    }
    assert!(scene.sees("line: test 0"));
    assert!(!scene.sees("show-earlier-parts"));
}

#[gpui::test]
fn older_parts_keep_the_paragraph_and_its_pixel_offset(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![]);
    let part = |n: usize| text(&n.to_string(), &format!("Part {n}"));
    let feed = scene.feed.clone();
    scene.cx.update(|_, cx| {
        feed.update(cx, |v, cx| {
            *v = Feed::new(
                Rows::new(72, (72..148).map(part).collect(), &Head::default()),
                Head::default(),
                "/w/shop",
                "Claude",
                cx,
            );
            v.list().scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            });
            cx.notify();
        })
    });
    scene.rest();
    assert!(!scene.sees("show-earlier-parts"));
    scene.cx.update(|_, cx| {
        feed.update(cx, |v, cx| {
            v.list().scroll_to(gpui::ListOffset {
                item_ix: 6,
                offset_in_item: px(5.),
            });
            cx.notify();
        })
    });
    scene.rest();
    let top = |scene: &Scene| {
        scene.feed.read_with(&scene.cx, |v, _| {
            let at = v.list().logical_scroll_top();
            (v.rows().get(at.item_ix).place, at.offset_in_item)
        })
    };
    let was = top(&scene);
    assert_eq!(was, (78, px(5.)));
    let older = std::iter::once(said("question", "Shop"))
        .chain((1..72).map(part))
        .collect();
    scene
        .cx
        .update(|_, cx| feed.update(cx, |v, cx| v.older(0, older, cx)));
    scene.rest();
    assert_eq!(top(&scene), was);
}

#[gpui::test]
fn fresh_paragraphs_keep_their_height_and_do_not_restart_with_each_word(cx: &mut TestAppContext) {
    for still in [false, true] {
        let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![text("a", "One.")]);
        scene.cx.update(|_, cx| cx.set_reduce_motion(still));
        assert!(!scene.sees("arriving-0"));
        let add = |scene: &mut Scene, more: &str| {
            scene.hear(Update {
                grown: vec![Grown {
                    place: 0,
                    more: more.into(),
                }],
                ..Default::default()
            })
        };
        add(&mut scene, "\n\n## Two\n\nThree.");
        assert!(!scene.sees("arriving-0"));
        assert_eq!(scene.sees("arriving-1"), !still);
        assert_eq!(scene.sees("arriving-2"), !still);
        let y = scene.at(2, 0., 0.).y;
        scene
            .cx
            .executor()
            .advance_clock(std::time::Duration::from_millis(300));
        add(&mut scene, " More.");
        assert_eq!(scene.sees("arriving-2"), !still);
        scene
            .cx
            .executor()
            .advance_clock(std::time::Duration::from_millis(121));
        scene.hear(Update {
            items: vec![(0, over(text("a", "One.\n\n## Two\n\nThree. More.")))],
            ..Default::default()
        });
        assert!(!scene.sees("arriving-2"));
        assert_eq!(scene.at(2, 0., 0.).y, y);
    }
}

#[gpui::test]
fn only_live_additions_fade_and_revisiting_a_thread_settles_them(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![said("a", "hello")]);
    scene.cx.update(|_, cx| cx.set_reduce_motion(false));
    scene.tell(text("b", "The answer."));
    assert!(scene.sees("arriving-1"));
    let feed = scene.feed.clone();
    scene
        .cx
        .update(|_, cx| feed.update(cx, |f, cx| f.to_end(cx)));
    scene.rest();
    assert!(!scene.sees("arriving-1"));
    scene.cx.update(|_, cx| {
        feed.update(cx, |f, cx| {
            f.reconnect(
                vec![said("a", "hello"), text("b", "The answer.\n\nOffline.")],
                &Head::default(),
                cx,
            )
        })
    });
    scene.rest();
    assert!(!scene.sees("arriving-2"));
    assert!(scene.at(2, 0., 0.).y > scene.at(1, 0., 0.).y);
}

#[gpui::test]
fn a_completed_plan_can_be_read_without_approving_it(cx: &mut TestAppContext) {
    let plan = step(
        Act::Plan {
            text: "# Shop\n\n1. Read the cart\n2. Check the prices".into(),
        },
        StepState::Done,
    );
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![
            said("u", "plan"),
            item("s", Body::Step(plan)),
            over(text("a", "What next?")),
        ],
    );
    scene.click("worked: Worked for 2m 5s");
    assert!(scene.sees("line: Plan"));
    assert!(scene.sees("plan-detail"));
    scene.click("line: Plan");
    assert!(!scene.sees("plan-detail"));
    scene.click("line: Plan");
    assert!(scene.sees("plan-detail"));
}

#[gpui::test]
fn a_step_that_read_a_file_can_offer_its_menu_before_a_left_click(cx: &mut TestAppContext) {
    use feed::places::{Leads, Place};
    let path = "/w/shop/site.html".to_owned();
    let mut step = Step::new(Act::Read {
        path: "site.html".to_owned(),
    });
    step.state = StepState::Done;
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![item("a", Body::Step(step))]);
    let at = scene.at(0, 12., 16.);
    let (right, none) = (gpui::MouseButton::Right, Modifiers::default());
    scene.cx.simulate_mouse_down(at, right, none);
    scene.cx.simulate_mouse_up(at, right, none);
    scene.rest();
    let file = Leads::File(Place {
        path: path.clone(),
        ..Place::default()
    });
    assert_eq!(scene.heard.take(), [FeedEvent::LinkMenu(at, file, None)]);
    scene.press(0, 12., 16.);
    assert_eq!(
        scene.heard.take(),
        [FeedEvent::Open(feed::places::Place::file(path, None))]
    );
}

#[gpui::test]
fn editor_links_sources_and_outside_links_follow_their_own_routes(cx: &mut TestAppContext) {
    let links = [
        "[Source](cursor://file/w/shop/cart.js:3:10)",
        "[Source](idea://open?file=/w/shop/cart.js&line=5)",
        "[Source](file:///w/shop/two%20words.html#L8-L10)",
        ":codex-file-citation{path=\"/w/shop/cart.js\" line=\"3\"}",
        "[Mail](mailto:shop@example.org)",
        "[Site](localhost:3123/shop)",
        "[Blocked](data:abc)",
        "[Blocked](javascript:alert)",
    ];
    let items = links
        .iter()
        .enumerate()
        .map(|(i, link)| text(&i.to_string(), link))
        .collect();
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    for row in 0..links.len() {
        scene.press(row, 12., 16.);
    }
    let source = |line| FeedEvent::Open(feed::places::Place::file("/w/shop/cart.js".into(), line));
    assert_eq!(
        scene.heard.take(),
        [
            source(Some((3, 3))),
            source(Some((5, 5))),
            FeedEvent::Open(feed::places::Place::file(
                "/w/shop/two words.html".into(),
                Some((8, 10))
            )),
            source(None),
            FeedEvent::Link("mailto:shop@example.org".into()),
            FeedEvent::Link("http://localhost:3123/shop".into()),
        ]
    );
}

#[gpui::test]
fn the_table_in_a_reply_shares_columns_opens_its_link_and_copies_just_its_source(
    cx: &mut TestAppContext,
) {
    let source = "| Place | Description | Price |\n|:--|:--:|--:|\n| [Shop](https://shop.example) | **An order with several separate words** | 7 |\n| Site | `a|b` and c \\| d | 25 |";
    let answer = text("a", &format!("Here\n\n{source}\n\nNext"));
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![text("first", "Before"), answer],
    );
    let bounds = |s: &mut Scene, row: usize, col: usize| {
        s.cx.debug_bounds(format!("cell-a-6-{row}-{col}").leak())
            .unwrap()
    };
    for column in 0..3 {
        let header = bounds(&mut scene, 0, column);
        let last = bounds(&mut scene, 2, column);
        assert_eq!((header.left(), header.right()), (last.left(), last.right()));
    }
    let a = bounds(&mut scene, 1, 0);
    let b = bounds(&mut scene, 1, 1);
    let c = bounds(&mut scene, 1, 2);
    assert!(b.size.width > a.size.width && a.size.width > c.size.width);
    scene
        .cx
        .simulate_click(a.origin + point(px(24.), px(16.)), Modifiers::default());
    scene.rest();
    assert_eq!(
        scene.heard.take(),
        [FeedEvent::Link("https://shop.example".into())]
    );
    let price = scene.cx.debug_bounds("content-a-6-0-2").unwrap();
    let button = scene.cx.debug_bounds("copy-a-table-6").unwrap();
    assert!(price.right() < button.left());
    scene.click("copy-a-table-6");
    assert_eq!(scene.copied(), source);
    assert!(scene.sees("copied-a-table-6"));
}

#[gpui::test]
fn the_first_row_reflows_when_a_late_cell_changes_its_share(cx: &mut TestAppContext) {
    let header = "Name | Item\n---|---";
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![text("a", header)]);
    let width = |s: &mut Scene| s.cx.debug_bounds("cell-a-0-0-0").unwrap().size.width;
    let initial = width(&mut scene);
    scene.click("copy-a-table-0");
    assert_eq!(scene.copied(), header);
    let more = "\nShop | A description that was still coming in";
    scene.hear(Update {
        grown: vec![Grown {
            place: 0,
            more: more.into(),
        }],
        ..Update::default()
    });
    assert!(width(&mut scene) < initial / 2.);
    assert_eq!(
        width(&mut scene),
        scene.cx.debug_bounds("cell-a-0-1-0").unwrap().size.width
    );
    scene.click("copied-a-table-0");
    assert_eq!(scene.copied(), format!("{header}{more}"));
}

#[gpui::test]
fn a_picture_in_a_table_opens_from_its_own_cell(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let picture = image::RgbaImage::from_pixel(400, 800, image::Rgba([90, 90, 200, 255]));
    picture.save(folder.path().join("shop.png")).unwrap();
    let answer = text("a", "Item | Picture\n---|---\nBox | ![cart](shop.png)");
    let mut scene = Scene::new(cx, folder.path(), vec![answer]);
    let shot = scene.cx.debug_bounds("shot-0").unwrap();
    let cell = scene.cx.debug_bounds("cell-a-0-1-1").unwrap();
    assert!(cell.contains(&shot.center()));
    assert_eq!(shot.size.height, px(220.));
    scene.click("shot-0");
    assert!(scene.feed.read_with(&scene.cx, |f, _| {
        f.enlarged().unwrap().0.ends_with("shop.png")
    }));
    scene.cx.simulate_keystrokes("escape");
    scene.rest();
    assert!(
        scene
            .feed
            .read_with(&scene.cx, |f, _| f.enlarged().is_none())
    );
}

#[gpui::test]
fn code_copies_every_piece_without_the_fences_and_raw_html_stays_text(cx: &mut TestAppContext) {
    let html = "<em>Shop</em>";
    let lines = "let total = order.total();\n".repeat(17);
    let source = format!("{html}\n\n```rust\n{lines}```\n\nDone");
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![text("a", &source)]);
    let copied = scene.select((0, -8.), (0, 360.), 1);
    assert_eq!(copied, html);
    scene.click(&format!("copy-a-code-{}", html.len() + 10));
    assert_eq!(scene.copied(), lines.trim_end());
}

#[gpui::test]
fn a_picture_waiting_for_the_agent_keeps_its_version_between_frames(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tea cup.png");
    let write = |width| image::RgbImage::new(width, 70).save(&path).unwrap();
    let mut scene = Scene::new(cx, dir.path(), vec![]);
    let queued = |id: &str| Head {
        queue: vec![Message {
            id: id.into(),
            now: true,
            files: vec![path.display().to_string()],
            ..Message::default()
        }],
        ..Head::default()
    };
    write(120);
    scene.head(queued("first"));
    let width = |s: &mut Scene| s.cx.debug_bounds("shot-0").unwrap().size.width;
    assert_eq!(width(&mut scene), px(120.));
    write(240);
    // Even two real frames separated by more than a millisecond.
    std::thread::sleep(std::time::Duration::from_millis(3));
    scene.head(queued("first"));
    assert_eq!(width(&mut scene), px(120.));
    scene.click("shot-0");
    assert_eq!(
        scene.cx.debug_bounds("large-picture").unwrap().size.width,
        px(120.)
    );
    scene.cx.simulate_keystrokes("escape");
    scene.head(queued("second"));
    assert_eq!(width(&mut scene), px(240.));
}

#[gpui::test]
fn a_missing_picture_appears_after_five_seconds_and_zooms_its_own_version(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut scene = Scene::new(cx, dir.path(), vec![text("a", "![Box](shop.png)")]);
    let missing = "missing-picture: shop.png";
    assert!(scene.sees(missing));
    let write = |width: u32| {
        let picture = image::RgbaImage::from_pixel(width, 70, image::Rgba([90, 90, 190, 255]));
        picture.save(dir.path().join("shop.png")).unwrap();
    };
    write(120);
    scene
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(4999));
    scene.rest();
    assert!(scene.sees(missing) && !scene.sees("shot-0"));
    scene
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(1));
    scene.rest();
    assert_eq!(
        scene.cx.debug_bounds("shot-0").unwrap().size.width,
        px(120.)
    );
    write(240);
    scene.click("shot-0");
    assert_eq!(
        scene.cx.debug_bounds("large-picture").unwrap().size.width,
        px(120.)
    );
    scene.cx.simulate_keystrokes("escape");
    scene.rest();
    let mut newer = text("b", "![Another](shop.png)");
    newer.at += 1;
    scene.hear(Update {
        cut: Some(0),
        items: vec![(0, newer)],
        ..Update::default()
    });
    assert_eq!(
        scene.cx.debug_bounds("shot-0").unwrap().size.width,
        px(240.)
    );
    scene.click("shot-0");
    assert_eq!(
        scene.cx.debug_bounds("large-picture").unwrap().size.width,
        px(240.)
    );
}

#[gpui::test]
fn pictures_share_a_wide_row_and_wrap_at_a_narrow_one(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let picture = image::RgbaImage::from_pixel(600, 150, image::Rgba([90, 90, 190, 255]));
    picture.save(dir.path().join("shop.png")).unwrap();
    let row = "![a](shop.png) ![b](shop.png) ![c](shop.png)";
    let mut scene = Scene::new(cx, dir.path(), vec![text("a", row)]);
    let ys = |s: &mut Scene| {
        ["shot-0", "shot-1", "shot-2"].map(|name| s.cx.debug_bounds(name).unwrap().top())
    };
    let [a, b, c] = ys(&mut scene);
    assert_eq!((a, b), (b, c));
    scene.cx.simulate_resize(gpui::size(px(456.), px(600.)));
    scene.rest();
    let [a, b, c] = ys(&mut scene);
    assert!(a == b && b < c, "{a:?} {b:?} {c:?}");
    scene.click("shot-2");
    assert!(scene.sees("picture: 3 of 3"));
    scene.cx.simulate_keystrokes("escape");
    scene.rest();

    let drawing = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect width="100" height="50" fill="#2277dd"/></svg>"##;
    std::fs::write(dir.path().join("parcel.svg"), drawing).unwrap();
    let svg = text("b", "<img src='parcel.svg' width='75'>");
    scene.hear(Update {
        cut: Some(0),
        items: vec![(0, svg)],
        ..Update::default()
    });
    assert_eq!(scene.cx.debug_bounds("shot-0").unwrap().size.width, px(75.));
    scene.click("shot-0");
    assert_eq!(
        scene.cx.debug_bounds("large-picture").unwrap().size.width,
        px(100.)
    );
    // Since Kit 0.19 a small diagram opens at its own size too.
    scene.click("large-picture");
    assert_eq!(
        scene.cx.debug_bounds("large-picture").unwrap().size.width,
        px(200.)
    );
    scene.click("picture-fit");
    assert_eq!(
        scene.cx.debug_bounds("large-picture").unwrap().size.width,
        px(100.)
    );
}

#[path = "window/actions.rs"]
mod actions;
#[path = "window/answers.rs"]
mod answers;
#[path = "window/literal.rs"]
mod literal;
#[path = "window/margin.rs"]
mod margin;
#[path = "window/math.rs"]
mod math;
#[path = "window/references.rs"]
mod references;
#[path = "window/retained.rs"]
mod retained;
#[path = "window/unread.rs"]
mod unread;

#[gpui::test]
fn moving_over_a_plot_keeps_the_earlier_paragraphs(cx: &mut TestAppContext) {
    let source = r#"{"type":"chart","kind":"bar","x":["a","b","c","d","e"],"series":[{"name":"shop","values":[7,2,3,5,1]}]}"#;
    let before = "Orders in the last week.\n\n".repeat(7);
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![
            said("u", "Orders"),
            text("a", &format!("{before}~~~visual\n{source}\n~~~")),
        ],
    );
    let bounds = scene.cx.debug_bounds("plot: 1").unwrap();
    let mut at = bounds.center();
    let none = Modifiers::default();
    let builds = |s: &Scene| s.feed.read_with(&s.cx, |f, _| f.rows_drawn());
    let mut frames = vec![];
    for x in [0.1, 0.3, 0.5, 0.7, 0.9] {
        at.x = bounds.left() + bounds.size.width * x;
        let old = builds(&scene);
        scene.cx.simulate_mouse_move(at, None, none);
        scene.cx.run_until_parked();
        frames.push(builds(&scene) - old);
    }
    assert!(scene.sees("tip: e"), "{frames:?}");
    assert!(
        frames[0] >= 6 && frames[1..].iter().all(|n| (1..=3).contains(n)),
        "{frames:?}"
    );
}

#[gpui::test]
fn dragging_a_slider_only_rebuilds_its_drawing(cx: &mut TestAppContext) {
    let source = r#"{"inputs":[{"id":"k","value":2,"max":10}],"body":[{"type":"stats","items":[{"value":"=k*3","unit":"$"}]}]}"#;
    let before = "Orders in the last week.\n\n".repeat(7);
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![
            said("u", "Orders"),
            text("a", &format!("{before}~~~visual\n{source}\n~~~")),
        ],
    );
    let bounds = scene.cx.debug_bounds("slider: k").unwrap();
    let at = |v: f32| gpui::point(bounds.left() + bounds.size.width * v, bounds.center().y);
    let (left, none) = (gpui::MouseButton::Left, Modifiers::default());
    let builds = |s: &Scene| s.feed.read_with(&s.cx, |f, _| f.rows_drawn());
    let mut frames = vec![];
    scene.cx.simulate_mouse_down(at(0.2), left, none);
    scene.cx.simulate_mouse_move(at(0.23), left, none);
    scene.cx.run_until_parked();
    for (v, value) in [
        (0.3, "stat: $9"),
        (0.4, "stat: $12"),
        (0.5, "stat: $15"),
        (0.6, "stat: $18"),
        (0.7, "stat: $21"),
        (0.8, "stat: $24"),
    ] {
        let start = builds(&scene);
        scene.cx.simulate_mouse_move(at(v), left, none);
        scene.cx.run_until_parked();
        frames.push(builds(&scene) - start);
        assert!(scene.sees(value), "{v} {frames:?}");
    }
    scene.cx.simulate_mouse_move(at(1.05), left, none);
    scene.cx.simulate_mouse_up(at(1.05), left, none);
    scene.cx.simulate_mouse_move(at(0.1), None, none);
    scene.rest();
    assert!(scene.sees("stat: $30"));
    scene.cx.simulate_keystrokes("left");
    scene.rest();
    assert!(scene.sees("stat: $27"));
    assert!(
        frames[1..].iter().all(|n| (1..=4).contains(n)),
        "{frames:?}"
    );
}

#[gpui::test]
fn the_switch_reports_its_state_and_reverses_without_jumping(cx: &mut TestAppContext) {
    let mut scene = drawing(
        cx,
        r#"{"inputs":[{"id":"on","label":"Tax","value":false}],"body":[{"type":"text","if":"on","text":"Included"}]}"#,
    );
    let handle = scene.cx.update(|w, _| w.window_handle());
    assert!(scene.cx.test_window(handle).simulate_accessibility(true));
    let state = |s: &mut Scene| {
        let data = s.cx.update(|w, cx| {
            w.draw(cx).clear(cx);
            w.debug_a11y_tree_json().unwrap()
        });
        let tree: serde_json::Value = serde_json::from_str(&data).unwrap();
        let node = tree["nodes"]
            .as_object()
            .unwrap()
            .values()
            .find(|n| n["aria"]["role"] == "Switch" && n["aria"]["label"] == "Tax")
            .unwrap();
        let id = node["accesskit_id"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap();
        (id, node["aria"]["toggled"].as_str().unwrap().to_string())
    };
    let position = |s: &mut Scene, ms: u64| {
        s.cx.executor()
            .advance_clock(std::time::Duration::from_millis(ms));
        s.cx.update(|w, cx| {
            w.simulate_next_frame(cx);
        });
        s.rest();
        s.cx.debug_bounds("switch dot: Tax").unwrap().left()
    };
    scene.cx.update(|_, cx| cx.set_reduce_motion(false));
    let left = position(&mut scene, 0);
    assert_eq!(state(&mut scene).1, "False");
    scene.click("switch: Tax");
    assert_eq!(state(&mut scene).1, "True");
    let middle = position(&mut scene, 64);
    assert!(middle > left && middle < left + px(14.));
    scene.cx.simulate_keystrokes("space");
    assert_eq!(state(&mut scene).1, "False");
    assert_eq!(position(&mut scene, 0), middle);
    assert_eq!(position(&mut scene, 210), left);
    let id = state(&mut scene).0;
    scene.cx.test_window(handle).simulate_accessible_click(id);
    assert_eq!(position(&mut scene, 210), left + px(14.));
    scene.cx.update(|_, cx| cx.set_reduce_motion(true));
    scene.click("switch: Tax");
    assert_eq!(position(&mut scene, 0), left);
    assert_eq!(state(&mut scene).1, "False");
}

#[gpui::test]
fn visual_names_wait_for_the_whole_title_and_errors_suggest_a_repair(cx: &mut TestAppContext) {
    let mut scene = drawing(cx, r#"{"type":"ask","items":["Yes"]}"#);
    scene.click("visual: Yes");
    for (fence, indent) in [("~~~", ""), ("```", "    "), ("~~~~", "          ")] {
        let start = format!("{indent}{fence}visual\n{indent}");
        scene.tell(text("a", &format!("{start}{{\"title\":\"Shop")));
        let waiting = scene.cx.debug_bounds("pending: Drawing…").unwrap();
        assert!(waiting.size.height > px(0.));
        assert_eq!(
            scene.cx.debug_bounds("visual-pending").unwrap().size.height,
            px(120.)
        );
        scene.tell(text(
            "a",
            &format!("{start}{{\"title\":\"Shop \\\"A\\\"\", "),
        ));
        assert!(scene.sees("pending: Drawing: Shop \"A\""));
        let source = format!("{start}[]\n{indent}{fence}");
        scene.tell(text("a", &source));
        let button = format!("copy-a-code-{}", start.len() - indent.len()).leak();
        let copy = scene
            .cx
            .debug_bounds(button)
            .unwrap_or_else(|| panic!("missing button for {source}"));
        let problem = scene
            .cx
            .debug_bounds("fault: Couldn't draw it: No blocks in body")
            .unwrap();
        assert!(problem.top() > copy.bottom());
        scene.click(button);
        assert_eq!(scene.copied().trim(), "[]");

        scene.click("visual: Ask to fix it");
        assert_eq!(
            scene.heard.take().last(),
            Some(&FeedEvent::Draft(
                "The visual block couldn't be drawn: No blocks in body. Fix it.".to_owned()
            ))
        );
        scene.tell(text(
            "a",
            &format!("{start}[{{\"type\":\"ask\",\"items\":[\"Go\"]}}]\n{indent}{fence}"),
        ));
        scene.click("visual: Go");
        assert_eq!(scene.heard.take(), [FeedEvent::Draft("Go".into())]);
    }
}

#[gpui::test]
fn visual_titles_conditions_and_delta_units_follow_the_controls(cx: &mut TestAppContext) {
    let mut scene = drawing(
        cx,
        r#"{
        "title":"Orders {n}",
        "inputs":[{"id":"n","max":10,"value":2},{"id":"show","value":false}],
        "body":[
            {"type":"stats","title":"Now {n}","items":[
                {"label":"Cost","unit":"$","value":"=n*6","delta":"=n-3","delta_unit":"%","good":"down"},
                {"label":"Other","value":6,"delta":0}]},
            {"type":"chart","kind":"line","title":"Plan {n}","unit":"kg","x":[0,1],"series":[{"values":[0,"=n"]}]},
            {"type":"ask","if":"=show","items":["Buy {n}"]},
            {"type":"ask","if":"!show","items":["Skip {n}"]}
        ]
    }"#,
    );
    for id in [
        "drawing: Orders 2",
        "heading: Now 2",
        "caption: Plan 2, kg",
        "stat: $12",
        "delta: ↓ 1 %",
        "visual: Skip 2",
    ] {
        assert!(scene.sees(id), "{id}");
    }
    assert!(
        !scene.sees("visual: Buy 2") && !scene.sees("delta: ↑ 0") && !scene.sees("heading: Plan 2")
    );
    scene.click("slider: n");
    scene.click("switch: show");
    for id in [
        "drawing: Orders 5",
        "heading: Now 5",
        "caption: Plan 5, kg",
        "stat: $30",
        "delta: ↑ 2 %",
        "visual: Buy 5",
    ] {
        assert!(scene.sees(id), "{id}");
    }
    assert!(!scene.sees("visual: Skip 5"));
    scene.click("visual: Buy 5");
    assert_eq!(scene.heard.take(), [FeedEvent::Draft("Buy 5".into())]);
}

#[gpui::test]
fn visual_choices_outlive_the_row_and_an_unfold_keeps_its_place(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut items = (0..220)
        .map(|i| text(&format!("n{i}"), "Previous answer"))
        .collect::<Vec<_>>();
    let data = serde_json::json!({
        "title":"Orders {n}",
        "inputs":[{"id":"n","max":10,"value":2}],
        "body":[
            {"type":"steps","items":[{"title":"Build","text":"**details**","status":"now"}]},
            {"type":"tabs","items":[
                {"title":"Shop","body":[{"type":"ask","items":["Choose"]}]},
                {"title":"Site","body":[{"type":"chart","kind":"line","x":(1..=15).collect::<Vec<_>>(),
                "series":[{"name":"Price","values":"=x+n"},{"name":"Cost","values":"=x"}]}]}
            ]}
        ]
    });
    items.push(text("a", &format!("~~~visual\n{data}\n~~~")));
    let mut s = Scene::new(cx, dir.path(), items);
    assert!(s.feed.read_with(&s.cx, |f, _| f.list().is_following_tail()));
    let at = s.cx.debug_bounds("step: Build").unwrap();
    s.click("step: Build");
    assert!(s.sees("detail: 0"));
    assert_eq!(s.cx.debug_bounds("step: Build"), Some(at));
    assert!(!s.feed.read_with(&s.cx, |f, _| f.list().is_following_tail()));
    s.click("slider: n");
    s.click("visual: Site");
    // Make room for the expanded chart before pressing its header.
    let to_end = |s: &mut Scene| {
        s.feed.update(&mut s.cx, |f, cx| f.to_end(cx));
        s.rest();
    };
    to_end(&mut s);
    s.click("series: Cost true");
    let at = s.cx.debug_bounds("visual: Table").unwrap();
    s.click("visual: Table");
    assert_eq!(s.cx.debug_bounds("visual: Chart"), Some(at));
    s.click("sort: Price");
    to_end(&mut s);
    s.click("visual: Show all: 15");
    to_end(&mut s);
    assert!(s.sees("cell: 14 6"));
    s.feed.update(&mut s.cx, |f, cx| f.first(cx));
    s.rest();
    assert!(!s.sees("detail: 0") && !s.sees("visual: Chart"));
    to_end(&mut s);
    for id in [
        "drawing: Orders 5",
        "detail: 0",
        "cell: 0 20",
        "cell: 14 6",
        "visual: Collapse",
    ] {
        assert!(s.sees(id), "{id}");
    }
    s.click("visual: Chart");
    assert!(s.sees("series: Cost false"));
    s.click("visual: Shop");
    s.click("visual: Site");
    assert!(s.sees("series: Cost false"));
}

#[gpui::test]
fn visual_axes_ticks_and_hover_cards_fit_at_both_ends(cx: &mut TestAppContext) {
    let mut scene = drawing(
        cx,
        r#"{"type":"chart","kind":"bar","x":["A","B","C","D"],"xname":"Day","yname":"Orders","height":99,"stack":true,"series":[{"values":[-3,1,2,7]},{"name":"Site","values":[-2,2,3,1]}],"lines":[{"at":10,"label":"Goal"}]}"#,
    );
    let bounds = scene.cx.debug_bounds("plot: 1").unwrap();
    assert_eq!(bounds.size.height, px(120.));
    let mark = scene.cx.debug_bounds("tick: Goal 10").unwrap();
    assert!(mark.top() >= bounds.top() && mark.bottom() < bounds.center().y);
    for (f, letter, total) in [(0.01, "A", "−5"), (0.99, "D", "8")] {
        let at = gpui::point(bounds.left() + bounds.size.width * f, bounds.center().y);
        scene.cx.simulate_mouse_move(at, None, Modifiers::default());
        scene.rest();
        let card = scene
            .cx
            .debug_bounds(format!("tip: Day {letter}").leak())
            .unwrap();
        assert!(if f < 0.5 {
            card.left() > at.x
        } else {
            card.right() < at.x
        });
        assert!(scene.sees(&format!("tip row: {total}  Total")));
    }
    scene.click("copy-a-v-10-1-table");
    let table = scene.copied();
    assert!(
        table.contains("| Day | Orders | Site |") && table.contains("| D | 7 | 1 |"),
        "{table}"
    );
    let labels = (0..60).map(|i| format!("day {i}")).collect::<Vec<_>>();
    let data =
        serde_json::json!({"type":"chart","height":600,"x":labels,"series":[{"values":"=i"}]});
    scene.tell(text("a", &format!("~~~visual\n{data}\n~~~")));
    let plot = scene.cx.debug_bounds("plot: 1").unwrap();
    assert_eq!(plot.size.height, px(360.));
    let mut ticks = vec![];
    for label in labels {
        if let Some(b) = scene.cx.debug_bounds(format!("tick: {label}").leak()) {
            ticks.push(b);
        }
    }
    assert!(scene.sees("tick: day 0") && (2..60).contains(&ticks.len()));
    assert!(
        ticks
            .windows(2)
            .all(|pair| pair[0].right() <= pair[1].left())
    );
    assert!(ticks.last().unwrap().right() <= plot.right() + px(6.));
}

#[gpui::test]
fn visual_table_bars_keep_the_ratio_of_absolute_values_while_sorting(cx: &mut TestAppContext) {
    let mut s = drawing(
        cx,
        r#"{"type":"table","columns":["Name",{"name":"Net","bar":true}],"rows":[["Shop",-3],["Site",6],["Desk",null]]}"#,
    );
    let widths = |s: &mut Scene| {
        let first = s.cx.debug_bounds("table bar: 0 1").unwrap().size.width;
        let second = s.cx.debug_bounds("table bar: 1 1").unwrap().size.width;
        assert!(first > px(0.) && !s.sees("table bar: 2 1"));
        (first, second)
    };
    let (a, b) = widths(&mut s);
    assert!((a * 2. - b).abs() <= px(1.));
    s.click("sort: Net");
    assert_eq!(widths(&mut s), (b, a));
    s.click("sort: Net");
    assert_eq!(widths(&mut s), (a, b));
    assert!(s.sees("cell: 2 –"));
}

impl Scene {
    fn point_to(&mut self, selector: &'static str) {
        let p = self
            .cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"))
            .center();
        self.cx.simulate_mouse_move(p, None, Modifiers::default());
        self.rest();
        self.cx
            .executor()
            .advance_clock(std::time::Duration::from_millis(800));
        self.rest();
    }
}

#[gpui::test]
fn visual_parts_and_names_light_each_other_and_spans_put_the_earlier_date_first(
    cx: &mut TestAppContext,
) {
    let list: Vec<_> = (1..=9)
        .map(|i| serde_json::json!({"label":format!("item{i}"),"value":1}))
        .collect();
    let data = serde_json::json!([{"type":"share","items":list},
        {"type":"spans","items":[{"label":"Shop","from":7,"to":2,"note":"Tea","status":"done"}],"unit":"h"}]);
    let mut scene = drawing(cx, &data.to_string());
    let one = scene.cx.debug_bounds("part: 0 false").unwrap();
    let two = scene.cx.debug_bounds("part: 7 false").unwrap();
    assert!((one.size.width * 2. - two.size.width).abs() < px(2.));
    assert!(scene.sees("share: The rest false") && !scene.sees("share: item8 false"));
    scene.point_to("part: 0 false");
    assert!(scene.sees("share: item1 false") && scene.sees("share: The rest true"));
    scene.point_to("share: The rest true");
    assert!(scene.sees("part: 0 true") && scene.sees("part: 7 false"));
    scene.point_to("part: 7 false");
    assert!(scene.sees("share: item1 true") && scene.sees("share: The rest false"));
    scene.point_to("span: Shop");
    assert!(scene.sees("part: 0 false") && scene.sees("part: 7 false"));
    assert!(scene.sees("tip: Shop\n2 – 7 h · 5 h\nTea"));
}

#[gpui::test]
fn visual_rows_expand_and_show_the_value_of_each_series_and_the_total(cx: &mut TestAppContext) {
    let data = serde_json::json!({"type":"chart","kind":"rows","stack":true,
        "x":(1..=13).map(|i|format!("rank{i}")).collect::<Vec<_>>(),
        "series":[{"name":"Shop","values":vec![5;13]},{"name":"Site","values":vec![-2;13]}]});
    let mut scene = drawing(cx, &data.to_string());
    assert!(scene.sees("rank: rank12") && !scene.sees("rank: rank13"));
    scene.click("visual: Show all: 13");
    scene.point_to("rank: rank13");
    assert!(scene.sees("tip: rank13\nShop  5\nSite  −2\nTotal  3"));
}

#[gpui::test]
fn visual_scatter_finds_the_nearest_named_point_only_inside_its_radius(cx: &mut TestAppContext) {
    let mut scene = drawing(
        cx,
        r#"{"type":"chart","kind":"scatter","xname":"Size","yname":"Cost",
        "series":[{"name":"Shop","values":[[2,2,"Tea"],[0,0,"Low"],[4,4,"High"],[2,null,"Blank"]]}]}"#,
    );
    let at = scene.cx.debug_bounds("plot: 1").unwrap().center();
    for x in [0., 25., 27., -25., -27.] {
        scene
            .cx
            .simulate_mouse_move(at + point(px(x), px(0.)), None, Modifiers::default());
        scene.rest();
        assert_eq!(scene.sees("tip: Tea"), x.abs() < 26., "{x}");
        assert_eq!(scene.sees("tip row: Size 2 · Cost 2"), x.abs() < 26.);
    }
    scene.click("copy-a-v-10-1-table");
    let table = scene.copied();
    assert!(table.contains("Tea") && !table.contains("Blank"), "{table}");
}

#[gpui::test]
fn visual_columns_and_cards_reflow_and_steps_remember_their_open_state(cx: &mut TestAppContext) {
    let mut scene = drawing(
        cx,
        r#"[{"type":"cards","items":[
        {"title":"Shop","pick":true,"badge":"Best","good":["Fast"],"bad":["Cost"],"ask":"Tea"},
        {"title":"Site","text":"**Coffee**"}]},
        {"type":"columns","items":[{"type":"text","text":"A"},{"type":"text","text":"B"}]},
        {"type":"steps","items":[{"title":"Prepare","text":"**First**","time":"1 h","open":true,"status":"done"},
        {"title":"Order","text":"Second","status":"bad"},{"title":"Pay","status":"now"},{"title":"Serve","status":"todo"}]}]"#,
    );
    for (width, stacked) in [(810., false), (420., true), (810., false)] {
        scene.cx.simulate_resize(gpui::size(px(width), px(900.)));
        scene.rest();
        for (one, two, min) in [
            ("card: 0", "card: 1", 220.),
            ("column: 0", "column: 1", 210.),
        ] {
            let a = scene.cx.debug_bounds(one).unwrap();
            let b = scene.cx.debug_bounds(two).unwrap();
            assert!(
                a.size.width >= px(min) && b.size.width >= px(min),
                "{a:?} {b:?}"
            );
            assert_eq!(a.left() == b.left() && b.top() >= a.bottom(), stacked);
            assert_eq!(a.top() == b.top() && b.left() >= a.right(), !stacked);
        }
        for mark in ["✓", "×", "3", "4"] {
            assert!(scene.sees(&format!("step mark: {mark}")));
        }
        assert!(scene.sees("detail: 0") && !scene.sees("detail: 1"));
        scene.click("step: Prepare");
        scene.click("step: Order");
        assert!(!scene.sees("detail: 0") && scene.sees("detail: 1"));
        scene.click("step: Order");
        scene.click("step: Prepare");
        scene.click("visual: Choose");
        assert_eq!(scene.heard.take(), [FeedEvent::Draft("Tea".into())]);
    }
}

#[gpui::test]
fn visual_mermaid_stays_code_until_closed_then_opens_and_copies_its_source(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| feed::drawings::Drawings::keep_in(dir.path().into(), cx));
    let source = "flowchart LR\n A[Tea] --> B[Shop]";
    let start = format!("~~~mermaid\n{source}");
    let mut scene = Scene::new(cx, dir.path(), vec![said("u", "draw"), text("a", &start)]);
    assert!(scene.sees("source: mermaid") && !scene.sees("diagram"));
    scene.tell(text("a", &format!("{start}\n~~~")));
    assert!(scene.sees("diagram") && scene.sees("shot-0") && !scene.sees("source: mermaid"));
    scene.point_to("diagram");
    scene.click("copy-a-code-11");
    assert_eq!(scene.copied(), source);
    scene.click("shot-0");
    assert!(scene.sees("picture"));
    scene.click("large-close");
    assert!(!scene.sees("picture"));
    scene.tell(text("a", "~~~mermaid\nnot a diagram\n~~~"));
    assert!(scene.sees("source: mermaid") && !scene.sees("diagram"));
    scene
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_secs(2));
    scene.rest();
    assert!(scene.sees("copy-a-code-11"));
    scene.click("copy-a-code-11");
    assert_eq!(scene.copied(), "not a diagram");
}

#[gpui::test]
fn visual_flow_selects_only_neighbours_and_keeps_their_arrow_labels(cx: &mut TestAppContext) {
    let mut scene = drawing(
        cx,
        r#"{"type":"flow","nodes":[
        {"id":"a","title":"Shop","text":"**Check**","status":"done","note":"Ready"},
        {"id":"b","title":"Tea","status":"now","note":"Order"},
        {"id":"c","title":"Send","status":"todo"}],
        "edges":[["a","b","next"],["b","c","later"]]}"#,
    );
    for (width, across) in [(780., true), (410., false)] {
        scene.cx.simulate_resize(gpui::size(px(width), px(690.)));
        scene.rest();
        let a = scene.cx.debug_bounds("visual: Shop").unwrap();
        let b = scene.cx.debug_bounds("visual: Tea").unwrap();
        assert_eq!(a.right() < b.left(), across);
        assert_eq!(a.bottom() < b.top(), !across);
        assert!(scene.sees("edge: next") && scene.sees("edge: later"));
        scene.click("visual: Shop");
        assert!(scene.sees("node: 0") && scene.sees("edge: next") && !scene.sees("edge: later"));
        assert!(scene.sees("flow: Tea false") && scene.sees("flow: Send true"));
        scene.click("visual: Tea");
        assert!(scene.sees("flow: Send false") && !scene.sees("node: 0"));
        scene.click("visual: Tea");
        assert!(scene.sees("edge: next") && scene.sees("edge: later"));
    }
}

#[gpui::test]
fn the_next_frame_admits_sixty_blocks_only_for_a_markdown_file(cx: &mut TestAppContext) {
    let source = (1..=641)
        .map(|i| format!("Order {i}\n\n"))
        .collect::<String>();
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![]);
    let size = |scene: &Scene| {
        scene
            .feed
            .read_with(&scene.cx, |f, _| f.list().item_count())
    };
    let turn = |scene: &mut Scene| {
        scene.cx.update(|window, cx| window.simulate_next_frame(cx));
        scene.rest();
    };
    scene.feed.update(&mut scene.cx, |f, cx| {
        *f = Feed::page(feed::Sheet::new(&source), ("/w/shop", "/w/shop"), 1, cx);
        cx.notify();
    });
    scene.rest();
    assert_eq!(size(&scene), 60);
    for expected in [120, 180, 240, 301, 301] {
        turn(&mut scene);
        assert_eq!(size(&scene), expected);
    }
    scene.feed.update(&mut scene.cx, |f, cx| {
        f.turn_to_line(1281, cx);
    });
    scene.rest();
    assert_eq!(size(&scene), 641);
    assert!(scene.sees("part-1281"));
    scene.feed.update(&mut scene.cx, |f, cx| {
        f.turn_page(feed::Sheet::new("One"), 2, cx);
    });
    turn(&mut scene);
    assert_eq!(size(&scene), 1);
    scene.feed.update(&mut scene.cx, |f, cx| {
        *f = Feed::document(feed::Sheet::new(&source), ("/w/shop", "/w/shop"), 3, cx);
        cx.notify();
    });
    scene.rest();
    assert_eq!(size(&scene), 201);
    turn(&mut scene);
    assert_eq!(size(&scene), 201);
    scene
        .feed
        .update(&mut scene.cx, |f, cx| f.turn_to_line(1281, cx));
    scene.rest();
    assert_eq!(size(&scene), 641);
    assert!(scene.sees("part-1281") && !scene.sees("page-more"));
}
