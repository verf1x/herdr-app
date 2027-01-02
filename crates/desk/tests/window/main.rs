//! The window as the person meets it: keys and presses go in, requests to the
//! engine come out. The engine is played by the test; in `whole` it is real.

mod access;
mod back;
mod cards;
mod changes;
mod chips;
mod consoles;
mod delegate;
mod documents;
mod drafts;
mod field;
mod files;
mod guests;
mod inbox;
mod limits;
mod live;
mod notifications;
mod pages;
mod pair;
mod picture;
#[cfg(unix)]
mod ports;
mod project_settings;
mod prompts;
mod queue_wait;
mod reading;
mod remote;
mod replies;
mod restore;
mod secrets;
mod sections;
mod seek;
mod share;
mod shortcuts;
mod sidebar;
mod slash;
mod snapshots;
mod storage;
mod titles;
mod tools;
mod updates;
#[cfg(unix)]
mod whole;
mod work;
mod workspace;
mod worktrees;

use client::Word;
use desk::{Desk, Model, Page, Shell, keys, ready};
use feed::look::Look;
use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use talk::wire::*;
use talk::*;

type Asked = Rc<RefCell<Vec<Request>>>;

/// All windows in a process share the language. A renamed child test
/// must fail here even though libtest exits successfully for zero tests.
fn private_language_test(name: &str) {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .env_remove("HERDR_NATIVE_LANG")
        .args(["--exact", name, "--ignored", "--nocapture", "--color=never"])
        .output()
        .unwrap();
    assert!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|line| line.starts_with("test result: ok. 1 passed; 0 failed;")),
        "{name} {output:?}"
    );
}

fn initial_look() -> Look {
    if std::env::var_os("HERDR_TEST_DARK").is_some() {
        Look::dark()
    } else {
        Look::light()
    }
}

struct Scene {
    cx: VisualTestContext,
    shell: Entity<Shell>,
    asked: Asked,
    last: Rc<std::cell::Cell<u64>>,
    watch: Rc<std::cell::Cell<u64>>,
    ahead: Rc<std::cell::Cell<u64>>,
}

fn row(chat: &str, opened: Time, status: Status) -> Row {
    Row {
        chat: chat.into(),
        agent: "claude".into(),
        folder: "/w/shop".into(),
        project: "/w/shop".into(),
        title: Title::Words(format!("thread {chat}")),
        status,
        turn: 7,
        opened,
        updated: opened,
        ..Row::default()
    }
}

fn agent(id: &str) -> AgentRow {
    let model = |id: &str, efforts: &[&str]| talk::Model {
        id: id.into(),
        name: id.into(),
        efforts: efforts.iter().map(|e| e.to_string()).collect(),
        ..talk::Model::default()
    };
    AgentRow {
        agent: id.into(),
        acp: None,
        name: id.into(),
        installed: true,
        can: Can {
            steer: true,
            go_back: true,
            compact_instructions: id == "claude",
            reset_speed: id == "codex",
            plan_reset: PlanReset::builtin(id),
            review: id == "codex",
            titles: id == "codex",
            mark: '/',
            ..Can::default()
        },
        usual: Settings::default(),
        models: vec![model("big", &["low", "high"]), model("small", &[])],
    }
}

fn message(id: &str, text: &str) -> Message {
    Message {
        id: id.into(),
        text: text.into(),
        ..Message::default()
    }
}

fn leave(id: &str) -> Ask {
    let act = Act::Run {
        command: "rm x".into(),
        about: String::new(),
    };
    Ask {
        id: id.into(),
        from: None,
        what: AskWhat::Leave {
            act,
            edits: vec![],
            why: String::new(),
            always: None,
            only_no: false,
            choices: vec![],
            rights: vec![],
        },
    }
}

impl Scene {
    /// A window over an engine with two agents and these threads.
    fn new(cx: &mut TestAppContext, file: Option<PathBuf>, rows: Vec<Row>) -> Self {
        let mut scene = Self::starting(cx, file);
        scene.hear(vec![
            Word::Here,
            Word::News(News::Agent(agent("claude"))),
            Word::News(News::Agent(agent("codex"))),
            Word::News(News::Rows {
                revision: [0; 2],
                rows,
                gone: vec![],
            }),
        ]);
        scene
    }

    fn starting(cx: &mut TestAppContext, file: Option<PathBuf>) -> Self {
        let asked = Asked::default();
        cx.update(|cx| {
            gpui_base::init(cx);
            keys(None, cx);
            initial_look().install(cx);
        });
        let to = asked.clone();
        let last = Rc::new(std::cell::Cell::new(0));
        let sent = last.clone();
        let watch = Rc::new(std::cell::Cell::new(0));
        let followed = watch.clone();
        let ahead = Rc::new(std::cell::Cell::new(0));
        let prepared = ahead.clone();
        let next = std::cell::Cell::new(0);
        let model = cx.new(|cx| {
            Model::new(
                move |r| {
                    let id = next.get() + 1;
                    next.set(id);
                    if matches!(r, Request::Watch { .. } | Request::WatchFrom { .. }) {
                        followed.set(id);
                    }
                    if matches!(r, Request::Ahead { .. }) {
                        prepared.set(id);
                    }
                    if matches!(
                        r,
                        Request::New { .. }
                            | Request::Send { .. }
                            | Request::Schedule { .. }
                            | Request::JoinQueue { .. }
                            | Request::SendEarly { .. }
                            | Request::Goal { .. }
                            | Request::Review {
                                action: talk::review::Action::RewindApply { .. },
                                ..
                            }
                            | Request::Copy { .. }
                            | Request::Rewrite { .. }
                            | Request::Unqueue { .. }
                            | Request::EditQueue { .. }
                            | Request::Clear { .. }
                            | Request::Rename { .. }
                            | Request::RenameIf { .. }
                            | Request::SuggestTitle { .. }
                            | Request::Secret { .. }
                            | Request::Remember { .. }
                            | Request::History { .. }
                            | Request::Reopen { .. }
                            | Request::Project { .. }
                            | Request::Recover { .. }
                            | Request::Close { .. }
                            | Request::StopAndClose { .. }
                            | Request::CloseIf { .. }
                            | Request::Stop { .. }
                            | Request::ResumeInterrupted { .. }
                            | Request::Pass { .. }
                            | Request::Answer { .. }
                            | Request::AnswerFiles { .. }
                    ) {
                        sent.set(id);
                    }
                    to.borrow_mut().push(r);
                    id
                },
                file,
                cx,
            )
        });
        let window = cx.add_window(|window, cx| Shell::new(model, window, cx));
        let shell = window.root(cx).unwrap();
        let cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        Self {
            cx,
            shell,
            asked,
            last,
            watch,
            ahead,
        }
    }

    /// Draw after advancing the GPUI clock. A real-time sleep alone leaves
    /// controls outside the visible part of an opening card in these tests.
    fn frame(&mut self, ms: u64) {
        self.pass(ms);
        self.cx.update(|w, _| w.refresh());
        self.cx.run_until_parked();
    }

    fn hear(&mut self, words: Vec<Word>) {
        let model = self.shell.read_with(&self.cx, |s, _| s.model.clone());
        self.cx
            .update(|_, cx| model.update(cx, |model, cx| model.hear(words, cx)));
        self.cx.run_until_parked();
    }

    /// The engine tells a chat whole.
    fn tell(&mut self, chat: &str, head: Head) {
        let news = News::Chat {
            chat: chat.into(),
            start: 0,
            items: vec![],
            head: Box::new(head),
        };
        self.hear(vec![Word::News(news)]);
    }

    /// A thread on the screen with this going on in it.
    fn with(cx: &mut TestAppContext, head: Head) -> Self {
        let mut scene = Self::new(cx, None, vec![row("a", 1, head.status)]);
        scene.go(Page::Chat("a".into()));
        scene.tell("a", head);
        scene.asked.take();
        scene
    }

    fn front(&mut self, front: bool) {
        let model = self.shell.read_with(&self.cx, |s, _| s.model.clone());
        self.cx
            .update(|_, cx| model.update(cx, |model, cx| model.in_front(front, cx)));
        self.cx.run_until_parked();
    }

    fn go(&mut self, page: Page) {
        let model = self.shell.read_with(&self.cx, |s, _| s.model.clone());
        self.cx
            .update(|_, cx| model.update(cx, |model, cx| model.go(page, cx)));
        self.cx.run_until_parked();
    }

    /// Named as on a Mac, pressed as on the system the test runs on.
    fn keys(&mut self, keys: &str) {
        let here = |key: &str| match key {
            _ if cfg!(target_os = "macos") => key.to_owned(),
            "cmd-w" | "cmd-n" | "cmd-b" | "cmd-k" | "cmd-f" => key.replace("cmd", "ctrl-shift"),
            "cmd-shift-t" => "alt-shift-t".into(),
            "cmd-up" => "ctrl-home".into(),
            _ => key.replace("cmd", "ctrl"),
        };
        let keys: Vec<String> = keys.split(' ').map(here).collect();
        self.cx.simulate_keystrokes(&keys.join(" "));
        self.cx.run_until_parked();
    }

    fn saved_chat(cx: &mut TestAppContext, dir: &tempfile::TempDir) -> Self {
        let path = dir.path().join("window.json");
        let mut scene = Self::new(cx, Some(path), vec![row("a", 1, Status::Idle)]);
        scene.go(Page::Chat("a".into()));
        scene.tell("a", Head::default());
        scene
    }

    fn chose_file(&mut self, path: &str) {
        self.cx
            .simulate_path_prompt_response(|_| Some(vec![path.into()]));
        self.cx.run_until_parked();
    }

    fn write(&mut self, text: &str) {
        self.cx.simulate_input(text);
        self.cx.run_until_parked();
    }

    fn press(&mut self, what: &'static str) {
        let bounds = self.cx.debug_bounds(what);
        let bounds = bounds.unwrap_or_else(|| panic!("{what} is not on the screen"));
        self.cx
            .simulate_click(bounds.center(), Modifiers::default());
        self.cx.run_until_parked();
    }

    /// With the right button.
    fn press_right(&mut self, what: &'static str) {
        let at = self.cx.debug_bounds(what).unwrap().center();
        let (right, none) = (gpui::MouseButton::Right, Modifiers::default());
        self.cx.simulate_mouse_down(at, right, none);
        self.cx.simulate_mouse_up(at, right, none);
        self.cx.run_until_parked();
        assert!(self.model(|m| m.menu.is_some()));
    }

    /// Rows of the engine that are new or changed.
    fn rows(&mut self, rows: Vec<Row>, gone: &[&str]) {
        let gone = gone.iter().map(|c| c.to_string()).collect();
        self.hear(vec![Word::News(News::Rows {
            revision: [0; 2],
            rows,
            gone,
        })]);
    }

    fn sees(&mut self, what: &'static str) -> bool {
        self.cx.debug_bounds(what).is_some()
    }

    fn field(&self) -> String {
        self.shell
            .read_with(&self.cx, |s, cx| s.composer.read(cx).draft(cx).text)
    }

