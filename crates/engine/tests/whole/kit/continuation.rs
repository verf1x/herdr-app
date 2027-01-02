//! Direct transfers run with a local stand-in at each end.
use super::*;
use std::fs;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::Path;
use talk::kit::{Kit, Letter, Mode, Pick, Through};

fn source(rig: &Rig) -> View {
    let mut view = rig.view();
    view.begin(rig, "claude");
    view.send("1", "Check shop\nand totals", false);
    view.answered("Check shop\nand totals");
    view.till("idle", |s| {
        s.row().status == Status::Idle && s.row().turn == 1
    });
    view
}

fn cut(item: &Item) -> Through {
    Through {
        id: item.id.clone(),
        at: item.at,
    }
}

fn send(
    view: &mut View,
    caller: &str,
    mode: Mode,
    pick: Pick,
    copy: bool,
) -> Result<String, String> {
    send_to(view, caller, "claude", mode, pick, copy)
}

fn send_to(
    view: &mut View,
    caller: &str,
    agent: &str,
    mode: Mode,
    pick: Pick,
    copy: bool,
) -> Result<String, String> {
    let before = view.now().outputs.len();
    let command = Kit::Transfer {
        mode,
        copy,
        pick: Some(Box::new(pick)),
        agent: agent.into(),
        text: "Check site".into(),
        worktree: false,
    };
    assert_eq!(
        view.ask(Request::Kit {
            version: VERSION,
            folder: String::new(),
            command,
            caller: Some(caller.into())
        }),
        None
    );
    view.till("transfer", |s| s.outputs.len() > before).outputs[before].clone()
}

fn branch(view: &mut View, caller: &str, through: Through, copy: bool) -> Result<String, String> {
    send(
        view,
        caller,
        Mode::Full,
        Pick {
            through: Some(through),
            ..Default::default()
        },
        copy,
    )
}

fn record(brief: &str) -> &Path {
    Path::new(brief.lines().find(|line| line.ends_with(".md")).unwrap())
}

#[test]
fn a_peer_that_cannot_express_a_cut_cannot_start_a_transfer() {
    let rig = Rig::new("earlier-wire", USUAL);
    let mut view = source(&rig);
    let before = view.now();
    let command = Kit::Transfer {
        mode: Mode::Full,
        copy: false,
        pick: None,
        agent: "claude".into(),
        text: "Check site".into(),
        worktree: false,
    };
    assert_eq!(
        view.ask(Request::Kit {
            version: 28,
            folder: String::new(),
            command,
            caller: Some(CHAT.into()),
        }),
        Some(Refusal::Version)
    );
    let after = view.now();
    assert_eq!(before.outputs, after.outputs);
    assert_eq!(before.rows.len(), after.rows.len());
}

