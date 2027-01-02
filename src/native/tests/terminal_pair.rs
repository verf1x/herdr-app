//! One private Core, two independent window files and three real shells.
use super::*;
use std::time::Duration;

fn wait(cx: &mut VisualTestContext, what: &str, ready: impl Fn(&mut VisualTestContext) -> bool) {
    for _ in 0..160 {
        let step = Duration::from_millis(25);
        std::thread::sleep(step);
        cx.executor().advance_clock(step);
        cx.run_until_parked();
        if ready(cx) {
            return;
        }
    }
    panic!("timed out waiting for {what}");
}

fn pane(address: &str) -> &'static str {
    format!("main-pane-{address}").leak()
}

fn run(cx: &mut VisualTestContext, id: &'static str, command: &str, file: &Path, expected: &str) {
    let at = cx.debug_bounds(id).expect(id).center();
    cx.simulate_mouse_down(at, MouseButton::Left, Default::default());
    cx.simulate_mouse_up(at, MouseButton::Left, Default::default());
    cx.run_until_parked();
    cx.simulate_input(command);
    cx.simulate_keystrokes("enter");
    wait(cx, command, |_| {
        fs::read_to_string(file).is_ok_and(|s| s.trim() == expected)
    });
}

fn click(cx: &mut VisualTestContext, id: &'static str) {
    wait(cx, id, |v| v.debug_bounds(id).is_some());
    let at = cx.debug_bounds(id).unwrap().center();
    cx.simulate_click(at, Default::default());
    cx.run_until_parked();
}