    fn model<R>(&self, read: impl FnOnce(&Model) -> R) -> R {
        self.shell
            .read_with(&self.cx, |s, cx| read(s.model.read(cx)))
    }

    fn desk<R>(&self, read: impl FnOnce(&Desk) -> R) -> R {
        self.model(|m| read(&m.desk))
    }

    /// What was asked of the engine since the last time.
    fn asked(&mut self) -> Vec<Request> {
        self.asked
            .take()
            .into_iter()
            .filter(|r| !matches!(r, Request::Viewing { .. } | Request::Branches { .. }))
            .collect()
    }

    fn sent(&mut self) -> Vec<(String, bool)> {
        let sent = |r| match r {
            Request::Send { message, now, .. } => Some((message.text, now)),
            _ => None,
        };
        self.asked().into_iter().filter_map(sent).collect()
    }

    fn answers(&mut self) -> Vec<Answer> {
        let answer = |r| match r {
            Request::Answer { answer, .. } => Some(answer),
            _ => None,
        };
        self.asked().into_iter().filter_map(answer).collect()
    }
}

/// A press on a card counts only when the card has stood a moment.
fn look_at_the_card() {
    std::thread::sleep(Duration::from_millis(360));
}

#[gpui::test]
fn changing_agent_never_answers_a_permission_by_accident(cx: &mut TestAppContext) {
    let mut scene = Scene::with(
        cx,
        Head {
            status: Status::Blocked,
            asks: vec![leave("1")],
            ..Head::default()
        },
    );
    scene.press("agent");
    scene.press("line-1");
    scene.write("look over this");
    scene.keys("enter");
    let sent = scene.asked();
    assert!(sent.iter().any(|r|matches!(r,Request::Pass{next,message,..} if next.agent=="codex" && message.text=="look over this")));
    assert!(!sent.iter().any(|r| matches!(r, Request::Answer { .. })));
}

#[gpui::test]
fn changing_agent_waits_for_a_message_and_can_be_cancelled(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.write("continue");
    scene.press("attach");
    scene.press("agent");
    scene.press("line-1");
    assert_eq!(scene.field(), "continue");
    assert!(scene.cx.debug_bounds("next-agent").is_some());
    assert_eq!(scene.desk(|d| d.open().unwrap().agent.clone()), "claude");
    scene.frame(200);
    scene.press("keep-agent");
    assert!(scene.cx.debug_bounds("next-agent").is_none());
    scene.chose_file("/w/shop/cart.txt");
    assert!(scene.desk(|d| d.draft().files.is_empty()));
    assert_eq!(
        scene.desk(|d| d.agent_here().unwrap().agent.clone()),
        "claude"
    );
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Pass { .. } | Request::Set { .. }))
    );
    scene.press("agent");
    scene.press("line-1");
    scene.keys("enter");
    assert!(scene.asked().iter().any(|r|matches!(r,Request::Pass{chat,message,next} if chat=="a" && next.agent=="codex" && message.text=="continue" && next.settings.access==Some(Access::Ask))));
    let mut now = row("a", 1, Status::Working);
    now.agent = "codex".into();
    scene.hear(vec![Word::News(News::Rows {
        revision: [0; 2],
        rows: vec![now],
        gone: vec![],
    })]);
    assert!(scene.cx.debug_bounds("next-agent").is_none());
}

#[gpui::test]
fn acp_picker_preserves_a_draft_and_filters_access(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    let mut row = agent("dsh");
    row.acp = Some(Box::new(AcpInfo {
        modes: vec![Access::Edits, Access::Plan, Access::Full],
        install: "install dsh".into(),
        site: String::new(),
        minimum: String::new(),
        login: vec![],
        resume: vec![],
    }));
    scene.hear(vec![Word::News(News::Agent(row))]);
    scene.write("look");
    scene.press("agent");
    scene.press("line-2");
    assert_eq!(scene.desk(|d| d.agent_here().unwrap().agent.clone()), "dsh");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r,Request::Commands{agent,model:None,..} if agent=="dsh"))
    );
    scene.press("access");
    scene.press("line-1");
    assert_eq!(scene.desk(|d| d.settings().access), Some(Access::Plan));
    assert_eq!(scene.field(), "look");
    scene
        .cx
        .executor()
        .advance_clock(Duration::from_millis(350));
    scene.cx.run_until_parked();
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Ahead { .. }))
    );
    scene.cx.executor().advance_clock(Duration::from_millis(50));
    scene.cx.run_until_parked();
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r,Request::Ahead{agent,..} if agent=="dsh"))
    );
    scene.keys("enter");
    assert!(scene.asked().iter().any(|r|matches!(r,Request::New{agent,settings,..} if agent=="dsh" && settings.access==Some(Access::Plan))));
}

#[gpui::test]
fn failed_start_belongs_to_the_same_draft_and_agent(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.write("check shop");
    scene.pass(400);
    let chat = scene
        .asked()
        .into_iter()
        .find_map(|r| match r {
            Request::Ahead { chat, .. } => Some(chat),
            _ => None,
        })
        .unwrap();
    let fail = |chat| {
        Word::News(News::StartFailed {
            chat,
            problem: Problem {
                why: Why::NoFolder,
                text: "/w/shop".into(),
            },
        })
    };
    scene.hear(vec![fail("old".into())]);
    assert!(!scene.sees("start-error"));
    scene.hear(vec![fail(chat.clone())]);
    assert!(scene.sees("start-error"));
    assert_eq!(scene.field(), "check shop");
    scene.hear(vec![Word::News(News::StartFailed {
        chat: chat.clone(),
        problem: Problem {
            why: Why::Other,
            text: "process could not start".into(),
        },
    })]);
    assert!(scene.sees("start-error"));
    let at = scene.cx.debug_bounds("start-error").unwrap().center();
    scene.cx.simulate_mouse_move(at, None, Modifiers::default());
    scene.frame(850);
    assert!(scene.sees("tip: process could not start"));
    assert_eq!(scene.field(), "check shop");
    scene.press("agent");
    scene.press("line-1");
    assert!(!scene.sees("start-error"));
    scene.hear(vec![fail(chat)]);
    assert!(!scene.sees("start-error"));
    scene.keys("enter");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Send { message, .. } if message.text=="check shop"))
    );
}

#[gpui::test]
fn the_first_message_makes_a_thread(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.asked();
    // The field has the keyboard from the start.
    scene.write("fix the login");
    scene.keys("shift-enter");
    scene.write("and the form");
    scene.press("agent");
    scene.press("line-1");
    assert_eq!(scene.field(), "fix the login\nand the form");
    scene.keys("enter enter");
    let asked = scene.asked();
    let [
        Request::New {
            chat,
            agent,
            folder,
            ..
        },
        Request::Send { message, .. },
        Request::Watch { chat: watched },
    ] = &asked[..]
    else {
        panic!("{asked:#?}");
    };
    assert_eq!(
        (agent.as_str(), folder.as_str(), watched),
        ("codex", "/w/shop", chat)
    );
    assert_eq!(message.text, "fix the login\nand the form");
    assert_eq!(
        (scene.field().as_str(), scene.desk(|d| d.page.clone())),
        ("", Page::Chat(chat.clone()))
    );
    // Its row stands on top before the engine has said a word.
    assert_eq!(
        scene.desk(|d| d.rows()[0].title.clone()),
        Title::Words("fix the login …".into())
    );
    let feed = |scene: &Scene| {
        scene.shell.read_with(&scene.cx, |s, cx| {
            s.model.read(cx).here().unwrap().feed.clone()
        })
    };
    let pending = feed(&scene);
    assert!(!pending.read_with(&scene.cx, |f, _| f.is_empty()));
    assert_eq!(
        scene.model(|m| m.here().unwrap().head.queue[0].id.clone()),
        message.id
    );
    let item = Item {
        id: message.id.clone(),
        at: 1,
        end: None,
        over: false,
        body: Body::User(Said {
            transition: None,
            text: message.text.clone(),
            files: vec![],
            mid: false,
            reached: Reached::Taken,
            turn: None,
        }),
    };
    scene.hear(vec![Word::News(News::Chat {
        chat: chat.clone(),
        start: 0,
        items: vec![item],
        head: Box::default(),
    })]);
    assert!(scene.model(|m| m.here().unwrap().head.queue.is_empty()));
    feed(&scene).read_with(&scene.cx, |f, _| {
        assert_eq!(f.rows().item(0).unwrap().id, message.id);
        assert!(f.rows().item(1).is_none());
    });
}

#[gpui::test]
fn a_mid_turn_message_loses_the_clock_on_the_receipt(cx: &mut TestAppContext) {
    let mut scene = Scene::with(
        cx,
        Head {
            status: Status::Working,
            ..Default::default()
        },
    );
    scene.adapter(true);
    let updates = |reached| {
        Word::News(News::Update {
            chat: "a".into(),
            update: Box::new(Update {
                items: vec![(
                    0,
                    Item {
                        id: "mid".into(),
                        at: 1,
                        end: None,
                        over: false,
                        body: Body::User(Said {
                            transition: None,
                            text: "check cart".into(),
                            files: vec![],
                            mid: true,
                            reached,
                            turn: None,
                        }),
                    },
                )],
                ..Default::default()
            }),
        })
    };
    for look in [Look::light(), Look::dark()] {
        scene.cx.update(|w, cx| {
            look.install(cx);
            w.refresh()
        });
        scene.hear(vec![updates(Reached::Sent)]);
        assert!(scene.sees("late-mid") && scene.sees("said-mid"));
        scene.hover("late-mid");
        scene.frame(850);
        assert!(scene.sees("tip: It reads between its steps: a long command holds it up"));
        assert_eq!(
            scene.control("The agent hasn't read it yet")["aria"]["description"],
            "It reads between its steps: a long command holds it up"
        );
        scene.hear(vec![updates(Reached::Unsure)]);
        scene.frame(100);
        assert!(!scene.sees("tip: It reads between its steps: a long command holds it up"));
        assert!(!scene.sees("late-mid") && scene.sees("unsure-mid"));
        scene.hover("unsure-mid");
        scene.frame(850);
        assert!(scene.sees("tip: Wait for an answer or stop the agent before sending again"));
        assert_eq!(
            scene.control("It is not known whether the agent got it")["aria"]["description"],
            "Wait for an answer or stop the agent before sending again"
        );
        scene.hear(vec![updates(Reached::Taken)]);
        scene.frame(100);
        assert!(!scene.sees("tip: Wait for an answer or stop the agent before sending again"));
        assert!(!scene.sees("unsure-mid") && scene.sees("said-mid"));
    }
}