#[test]
fn the_requested_prefix_is_frozen_even_during_a_turn() {
    let rig = Rig::new("prefix", USUAL);
    let mut view = source(&rig);
    let first = view.now();
    let mark = cut(first
        .items
        .iter()
        .find(|i| matches!(&i.body, Body::Text { text } if text.contains("Done: Check shop")))
        .unwrap());
    view.send("2", "later changes", false);
    view.answered("later changes");
    view.send("3", "count 2000 every 5", true);
    view.till("working", |s| {
        s.row().turn == 3 && s.row().status == Status::Working
    });
    let preview = branch(&mut view, CHAT, mark.clone(), true).unwrap();
    assert!(preview.contains("Before starting") && preview.contains("Done: Check shop"));
    assert!(preview.ends_with("## Next instruction from the user\n\nCheck site"));
    assert!(!preview.contains("later changes") && !preview.contains("kit read"));
    let path = record(&preview);
    assert_eq!(path.parent().unwrap(), rig.home().path().join("handoffs"));
    let original = fs::read_to_string(path).unwrap();
    assert!(original.contains("Done: Check shop") && !original.contains("later changes"));
    assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o400);
    assert_eq!(
        path.parent().unwrap().metadata().unwrap().mode() & 0o777,
        0o700
    );
    let next = branch(&mut view, CHAT, mark, false).unwrap();
    let seen = view.till("new thread", |s| s.rows.iter().any(|r| r.chat == next));
    let created = seen.rows.iter().find(|r| r.chat == next).unwrap();
    assert_eq!(created.title.words(), Some("Check shop"));
    assert_eq!(created.folder, seen.row().folder);
    assert_eq!(created.parent, None);
    assert_eq!(seen.row().status, Status::Working);
    view.stop();
    view.turn_to(&next);
    let conversation = view.till("first message", |s| {
        s.items
            .iter()
            .any(|i| matches!(&i.body, Body::User(u) if u.text.starts_with("<thread ")))
    });
    let letter = conversation
        .items
        .iter()
        .find_map(|i| match &i.body {
            Body::User(s) => Letter::parse(&s.text),
            _ => None,
        })
        .unwrap();
    assert_eq!(letter.kind, "start");
    assert_eq!(letter.next, Some("Check site"));
    assert!(!letter.expanded());
    assert_eq!(letter.text, preview);
    assert_eq!(fs::read_to_string(path).unwrap(), original);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn a_stale_or_replaced_boundary_cannot_open_another_thread() {
    let rig = Rig::new("stale-prefix", USUAL);
    let mut view = source(&rig);
    let first = view.now();
    let mut mark = cut(first
        .items
        .iter()
        .find(|i| matches!(i.body, Body::User(_)))
        .unwrap());
    let prefix = branch(&mut view, CHAT, mark.clone(), true).unwrap();
    assert!(!prefix.contains("Done: Check shop"));
    mark.at += 1;
    assert!(
        branch(&mut view, CHAT, mark.clone(), false)
            .unwrap_err()
            .contains("no longer")
    );
    mark.at -= 1;
    mark.id = "removed".into();
    assert!(
        branch(&mut view, CHAT, mark, false)
            .unwrap_err()
            .contains("no longer")
    );
    assert_eq!(view.now().rows.len(), 1);
}

#[test]
fn a_branch_from_a_child_leaves_its_job_and_parent_in_place() {
    let rig = Rig::new("child-prefix", USUAL);
    let mut view = source(&rig);
    let start = run(&rig, CHAT, &["new", "--report", "question"]).unwrap();
    let child = start.split_whitespace().next().unwrap();
    view.turn_to(child);
    let blocked = view.till("waiting child", |s| {
        s.head.status == Status::Blocked && s.row().parent.as_deref() == Some(CHAT)
    });
    let mark = cut(blocked
        .items
        .iter()
        .find(|i| matches!(i.body, Body::User(_)))
        .unwrap());
    assert!(run(&rig, child, &["new", "nested"]).is_err());
    let next = branch(&mut view, child, mark, false).unwrap();
    let seen = view.till("independent continuation", |s| {
        s.rows.iter().any(|r| r.chat == next)
    });
    let new = seen.rows.iter().find(|r| r.chat == next).unwrap();
    assert_eq!(new.title.words(), Some("question"));
    assert_eq!(new.parent, None);
    assert_eq!(seen.row().parent.as_deref(), Some(CHAT));
    assert_eq!(seen.head.status, Status::Blocked);
    assert!(!seen.head.asks.is_empty());
    view.stop();
}

#[test]
fn a_replaced_record_is_never_followed_or_overwritten() {
    let rig = Rig::new("bad-record", USUAL);
    let mut view = source(&rig);
    let preview = send(&mut view, CHAT, Mode::Latest, Pick::default(), true).unwrap();
    assert!(preview.contains("kit read c1 --all"));
    let path = record(&preview);
    let outside = rig.root.join("outside.md");
    fs::write(&outside, "unchanged").unwrap();
    fs::remove_file(path).unwrap();
    symlink(&outside, path).unwrap();
    assert!(
        send(&mut view, CHAT, Mode::Latest, Pick::default(), false)
            .unwrap_err()
            .contains("save the conversation")
    );
    assert_eq!(view.now().rows.len(), 1);
    assert_eq!(fs::read_to_string(outside).unwrap(), "unchanged");
    assert!(path.is_symlink());
}

