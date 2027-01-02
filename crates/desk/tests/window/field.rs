//! The message field with its menus, and what stands on it.

mod agents;
mod goals;
mod later;

use super::*;
use gpui::{ClipboardEntry, ClipboardItem, ExternalPaths, FileDropEvent, ImageFormat, px, size};

/// A thread of an agent that can do this, with this going on in it.
fn scene(cx: &mut TestAppContext, agent: AgentRow, head: Head) -> Scene {
    let mut scene = Scene::with(cx, head);
    scene.hear(vec![Word::News(News::Agent(agent))]);
    scene.asked();
    scene
}

fn head(scene: &mut Scene, head: Head) {
    let update = Update {
        head: Some(head),
        ..Update::default()
    };
    scene.hear(vec![Word::News(News::Update {
        chat: "a".into(),
        update: Box::new(update),
    })]);
}

fn draft(scene: &Scene) -> desk::Draft {
    let shell = &scene.shell;
    shell.read_with(&scene.cx, |s, cx| s.composer.read(cx).draft(cx))
}

fn files(scene: &Scene) -> Vec<String> {
    let name = |f: &String| f.rsplit('/').next().unwrap().to_owned();
    draft(scene).files.iter().map(name).collect()
}

fn wide(scene: &mut Scene, wide: f32) {
    scene.cx.simulate_resize(size(px(wide), px(800.)));
    scene.cx.run_until_parked();
}

fn placeholder(scene: &Scene) -> &'static str {
    let shell = &scene.shell;
    shell.read_with(&scene.cx, |s, cx| s.composer.read(cx).placeholder(cx))
}

fn tall(scene: &mut Scene) -> f32 {
    scene
        .cx
        .debug_bounds("field: lit")
        .unwrap()
        .size
        .height
        .into()
}

#[gpui::test]
fn the_field_grows_with_its_words_and_keeps_the_keyboard(cx: &mut TestAppContext) {
    let context = Some((50_000, 200_000));
    let head = Head {
        context,
        ..Head::default()
    };
    let mut scene = Scene::with(cx, head);
    let one = tall(&mut scene);
    for _ in 1..12 {
        scene.keys("shift-enter");
    }
    let most = tall(&mut scene);
    assert_eq!(((most - one) / 22.).round(), 11.);
    scene.keys("shift-enter shift-enter shift-enter");
    assert_eq!(tall(&mut scene), most);
    // A menu borrows the keyboard: the field looks as before and has it again.
    scene.press("access");
    assert!(scene.sees("field: lit"));
    scene.keys("escape");
    scene.write("x");
    assert!(scene.field().ends_with('x'));
    // The empty part of the card is the field, too.
    scene.cx.update(|window, cx| window.blur(cx));
    assert!(scene.sees("field: dim"));
    let card = scene.cx.debug_bounds("field: dim").unwrap();
    let empty = gpui::point(card.center().x, card.bottom() - px(20.));
    scene.cx.simulate_click(empty, Modifiers::default());
    assert!(scene.sees("field: lit"));
    // A new thread has room for a second line.
    scene.go(Page::New);
    assert_eq!(((tall(&mut scene) - one) / 22.).round(), 1.);
}

#[gpui::test]
fn the_empty_field_says_what_it_is_for(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    assert_eq!(placeholder(&scene), "Message. / for commands");
    let blocked = |what| Head {
        status: Status::Blocked,
        asks: vec![Ask {
            id: "1".into(),
            from: None,
            what,
        }],
        ..Head::default()
    };
    head(&mut scene, blocked(leave("1").what));
    assert_eq!(placeholder(&scene), "Or write what to do instead");
    let questions = AskWhat::Questions {
        questions: vec![Question {
            id: "q".into(),
            header: String::new(),
            text: "Which?".into(),
            many: false,
            attachments: false,
            options: vec![],
        }],
    };
    let mut other = blocked(questions);
    other.asks[0].id = "2".into();
    head(&mut scene, other);
    assert_eq!(placeholder(&scene), "Or write your own answer");
    scene.go(Page::New);
    let words = "Describe the task. @ for files, / for commands";
    assert_eq!(placeholder(&scene), words);
}

#[gpui::test]
fn files_come_by_the_button_by_a_drop_and_by_a_paste(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let file = Some(root.path().join("window.json"));
    let mut scene = Scene::new(cx, file, vec![row("a", 1, Status::Idle)]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.press("attach");
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec!["/w/a.rs".into(), "/w/b.png".into()]));
    scene.cx.run_until_parked();
    assert_eq!(files(&scene), ["a.rs", "b.png"]);
    assert!(scene.sees("file: a.rs") && scene.sees("picture: b.png"));
    // Anywhere over the conversation. One that is there already comes once.
    let position = gpui::point(px(700.), px(200.));
    let paths = |all: &[&str]| ExternalPaths(all.iter().map(PathBuf::from).collect());
    scene.cx.simulate_event(FileDropEvent::Entered {
        position,
        paths: paths(&["/w/c.md", "/w/a.rs"]),
    });
    scene.cx.simulate_event(FileDropEvent::Submit { position });
    scene.cx.run_until_parked();
    assert_eq!(files(&scene), ["a.rs", "b.png", "c.md"]);
    // A file manager copies the files together with their names.
    let copied = |entries| ClipboardItem { entries };
    let words = |w: &str| {
        ClipboardItem::new_string(w.into())
            .into_entries()
            .next()
            .unwrap()
    };
    let from_there = vec![
        ClipboardEntry::ExternalPaths(paths(&["/w/d.txt"])),
        words("d.txt"),
    ];
    scene.cx.write_to_clipboard(copied(from_there));
    scene.keys("cmd-v");
    assert_eq!((files(&scene).len(), scene.field().as_str()), (4, ""));
    // A picture that agents don't take becomes one that they do.
    let picture = |format, kind| {
        let mut data = std::io::Cursor::new(vec![]);
        let dot = image::RgbImage::new(3, 2);
        dot.write_to(&mut data, kind).unwrap();
        ClipboardEntry::Image(gpui::Image::from_bytes(format, data.into_inner()))
    };
    let shot = picture(ImageFormat::Tiff, image::ImageFormat::Tiff);
    scene.cx.write_to_clipboard(copied(vec![shot]));
    scene.keys("cmd-v");
    let kept = draft(&scene).files.pop().unwrap();
    let path = PathBuf::from(&kept);
    assert!(
        path.extension().is_some_and(|ext| ext == "png")
            && path
                .parent()
                .and_then(std::path::Path::file_name)
                .is_some_and(|name| name == "pasted"),
        "{kept}"
    );
    let size = image::open(&kept).unwrap();
    assert_eq!((size.width(), size.height()), (3, 2));
    // With words beside it the words are meant.
    let both = vec![
        words("a cell"),
        picture(ImageFormat::Png, image::ImageFormat::Png),
    ];
    scene.cx.write_to_clipboard(copied(both));
    scene.keys("cmd-v");
    assert_eq!((files(&scene).len(), scene.field().as_str()), (5, "a cell"));
    // The cross takes one off, and files alone are a message.
    scene.press("off-0");
    assert_eq!(files(&scene)[0], "b.png");
    scene.keys("cmd-a backspace");
    scene.asked();
    scene.keys("enter");
    let asked = scene.asked();
    let sent = asked.iter().find_map(|r| match r {
        Request::Send { message, .. } => Some((message.text.as_str(), message.files.len())),
        _ => None,
    });
    assert_eq!(sent, Some(("", 4)));
    assert!(draft(&scene).is_empty());
    scene.keys("enter");
    assert_eq!(scene.sent(), []);
}

#[cfg(target_os = "linux")]
#[test]
fn wsl_maps_picked_dropped_and_pasted_files_before_sending() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .env("HOME", root)
        .env("HERDR_APP_HOME", root.join("profile"))
        .env("HERDR_NATIVE_HOME", root.join("engine"))
        .env("HC_SESSION", "test-wsl-window")
        .env("WSL_DISTRO_NAME", "Shop")
        .env("HERDR_NATIVE_LANG", "en")
        .args(["--exact", "field::wsl_window", "--ignored"])
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
}

#[cfg(target_os = "linux")]
#[gpui::test]
#[ignore = "the parent test supplies a private WSL distribution"]
fn wsl_window(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let shot = root.join("Чай с мятой.png");
    image::RgbImage::new(8, 6).save(&shot).unwrap();
    let host = format!(
        r"\\wsl.localhost\Shop{}",
        shot.to_str().unwrap().replace('/', r"\")
    );
    let mut scene = Scene::new(
        cx,
        Some(root.join("window.json")),
        vec![row("a", 1, Status::Idle)],
    );
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.press("attach");
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec![host.into()]));
    scene.cx.run_until_parked();
    assert!(scene.sees("picture: Чай с мятой.png"));
    let position = gpui::point(px(700.), px(200.));
    let paths = |all: &[&str]| ExternalPaths(all.iter().map(PathBuf::from).collect());
    scene.cx.simulate_event(FileDropEvent::Entered {
        position,
        paths: paths(&[r"\\wsl$\shop\work\shop\order.txt"]),
    });
    scene.cx.simulate_event(FileDropEvent::Submit { position });
    scene.cx.run_until_parked();
    for offer in [
        vec![
            r"C:\Shop\R&D.txt",
            r"\\wsl.localhost\Shop\work\shop\order.txt",
        ],
        vec![
            r"\\wsl$\Site\work\shop\wrong.txt",
            r"\\wsl$\Shop\work\shop\other.txt",
        ],
    ] {
        scene
            .cx
            .write_to_clipboard(ClipboardEntry::ExternalPaths(paths(&offer)).into());
        scene.keys("cmd-v");
    }
    let conf = std::fs::read_to_string("/etc/wsl.conf").unwrap_or_default();
    let maps = client::wsl::Paths::new("Shop", &conf);
    let drive = maps.linux("C:/Shop/R&D.txt");
    let mut expected = vec![shot.to_str().unwrap(), "/work/shop/order.txt"];
    expected.extend(drive.as_deref());
    assert_eq!(draft(&scene).files, expected);
    scene
        .cx
        .write_to_clipboard(ClipboardItem::new_image(&gpui::Image::from_bytes(
            ImageFormat::Png,
            std::fs::read(&shot).unwrap(),
        )));
    scene.keys("cmd-v");
    scene.cx.run_until_parked();
    let paste = draft(&scene).files.last().unwrap().clone();
    assert!(PathBuf::from(&paste).starts_with(root.join("pasted")));
    assert_eq!(image::image_dimensions(&paste).unwrap(), (8, 6));
    expected.push(&paste);
    assert_eq!(draft(&scene).files, expected);
    scene.asked();
    scene.keys("enter");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Send { message, .. } if message.files == expected))
    );
}

