//! The actual trial importer, app host and engine. No inherited provider
//! paths, history, credentials, or live terminal. The sender is a stand-in.
use super::*;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

const DRAFT: &str = "Check shipping next";
const FILE: &str = "The basket has two items.\n";

fn fixture(root: &Path, built: &Path, id: &str) {
    for name in [
        "app/Contents/MacOS",
        "home/.local/bin",
        "engine",
        "profile",
        "state",
        "original/.local/state/herdr-kit",
        "original/.claude/projects/shop",
        "original/profile",
        "agent",
        "shop",
        "site",
    ] {
        fs::create_dir_all(root.join(name)).unwrap();
    }
    fs::write(root.join("session"), id).unwrap();
    let bin = root.join("app/Contents/MacOS");
    // Written by another process: a test never starts what it holds open.
    let copied = Command::new("/bin/cp")
        .arg(built.join("examples/trial"))
        .arg(bin.join("trial"))
        .status();
    assert!(copied.unwrap().success());
    symlink(built.join("herdr-app"), bin.join("window")).unwrap();
    symlink(
        built.join("herdr-native-engine"),
        bin.join("herdr-native-engine"),
    )
    .unwrap();
    let source = root.join("original");
    let shop = root.join("shop");
    fs::write(shop.join("basket.txt"), FILE).unwrap();
    let records = source.join(".local/state/herdr-kit");
    fs::write(records.join("sessions.json"), "[]").unwrap();
    fs::write(
        records.join("chats.json"),
        json!([
            {"id":"one","agent":"claude","session":"basket","cwd":shop,"project":shop,
             "title":"Basket","open":10,"updated":10,"end":"working"},
            {"id":"two","agent":"claude","session":"mail","cwd":shop,"project":shop,
             "title":"Shipping invoice","closed":9,"updated":8}
        ])
        .to_string(),
    )
    .unwrap();
    fs::write(
        source.join("profile/shared.json"),
        json!({
            "kit.agent":"codex","kit.project":shop,"kit.projects":[shop,root.join("site")],
            "kit.open":{"chat":"one"},"kit.draft":"should not cross profiles"
        })
        .to_string(),
    )
    .unwrap();
    for (chat, words) in [("basket", "Two items"), ("mail", "Parcel number 12")] {
        fs::write(
            source.join(format!(".claude/projects/shop/{chat}.jsonl")),
            format!("{}\n", json!({"type":"user","message":{"content":words}})),
        )
        .unwrap();
    }
    let import = Command::new(bin.join("trial"))
        .env_clear()
        .env("HOME", &source)
        .env("PATH", "/usr/bin:/bin")
        .arg("--prepare-sessions")
        .arg(source.join("profile"))
        .status()
        .unwrap();
    assert!(import.success());
    // Install a panel only in the destination, after import.
    let panel = root.join("profile/mods/notes");
    fs::create_dir_all(&panel).unwrap();
    fs::write(
        panel.join("mod.json"),
        r#"{"place":"none","title":"Notes"}"#,
    )
    .unwrap();
    fs::write(
        panel.join("main.js"),
        r#"
        import {View, div} from 'gpui-kit';
        export default class Notes extends View {
            render() { return div().child("Shipping notes"); }
        }
    "#,
    )
    .unwrap();
    let layout = root.join("profile/layouts/kit.json");
    let mut value = read(&layout);
    value["children"][0]["children"] = json!([{
        "id":"notes","type":"block","content":{"mod":"notes","props":{"tab":{"title":{"en":"Notes"}}}}
    }]);
    fs::write(layout, value.to_string()).unwrap();
    symlink(
        built.join("examples/stand-in"),
        root.join("home/.local/bin/codex"),
    )
    .unwrap();
}

