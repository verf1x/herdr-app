//! The whole window over a real engine with stand-ins for agents, without a
//! screen: `cargo run -p desk --example shots -- <folder> [--dark] [--ru] [--worktrees|--transfer|--feed-menu|--jobs|--list|--limits|--beside|--files|--papers <folder>]`.
//! `--limits` uses only made-up plans and tokens, with no engine binary.
//! `--papers` opens each file of the folder and calls its picture after it.
//! Build the engine and its stand-in first:
//! `cargo build -p engine --bins --examples`.

#[path = "../../engine/tests/whole/rig.rs"]
#[allow(dead_code)]
mod rig;

#[path = "shots/limits.rs"]
mod limits;

use client::{Client, Word};
use desk::{Draft, Model, Page, Shell, keys};
use feed::icons::Icons;
use feed::look::{Look, fonts};
use gpui::{
    AppContext, HeadlessAppContext, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    WindowHandle, point, px, size,
};
use gpui::{InputEvent, Keystroke};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use talk::wire::{AgentRow, News, Projects, Request, Row};
use talk::{Can, Ended, Live, Past, Status, Time, Title};

struct Stage {
    cx: HeadlessAppContext,
    window: WindowHandle<Shell>,
    words: Receiver<Word>,
    folder: String,
    /// Its clock stands still unless it is moved.
    turned: Instant,
}

fn is(arg: &str) -> bool {
    std::env::args().any(|a| a == arg)
}

impl Stage {
    fn new(rig: &rig::Rig, folder: String) -> Self {
        let (heard, words) = channel();
        let client = Client::window(rig.home(), || Ok(()), move |word| _ = heard.send(word));
        Self::over(move |request| client.ask(request), words, folder)
    }

    /// A window over an engine that is asked with `ask`.
    fn over(ask: impl Fn(Request) -> u64 + 'static, words: Receiver<Word>, folder: String) -> Self {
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
            let look = if is("--dark") {
                Look::dark()
            } else {
                Look::light()
            };
            look.install(cx);
            let model = cx.new(|cx| Model::new(ask, None, cx));
            // What is selected is drawn only in the window one works in.
            window.activate_window();
            cx.new(|cx| Shell::new(model, window, cx))
        });
        let window = window.expect("a window without a screen");
        Self {
            cx,
            window,
            words,
            folder,
            turned: Instant::now(),
        }
    }

    fn turn(&mut self) {
        let all: Vec<Word> = self.words.try_iter().collect();
        self.with(|shell, _, cx| {
            if !all.is_empty() {
                shell.model.update(cx, |model, cx| model.hear(all, cx));
            }
        });
        let now = Instant::now();
        self.cx.advance_clock(now - self.turned);
        self.turned = now;
        self.cx.run_until_parked();
        self.cx
            .update_window(self.window.into(), |_, window, cx| {
                window.draw(cx).clear(cx)
            })
            .expect("the window");
    }

    fn with<R>(
        &mut self,
        f: impl FnOnce(&mut Shell, &mut gpui::Window, &mut gpui::Context<Shell>) -> R,
    ) -> R {
        let done = self
            .cx
            .update_window(self.window.into(), |root, window, cx| {
                let shell = root.downcast::<Shell>().expect("the shell");
                shell.update(cx, |shell, cx| f(shell, window, cx))
            });
        done.expect("the window")
    }

    fn till(&mut self, what: &str, is: impl Fn(&Model) -> bool) {
        let end = Instant::now() + Duration::from_secs(8);
        loop {
            self.turn();
            if self.with(|shell, _, cx| is(shell.model.read(cx))) {
                return;
            }
            assert!(Instant::now() < end, "not in 8 s: {what}");
            std::thread::sleep(Duration::from_millis(8));
        }
    }

    fn wait(&mut self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            self.turn();
            std::thread::sleep(Duration::from_millis(8));
        }
    }

    fn send(&mut self, text: &str) {
        let draft = Draft {
            text: text.into(),
            files: vec![],
        };
        self.with(|shell, _, cx| {
            shell
                .model
                .update(cx, |model, cx| model.send(draft, false, cx))
        });
    }

    fn key(&mut self, key: &str) {
        let key = Keystroke::parse(key.to_owned().leak()).expect("a key");
        let _ = self.cx.update_window(self.window.into(), |_, window, cx| {
            window.dispatch_keystroke(key, cx)
        });
        self.turn();
    }

    fn hover(&mut self, x: f32, y: f32) {
        let event = gpui::MouseMoveEvent {
            position: point(px(x), px(y)),
            pressed_button: None,
            modifiers: Modifiers::default(),
        };
        let _ = self.cx.update_window(self.window.into(), |_, window, cx| {
            window.dispatch_event(event.to_platform_input(), cx)
        });
        self.turn();
    }

    fn click(&mut self, x: f32, y: f32, button: MouseButton) {
        let position = point(px(x), px(y));
        let down = MouseDownEvent {
            position,
            button,
            click_count: 1,
            modifiers: Modifiers::default(),
            first_mouse: false,
        };
        let up = MouseUpEvent {
            position,
            button,
            click_count: 1,
            modifiers: Modifiers::default(),
        };
        for event in [down.to_platform_input(), up.to_platform_input()] {
            let _ = self.cx.update_window(self.window.into(), |_, window, cx| {
                window.dispatch_event(event, cx)
            });
            self.turn();
        }
    }

    fn select(&mut self, start: f32, end: f32, y: f32) {
        let button = MouseButton::Left;
        let modifiers = Modifiers::default();
        let position = point(px(end), px(y));
        let down = MouseDownEvent {
            button,
            modifiers,
            position: point(px(start), px(y)),
            click_count: 1,
            first_mouse: false,
        };
        let drag = gpui::MouseMoveEvent {
            position,
            pressed_button: Some(button),
            modifiers,
        };
        let up = MouseUpEvent {
            button,
            position,
            modifiers,
            click_count: 1,
        };
        for event in [
            down.to_platform_input(),
            drag.to_platform_input(),
            up.to_platform_input(),
        ] {
            self.cx
                .update_window(self.window.into(), |_, window, cx| {
                    window.dispatch_event(event, cx)
                })
                .unwrap();
            self.turn();
        }
    }

    fn shot(&mut self, name: &str) {
        self.turn();
        let image = self
            .window
            .render_current_to_image(&mut self.cx)
            .expect("a picture");
        image
            .save(format!("{}/{name}.png", self.folder))
            .expect("the folder");
    }
}

