//! The window over a real engine, with stand-ins for agents.

mod attachments;
mod commands;
mod git;
mod queue;
mod rewind;
mod switching;
mod visible;

#[path = "../../../engine/tests/whole/rig.rs"]
#[allow(dead_code)]
mod rig;

use super::*;
use client::Client;
use rig::{CHAT, Rig, USUAL};
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

struct Real {
    scene: Scene,
    words: Receiver<Word>,
    _client: Rc<Client>,
}

impl Real {
    /// `start`: how the window gets an engine when there is none.
    fn new(
        cx: &mut TestAppContext,
        rig: &Rig,
        start: impl Fn() -> anyhow::Result<()> + Send + 'static,
    ) -> Self {
        Self::with_file(cx, rig, rig.root.join("window.json"), start)
    }

    fn with_file(
        cx: &mut TestAppContext,
        rig: &Rig,
        file: PathBuf,
        start: impl Fn() -> anyhow::Result<()> + Send + 'static,
    ) -> Self {
        let (heard, words) = channel();
        let client = Rc::new(Client::window(rig.home(), start, move |word| {
            _ = heard.send(word)
        }));
        cx.update(|cx| {
            gpui_base::init(cx);
            keys(None, cx);
            initial_look().install(cx);
        });
        let to = client.clone();
        let model = cx.new(|cx| Model::new(move |r| to.ask(r), Some(file), cx));
        let window = cx.add_window(|window, cx| Shell::new(model, window, cx));
        let shell = window.root(cx).unwrap();
        let cx = VisualTestContext::from_window(window.into(), cx);
        Self {
            scene: Scene {
                cx,
                shell,
                asked: Asked::default(),
                last: Default::default(),
                watch: Default::default(),
                ahead: Default::default(),
            },
            words,
            _client: client,
        }
    }

    fn till(&mut self, what: &str, is: impl Fn(&Model, &str) -> bool) {
        // A borrowed computer is slow: only what never comes is a failure.
        let end = Instant::now() + Duration::from_secs(40);
        loop {
            let words = self.words.try_iter().collect();
            self.scene.hear(words);
            let (is, seen) = self.scene.shell.read_with(&self.scene.cx, |s, cx| {
                let model = s.model.read(cx);
                let feed = model.here().map(|o| o.feed.read(cx));
                let last = feed.and_then(|f| {
                    let mut places = (0..f.rows().len()).rev().map(|n| f.rows().get(n).place);
                    let words = places.find_map(|p| f.rows().words(p));
                    words.map(|w| w.all().to_owned())
                });
                let last = last.unwrap_or_default();
                let head = model.here().map(|o| (o.head.status, o.head.queue.len()));
                let seen = || {
                    format!(
                        "{head:?}, engine: {:?}, last words: {last}",
                        model.desk.engine
                    )
                };
                let is = is(model, &last);
                (is, if is { String::new() } else { seen() })
            });
            if is {
                return;
            }
            assert!(Instant::now() < end, "not in 40 s: {what}. {seen}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn texts(&self) -> Vec<String> {
        self.scene.shell.read_with(&self.scene.cx, |s, cx| {
            let feed = s.model.read(cx).here().unwrap().feed.read(cx);
            let items = (0..).map_while(|n| feed.rows().item(n));
            let text = |i: &Item| matches!(i.body, Body::Text { .. });
            let places = items.enumerate().filter(|i| text(i.1)).map(|i| i.0);
            let words = places.map(|p| feed.rows().words(p).unwrap().all().to_owned());
            words.collect()
        })
    }
}

fn open(cx: &mut TestAppContext, rig: &Rig) -> Real {
    let mut r = Real::new(cx, rig, || Ok(()));
    r.till("list", |m, _| {
        m.desk.row(CHAT).is_some() && m.desk.agents.len() == 16
    });
    r.scene
        .cx
        .simulate_resize(gpui::size(gpui::px(1180.), gpui::px(780.)));
    r.scene.go(Page::Chat(CHAT.into()));
    r.till("feed", |m, _| m.here().is_some_and(|o| o.chat == CHAT));
    r.scene.frame(260);
    r
}

impl Real {
    fn done(&mut self, who: &str, words: &str) {
        let answer = format!("Done: {words}");
        self.till(&answer, |m, last| {
            last == answer
                && m.here()
                    .is_some_and(|o| o.head.status == Status::Idle && o.head.queue.is_empty())
                && m.desk.open().is_some_and(|r| {
                    r.agent == who && r.status == Status::Idle && r.session.is_some()
                })
        });
        self.scene.frame(250);
    }

    fn choose(&mut self, button: &'static str) {
        self.scene.press("agent");
        self.scene.press(button);
        self.scene.frame(220);
    }

    fn post(&mut self, text: &str) {
        assert_eq!(self.scene.field(), "");
        self.scene.write(text);
        self.scene.press("send");
    }

    fn current(&self) -> Row {
        self.scene.desk(|d| d.open().unwrap().clone())
    }
}

#[gpui::test]
fn a_portable_copy_does_not_replace_or_resume_the_running_session(cx: &mut TestAppContext) {
    let rig = Rig::new("thread-export", USUAL);
    let mut observer = rig.view();
    observer.begin(&rig, "codex");
    let mut reader = open(cx, &rig);
    reader.post("stock");
    reader.done("codex", "stock");
    let agent = rig.agent();
    let source = reader.current();
    let path = rig.root.join("shop.jsonl.gz");
    reader.scene.press_right("row-c1");
    reader.scene.press("export-thread");
    reader.scene.cx.simulate_prompt_answer("Choose file…");
    reader.scene.cx.run_until_parked();
    reader
        .scene
        .cx
        .simulate_new_path_selection(|_| Some(path.clone()));
    reader.till("export", |_, _| path.is_file());
    reader.scene.press("preferences");
    reader.scene.press("settings-storage");
    reader.scene.press("storage-import-thread");
    reader.scene.cx.simulate_prompt_answer("Choose file…");
    reader.scene.cx.run_until_parked();
    reader
        .scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec![path.clone()]));
    reader.till("copy", |m, text| {
        m.desk.open().is_some_and(|r| {
            snapshot::is_view(&r.chat) && r.session.is_none() && r.folder.is_empty()
        }) && text == "Done: stock"
    });
    reader.scene.keys("cmd-f");
    reader.scene.write("stock");
    reader.scene.frame(230);
    assert_eq!(
        reader
            .scene
            .model(|m| m.seeks.as_ref().and_then(|s| s.places.clone())),
        Some(vec![0, 1])
    );
    reader.scene.keys("escape");
    reader.scene.press("row-c1");
    reader.done("codex", "stock");
    assert_eq!(reader.current().session, source.session);
    assert_eq!(rig.agent(), agent);
    assert_eq!(observer.answered("stock").texts(), ["Done: stock"]);
    assert!(
        observer
            .now()
            .rows
            .iter()
            .all(|r| !snapshot::is_view(&r.chat))
    );
}