#[gpui::test]
fn a_message_waits_for_the_end_of_the_turn_or_goes_into_it(cx: &mut TestAppContext) {
    let head = Head {
        status: Status::Working,
        queue: vec![message("q1", "first"), message("q2", "second")],
        ..Head::default()
    };
    let mut scene = Scene::with(cx, head);
    scene.write("later");
    scene.keys("enter");
    scene.write("now");
    scene.keys("cmd-enter");
    scene.write("in the turn");
    scene.press("at-once");
    scene.write("later too");
    scene.press("send");
    assert_eq!(
        scene.sent(),
        [
            ("later".into(), false),
            ("now".into(), true),
            ("in the turn".into(), true),
            ("later too".into(), false)
        ]
    );
    // With an empty field: the first of those that wait.
    scene.keys("cmd-enter");
    let deliver = |id: &str| Request::Deliver {
        chat: "a".into(),
        message: id.into(),
        turn: 7,
        target: None,
    };
    assert_eq!(scene.asked(), [deliver("q1")]);
    scene.press("now-1");
    assert_eq!(scene.asked(), [deliver("q2")]);
    scene.write("mine");
    scene.press("edit-0");
    let gone = |r: &Request| matches!(r, Request::EditQueue { message, .. } if message == "q1");
    assert!(scene.asked().iter().any(gone));
    assert_eq!(scene.field(), "mine");
    scene.hear(vec![Word::News(News::Reply {
        to: scene.last.get(),
        error: None,
    })]);
    assert_eq!(scene.field(), "first\n\nmine");
}

#[gpui::test]
fn a_long_queue_warns_before_interrupting_and_sends_only_the_selected_id(cx: &mut TestAppContext) {
    let mut scene = Scene::with(
        cx,
        Head {
            status: Status::Working,
            queue: (0..24)
                .map(|i| message(&format!("q{i}"), "review"))
                .collect(),
            ..Head::default()
        },
    );
    let mut chat = row("a", 1, Status::Working);
    chat.recipients.insert(
        "q1".into(),
        NextAgent {
            agent: "codex".into(),
            ..Default::default()
        },
    );
    scene.rows(vec![chat], &[]);
    scene.adapter(true);
    scene.asked();
    for look in [Look::light(), Look::dark()] {
        scene.cx.update(|w, cx| {
            look.install(cx);
            w.refresh()
        });
        scene.cx.run_until_parked();
        assert_eq!(
            scene.cx.debug_bounds("tray").unwrap().size.height,
            gpui::px(330.)
        );
        scene.control("Send now: the current work stops");
        scene.press("now-1");
        assert_eq!(
            scene.asked(),
            [Request::Deliver {
                chat: "a".into(),
                message: "q1".into(),
                turn: 7,
                target: Some("codex".into())
            }]
        );
        let at = scene.cx.debug_bounds("tray").unwrap().center();
        let top = |scene: &mut Scene| scene.cx.debug_bounds("queued-0").unwrap().origin.y;
        let before = top(&mut scene);
        for amount in [-240., 240.] {
            scene.cx.simulate_event(gpui::ScrollEvent {
                position: at,
                delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(amount))),
                ..Default::default()
            });
            scene.cx.run_until_parked();
            if amount < 0. {
                assert!(top(&mut scene) < before);
            }
        }
        assert_eq!(top(&mut scene), before);
    }
}

#[gpui::test]
fn escape_and_the_button_stop_the_turn_on_the_screen(cx: &mut TestAppContext) {
    let head = Head {
        status: Status::Working,
        ..Head::default()
    };
    let mut scene = Scene::with(cx, head);
    let stop = [Request::Stop {
        chat: "a".into(),
        turn: 7,
    }];
    scene.keys("escape");
    assert_eq!(scene.asked(), stop);
    scene.press("send");
    assert_eq!(scene.asked(), stop);
    // Esc closes what is open first, and the keyboard is back in the field.
    scene.press("model");
    assert!(scene.sees("menu") || scene.model(|m| m.menu.is_some()));
    scene.keys("escape");
    assert!(scene.model(|m| m.menu.is_none()) && scene.asked().is_empty());
    scene.write("x");
    assert_eq!(scene.field(), "x");
    scene.keys("escape");
    assert_eq!(scene.asked(), stop);
}

#[gpui::test]
fn letters_typed_over_the_conversation_go_to_the_field(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let answer = Item {
        id: "i".into(),
        at: 1,
        end: Some(2),
        over: true,
        body: Body::Text {
            text: "a long answer of many words ".repeat(20),
        },
    };
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![answer],
        head: Box::default(),
    })]);
    for (n, y) in [80., 100., 300.].into_iter().enumerate() {
        let at = gpui::point(gpui::px(500.), gpui::px(y));
        scene.cx.simulate_click(at, Modifiers::default());
        scene.keys("h");
        scene.write("i");
        assert_eq!(scene.field(), "hi".repeat(n + 1), "after a press at {y}");
    }
}

#[gpui::test]
fn a_permission_is_given_by_a_press_and_refused_by_words(cx: &mut TestAppContext) {
    let blocked = |asks: Vec<Ask>| Head {
        status: Status::Blocked,
        asks,
        ..Head::default()
    };
    let mut scene = Scene::with(cx, blocked(vec![leave("1"), leave("2")]));
    // Meant for whatever stood there before.
    scene.press("allow");
    assert_eq!(scene.answers(), []);
    look_at_the_card();
    scene.press("allow");
    assert_eq!(scene.answers(), [Answer::Allow]);
    // The keyboard is back in the field, so that a dictated word gets there, too.
    let focused = scene.cx.update(|window, cx| {
        let composer = scene.shell.read(cx).composer.clone();
        composer.read(cx).has_focus(window, cx)
    });
    assert!(focused);
    let update = |head| {
        let update = Update {
            head: Some(head),
            ..Update::default()
        };
        vec![Word::News(News::Update {
            chat: "a".into(),
            update: Box::new(update),
        })]
    };
    scene.hear(update(blocked(vec![leave("2")])));
    scene.press("deny");
    assert_eq!(scene.answers(), []);
    look_at_the_card();
    scene.press("deny");
    assert_eq!(scene.answers(), [Answer::Deny(String::new())]);
    scene.hear(update(blocked(vec![leave("3")])));
    scene.write("use the test server");
    scene.keys("enter");
    assert_eq!(
        scene.answers(),
        [Answer::Deny("use the test server".into())]
    );
    assert_eq!(scene.field(), "");
    scene.hear(update(Head::default()));
    assert!(!scene.sees("allow"));
}

#[gpui::test]
fn questions_are_answered_one_after_another(cx: &mut TestAppContext) {
    let question = |id: &str, many| Question {
        id: id.into(),
        header: String::new(),
        text: format!("which {id}"),
        many,
        attachments: false,
        options: ["red", "blue"]
            .map(|label| Choice {
                label: label.into(),
                about: String::new(),
            })
            .into(),
    };
    let ask = Ask {
        id: "1".into(),
        from: None,
        what: AskWhat::Questions {
            questions: vec![
                question("a", false),
                question("b", true),
                question("c", false),
            ],
        },
    };
    let head = Head {
        status: Status::Blocked,
        asks: vec![ask],
        ..Head::default()
    };
    let mut scene = Scene::with(cx, head);
    look_at_the_card();
    scene.press("option-1");
    look_at_the_card();
    scene.frame(200);
    scene.press("option-0");
    scene.press("option-1");
    scene.press("next");
    assert_eq!(scene.answers(), []);
    scene.write("green");
    scene.keys("enter");
    let own = |all: &[&str]| all.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let answers = BTreeMap::from([
        ("a".into(), own(&["blue"])),
        ("b".into(), own(&["red", "blue"])),
        ("c".into(), own(&["green"])),
    ]);
    assert_eq!(scene.answers(), [Answer::Chosen(answers)]);
}

#[gpui::test]
fn a_menu_is_walked_with_the_keys(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.press("model");
    // Around the ends: big, small, and big again.
    scene.keys("down down down enter");
    let set = scene.asked();
    let model = |r: &Request| match r {
        Request::Set { settings, .. } => settings.model.clone(),
        _ => None,
    };
    assert_eq!(
        set.iter().map(model).collect::<Vec<_>>(),
        [Some("big".to_owned())]
    );
    // The keyboard is back in the field.
    scene.write("hi");
    assert_eq!(scene.field(), "hi");
    scene.press("access");
    scene.press("line-4");
    assert_eq!(scene.desk(|d| d.settings().access), Some(Access::Full));
    // A second press on its button closes a menu.
    scene.press("access");
    assert!(scene.model(|m| m.menu.is_some()));
    scene.press("access");
    assert!(scene.model(|m| m.menu.is_none()));
}

#[gpui::test]
fn a_thread_has_a_menu_under_the_right_button(cx: &mut TestAppContext) {
    let rows = vec![row("a", 1, Status::Idle), row("b", 2, Status::Idle)];
    let mut scene = Scene::new(cx, None, rows);
    scene.asked();
    scene.press_right("row-a");
    scene.keys("escape");
    assert!(scene.model(|m| m.menu.is_none()));
    scene.press_right("row-a");
    // Up from nowhere is the last line: to close the thread.
    scene.keys("up enter");
    assert_eq!(
        scene.asked(),
        [row("a", 1, Status::Idle).close_request(0, None, CloseMode::Close)]
    );
    // One at work is not offered to be closed or marked: pin, rename, a copy, the
    // thread and session IDs, task assignment, local ports, alerts, order and path.
    scene.rows(
        vec![Row {
            session: Some("cart".into()),
            ..row("b", 2, Status::Working)
        }],
        &[],
    );
    scene.press_right("row-b");
    let lines = scene.model(|m| m.menu.as_ref().unwrap().lines.all.len());
    assert_eq!(lines, 9 + usize::from(cfg!(unix)));
    scene.keys("down enter");
    let pin = |on| Request::Pin {
        chat: "b".into(),
        on,
    };
    assert_eq!(scene.asked(), [pin(true)]);
    // The pin of the row takes it back.
    let pinned = Row {
        pinned: 5,
        session: Some("cart".into()),
        ..row("b", 2, Status::Idle)
    };
    scene.rows(vec![pinned], &[]);
    let at = scene.cx.debug_bounds("row-b").unwrap().center();
    scene.cx.simulate_mouse_move(at, None, Modifiers::default());
    scene.press("pin-b");
    assert_eq!(scene.asked(), [pin(false)]);
}

#[gpui::test]
fn a_thread_is_renamed_in_one_field(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let mut renames = |keys: &str, text: &str, end: &str| {
        scene.keys(keys);
        assert!(scene.sees("rename"));
        // The whole name is chosen: letters take its place.
        scene.write(text);
        scene.keys(end);
        if scene.sees("rename") {
            assert_eq!(end, "enter");
            assert_eq!(text, "The login");
            scene.hear(vec![Word::News(News::Reply {
                to: scene.last.get(),
                error: None,
            })]);
        }
        assert!(!scene.sees("rename"));
        scene.asked()
    };
    let name = Request::Rename {
        chat: "a".into(),
        name: "The login".into(),
    };
    assert_eq!(renames("f2", "The login", "enter"), [name]);
    assert_eq!(renames("f2", "The login", "escape"), []);
    assert_eq!(renames("f2", "The login", "cmd-w"), []);
    assert_eq!(renames("f2", " ", "enter"), []);
    assert_eq!(renames("f2", "", "enter"), []);
    // The keyboard is back where it was.
    scene.write("x");
    assert_eq!(scene.field(), "x");
    // From the menu, too.
    scene.press_right("row-a");
    scene.press("line-0");
    assert!(scene.sees("rename"));
}