fn main() {
    let folder = std::env::args().nth(1).expect("a folder for the pictures");
    if is("--ru") {
        feed::lang::speak("ru");
    }
    if is("--list") {
        return lists(folder);
    }
    if is("--limits") {
        return limits::show(folder);
    }
    if is("--beside") || is("--files") || is("--papers") {
        return beside(folder);
    }
    let rig = rig::Rig::new("shots", rig::USUAL);
    let work = |name: &str| {
        let path = rig.root.join("work").join(name);
        std::fs::create_dir_all(&path).unwrap();
        path.to_string_lossy().into_owned()
    };
    let (shop, site) = (work("shop"), work("site"));
    let mut stage = Stage::new(&rig, folder);
    stage.till("the agents", |m| m.desk.agents.len() == 16);
    stage.shot("1-nothing");
    let choose = |agent: &'static str, folder: String| {
        move |shell: &mut Shell, _: &mut gpui::Window, cx: &mut gpui::Context<Shell>| {
            shell.model.update(cx, |model, cx| {
                model.go(Page::New, cx);
                model.desk.kept.agent = agent.into();
                model.desk.kept.folder = folder;
                cx.notify();
            })
        }
    };
    let idle = |m: &Model| {
        m.here()
            .is_some_and(|o| o.head.status == Status::Idle && o.head.queue.is_empty())
            && m.desk.open().is_some_and(|r| r.status == Status::Idle)
    };
    stage.with(choose("claude", shop.clone()));
    if is("--worktrees") {
        for args in [
            vec!["init", "-b", "main"],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-m",
                "shop",
            ],
            vec!["branch", "next"],
        ] {
            let result = std::process::Command::new("git")
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", rig.root.join("home"))
                .current_dir(&shop)
                .args(args)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
        }
        stage.with(|s, _, cx| {
            s.model
                .update(cx, |m, cx| m.choose_project(shop.clone(), cx))
        });
        stage.wait(450);
        stage.shot("tree-picker");
        stage.click(474., 450., MouseButton::Left);
        stage.wait(120);
        stage.shot("branches");
        stage.click(504., 407., MouseButton::Left);
        stage.wait(120);
        stage.shot("separate");
        stage.send("Check totals");
        stage.key("a");
        stage.till("the new worktree", idle);
        stage.wait(200);
        stage.shot("tree-born");
        stage.with(|s, _, cx| {
            s.model.update(cx, |m, cx| {
                assert_ne!(m.desk.open().unwrap().folder, shop);
                assert_eq!(m.desk.draft().text, "a");
                m.go(Page::New, cx)
            })
        });
        stage.wait(300);
        stage.shot("tree-reset");
        stage.click(584., 450., MouseButton::Left);
        stage.wait(130);
        stage.shot("tree-mode");
        stage.click(571., 398., MouseButton::Left);
        stage.wait(120);
        stage.shot("tree-main");
        stage.click(470., 450., MouseButton::Left);
        stage.wait(120);
        stage.shot("tree-linked");
        return;
    }
    if is("--feed-menu") {
        stage.send("Check totals\n\n```rs\nlet total = 5;\n```\n\nRun the test.");
        stage.till("the answer", idle);
        stage.wait(300);
        stage.shot("feed-menu");
        stage.click(422., 312., MouseButton::Right);
        stage.wait(200);
        stage.shot("context");
        stage.key("escape");
        stage.click(800., 490., MouseButton::Right);
        stage.wait(150);
        stage.shot("blank");
        stage.key("escape");
        stage.click(984., 82., MouseButton::Right);
        stage.wait(150);
        stage.shot("message-menu");
        stage.key("escape");
        stage.select(376., 411., 312.);
        stage.click(390., 312., MouseButton::Right);
        stage.wait(150);
        stage.shot("selection");
        stage.key("escape");
        let chat = stage.with(|s, _, cx| s.model.read(cx).desk.page.chat().unwrap().to_string());
        let kit = |args: &[&str]| {
            let out = std::process::Command::new(rig.home().path().join("bin/kit"))
                .env_clear()
                .env("HERDR_NATIVE_HOME", rig.home().path())
                .env("HERDR_NATIVE_CHAT", &chat)
                .current_dir(&shop)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        };
        kit(&["new", "--report", "--title", "Choose a colour", "question"]);
        stage.till("a child asks", |m| {
            m.desk.rows().iter().any(|r| !r.child_asks.is_empty())
        });
        stage.wait(420);
        stage.shot("child-asks");
        std::fs::write(
            std::path::Path::new(&shop).join("order.txt"),
            "One\nTwo\nThree\n",
        )
        .unwrap();
        stage.key("w");
        kit(&["show", "order.txt:2"]);
        stage.wait(450);
        stage.key("x");
        stage.shot("shown");
        return;
    }
    if is("--transfer") {
        stage.send("Check totals");
        stage.till("the answer", idle);
        stage.wait(300);
        stage.shot("source");
        stage.click(if is("--ru") { 956. } else { 986. }, 22., MouseButton::Left);
        stage.wait(200);
        stage.shot("choose");
        stage.click(468., 145., MouseButton::Left);
        stage.click(
            if is("--ru") { 772. } else { 706. },
            189.,
            MouseButton::Left,
        );
        for letter in "review".chars() {
            stage.key(&letter.to_string());
        }
        stage.wait(150);
        stage.shot("task");
        stage.click(796., 405., MouseButton::Left);
        stage.wait(2400);
        stage.till("child replied", |m| {
            m.desk.rows().len() == 2
                && m.here().is_some_and(|o| {
                    o.head.status == Status::Idle && m.desk.rows().iter().any(|r| r.turn == 2)
                })
        });
        stage.shot("result");
        stage.click(382., 234., MouseButton::Left);
        stage.wait(150);
        stage.shot("expanded");
        stage.click(504., 234., MouseButton::Left);
        stage.wait(300);
        stage.shot("child");
        stage.click(28., 137., MouseButton::Left);
        stage.wait(200);
        stage.shot("folded");
        return;
    }
    if is("--jobs") {
        stage.send("back");
        stage.till("background work", |m| {
            idle(m) && m.here().is_some_and(|o| !o.head.jobs.is_empty())
        });
        stage.wait(350);
        stage.shot("jobs");
        stage.click(640., 650., MouseButton::Left);
        stage.wait(180);
        stage.shot("jobs-open");
        stage.click(640., 650., MouseButton::Left);
        stage.wait(250);
        stage.shot("jobs-output");
        stage.send("ask");
        stage.till("a question", |m| {
            m.here().is_some_and(|o| o.head.status == Status::Blocked)
        });
        stage.wait(400);
        stage.shot("jobs-ask");
        stage.click(401., 489., MouseButton::Left);
        stage.till("the answer after permission", idle);
        stage.shot("jobs-answered");
        return;
    }
    stage.send("count 60 steps");
    stage.till("the answer", idle);
    stage.with(choose("codex", site));
    stage.send("limit");
    stage.till("the limit", idle);
    stage.shot("2-error");
    records(&rig.root);
    stage.click(60., 760., MouseButton::Left);
    stage.till("the tokens", |m| m.tokens("claude").is_some());
    stage.till("the plans", |m| !m.asks_plans);
    stage.shot("13-limits");
    stage.key("escape");
    stage.with(choose("claude", shop));
    stage.shot("3-new");
    stage.send("count 400 every 10 steps");
    stage.till("words", |m| {
        m.here().is_some_and(|o| o.head.status == Status::Working)
    });
    stage.wait(700);
    stage.send("ask about the delivery page");
    stage.send("recall what was said");
    stage.wait(300);
    stage.shot("4-working");
    stage.key("escape");
    stage.till("the stop", idle_with_queue);
    stage.shot("5-stopped");
    stage.key(if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    });
    stage.till("an ask", |m| {
        m.here().is_some_and(|o| o.head.status == Status::Blocked)
    });
    stage.wait(100);
    stage.shot("6-asks");
    for letter in "use the test server".chars() {
        let key = if letter == ' ' {
            "space".to_owned()
        } else {
            letter.to_string()
        };
        stage.key(&key);
    }
    stage.shot("7-words");
    stage.key("enter");
    stage.wait(500);
    stage.shot("8-refused");
    stage.till("the end", idle);
    let menus = [
        ("agent", 514., 450.),
        ("folder", 407., 450.),
        ("model", 430., 726.),
        ("access", 500., 726.),
    ];
    for (n, (menu, x, y)) in menus.into_iter().enumerate() {
        // In a thread its agent and folder are settled.
        if n == 0 {
            stage.with(|shell, _, cx| shell.model.update(cx, |m, cx| m.go(Page::New, cx)));
        } else if n == 2 {
            stage.key("ctrl-tab");
        }
        stage.click(x, y, MouseButton::Left);
        stage.shot(&format!("9-{menu}"));
        stage.key("escape");
    }
    stage.click(150., 158., MouseButton::Right);
    stage.shot("9-thread");
    stage.key("down");
    stage.key("enter");
    stage.till("a pinned one", |m| m.desk.rows()[0].pinned > 0);
    stage.shot("9-pinned");
    stage.key("f2");
    stage.shot("9-rename");
    stage.key("escape");
    stage.click(150., 270., MouseButton::Left);
    stage.click(150., 158., MouseButton::Left);
    stage.send("question about the colour");
    stage.till("a question", |m| {
        m.here().is_some_and(|o| !o.head.asks.is_empty())
    });
    stage.wait(400);
    stage.shot("10-question");
    stage.click(500., 640., MouseButton::Left);
    stage.till("the end", idle);
    for file in ["src/cart.rs", "src/delivery/cart_total.rs", "README.md"] {
        let file = rig.root.join("work/shop").join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "x").unwrap();
    }
    stage.key(if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-shift-f"
    });
    for letter in "step".chars() {
        stage.key(&letter.to_string());
    }
    // Timers go by a clock of their own here.
    stage.cx.advance_clock(Duration::from_millis(200));
    stage.wait(500);
    stage.shot("14-seek");
    stage.key("escape");
    stage.hover(990., 520.);
    stage.shot("15-said");
    stage.click(1075., 552., MouseButton::Left);
    stage.shot("15-edited");
    stage.key("escape");
    stage.click(388., 642., MouseButton::Left);
    stage.wait(300);
    stage.shot("16-copy");
    stage.click(150., 270., MouseButton::Left);
    let hints = |letters: &str, name: &str, stage: &mut Stage| {
        for letter in letters.chars() {
            stage.key(&letter.to_string());
        }
        stage.wait(800);
        stage.shot(name);
        stage.key("escape");
        for _ in letters.chars() {
            stage.key("backspace");
        }
        stage.key("escape");
    };
    hints("/", "12-commands", &mut stage);
    hints("@cart", "12-files", &mut stage);
    stage.with(|shell, _, cx| shell.model.update(cx, |m, cx| m.go(Page::New, cx)));
    hints("/r", "12-new", &mut stage);
    stage.click(150., 158., MouseButton::Left);
    let files = [
        "plan.md",
        "crates/feed/icons/a-long-name-of-a-file-that-is-attached.svg",
    ];
    let paths: Vec<std::path::PathBuf> = files.iter().map(|f| rig.root.join(f)).collect();
    for path in &paths {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x").unwrap();
    }
    stage.with(|shell, _, cx| shell.composer.update(cx, |c, cx| c.attach(&paths, cx)));
    stage.shot("11-files");
}