#[gpui::test]
fn the_context_is_compacted_after_the_turn(cx: &mut TestAppContext) {
    let mut one = agent("claude");
    one.can.compact = true;
    let busy = Head {
        status: Status::Working,
        context: Some((182_000, 200_000)),
        ..Head::default()
    };
    let mut scene = scene(cx, one.clone(), busy);
    scene.write("half a word");
    scene.press("context");
    assert!(scene.sees("menu: Context: 182K of 200K, 91%"));
    scene.press("line-1");
    // Behind the turn, and what is being written stays.
    assert_eq!(scene.sent(), [("/compact".into(), false)]);
    assert_eq!(scene.field(), "half a word");
    one.can.compact = false;
    scene.hear(vec![Word::News(News::Agent(one.clone()))]);
    scene.press("context");
    assert!(scene.sees("menu: claude can't compact a conversation on request"));
    scene.keys("escape");
    scene.go(Page::New);
    scene.asked();
    scene.write("/compact");
    scene.keys("enter");
    assert_eq!(scene.field(), "/compact");
    assert!(scene.sent().is_empty());
    assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
    assert!(scene.sees("field-issue"));
    scene.keys("cmd-a backspace");
    one.can.compact = true;
    scene.hear(vec![Word::News(News::Agent(one))]);
    scene.write("/compact");
    scene.keys("enter");
    assert_eq!(scene.field().trim(), "/compact");
    assert!(scene.sees("field-issue"));
    assert!(scene.sent().is_empty());
}

fn named(id: &str) -> talk::Model {
    talk::Model {
        id: id.into(),
        name: id.into(),
        ..talk::Model::default()
    }
}

#[gpui::test]
fn many_models_are_a_press_and_a_search_away(cx: &mut TestAppContext) {
    let mut one = agent("claude");
    one.models = (0..100).map(|n| named(&format!("m{n}"))).collect();
    let on_it = Head {
        model: Some("m50".into()),
        ..Head::default()
    };
    let mut scene = scene(cx, one, on_it);
    scene.press("model");
    // The first five and the one in force, then a line for the rest.
    assert!(scene.sees("line-6") && scene.sees("line-7") && !scene.sees("line-8"));
    scene.press("line-7");
    assert!(scene.sees("menu: And more: 20, narrow the search"));
    scene.write("M7");
    assert!(!scene.sees("menu: And more: 20, narrow the search"));
    // m7, m70 and on.
    scene.keys("down enter");
    let set = |r: &Request| match r {
        Request::Set { settings, .. } => settings.model.clone(),
        _ => None,
    };
    assert_eq!(scene.asked().iter().find_map(set), Some("m70".into()));
    scene.press("model");
    scene.press("line-7");
    scene.write("nothing");
    assert!(scene.sees("menu: There is no such model"));
}

#[gpui::test]
fn the_model_menu_has_what_the_model_can(cx: &mut TestAppContext) {
    let mut one = agent("claude");
    one.can.speed_costs = true;
    one.models[0].speeds = vec![("fast".into(), "Fast".into())];
    let settings = |scene: &mut Scene| {
        let set = scene.asked().into_iter().find_map(|r| match r {
            Request::Set { settings, .. } => Some(settings),
            _ => None,
        });
        set.expect("a choice")
    };
    let mut scene = scene(cx, one, Head::default());
    scene.press("model");
    scene.press("line-1");
    assert_eq!(settings(&mut scene).model.as_deref(), Some("big"));
    assert!(!scene.sees("fast"));
    scene.press("model");
    assert!(scene.sees("choice: Standard"));
    assert!(scene.sees("menu: A faster answer is paid from usage credits, beyond the plan"));
    scene.press("choice: Fast");
    assert_eq!(settings(&mut scene).speed.as_deref(), Some("fast"));
    assert!(scene.sees("fast"));
    scene.press("model");
    scene.press("choice: High");
    assert_eq!(settings(&mut scene).effort.as_deref(), Some("high"));
    // The other one has neither, and nothing of it stays.
    scene.press("model");
    scene.press("line-2");
    let left = settings(&mut scene);
    assert_eq!((left.effort, left.speed), (None, None));
    scene.press("model");
    assert!(!scene.sees("choice: Standard") && !scene.sees("choice: Usual"));
    scene.press("line-1");
    assert_eq!(settings(&mut scene).speed, None);
    assert!(!scene.sees("fast"));
}

#[gpui::test]
fn the_model_button_and_menu_use_the_agent_label_and_its_speed_warning(cx: &mut TestAppContext) {
    let mut one = agent("claude");
    one.models[0].id = "opus".into();
    one.models[0].name = "Opus 5.6".into();
    one.models[0].speeds = vec![("fast".into(), "Fast".into())];
    let mut scene = scene(cx, one, Head::default());
    scene.press("model");
    scene.press("line-1");
    assert!(scene.sees("model label: Opus 5.6"));
    scene.press("model");
    assert!(scene.sees("menu: A faster answer uses the limits up sooner"));
    let first = scene.cx.debug_bounds("choice: Standard").unwrap();
    let next = scene.cx.debug_bounds("choice: Fast").unwrap();
    assert!(first.right() <= next.left());
    scene.press("choice: Standard");
    assert!(!scene.sees("fast"));
}

#[gpui::test]
fn an_agent_without_models_is_asked_for_them(cx: &mut TestAppContext) {
    let mut one = agent("claude");
    one.models.clear();
    let mut scene = scene(cx, one.clone(), Head::default());
    let asks = |scene: &mut Scene| {
        let all = scene.asked();
        all.iter()
            .filter(|r| matches!(r, Request::Commands { .. }))
            .count()
    };
    let told = |commands| {
        vec![Word::News(News::Commands {
            agent: "claude".into(),
            folder: "/w/shop".into(),
            commands,
        })]
    };
    scene.press("model");
    assert_eq!(asks(&mut scene), 1);
    assert!(scene.sees("menu: Asking for the list of models…"));
    scene.hear(told(None));
    let failed = "menu: The agent did not tell its models. Open the menu again to ask once more";
    assert!(scene.sees(failed));
    scene.keys("escape");
    scene.press("model");
    assert_eq!(asks(&mut scene), 1);
    assert!(scene.sees("menu: Asking for the list of models…"));
    scene.hear(told(Some(vec![])));
    assert!(scene.sees("menu: The agent chooses the model itself"));
    one.models = vec![named("m1")];
    scene.hear(vec![Word::News(News::Agent(one))]);
    assert!(scene.sees("line-1"));
}

#[gpui::test]
fn the_buttons_show_what_is_in_force(cx: &mut TestAppContext) {
    let mut one = agent("claude");
    let mut scene = scene(cx, one.clone(), Head::default());
    assert!(scene.sees("way: As configured"));
    assert!(!scene.sees("model-effort"));
    // Of the agent's own settings, until something else is chosen here.
    one.usual = Settings {
        model: Some("big".into()),
        effort: Some("high".into()),
        access: Some(Access::Edits),
        ..Settings::default()
    };
    scene.hear(vec![Word::News(News::Agent(one))]);
    assert!(scene.sees("way: Edit freely"));
    assert!(scene.sees("model label: big") && scene.sees("model-effort"));
    let force = scene.desk(|d| d.in_force());
    assert_eq!(force.effort.as_deref(), Some("high"));
    assert_eq!(scene.desk(|d| d.settings()), Settings::default());
    scene.press("access");
    scene.press("line-3");
    assert!(scene.sees("way: Plan only"));
    // A narrow field keeps the marks.
    wide(&mut scene, 640.);
    assert!(scene.sees("access") && !scene.sees("way: Plan only"));
    wide(&mut scene, 1_200.);
    assert!(scene.sees("way: Plan only"));
}