#[gpui::test]
fn a_closed_thread_comes_back_to_the_screen(cx: &mut TestAppContext) {
    let rows = vec![row("a", 1, Status::Idle), row("b", 2, Status::Idle)];
    let mut scene = Scene::new(cx, None, rows);
    scene.go(Page::Chat("a".into()));
    scene.keys("cmd-w");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
    scene.asked();
    scene.keys("cmd-shift-t");
    assert_eq!(scene.asked(), [Request::Reopen { chat: "a".into() }]);
    scene.rows(vec![row("a", 9, Status::Idle)], &[]);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert_eq!(
        scene.asked(),
        [
            Request::Unwatch { chat: "b".into() },
            Request::Watch { chat: "a".into() }
        ]
    );
    // There is no other one.
    scene.keys("cmd-shift-t");
    assert_eq!(scene.asked(), []);
    assert!(scene.model(|m| m.notice().is_some()));
}

#[gpui::test]
fn a_thread_marked_unread_stays_so_until_it_is_opened_anew_or_goes_on(cx: &mut TestAppContext) {
    let unread = |status, updated| Row {
        unread: status == Status::Idle,
        session: Some("cart".into()),
        updated,
        ..row("a", 1, status)
    };
    let seen = [Request::Seen { chat: "a".into() }];
    for anew in [true, false] {
        let mut scene = Scene::with(cx, Head::default());
        scene.rows(
            vec![Row {
                session: Some("cart".into()),
                ..row("a", 1, Status::Idle)
            }],
            &[],
        );
        scene.press_right("row-a");
        scene.press("line-2");
        assert_eq!(scene.asked(), [Request::Unread { chat: "a".into() }]);
        scene.rows(vec![unread(Status::Idle, 2)], &[]);
        scene.rows(vec![unread(Status::Idle, 3)], &[]);
        assert_eq!(scene.asked(), []);
        if anew {
            scene.press("row-a");
        } else {
            scene.rows(vec![unread(Status::Working, 4)], &[]);
            scene.rows(vec![unread(Status::Idle, 5)], &[]);
        }
        assert_eq!(scene.asked(), seen);
    }
}

#[gpui::test]
fn what_is_begun_waits_in_its_thread_and_survives_a_restart(cx: &mut TestAppContext) {
    let folder = std::env::temp_dir().join(format!("hn-desk-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("window.json");
    let rows = || vec![row("a", 1, Status::Idle), row("b", 2, Status::Idle)];
    let mut scene = Scene::new(cx, Some(file.clone()), rows());
    scene.write("new");
    scene.press("row-a");
    assert_eq!(scene.field(), "");
    scene.write("for a");
    scene.keys("ctrl-tab");
    assert_eq!(
        (scene.field().as_str(), scene.desk(|d| d.page.clone())),
        ("", Page::Chat("b".into()))
    );
    scene.keys("ctrl-shift-tab");
    assert_eq!(scene.field(), "for a");
    scene.keys("cmd-n");
    assert_eq!(scene.field(), "new");
    scene.keys("cmd-2 cmd-b");
    scene
        .cx
        .executor()
        .advance_clock(Duration::from_millis(500));
    scene.cx.run_until_parked();
    drop(scene);
    let mut scene = Scene::new(cx, Some(file), rows());
    assert_eq!(
        (scene.field().as_str(), scene.desk(|d| d.page.clone())),
        ("for a", Page::Chat("a".into()))
    );
    assert!(!scene.sees("row-a"));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_working_thread_is_closed_by_the_second_press(cx: &mut TestAppContext) {
    let mut scene = Scene::new(
        cx,
        None,
        vec![row("a", 1, Status::Working), row("b", 2, Status::Idle)],
    );
    let removes = |scene: &mut Scene| {
        let all = scene.asked().into_iter();
        let removed = all.filter_map(|r| r.closing().map(str::to_owned));
        removed.collect::<String>()
    };
    scene.press("row-a");
    scene.keys("cmd-w");
    assert_eq!(removes(&mut scene), "");
    assert!(scene.model(|m| m.notice().is_some()));
    // Held down, a key closes once.
    scene.keys("cmd-w cmd-w");
    assert_eq!(removes(&mut scene), "");
    scene.pass(260);
    // First what is open over the thread.
    scene.press("model");
    scene.keys("cmd-w");
    assert!(scene.model(|m| m.menu.is_none()));
    assert_eq!(removes(&mut scene), "");
    scene.pass(260);
    scene.keys("cmd-w");
    assert_eq!(removes(&mut scene), "a");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
    // This key closes the thread whatever is over it.
    scene.press("model");
    scene.keys("cmd-shift-backspace");
    assert_eq!(
        (removes(&mut scene).as_str(), scene.desk(|d| d.page.clone())),
        ("b", Page::New)
    );
}

#[gpui::test]
fn reconnect_reuses_the_feed_and_a_different_history_replaces_it(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let id = |s: &Scene| s.model(|m| m.here().unwrap().feed.entity_id());
    let send = |s: &mut Scene, at| {
        let item = Item {
            id: "p".into(),
            at,
            end: None,
            over: false,
            body: Body::Text {
                text: "shop".into(),
            },
        };
        s.hear(vec![Word::News(News::Chat {
            chat: "a".into(),
            start: 0,
            items: vec![item],
            head: Box::default(),
        })]);
    };
    send(&mut scene, 1);
    let first = id(&scene);
    scene.hear(vec![Word::Here]);
    scene.rows(vec![row("a", 1, Status::Idle)], &[]);
    send(&mut scene, 1);
    assert_eq!(id(&scene), first);
    send(&mut scene, 2);
    assert_ne!(id(&scene), first);
}

#[gpui::test]
fn the_eight_cached_feeds_skip_one_with_a_send_in_flight(cx: &mut TestAppContext) {
    let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];
    let rows = names
        .iter()
        .enumerate()
        .map(|(i, k)| row(k, i as u64, Status::Idle))
        .collect();
    let mut scene = Scene::new(cx, None, rows);
    let open = |s: &mut Scene, name: &str| {
        s.go(Page::Chat(name.into()));
        s.tell(name, Head::default());
    };
    open(&mut scene, "a");
    let initial = scene.model(|m| m.here().unwrap().feed.entity_id());
    scene.write("shop");
    scene.keys("enter");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Send { .. }))
    );
    for name in &names[1..] {
        open(&mut scene, name);
    }
    let removed = scene
        .asked()
        .into_iter()
        .filter_map(|r| match r {
            Request::Unwatch { chat } => Some(chat),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(removed, names[..8]);
    scene.go(Page::Chat("a".into()));
    assert_eq!(scene.model(|m| m.here().unwrap().feed.entity_id()), initial);
    assert!(scene.asked().contains(&Request::WatchFrom {
        chat: "a".into(),
        start: 0
    }));
    scene.go(Page::Chat("b".into()));
    assert!(scene.model(|m| m.here().is_none()));
    assert!(scene.asked().contains(&Request::Watch { chat: "b".into() }));
}

#[gpui::test]
fn a_late_batch_cannot_revive_closed_rows_or_cross_a_restart(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![]);
    let at = |revision, rows, gone| {
        Word::News(News::Rows {
            revision,
            rows,
            gone,
        })
    };
    let a = row("a", 1, Status::Working);
    let b = row("b", 2, Status::Idle);
    let c = row("c", 3, Status::Idle);
    scene.hear(vec![at(
        [1, 1],
        vec![a.clone(), b.clone(), c.clone()],
        vec![],
    )]);
    scene.hear(vec![at(
        [1, 3],
        vec![row("a", 1, Status::Idle)],
        vec!["b".into()],
    )]);
    scene.hear(vec![at(
        [1, 2],
        vec![a.clone(), b.clone(), row("c", 3, Status::Blocked)],
        vec![],
    )]);
    assert!(scene.desk(|d| d.row("b").is_none()));
    assert_eq!(scene.desk(|d| d.row("a").unwrap().status), Status::Idle);
    assert_eq!(scene.desk(|d| d.row("c").unwrap().status), Status::Blocked);
    scene.hear(vec![
        Word::Here,
        at([1, 3], vec![a.clone()], vec![]),
        at([2, 1], vec![c], vec![]),
    ]);
    scene.hear(vec![at([1, 33], vec![a, b], vec!["c".into()])]);
    assert!(scene.desk(|d| d.rows().len() == 1 && d.row("c").is_some()));
    scene.hear(vec![at([2, 2], vec![], vec!["c".into()])]);
    assert!(scene.desk(|d| d.rows().is_empty()));
}

#[gpui::test]
fn the_same_turn_in_another_opening_needs_its_own_confirmation(cx: &mut TestAppContext) {
    let mut row = row("a", 1, Status::Working);
    row.opening = 1;
    let mut scene = Scene::new(cx, None, vec![row.clone()]);
    scene.press("row-a");
    scene.keys("cmd-w");
    row.opening = 2;
    scene.rows(vec![row.clone()], &[]);
    scene.pass(260);
    scene.keys("cmd-w");
    assert!(!scene.asked().iter().any(|r| r.closing().is_some()));
    scene.pass(260);
    scene.keys("cmd-w");
    assert!(
        scene
            .asked()
            .contains(&row.close_request(0, None, CloseMode::Stop(row.turn)))
    );
}

#[gpui::test]
fn closing_needs_a_fresh_confirmation_when_the_turn_changes(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Working)]);
    scene.press("row-a");
    scene.keys("cmd-w");
    let next = Row {
        turn: 8,
        ..row("a", 1, Status::Blocked)
    };
    scene.rows(vec![next.clone()], &[]);
    scene.pass(260);
    scene.keys("cmd-w");
    assert!(!scene.asked().iter().any(|r| r.closing().is_some()));
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    scene.pass(260);
    scene.keys("cmd-w");
    assert!(
        scene
            .asked()
            .contains(&next.close_request(0, None, CloseMode::Stop(8)))
    );
}

#[gpui::test]
fn an_answer_is_read_when_the_person_has_it_before_their_eyes(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let done = |updated| Row {
        ended: Ended::Done,
        unread: true,
        updated,
        ..row("a", 1, Status::Idle)
    };
    let rows = |row| {
        vec![Word::News(News::Rows {
            revision: [0; 2],
            rows: vec![row],
            gone: vec![],
        })]
    };
    let seen = [Request::Seen { chat: "a".into() }];
    scene.hear(rows(done(2)));
    assert_eq!(scene.asked(), seen);
    scene.front(false);
    scene.hear(rows(done(3)));
    assert_eq!(scene.asked(), []);
    scene.front(true);
    assert_eq!(scene.asked(), seen);
    scene.go(Page::New);
    scene.asked();
    scene.hear(rows(done(4)));
    assert_eq!(scene.asked(), []);
}