fn checkouts(shop: &Path) -> Vec<client::place::worktree::Checkout> {
    for args in [
        &["init", "-b", "main"][..],
        &["commit", "--allow-empty", "-m", "Shop"],
        &["worktree", "add", "-b", "review", "--", "../pair-review"],
    ] {
        let out = Command::new("git")
            .current_dir(shop)
            .env_clear()
            .env("HOME", shop.parent().unwrap())
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "user.name=Shop",
                "-c",
                "user.email=shop@example.test",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    client::place::worktree::list(shop.to_str().unwrap()).unwrap()
}

#[gpui::test]
#[ignore = "scripts/test-native-terminal provides a private Core"]
fn reopening_one_window_restores_its_split_without_moving_the_other(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;

    let session = std::env::var("HC_SESSION").unwrap();
    let suffix = session.strip_prefix("test-").unwrap();
    assert!(suffix.len() == 8 && suffix.bytes().all(|b| b.is_ascii_alphanumeric()));
    assert_eq!(std::env::var("HERDR_CORE_SESSION").unwrap(), session);
    assert_eq!(std::env::var("SHELL").unwrap(), "/bin/sh");
    for key in ["ENV", "BASH_ENV"] {
        assert!(std::env::var_os(key).is_none(), "unexpected {key}");
    }

    // /tmp itself may be a symlink on macOS. No profile under it may redirect elsewhere.
    let home = Path::new("/tmp")
        .canonicalize()
        .unwrap()
        .join(format!("hn-shell.{suffix}"));
    for (key, dir) in [
        ("HOME", ""),
        ("XDG_RUNTIME_DIR", ""),
        ("XDG_CACHE_HOME", "cache"),
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_STATE_HOME", "state"),
        ("HERDR_APP_HOME", "app"),
        ("HERDR_NATIVE_HOME", "native"),
    ] {
        let path = std::env::var_os(key).unwrap();
        let actual = Path::new(&path).canonicalize().unwrap();
        assert_eq!(actual, home.join(dir), "{key}");
        assert!(actual.is_dir(), "{key}");
    }
    assert_eq!(home.metadata().unwrap().permissions().mode() & 0o077, 0);
    cx.executor().allow_parking();
    let core = crate::hc::Core::connect().unwrap();
    let start = |project: &Path| {
        fs::create_dir(project).unwrap();
        core.run(
            vec!["/bin/sh".into(), "-i".into()],
            Some(project.to_string_lossy().into_owned()),
            json!({"native":"main","native_project":project}),
            None,
            None,
            json!({}),
        )
        .unwrap()
    };
    let shop = home.join("pair-shop");
    let site = home.join("pair-site");
    let left = start(&shop);
    let trees = checkouts(&shop);
    let other = start(&site);
    let host = Rc::new(Panels {
        core_available: true,
        layout: Value::Null,
        requests: RefCell::default(),
    });
    cx.update(|cx| {
        host.init(cx);
        host.theme(if std::env::var_os("NATIVE_DARK").is_some() {
            WindowAppearance::Dark
        } else {
            WindowAppearance::Light
        })
        .install(cx);
    });
    let open = |cx: &mut TestAppContext, project: &Path, key: &str| {
        let file = project.join("window.json");
        let initial = !file.exists();
        let model = cx.new(|cx| Model::new(|_| 1, Some(file), cx));
        if initial {
            model.update(cx, |m, _| {
                m.desk.kept.folder = project.to_string_lossy().into_owned();
                m.desk.kept.consoles.insert(key.to_owned(), None);
                m.desk.kept.visible_console = Some(key.to_owned());
            });
        }
        let window = cx.add_window(|w, cx| {
            let mut view = Shell::new(model.clone(), w, cx);
            host.mount(&mut view, w, cx);
            view.watch_keys(mods::app_dir().join("native-keys.json"), host.clone(), cx);
            view
        });
        let visual = VisualTestContext::from_window(window.into(), cx);
        (model, visual)
    };
    let (a, mut first) = open(cx, &shop, &left);
    let (b, mut second) = open(cx, &site, &other);
    let (one, two) = (pane(&left), pane(&other));
    wait(&mut first, one, |v| v.debug_bounds(one).is_some());
    wait(&mut second, two, |v| v.debug_bounds(two).is_some());
    run(
        &mut first,
        one,
        "slot=left; echo $slot > before",
        &shop.join("before"),
        "left",
    );
    first.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-d"
    } else {
        "ctrl-shift-d"
    });
    wait(&mut first, "split", |v| {
        a.read_with(v, |m, _| m.desk.kept.console_layouts.contains_key(&left))
    });
    let layout = a.read_with(&first, |m, _| m.desk.kept.console_layouts[&left].clone());
    let right = layout["active"].as_str().unwrap();
    assert_ne!(right, left);
    let split = pane(right);
    wait(&mut first, split, |v| v.debug_bounds(split).is_some());
    run(
        &mut first,
        split,
        "slot=right; echo $slot > right",
        &shop.join("right"),
        "right",
    );
    run(
        &mut second,
        two,
        "slot=site; echo $slot > before",
        &site.join("before"),
        "site",
    );
    first.update(|window, cx| {
        a.update(cx, |m, _| m.save_now());
        window.remove_window();
    });
    drop((a, first));
    cx.run_until_parked();
    assert!(shop.join("window.json").is_file());
    let (a, mut reopened) = open(cx, &shop, &left);
    wait(&mut reopened, one, |v| v.debug_bounds(one).is_some());
    wait(&mut reopened, split, |v| v.debug_bounds(split).is_some());
    assert_eq!(
        a.read_with(&reopened, |m, _| m.desk.kept.console_layouts[&left].clone()),
        layout
    );
    assert!(reopened.debug_bounds(two).is_none());
    assert!(second.debug_bounds(one).is_none() && second.debug_bounds(split).is_none());
    b.read_with(&second, |m, _| {
        assert!(m.desk.kept.console_layouts.is_empty());
        assert_eq!(m.desk.kept.visible_console.as_ref(), Some(&other));
    });
    run(
        &mut reopened,
        split,
        "echo $slot > after-right",
        &shop.join("after-right"),
        "right",
    );
    // Give the right shell a unique cwd, then leave it in the background.
    let folder = shop.join("split-destination");
    fs::create_dir(&folder).unwrap();
    reopened.simulate_input("cd split-destination");
    reopened.simulate_keystrokes("enter");
    wait(&mut reopened, "right shell changed directory", |v| {
        a.read_with(v, |m, _| {
            m.desk.console().unwrap().line.ends_with("/split-destination")
        })
    });
    run(
        &mut reopened,
        one,
        "echo $slot > after-left",
        &shop.join("after-left"),
        "left",
    );
    run(
        &mut second,
        two,
        "echo $slot > after",
        &site.join("after"),
        "site",
    );
    assert_eq!(
        a.read_with(&reopened, |m, _| m.desk.kept.console_layouts[&left]["active"].clone()),
        json!(left)
    );
    let search = reopened.debug_bounds("search").unwrap().center();
    reopened.simulate_click(search, Default::default());
    reopened.run_until_parked();
    reopened.simulate_input("split-destination");
    wait(&mut reopened, "inactive split search result", |v| {
        v.debug_bounds("found-0").is_some()
    });
    assert!(reopened.debug_bounds("found-1").is_none());
    reopened.simulate_keystrokes("enter");
    reopened.run_until_parked();
    assert_eq!(
        a.read_with(&reopened, |m, _| m.desk.kept.console_layouts[&left]["active"].clone()),
        json!(right)
    );
    // No pane click here. The selected result must also transfer keyboard focus.
    reopened.simulate_input("echo $slot > found");
    reopened.simulate_keystrokes("enter");
    wait(&mut reopened, "keyboard goes to right shell", |_| {
        fs::read_to_string(folder.join("found")).is_ok_and(|s| s.trim() == "right")
    });
    b.read_with(&second, |m, _| {
        assert_eq!(m.desk.page.terminal(), Some(other.as_str()));
        assert!(m.desk.kept.console_layouts.is_empty());
        assert_eq!(m.desk.kept.visible_console.as_ref(), Some(&other));
    });
    let second_search = second.debug_bounds("search").unwrap().center();
    second.simulate_click(second_search, Default::default());
    second.run_until_parked();
    second.simulate_input("split-destination");
    second.executor().advance_clock(Duration::from_millis(250));
    second.run_until_parked();
    assert!(b.read_with(&second, |m, _| {
        m.over.as_ref().is_some_and(|o| o.of == "find")
    }));
    assert!(second.debug_bounds("found-0").is_none());
    second.simulate_keystrokes("escape");
    second.run_until_parked();
    run(
        &mut second,
        two,
        "echo $slot > after-search",
        &site.join("after-search"),
        "site",
    );

    // The test host has a real Core but no chat engine. Reply to the panel
    // with the checkouts reported by Git. Only the menu changes the selection.
    assert_eq!(trees.len(), 2);
    assert_eq!(Path::new(&trees[0].path), shop);
    assert_eq!(Path::new(&trees[1].path), home.join("pair-review"));
    reopened.update(|window, cx| {
        window.activate_window();
        a.update(cx, |m, cx| m.hear([client::Word::Here], cx));
    });
    reopened.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(850.)));
    click(&mut reopened, "changes-tab");
    for (from, to, choice) in [(0usize, 1usize, "line-1"), (1, 0, "line-0")] {
        let current = &trees[from];
        assert_eq!(
            a.read_with(&reopened, |m, _| m.checkout().unwrap().root.clone()),
            current.path
        );
        let changes = serde_json::from_value(json!({
            "is": "changes", "folder": current.path,
            "changes": {"Ok": {
                "branch": current.branch, "base": null,
                "trees": trees.iter().map(|t| json!({"path":t.path, "branch":t.branch})).collect::<Vec<_>>(),
                "work": [], "done": [], "commits": []
            }}
        })).unwrap();
        a.update(&mut reopened, |m, cx| m.hear([client::Word::News(changes)], cx));
        click(&mut reopened, "tree");
        click(&mut reopened, choice);
        a.read_with(&reopened, |m, _| {
            assert_eq!(m.root().as_deref(), Some(trees[to].path.as_str()));
            assert_eq!(m.desk.kept.console_layouts[&left], layout);
        });
        assert!(reopened.debug_bounds(one).is_some() && reopened.debug_bounds(split).is_some());
        b.read_with(&second, |m, _| {
            assert_eq!(m.desk.page.terminal(), Some(other.as_str()));
            assert_eq!(m.root().as_deref(), site.to_str());
            assert!(m.desk.kept.console_layouts.is_empty());
        });
    }
    click(&mut reopened, "changes-tab");
    let verify = |view: &mut VisualTestContext, id, cwd: &Path, slot: &str| {
        run(
            view,
            id,
            "echo $slot > returned; pwd -P >> returned",
            &cwd.join("returned"),
            &format!("{slot}\n{}", cwd.display()),
        );
    };
    verify(&mut reopened, split, &folder, "right");
    verify(&mut reopened, one, &shop, "left");
    verify(&mut second, two, &site, "site");

    let saved_split = a.read_with(&reopened, |m, _| m.desk.kept.console_layouts[&left].clone());
    // Supply only the chat list on each connection. The window file must
    // restore the selected chat, its neighbour, the panel and the split.
    let chats = |m: &mut Model| {
        let rows = ["basket", "shipping"].map(|id| {
            let mut row = m.desk.row(id).cloned().unwrap_or_default();
            row.chat = id.into();
            row.agent = "codex".into();
            row.folder = shop.to_string_lossy().into_owned();
            row.project = row.folder.clone();
            row.line = id.into();
            row
        });
        m.desk.rows_came(rows.into(), &[]);
    };
    a.update(&mut reopened, |m, cx| {
        chats(m);
        m.go(desk::Page::Chat("basket".into()), cx);
        m.go(desk::Page::Chat("shipping".into()), cx);
    });
    click(&mut reopened, "files-tab");
    wait(&mut reopened, "files", |v| v.debug_bounds("files").is_some());
    // Let the ordinary deferred save run, without forcing a write from the test.
    reopened.run_until_parked();
    reopened.executor().advance_clock(std::time::Duration::from_secs(1));
    reopened.run_until_parked();
    reopened.update(|window, _| window.remove_window());
    second.update(|window, _| window.remove_window());
    drop((a, reopened, b, second));
    cx.run_until_parked();
    assert!(cx.update(|cx| cx.windows().is_empty()));

    let (model, mut restored) = open(cx, &shop, &left);
    restored.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(850.)));
    model.update(&mut restored, |m, cx| {
        m.hear([client::Word::Here], cx);
        chats(m);
        cx.notify();
    });
    wait(&mut restored, "files", |v| v.debug_bounds("files").is_some());
    model.read_with(&restored, |m, _| {
        assert_eq!(m.desk.open().unwrap().chat, "shipping");
        assert_eq!(m.desk.kept.panel.tab, Some(Tab::Files));
        assert_eq!(m.desk.kept.console_layouts[&left], saved_split);
    });
    click(&mut restored, "thread-tab-0");
    assert_eq!(
        model.read_with(&restored, |m, _| m.desk.open().unwrap().chat.clone()),
        "basket"
    );
    model.update(&mut restored, |m, cx| {
        m.go(desk::Page::Terminal(left.clone()), cx);
    });
    for (id, cwd, slot) in [(one, &shop, "left"), (split, &folder, "right")] {
        wait(&mut restored, id, |v| v.debug_bounds(id).is_some());
        run(
            &mut restored,
            id,
            "echo $slot > restored; pwd -P >> restored",
            &cwd.join("restored"),
            &format!("{slot}\n{}", cwd.display()),
        );
    }

    for id in [left.as_str(), right, other.as_str()] {
        core.call("terminal.kill", json!({"terminal":id})).unwrap();
    }
}