#[gpui::test]
fn the_branch_stands_under_the_field(cx: &mut TestAppContext) {
    let mut on = row("a", 1, Status::Idle);
    on.branch = Some("fix-login".into());
    let mut scene = Scene::new(cx, None, vec![on]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    assert!(scene.sees("branch: fix-login"));
}

#[gpui::test]
fn the_agent_starts_while_the_first_message_is_written(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.asked();
    let ahead = |scene: &mut Scene| {
        scene
            .cx
            .executor()
            .advance_clock(Duration::from_millis(400));
        scene.cx.run_until_parked();
        let one = |r| match r {
            Request::Ahead { chat, settings, .. } => Some((chat, settings.model)),
            _ => None,
        };
        scene
            .asked()
            .into_iter()
            .filter_map(one)
            .collect::<Vec<_>>()
    };
    scene.write("fix");
    assert_eq!(scene.asked(), []);
    let first = ahead(&mut scene);
    assert_eq!(first.len(), 1);
    scene.write(" the login");
    assert_eq!(ahead(&mut scene), []);
    // With another model it is another one.
    scene.press("model");
    scene.press("line-1");
    let second = ahead(&mut scene);
    assert_eq!(second[0].1.as_deref(), Some("big"));
    assert_ne!(second[0].0, first[0].0);
    scene.keys("enter");
    let new = scene.asked().into_iter().find_map(|r| match r {
        Request::New { chat, .. } => Some(chat),
        _ => None,
    });
    assert_eq!(new, Some(second[0].0.clone()));
    // In a thread that is there nothing has to start.
    scene.write("more");
    assert_eq!(ahead(&mut scene), []);
}

#[gpui::test]
fn the_tasks_stay_while_something_is_left(cx: &mut TestAppContext) {
    let task = |id: &str, state| Task {
        id: id.into(),
        text: format!("task {id}"),
        state,
    };
    let tasks = vec![
        task("1", TaskState::Done),
        task("2", TaskState::Now),
        task("3", TaskState::Todo),
    ];
    let of = |status, tasks| Head {
        status,
        tasks,
        ..Head::default()
    };
    let mut scene = Scene::with(cx, of(Status::Working, tasks.clone()));
    scene.press("Tasks 1 of 3");
    assert!(scene.sees("task: Done task 1") && scene.sees("task: Todo task 3"));
    // While it works there is no cross.
    assert!(!scene.sees("tasks-off"));
    head(&mut scene, of(Status::Idle, tasks.clone()));
    scene.press("tasks-off");
    assert!(!scene.sees("Tasks 1 of 3"));
    let mut other = tasks.clone();
    other[1].state = TaskState::Done;
    head(&mut scene, of(Status::Idle, other));
    assert!(scene.sees("Tasks 2 of 3"));
    let many = (0..40).map(|n| task(&format!("{n:02}"), TaskState::Todo));
    head(&mut scene, of(Status::Working, many.collect()));
    let first = scene.cx.debug_bounds("task: Todo task 00").unwrap();
    let field = scene.cx.debug_bounds("field: lit").unwrap();
    assert!(field.top() - first.top() < px(330.));
    let done = tasks.into_iter().map(|t| task(&t.id, TaskState::Done));
    head(&mut scene, of(Status::Idle, done.collect()));
    assert!(!scene.sees("Tasks 3 of 3"));
}

pub(super) fn job(id: &str, agent: bool) -> Job {
    Job {
        id: id.into(),
        item: format!("step-{id}"),
        agent,
        title: format!("work {id}"),
        now: String::new(),
        since: 1,
        back: true,
        tokens: None,
        log: None,
    }
}

#[gpui::test]
fn an_acp_job_explains_why_there_is_no_separate_stop_button(cx: &mut TestAppContext) {
    let mut acp = agent("cursor");
    acp.acp = Some(Box::new(AcpInfo {
        modes: vec![Access::Ask],
        install: String::new(),
        minimum: String::new(),
        site: String::new(),
        login: vec![],
        resume: vec![],
    }));
    let mut scene = scene(
        cx,
        acp,
        Head {
            jobs: vec![job("1", false), job("2", true), job("3", false)],
            ..Head::default()
        },
    );
    let mut live = row("a", 1, Status::Idle);
    live.agent = "cursor".into();
    scene.rows(vec![live], &[]);
    scene.press("1 subagent · 2 commands");
    assert!(scene.sees("whole-agent") && !scene.sees("stop: work 1"));
    scene.hear(vec![Word::News(News::Reply {
        to: 99,
        error: Some(Refusal::NotWaiting),
    })]);
    assert_eq!(
        scene
            .model(|m| m.notice().map(|n| n.body.clone()))
            .as_deref(),
        Some("The agent no longer waits for an answer")
    );
}

#[gpui::test]
fn each_codex_background_stop_targets_its_own_job_even_after_a_reorder(cx: &mut TestAppContext) {
    let mut codex = agent("codex");
    codex.can.stop_job = true;
    let of = |jobs| Head {
        jobs,
        ..Default::default()
    };
    let command = job("build", false);
    let agent = job("review", true);
    let other = job("test", false);
    let mut scene = scene(
        cx,
        codex,
        of(vec![command.clone(), agent.clone(), other.clone()]),
    );
    let mut live = row("a", 1, Status::Idle);
    live.agent = "codex".into();
    scene.rows(vec![live], &[]);
    scene.press("1 subagent · 2 commands");
    scene.frame(200);
    scene.asked();
    let stop = |id: &str| Request::StopJob {
        chat: "a".into(),
        job: id.into(),
    };
    scene.press("stop: work build");
    assert_eq!(scene.asked(), [stop("build")]);
    head(&mut scene, of(vec![other.clone(), agent.clone(), command]));
    scene.press("stop: work review");
    assert_eq!(scene.asked(), [stop("review")]);
    head(&mut scene, of(vec![other]));
    scene.hear(vec![Word::News(News::Reply {
        to: 99,
        error: Some(Refusal::Over),
    })]);
    assert_eq!(
        scene
            .model(|m| m.notice().map(|n| n.body.clone()))
            .as_deref(),
        Some("It has ended already")
    );
    assert!(!scene.sees("stop: work review") && scene.sees("stop: work test"));
    assert!(scene.asked().is_empty());
}

#[gpui::test]
fn work_in_the_background_has_a_list(cx: &mut TestAppContext) {
    let mut one = agent("claude");
    one.can.stop_job = true;
    let of = |jobs| Head {
        jobs,
        ..Head::default()
    };
    let jobs = vec![job("1", false), job("2", true), job("3", false)];
    let mut scene = scene(cx, one, of(jobs));
    scene.press("1 subagent · 2 commands");
    let at = |scene: &mut Scene, what| scene.cx.debug_bounds(what).unwrap().top();
    assert!(at(&mut scene, "job: work 2") < at(&mut scene, "job: work 1"));
    let reads = |scene: &mut Scene| {
        let all = scene.asked();
        all.iter()
            .filter(|r| matches!(r, Request::Job { job, .. } if job == "1"))
            .count()
    };
    scene.asked();
    scene.frame(200);
    scene.press("job: work 1");
    assert_eq!(reads(&mut scene), 1);
    let printed = |text: Option<&str>| {
        vec![Word::News(News::Job {
            chat: "a".into(),
            job: "1".into(),
            text: text.map(Into::into),
        })]
    };
    scene.hear(printed(Some(" \n")));
    assert!(scene.sees("printed: No output yet"));
    let long: Vec<String> = (1..=20).map(|n| format!("l{n}")).collect();
    scene.hear(printed(Some(&long.join("\n"))));
    assert!(
        scene.sees("printed: l7\nl8\nl9\nl10\nl11\nl12\nl13\nl14\nl15\nl16\nl17\nl18\nl19\nl20")
    );
    scene.hear(printed(None));
    assert!(scene.sees("printed: The agent shows the output when the command ends"));
    // Read again while it is before the eyes.
    scene.frame(1_600);
    assert_eq!(reads(&mut scene), 1);
    scene.press("job: work 1");
    scene.frame(5_000);
    assert_eq!(reads(&mut scene), 0);
    scene.press("stop: work 3");
    let stop = Request::StopJob {
        chat: "a".into(),
        job: "3".into(),
    };
    assert_eq!(scene.asked(), [stop]);
    let left = vec![job("1", false), job("3", false)];
    head(&mut scene, of(left));
    assert!(scene.sees("2 commands in the background"));
    head(&mut scene, of(vec![]));
    head(&mut scene, of(vec![job("4", false)]));
    assert!(!scene.sees("job: work 4"));
}

#[gpui::test]
fn a_subagent_of_the_list_is_shown_in_the_conversation(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.go(Page::Chat("a".into()));
    let item = |id: String, over, body| Item {
        id,
        at: 1,
        end: Some(2),
        over,
        body,
    };
    let said = |n: usize| {
        let text = "Words of an answer.\n\n".repeat(20);
        item(format!("t{n}"), true, Body::Text { text })
    };
    let act = Act::Agent {
        about: "look around".into(),
        prompt: "Look at the shop".into(),
    };
    let mut step = Step::new(act);
    (step.back, step.job) = (true, Some("2".into()));
    let mut items = vec![item("step-2".into(), false, Body::Step(step))];
    items.extend((0..5).map(said));
    let jobs = vec![job("2", true)];
    let of = Head {
        jobs,
        ..Head::default()
    };
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items,
        head: Box::new(of),
    })]);
    let feed = scene.model(|m| m.here().unwrap().feed.clone());
    let top =
        |scene: &Scene| feed.read_with(&scene.cx, |f, _| f.list().logical_scroll_top().item_ix);
    let rows = |scene: &Scene| feed.read_with(&scene.cx, |f, _| f.rows().len());
    let (before, folded) = (top(&scene), rows(&scene));
    scene.frame(200);
    scene.press("1 subagent");
    scene.frame(200);
    scene.press("job: work 2");
    assert!(top(&scene) < before);
    // It is unfolded, and the list is away.
    assert!(rows(&scene) > folded);
    assert!(!scene.sees("job: work 2"));
}