#[gpui::test]
fn without_a_project_a_message_stays_in_the_field(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![]);
    assert!(scene.sees("fresh-no-project"));
    scene.asked();
    scene.write("hi");
    scene.keys("enter");
    assert_eq!((scene.field().as_str(), scene.asked()), ("hi", vec![]));
    assert!(scene.model(|m| m.notice().is_some()));
}

fn commands(folder: &str, commands: Option<&[&str]>) -> Vec<Word> {
    let command = |name: &&str| talk::Command {
        name: name.to_string(),
        first: *name == "clear",
        ..talk::Command::default()
    };
    vec![Word::News(News::Commands {
        agent: "claude".into(),
        folder: folder.into(),
        commands: commands.map(|all| all.iter().map(command).collect()),
    })]
}

#[gpui::test]
fn a_sign_opens_a_list_of_commands(cx: &mut TestAppContext) {
    let working = Head {
        status: Status::Working,
        ..Head::default()
    };
    let mut scene = Scene::with(cx, working);
    let asks = Request::Commands {
        model: None,
        agent: "claude".into(),
        folder: "/w/shop".into(),
    };
    scene.write("fix /re");
    assert!(scene.asked().iter().eq([&asks]), "once for the whole word");
    assert!(scene.sees("hints"), "it says that it reads them");
    scene.hear(commands(
        "/w/shop",
        Some(&["clear", "code-review", "review"]),
    ));
    assert!(scene.sees("hint-1") && !scene.sees("hint-2"));
    // The keys belong to the list: nothing is sent and the cursor stays.
    scene.keys("down down down enter");
    assert_eq!(scene.field(), "fix /code-review ");
    assert!(!scene.sees("hints"));
    scene.write("and /");
    scene.press("hint-1");
    assert_eq!(scene.field(), "fix /code-review and /review ");
    // Esc closes the list and only that.
    scene.write("/r");
    assert!(scene.sees("hints"));
    scene.keys("escape");
    assert!(!scene.sees("hints"));
    assert_eq!(scene.field(), "fix /code-review and /review /r");
    assert!(scene.asked().iter().all(|r| *r == asks));
    scene.keys("escape");
    assert!(matches!(scene.asked()[..], [Request::Stop { .. }]));
    // One that can't tell says so, and is asked again for the next word.
    scene.hear(commands("/w/shop", None));
    scene.write(" /");
    assert_eq!(scene.asked(), [asks]);
    scene.hear(commands("/w/shop", None));
    assert!(scene.sees("hints") && scene.sees("hint-status"));
    assert!(!scene.sees("hint-0"), "the status is not a command");
    scene.keys("enter");
    assert_eq!(scene.sent().len(), 1, "there is nothing to choose");
}

#[gpui::test]
fn a_file_is_put_in_by_its_letters(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let find = |words: &str| Request::Find {
        folder: "/w/shop".into(),
        words: words.into(),
    };
    let found = |words: &str, files: &[&str]| {
        vec![Word::News(News::Found {
            folder: "/w/shop".into(),
            words: words.into(),
            files: files.iter().map(|f| f.to_string()).collect(),
        })]
    };
    scene.write("see @a");
    assert_eq!(scene.asked(), [find(""), find("a")]);
    // An answer about other letters is late.
    scene.hear(found("", &["x.rs"]));
    assert!(!scene.sees("hints"));
    scene.hear(found("a", &["src/a.rs", "src/map.rs"]));
    assert!(scene.sees("hint-1"));
    // Until the new ones are here the old ones stay.
    scene.write("p");
    assert!(scene.sees("hint-1"));
    scene.hear(found("ap", &["src/map.rs"]));
    assert!(scene.sees("hint-0") && !scene.sees("hint-1"));
    scene.keys("tab");
    assert_eq!(scene.field(), "see @src/map.rs ");
    // Without a match there is no list, and Enter sends.
    scene.write("@zz");
    scene.hear(found("zz", &[]));
    assert!(!scene.sees("hints"));
    scene.keys("enter");
    assert_eq!(scene.sent(), [("see @src/map.rs @zz".into(), false)]);
}

#[gpui::test]
fn the_arrows_bring_back_what_was_said(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let said = |text: &str| Item {
        id: text.into(),
        at: 1,
        end: None,
        over: true,
        body: Body::User(Said {
            transition: None,
            text: text.into(),
            files: vec![],
            mid: false,
            reached: Reached::Taken,
            turn: None,
        }),
    };
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![
            said("first"),
            said("second\nline"),
            said(
                r#"<thread kind="message" id="b" agent="claude" title="Review" project="shop">
Check totals
<note>Internal</note>
</thread>"#,
            ),
        ],
        head: Box::default(),
    })]);
    scene.press("attach");
    scene.keys("up");
    assert_eq!(scene.field(), "second\nline");
    scene.chose_file("/w/shop/cart.txt");
    assert!(scene.desk(|d| d.draft().files.is_empty()));
    scene.keys("up up");
    assert_eq!(scene.field(), "first");
    scene.keys("down");
    assert_eq!(scene.field(), "second\nline");
    // After an edit they move the cursor.
    scene.write("s");
    scene.keys("up");
    scene.write("!");
    assert_eq!(scene.field(), "secon!d\nlines");
}

#[gpui::test]
fn a_disconnected_window_keeps_the_draft_until_an_explicit_retry(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    for page in [Page::Chat("a".into()), Page::New] {
        scene.go(page.clone());
        scene.write("keep this");
        scene.hear(vec![Word::Away("offline".to_owned())]);
        scene.asked();
        scene.keys("enter");
        scene.press("send");
        assert!(scene.sees("field-issue"));
        assert_eq!(scene.field(), "keep this");
        assert_eq!(scene.model(|m| m.desk.page.clone()), page);
        scene.hear(vec![Word::Here]);
        assert!(!scene.sees("field-issue"));
        assert_eq!(scene.field(), "keep this");
        assert!(!scene.asked().iter().any(|r| matches!(
            r,
            Request::New { .. } | Request::Send { .. } | Request::Pass { .. }
        )));
        scene.keys("enter");
        assert_eq!(
            scene
                .asked()
                .iter()
                .filter(|r| matches!(r, Request::Send { .. }))
                .count(),
            1
        );
    }
}

#[gpui::test]
fn failed_actions_explain_themselves_at_the_field_until_retry_or_navigation(
    cx: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!("hn-issue-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    // A regular file prevents the folder from being made, even when run as root.
    std::fs::write(root.join("pasted"), "").unwrap();
    let mut scene = Scene::new(
        cx,
        Some(root.join("window.json")),
        vec![row("a", 1, Status::Working)],
    );
    scene.go(Page::Chat("a".into()));
    scene.tell(
        "a",
        Head {
            status: Status::Working,
            ..Head::default()
        },
    );
    scene.press("send");
    let refused = |s: &mut Scene| {
        s.hear(vec![Word::News(News::Reply {
            to: s.last.get(),
            error: Some(Refusal::Over),
        })]);
        assert!(s.sees("field-issue"));
    };
    refused(&mut scene);
    scene.press("send");
    assert!(!scene.sees("field-issue"));
    let long = "x".repeat(22000);
    scene
        .cx
        .write_to_clipboard(gpui::ClipboardItem::new_string(long.clone()));
    scene.keys("cmd-v");
    assert!(scene.sees("field-issue"));
    assert_eq!(scene.field().len(), long.len());
    let at = scene.cx.debug_bounds("field-issue").unwrap().center();
    scene.cx.simulate_mouse_move(at, None, Modifiers::default());
    scene.cx.run_until_parked();
    scene.go(Page::New);
    assert!(!scene.sees("field-issue"));
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui::test]
fn a_long_paste_becomes_a_file(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("hn-paste-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let file = Some(root.join("window.json"));
    let mut scene = Scene::new(cx, file, vec![row("a", 1, Status::Idle)]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.asked.take();
    scene.write("look here");
    scene.keys("left left left left");
    let long = "строка\n".repeat(3_000);
    let copied = gpui::ClipboardItem::new_string(long.clone());
    scene.cx.write_to_clipboard(copied);
    scene.keys("cmd-v");
    let draft = scene
        .shell
        .read_with(&scene.cx, |s, cx| s.composer.read(cx).draft(cx));
    assert_eq!(draft.text, "look here");
    assert_eq!(draft.files.len(), 1);
    assert_eq!(std::fs::read_to_string(&draft.files[0]).unwrap(), long);
    // The cursor is where it was.
    scene.write("over ");
    assert_eq!(scene.field(), "look over here");
    std::fs::remove_dir_all(root).unwrap();
}

fn plans(claude: f64, asking: bool) -> Vec<Word> {
    let plan = |used| Plan {
        limits: vec![Limit {
            span: Stretch::Week,
            used,
            ..Limit::default()
        }],
        // It is told, and long ago.
        at: 1_000,
        error: None,
        resets: None,
    };
    let plans = vec![("claude".into(), plan(claude)), ("codex".into(), plan(9.))];
    vec![Word::News(News::Plans { plans, asking })]
}

#[test]
fn a_fresh_trial_waits_for_a_click_before_asking_for_limits() {
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .env("HERDR_NATIVE_DEFER_PROBES", "1")
        .args(["--exact", "trial_limits_click", "--ignored"])
        .status()
        .unwrap();
    assert!(status.success());
}

#[gpui::test]
#[ignore = "the parent test supplies a private environment"]
fn trial_limits_click(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![]);
    let count = |asked: Vec<Request>| asked.iter().filter(|r| **r == Request::Plans).count();
    scene.pass(300000);
    assert_eq!(count(scene.asked()), 0);
    scene.press("limits-line");
    assert_eq!(count(scene.asked()), 1);
}

#[gpui::test]
fn the_limits_are_asked_for_and_open_with_the_tokens_of_a_week(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    // At once: nobody knows how old the numbers are.
    let plans_asked = |asked: Vec<Request>| asked.iter().filter(|r| **r == Request::Plans).count();
    assert_eq!(plans_asked(scene.asked()), 1);
    scene.hear(plans(42., true));
    assert_eq!(scene.model(|m| m.plan("claude").unwrap().left()), Some(58));
    // They are still asked: a press opens the menu and asks nothing twice.
    scene.press("limits-line");
    assert!(scene.sees("limits"));
    let asked = scene.asked();
    let [Request::Tokens { days }] = &asked[..] else {
        panic!("{asked:#?}");
    };
    assert_eq!(days.len(), 8);
    let (days, used) = (
        days.clone(),
        vec![("claude".to_owned(), vec![0, 0, 7, 0, 0, 0, 1])],
    );
    assert_eq!(
        scene.model(|m| m.tokens("claude").map(<[u64]>::to_vec)),
        None
    );
    scene.hear(vec![Word::News(News::Tokens {
        days,
        used,
        models: vec![],
    })]);
    let of = |agent| move |m: &Model| m.tokens(agent).map(|t| t.iter().sum::<u64>());
    assert_eq!(
        (scene.model(of("claude")), scene.model(of("codex"))),
        (Some(8), None)
    );
    assert_eq!(scene.model(|m| m.most_tokens()), 7);
    // The same press closes it, and the keyboard is back in the field.
    scene.press("limits-line");
    assert!(!scene.sees("limits"));
    scene.write("hi");
    assert_eq!(scene.field(), "hi");
    // Counted a moment ago, they are not counted again.
    scene.press("limits-line");
    scene.press("limits-again");
    assert!(scene.desk(|d| d.kept.limits_again));
    scene.keys("escape");
    assert!(!scene.sees("limits"));
    assert_eq!(scene.asked(), []);
}

fn past(session: &str, title: &str, chat: Option<&str>) -> Past {
    Past {
        agent: "codex".into(),
        session: session.into(),
        folder: "/w/site/src".into(),
        project: "/w/site".into(),
        title: title.into(),
        updated: 5,
        chat: chat.map(str::to_owned),
        ..Past::default()
    }
}

fn found(words: &str, found: Vec<Past>, looking: bool) -> Vec<Word> {
    vec![Word::News(News::Past {
        words: words.into(),
        found,
        looking,
    })]
}

fn over(scene: &Scene) -> Option<&'static str> {
    scene.model(|m| m.over.as_ref().map(|o| o.of))
}

#[gpui::test]
fn an_open_search_follows_new_sessions_without_moving_the_keyboard_choice(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.hear(vec![Word::Here]);
    scene.keys("cmd-k");
    scene.write("page");
    scene.pass(220);
    let one = past("s1", "page one", None);
    let two = past("s2", "page two", None);
    let three = past("s3", "page three", None);
    scene.hear(found("page", vec![one.clone(), two.clone()], false));
    scene.keys("down");
    scene.asked();
    scene.pass(2600);
    let refresh = Request::Past {
        words: "page".into(),
    };
    assert!(scene.asked().contains(&refresh));
    scene.hear(found("page", vec![three, one, two], true));
    assert!(!scene.model(|m| m.past().looking));
    scene.keys("enter");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Open{session,..} if session=="s2"))
    );
    scene.pass(3000);
    assert!(!scene.asked().contains(&refresh));
}

