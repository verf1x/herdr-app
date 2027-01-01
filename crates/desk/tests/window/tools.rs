//! Read-only tool inventory from the agent cache.
use super::*;
use talk::tools::{Entry, Kind, List, Status as Service};

fn requested(scene: &mut Scene) -> u64 {
    let calls = scene.asked();
    let [Request::Tools { folder, tag }] = calls.as_slice() else {
        panic!("{calls:?}")
    };
    assert_eq!(folder, "/w/shop");
    *tag
}

fn reply(tag: u64, rows: Vec<Entry>) -> Word {
    Word::News(News::Tools(List {
        tag,
        rows,
        more: false,
    }))
}

fn entry(agent: &str, name: &str, kind: Kind) -> Entry {
    Entry {
        agent: agent.into(),
        name: name.into(),
        kind,
    }
}

#[gpui::test]
fn the_tools_panel_only_reads_the_cache_and_copies_one_selected_token(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.adapter(true);
    scene.write("reply");
    scene.asked();
    scene.press("preferences");
    scene.press("search-settings");
    scene.write("mcp");
    scene.press("settings-tools");
    let tag = requested(&mut scene);
    assert!(scene.sees("tools-loading"));
    scene.hear(vec![reply(
        tag,
        vec![
            entry("codex", "review", Kind::Skill),
            entry("claude", "tests", Kind::Command),
            entry("cursor", "stock", Kind::Server(Service::Login)),
            entry("codex", "TOKEN=private", Kind::Server(Service::Failed)),
            entry("unsafe/path", "private", Kind::Command),
        ],
    )]);
    assert!(scene.sees("tool-2") && !scene.sees("tool-3"));
    assert!(
        !serde_json::to_string(&scene.tree())
            .unwrap()
            .contains("private")
    );
    scene.press("tool-0");
    let clip = |scene: &mut Scene| {
        scene
            .cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .unwrap_or_default()
    };
    assert_eq!(clip(&mut scene), "$review");
    scene.spoken_click("Copy /tests · claude · Command");
    assert_eq!(clip(&mut scene), "/tests");
    scene.press("tools-search");
    scene.write("Нужен cursor MCP");
    assert!(!scene.sees("tool-0") && !scene.sees("tool-1"));
    scene.press("tool-2");
    assert_eq!(clip(&mut scene), "stock");
    scene.keys("escape");
    assert_eq!(scene.field(), "reply");
    assert!(scene.asked().is_empty());
}

#[gpui::test]
fn a_new_request_folder_or_disconnect_discards_previous_tool_replies(cx: &mut TestAppContext) {
    let mut row = row("a", 1, Status::Idle);
    let mut scene = Scene::three(cx);
    scene.asked();
    scene.press("preferences");
    scene.press("settings-tools");
    let first = requested(&mut scene);
    scene.press("tools-refresh");
    let second = requested(&mut scene);
    assert_ne!(first, second);
    let rows = || vec![entry("claude", "review", Kind::Command)];
    scene.hear(vec![reply(first, rows()), reply(second, vec![])]);
    assert!(scene.sees("tools-empty") && !scene.sees("tool-0"));
    scene.press("tools-refresh");
    let third = requested(&mut scene);
    scene.hear(vec![
        Word::Away("offline".into()),
        Word::Here,
        reply(third, rows()),
    ]);
    assert!(scene.sees("tools-unavailable") && !scene.sees("tool-0"));
    scene.press("tools-refresh");
    let fourth = requested(&mut scene);
    scene.hear(vec![reply(fourth, rows())]);
    assert!(scene.sees("tool-0"));
    row.folder = "/other/shop".into();
    row.project = row.folder.clone();
    scene.rows(vec![row], &[]);
    assert!(
        scene.sees("tools-unavailable") && !scene.sees("tool-0") && !scene.sees("tools-refresh")
    );
    scene.press("tools-close");
    assert!(over(&scene).is_none());
}

#[gpui::test]
fn search_reaches_every_reported_tool_without_drawing_every_row(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.asked();
    scene.press("preferences");
    scene.press("settings-tools");
    let tag = requested(&mut scene);
    let rows = (0..119)
        .map(|n| entry("codex", &format!("review-{n}"), Kind::Skill))
        .collect();
    scene.hear(vec![reply(tag, rows)]);
    assert!(scene.sees("tool-0") && !scene.sees("tool-40"));
    scene.press("tools-next");
    assert!(!scene.sees("tool-0") && scene.sees("tool-40"));
    scene.press("tools-prev");
    scene.press("tools-search");
    scene.write("review-118");
    assert!(!scene.sees("tools-next") && !scene.sees("tool-0"));
    scene.press("tool-118");
    assert!(scene.asked().is_empty());
}