#[gpui::test]
fn what_came_too_late_is_said_and_taken_back(cx: &mut TestAppContext) {
    let head = Head {
        status: Status::Working,
        queue: vec![message("q1", "first")],
        ..Head::default()
    };
    let mut scene = Scene::with(cx, head);
    let no = |scene: &mut Scene, error| {
        let reply = News::Reply {
            to: scene.last.get(),
            error: Some(error),
        };
        scene.hear(vec![Word::News(reply)]);
        scene.model(|m| m.notice().map(|n| n.body.clone()))
    };
    scene.write("mine");
    scene.press("edit-0");
    assert_eq!(scene.field(), "mine");
    let said = no(&mut scene, Refusal::Sent);
    assert_eq!(said.as_deref(), Some("Already sent"));
    assert_eq!(scene.field(), "mine");
    let blocked = Head {
        status: Status::Blocked,
        asks: vec![leave("1")],
        ..Head::default()
    };
    super::field::head(&mut scene, blocked);
    scene.keys("enter");
    assert_eq!(scene.field(), "");
    let said = no(&mut scene, Refusal::Answered);
    assert_eq!(said.as_deref(), Some("This question has been answered"));
    assert_eq!(scene.field(), "mine");
}

#[test]
fn background_work_is_orange_in_both_themes() {
    for look in [Look::light(), Look::dark()] {
        assert_eq!(look.background_job, gpui::Hsla::from(gpui::rgb(0xe8833a)));
        assert_ne!(look.background_job, look.works);
        assert_ne!(look.background_job, look.asks);
    }
}

#[gpui::test]
fn standard_and_as_configured_are_distinct_for_a_fast_codex_account(cx: &mut TestAppContext) {
    let mut chat = row("a", 1, Status::Idle);
    chat.agent = "codex".into();
    let mut scene = Scene::new(cx, None, vec![chat]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    let mut codex = agent("codex");
    codex.usual.model = Some("big".into());
    codex.usual.speed = Some("priority".into());
    codex.models[0].speeds = vec![("priority".into(), "Fast".into())];
    scene.hear(vec![Word::News(News::Agent(codex))]);
    scene.asked();
    assert!(scene.sees("fast"));
    for (what, speed, fast) in [
        ("choice: Standard", Some("default"), false),
        ("choice: Fast", Some("priority"), true),
        ("choice: Standard", Some("default"), false),
        ("choice: As configured", None, true),
        ("pick-model-small", Some("default"), false),
        ("pick-model-big", Some("default"), false),
    ] {
        scene.press("model");
        scene.press(what);
        assert_eq!(scene.sees("fast"), fast, "{what}");
        let chosen = scene
            .asked()
            .into_iter()
            .find_map(|r| match r {
                Request::Set { chat, settings } if chat == "a" => Some(settings),
                _ => None,
            })
            .expect("settings sent");
        assert_eq!(chosen.speed.as_deref(), speed, "{what}");
    }
}

#[gpui::test]
fn codex_defaults_survive_inspecting_the_menus_in_both_themes(cx: &mut TestAppContext) {
    let mut chat = row("a", 1, Status::Idle);
    chat.agent = "codex".into();
    let mut scene = Scene::new(cx, None, vec![chat]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    let mut codex = agent("codex");
    codex.usual = Settings {
        model: Some("big".into()),
        effort: Some("high".into()),
        speed: Some("priority".into()),
        access: Some(Access::Plan),
        usual: None,
    };
    codex.models[0].speeds = vec![("priority".into(), "Fast".into())];
    scene.hear(vec![Word::News(News::Agent(codex))]);
    scene.asked();
    for look in [Look::light(), Look::dark()] {
        scene.cx.update(|window, cx| {
            look.install(cx);
            window.refresh();
        });
        scene.cx.run_until_parked();
        assert!(scene.sees("fast") && scene.sees("way: Plan only"));
        scene.press("model");
        assert!(scene.sees("choice: Fast") && scene.sees("choice: High"));
        scene.keys("escape");
        scene.press("access");
        assert!(scene.sees("line-0"));
        scene.keys("escape");
        assert_eq!(scene.desk(|d| d.in_force().access), Some(Access::Plan));
        assert_eq!(scene.desk(|d| d.settings()), Settings::default());
    }
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Set { .. }))
    );
}

#[gpui::test]
fn visual_choice_appends_to_the_existing_draft_without_a_send(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.go(Page::Chat("a".into()));
    let answer = Item {
        id: "answer".into(),
        at: 1,
        end: None,
        over: true,
        body: Body::Text {
            text: "~~~visual\n{\"type\":\"ask\",\"items\":[\"Open shop\"]}\n~~~".into(),
        },
    };
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![answer],
        head: Box::default(),
    })]);
    scene.asked();
    scene.write("Keep this");
    scene.press("visual: Open shop");
    let now = draft(&scene);
    assert!(
        now.text.starts_with("Keep this") && now.text.ends_with("Open shop"),
        "{now:?}"
    );
    assert!(scene.asked().is_empty());
}

#[gpui::test]
fn a_file_dialog_cannot_add_files_to_a_different_thread(cx: &mut TestAppContext) {
    let mut scene = Scene::new(
        cx,
        None,
        vec![row("a", 1, Status::Idle), row("b", 2, Status::Idle)],
    );
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.press("attach");
    scene.press("row-b");
    scene.write("for b");
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec!["/w/shop/cart.rs".into()]));
    scene.cx.run_until_parked();
    assert!(files(&scene).is_empty());
    assert_eq!(scene.field(), "for b");
    scene.press("attach");
    scene.cx.simulate_path_prompt_response(|_| None);
    scene.cx.run_until_parked();
    assert!(files(&scene).is_empty() && !scene.sees("field-issue"));
    scene.press("attach");
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec!["/w/site/index.md".into()]));
    scene.cx.run_until_parked();
    assert_eq!(files(&scene), ["index.md"]);
}

#[gpui::test]
fn the_branch_and_folder_do_not_cover_the_panel_of_a_narrow_window(cx: &mut TestAppContext) {
    let mut on = row("a", 1, Status::Idle);
    let shop = tempfile::tempdir().unwrap();
    let folder = shop.path().join("shop-with-an-extremely-long-folder-name");
    std::fs::create_dir(&folder).unwrap();
    on.folder = folder.to_string_lossy().into_owned();
    on.checkout = on.folder.clone();
    on.branch = Some("feature/delivery-time-in-the-checkout".into());
    let mut scene = Scene::new(cx, None, vec![on]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene
        .cx
        .simulate_resize(gpui::size(gpui::px(850.), gpui::px(600.)));
    scene.keys("cmd-shift-e");
    scene.frame(300);
    let panel = scene.cx.debug_bounds("files").unwrap();
    let footer = scene.cx.debug_bounds("agent-place").unwrap();
    let folder = scene.cx.debug_bounds("chat-folder").unwrap();
    let branch = scene
        .cx
        .debug_bounds("branch: feature/delivery-time-in-the-checkout")
        .unwrap();
    assert!(
        folder.size.width > gpui::px(8.) && branch.size.width > gpui::px(30.),
        "{folder:?} {branch:?}"
    );
    assert!(
        folder.right() <= branch.left()
            && branch.right() <= footer.right()
            && footer.right() < panel.left(),
        "{folder:?} {branch:?} {footer:?} {panel:?}"
    );
    for (button, popup) in [
        ("agent", "popup: agent"),
        ("model", "popup: model"),
        ("access", "popup: access"),
    ] {
        scene.press(button);
        let at = scene.cx.debug_bounds(button).unwrap();
        let card = scene.cx.debug_bounds(popup).unwrap();
        assert!(
            card.right() <= at.right() + gpui::px(1.) && card.bottom() <= at.top(),
            "{button} {at:?} {card:?}"
        );
        scene.keys("escape");
    }
}

#[gpui::test]
fn the_agent_and_model_are_by_send_and_access_is_below(cx: &mut TestAppContext) {
    let mut scene = Scene::with(
        cx,
        Head {
            context: Some((25000, 100000)),
            ..Head::default()
        },
    );
    let mut row = row("a", 1, Status::Idle);
    row.branch = Some("main".into());
    row.settings = Settings {
        model: Some("big".into()),
        effort: Some("high".into()),
        speed: Some("fast".into()),
        ..Settings::default()
    };
    scene.rows(vec![row], &[]);
    scene.frame(250);
    let at = |s: &mut Scene, k| s.cx.debug_bounds(k).unwrap_or_else(|| panic!("no {k}"));
    let plus = at(&mut scene, "attach");
    let context = at(&mut scene, "context");
    let agent = at(&mut scene, "agent");
    let model = at(&mut scene, "model");
    let send = at(&mut scene, "send");
    let folder = at(&mut scene, "chat-folder");
    let branch = at(&mut scene, "branch: main");
    let shield = at(&mut scene, "access");
    assert!(
        plus.right() < context.left()
            && context.right() <= agent.left()
            && agent.right() <= model.left()
            && model.right() <= send.left()
    );
    assert!(
        folder.top() > plus.bottom()
            && folder.right() <= branch.left()
            && branch.right() < shield.left()
            && shield.top() > model.bottom()
    );
    assert!(scene.sees("model-effort") && scene.sees("fast"));
    wide(&mut scene, 600.);
    assert!(
        scene.sees("agent")
            && scene.sees("model")
            && scene.sees("fast")
            && !scene.sees("model-effort")
    );
    scene.keys("cmd-n");
    scene.frame(300);
    let heading = at(&mut scene, "fresh-title");
    assert!(heading.bottom() < at(&mut scene, "field: lit").top());
    assert!(heading.left() >= gpui::px(260.));
    scene.press("access");
    assert!(scene.sees("popup: access"));
}

#[gpui::test]
fn opening_a_saved_acp_chat_waits_for_an_explicit_model_lookup(cx: &mut TestAppContext) {
    let mut chat = row("b", 2, Status::Idle);
    chat.agent = "cursor".into();
    chat.session = Some("saved".into());
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle), chat]);
    let mut cursor = agent("cursor");
    cursor.models.clear();
    cursor.acp = Some(Box::new(AcpInfo {
        modes: vec![Access::Ask, Access::Edits],
        install: String::new(),
        site: String::new(),
        minimum: String::new(),
        login: vec![],
        resume: vec![],
    }));
    scene.hear(vec![Word::News(News::Agent(cursor))]);
    scene.go(Page::Chat("b".into()));
    scene.tell("b", Head::default());
    scene.write("another draft");
    scene.pass(450);
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Ahead { .. } | Request::Commands { .. }))
    );
    scene.press("model");
    let requests = scene.asked();
    assert_eq!(
        requests
            .iter()
            .filter(|r| matches!(r, Request::Commands { agent, .. } if agent == "cursor"))
            .count(),
        1
    );
    assert!(!requests.iter().any(|r| matches!(r, Request::Ahead { .. })));
    assert_eq!(scene.field(), "another draft");
}

