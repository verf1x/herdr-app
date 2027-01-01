//! Inventory reads go through the socket but never go through an agent.
use super::*;
use std::fs;
use talk::tools::{Entry, Kind, List, Status as Server};

fn tools(view: &mut View, folder: &str, tag: u64) -> List {
    assert_eq!(
        view.ask(Request::Tools {
            folder: folder.into(),
            tag
        }),
        None
    );
    let known = |s: &Seen| s.tools.iter().any(|r| r.tag == tag);
    let seen = view.till("list of already announced tools", known);
    seen.tools.into_iter().find(|r| r.tag == tag).unwrap()
}

fn includes(result: &List, agent: &str, name: &str, kind: Kind) -> bool {
    result.rows.contains(&Entry {
        agent: agent.into(),
        name: name.into(),
        kind,
    })
}

// Connecting to a normal profile starts the shared Codex history reader.
// Establish its identity before measuring launches from the panel.
fn windows(rig: &Rig) -> (View, View) {
    let files = rig.root.join("agent");
    fs::write(files.join("tool-servers"), "").unwrap();
    let windows = (rig.view(), rig.view());
    until("initial history lookup", || {
        fs::read_to_string(files.join("tool-history")).is_ok_and(|s| !s.is_empty())
    });
    assert_eq!(
        fs::read_to_string(files.join("tool-starts"))
            .unwrap()
            .trim(),
        fs::read_to_string(files.join("tool-history")).unwrap()
    );
    windows
}

#[test]
fn the_tools_panel_does_not_launch_a_cli_or_wait_for_a_stalled_lookup() {
    let rig = Rig::new("tools", USUAL);
    rig.install_acp(".local/bin", "cursor-agent");
    let (mut view, mut composer) = windows(&rig);
    let folder = rig.root.join("work").to_string_lossy().into_owned();
    let files = rig.root.join("agent");
    let starts = || {
        fs::read_to_string(files.join("tool-starts"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let baseline = starts();
    for tag in 1..=4 {
        assert!(tools(&mut view, &folder, tag).rows.is_empty());
    }
    assert_eq!(starts(), baseline);
    // The usual composer, in a different window, requested skills from
    // Codex. Its answer cannot finish until the list below has returned.
    let gate = files.join("hold-tools");
    fs::write(&gate, "").unwrap();
    assert_eq!(
        composer.ask(Request::Commands {
            agent: "codex".into(),
            folder: folder.clone(),
            model: None
        }),
        None
    );
    until("Codex stopped before its reply", || {
        files.join("waiting-tools").exists()
    });
    assert!(tools(&mut view, &folder, 5).rows.is_empty());
    assert!(composer.now().commands.is_empty());
    fs::remove_file(gate).unwrap();
    composer.till("regular commands", |s| !s.commands.is_empty());
    let result = tools(&mut view, &folder, 6);
    assert!(
        includes(&result, "codex", "review", Kind::Skill),
        "{result:?}"
    );
    assert!(
        includes(&result, "codex", "stock", Kind::Server(Server::Ready)),
        "{result:?}"
    );
    assert!(includes(
        &result,
        "codex",
        "shop",
        Kind::Server(Server::Failed)
    ));
    assert_eq!(result.rows.len(), 4);
    let wire = serde_json::to_string(&result).unwrap();
    assert!(!wire.contains("private") && !wire.contains("Look at the changes"));
    assert!(
        tools(&mut view, &format!("{folder}/sub"), 7)
            .rows
            .is_empty()
    );
    assert_eq!(tools(&mut view, &folder, 8).rows, result.rows);
    assert_eq!(starts(), baseline + 1);
    assert!(view.now().rows.is_empty() && rig.hosts() == 0);
}

#[test]
fn active_agents_share_only_approved_status_and_command_names() {
    let rig = Rig::new("tools-chats", USUAL);
    let (mut claude, mut codex) = windows(&rig);
    let folder = rig.root.join("work").to_string_lossy().into_owned();
    let files = rig.root.join("agent");
    let baseline = fs::read_to_string(files.join("tool-starts"))
        .unwrap()
        .lines()
        .count();
    claude.begin(&rig, "claude");
    claude.send("c", "shop", true);
    let first = claude.answered("shop");
    assert_eq!(
        codex.ask(Request::New {
            chat: "other".into(),
            agent: "codex".into(),
            folder: folder.clone(),
            settings: Settings::default()
        }),
        None
    );
    codex.turn_to("other");
    codex.send("u", "site", true);
    let second = codex.answered("site");
    let result = tools(&mut claude, &folder, 1);
    assert!(
        includes(&result, "claude", "cart", Kind::Server(Server::Ready)),
        "{result:?}"
    );
    assert!(includes(&result, "claude", "review", Kind::Command));
    assert!(includes(
        &result,
        "codex",
        "stock",
        Kind::Server(Server::Ready)
    ));
    assert!(includes(&result, "codex", "review", Kind::Skill));
    for contents in [
        serde_json::to_string(&first.items),
        serde_json::to_string(&second.items),
        serde_json::to_string(&result),
    ] {
        assert!(!contents.unwrap().contains("private"));
    }
    assert_eq!(
        fs::read_to_string(files.join("tool-starts"))
            .unwrap()
            .lines()
            .count(),
        baseline + 2
    );
}