/// The window closes, and the engine crashes, in the middle of an answer; each
/// comes back to it, and the answer is whole and said once.
fn an_answer_outlives_the_window_and_the_engine(cx: &mut TestAppContext, agent: &'static str) {
    let mut rig = Rig::new(&format!("window-{agent}"), USUAL);
    let folder = rig.root.join("work").to_string_lossy().into_owned();
    let mut real = Real::new(cx, &rig, || Ok(()));
    real.till("the agents", |m, _| m.desk.agents.len() == 16);
    let model = real
        .scene
        .shell
        .read_with(&real.scene.cx, |s, _| s.model.clone());
    real.scene.cx.update(|_, cx| {
        model.update(cx, |model, _| {
            (model.desk.kept.folder, model.desk.kept.agent) = (folder, agent.into());
        })
    });
    real.scene.write("count 300 every 8 steps");
    real.scene.keys("enter");
    real.till("words", |_, last| last.split(' ').count() > 20);
    real.scene
        .cx
        .executor()
        .advance_clock(Duration::from_secs(1));
    real.scene.cx.run_until_parked();
    // The draft of a thread is there after the window, too.
    real.scene.write("next");
    real.scene
        .cx
        .executor()
        .advance_clock(Duration::from_secs(1));
    real.scene.cx.run_until_parked();
    drop((real, model));

    let mut real = Real::new(cx, &rig, rig.starter());
    real.till("the thread again", |m, last| {
        m.here().is_some() && last.split(' ').count() > 40
    });
    assert_eq!(real.scene.field(), "next");
    rig.crash();
    real.till("the whole answer", |m, last| {
        last == "Done: count 300 every 8 steps"
            && m.here().is_some_and(|o| o.head.status == Status::Idle)
    });
    let counted: Vec<String> = (1..=300).map(|n| n.to_string()).collect();
    assert_eq!(
        real.texts(),
        [counted.join(" "), "Done: count 300 every 8 steps".into()]
    );
    // And it goes on: what was begun before the restart is sent.
    real.scene.keys("enter");
    real.till("another answer", |_, last| last == "Done: next");
}

#[gpui::test]
fn an_answer_of_claude_outlives_the_window_and_the_engine(cx: &mut TestAppContext) {
    an_answer_outlives_the_window_and_the_engine(cx, "claude");
}

#[gpui::test]
fn an_answer_of_codex_outlives_the_window_and_the_engine(cx: &mut TestAppContext) {
    an_answer_outlives_the_window_and_the_engine(cx, "codex");
}

#[gpui::test]
fn a_turn_survives_the_last_window_and_reappears_once(cx: &mut TestAppContext) {
    let rig = Rig::new("last-window", USUAL);
    rig.view().begin(&rig, "codex");
    let mut first = open(cx, &rig);
    let hold = rig.root.join("agent/block-setup");
    std::fs::write(&hold, "turn/start").unwrap();
    first.post("check inventory");
    rig::until("blocked turn", || {
        rig.root.join("agent/blocked-pid").is_file()
    });
    let pid = rig.agent();
    first.scene.cx.update(|window, _| window.remove_window());
    drop(first);
    cx.run_until_parked();
    assert!(cx.update(|cx| cx.windows().is_empty()));
    std::fs::remove_file(hold).unwrap();
    rig::until("agent received the turn without a window", || {
        std::fs::read_dir(rig.root.join("agent"))
            .unwrap()
            .flatten()
            .any(|entry| {
                std::fs::read_to_string(entry.path()).is_ok_and(|s| s.contains("check inventory"))
            })
    });
    let mut next = open(cx, &rig);
    next.done("codex", "check inventory");
    let session = next.current().session;
    assert_eq!(
        next.texts()
            .iter()
            .filter(|s| *s == "Done: check inventory")
            .count(),
        1
    );
    next.post("restock");
    next.done("codex", "restock");
    assert_eq!(next.current().session, session);
    assert_eq!(rig.agent(), pid);
}
