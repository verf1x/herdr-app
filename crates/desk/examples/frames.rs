//! What the whole window costs: `cargo run --release -p desk --example frames [-- --check]`.
//!
//! As the example of the feed, with all that stands around it: the main
//! thread's work for a frame with real text layout, before the graphics card.
//! The budgets are in docs/native/architecture.md.

#[path = "frames/pages.rs"]
mod pages;
#[path = "frames/selection.rs"]
mod selection;
#[path = "frames/thousand.rs"]
mod thousand;

use client::Word;
use desk::{Model, Page, Shell, Tab, keys};
use feed::icons::Icons;
use feed::look::{Look, fonts};
use gpui::{
    AppContext, HeadlessAppContext, InputEvent, Keystroke, ScrollDelta, ScrollEvent, WindowHandle,
    point, px, size,
};
use std::{sync::Arc, time::Instant};
use talk::wire::*;
use talk::*;

const CHATS: usize = 60;

fn words(n: usize, count: usize) -> String {
    const WORDS: [&str; 8] = [
        "check", "login", "server", "button", "form", "list", "reply", "error",
    ];
    let words = (0..count).map(|i| WORDS[(n * 7 + i * 5) % 8]);
    words.collect::<Vec<_>>().join(" ")
}

fn row(n: usize, updated: Time) -> Row {
    Row {
        chat: format!("c{n}"),
        agent: ["claude", "codex"][n % 2].into(),
        folder: format!("/w/shop{}", n % 7),
        project: format!("/w/shop{}", n % 7),
        settings: Settings::default(),
        title: Title::Words(words(n, 6)),
        line: words(n + 3, 12),
        status: match n % 9 {
            1 | 0 => Status::Working,
            _ => Status::Idle,
        },
        ended: Ended::Done,
        unread: n.is_multiple_of(5),
        turn: 1,
        since: 0,
        opened: n as Time,
        updated,
        ..Row::default()
    }
}

fn item(id: String, over: bool, body: Body) -> Item {
    Item {
        id,
        at: 1_798_000_000_000,
        end: over.then_some(1_798_000_002_000),
        over,
        body,
    }
}

/// The last screens of a talk, as the engine gives them.
fn news(chat: usize) -> News {
    let mut items = vec![];
    for n in 0..100 {
        let said = Said {
            transition: None,
            text: words(n + chat, 12),
            files: vec![],
            mid: false,
            reached: Reached::Taken,
            turn: Some("t".into()),
        };
        items.push(item(format!("u{n}"), true, Body::User(said)));
        let text = format!(
            "## Step {n}\n\n{}.\n\n- {}\n- **{}**\n\n```ts\n{}```\n\n{}",
            words(n, 40),
            words(n + 1, 8),
            words(n + 2, 5),
            "const value = compute(1, \"login\"); // server\n".repeat(12),
            words(n + 9, 60)
        );
        items.push(item(format!("a{n}"), n < 99, Body::Text { text }));
    }
    let head = Head {
        status: Status::Working,
        since: 1_798_000_000_000,
        queue: vec![Message {
            id: "q".into(),
            text: words(1, 9),
            ..Message::default()
        }],
        ..Head::default()
    };
    News::Chat {
        chat: format!("c{chat}"),
        start: 9_800,
        items,
        head: Box::new(head),
    }
}

struct Bench {
    cx: HeadlessAppContext,
    window: WindowHandle<Shell>,
    over: Vec<String>,
}

impl Bench {
    fn open(ask: impl Fn(Request) -> u64 + 'static) -> Self {
        let text = gpui_platform::current_platform(true).text_system();
        let mut cx = HeadlessAppContext::with_platform(
            text,
            Arc::new(Icons),
            gpui_platform::current_headless_renderer,
        );
        let window = cx.open_window(size(px(1180.), px(780.)), |window, cx| {
            gpui_base::init(cx);
            keys(None, cx);
            fonts(cx);
            if std::env::var_os("HERDR_TEST_DARK").is_some() {
                Look::dark().install(cx);
            } else {
                Look::light().install(cx);
            }
            let model = cx.new(|cx| Model::new(ask, None, cx));
            cx.new(|cx| Shell::new(model, window, cx))
        });
        Self {
            cx,
            window: window.expect("a window without a screen"),
            over: vec![],
        }
    }

    /// One frame with what happens before it, in milliseconds of the main thread.
    fn frame(&mut self, happen: impl FnOnce(&mut Shell, &mut gpui::Context<Shell>)) -> f64 {
        self.timed(|root, _, cx| root.update(cx, happen))
    }

