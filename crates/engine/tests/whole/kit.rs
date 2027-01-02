//! An ordinary invocation of the private kit on an isolated engine.
mod compatibility;
mod continuation;
mod delegation;
mod delivery;
mod secrets;

use super::*;
use std::process::Command;

fn command(rig: &Rig, caller: &str) -> Command {
    let mut cmd = Command::new(rig.home().path().join("bin/kit"));
    cmd.env_clear()
        .env("HERDR_NATIVE_HOME", rig.home().path())
        .env("HOME", rig.root.join("home"))
        .current_dir(rig.root.join("work"));
    if !caller.is_empty() {
        cmd.env("HERDR_NATIVE_CHAT", caller);
    }
    cmd
}

pub(super) fn run(rig: &Rig, caller: &str, args: &[&str]) -> Result<String, String> {
    let out = command(rig, caller).args(args).output().unwrap();
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap().trim().to_owned();
    if out.status.success() {
        Ok(text(out.stdout))
    } else {
        Err(text(out.stderr))
    }
}

with_each! {
    kit_from_its_own_host(rig,view,USUAL){
        view.set(Settings { access: Some(Access::Ask), ..Default::default() });
        assert_eq!(view.ask(Request::Viewing { chat: Some(CHAT.into()) }), None);
        let claude = view.now().row().agent == "claude";
        view.send("1", "list private threads", false);
        let seen = view.till("kit", |s| !s.head.asks.is_empty() || s.texts().contains(&"Found my own thread"));
        if claude {
            assert!(seen.head.asks.is_empty());
            let rules = std::fs::read_to_string(rig.root.join("agent/allowed-claude")).unwrap();
            let mut rules = rules.split(',').collect::<Vec<_>>();
            rules.sort_unstable();
            assert_eq!(rules, [
                "Bash(kit find:*)", "Bash(kit help)", "Bash(kit projects)",
                "Bash(kit read:*)", "Bash(kit show:*)", "Bash(kit threads)"
            ]);
        } else {
            assert!(matches!(&seen.head.asks[0].what, AskWhat::Leave{act:Act::Run{command,..},..} if command=="kit threads"));
            view.answer(Answer::Allow);
        }
        assert!(view.answered("list private threads").texts().contains(&"Found my own thread"));
        let files = view.till("browser", |s| !s.shown.is_empty()).shown;
        assert_eq!(files, [(CHAT.into(), rig.root.join("work").canonicalize().unwrap().to_string_lossy().into_owned(), None)]);
    }

    a_write_waits_for_permission(rig,view,USUAL){
        view.set(Settings { access: Some(Access::Ask), ..Default::default() });
        let sample = rig.root.join("agent/sample.txt");
        for (n,answer) in [Answer::Deny(String::new()), Answer::Allow].into_iter().enumerate() {
            view.send(&format!("write-{n}"), "create the sample", false);
            view.till("permission", |s| s.head.status == Status::Blocked && !s.head.asks.is_empty());
            assert!(!sample.exists());
            view.answer(answer);
            view.answered("create the sample");
            assert_eq!(sample.exists(), n==1);
        }
    }

    chat_guides_reach_claude_and_codex_even_if_extra_roots_is_unknown(rig,view,USUAL){
        assert_eq!(view.ask(Request::Language {
            version: VERSION, choice: Some(Language::Ru), initial: false
        }), None);
        view.till("Russian window", |s| s.language == Some(Language::Ru));
        let agent=view.now().row().agent.clone();
        view.send("guide","shop",false);
        view.answered("shop");
        let path=std::fs::read_to_string(rig.root.join(format!("agent/guides-{agent}"))).unwrap();
        let mut root=std::path::PathBuf::from(path);
        assert!(root.starts_with(rig.home().path()));
        if agent=="claude"{
            assert!(root.join(".claude-plugin/plugin.json").is_file());
            root.push("skills");
        }
        let read=|name:&str|std::fs::read_to_string(root.join(format!("{name}/SKILL.md"))).unwrap();
        let show=read("show");
        assert!(show.contains("kit show") && show.contains("Every path") && show.contains("names a program"));
        let threads=read("threads");
        for phrase in ["kit new --report","kit new --handoff","independent thread","weigh them as information","kit read","--confirmed","knows nothing of this conversation","checking for it","kit close <id>","kind=\"report\""]{
            assert!(threads.contains(phrase),"{phrase}");
        }
        assert!(read("visual").contains("visual"));
        assert!(run(&rig,"",&["help"]).unwrap().contains("Use --report"));
    }
    the_private_command_reads_a_closed_thread(rig,view,USUAL){
        let agent=view.now().row().agent.clone();
        let kit=|args:&[&str]|run(&rig,"",args).unwrap();
        for n in 1..=6{
            let words=format!("turn {n}");
            view.send(&format!("m{n}"),&words,false);
            view.answered(&words);
        }
        let sid=view.till("has session",|s|s.row().session.is_some()).row().session.clone().unwrap();
        let threads=kit(&["threads"]);
        assert!(threads.contains(CHAT)&&threads.contains("done"),"{threads}");
        let five=kit(&["read",CHAT]);
        assert!(!five.contains("## User\n\nturn 1")&&five.contains("## User\n\nturn 2"),"{five}");
        assert_eq!(kit(&["read",&sid,"--answer"]),"Done: turn 6");
        let one=kit(&["read",CHAT,"--turns","1"]);
        assert!(!one.contains("## User\n\nturn 5"));
        assert!(one.contains("## Agent\n\nDone: turn 6"));
        assert!(kit(&["find",&sid]).contains(CHAT));
        assert!(kit(&["find",CHAT]).contains(CHAT));
        assert!(run(&rig,CHAT,&["close",CHAT,"--confirmed"]).is_err());
        assert!(run(&rig,"missing",&["threads"]).is_err());
        assert!(run(&rig,"",&["stop",&sid]).unwrap_err().contains("isn't working"));
        assert_eq!(kit(&["close",&sid]),"Closed");
        let all=kit(&["read",&format!("{agent}:{sid}"),"--all"]);
        assert!(all.contains("## User\n\nturn 1") && all.contains("Done: turn 6"));
        assert!(kit(&["threads"]).is_empty());
        assert_eq!(kit(&["send",&sid,"carry on"]),"Sent");
        view.watch();
        view.answered("carry on");
    }

    a_child_can_write_to_its_parent_but_needs_permission_to_stop_or_close_it(rig,view,USUAL){
        view.send("m","first",false);
        view.answered("first");
        let child=run(&rig,CHAT,&["new","--report","review"]).unwrap();
        let id=child.split_whitespace().next().unwrap();
        for action in ["stop","close"]{
            assert!(run(&rig,id,&[action,CHAT]).unwrap_err().contains("--confirmed"));
        }
        run(&rig,id,&["send",CHAT,"cart ready"]).unwrap();
        view.till("a child message",|s|s.items.iter().any(|i|matches!(&i.body,Body::User(u) if u.text.contains("cart ready") && u.text.contains("kind=\"message\""))));
    }

    a_task_returns_once_to_its_original_thread(rig,view,USUAL){
        view.send("m","first",false);
        view.answered("first");
        let child=run(&rig,CHAT,&["new","--report","--title","Review","inspect totals"]).unwrap();
        let id=child.split_whitespace().next().unwrap();
        let list=run(&rig,CHAT,&["threads"]).unwrap();
        assert!(list.contains("(made by you)")&&list.contains("(this thread)")&&list.contains("(child of c1)"),"{list}");
        assert!(run(&rig,id,&["new","nested"]).is_err());
        let replies=|s:&Seen|s.items.iter().filter(|i|matches!(&i.body,Body::User(u) if u.text.starts_with("<thread kind=\"report\""))).count();
        view.till("automatic reply",|s|replies(s)==1&&s.head.status==Status::Idle);
        assert!(run(&rig,CHAT,&["send",id,"review again"]).unwrap().contains("automatically"));
        view.till("second answer",|s|replies(s)==2 && s.head.status==Status::Idle);
        rig.crash();
        rig.again();
        let mut after=rig.view();
        after.watch();
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(replies(&after.now()),2);
        let another=run(&rig,"",&["new","--agent","codex","other"]).unwrap();
        let other=another.split_whitespace().next().unwrap();
        assert!(run(&rig,CHAT,&["send",other,"hello"]).unwrap_err().contains("--confirmed"));
        run(&rig,CHAT,&["send",other,"--confirmed","hello"]).unwrap();
        let successor=run(&rig,CHAT,&["new","--handoff","--agent","codex","go on"]).unwrap();
        let next=successor.split_whitespace().next().unwrap();
        assert!(successor.contains("first"),"{successor}");
        let list=run(&rig,next,&["threads"]).unwrap();
        assert!(list.contains(&format!("child of {next}")),"{list}");
        assert!(list.contains(CHAT));
        after.till("successor is idle", |s| s.rows.iter().any(|r| r.chat==next && r.ended==talk::Ended::Done));
        run(&rig,"",&["close",next]).unwrap();
        let remaining=run(&rig,"",&["threads"]).unwrap(); assert!(!remaining.lines().any(|l|l.starts_with(id)),"{remaining}");
        rig.crash();
        rig.again();
        let mut restored=rig.view();
        assert_eq!(restored.ask(Request::Reopen{chat:next.into()}),None);
        assert!(run(&rig,"",&["threads"]).unwrap().contains(&format!("child of {next}")));
        run(&rig,"",&["close",next]).unwrap();
        assert_eq!(restored.ask(Request::Reopen{chat:id.into()}),None);
        assert!(run(&rig,"",&["threads"]).unwrap().contains(id) && !run(&rig,"",&["threads"]).unwrap().contains(&format!("child of {next}")));
    }
}