#[gpui::test]
fn short_zoomed_windows_keep_the_last_match_project_and_limits_control_in_reach(
    cx: &mut TestAppContext,
) {
    let rows = (1..=60)
        .map(|i| row(&format!("a{i}"), i, Status::Idle))
        .collect();
    let mut scene = Scene::new(cx, None, rows);
    scene
        .cx
        .simulate_resize(gpui::size(gpui::px(840.), gpui::px(510.)));
    let zoom = 1.5;
    scene.cx.update(|window, cx| {
        cx.set_reduce_motion(true);
        window.set_content_zoom(zoom, cx);
    });
    scene.frame(30);
    let click = |scene: &mut Scene, name| {
        let b = scene
            .cx
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("missing {name}"));
        let size = scene.cx.update(|w, _| w.viewport_size());
        assert!(
            b.top() >= gpui::px(0.)
                && b.bottom() <= size.height
                && b.left() >= gpui::px(0.)
                && b.right() <= size.width,
            "{name} {b:?} in {size:?}"
        );
        scene
            .cx
            .simulate_click(b.center().map(|p| p * zoom), Modifiers::default());
        scene.cx.run_until_parked();
    };
    click(&mut scene, "search");
    scene.keys("up");
    scene.frame(30);
    click(&mut scene, "found-59");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a1".into()));
    scene.hear(vec![Word::News(News::Projects(Projects {
        used: (0..20)
            .map(|i| (format!("/w/site{i:02}"), feed::now()))
            .collect(),
        ..Projects::default()
    }))]);
    scene.go(Page::New);
    click(&mut scene, "folder");
    scene.write("site");
    scene.keys("up up");
    scene.frame(30);
    click(&mut scene, "line-19");
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), "/w/site19");
    scene.hear(plans(20., false));
    click(&mut scene, "limits-line");
    click(&mut scene, "limits-again");
    assert!(scene.desk(|d| d.kept.limits_again));
}

#[gpui::test]
fn search_starts_with_sixty_newest_and_finds_an_older_local_thread_at_once(
    cx: &mut TestAppContext,
) {
    let rows = (1..=1000)
        .map(|i| row(&format!("a{i}"), i, Status::Idle))
        .collect();
    let mut scene = Scene::new(cx, None, rows);
    scene.press("search");
    scene.keys("up enter");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a941".into()));
    scene.press("search");
    scene.write("a293 THR");
    scene.press("found-0");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a293".into()));
    scene.pass(3000);
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Past{words} if !words.is_empty()))
    );
}

#[gpui::test]
fn search_filters_recent_and_open_threads_locally_until_two_letters_settle(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::new(
        cx,
        None,
        vec![Row {
            title: Title::Words("Яблоко".into()),
            ..row("a", 1, Status::Idle)
        }],
    );
    scene.press("search");
    scene.asked();
    scene.write("я");
    assert!(scene.sees("found-0"));
    scene.hear(found(
        "",
        vec![
            past("s1", "Ярмарка", Some("gone")),
            past("s2", "Яблоко", Some("a")),
        ],
        false,
    ));
    assert!(scene.sees("found-1") && !scene.sees("found-2"));
    assert!(!scene.model(|m| m.past().looking));
    scene.pass(2600);
    assert_eq!(scene.asked(), []);
    scene.write("р");
    scene.pass(219);
    assert!(scene.model(|m| m.past().looking));
    assert!(scene.sees("found-0") && !scene.sees("found-1"));
    scene.write("м");
    scene.pass(219);
    assert_eq!(scene.asked(), []);
    scene.pass(1);
    assert_eq!(
        scene.asked(),
        [Request::Past {
            words: "ярм".into()
        }]
    );
    scene.keys("backspace backspace");
    scene.hear(found("ярм", vec![], false));
    assert!(scene.sees("found-1") && !scene.model(|m| m.past().looking));
    scene.press("found-0");
    assert_eq!(
        scene.asked(),
        [Request::Reopen {
            chat: "gone".into()
        }]
    );
}

#[gpui::test]
fn any_conversation_is_found_by_its_words_and_opened(cx: &mut TestAppContext) {
    let rows = vec![row("a", 1, Status::Idle), row("b", 2, Status::Idle)];
    let mut scene = Scene::new(cx, None, rows);
    scene.go(Page::Chat("b".into()));
    scene.asked();
    scene.keys("cmd-k");
    let past_of = |words: &str| Request::Past {
        words: words.into(),
    };
    assert_eq!(scene.asked(), [past_of("")]);
    // The open threads are there before the engine has said a word.
    assert!(scene.sees("found-1"));
    // The keyboard is in the field at once. The engine is asked after a pause.
    scene.write("pa");
    scene.pass(220);
    assert_eq!(scene.asked(), [past_of("pa")]);
    // An answer to the letters before is late.
    scene.hear(found("p", vec![past("s0", "late", None)], true));
    assert!(!scene.sees("found-0"));
    let all = vec![
        past("s1", "page one", None),
        past("s2", "page two", Some("a")),
    ];
    scene.hear(found("pa", all.clone(), false));
    assert!(scene.sees("found-1") && !scene.sees("found-2"));
    // Around the end and back to the second one, which is a thread already.
    scene.keys("up enter");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert_eq!(over(&scene), None);
    scene.asked();
    scene.keys("cmd-k");
    scene.write("pa");
    scene.pass(220);
    scene.hear(found("pa", all, false));
    scene.asked();
    scene.press("found-0");
    // It is in the list before the engine has answered.
    let chat = scene.desk(|d| d.page.chat().unwrap().to_owned());
    let asked = scene.asked();
    let open = Request::Open {
        terminal_opened: None,
        chat: chat.clone(),
        agent: "codex".into(),
        session: "s1".into(),
        folder: "/w/site/src".into(),
        title: "page one".into(),
    };
    assert_eq!(
        asked,
        [
            open,
            Request::Unwatch { chat: "a".into() },
            Request::Watch { chat: chat.clone() }
        ]
    );
    assert!(scene.desk(|d| {
        d.open()
            .is_some_and(|r| r.reading && r.project == "/w/site")
    }));
    // The engine knows it as another thread: that one is shown.
    scene.hear(vec![Word::News(News::Is {
        asked: chat.clone(),
        chat: "b".into(),
    })]);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
    assert!(scene.desk(|d| d.row(&chat).is_none()));
}

#[gpui::test]
fn a_closed_thread_is_found_and_comes_back(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.keys("cmd-k");
    scene.write("xx");
    scene.pass(220);
    scene.hear(found("xx", vec![past("s", "xx", Some("gone"))], false));
    scene.asked();
    scene.keys("enter");
    let back = Request::Reopen {
        chat: "gone".into(),
    };
    assert_eq!(scene.asked(), [back]);
    scene.rows(vec![row("gone", 9, Status::Idle)], &[]);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("gone".into()));
    // A project that is found begins a new thread.
    scene.keys("cmd-k");
    scene.write("shop");
    scene.keys("enter");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), "/w/shop");
    // Esc leaves everything as it was, the keyboard is back in the field.
    scene.keys("cmd-k escape");
    scene.write("hi");
    assert_eq!((over(&scene), scene.field().as_str()), (None, "hi"));
}

#[gpui::test]
fn the_list_changes_its_look_before_the_persons_eyes(cx: &mut TestAppContext) {
    let site = Row {
        project: "/w/site".into(),
        ..row("b", 2, Status::Idle)
    };
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle), site]);
    let height = |scene: &mut Scene| scene.cx.debug_bounds("row-a").map(|b| b.size.height);
    let card = height(&mut scene).unwrap();
    scene.press("look-of-list");
    assert_eq!(over(&scene), Some("look"));
    scene.press("look-dense");
    let line = height(&mut scene).unwrap();
    assert!(line < card, "{line:?} {card:?}");
    scene.press("high-2");
    assert!(height(&mut scene).unwrap() > line);
    // Every look is drawn and known.
    for look in ready() {
        scene.press(match look.id {
            "t3" => "look-t3",
            "orca" => "look-orca",
            "herdr" => "look-herdr",
            "focus" => "look-focus",
            "desk" => "look-desk",
            "tree" => "look-tree",
            _ => "look-dense",
        });
        assert!(scene.desk(|d| look.is(&d.kept.list.shape)), "{}", look.id);
    }
    scene.press("look-all");
    scene.press("list-1");
    assert!(scene.sees("project-/w/site"));
    // The same press closes it.
    scene.press("look-of-list");
    assert_eq!(over(&scene), None);
    // A press folds a project, and the next thread begins there.
    assert!(scene.sees("row-a"));
    scene.press("project-/w/shop");
    assert!(!scene.sees("row-a"));
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), "/w/shop");
    scene.press("look-of-list");
    scene.press("look-reset");
    assert_eq!(height(&mut scene), Some(card));
}