    fn timed(
        &mut self,
        happen: impl FnOnce(gpui::Entity<Shell>, &mut gpui::Window, &mut gpui::App),
    ) -> f64 {
        let began = Instant::now();
        let window = self.window.into();
        let done = self.cx.update_window(window, |root, window, cx| {
            happen(root.downcast().expect("the shell"), window, cx)
        });
        done.expect("the window");
        self.cx.run_until_parked();
        let done = self
            .cx
            .update_window(window, |_, window, cx| window.draw(cx).clear(cx));
        done.expect("the window");
        began.elapsed().as_secs_f64() * 1000.
    }

    fn hear(&mut self, all: Vec<News>) -> f64 {
        self.words(all.into_iter().map(Word::News).collect())
    }

    fn words(&mut self, all: Vec<Word>) -> f64 {
        self.frame(|shell, cx| shell.model.update(cx, |model, cx| model.hear(all, cx)))
    }

    /// Scrolls what is at this height of the panel.
    fn beside(&mut self, name: &str, y: f32) {
        self.see(name, "before");
        let all = (0..300).map(|_| {
            self.timed(|_, window, cx| {
                window.simulate_next_frame(cx);
                let event = ScrollEvent {
                    position: point(px(1000.), px(y)),
                    delta: ScrollDelta::Pixels(point(px(0.), px(-83.))),
                    ..Default::default()
                };
                window.dispatch_event(event.to_platform_input(), cx);
            })
        });
        let all = all.collect();
        self.see(name, "after");
        self.tell(name, all, 8.);
    }

    /// With SEE=<folder>: a picture, to know that the right thing is measured.
    fn see(&mut self, name: &str, when: &str) {
        if let Ok(folder) = std::env::var("SEE") {
            let shot = self.cx.capture_screenshot(self.window.into());
            let file = format!("{folder}/{} {when}.png", name.replace([',', ' '], "-"));
            shot.expect("a picture").save(file).expect("a file");
        }
    }

    fn go(&mut self, chat: usize) -> f64 {
        let page = Page::Chat(format!("c{chat}"));
        self.frame(|shell, cx| shell.model.update(cx, |model, cx| model.go(page, cx)))
    }

    /// Words of the answer of a chat.
    fn say(chat: usize, more: &str) -> News {
        let more = more.to_owned();
        let place = 9_999;
        News::Update {
            chat: format!("c{chat}"),
            update: Box::new(Update {
                grown: vec![Grown { place, more }],
                ..Update::default()
            }),
        }
    }

    fn tell(&mut self, name: &str, mut all: Vec<f64>, budget: f64) {
        all.sort_by(f64::total_cmp);
        let part = |p: usize| all[(all.len() * p / 100).min(all.len() - 1)];
        let (half, most, worst) = (part(50), part(99), part(100));
        println!("{name:46} half {half:5.2}  99th {most:5.2}  worst {worst:6.2} ms  of {budget}");
        if most > budget {
            self.over.push(name.to_owned());
        }
    }
}

/// An answer as it grows, in paragraphs of 80 words, as agents write.
fn stream(n: usize) -> String {
    match n % 20 {
        19 => format!("{}.\n\n", words(n, 4)),
        _ => format!("{} ", words(n, 4)),
    }
}

/// A file of `lines` lines, half of them changed.
fn diff(lines: usize) -> Diff {
    let code = |n: usize| format!("    const value{n} = compute({n}, \"login\"); // server");
    let blocks = (0..lines / 4).map(|n| {
        let (a, b) = (code(n), code(n + 1));
        format!("-{a}\n+{b}\n {a}\n {b}\n")
    });
    let new = lines / 4 * 3;
    let blocks: String = blocks.collect();
    Diff::from_patch(&format!("@@ -1,{new} +1,{new} @@\n{blocks}"))
}