#[gpui::test]
fn an_acp_chat_can_return_to_its_known_opening_mode(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let mut cursor = agent("cursor");
    cursor.acp = Some(Box::new(AcpInfo {
        modes: vec![Access::Ask, Access::Edits, Access::Plan, Access::Full],
        install: String::new(),
        site: String::new(),
        minimum: String::new(),
        login: vec![],
        resume: vec![],
    }));
    let mut chat = row("a", 1, Status::Idle);
    chat.agent = "cursor".into();
    scene.hear(vec![Word::News(News::Agent(cursor.clone()))]);
    scene.rows(vec![chat], &[]);
    scene.press("access");
    assert!(scene.sees("line-3") && !scene.sees("line-4"));
    scene.keys("escape");
    cursor.usual.access = Some(Access::Plan);
    scene.hear(vec![Word::News(News::Agent(cursor))]);
    scene.asked();
    assert!(scene.sees("way: Plan only"));
    scene.press("access");
    assert!(scene.sees("line-4"));
    scene.press("line-2");
    assert_eq!(scene.desk(|d| d.settings().access), Some(Access::Edits));
    scene.press("access");
    scene.press("line-0");
    assert!(scene.sees("way: Plan only"));
    assert_eq!(scene.desk(|d| d.settings().access), None);
    let chosen: Vec<_> = scene
        .asked()
        .into_iter()
        .filter_map(|r| match r {
            Request::Set { chat, settings } if chat == "a" => Some(settings.access),
            _ => None,
        })
        .collect();
    assert_eq!(chosen, [Some(Access::Edits), None]);
}

#[gpui::test]
fn an_unavailable_access_is_named_and_cannot_be_chosen(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let mut other = agent("dsh");
    other.acp = Some(Box::new(AcpInfo {
        modes: vec![Access::Edits, Access::Plan],
        install: "install dsh".into(),
        site: String::new(),
        minimum: String::new(),
        login: vec![],
        resume: vec![],
    }));
    scene.hear(vec![Word::News(News::Agent(other))]);
    let mut row = row("a", 1, Status::Idle);
    row.agent = "dsh".into();
    row.settings.access = Some(Access::Full);
    scene.rows(vec![row], &[]);
    assert!(scene.sees("way: Choose the access"));
    scene.press("access");
    assert!(scene.sees("line-1") && !scene.sees("line-2"));
    scene.press("line-1");
    assert!(scene.sees("way: Read only"));
}

#[gpui::test]
fn the_transfer_picker_keeps_settings_separate_and_speed_is_opt_in(cx: &mut TestAppContext) {
    use talk::kit::Kit;
    let mut claude = agent("claude");
    claude.can.speed_costs = true;
    claude.models[0].speeds = vec![("fast".into(), "Fast".into())];
    let mut scene = scene(cx, claude, Head::default());
    let mut original = row("a", 1, Status::Idle);
    original.settings = Settings {
        model: Some("big".into()),
        effort: Some("high".into()),
        speed: Some("fast".into()),
        ..Default::default()
    };
    scene.rows(vec![original.clone()], &[]);
    scene.press("transfer");
    assert!(scene.sees("destination: claude big · High"));
    scene.write("new task");
    scene.press("give-agents");
    scene.press("to-codex");
    scene.press("pick-model-small");
    scene.press("give-back");
    assert!(scene.sees("destination: codex small"));
    scene.press("give-agents");
    scene.press("to-claude");
    scene.press("give-back");
    assert!(scene.sees("destination: claude big · High"));
    scene.press("copy-brief");
    let result = |scene: &mut Scene| {
        let requests = scene.asked();
        assert!(!requests.iter().any(|r| matches!(r, Request::Set { .. })));
        let picked = requests
            .into_iter()
            .find_map(|r| match r {
                Request::Kit {
                    command: Kit::Transfer { pick, text, .. },
                    ..
                } => {
                    assert_eq!(text, "new task");
                    pick
                }
                _ => None,
            })
            .unwrap();
        scene.hear(vec![Word::News(News::Printed {
            result: Ok("brief".into()),
        })]);
        *picked
    };
    let choice = result(&mut scene);
    assert_eq!(choice.model.as_deref(), Some("big"));
    assert_eq!(choice.effort.as_deref(), Some("high"));
    assert_eq!(choice.speed, None);
    scene.press("give-agents");
    scene.press("choice: Fast");
    scene.press("give-back");
    scene.press("copy-brief");
    assert_eq!(result(&mut scene).speed.as_deref(), Some("fast"));
    scene.press("give-agents");
    scene.press("pick-model-small");
    scene.press("give-back");
    scene.press("copy-brief");
    let choice = result(&mut scene);
    assert_eq!(choice.model.as_deref(), Some("small"));
    assert_eq!((choice.effort, choice.speed), (None, None));
    assert_eq!(
        scene.desk(|d| d.row("a").unwrap().settings.clone()),
        original.settings
    );
    scene.press("give-agents");
    scene.press("to-codex");
    scene.press("give-back");
    assert!(scene.sees("destination: codex small"));
}

#[gpui::test]
fn a_written_brief_needs_only_an_agent_and_escape_restores_the_original_dialog(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::with(cx, Head::default());
    scene.press("transfer");
    scene.press("mode-Ask");
    scene.press("give-agents");
    assert!(!scene.sees("pick-model-big") && scene.sees("to-codex"));
    scene.press("to-codex");
    scene.keys("escape");
    assert!(scene.sees("assign") && scene.sees("destination: codex"));
    scene.press("give-agents");
    scene.press("to-codex");
    scene.press("give-back");
    assert!(scene.sees("destination: codex"));
    scene.press("assign-go");
    assert!(scene.asked().iter().any(|r|matches!(r,Request::Kit{command:talk::kit::Kit::Transfer{agent,mode:talk::kit::Mode::Ask,pick:None,..},..} if agent=="codex")));
}

#[gpui::test]
fn the_working_window_is_hidden_for_another_agent_and_returns_on_cancel(cx: &mut TestAppContext) {
    let mut claude = agent("claude");
    claude.name = "Claude Code".into();
    let mut s = scene(
        cx,
        claude,
        Head {
            context: Some((51000, 400000)),
            model: Some("main[1m]".into()),
            ..Default::default()
        },
    );
    let mut codex = agent("codex");
    codex.name = "Codex".into();
    s.hear(vec![Word::News(News::Agent(codex))]);
    s.adapter(true);
    s.write("draft");
    s.press("context");
    assert!(s.sees("menu: Context: 51K of 400K, 13%"));
    s.keys("escape");
    s.press("agent");
    s.control("Claude");
    s.press("line-1");
    assert!(s.sees("next: Codex answers next"));
    assert!(s.sees("learn: will get a short summary of the conversation"));
    assert!(!s.sees("context"));
    assert!(s.sees("model label: Model"));
    s.control("Keep Claude");
    s.frame(210);
    let note = s.cx.debug_bounds("next-agent").unwrap();
    let field = s.cx.debug_bounds("field: lit").unwrap();
    assert!(note.top() >= field.top() && note.bottom() < field.bottom());
    s.press("keep-agent");
    assert!(s.sees("context") && !s.sees("next-agent"));
    assert_eq!(s.desk(|desk| desk.settings().model), None);
    assert_eq!(s.field(), "draft");
    head(
        &mut s,
        Head {
            context: Some((400000, 1000000)),
            ..Default::default()
        },
    );
    s.press("context");
    assert!(s.sees("menu: Context: 400K of 1M, 40%"));
    s.keys("escape");
    head(&mut s, Head::default());
    assert!(!s.sees("context"));
}

#[gpui::test]
fn a_pending_handover_names_the_wait_and_never_steers_the_outgoing_agent(cx: &mut TestAppContext) {
    let mut s = Scene::with(cx, Head::default());
    let mut claude = agent("claude");
    claude.name = "Claude Code".into();
    s.hear(vec![Word::News(News::Agent(claude))]);
    s.adapter(true);
    s.write("continue");
    s.press("agent");
    s.press("line-1");
    for (status, work, copy, hint) in [
        (
            Status::Working,
            false,
            "learn: when Claude finishes",
            "Send, when Claude finishes",
        ),
        (
            Status::Blocked,
            false,
            "learn: when Claude gets an answer and finishes",
            "Send, when Claude gets an answer and finishes",
        ),
        (
            Status::Idle,
            true,
            "learn: when the background work of Claude ends",
            "Send, when the background work of Claude ends",
        ),
    ] {
        let mut current = row("a", 1, status);
        current.going = work.then(|| "review".into());
        s.rows(vec![current], &[]);
        assert!(s.sees(copy));
        assert!(!s.sees("at-once"));
        assert_eq!(s.control("Send")["aria"]["description"], hint);
    }
    let mut known = row("a", 1, Status::Idle);
    known.others.insert("codex".into(), Settings::default());
    s.rows(vec![known], &[]);
    assert!(s.sees("learn: will learn what happened without it"));
    s.press("send");
    assert!(s.sees("next-agent"));
    assert!(
        s.asked()
            .iter()
            .any(|r| matches!(r, Request::Pass{next, message, ..}
        if next.agent == "codex" && message.text=="continue" && !message.now))
    );
}