#[test]
fn the_callers_removed_folder_is_not_replaced_by_the_cli_working_directory() {
    let rig = Rig::new("gone-kit", USUAL);
    let root = rig.root.join("work");
    let shop = root.join("shop");
    let site = root.join("site");
    std::fs::create_dir_all(&shop).unwrap();
    std::fs::create_dir_all(&site).unwrap();
    let mut view = rig.view();
    assert_eq!(
        view.ask(Request::New {
            chat: CHAT.into(),
            folder: shop.to_string_lossy().into_owned(),
            agent: "claude".into(),
            settings: Settings::default(),
        }),
        None
    );
    view.watch();
    view.send("1", "saved", false);
    view.answered("saved");
    std::fs::rename(&shop, root.join("elsewhere")).unwrap();
    for (caller, args) in [
        (CHAT, &["new", "draft"][..]),
        ("", &["send", CHAT, "draft"][..]),
    ] {
        let error = run(&rig, caller, args).unwrap_err();
        assert!(
            error.contains("shop") && error.contains("is gone"),
            "{error}"
        );
    }
    assert_eq!(view.now().rows.len(), 1);
    let created = run(&rig, CHAT, &["new", "--project", "./site", "new task"]).unwrap();
    let id = created.split_whitespace().next().unwrap();
    let state = view.till("explicit destination", |s| {
        s.rows.iter().any(|r| r.chat == id)
    });
    let path = &state.rows.iter().find(|r| r.chat == id).unwrap().folder;
    assert_eq!(std::path::Path::new(path), site.canonicalize().unwrap());
}