/// The changes of a large branch beside the conversation.
fn beside(b: &mut Bench) {
    let file = |n: usize, version: &str, changed: u32| Changed {
        path: format!("src/{}/{n:04}.ts", words(n / 20, 1)),
        how: How::Changed,
        added: changed,
        removed: changed,
        version: version.into(),
    };
    let root = || "/w/shop1".to_owned();
    let come = |work: Vec<Changed>| {
        let changes = Changes {
            branch: Some("delivery".into()),
            base: Some("main".into()),
            work,
            ..Changes::default()
        };
        vec![Word::News(News::Changes {
            folder: root(),
            changes: Ok(Box::new(changes)),
        })]
    };
    let diffs = |diffs: Vec<(String, String, Diff)>| {
        vec![Word::News(News::Diffs {
            folder: root(),
            scope: Scope::Work,
            diffs,
        })]
    };
    // The file that is shown is the first of the list, as it is sorted.
    let shown = |b: &mut Bench| {
        let mut shown = None;
        b.frame(|shell, cx| {
            let checkout = shell.model.read(cx).checkout().expect("a checkout");
            shown = checkout.shown();
        });
        shown.expect("a file to show").1
    };

    b.words(vec![Word::Here]);
    b.go(1);
    b.words(vec![Word::News(news(1))]);
    b.frame(|shell, cx| {
        shell
            .model
            .update(cx, |model, cx| model.turn_panel(Tab::Changes, cx))
    });
    let came = b.words(come((0..1_000).map(|n| file(n, "1", 750)).collect()));
    b.tell("changes come, 1,000 files", vec![came], 16.);
    let path = shown(b);
    let came = b.words(diffs(vec![(path, "1".into(), diff(3_000))]));
    b.tell("a diff comes, 3,000 lines", vec![came], 16.);
    b.beside("scrolling a diff, 5,000 px a second", 650.);
    b.beside("scrolling the list of files", 200.);
    let all = (0..300).map(|n| b.hear(vec![Bench::say(1, &stream(n))]));
    let all = all.collect();
    b.tell("an answer streams beside a diff", all, 8.);

    // As many as are open at first when all files stand in a row.
    b.frame(|shell, cx| {
        let row = |panel: &mut desk::Panel| panel.row = true;
        shell
            .model
            .update(cx, |model, cx| model.change_panel(row, cx));
    });
    b.words(come((0..50).map(|n| file(n, "2", 150)).collect()));
    let all = (0..50).map(|n| (file(n, "2", 150).path, "2".into(), diff(600)));
    let came = b.words(diffs(all.collect()));
    b.tell("50 diffs come in a row, 30,000 lines", vec![came], 16.);
    b.beside("scrolling 50 diffs in a row", 650.);
}

/// A folder of 3,000 files, a source of 20,000 lines, a page of as many blocks
/// as a book has.
fn files(b: &mut Bench) {
    let shop = tempfile::tempdir().expect("a folder");
    let put = |path: String, text: &str| std::fs::write(shop.path().join(path), text);
    for n in 0..2_990 {
        put(format!("n{n:04}.txt"), "a\n").expect("a file");
    }
    let code = "    const value = compute(1, \"login\"); // server\n".repeat(20_000);
    put("a.ts".into(), &code).expect("a file");
    let page = |n: usize| {
        let (head, text, item) = (words(n, 3), words(n, 50), words(n + 1, 6));
        format!("## {head}\n\n{text}, `code` and **more**.\n\n- {item}\n- {item}\n\n")
    };
    let page: String = (0..1_500).map(page).collect();
    put("b.md".into(), &page).expect("a file");
    let root = shop.path().to_string_lossy().into_owned();
    let mut here = row(200, 0);
    (here.folder, here.checkout) = (root.clone(), root);
    b.hear(vec![News::Rows {
        revision: [0; 2],
        rows: vec![here],
        gone: vec![],
    }]);
    b.go(200);
    b.hear(vec![news(200)]);
    b.frame(|shell, cx| {
        shell
            .model
            .update(cx, |model, cx| model.turn_panel(Tab::Files, cx))
    });
    if std::env::args().any(|a| a == "--page-selection") {
        selection::run(b);
        return;
    }
    b.beside("scrolling a folder of 3,000 files", 400.);
    let open = |b: &mut Bench, name: &str, path: &str| {
        let (opened, work) = desk::time_file_work(|| {
            b.frame(|shell, cx| {
                shell
                    .model
                    .update(cx, |model, cx| model.open_file(path, None, None, cx))
            })
        });
        let beside = work.as_secs_f64() * 1000.;
        assert!(opened >= beside);
        if path != "a.ts" {
            assert!(beside > 0., "missing background preparation of {path}");
            println!("{path} prepared off the UI thread in the app     {beside:.2} ms");
        }
        b.tell(name, vec![opened - beside], 16.);
    };
    open(b, "a source opened, 20,000 lines", "a.ts");
    b.beside("scrolling a source", 400.);
    for event in [true, false] {
        let (position, button) = (point(px(1000.), px(400.)), gpui::MouseButton::Left);
        b.timed(|_, window, cx| {
            let event = match event {
                true => gpui::MouseDownEvent {
                    position,
                    button,
                    click_count: 1,
                    ..Default::default()
                }
                .to_platform_input(),
                false => gpui::MouseUpEvent {
                    position,
                    button,
                    click_count: 1,
                    ..Default::default()
                }
                .to_platform_input(),
            };
            window.dispatch_event(event, cx);
        });
    }
    let all = (0..300).map(|n| {
        let key = Keystroke::parse(["a", "b", "space", "c"][n % 4]).expect("a key");
        b.timed(|_, window, cx| _ = window.dispatch_keystroke(key, cx))
    });
    let all = all.collect();
    b.see("typing in a source", "after");
    b.tell("typing in a source, 20,000 lines", all, 8.);
    open(b, "a page opened, 6,000 blocks", "b.md");
    b.beside("scrolling a page", 400.);

    let row = |n: usize| {
        let cell = |c: usize| match c % 4 {
            0 => (n * 7 + c).to_string(),
            1 => words(n + c, 3).replace(',', ""),
            2 => format!("{}.50", n % 977),
            _ => words(n * c, 9).replace(',', ""),
        };
        (0..60).map(cell).collect::<Vec<_>>().join(",")
    };
    let table: String = (0..20_000).map(|n| row(n) + "\n").collect();
    put("c.csv".into(), &table).expect("a file");
    open(b, "a table opened, 60 columns", "c.csv");
    b.beside("scrolling a table of 5,000 rows", 400.);
    b.see("a table", "table");
}