#[gpui::test]
fn a_saved_empty_chat_changes_agent_without_a_summary(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let mut empty = row("a", 1, Status::Idle);
    empty.turn = 0;
    scene.rows(vec![empty], &[]);
    scene.press("agent");
    scene.press("line-1");
    assert!(!scene.sees("next-agent"));
    scene.write("begin");
    scene.press("send");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Pass{next,message,..}
        if next.agent=="codex" && message.text=="begin"))
    );
}

#[gpui::test]
fn queued_replies_and_files_keep_their_order_and_recipient_through_a_reload(
    cx: &mut TestAppContext,
) {
    let mut files_only = message("q2", "");
    files_only.files = vec!["/shop/logo.png".into(), "/shop/cover.png".into()];
    let reply = "<thread kind=\"reply\" id=\"b\" agent=\"claude\" title=\"shop\" project=\"shop\">\nDone\n<note>hidden</note>\n</thread>";
    let mut codex = agent("codex");
    codex.name = "Codex".into();
    let mut s = scene(
        cx,
        codex,
        Head {
            status: Status::Working,
            queue: vec![message("q1", "review"), files_only, message("q3", reply)],
            ..Head::default()
        },
    );
    let mut current = row("a", 1, Status::Working);
    current.recipients.insert(
        "q1".into(),
        NextAgent {
            agent: "codex".into(),
            ..Default::default()
        },
    );
    s.rows(vec![current], &[]);
    s.adapter(true);
    s.frame(230);
    s.control("Up next for Codex: review");
    s.control("Then: files, 2");
    s.control("Then: reply from “shop” – Done");
    assert!(!s.sees("edit-2"));
    s.asked();
    s.keys("cmd-enter");
    assert!(s.asked().is_empty());
    s.press("now-0");
    assert_eq!(
        s.asked(),
        [Request::Deliver {
            chat: "a".into(),
            message: "q1".into(),
            turn: 7,
            target: Some("codex".into())
        }]
    );
    s.press("drop-2");
    assert_eq!(
        s.asked(),
        [Request::Unqueue {
            chat: "a".into(),
            message: "q3".into()
        }]
    );
    s.press("edit-1");
    assert!(files(&s).is_empty());
    s.hear(vec![Word::News(News::Reply {
        to: s.last.get(),
        error: None,
    })]);
    assert_eq!(files(&s), ["logo.png", "cover.png"]);
    assert_eq!(s.field(), "");
}

#[gpui::test]
fn queued_messages_for_the_current_agent_wait_while_a_switch_is_selected(cx: &mut TestAppContext) {
    let mut s = Scene::with(
        cx,
        Head {
            status: Status::Working,
            queue: vec![message("q1", "wait")],
            ..Head::default()
        },
    );
    s.press("agent");
    s.press("line-1");
    s.asked();
    s.keys("cmd-enter");
    assert!(s.asked().is_empty());
    s.press("now-0");
    assert_eq!(
        s.asked(),
        [Request::Deliver {
            chat: "a".into(),
            message: "q1".into(),
            turn: 7,
            target: None
        }]
    );
}

fn queue_edit_scene(cx: &mut TestAppContext) -> Scene {
    let mut shop = row("a", 9, Status::Working);
    shop.recipients.insert(
        "q".into(),
        NextAgent {
            agent: "codex".into(),
            settings: Settings {
                model: Some("review".into()),
                effort: Some("high".into()),
                ..Default::default()
            },
        },
    );
    let mut scene = Scene::new(cx, None, vec![shop, row("b", 1, Status::Idle)]);
    scene.go(Page::Chat("a".into()));
    let mut q = message("q", "review this");
    q.files = vec!["/shop/logo.png".into()];
    scene.tell(
        "a",
        Head {
            status: Status::Working,
            queue: vec![q],
            ..Default::default()
        },
    );
    scene.frame(240);
    scene.asked();
    scene
}

#[gpui::test]
fn an_unconfirmed_queue_edit_can_be_recovered_only_in_its_original_chat(cx: &mut TestAppContext) {
    let mut scene = queue_edit_scene(cx);
    scene.press("edit-0");
    let to = scene.last.get();
    head(&mut scene, Head::default());
    scene.go(Page::Chat("b".into()));
    scene.tell("b", Head::default());
    scene.write("another");
    scene.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::Unconfirmed),
    })]);
    assert_eq!(scene.field(), "another");
    assert!(scene.model(|m| {
        m.notice()
            .is_some_and(|n| n.body.contains("Check the thread"))
    }));
    assert!(!scene.sees("edit-draft"));
    scene.go(Page::Chat("a".into()));
    scene.frame(240);
    assert!(scene.field().is_empty() && scene.sent().is_empty());
    scene.press("edit-draft");
    assert_eq!(scene.field(), "review this");
    assert_eq!(files(&scene), ["logo.png"]);
    assert!(scene.desk(|d| d.next_agent().is_some_and(|n| n.agent == "codex")));
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn a_queue_edit_keeps_the_recipient_and_files_when_its_ack_arrives_on_another_page(
    cx: &mut TestAppContext,
) {
    let mut s = queue_edit_scene(cx);
    s.press("edit-0");
    let to = s.last.get();
    s.press("edit-0");
    assert!(
        matches!(s.asked().as_slice(), [Request::EditQueue {chat,agent,message,ticket}] if chat=="a" && agent=="codex" && message=="q" && !ticket.is_empty())
    );
    assert_eq!(s.field(), "");
    s.go(Page::Chat("b".into()));
    s.tell("b", Head::default());
    s.write("another");
    s.hear(vec![Word::News(News::Reply { to, error: None })]);
    assert_eq!(s.field(), "another");
    assert!(files(&s).is_empty());
    assert!(s.desk(|d| d.next_agent().is_none()));
    s.go(Page::Chat("a".into()));
    s.frame(240);
    assert_eq!(s.field(), "review this");
    assert_eq!(files(&s), ["logo.png"]);
    s.asked();
    s.press("send");
    assert!(s.asked().iter().any(|r| matches!(r, Request::Pass{next, message, ..}
        if next.agent == "codex" && next.settings.model.as_deref() == Some("review")
            && next.settings.effort.as_deref() == Some("high") && message.files == ["/shop/logo.png"])));
}

#[gpui::test]
fn a_late_queue_edit_and_a_new_draft_for_another_agent_stay_separate(cx: &mut TestAppContext) {
    let mut s = queue_edit_scene(cx);
    s.press("edit-0");
    let to = s.last.get();
    s.write("for claude");
    s.hear(vec![Word::News(News::Reply { to, error: None })]);
    head(
        &mut s,
        Head {
            status: Status::Working,
            ..Default::default()
        },
    );
    s.frame(230);
    assert!(s.sees("edit-draft"));
    s.press("edit-draft");
    assert_eq!(s.field(), "for claude");
    assert!(files(&s).is_empty());
    assert!(s.desk(|d| d.next_agent().is_none()));
    let saved = s.desk(|d| serde_json::to_string(&d.kept).unwrap());
    assert!(saved.contains("review this"));
    s.press("send");
    assert_eq!(s.sent(), [("for claude".into(), false)]);
    s.press("edit-draft");
    s.frame(230);
    assert!(!s.sees("edit-draft"));
    assert_eq!(s.field(), "review this");
    assert_eq!(files(&s), ["logo.png"]);
    assert!(s.desk(|d| d.next_agent().is_some_and(|n| n.agent == "codex")));
    s.press("send");
    assert!(
        s.asked()
            .iter()
            .any(|r| matches!(r, Request::Pass{next,message,..}
        if next.agent=="codex" && message.text=="review this"))
    );
}

#[gpui::test]
fn a_queue_edit_outlives_a_close_that_overtakes_its_receipt(cx: &mut TestAppContext) {
    let mut s = queue_edit_scene(cx);
    let row = s.desk(|d| d.row("a").unwrap().clone());
    s.press("edit-0");
    let to = s.last.get();
    s.rows(vec![], &["a"]);
    s.hear(vec![Word::News(News::Reply { to, error: None })]);
    s.rows(vec![row], &[]);
    s.go(Page::Chat("a".into()));
    s.tell("a", Head::default());
    s.frame(240);
    assert_eq!(s.field(), "review this");
    assert_eq!(files(&s), ["logo.png"]);
}

#[gpui::test]
fn a_queue_edit_never_drops_the_message_if_the_field_belongs_to_a_different_agent(
    cx: &mut TestAppContext,
) {
    let mut s = queue_edit_scene(cx);
    s.write("in progress");
    s.press("edit-0");
    assert!(s.asked().is_empty());
    assert_eq!(s.field(), "in progress");
    assert!(s.model(|m| m.notice().is_some()));
    assert!(s.desk(|d| d.next_agent().is_none()));
}