/// What stands beside the conversation, over a repository of its own.
fn beside(folder: String) {
    let rig = rig::Rig::new("beside", rig::USUAL);
    let shop = rig.root.join("work/shop");
    let git = |args: &[&str]| {
        let mut git = std::process::Command::new("git");
        for (name, value) in [("NAME", "kim"), ("EMAIL", "kim@shop.test")] {
            git.env(format!("GIT_AUTHOR_{name}"), value);
            git.env(format!("GIT_COMMITTER_{name}"), value);
        }
        git.env("GIT_CONFIG_GLOBAL", "/dev/null");
        let done = git.arg("-C").arg(&shop).args(args).output().unwrap();
        assert!(done.status.success(), "{args:?}: {done:?}");
    };
    let write = |file: &str, text: &str| {
        let file = shop.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    let cart = |total: &str| {
        let head = "//! The cart of a visitor.\n\nuse std::collections::BTreeMap;\n\n";
        let items: String = (1..30)
            .map(|n| format!("    /// The field number {n}.\n    pub field_{n}: u32,\n"))
            .collect();
        format!(
            "{head}pub struct Cart {{\n{items}}}\n\nimpl Cart {{\n    /// With the delivery.\n    pub fn total(&self) -> u32 {{\n{total}    }}\n}}\n"
        )
    };
    std::fs::create_dir_all(&shop).unwrap();
    git(&["init", "-q", "-b", "main"]);
    write(
        "src/cart.rs",
        &cart("        self.field_1 + self.field_2\n"),
    );
    write("src/old.rs", "pub fn gone() {}\n");
    write("web/page.ts", "export const title = \"Shop\";\n");
    git(&["add", "."]);
    git(&["commit", "-qm", "The shop"]);
    git(&["switch", "-qc", "delivery"]);
    write(
        "web/page.ts",
        "export const title = \"The shop\";\nexport const lang = \"en\";\n",
    );
    git(&["commit", "-qam", "The title of the page"]);
    let total = "        let goods = self.field_1 + self.field_2;\n        // A sum over the limit is delivered for nothing, whatever the weight of the parcel and however far it goes.\n        goods + self.delivery(goods)\n";
    write("src/cart.rs", &cart(total));
    write(
        "src/delivery/price.rs",
        "/// In cents.\npub const PRICE: u32 = 490;\n",
    );
    write("Cargo.lock", "version = 4\n");
    std::fs::remove_file(shop.join("src/old.rs")).unwrap();
    std::fs::copy(
        "assets/icons/herdr-ui-icon-clean.png",
        shop.join("web/logo.png"),
    )
    .unwrap();
    let mut stage = Stage::new(&rig, folder);
    stage.till("the agents", |m| m.desk.agents.len() == 16);
    let shop = shop.to_string_lossy().into_owned();
    stage.with(|shell, _, cx| {
        shell.model.update(cx, |model, cx| {
            model.desk.kept.folder = shop;
            cx.notify();
        })
    });
    stage.send("count 3 steps");
    stage.till("the answer", |m| {
        m.here().is_some_and(|o| o.head.status == Status::Idle)
            && m.desk.open().is_some_and(|r| r.status == Status::Idle)
    });
    if is("--files") {
        return files(&mut stage, &rig.root.join("work/shop"));
    }
    if is("--papers") {
        let from = std::env::args().skip_while(|a| a != "--papers").nth(1);
        let from = std::path::PathBuf::from(from.expect("a folder with files"));
        return papers(&mut stage, &from, &rig.root.join("work/shop"));
    }
    stage.key(if cfg!(target_os = "macos") {
        "cmd-shift-g"
    } else {
        "ctrl-shift-g"
    });
    stage.wait(700);
    stage.shot("1-changes");
    let left = MouseButton::Left;
    let words = |words: &str, stage: &mut Stage| {
        for letter in words.chars() {
            let key = if letter == ' ' {
                "space".to_owned()
            } else {
                letter.to_string()
            };
            stage.key(&key);
        }
    };
    stage.click(900., 161., left);
    stage.wait(300);
    stage.hover(800., 400.);
    stage.shot("2-diff");
    stage.click(700., 400., left);
    words("why without a limit", &mut stage);
    stage.shot("3-field");
    stage.key("enter");
    stage.shot("4-card");
    stage.click(750., 66., left);
    stage.shot("5-view");
    stage.key("escape");
    stage.click(900., 245., left);
    stage.wait(500);
    stage.shot("6-picture");
    stage.click(900., 161., MouseButton::Right);
    stage.shot("7-menu");
    stage.key("escape");
    stage.with(|shell, _, cx| {
        shell.model.update(cx, |model, cx| {
            (model.desk.kept.list_hidden, model.desk.kept.panel.code) = (true, 800.);
            model.turn_panel(desk::Tab::Changes, cx);
            model.turn_panel(desk::Tab::Changes, cx);
        })
    });
    stage.wait(100);
    stage.shot("8-wide");
    stage.click(1155., 66., left);
    stage.click(1123., 66., left);
    stage.wait(500);
    stage.shot("9-row");
}

const NOTES: &str = "---\ntitle: Delivery\n---\n\n# Delivery\n\nThe price is in [the code](src/delivery/price.rs:2), and *not* in the `config`.\n\n## What is left\n\n- [x] The price\n- [ ] The limit, with **no** exceptions for orders that weigh more than thirty kilograms\n- [ ] The words on the page\n\n| Country | Price | Days |\n|---|---:|---|\n| Here | 4.90 | 2 |\n| Next door | 9.90 | 5 |\n\n```rust\npub const PRICE: u32 = 490;\n```\n\n> Whoever changes the price tells the shop.\n\n![The sign](web/logo.png)\n";

/// The tree, and the files opened from it.
fn files(stage: &mut Stage, shop: &std::path::Path) {
    std::fs::write(shop.join("notes.md"), NOTES).unwrap();
    std::fs::write(shop.join(".gitignore"), "target\n").unwrap();
    std::fs::create_dir_all(shop.join("target/debug")).unwrap();
    let mac = |key: &str| match cfg!(target_os = "macos") {
        true => format!("cmd-{key}"),
        false => format!("ctrl-{key}"),
    };
    let open = |stage: &mut Stage, path: &str, lines| {
        stage.with(|shell, _, cx| {
            shell
                .model
                .update(cx, |m, cx| m.open_file(path, lines, None, cx))
        });
        stage.wait(700);
    };
    let words = |stage: &mut Stage, words: &str| {
        for letter in words.chars() {
            let key = match letter {
                ' ' => "space".to_owned(),
                _ => letter.to_string(),
            };
            stage.key(&key);
        }
    };
    stage.key(&mac("shift-e"));
    stage.wait(500);
    open(stage, "src/delivery", None);
    stage.shot("1-tree");
    open(stage, "src/cart.rs", Some((67, 68)));
    stage.hover(800., 400.);
    stage.shot("2-source");
    stage.key(&mac("shift-m"));
    words(stage, "why without a limit");
    stage.shot("3-field");
    stage.key("enter");
    stage.wait(100);
    let left = MouseButton::Left;
    stage.click(900., 500., left);
    words(stage, "x");
    std::fs::write(shop.join("src/cart.rs"), "pub struct Cart;\n").unwrap();
    stage.wait(1200);
    stage.shot("4-conflict");
    open(stage, "notes.md", None);
    stage.shot("5-page");
    stage.key(&mac("p"));
    words(stage, "price");
    stage.wait(800);
    stage.shot("6-search");
    open(stage, "web/logo.png", None);
    stage.wait(300);
    stage.shot("7-picture");
    stage.with(|shell, _, cx| {
        shell.model.update(cx, |model, cx| {
            (model.desk.kept.list_hidden, model.desk.kept.panel.code) = (true, 800.);
            cx.notify();
        })
    });
    open(stage, "src/delivery/price.rs", None);
    stage.shot("8-wide");
}

/// Documents beside the conversation, each as it opens.
fn papers(stage: &mut Stage, from: &std::path::Path, shop: &std::path::Path) {
    let names = std::fs::read_dir(from).unwrap().flatten();
    let mut names: Vec<_> = names
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    names.sort();
    for name in names {
        std::fs::copy(from.join(&name), shop.join(&name)).unwrap();
        stage.with(|shell, _, cx| {
            shell
                .model
                .update(cx, |m, cx| m.open_file(&name, None, None, cx))
        });
        stage.wait(1_500);
        if name.ends_with(".csv") {
            // Sorted, with a cell open.
            stage.click(1_000., 100., MouseButton::Left);
            stage.wait(100);
            stage.click(800., 200., MouseButton::Left);
            stage.wait(100);
        }
        stage.shot(&name.replace('.', "-"));
    }
}

/// The list in all its looks, over an engine that says only this.
fn lists(folder: String) {
    const HOUR: Time = 3_600_000;
    let (heard, words) = channel();
    let mut stage = Stage::over(|_| 0, words, folder);
    let now = feed::now();
    let row = |n: Time, agent: &str, project: &str, title: &str, branch: &str| Row {
        chat: format!("c{n}"),
        agent: agent.into(),
        folder: project.into(),
        project: project.into(),
        checkout: project.into(),
        branch: Some(branch.into()),
        title: Title::Words(title.into()),
        opened: 100 - n,
        updated: now - n * n * HOUR,
        ..Row::default()
    };
    let (shop, site, kit) = ("/w/shop", "/w/site-builder", "/w/paper-kit");
    let rows = vec![
        Row {
            pinned: 1,
            ..row(0, "claude", shop, "The plan of the release", "main")
        },
        Row {
            status: Status::Working,
            checkout: "/w/shop-delivery".into(),
            ..row(
                1,
                "claude",
                shop,
                "Delivery times on the checkout page",
                "delivery-times",
            )
        },
        Row {
            status: Status::Blocked,
            line: "May I run the migration on the test server?".into(),
            ..row(2, "codex", shop, "Orders without an address", "orders")
        },
        Row {
            ended: Ended::Done,
            unread: true,
            line: "The header no longer jumps: the font is loaded before the page is drawn.".into(),
            ..row(
                3,
                "claude",
                site,
                "The header jumps while the page loads",
                "main",
            )
        },
        Row {
            ended: Ended::Broken,
            unread: true,
            line: "The connection to the model was lost".into(),
            ..row(4, "codex", site, "A test for every form", "forms")
        },
        Row {
            going: Some("cargo test --workspace".into()),
            ..row(5, "claude", kit, "Rounded corners of the cards", "main")
        },
        Row {
            live: Some(Live {
                app: "cli".into(),
                busy: false,
            }),
            ..row(6, "claude", kit, "Which paper sizes are missing", "main")
        },
        row(
            9,
            "codex",
            "/w/notes",
            "What to read about typography",
            "main",
        ),
        row(14, "claude", shop, "Prices with and without tax", "main"),
    ];
    let agent = |id: &str, name: &str| {
        News::Agent(AgentRow {
            agent: id.into(),
            acp: None,
            name: name.into(),
            installed: true,
            can: Can::default(),
            models: vec![],
            usual: talk::Settings::default(),
        })
    };
    let past = |n: Time, title: &str, project: &str, chat: Option<&str>| Past {
        agent: ["claude", "codex"][n as usize % 2].into(),
        session: n.to_string(),
        folder: project.into(),
        project: project.into(),
        title: title.into(),
        updated: now - n * n * 9 * HOUR,
        chat: chat.map(str::to_owned),
        live: (n == 2).then(|| Live {
            app: "orca".into(),
            busy: false,
        }),
        ..Past::default()
    };
    let found = vec![
        past(0, "Delivery times on the checkout page", shop, Some("c1")),
        past(1, "Orders without an address", shop, Some("c2")),
        past(2, "The shop sends two letters for one order", shop, None),
        past(3, "Photographs of the shop in one size", site, None),
        past(5, "A shorter way to the shop's cart", site, None),
    ];
    let projects = Projects {
        pinned: vec![shop.into()],
        used: vec![("/w/atlas".into(), now), ("/w/old/shop".into(), now)],
        ..Projects::default()
    };
    let all = [
        Word::Here,
        Word::News(agent("claude", "Claude Code")),
        Word::News(agent("codex", "Codex")),
        Word::News(News::Projects(projects)),
        Word::News(News::Rows {
            revision: [0; 2],
            rows,
            gone: vec![],
        }),
    ];
    all.into_iter().for_each(|w| heard.send(w).unwrap());
    stage.till("the rows", |m| m.desk.rows().len() == 9);
    stage.with(|shell, _, cx| {
        let page = Page::Chat("c1".into());
        shell.model.update(cx, |model, cx| model.go(page, cx))
    });
    for look in desk::ready() {
        stage.with(|shell, _, cx| {
            shell.model.update(cx, |model, cx| {
                model.change_list(
                    |desk| {
                        let shape = &mut desk.kept.list.shape;
                        *shape = look.of(*shape);
                    },
                    cx,
                )
            })
        });
        stage.shot(&format!("20-{}", look.id));
    }
    stage.click(252., 60., MouseButton::Left);
    stage.shot("21-look");
    stage.click(60., 262., MouseButton::Left);
    stage.shot("21-look-all");
    stage.key("escape");
    stage.click(100., 60., MouseButton::Left);
    for letter in "shop".chars() {
        stage.key(&letter.to_string());
    }
    heard
        .send(Word::News(News::Past {
            words: "shop".into(),
            found,
            looking: true,
        }))
        .unwrap();
    stage.wait(200);
    stage.shot("22-search");
    stage.key("escape");
    stage.key(if cfg!(target_os = "macos") {
        "cmd-/"
    } else {
        "ctrl-?"
    });
    stage.shot("23-keys");
    stage.key("escape");
    stage.with(|shell, _, cx| shell.model.update(cx, |m, cx| m.go(Page::New, cx)));
    stage.click(410., 450., MouseButton::Left);
    stage.shot("24-projects");
}

/// Conversations of the last days, for the tokens of the week.
fn records(root: &std::path::Path) {
    let folder = root.join("home/.claude/projects/-w-shop");
    std::fs::create_dir_all(&folder).unwrap();
    let line = |(n, tokens): (u64, u64)| {
        let at = std::time::SystemTime::now() - Duration::from_secs(n * 86_400);
        let at = jiff::Timestamp::try_from(at).unwrap();
        format!(
            "{{\"type\":\"assistant\",\"timestamp\":\"{at}\",\"message\":{{\"id\":\"m{n}\",\"usage\":{{\"output_tokens\":{tokens}}}}}}}\n"
        )
    };
    let days = [
        (0, 4_200_000),
        (1, 31_000_000),
        (2, 9_000_000),
        (4, 600_000),
        (5, 18_000_000),
    ];
    let lines: String = days.into_iter().map(line).collect();
    std::fs::write(folder.join("a.jsonl"), lines).unwrap();
}

fn idle_with_queue(m: &Model) -> bool {
    m.here().is_some_and(|o| o.head.status == Status::Idle)
}