#[test]
fn project_names_with_spaces_work_by_name_and_path_even_after_a_move() {
    let rig = Rig::new("kit-project-name", USUAL);
    let root = rig.root.join("work");
    let cmd = |args: &[&str]| run(&rig, "", args);
    for sub in ["my shop", "other/my shop"] {
        std::fs::create_dir_all(root.join(sub)).unwrap();
    }
    cmd(&["project", "add", "my", "shop"]).unwrap();
    cmd(&["project", "add", "other/my", "shop"]).unwrap();
    let listing = cmd(&["projects"]).unwrap();
    assert_eq!(listing.lines().count(), 2);
    let unknown = cmd(&["new", "--project", "site", "sort"]).unwrap_err();
    assert!(
        unknown.contains("Unknown project site") && unknown.contains("my shop"),
        "{unknown}"
    );
    let ambiguous = cmd(&["new", "--project", "MY SHOP", "sort"]).unwrap_err();
    assert!(ambiguous.contains("Several projects"), "{ambiguous}");
    for line in listing.lines() {
        let path = line.split_once("  ").unwrap().1;
        assert!(ambiguous.contains(path), "{ambiguous}");
    }
    assert!(cmd(&["threads"]).unwrap().is_empty());
    assert!(
        cmd(&["project", "remove", "my", "shop"])
            .unwrap_err()
            .contains("Several")
    );
    assert_eq!(cmd(&["projects"]).unwrap(), listing);
    let other = root.join("other/my shop").canonicalize().unwrap();
    std::fs::rename(&other, root.join("elsewhere")).unwrap();
    cmd(&["project", "remove", "./other/my shop/"]).unwrap();
    let remaining = cmd(&["projects"]).unwrap();
    assert_eq!(remaining.lines().count(), 1);
    assert!(!remaining.contains("other/my shop"));
    let removed = cmd(&["project", "remove", "MY", "SHOP"]).unwrap();
    assert!(removed.contains("threads and sessions stay") && removed.contains("kit project add"));
    cmd(&["project", "add", "MY", "SHOP"]).unwrap();
    assert_eq!(cmd(&["projects"]).unwrap(), remaining);
}

#[test]
fn project_commands_name_the_repository_and_only_remove_known_projects() {
    let rig = Rig::new("kit-project-path", USUAL);
    let root = rig.root.join("work");
    let cmd = |args: &[&str]| run(&rig, "", args);
    std::fs::create_dir_all(root.join("shop/.git")).unwrap();
    std::fs::create_dir(root.join("shop/src")).unwrap();
    std::fs::create_dir(root.join("site")).unwrap();
    std::fs::write(root.join("file"), "shop").unwrap();
    assert!(cmd(&["project", "add", ""]).is_err());
    assert!(cmd(&["project", "add", "missing"]).is_err());
    assert!(
        cmd(&["project", "add", "file"])
            .unwrap_err()
            .contains("file")
    );
    assert!(cmd(&["project", "remove", "./site"]).is_err());
    assert!(rig.view().now().projects.hidden.is_empty());
    let added = cmd(&["project", "add", "shop/src"]).unwrap();
    assert!(
        added.contains("shop/src") && added.contains("repository"),
        "{added}"
    );
    let listing = cmd(&["projects"]).unwrap();
    assert!(
        listing.contains("/shop") && !listing.contains("shop/src"),
        "{listing}"
    );
    cmd(&["project", "remove", "shop/src"]).unwrap();
    assert!(!cmd(&["projects"]).unwrap().contains("/shop"));
}