#[gpui::test]
fn the_send_button_waits_for_the_receipt_before_becoming_stop(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.write("shop");
    assert!(scene.sees("send-arrow-up"));
    scene.press("send");
    let to = scene.last.get();
    assert_eq!(scene.sent(), [("shop".into(), false)]);
    assert!(scene.sees("send-pending"));
    head(
        &mut scene,
        Head {
            status: Status::Working,
            ..Default::default()
        },
    );
    scene.rows(vec![row("a", 1, Status::Working)], &[]);
    scene.frame(180);
    assert!(scene.sees("send-pending"));
    scene.press("send");
    assert!(scene.asked().is_empty());
    scene.hear(vec![Word::News(News::Reply { to, error: None })]);
    assert!(scene.sees("send-stop"));
    scene.write("site");
    assert!(scene.sees("send-clock"));
    scene.press("send");
    let to = scene.last.get();
    assert_eq!(scene.sent(), [("site".into(), false)]);
    assert!(scene.sees("send-pending"));
    scene.write("later");
    assert!(scene.sees("send-clock"));
    scene.hear(vec![Word::News(News::Reply { to, error: None })]);
    assert_eq!(scene.field(), "later");
    scene.keys("cmd-a backspace");
    scene.press("send");
    assert!(matches!(scene.asked().as_slice(), [Request::Stop { .. }]));
}

#[gpui::test]
fn pasting_twenty_thousand_characters_replaces_only_the_selection(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut scene = Scene::new(
        cx,
        Some(dir.path().join("window.json")),
        vec![row("a", 1, Status::Idle)],
    );
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.write("aXYZb");
    scene.keys("left shift-left shift-left shift-left");
    let words = "ж".repeat(20_000);
    scene
        .cx
        .write_to_clipboard(ClipboardItem::new_string(words.clone()));
    scene.keys("cmd-v");
    assert_eq!(scene.field(), "ab");
    assert_eq!(draft(&scene).files.len(), 1);
    let path = draft(&scene).files.remove(0);
    assert!(path.ends_with(".txt"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), words);
    scene.write("+");
    assert_eq!(scene.field(), "a+b");
    scene.press("off-0");
    let small = "ж".repeat(19_999);
    scene
        .cx
        .write_to_clipboard(ClipboardItem::new_string(small));
    scene.keys("cmd-v");
    assert!(draft(&scene).files.is_empty());
    assert_eq!(scene.field().chars().count(), 20_002);
}

#[gpui::test]
fn the_draft_warms_only_its_last_choice_and_can_renew_after_four_minutes(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    let mut claude = agent("claude");
    claude.models[0].speeds = vec![("fast".into(), "Fast".into())];
    scene.hear(vec![Word::News(News::Agent(claude))]);
    let warms = |s: &mut Scene| {
        s.asked()
            .into_iter()
            .filter_map(|r| match r {
                Request::Ahead {
                    chat,
                    agent,
                    folder,
                    settings,
                } => Some((chat, agent, folder, settings)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    scene.write("look");
    scene.pass(300);
    scene.press("model");
    scene.press("line-1");
    scene.pass(300);
    assert!(warms(&mut scene).is_empty());
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene.cx.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.choose_project("/w/site".into(), cx);
            m.choose(
                |settings| {
                    settings.effort = Some("high".into());
                    settings.speed = Some("fast".into());
                    settings.access = Some(Access::Plan);
                },
                cx,
            );
        });
    });
    scene.cx.run_until_parked();
    scene.pass(349);
    scene.write(" at the heading");
    scene.pass(50);
    assert!(warms(&mut scene).is_empty());
    scene.pass(1);
    let first = warms(&mut scene);
    assert_eq!(first.len(), 1);
    let (_, agent, folder, settings) = &first[0];
    assert_eq!(agent, "claude");
    assert_eq!(folder, "/w/site");
    assert_eq!(settings.model.as_deref(), Some("big"));
    assert_eq!(settings.effort.as_deref(), Some("high"));
    assert_eq!(settings.speed.as_deref(), Some("fast"));
    assert_eq!(settings.access, Some(Access::Plan));
    scene.pass(239_999);
    scene.write(" again");
    scene.pass(401);
    assert!(warms(&mut scene).is_empty());
    scene.write(" please");
    scene.pass(399);
    assert!(warms(&mut scene).is_empty());
    scene.pass(1);
    let more = warms(&mut scene);
    assert_eq!(more.len(), 1);
    assert_ne!(more[0].0, first[0].0);
    assert_eq!(&more[0].3, settings);
    scene.press("send");
    assert!(
        scene
            .asked()
            .into_iter()
            .any(|r| matches!(r, Request::New {chat, agent, folder, settings}
        if chat == more[0].0 && agent == more[0].1 && folder == more[0].2 && settings == more[0].3))
    );
}

fn paste_picture(window: &mut gpui::Window, cx: &mut gpui::App, width: u32) {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(width, 4)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    cx.write_to_clipboard(ClipboardItem::new_image(&gpui::Image::from_bytes(
        ImageFormat::Png,
        bytes.into_inner(),
    )));
    let key = if cfg!(target_os = "macos") {
        "cmd-v"
    } else {
        "ctrl-v"
    };
    assert!(window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx));
}

#[gpui::test]
fn two_quick_pictures_can_share_a_draft_but_never_follow_a_send_or_return(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut scene = Scene::new(
        cx,
        Some(root.path().join("window.json")),
        vec![row("a", 1, Status::Idle), row("b", 2, Status::Idle)],
    );
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    let shell = scene.shell.clone();
    let model = shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene.write("tea");
    scene.cx.update(|window, cx| {
        paste_picture(window, cx, 92);
        paste_picture(window, cx, 6);
    });
    scene.cx.run_until_parked();
    let widths = draft(&scene)
        .files
        .iter()
        .map(|file| image::image_dimensions(file).unwrap().0)
        .collect::<Vec<_>>();
    assert_eq!(widths, [92, 6]);
    scene.cx.update(|window, cx| {
        paste_picture(window, cx, 9);
        model.update(cx, |m, cx| {
            m.go(Page::Chat("b".into()), cx);
            m.go(Page::Chat("a".into()), cx);
        });
    });
    scene.cx.run_until_parked();
    assert_eq!(files(&scene).len(), 2);
    scene.cx.update(|window, cx| {
        paste_picture(window, cx, 13);
        let composer = shell.read(cx).composer.clone();
        composer.update(cx, |c, cx| c.enter(false, window, cx));
    });
    scene.cx.run_until_parked();
    assert_eq!(scene.sent(), [("tea".into(), false)]);
    assert!(draft(&scene).is_empty());
    assert_eq!(
        std::fs::read_dir(root.path().join("pasted"))
            .unwrap()
            .count(),
        2
    );
}

fn open_agent_profile(scene: &mut Scene) {
    scene.press("model");
    scene.press("open-agent-profile");
    scene.frame(120);
    assert!(scene.sees("profile-command"));
}

#[gpui::test]
fn agent_profiles_change_only_on_save_and_keep_the_draft_out_of_the_profile(
    cx: &mut TestAppContext,
) {
    use client::agent_profile::Profile;
    let folder = tempfile::tempdir().unwrap();
    let home = client::Home::at(folder.path().join("state")).unwrap();
    let mut scene = Scene::new(cx, Some(home.path().join("window.json")), vec![]);
    let command = home.path().join("shop tools").join("editor");
    scene.write("new order");
    open_agent_profile(&mut scene);
    scene.press("profile-env");
    scene.write("API_KEY=not-a-name");
    scene.press("profile-save");
    assert!(scene.sees("profile-error"));
    assert!(!home.path().join("agent-claude.json").exists());
    scene.press("profile-reset");
    scene.write(command.to_str().unwrap());
    scene.press("profile-args");
    scene.write("--config\nsite folder");
    scene.press("profile-env");
    scene.write("API_KEY SHOP_KEY");
    scene.press("profile-models");
    scene.write("shop/review\nsite/check");
    scene.press("profile-other");
    assert!(scene.sees("profile-error") && !scene.sees("profile-codex"));
    scene.asked();
    scene.press("profile-save");
    scene.frame(120);
    assert!(!scene.sees("agent-profile"));
    assert!(scene.asked().contains(&Request::Agents));
    let kept = Profile::load(home.path(), "claude").unwrap();
    assert_eq!(kept.command, command.to_str().unwrap());
    assert_eq!(kept.arguments, ["--config", "site folder"]);
    assert_eq!(kept.variables, [("API_KEY".into(), "SHOP_KEY".into())]);
    assert_eq!(kept.models, ["shop/review", "site/check"]);
    assert_eq!(scene.field(), "new order");
    open_agent_profile(&mut scene);
    scene.press("profile-reset");
    scene.press("profile-cancel");
    assert!(Profile::load(home.path(), "claude").unwrap() == kept);
    open_agent_profile(&mut scene);
    scene.press("profile-reset");
    scene.press("profile-save");
    scene.frame(120);
    assert!(Profile::load(home.path(), "claude").unwrap() == Profile::default());
}

#[gpui::test]
fn the_agent_editor_can_set_up_a_missing_binary_and_reject_a_stale_save(cx: &mut TestAppContext) {
    use client::agent_profile::Profile;
    let folder = tempfile::tempdir().unwrap();
    let home = client::Home::at(folder.path().join("state")).unwrap();
    let mut scene = Scene::new(cx, Some(home.path().join("window.json")), vec![]);
    let mut codex = agent("codex");
    codex.installed = false;
    scene.hear(vec![Word::News(News::Agent(codex))]);
    open_agent_profile(&mut scene);
    scene.press("profile-other");
    scene.press("profile-codex");
    scene.frame(120);
    scene.write(home.path().join("shop-agent").to_str().unwrap());
    let new = Profile::from_fields("", "", "", "site/model").unwrap();
    new.save(home.path(), "codex", &Profile::default()).unwrap();
    scene.press("profile-save");
    scene.frame(120);
    assert!(scene.sees("profile-error"));
    assert!(Profile::load(home.path(), "codex").unwrap() == new);
    assert!(Profile::load(home.path(), "claude").unwrap() == Profile::default());
    scene.keys("escape");
    assert!(!scene.sees("agent-profile"));
}