fn main() {
    let reads = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let record = reads.clone();
    let mut b = Bench::open(move |request| {
        if let Request::History { read, .. } = request {
            record.borrow_mut().push(read);
        }
        0
    });
    if std::env::args().any(|a| a == "--pages") {
        pages::run(&mut b, &reads);
        pages::turns(&mut b);
        pages::tables(&mut b);
        pages::words_above(&mut b);
    } else if std::env::args().any(|a| a == "--page-selection") {
        files(&mut b);
    } else if std::env::args().any(|a| a == "--thousand") {
        thousand::run(&mut b);
    } else {
        usual(&mut b);
    }
    if std::env::args().any(|a| a == "--check") && !b.over.is_empty() {
        eprintln!("over budget: {}", b.over.join(", "));
        std::process::exit(1);
    }
}

fn usual(b: &mut Bench) {
    let rows = (0..CHATS).map(|n| row(n, 0)).collect();
    let first = b.hear(vec![News::Rows {
        revision: [0; 2],
        rows,
        gone: vec![],
    }]);
    b.tell("the list comes, 60 threads", vec![first], 16.);
    // From the press to the first frame with the conversation.
    let opened = (1..=6).map(|n| b.go(n) + b.hear(vec![news(n)])).collect();
    b.tell("a thread opened", opened, 100.);
    let back = (0..60).map(|n| b.go(1 + n % 6)).collect();
    b.tell("back to one that was open", back, 16.);

    b.go(1);
    let all = (0..600).map(|n| b.hear(vec![Bench::say(1, &stream(n))]));
    let all = all.collect();
    b.tell("an answer streams", all, 8.);
    // Three agents at once, and the row of one of them changes with each word.
    let all = (0..600).map(|n| {
        let says = (1..=3).map(|chat| Bench::say(chat, &stream(n)));
        let rows = vec![row(1 + n % 3, n as Time)];
        let rows = News::Rows {
            revision: [0; 2],
            rows,
            gone: vec![],
        };
        b.hear(says.chain([rows]).collect())
    });
    let all = all.collect();
    b.tell("three agents, and their rows change", all, 8.);
    let all = (0..400).map(|n| {
        let key = Keystroke::parse(["a", "b", "space", "c"][n % 4]).expect("a key");
        let typed = b.timed(|_, window, cx| _ = window.dispatch_keystroke(key, cx));
        typed.max(b.hear(vec![Bench::say(1, &stream(n))]))
    });
    let all = all.collect();
    b.tell("typing while an answer streams", all, 8.);
    let all = (0..400).map(|_| {
        b.timed(|_, window, cx| {
            let event = ScrollEvent {
                position: point(px(700.), px(300.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(83.))),
                ..Default::default()
            };
            window.dispatch_event(event.to_platform_input(), cx);
        })
    });
    let all = all.collect();
    b.tell("scrolling up, 5,000 px a second", all, 8.);

    beside(b);
    files(b);
}