#[gpui::test]
fn the_line_between_two_parts_is_dragged(cx: &mut TestAppContext) {
    let rows = (0..30)
        .map(|n| row(&format!("c{n}"), n, Status::Idle))
        .collect();
    let mut scene = Scene::new(cx, None, rows);
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene.cx.update(|_, cx| {
        model.update(cx, |model, cx| {
            model.change_list(
                |desk| {
                    let shape = &mut desk.kept.list.shape;
                    *shape = ready()[4].of(*shape);
                    shape.all_threads = true;
                },
                cx,
            )
        })
    });
    scene.cx.run_until_parked();
    let at = scene.cx.debug_bounds("pull").unwrap().center();
    let left = gpui::MouseButton::Left;
    scene.cx.simulate_mouse_down(at, left, Modifiers::default());
    for up in [20., 60., 120.] {
        let to = gpui::point(at.x, at.y - gpui::px(up));
        scene
            .cx
            .simulate_mouse_move(to, Some(left), Modifiers::default());
    }
    let to = gpui::point(at.x, at.y - gpui::px(120.));
    scene.cx.simulate_mouse_up(to, left, Modifiers::default());
    scene.cx.run_until_parked();
    let now = scene.cx.debug_bounds("pull").unwrap().center();
    assert!(
        (f32::from(at.y - now.y) - 120.).abs() < 8.,
        "{at:?} {now:?}"
    );
    assert!(scene.desk(|d| d.kept.list.share) < 0.5);
    let height = scene.cx.update(|w, _| w.viewport_size().height);
    for (end, share) in [(gpui::px(3.), 0.15), (height - gpui::px(3.), 0.85)] {
        let at = scene.cx.debug_bounds("pull").unwrap().center();
        let to = gpui::point(at.x, end);
        scene.cx.simulate_mouse_down(at, left, Modifiers::default());
        for y in [(end + at.y) / 2., end] {
            scene
                .cx
                .simulate_mouse_move(gpui::point(at.x, y), Some(left), Modifiers::default());
        }
        scene.cx.simulate_mouse_up(to, left, Modifiers::default());
        scene.frame(30);
        let saved = scene.desk(|d| serde_json::to_string(&d.kept).unwrap());
        assert_eq!(
            serde_json::from_str::<desk::Kept>(&saved)
                .unwrap()
                .list
                .share,
            share
        );
    }
    // The chosen share is a limit. A short list gives unused space back.
    let before = scene.cx.debug_bounds("pull").unwrap().center().y;
    let gone: Vec<_> = (1..30).map(|i| format!("c{i}")).collect();
    scene.rows(vec![], &gone.iter().map(String::as_str).collect::<Vec<_>>());
    scene.frame(500);
    assert!(scene.cx.debug_bounds("pull").unwrap().center().y < before);
    assert_eq!(scene.desk(|d| d.kept.list.share), 0.85);
}

#[gpui::test]
fn projects_are_put_into_the_list_and_taken_out(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    let used = (0..9).map(|n| (format!("/w/p{n}"), feed::now())).collect();
    scene.hear(vec![Word::News(News::Projects(Projects {
        used,
        ..Projects::default()
    }))]);
    scene.go(Page::New);
    scene.asked();
    scene.press("folder");
    // A long list has a field that takes the letters.
    scene.write("P3");
    scene.keys("enter");
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), "/w/p3");
    let turned = |scene: &mut Scene| {
        let turn = |r| match r {
            Request::Project { path, turn } => Some((path, turn)),
            _ => None,
        };
        scene
            .asked()
            .into_iter()
            .filter_map(turn)
            .collect::<Vec<_>>()
    };
    // The cross takes it out, and the menu stays.
    scene.press("folder");
    scene.write("p3");
    let at = scene.cx.debug_bounds("line-0").unwrap().center();
    scene.cx.simulate_mouse_move(at, None, Modifiers::default());
    scene.press("cross-0");
    assert_eq!(turned(&mut scene), [("/w/p3".to_owned(), Turn::Hide)]);
    let hide = scene.last.get();
    assert!(scene.model(|m| m.menu.is_some()));
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), "");
    // By its name it is found again, and a press puts it back.
    scene.keys("enter");
    assert_eq!(turned(&mut scene), [("/w/p3".to_owned(), Turn::Add)]);
    let add = scene.last.get();
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), "/w/p3");
    // Both edits await their acknowledgements. A change in another window
    // is visible even while this window is reconnecting and replaying them.
    let mut shared = Projects {
        pinned: vec!["/w/site".into()],
        ..Projects::default()
    };
    scene.hear(vec![
        Word::Away("again".into()),
        Word::Here,
        Word::News(News::Projects(shared.clone())),
    ]);
    assert_eq!(scene.desk(|d| d.projects.pinned.clone()), ["/w/site"]);
    assert_eq!(scene.desk(|d| d.projects.added.clone()), ["/w/p3"]);
    shared.turn("/w/p3", Turn::Hide);
    scene.hear(vec![
        Word::News(News::Projects(shared.clone())),
        Word::News(News::Reply {
            to: hide,
            error: None,
        }),
    ]);
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), "/w/p3");
    assert_eq!(scene.desk(|d| d.projects.added.clone()), ["/w/p3"]);
    shared.turn("/w/p3", Turn::Add);
    scene.hear(vec![
        Word::News(News::Projects(shared.clone())),
        Word::News(News::Reply {
            to: add,
            error: None,
        }),
    ]);
    assert_eq!(scene.desk(|d| d.projects.clone()), shared);
    // Once confirmed, an actual removal elsewhere clears the selection.
    shared.turn("/w/p3", Turn::Hide);
    scene.hear(vec![Word::News(News::Projects(shared))]);
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), "");
    // In the list a project has a menu of its own.
    scene.press("look-of-list");
    scene.press("look-tree");
    scene.keys("escape");
    scene.press_right("project-/w/shop");
    scene.keys("down down enter");
    assert_eq!(turned(&mut scene), [("/w/shop".to_owned(), Turn::Pin)]);
}

#[gpui::test]
fn the_key_held_alone_shows_which_digit_opens_a_thread(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    let held = Modifiers {
        platform: cfg!(target_os = "macos"),
        control: !cfg!(target_os = "macos"),
        ..Modifiers::default()
    };
    let digits = |scene: &Scene| scene.model(|m| m.digits);
    // A window that is not in front shows none: other windows are gone to with it.
    scene.cx.simulate_modifiers_change(held);
    scene.cx.executor().advance_clock(Duration::from_secs(1));
    scene.cx.run_until_parked();
    assert!(!digits(&scene));
    scene.cx.simulate_modifiers_change(Modifiers::default());
    scene.cx.update(|window, _| window.activate_window());
    scene.cx.run_until_parked();
    let wait = |scene: &mut Scene, ms| {
        scene.cx.executor().advance_clock(Duration::from_millis(ms));
        scene.cx.run_until_parked();
    };
    scene.cx.simulate_modifiers_change(held);
    wait(&mut scene, 300);
    assert!(!digits(&scene));
    wait(&mut scene, 60);
    assert!(digits(&scene));
    scene.cx.simulate_modifiers_change(Modifiers::default());
    assert!(!digits(&scene));
    // With another one it is a key of its own.
    let shift = Modifiers {
        shift: true,
        ..held
    };
    scene.cx.simulate_modifiers_change(shift);
    wait(&mut scene, 400);
    assert!(!digits(&scene));
}

#[gpui::test]
fn the_palette_finds_commands_in_both_languages_without_searching_history(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.go(Page::Chat("a".into()));
    scene.asked();
    for words in ["проект НАЙТИ", "find thread"] {
        scene.keys("cmd-shift-p");
        assert_eq!(over(&scene), Some("palette"));
        scene.write(words);
        assert!(scene.sees("found-0"));
        assert!(!scene.sees("found-1"));
        assert!(
            !scene
                .asked()
                .iter()
                .any(|r| matches!(r, Request::Past { .. }))
        );
        scene.keys("enter");
        assert_eq!(over(&scene), Some("find"));
        assert!(
            scene
                .asked()
                .iter()
                .any(|r| matches!(r,Request::Past{words} if words.is_empty()))
        );
        scene.keys("escape");
    }
    scene.keys("cmd-shift-p");
    scene.write("nonsense");
    scene.keys("enter");
    assert_eq!(over(&scene), Some("palette"));
    scene.keys("escape");
    assert_eq!(over(&scene), None);
}

#[gpui::test]
fn the_keys_are_listed(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![]);
    scene.keys(if cfg!(target_os = "macos") {
        "cmd-/"
    } else {
        "ctrl-?"
    });
    assert_eq!(over(&scene), Some("keys"));
    scene.keys("cmd-w");
    assert_eq!(over(&scene), None);
}

#[gpui::test]
fn the_two_identifiers_are_copied_separately(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.press_right("row-a");
    scene.press("line-2");
    assert_eq!(
        scene
            .cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .as_deref(),
        Some("a")
    );
    let mut chat = row("a", 1, Status::Idle);
    chat.session = Some("session-shop".into());
    scene.rows(vec![chat], &[]);
    for (line, expected) in [("line-4", "session-shop"), ("line-5", "a")] {
        scene.press_right("row-a");

        scene.press(line);
        assert_eq!(
            scene
                .cx
                .read_from_clipboard()
                .and_then(|c| c.text())
                .as_deref(),
            Some(expected)
        );
    }
}

#[gpui::test]
fn a_brief_never_hides_a_typed_instruction_or_follows_away_from_the_source(
    cx: &mut TestAppContext,
) {
    for leave in [false, true] {
        let mut scene = Scene::with(cx, Head::default());
        scene.press("transfer");
        scene.write("go on");
        scene.press("mode-Ask");
        assert!(scene.sees("copy-brief"));
        scene.keys("backspace backspace backspace backspace backspace");
        scene.press("mode-Ask");
        assert!(!scene.sees("copy-brief"));
        scene.press("assign-go");
        assert!(scene.asked().iter().any(|r| matches!(r, Request::Kit {
            command: talk::kit::Kit::Transfer {mode: talk::kit::Mode::Ask, text, ..}, ..
        } if text.is_empty())));
        scene.hear(vec![Word::News(News::Printed {
            result: Ok(String::new()),
        })]);
        if leave {
            scene.go(Page::New);
        }
        let mut next = row("b", 1, Status::Working);
        next.handoff_from = Some("a".into());
        scene.rows(vec![next.clone()], &[]);
        assert_ne!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
        next.chat = "c".into();
        next.opened = feed::now() + 1;
        scene.rows(vec![next], &[]);
        let page = if leave {
            Page::New
        } else {
            Page::Chat("c".into())
        };
        assert_eq!(scene.desk(|d| d.page.clone()), page);
    }
}

#[gpui::test]
fn a_known_terminal_session_offers_only_direct_handoffs(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let mut active = row("a", 1, Status::Idle);
    active.terminal = Some("shop".into());
    active.live = Some(talk::Live {
        app: "cli".into(),
        busy: false,
    });
    scene.rows(vec![active.clone()], &[]);
    assert!(!scene.sees("transfer"));
    active.session = Some("s1".into());
    scene.rows(vec![active], &[]);
    scene.press("transfer");
    assert!(scene.sees("mode-Latest") && scene.sees("mode-Full"));
    assert!(!scene.sees("mode-Ask") && !scene.sees("mode-Task") && !scene.sees("mode-Independent"));
}