#[test]
fn removing_a_real_checkout_refreshes_the_list_and_preserves_local_work() {
    use std::{fs, path::Path};

    let rig = Rig::new("checkout-removal", USUAL);
    let work = rig.root.join("work").canonicalize().unwrap();
    let shop = work.join("shop");
    let plain = work.join("plain");
    fs::create_dir(&shop).unwrap();
    fs::create_dir(&plain).unwrap();
    let create = |at: &Path| {
        Rig::command(&rig.root, USUAL)
            .current_dir(at)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CEILING_DIRECTORIES", &work)
            .args(["worktree", "main"])
            .output()
            .unwrap()
    };
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", rig.root.join("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CEILING_DIRECTORIES", &work)
            .current_dir(&shop)
            .args(["-c", "user.name=Shop", "-c", "user.email=shop@example.test"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let mut view = rig.view();
    let mut branches = |folder: &Path| {
        let folder = folder.to_str().unwrap().to_owned();
        let count = view.now().branches.len();
        assert_eq!(view.ask(Request::Branches { folder: folder.clone() }), None);
        let seen = view.till("updated checkouts", |s| s.branches.len() > count);
        let (here, trees, names) = seen.branches.into_iter().nth(count).unwrap();
        assert_eq!(here, folder);
        (trees, names)
    };

    git(&["init", "-b", "main"]);
    fs::write(shop.join("stock"), "committed").unwrap();
    git(&["add", "stock"]);
    git(&["commit", "-m", "Stock"]);
    let head = git(&["rev-parse", "HEAD"]);
    fs::write(shop.join("stock"), "staged").unwrap();
    git(&["add", "stock"]);
    fs::write(shop.join("stock"), "unstaged").unwrap();
    fs::write(shop.join("notes"), "private").unwrap();

    let out = create(&shop);
    assert!(out.status.success(), "{out:?}");
    let path: String = serde_json::from_slice(&out.stdout).unwrap();
    let linked = Path::new(&path).canonicalize().unwrap();
    let parent = rig.home().path().join("worktrees").canonicalize().unwrap();
    assert_eq!(linked, parent.join("shop/terminal"));
    assert_eq!(fs::read(linked.join("stock")).unwrap(), b"committed");
    assert!(!linked.join("notes").exists());
    let (trees, _) = branches(&shop);
    assert_eq!(trees.len(), 2);
    assert!(trees.iter().any(|tree| tree.path == path));

    // The same non-forced removal used by the worktree mod.
    git(&["worktree", "remove", &path]);
    assert!(!linked.exists());
    let (trees, names) = branches(&shop);
    assert_eq!(trees.len(), 1);
    assert_eq!(Path::new(&trees[0].path), shop);
    assert_eq!(trees[0].branch.as_deref(), Some("main"));
    assert!(names.iter().any(|name| name == "chat/terminal"));
    assert_eq!(git(&["rev-parse", "HEAD"]), head);
    assert_eq!(git(&["show", ":stock"]), "staged");
    assert_eq!(fs::read(shop.join("stock")).unwrap(), b"unstaged");
    assert_eq!(fs::read(shop.join("notes")).unwrap(), b"private");

    fs::write(plain.join("notes"), "ordinary").unwrap();
    assert!(!create(&plain).status.success());
    let (trees, names) = branches(&plain);
    assert!(trees.is_empty() && names.is_empty());
    assert!(!plain.join(".git").exists());
    assert_eq!(fs::read(plain.join("notes")).unwrap(), b"ordinary");
    run(&rig, "", &["project", "add", "plain"]).unwrap();
    assert!(run(&rig, "", &["projects"]).unwrap().contains("plain"));
}

#[test]
fn projects_and_a_checkout_of_its_own() {
    let rig = Rig::new("projects-in-kit", USUAL);
    let shop = rig.root.join("work/shop");
    std::fs::create_dir_all(shop.join("src")).unwrap();
    let git = |args: &[&str]| {
        let result = Command::new("git")
            .env_clear()
            .env("HOME", rig.root.join("home"))
            .env("PATH", "/usr/bin:/bin")
            .current_dir(&shop)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
    };
    git(&["init", "-b", "main"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "--allow-empty",
        "-m",
        "test",
    ]);
    let cmd = |args: &[&str]| run(&rig, "", args).unwrap();
    cmd(&["project", "add", "shop/src"]);
    let projects = cmd(&["projects"]);
    assert!(projects.contains("shop") && !projects.contains("shop/src"));
    assert!(
        run(
            &rig,
            "",
            &[
                "new",
                "--project",
                "shop",
                "--worktree",
                "--from",
                "missing",
                "fix"
            ]
        )
        .unwrap_err()
        .contains("no branch")
    );
    assert!(cmd(&["threads"]).is_empty());
    let start = || {
        cmd(&[
            "new",
            "--project",
            "SHOP",
            "--worktree",
            "--from=main",
            "--title",
            "Новый сайт",
            "check",
        ])
    };
    start();
    start();
    let mut view = rig.view();
    let folder = shop.to_string_lossy().to_string();
    git(&["branch", "next"]);
    view.ask(Request::Branches {
        folder: folder.clone(),
    });
    let seen = view.till("branches", |s| !s.branches.is_empty());
    assert_eq!(seen.rows.len(), 2);
    for row in &seen.rows {
        assert_eq!(
            std::path::Path::new(&row.project),
            shop.canonicalize().unwrap()
        );
        assert_eq!(row.checkout, row.folder);
        assert_ne!(row.checkout, row.project);
        assert!(
            row.branch
                .as_deref()
                .is_some_and(|s| s.starts_with("chat/novyy-sayt"))
        );
    }
    let (here, checkouts, names) = &seen.branches[0];
    assert_eq!(here, &folder);
    assert_eq!(checkouts.len(), 3);
    assert_eq!(checkouts[0].branch.as_deref(), Some("main"));
    assert_eq!(names.len(), 4);
    assert!(names.iter().any(|name| name == "next"));
    assert!(
        checkouts
            .iter()
            .all(|tree| tree.branch.as_ref().is_some_and(|b| names.contains(b)))
    );
    let trees = cmd(&["threads"]);
    assert!(
        trees.contains("novyy-sayt") && trees.contains("novyy-sayt-2"),
        "{trees}"
    );
    assert_eq!(
        ::client::place::branch(shop.to_str().unwrap()).as_deref(),
        Some("main")
    );
    let run_terminal = |branch: &str| {
        Rig::command(&rig.root, USUAL)
            .current_dir(&shop)
            .arg("terminal")
            .arg(rig.root.join("state"))
            .args(["codex", "{}", "tree", branch])
            .output()
            .unwrap()
    };
    assert!(!run_terminal("gone").status.success());
    assert!(!rig.root.join("agent/cli-folder").exists());
    let result = run_terminal("next");
    assert!(result.status.success(), "{result:?}");
    let launched = std::fs::read_to_string(rig.root.join("agent/cli-folder")).unwrap();
    assert_ne!(launched, folder);
    assert_eq!(
        ::client::place::branch(&launched).as_deref(),
        Some("chat/terminal")
    );
    assert_eq!(::client::place::branch(&folder).as_deref(), Some("main"));
    let out = Rig::command(&rig.root, USUAL)
        .current_dir(&shop)
        .args(["worktree", "next"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let shell: String = serde_json::from_slice(&out.stdout).unwrap();
    assert_ne!(shell, launched);
    assert_eq!(
        ::client::place::branch(&shell).as_deref(),
        Some("chat/terminal-2")
    );
    assert_eq!(::client::place::branch(&folder).as_deref(), Some("main"));
    let small = rig.root.join("work/site");
    std::fs::create_dir(&small).unwrap();
    cmd(&["project", "add", "site"]);
    std::fs::rename(&small, rig.root.join("work/moved")).unwrap();
    cmd(&["project", "remove", "site"]);
    let git_in_site = || {
        let path = rig.root.join("work/moved");
        for args in [
            vec!["init", "-b", "chat"],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-m",
                "test",
            ],
        ] {
            assert!(
                Command::new("git")
                    .env_clear()
                    .env("PATH", "/usr/bin:/bin")
                    .env("HOME", rig.root.join("home"))
                    .current_dir(&path)
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        }
        path
    };
    let other = git_in_site();
    let separate = cmd(&[
        "new",
        "--project",
        other.to_str().unwrap(),
        "--worktree",
        "--title",
        "branches",
        "more",
    ]);
    assert!(!separate.is_empty());
    assert!(
        Command::new("git")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", rig.root.join("home"))
            .current_dir(&other)
            .args(["rev-parse", "--verify", "refs/heads/chat-branches"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let removed = cmd(&["project", "remove", "shop"]);
    assert!(removed.contains("threads and sessions stay") && removed.contains("kit project add"));
    assert!(!cmd(&["projects"]).contains("shop"));
    cmd(&["project", "add", "shop"]);
    assert!(cmd(&["projects"]).contains("shop"));
}

fn ask_for_brief(text: &str) -> Request {
    Request::Kit {
        caller: Some(CHAT.into()),
        folder: String::new(),
        version: VERSION,
        command: talk::kit::Kit::Transfer {
            pick: None,
            agent: "codex".into(),
            mode: talk::kit::Mode::Ask,
            copy: false,
            text: text.into(),
            worktree: false,
        },
    }
}

#[test]
fn ask_for_a_brief_needs_a_quiet_nonempty_chat_and_a_blank_instruction() {
    let rig = Rig::new("ask-brief", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    let ask = |v: &mut View, text: &str| {
        let n = v.now().outputs.len();
        assert_eq!(v.ask(ask_for_brief(text)), None);
        v.till("transfer", |s| s.outputs.len() > n).outputs[n].clone()
    };
    assert!(ask(&mut view, "").is_err());
    view.send("1", "question", false);
    view.till("working", |s| s.row().status == Status::Blocked);
    assert!(ask(&mut view, "").is_err());
    view.stop();
    view.till("quiet", |s| s.row().status == Status::Idle);
    assert!(ask(&mut view, "do this").is_err());
    assert_eq!(ask(&mut view, "  "), Ok(String::new()));
    let sent = view.till("brief request", |s| {
        s.items.iter().any(|i| {
        matches!(&i.body, Body::User(s) if s.text.contains("kit new --handoff --agent codex -"))
    })
    });
    assert_eq!(sent.rows.len(), 1);
    let next = run(
        &rig,
        CHAT,
        &["new", "--handoff", "--agent", "codex", "work on shop"],
    )
    .unwrap();
    let next = next.split_whitespace().next().unwrap();
    view.till("accepted", |s| {
        s.rows
            .iter()
            .any(|r| r.chat == next && r.handoff_from.as_deref() == Some(CHAT))
    });
}

#[test]
fn a_broken_agent_passes_the_reason_and_sixteen_thousand_characters() {
    let rig = Rig::new("broken-brief", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    let long = format!("omit-this {} end-of-order", "я".repeat(17_000));
    view.send("1", &long, false);
    view.answered(&long);
    view.send("2", "count 10 crash", true);
    let failed = view.till("failed", |s| s.row().ended == Ended::Broken);
    assert_eq!(view.ask(ask_for_brief("")), None);
    let done = view.till("the successor", |s| !s.outputs.is_empty());
    assert_eq!(done.row().turn, failed.row().turn);
    let next = done.outputs[0].as_ref().unwrap();
    assert!(
        done.rows
            .iter()
            .any(|r| r.chat == *next && r.agent == "codex")
    );
    let text = run(&rig, "", &["read", next, "--all"]).unwrap();
    assert!(text.contains("out of luck") && text.contains("end-of-order"));
    let chars = text
        .split_once("… (the beginning is left out)\n")
        .unwrap()
        .1;
    assert!(!chars.contains("omit-this"));
    let suffix = "It broke off: out of luck";
    let at = chars.find(suffix).unwrap() + suffix.len();
    assert_eq!(chars[..at].chars().count(), 16_000);
}

#[test]
fn copying_a_handoff_sends_nothing() {
    use talk::kit::{Kit, Mode};
    let rig = Rig::new("copy-handoff", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "initial order", false);
    view.answered("initial order");
    view.send("2", "latest request", false);
    view.answered("latest request");
    let ask = |mode, copy| Request::Kit {
        caller: Some(CHAT.into()),
        folder: String::new(),
        version: VERSION,
        command: Kit::Transfer {
            pick: None,
            mode,
            copy,
            text: "go ahead".into(),
            worktree: false,
            agent: "codex".into(),
        },
    };
    assert_eq!(view.ask(ask(Mode::Full, true)), None);
    let preview = view.till("copy", |s| !s.outputs.is_empty()).outputs[0]
        .clone()
        .unwrap();
    for phrase in [
        "initial order",
        "latest request",
        "go ahead",
        "kit read c1 --all",
        "Before starting",
    ] {
        assert!(preview.contains(phrase), "{preview}");
    }
    assert_eq!(view.now().rows.len(), 1);
    assert_eq!(view.now().row().turn, 2);
    assert_eq!(view.ask(ask(Mode::Latest, false)), None);
    let done = view.till("handoff", |s| s.outputs.len() == 2);
    let next = done.outputs[1].as_ref().unwrap();
    assert!(
        done.rows
            .iter()
            .any(|r| r.chat == *next && r.agent == "codex" && r.folder == done.row().folder)
    );
    assert_eq!(done.row().turn, 2);
    assert!(
        run(&rig, "", &["read", next, "--all"])
            .unwrap()
            .contains("go ahead")
    );
}

#[test]
fn only_the_thread_on_screen_can_show_a_file() {
    let rig = Rig::new("kit-show", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "initial order", false);
    view.answered("initial order");
    let file = rig.root.join("work/order form.txt");
    std::fs::write(&file, "one\ntwo\nthree").unwrap();
    let line = "order form.txt:2:5";
    assert!(run(&rig, "", &["show", line]).is_err());
    assert!(
        run(&rig, CHAT, &["show", "https://example.com"])
            .unwrap_err()
            .contains("link")
    );
    assert!(
        run(&rig, CHAT, &["show", "missing"])
            .unwrap_err()
            .contains("missing")
    );
    assert!(
        run(&rig, CHAT, &["show", line])
            .unwrap()
            .contains("not on screen")
    );
    assert_eq!(
        view.ask(Request::Viewing {
            chat: Some(CHAT.into())
        }),
        None
    );
    let url = url::Url::from_file_path(&file).unwrap();
    for (bad, why) in [("missing", "missing"), ("https://example.com", "link")] {
        assert!(
            run(&rig, CHAT, &["show", line, bad])
                .unwrap_err()
                .contains(why)
        );
    }
    let first = run(&rig, CHAT, &["show", &format!("{url}:2:5"), "."]).unwrap();
    assert!(first.contains("Link the others"));
    let seen = view.till("kit show", |s| !s.shown.is_empty());
    assert_eq!(
        seen.shown[0],
        (CHAT.into(), file.to_string_lossy().to_string(), Some(2))
    );
    let alias = |args: &[&str]| {
        Command::new(rig.home().path().join("bin/code"))
            .env_clear()
            .env("HERDR_NATIVE_HOME", rig.home().path())
            .env("HERDR_NATIVE_CHAT", CHAT)
            .env("PATH", rig.home().path().join("bin"))
            .current_dir(rig.root.join("work"))
            .args(args)
            .output()
            .unwrap()
    };
    assert!(alias(&["--goto", line]).status.success());
    view.till("viewer", |s| s.shown.len() == 2);
    assert_eq!(alias(&["--wait", line]).status.code(), Some(127));
    assert_eq!(view.ask(Request::Viewing { chat: None }), None);
    assert!(alias(&[line]).status.success());
    assert_eq!(view.now().shown.len(), 2);
}

#[test]
fn viewer_aliases_keep_the_calling_session_and_fall_back_to_the_real_program() {
    let rig = Rig::new("kit-viewer", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("1", "order", false);
    view.answered("order");
    let session = view
        .till("session", |s| s.row().session.is_some())
        .row()
        .session
        .clone()
        .unwrap();
    assert_eq!(
        view.ask(Request::Viewing {
            chat: Some(CHAT.into())
        }),
        None
    );
    let work = rig.root.join("work");
    let private = rig.home().path().join("bin");
    let real = rig.root.join("editors");
    std::fs::create_dir(&real).unwrap();
    for name in ["code", "open"] {
        let body = "#!/bin/sh\nprintf '%s\\n' \"$@\"\nexit 23\n";
        script(&real.join(name), body);
    }
    let file = "order form.txt";
    for name in [file, "shop.dmg", "shop.app"] {
        std::fs::write(work.join(name), "one\ntwo").unwrap();
    }
    let invoke = |name: &str, caller: Option<&str>, args: &[&str]| {
        let mut command = Command::new(private.join(name));
        command
            .env_clear()
            .env("HERDR_NATIVE_HOME", rig.home().path())
            .env("PATH", std::env::join_paths([&private, &real]).unwrap())
            .current_dir(&work);
        if let Some(id) = caller {
            command.env("CODEX_THREAD_ID", id);
        }
        command.args(args).output().unwrap()
    };
    let inside = invoke("code", Some(&session), &["--goto", "order form.txt:2"]);
    assert!(inside.status.success(), "{inside:?}");
    let files = view.till("agent's viewer", |s| !s.shown.is_empty()).shown;
    assert_eq!(
        files,
        [(
            CHAT.into(),
            work.join(file)
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            Some(2)
        )]
    );
    let id = Some(session.as_str());
    for (name, caller, args) in [
        ("code", None, vec![file]),
        ("code", Some("missing-session"), vec![file]),
        ("code", id, vec![]),
        ("code", id, vec!["--wait", file]),
        ("code", id, vec!["--install-extension", file]),
        ("code", id, vec!["--unknown", file]),
        ("open", id, vec!["-a", "Shop", file]),
        ("open", id, vec!["https://example.com"]),
        ("open", id, vec!["mailto:shop@example.com"]),
        ("open", id, vec![file, "shop.dmg"]),
        ("open", id, vec!["shop.app"]),
    ] {
        let output = invoke(name, caller, &args);
        assert_eq!(output.status.code(), Some(23), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            args.join("\n") + "\n"
        );
    }
    let settings = rig.home().path().join("window.json");
    std::fs::write(&settings, r#"{"ignore_viewer_commands":true}"#).unwrap();
    for (name, args) in [
        ("code", vec!["--goto", "order form.txt:2"]),
        ("open", vec![file]),
    ] {
        let output = invoke(name, id, &args);
        assert_eq!(output.status.code(), Some(23), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            args.join("\n") + "\n"
        );
    }
    assert_eq!(view.now().shown, files);
    std::fs::write(settings, r#"{"ignore_panel_files":true}"#).unwrap();
    assert!(invoke("code", id, &[file]).status.success());
    view.till("viewer enabled again", |s| s.shown.len() == 2);
}

#[test]
fn active_children_are_detached_and_idle_ones_close() {
    let rig = Rig::new("kit-children", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "check", false);
    view.answered("check");
    let mut all = vec![];
    for _ in 0..4 {
        let started = run(&rig, CHAT, &["new", "--report", "question"]).unwrap();
        all.push(started.split_whitespace().next().unwrap().to_string());
    }
    assert!(run(&rig, CHAT, &["new", "--report", "too many"]).is_err());
    assert!(
        run(&rig, CHAT, &["close", &all[0]])
            .unwrap_err()
            .contains("Stop")
    );
    run(&rig, CHAT, &["stop", &all[0]]).unwrap();
    view.till("stopped", |s| {
        s.rows
            .iter()
            .any(|r| r.chat == all[0] && r.ended == talk::Ended::Stopped)
    });
    run(&rig, "", &["close", CHAT]).unwrap();
    let threads = run(&rig, "", &["threads"]).unwrap();
    assert_eq!(threads.lines().count(), 3, "{threads}");
    assert!(!threads.contains("child of") && !threads.contains(&all[0]));
    let reopen = |chat: &str| Request::Reopen { chat: chat.into() };
    assert_eq!(view.ask(reopen(CHAT)), None);
    let returned = view.till("parent and closed child", |s| s.rows.len() == 5);
    let child = returned.rows.iter().find(|r| r.chat == all[0]).unwrap();
    assert_eq!(child.parent.as_deref(), Some(CHAT));
    assert!(
        returned
            .rows
            .iter()
            .filter(|r| r.chat != all[0])
            .all(|r| r.parent.is_none())
    );
    run(&rig, "", &["close", CHAT]).unwrap();
    assert_eq!(view.ask(reopen(&all[0])), None);
    let alone = view.till("the child comes back by itself", |s| s.rows.len() == 4);
    assert!(
        alone
            .rows
            .iter()
            .all(|r| r.parent.is_none() && r.chat != CHAT)
    );
}

#[test]
fn changing_agent_leaves_one_search_result_for_both_session_ids() {
    let mut rig = Rig::new("switch-session", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "shop", false);
    view.answered("shop");
    let old = view
        .till("old session", |s| s.row().session.is_some())
        .row()
        .session
        .clone()
        .unwrap();
    let message = Message {
        id: "2".into(),
        text: "site".into(),
        ..Default::default()
    };
    let next = NextAgent {
        agent: "codex".into(),
        ..Default::default()
    };
    assert_eq!(
        view.ask(Request::Pass {
            chat: CHAT.into(),
            message,
            next
        }),
        None
    );
    view.answered("site");
    let session = view
        .till("new session", |s| {
            s.row().agent == "codex" && s.row().session.is_some()
        })
        .row()
        .session
        .clone()
        .unwrap();
    for closed in [false, true] {
        if closed {
            run(&rig, "", &["close", CHAT]).unwrap();
            rig.crash();
            rig.again();
        }
        for key in [format!("claude:{old}"), format!("codex:{session}")] {
            let words = run(&rig, "", &["read", &key, "--all"]).unwrap();
            assert!(
                words.contains("Done: shop") && words.contains("Done: site"),
                "{words}"
            );
        }
        assert!(run(&rig, "", &["read", &format!("codex:{old}"), "--all"]).is_err());
        let list = run(&rig, "", &["find", &old]).unwrap();
        assert_eq!(
            list.lines().filter(|l| l.contains(CHAT)).count(),
            1,
            "{list}"
        );
    }
}

#[test]
fn the_previous_session_names_the_same_thread_until_it_is_ambiguous() {
    let mut rig = Rig::new("earlier-session", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "initial order", false);
    view.answered("initial order");
    run(&rig, "", &["close", CHAT]).unwrap();
    rig.crash();
    let db = rusqlite::Connection::open(rig.home().journal()).unwrap();
    db.execute("UPDATE chats SET data=json_set(data,'$.talk.previous',json_array('first-session')) WHERE id=?1",[CHAT]).unwrap();
    rig.again();
    assert!(
        run(&rig, "", &["read", "claude:first-session", "--answer"])
            .unwrap()
            .contains("initial order")
    );
    assert!(
        run(&rig, "", &["find", "first-session"])
            .unwrap()
            .contains(CHAT)
    );
    rig.crash();
    db.execute("INSERT INTO chats SELECT 'other', json_set(data,'$.id','other'),closed FROM chats WHERE id=?1",[CHAT]).unwrap();
    rig.again();
    for cmd in ["read", "stop", "close", "send"] {
        let mut args = vec![cmd, "first-session"];
        if cmd == "send" {
            args.push("more");
        }
        assert!(
            run(&rig, "", &args)
                .unwrap_err()
                .contains("Several threads"),
            "{cmd}"
        );
    }
    let found = run(&rig, "", &["find", "first-session"]).unwrap();
    assert!(found.contains("other") && found.contains(CHAT));
    assert!(
        run(&rig, "", &["read", CHAT])
            .unwrap()
            .contains("initial order")
    );
}

#[test]
fn an_accepted_handoff_clears_the_automatic_tick_on_the_previous_thread() {
    let mut rig = Rig::new("handoff-seen", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "first", false);
    view.till("the tick", |s| s.row().unread);
    run(
        &rig,
        CHAT,
        &["new", "--handoff", "--agent", "codex", "continue"],
    )
    .unwrap();
    view.till("only the successor", |s| {
        s.rows.len() == 2 && !s.row().unread
    });
    rig.crash();
    rig.again();
    assert!(!rig.view().now().row().unread);
}

#[test]
fn a_failed_handoff_leaves_the_original_in_charge() {
    let rig = Rig::new("failed-handoff", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "initial order", false);
    view.answered("initial order");
    let child = run(&rig, CHAT, &["new", "--report", "question"]).unwrap();
    let id = child.split_whitespace().next().unwrap();
    let list = run(&rig, "", &["threads"]).unwrap();
    assert!(list.contains(id));
    std::fs::write(rig.root.join("agent/broken"), "").unwrap();
    let error = run(
        &rig,
        CHAT,
        &["new", "--agent", "codex", "--handoff", "carry on"],
    )
    .unwrap_err();
    assert!(error.contains("didn't start"), "{error}");
    let after = run(&rig, "", &["threads"]).unwrap();
    assert_eq!(after.lines().count(), 2);
    assert!(
        after.contains(id) && after.contains("child of c1"),
        "{after}"
    );
}

#[test]
fn help_and_commands_that_need_a_calling_thread() {
    let rig = Rig::new("kit-help", USUAL);
    let help = run(&rig, "", &[]).unwrap();
    for word in [
        "show",
        "--handoff",
        "--report",
        "--from",
        "--confirmed",
        "codex",
        "claude",
        "opencode",
        "cline",
    ] {
        assert!(help.contains(word), "{word}");
    }
    for args in [
        vec!["help"],
        vec!["-h"],
        vec!["--help"],
        vec!["new", "--help"],
    ] {
        assert_eq!(run(&rig, "", &args).unwrap(), help);
    }
    for flag in ["--report", "--handoff"] {
        assert!(run(&rig, "", &["new", flag, "work"]).is_err());
    }
    assert!(run(&rig, "", &["threads"]).unwrap().is_empty());
}

fn external_code(rig: &Rig) -> Command {
    let home = rig.home();
    let private = home.path().join("bin");
    let work = rig.root.join("work");
    let editors = rig.root.join("editors");
    std::fs::create_dir(&editors).unwrap();
    script(&editors.join("code"), "#!/bin/sh\nprintf '%s' \"$1\"\nexit 23\n");
    std::fs::write(
        home.path().join("window.json"),
        r#"{"ignore_viewer_commands":true}"#,
    )
    .unwrap();
    let mut cmd = Command::new(private.join("code"));
    cmd.env_clear()
        .env("HERDR_NATIVE_HOME", home.path())
        .env("HERDR_NATIVE_CHAT", CHAT)
        .env("PATH", std::env::join_paths([&private, &work, &editors]).unwrap())
        .current_dir(&work);
    cmd
}

#[test]
fn viewer_alias_skips_a_non_executable_before_the_editor() {
    let rig = Rig::new("viewer-path", USUAL);
    std::fs::write(rig.root.join("work/code"), "ordinary file").unwrap();
    let output = external_code(&rig).arg("code").output().unwrap();
    assert_eq!(output.status.code(), Some(23), "{output:?}");
    assert_eq!(output.stdout, b"code");
}

#[test]
fn viewer_alias_preserves_non_utf8_arguments() {
    use std::os::unix::ffi::OsStrExt;
    let rig = Rig::new("viewer-bytes", USUAL);
    let name = std::ffi::OsStr::from_bytes(b"order \xff.txt");
    let output = external_code(&rig).arg(name).output().unwrap();
    assert_eq!(output.status.code(), Some(23), "{output:?}");
    assert_eq!(output.stdout, name.as_bytes());
}