#[gpui::test]
fn the_catalogue_controls_speed_reset_and_compaction_arguments(cx: &mut TestAppContext) {
    let mut profile = agent("claude");
    profile.can.reset_speed = true;
    profile.can.compact = true;
    profile.can.compact_instructions = false;
    profile.usual.model = Some("big".into());
    profile.usual.speed = Some("priority".into());
    profile.models[0].speeds = vec![("priority".into(), "Fast".into())];
    let mut scene = scene(cx, profile.clone(), Head::default());
    scene.press("model");
    assert!(scene.sees("choice: As configured"));
    scene.press("pick-model-small");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Set { settings, .. }
        if settings.speed.as_deref() == Some("default")))
    );
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: seek::turns(0, 1),
        head: Box::default(),
    })]);
    scene.write("/compact keep cart");
    scene.keys("enter");
    assert_eq!(scene.field(), "/compact keep cart");
    assert!(scene.sent().is_empty());
    assert!(scene.sees("field-issue"));
    profile.can.compact_instructions = true;
    scene.hear(vec![Word::News(News::Agent(profile))]);
    scene.keys("enter");
    assert_eq!(scene.sent(), [("/compact keep cart".into(), false)]);
}

fn bind_park(scene: &mut Scene, dir: &tempfile::TempDir) {
    let bindings = dir.path().join("keys.json");
    std::fs::write(&bindings, r#"{"f9":"park-draft"}"#).unwrap();
    scene.cx.update(|_, cx| keys(Some(&bindings), cx));
}

// Deliver the keys before the test executor can finish the image read.
fn paste_then(scene: &mut Scene, width: u32, keys: &'static str) {
    scene.cx.update(|window, cx| {
        paste_picture(window, cx, width);
        for key in keys.split_whitespace() {
            assert!(window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx));
        }
    });
    scene.cx.run_until_parked();
}

#[gpui::test]
fn a_picture_waits_for_typing_but_never_follows_a_parked_draft(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut scene = Scene::saved_chat(cx, &dir);
    bind_park(&mut scene, &dir);
    scene.write("One apple");
    paste_then(&mut scene, 8, "f9");
    assert!(draft(&scene).is_empty());
    scene.write("Two pears");
    paste_then(&mut scene, 10, "f9");
    assert_eq!(scene.field(), "One apple");
    assert!(files(&scene).is_empty());
    paste_then(&mut scene, 12, "f9 f9");
    assert_eq!(scene.field(), "One apple");
    assert!(files(&scene).is_empty());
    paste_then(&mut scene, 14, "space t o d a y");
    assert_eq!(scene.field(), "One apple today");
    let kept = draft(&scene).files;
    assert_eq!(kept.len(), 1);
    assert_eq!(image::image_dimensions(&kept[0]).unwrap(), (14, 4));
    assert_eq!(
        std::fs::read_dir(dir.path().join("pasted"))
            .unwrap()
            .count(),
        1
    );
    scene.frame(600);
    drop(scene);
    let mut again = Scene::saved_chat(cx, &dir);
    assert_eq!(draft(&again).files, kept);
    again.press("park-draft");
    assert_eq!(again.field(), "Two pears");
    assert!(files(&again).is_empty());
    assert!(again.sent().is_empty());
}

#[gpui::test]
fn a_file_chosen_before_a_project_change_never_returns_to_the_new_thread(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.write("new order");
    scene.press("attach");
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    let start = scene.desk(|d| d.kept.folder.clone());
    scene.cx.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.choose_project("/w/site".into(), cx);
            m.choose_project(start, cx);
        });
    });
    scene.chose_file("/w/shop/cart.txt");
    assert_eq!(scene.field(), "new order");
    assert!(files(&scene).is_empty());
}

#[gpui::test]
fn a_file_chosen_before_a_swap_cannot_attach_to_either_draft(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.write("One apple");
    scene.press("park-draft");
    scene.write("Two pears");
    scene.press("attach");
    scene.press("park-draft");
    scene.chose_file("/w/shop/cart.txt");
    assert_eq!(scene.field(), "One apple");
    assert!(files(&scene).is_empty());
    scene.press("park-draft");
    assert_eq!(scene.field(), "Two pears");
    assert!(files(&scene).is_empty());
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn a_late_picture_cannot_dismiss_a_warning_in_the_other_draft(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut scene = Scene::saved_chat(cx, &dir);
    bind_park(&mut scene, &dir);
    scene.write("/context");
    scene.press("park-draft");
    scene.write("One apple");
    paste_then(&mut scene, 20, "f9 enter");
    assert_eq!(scene.field(), "/context");
    assert!(scene.sees("field-issue"));
    assert!(files(&scene).is_empty());
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn open_chat_matches_kit_column_and_keeps_narrow_gutters(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![Item {
            id: "answer".into(),
            at: 1,
            end: Some(2),
            over: true,
            body: Body::Text { text: "The answer in the active conversation.".into() },
        }],
        head: Box::default(),
    })]);
    let columns = |scene: &mut Scene, width| {
        scene.cx.simulate_resize(size(px(width), px(780.)));
        scene.frame(300);
        let field = scene.cx.debug_bounds("field: lit").unwrap();
        let row = scene.cx.debug_bounds("message-menu-0").unwrap();
        // The row's hit area includes its two 16px gutters.
        assert_eq!(field.left(), row.left() + px(16.));
        assert_eq!(field.right(), row.right() - px(16.));
        field
    };

    let field = columns(&mut scene, 1180.);
    assert_eq!((field.left(), field.size.width), (px(352.), px(736.)));
    let field = columns(&mut scene, 740.);
    let body = scene.cx.debug_bounds("workspace-body").unwrap();
    assert_eq!((field.left(), field.right()), (body.left() + px(16.), body.right() - px(16.)));
}

#[gpui::test]
fn the_open_chat_keeps_kit_footer_spacing_as_the_draft_grows(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let check = |scene: &mut Scene, lines: usize| {
        scene.frame(300);
        let body = scene.cx.debug_bounds("workspace-body").unwrap();
        let field = scene.cx.debug_bounds("field: lit").unwrap();
        let footer = scene.cx.debug_bounds("agent-place").unwrap();
        let send = scene.cx.debug_bounds("send").unwrap();
        assert_eq!(field.size.height, px(85. + (lines - 1) as f32 * 22.));
        assert_eq!(field.bottom() - send.center().y, px(25.));
        assert_eq!(footer.top() - field.bottom(), px(4.));
        assert_eq!(footer.size.height, px(28.));
        assert_eq!(body.bottom() - footer.bottom(), px(12.));
    };
    scene.cx.simulate_resize(size(px(1180.), px(780.)));
    check(&mut scene, 1);
    scene.write("one");
    scene.keys("shift-enter");
    scene.write("two");
    scene.cx.simulate_resize(size(px(740.), px(600.)));
    check(&mut scene, 2);
    assert_eq!(scene.field(), "one\ntwo");
}

#[gpui::test]
fn fresh_thread_matches_kit_at_reference_size(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![]);
    scene.cx.simulate_resize(size(px(1180.), px(780.)));
    scene.frame(300);
    let field = scene.cx.debug_bounds("field: lit").unwrap();
    assert_eq!(field.size.width, px(736.));
    assert_eq!(field.left(), px(352.));
    assert_eq!(field.top(), px(323.));
    assert_eq!(field.size.height, px(106.));
    assert!(scene.sees("fresh-bar-title"));
}

#[gpui::test]
fn short_tabbed_chat_keeps_the_field_and_footer_in_view(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.write("draft");
    for height in [217., 216., 213., 212., 200., 180., 179., 217.] {
        scene.cx.simulate_resize(size(px(1180.), px(height)));
        scene.frame(300);
        let field = scene.cx.debug_bounds("field: lit").unwrap();
        let send = scene.cx.debug_bounds("send").unwrap();
        let footer = scene.cx.debug_bounds("agent-place").unwrap();
        assert_eq!(scene.sees("thread-tab-0"), height >= 180.);
        assert!(field.top() >= px(if height >= 180. { 78. } else { 44. }));
        assert!(send.bottom() <= field.bottom() && field.bottom() <= footer.top());
        assert!(footer.bottom() <= px(height), "{footer:?} in {height}");
        if height == 217. {
            assert_eq!(field.size.height, px(85.));
            assert_eq!(footer.bottom(), px(height - 12.));
        }
    }
    assert_eq!(scene.field(), "draft");
}

#[gpui::test]
fn dragging_the_panel_to_its_limit_preserves_the_chat_minimum(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.cx.simulate_resize(size(px(1400.), px(900.)));
    scene.frame(300);
    scene.press("changes-tab");
    scene.frame(300);
    let from = scene.cx.debug_bounds("pull-panel").unwrap().center();
    let to = gpui::point(px(500.), from.y);
    let (left, none) = (gpui::MouseButton::Left, Modifiers::default());
    scene.cx.simulate_mouse_down(from, left, none);
    for at in [from + (to - from) / 2., to, to] {
        scene.cx.simulate_mouse_move(at, left, none);
    }
    scene.cx.simulate_mouse_up(to, left, none);
    scene.frame(300);
    let field = scene.cx.debug_bounds("field: lit")
        .or_else(|| scene.cx.debug_bounds("field: dim")).unwrap();
    let body = scene.cx.debug_bounds("workspace-body").unwrap();
    assert_eq!(field.left(), body.left() + px(16.));
    assert_eq!(field.size.width, px(340. - 32.));
}