#[test]
fn explicit_standard_is_available_without_a_paid_codex_tier() {
    let rig = Rig::new("standard-speed", USUAL);
    let mut view = source(&rig);
    let pick = |speed: &str| Pick {
        speed: Some(speed.into()),
        ..Default::default()
    };
    assert!(
        send_to(
            &mut view,
            CHAT,
            "codex",
            Mode::Independent,
            pick("priority"),
            false
        )
        .unwrap_err()
        .contains("speed")
    );
    let id = send_to(
        &mut view,
        CHAT,
        "codex",
        Mode::Independent,
        pick("default"),
        false,
    )
    .unwrap();
    let seen = view.till("standard speed", |s| s.rows.iter().any(|r| r.chat == id));
    let row = seen.rows.iter().find(|r| r.chat == id).unwrap();
    assert_eq!(row.agent, "codex");
    assert_eq!(row.settings.speed.as_deref(), Some("default"));
}

#[test]
fn the_chosen_model_and_speed_belong_only_to_this_transfer() {
    let rig = Rig::new("transfer-settings", USUAL);
    fs::write(rig.root.join("agent/model-options"), "").unwrap();
    let mut view = source(&rig);
    let offers = view.till("model list", |s| {
        s.agents.iter().any(|a| {
            a.agent == "claude"
                && a.models
                    .iter()
                    .any(|m| m.id == "big" && !m.speeds.is_empty())
        })
    });
    let model = offers
        .agents
        .iter()
        .find(|a| a.agent == "claude")
        .unwrap()
        .models
        .iter()
        .find(|m| m.id == "big")
        .unwrap();
    let speed = model.speeds[0].0.clone();
    let mut pick = Pick {
        model: Some("small".into()),
        effort: Some("high".into()),
        speed: Some(speed.clone()),
        ..Default::default()
    };
    assert!(
        send(&mut view, CHAT, Mode::Independent, pick.clone(), false)
            .unwrap_err()
            .contains("speed")
    );
    pick.model = Some("big".into());
    let first = send(&mut view, CHAT, Mode::Independent, pick, false).unwrap();
    let seen = view.till("chosen settings", |s| {
        s.rows.iter().any(|r| r.chat == first)
    });
    let row = seen.rows.iter().find(|r| r.chat == first).unwrap();
    assert_eq!(row.settings.model.as_deref(), Some("big"));
    assert_eq!(row.settings.effort.as_deref(), Some("high"));
    assert_eq!(row.settings.speed, Some(speed));
    let second = run(&rig, &first, &["new", "continue"]).unwrap();
    let second = second.split_whitespace().next().unwrap();
    let seen = view.till("child settings", |s| {
        s.rows.iter().any(|r| r.chat == second)
    });
    let row = seen.rows.iter().find(|r| r.chat == second).unwrap();
    assert_eq!(row.settings.model.as_deref(), Some("big"));
    assert_eq!(row.settings.effort.as_deref(), Some("high"));
    assert_eq!(row.settings.speed, None);
    let third = run(&rig, &first, &["new", "--model", "small", "continue"]).unwrap();
    let third = third.split_whitespace().next().unwrap();
    let seen = view.till("explicit model", |s| s.rows.iter().any(|r| r.chat == third));
    let row = seen.rows.iter().find(|r| r.chat == third).unwrap();
    assert_eq!(row.settings.effort, None);
    assert_eq!(row.settings.speed, None);
}