#[gpui::test]
fn the_chooser_keeps_its_source_and_does_not_repeat_a_launch(cx: &mut TestAppContext) {
    use talk::kit::{Kit, Mode};
    let mut scene = Scene::with(cx, Head::default());
    scene.press("transfer");
    assert!(scene.sees("assign"));
    scene.press("give-agents");
    scene.press("to-codex");
    scene.press("give-back");
    scene.press("mode-Full");
    scene.write("follow up");
    scene.press("copy-brief");
    scene.press("copy-brief");
    let requests = |s: &mut Scene| {
        s.asked()
            .into_iter()
            .filter_map(|r| {
                if let Request::Kit {
                    caller, command, ..
                } = r
                {
                    Some((caller, command))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    };
    let transfer = |copy| {
        (
            Some("a".to_string()),
            Kit::Transfer {
                pick: None,
                mode: Mode::Full,
                agent: "codex".into(),
                worktree: false,
                text: "follow up".into(),
                copy,
            },
        )
    };
    assert_eq!(requests(&mut scene), [transfer(true)]);
    scene.hear(vec![Word::News(News::Printed {
        result: Ok("the brief".into()),
    })]);
    assert_eq!(
        scene
            .cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .as_deref(),
        Some("the brief")
    );
    scene.press("assign-go");
    assert_eq!(requests(&mut scene), [transfer(false)]);
    assert!(!scene.sees("assign"));
    scene.rows(vec![row("b", 2, Status::Idle)], &[]);
    scene.go(Page::Chat("b".into()));
    scene.rows(vec![row("c", 3, Status::Working)], &[]);
    scene.hear(vec![Word::News(News::Printed {
        result: Ok("c".into()),
    })]);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
    scene.go(Page::Chat("c".into()));
    scene.press("transfer");
    assert!(scene.sees("mode-Task") && !scene.sees("mode-Latest"));
    scene.press("assign-go");
    assert!(requests(&mut scene).is_empty());
    scene.write("task");
    scene.press("task-tree");
    scene.press("assign-go");
    assert!(
        matches!(requests(&mut scene).as_slice(),[(Some(c),Kit::Transfer{mode:Mode::Task,worktree:true,..})] if c=="c")
    );
    scene.hear(vec![Word::Here]);
    assert!(
        scene
            .model(|m| m.notice().map(|n| n.body.clone()))
            .unwrap()
            .contains("Check the thread list")
    );
}

#[gpui::test]
fn language_from_the_engine_changes_the_open_window_without_an_echo(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("window.json");
    let mut scene = Scene::new(cx, Some(file.clone()), vec![row("a", 1, Status::Idle)]);
    assert!(scene.asked.take().contains(&Request::Language {
        version: VERSION,
        choice: Some(Language::Auto),
        initial: true,
    }));
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.write("keep this");
    scene.press("look-of-list");
    scene.press("look-language");
    scene.hear(vec![Word::News(News::Language {
        choice: Language::En,
    })]);
    scene.pass(600);
    assert_eq!(over(&scene), Some("look"));
    assert_eq!(scene.field(), "keep this");
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    assert_eq!(saved["language"], "en");
    let updates = scene.asked.take();
    assert!(
        !updates
            .iter()
            .any(|r| matches!(r, Request::Language { .. }))
    );
    assert!(
        !updates
            .iter()
            .any(|r| matches!(r, Request::PhoneTheme { .. }))
    );
    scene.press("language-en");
    assert!(scene.asked.take().contains(&Request::Language {
        version: VERSION,
        choice: Some(Language::En),
        initial: false,
    }));
}

#[gpui::test]
fn language_settings_show_save_failure_and_recover_without_losing_drafts(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("window.json");
    std::fs::create_dir(&file).unwrap();
    let mut scene = Scene::new(cx, Some(file.clone()), vec![row("a", 1, Status::Idle)]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.write("keep these words");
    scene.press("look-of-list");
    scene.press("look-language");
    scene.press("language-en");
    scene.pass(600);
    assert!(scene.sees("settings-save-error"));
    assert!(scene.model(|m| m.notice().is_some()));
    assert_eq!(over(&scene), Some("look"));
    assert_eq!(scene.field(), "keep these words");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    std::fs::remove_dir(&file).unwrap();
    scene.press("language-en");
    scene.pass(600);
    assert!(!scene.sees("settings-save-error"));
    assert!(scene.model(|m| m.notice().is_none()));
    assert_eq!(over(&scene), Some("look"));
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    assert_eq!(saved["language"], "en");
    assert!(saved["drafts"].to_string().contains("keep these words"));
}

#[gpui::test]
fn the_list_tabs_preserve_choices_and_lead_to_the_keyboard_help(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.write("draft");
    scene.press("look-of-list");
    scene.press("look-dense");
    let chosen = scene.desk(|d| d.kept.list.shape);
    scene.press("look-language");
    assert!(scene.sees("language-auto"));
    assert!(!scene.sees("look-dense"));
    scene.press("look-list");
    assert!(scene.sees("look-dense"));
    assert_eq!(scene.desk(|d| d.kept.list.shape), chosen);
    scene.press("look-keys");
    assert_eq!(over(&scene), Some("keys"));
    scene.keys("escape");
    assert_eq!(scene.field(), "draft");
}

#[gpui::test]
fn the_gear_and_the_settings_key_open_the_same_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("window.json");
    let mut scene = Scene::new(cx, Some(file.clone()), vec![row("a", 1, Status::Idle)]);
    scene.write("draft");
    scene.press("preferences");
    assert_eq!(over(&scene), Some("app-settings"));
    scene.press("settings-tree");
    scene.press("settings-all");
    scene.press("settings-preview");
    let panel = scene.desk(|d| d.kept.panel.clone());
    assert!(panel.tree && panel.row && panel.source);
    scene.press("settings-larger");
    assert_eq!(scene.cx.update(|w, _| w.content_zoom()), 1.1);
    // GPUI reports logical bounds and receives physical mouse coordinates.
    let reset = scene
        .cx
        .debug_bounds("settings-reset")
        .unwrap()
        .center()
        .map(|p| p * 1.1);
    scene.cx.simulate_click(reset, Modifiers::default());
    scene.cx.run_until_parked();
    assert_eq!(scene.cx.update(|w, _| w.content_zoom()), 1.);
    scene.press("settings-keys");
    assert_eq!(over(&scene), Some("keys"));
    scene.keys("escape");
    scene.keys(if cfg!(target_os = "macos") {
        "cmd-,"
    } else {
        "ctrl-,"
    });
    assert_eq!(over(&scene), Some("app-settings"));
    scene.press("settings-list");
    assert_eq!(over(&scene), Some("look"));
    scene.keys("escape");
    assert_eq!(scene.field(), "draft");
    scene.pass(600);
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    for key in ["tree", "row", "source"] {
        assert_eq!(persisted["panel"][key], true);
    }
}
#[gpui::test]
fn desktop_does_not_offer_phone_pairing(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    assert!(!scene.sees("phone"));
}

#[gpui::test]
fn standalone_theme_search_finds_bundled_names(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    for (query, button) in [
        ("Atom", "theme-atom"),
        ("Win98", "theme-win98"),
        ("Stillglass", "theme-glass"),
    ] {
        reading::option(&mut scene, query, button);
        scene.frame(240);
    }
}

#[gpui::test]
fn standalone_theme_switch_keeps_the_composer_and_keys(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.write("keep the draft");
    scene.press("preferences");
    scene.frame(240);
    for (button, dark) in [
        ("theme-glass", true),
        ("theme-win98", false),
        ("theme-atom", true),
        ("theme-light", false),
        ("theme-dark", true),
    ] {
        scene.press(button);
        scene.frame(240);
        assert_eq!(scene.cx.update(|_, cx| Look::of(cx).dark), dark);
    }
    scene.keys("escape");
    assert_eq!(scene.field(), "keep the draft");
    scene.asked();
    scene.keys("cmd-k");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Past { .. }))
    );
}

#[gpui::test]
fn returning_to_stillglass_keeps_a_custom_profile_shortcut(cx: &mut TestAppContext) {
    struct ProfileKeys(PathBuf);
    impl desk::Host for ProfileKeys {
        fn keyboard(&self) -> Option<PathBuf> {
            Some(self.0.clone())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("keys.json");
    let keys = b"{\n  \"layout:kit\": { \"ctrl-shift-j\": \"kit.search\" }\n}\n";
    std::fs::write(&profile, keys).unwrap();

    let mut scene = Scene::three(cx);
    scene.cx.update(|_, cx| {
        scene.shell.update(cx, |shell, cx| {
            shell.watch_keys(
                dir.path().join("native-keys.json"),
                Rc::new(ProfileKeys(profile.clone())),
                cx,
            );
        });
    });

    let desktop = scene.cx.update(|_, cx| Look::of(cx));
    scene.shell.update_in(&mut scene.cx, |shell, window, cx| {
        shell.follow_desktop(Rc::new(()), window, cx);
    });
    scene.write("keep this draft");
    let search = |scene: &mut Scene| {
        scene.keys("ctrl-shift-j");
        assert_eq!(over(scene), Some("find"));
        scene.keys("escape");
        assert_eq!(scene.field(), "keep this draft");
        assert_eq!(std::fs::read(&profile).unwrap().as_slice(), keys);
    };

    search(&mut scene);
    // Light and Win98 share a white background. Check the foreground too.
    let colors = |back, text| {
        (
            gpui::Hsla::from(gpui::rgb(back)),
            gpui::Hsla::from(gpui::rgb(text)),
        )
    };
    let palette = |look: Look| (look.back, look.text);
    let glass = colors(0x000000, 0xebebef);
    for (button, expected) in [
        ("theme-glass", glass),
        ("theme-light", palette(Look::light())),
        ("theme-win98", colors(0xffffff, 0x000000)),
        ("theme-dark", palette(Look::dark())),
        ("theme-atom", colors(0x21252b, 0xabb2bf)),
        ("theme-auto", palette(desktop)),
        ("theme-glass", glass),
    ] {
        scene.press("preferences");
        scene.frame(240);
        scene.press(button);
        scene.frame(240);
        let look = scene.cx.update(|_, cx| Look::of(cx));
        assert_eq!(palette(look), expected, "{button}");
        assert_eq!(look.stillglass, button == "theme-glass", "{button}");
        scene.keys("escape");
        assert_eq!(scene.field(), "keep this draft", "{button}");
        search(&mut scene);
    }
}

// Files stay local inside the editor. Only the handoff to a host app
// translates a WSL path to the selected distribution's network share.
fn host_path(path: &str) -> String {
    #[cfg(target_os = "linux")]
    if let Ok(distro) = std::env::var("WSL_DISTRO_NAME") {
        let config = std::fs::read_to_string("/etc/wsl.conf").unwrap_or_default();
        let paths = client::wsl::Paths::new(&distro, &config);
        return paths.windows(path).unwrap().replace('/', "\\");
    }
    path.to_owned()
}

fn host_url(path: &str, suffix: &str) -> String {
    feed::places::file_url(&host_path(path), suffix)
}