#[test]
#[ignore = "scripts/test-native-terminal --desktop"]
fn roundtrip() {
    let root = PathBuf::from(std::env::var_os("NATIVE_DESKTOP_ROOT").unwrap())
        .canonicalize()
        .unwrap();
    assert_eq!(
        root.parent().unwrap(),
        Path::new("/tmp").canonicalize().unwrap()
    );
    assert!(root.read_dir().unwrap().next().is_none());
    let id = root
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .strip_prefix("hn-trial.")
        .unwrap();
    assert!(id.len() == 8 && id.bytes().all(|b| b.is_ascii_alphanumeric()));
    let mode = std::env::var("NATIVE_DESKTOP_MODE").unwrap();
    assert!(matches!(mode.as_str(), "light" | "dark"));
    let test = std::env::current_exe().unwrap();
    let built = super::super::test_programs(&test);
    fixture(&root, built, id);
    let command = |binary: &Path| {
        let mut command = Command::new(binary);
        command
            .env_clear()
            .current_dir(&root)
            .env("HOME", root.join("home"))
            .env("PATH", "/usr/bin:/bin")
            .env("SHELL", "/bin/sh")
            .env("HERDR_APP_HOME", root.join("profile"))
            .env("HERDR_NATIVE_HOME", root.join("engine"))
            .env("HERDR_KIT_STATE", root.join("state"))
            .env("HERDR_NATIVE_DEFER_PROBES", "1")
            .env("HC_SESSION", format!("test-{id}"))
            .env("HERDR_CORE_SESSION", format!("test-{id}"))
            .env("STAND_IN_HOME", root.join("agent"))
            .stdin(Stdio::null());
        command
    };
    let engine = built.join("herdr-native-engine");
    let original = root.join("original/.claude/projects/shop/mail.jsonl");
    let source = fs::read(&original).unwrap();
    for step in ["first", "reopen"] {
        let mut server = command(&engine).arg("engine").spawn().unwrap();
        let window = command(&test)
            .env("NATIVE_DESKTOP_MODE", &mode)
            .env("NATIVE_DESKTOP_STEP", step)
            .args([
                "--exact",
                "native::tests::desktop::profile",
                "--ignored",
                "--nocapture",
                "--color=never",
            ])
            .output();
        let stopped = command(&engine).arg("stop").status();
        if !matches!(&stopped,Ok(s) if s.success()) {
            let _ = server.kill();
        }
        let exit = server.wait().unwrap();
        let window = window.unwrap();
        assert!(
            window.status.success()
                && String::from_utf8_lossy(&window.stdout)
                    .lines()
                    .any(|line| line.starts_with("test result: ok. 1 passed; 0 failed;"))
                && stopped.unwrap().success()
                && exit.success(),
            "{mode} {step} {window:?}"
        );
        assert_eq!(fs::read(&original).unwrap(), source);
        assert!(root.join("engine/window.json").is_file());
        eprintln!("desktop {mode} {step} passed");
    }
    // The check itself covers both appearances. Give it the same empty
    // environment as the two windows, including a separate HOME and cwd.
    if mode == "light" {
        let panel = root.join("profile/mods/notes/main.js");
        let source = fs::read_to_string(&panel).unwrap();
        fs::write(&panel, format!(
            "import {{checking}} from 'herdr';\nif (!checking()) throw new Error('expected check mode');\n{source}"
        )).unwrap();
        let checked = command(&test)
            .env("NATIVE_DESKTOP_ROOT", &root)
            .args([
                "--exact",
                "native::tests::installed_panels_load_in_check_mode",
                "--ignored",
                "--nocapture",
                "--color=never",
            ])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&checked.stdout);
        assert!(
            checked.status.success()
                && log.lines().any(|line| line.starts_with("test result: ok. 1 passed; 0 failed;")),
            "{checked:?}"
        );
        eprint!("{}", String::from_utf8_lossy(&checked.stderr));
        print!("{log}");
    }
}

fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(330));
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let point = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_click(point, Default::default());
    settle(cx);
}

fn contains(model: &Model, cx: &App, text: &str) -> bool {
    model.here().is_some_and(|open| {
        let rows = open.feed.read(cx).rows();
        rows.said().any(|said| said == text)
            || (0..rows.len()).any(|i| {
                rows.words(rows.get(i).place)
                    .is_some_and(|w| w.all() == text)
            })
    })
}