#[test]
fn task_transfers_keep_their_own_models_and_checkouts() {
    let rig = Rig::new("transfer-tree", USUAL);
    let work = rig.root.join("work");
    let git = |folder: &Path, args: &[&str]| {
        let out = Command::new("git")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", rig.root.join("home"))
            .current_dir(folder)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&work, &["init", "-b", "main"]);
    git(
        &work,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "shop",
        ],
    );
    fs::write(work.join("untracked"), "local only").unwrap();
    fs::write(rig.root.join("agent/model-options"), "").unwrap();
    let mut view = source(&rig);
    view.set(Settings {
        access: Some(Access::Edits),
        ..Default::default()
    });
    let mut receiver = rig.view();
    let call = |view: &mut View, mode: Mode, text: &str| {
        let before = view.now().outputs.len();
        let command = Kit::Transfer {
            mode,
            agent: "claude".into(),
            copy: false,
            worktree: true,
            text: text.into(),
            pick: Some(Box::new(Pick {
                model: Some("big".into()),
                effort: Some("low".into()),
                ..Default::default()
            })),
        };
        assert_eq!(
            view.ask(Request::Kit {
                caller: Some(CHAT.into()),
                folder: String::new(),
                command,
                version: VERSION
            }),
            None
        );
        view.till("checkout", |s| s.outputs.len() > before).outputs[before].clone()
    };
    for (mode, task) in [
        (Mode::Task, "Review list"),
        (Mode::Independent, "Review basket"),
    ] {
        assert!(call(&mut view, mode, "   ").is_err());
        let next = call(&mut view, mode, task).unwrap();
        let seen = view.till("started", |s| s.rows.iter().any(|r| r.chat == next));
        let result = seen.rows.iter().find(|r| r.chat == next).unwrap();
        assert_eq!(
            result.parent.as_deref(),
            (mode == Mode::Task).then_some(CHAT)
        );
        assert_eq!(result.settings.allows(), Access::Edits);
        assert_eq!(result.settings.model.as_deref(), Some("big"));
        assert_eq!(result.settings.effort.as_deref(), Some("low"));
        let folder = Path::new(&result.folder);
        assert!(folder.starts_with(rig.root.canonicalize().unwrap()) && folder != work);
        assert!(!folder.join("untracked").exists());
        assert_eq!(
            git(folder, &["rev-parse", "HEAD"]),
            git(&work, &["rev-parse", "HEAD"])
        );
        receiver.turn_to(&next);
        let letter = receiver.till("task on screen", |s| {
            s.items
                .iter()
                .any(|i| matches!(&i.body,Body::User(u) if u.text.contains(task)))
        });
        let origin = letter
            .items
            .iter()
            .find_map(|i| match &i.body {
                Body::User(u) => Letter::parse(&u.text),
                _ => None,
            })
            .unwrap();
        assert_eq!(origin.chat, CHAT);
        assert_eq!(
            origin.kind,
            if mode == Mode::Task { "task" } else { "start" }
        );
    }
    let report = view.till("result in original", |s| {
        s.items.iter().any(|i| {
            matches!(&i.body,Body::User(u)
        if u.text.starts_with("<thread kind=\"report\"") && u.text.contains("Review list"))
        })
    });
    assert_eq!(
        report
            .items
            .iter()
            .filter(
                |i| matches!(&i.body,Body::User(u) if u.text.starts_with("<thread kind=\"report\""))
            )
            .count(),
        1
    );
    assert_eq!(receiver.now().row().title.words(), Some("Review basket"));
    let before = run(&rig, "", &["threads"]).unwrap();
    fs::write(rig.root.join("agent/broken"), "").unwrap();
    let failure = call(&mut view, Mode::Independent, "Review checkout").unwrap_err();
    let path = failure
        .split_once("didn't start in ")
        .unwrap()
        .1
        .split_once(": ")
        .unwrap()
        .0;
    assert!(Path::new(path).is_dir() && !Path::new(path).join("untracked").exists());
    assert_eq!(
        run(&rig, "", &["threads"]).unwrap().lines().count(),
        before.lines().count()
    );
}
