//! Files of a folder in a real window, one after another: what the system draws
//! into it, a live page or a film, is in no picture that `shots` makes.
//! `cargo run -p desk --example living -- <folder> <seconds for each> [--dark] [--ru]`
//! It stands over the edge of the screen and leaves the keyboard to the others. No engine.

use client::Word;
use desk::{Model, Page, Shell, keys};
use feed::icons::Icons;
use feed::look::{Look, fonts};
use gpui::{AppContext, Bounds, WindowBounds, WindowKind, WindowOptions, point, px, size};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use talk::Title;
use talk::wire::{News, Row};

fn is(arg: &str) -> bool {
    std::env::args().any(|a| a == arg)
}

fn main() {
    let folder = PathBuf::from(std::env::args().nth(1).expect("a folder with files"));
    let folder = folder.canonicalize().expect("the folder");
    let time = std::env::args().nth(2).and_then(|t| t.parse().ok());
    let time = Duration::from_secs_f64(time.expect("seconds"));
    if is("--ru") {
        feed::lang::speak("ru");
    }
    let files = std::fs::read_dir(&folder).expect("the folder").flatten();
    let mut files: Vec<_> = files
        .filter(|f| f.path().is_file())
        .map(|f| f.file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    let app = gpui_platform::application().with_assets(Icons);
    app.run(move |cx| {
        gpui_base::init(cx);
        keys(None, cx);
        fonts(cx);
        let look = match is("--dark") {
            true => Look::dark(),
            false => Look::light(),
        };
        look.install(cx);
        let root = folder.to_string_lossy().into_owned();
        let row = Row {
            chat: "a".into(),
            agent: "claude".into(),
            folder: root.clone(),
            project: root.clone(),
            checkout: root,
            title: Title::Words("A page of the shop".into()),
            ..Row::default()
        };
        let model = cx.new(|cx| Model::new(|_| 0, None, cx));
        // macOS draws nothing of a window that is covered: a strip of it stays
        // before the others, and the rest is over the edge of the screen.
        let edge = cx.primary_display().map(|d| d.bounds().right());
        let place = point(edge.unwrap_or(px(1200.)) - px(30.), px(60.));
        let bounds = Bounds::new(place, size(px(1180.), px(780.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            focus: false,
            kind: WindowKind::PopUp,
            titlebar: None,
            ..Default::default()
        };
        let shown = model.clone();
        cx.open_window(options, |window, cx| {
            cx.new(|cx| Shell::new(shown, window, cx))
        })
        .expect("a window");
        let news = News::Rows {
            revision: [0; 2],
            rows: vec![row],
            gone: vec![],
        };
        let words = vec![Word::Here, Word::News(news)];
        model.update(cx, |model, cx| {
            model.hear(words, cx);
            model.go(Page::Chat("a".into()), cx);
            let chat = News::Chat {
                chat: "a".into(),
                start: 0,
                items: vec![],
                head: Box::default(),
            };
            model.hear(vec![Word::News(chat)], cx);
        });
        cx.spawn(async move |cx| {
            for file in files {
                let began = Instant::now();
                model.update(cx, |model, cx| model.open_file(&file, None, None, cx));
                // How long the window could do nothing else meanwhile.
                let (mut last, mut worst) = (began, Duration::ZERO);
                while began.elapsed() < time {
                    cx.background_executor()
                        .timer(Duration::from_millis(1))
                        .await;
                    worst = worst.max(last.elapsed());
                    last = Instant::now();
                }
                println!("{file}: the window stood still for {worst:.1?} at most");
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