#[gpui::test]
#[ignore = "private child of roundtrip"]
fn profile(cx: &mut TestAppContext) {
    let reopen = std::env::var("NATIVE_DESKTOP_STEP").unwrap() == "reopen";
    let dark = std::env::var("NATIVE_DESKTOP_MODE").unwrap() == "dark";
    let root = std::env::current_dir().unwrap();
    assert_eq!(
        root.parent().unwrap(),
        Path::new("/tmp").canonicalize().unwrap()
    );
    assert_eq!(std::env::home_dir().unwrap(), root.join("home"));
    assert_eq!(mods::app_dir(), root.join("profile"));
    let home = client::Home::find().unwrap();
    assert_eq!(home.path(), root.join("engine"));
    let state = home.path().join("window.json");
    assert_eq!(state.exists(), reopen);
    desk::prepare_profile(&mods::app_dir(), None).unwrap();
    let host = Rc::new(Panels {
        core_available: true,
        layout: read(&mods::app_dir().join("layouts/kit.json")),
        requests: RefCell::default(),
    });
    let (to, words) = std::sync::mpsc::channel();
    let client = client::Client::window(
        home.clone(),
        || Ok(()),
        move |w| {
            let _ = to.send(w);
        },
    );
    cx.update(|cx| {
        host.init(cx);
        host.theme(if dark {
            WindowAppearance::Dark
        } else {
            WindowAppearance::Light
        })
        .install(cx);
        assert_eq!(Look::of(cx).dark, dark);
    });
    let model = cx.new(|cx| {
        Model::desktop(
            client,
            &home,
            || {
                assert!(!reopen, "saved window state was unreadable");
                host.initial()
            },
            cx,
        )
    });
    let quitting = model.clone();
    cx.update(|cx| {
        cx.on_app_quit(move |cx| {
            quitting.update(cx, |m, _| m.save_now());
            async {}
        })
        .detach();
    });
    let window = cx.add_window(|w, cx| {
        let mut shell = Shell::new(model.clone(), w, cx);
        shell.follow_desktop(host.clone(), w, cx);
        host.mount(&mut shell, w, cx);
        shell.watch_keys(home.path().join("keys.json"), host.clone(), cx);
        shell
    });
    let shell = window.root(cx).unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    // A test window starts in the background. Files are loaded only for
    // the front window, through the same activation event as in the app.
    cx.update(|window, _| window.activate_window());
    cx.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(820.)));
    settle(cx);
    assert!(cx.update(|window, _| window.is_window_active()));
    let wait = |cx: &mut VisualTestContext, what: &str, ready: &dyn Fn(&Model, &App) -> bool| {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let heard: Vec<_> = words.try_iter().take(1000).collect();
            if !heard.is_empty() {
                model.update(cx, |m, cx| m.hear(heard, cx));
            }
            settle(cx);
            if model.read_with(cx, ready) {
                break;
            }
            assert!(
                Instant::now() < end,
                "waiting for {what}, state: {:?}",
                model.read_with(cx, |m, _| (m.desk.engine.clone(), m.desk.page.clone()))
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let draft =
        |cx: &VisualTestContext| shell.read_with(cx, |s, cx| s.composer.read(cx).draft(cx).text);
    wait(cx, "imported projects", &|m, _| {
        m.desk.engine == desk::Engine::Here
            && m.desk
                .projects()
                .iter()
                .any(|p| p.path == root.join("site").to_string_lossy())
    });
    if !reopen {
        assert!(cx.debug_bounds("kit-snapshot").is_some());
        wait(cx, "selected thread", &|m, cx| contains(m, cx, "Two items"));
        click(cx, "browse-snapshot");
        cx.simulate_input("shipping");
        settle(cx);
        click(cx, "found-0");
        wait(cx, "archived thread", &|m, cx| {
            contains(m, cx, "Parcel number 12")
        });
        assert!(cx.debug_bounds("agent-terminal").is_none());
        assert!(model.read_with(cx, |m, _| {
            m.desk
                .open()
                .is_some_and(|r| r.session.is_none() && r.live.is_none())
        }));
        assert!(!root.join("agent/pid").exists());
        click(cx, "new-thread");
        assert_eq!(draft(cx), "");
        cx.simulate_input("Check basket");
        settle(cx);
        click(cx, "send");
    }
    wait(cx, "stand-in answer", &|m, cx| {
        m.desk.open().is_some_and(|r| {
            r.agent == "codex" && r.session.is_some() && r.status == desk::AgentStatus::Idle
        }) && contains(m, cx, "Done: Check basket")
    });
    if !reopen {
        cx.simulate_input(DRAFT);
        settle(cx);
        assert_eq!(draft(cx), DRAFT);
        click(cx, "files-tab");
        assert_eq!(
            model.read_with(cx, |m, _| m.root()),
            Some(root.join("shop").to_string_lossy().into_owned())
        );
        click(cx, "leaf-0");
        click(cx, "paper-body");
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-a cmd-c"
        } else {
            "ctrl-a ctrl-c"
        });
        settle(cx);
        assert_eq!(
            cx.update(|_, cx| cx.read_from_clipboard().and_then(|i| i.text()))
                .as_deref(),
            Some(FILE)
        );
    }
    assert_eq!(draft(cx), DRAFT);
    for shown in [true, false] {
        click(cx, "guest-notes");
        assert_eq!(
            shell.read_with(cx, |s, cx| s.guest_visible("notes", cx)),
            shown
        );
        assert_eq!(cx.debug_bounds("installed-panel").is_some(), shown);
        assert!(cx.debug_bounds("panel-fails").is_none());
        assert_eq!(draft(cx), DRAFT);
    }
    cx.update(|window, _| window.remove_window());
}
