use super::*;
use std::path::Path;

#[path = "../../support/repositories.rs"]
mod repositories;
use repositories::pair;

fn start(scene: &mut Scene) {
    scene.cx.update(|window, _| window.activate_window());
    scene.frame(100);
    scene.press("folder");
    scene.press("repositories");
}

fn select(scene: &mut Scene, paths: &[PathBuf]) {
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(paths.to_vec()));
    scene.cx.run_until_parked();
}

fn answer(scene: &mut Scene, name: &str) {
    scene.cx.simulate_prompt_answer(name);
    scene.frame(500);
}

fn open(scene: &mut Scene, home: &client::Home) -> String {
    scene.write("Check the two projects");
    start(scene);
    select(scene, &pair(home));
    assert!(!home.path().join("workspaces").exists());
    answer(scene, "Create worktrees");
    let root = scene.desk(|d| d.kept.folder.clone());
    assert!(root.starts_with(&client::place::wire(&home.path().join("workspaces"))));
    assert_eq!(scene.field(), "Check the two projects");
    assert!(!scene.sees("branch") && !scene.sees("checkout"));
    assert!(!scene.asked().iter().any(|r| matches!(
        r,
        Request::New { .. }
            | Request::Send { .. }
            | Request::Project { .. }
            | Request::Ahead { .. }
    )));
    scene.press("send");
    let chat = scene
        .asked()
        .into_iter()
        .find_map(|r| match r {
            Request::New { chat, folder, .. } if folder == root => Some(chat),
            _ => None,
        })
        .expect("one common root");
    scene.tell(&chat, Head::default());
    scene.frame(80);
    root
}

#[gpui::test]
fn the_agent_stays_in_the_common_folder_as_files_and_changes_switch_members(
    cx: &mut TestAppContext,
) {
    let (_temp, home) = home();
    let settings = home.path().join("window.json");
    let mut scene = Scene::new(cx, Some(settings.clone()), vec![]);
    let root = open(&mut scene, &home);
    let chat = scene.desk(|d| d.page.chat().unwrap().to_owned());
    let api = format!("{root}/api");
    let site = format!("{root}/site");
    scene.keys("cmd-shift-e");
    assert_eq!(scene.model(Model::root), Some(api.clone()));
    assert!(scene.sees("tree-name") && scene.sees("leaf-0"));
    scene.press("tree-name");
    scene.press("member-site");
    assert_eq!(scene.model(Model::root), Some(site.clone()));
    assert_eq!(scene.model(Model::home), Some(root.clone()));
    scene.press("changes-tab");
    scene.hear(vec![Word::News(News::Changes {
        folder: site.clone(),
        changes: Ok(Box::new(Changes {
            branch: Some("shop".into()),
            trees: vec![Tree {
                path: "/outside".into(),
                branch: Some("main".into()),
            }],
            ..Default::default()
        })),
    })]);
    assert!(scene.sees("tree") && !scene.sees("by-turn"));
    scene.press("tree");
    assert!(scene.sees("member-site") && !scene.sees("member-outside"));
    scene.press("member-api");
    assert_eq!(scene.model(Model::root), Some(api.clone()));
    assert_eq!(scene.model(Model::home), Some(root.clone()));
    assert_eq!(scene.desk(|d| d.open().unwrap().folder.clone()), root);
    let requests = scene.asked();
    for path in [&api, &site] {
        assert!(
            requests
                .iter()
                .any(|r| matches!(r,Request::Changes{folder} if folder==path))
        );
    }
    assert!(requests.iter().all(|r| !matches!(
        r,
        Request::New { .. } | Request::Send { .. } | Request::Ahead { .. }
    )));
    scene.frame(600);
    let mut restored = Scene::new(
        cx,
        Some(settings),
        vec![Row {
            folder: root.clone(),
            project: root.clone(),
            checkout: root.clone(),
            ..row(&chat, 1, Status::Idle)
        }],
    );
    restored.go(Page::Chat(chat.clone()));
    restored.tell(&chat, Head::default());
    if !restored.sees("changes") {
        restored.keys("cmd-shift-g")
    }
    assert_eq!(restored.model(Model::root), Some(api));
    restored.press("tree");
    restored.press("member-site");
    assert_eq!(restored.model(Model::root), Some(site));
}

#[gpui::test]
fn selecting_two_repositories_still_needs_a_fresh_confirmation(cx: &mut TestAppContext) {
    let (_temp, home) = home();
    let mut scene = Scene::new(cx, Some(home.path().join("window.json")), vec![]);
    let paths = pair(&home);
    scene.write("keep draft");
    start(&mut scene);
    select(&mut scene, &paths[..1]);
    select(&mut scene, &paths[1..]);
    answer(&mut scene, "Cancel");
    assert_eq!(scene.field(), "keep draft");
    assert!(!home.path().join("workspaces").exists());
    start(&mut scene);
    select(&mut scene, &paths);
    scene.cx.deactivate_window();
    answer(&mut scene, "Create worktrees");
    assert!(!home.path().join("workspaces").exists());
    assert!(scene.desk(|d| d.kept.folder.is_empty()));
    assert!(!scene.asked().iter().any(|r| matches!(
        r,
        Request::New { .. } | Request::Send { .. } | Request::Ahead { .. }
    )));
}

#[gpui::test]
fn a_late_lock_lists_what_remains_without_starting_or_replacing_the_draft(cx: &mut TestAppContext) {
    let (_temp, home) = home();
    let mut scene = Scene::new(cx, Some(home.path().join("window.json")), vec![]);
    let paths = pair(&home);
    scene.write("keep draft");
    start(&mut scene);
    select(&mut scene, &paths);
    let (_, details) = scene
        .cx
        .pending_prompt()
        .expect("confirm the branch and folders");
    let branch = details
        .split_whitespace()
        .find(|word| word.starts_with("herdr-"))
        .unwrap();
    assert!(details.contains("api") && details.contains("site") && details.contains("disk space"));
    let lock = paths[1]
        .join(".git/refs/heads")
        .join(format!("{branch}.lock"));
    fs::write(&lock, "occupied").unwrap();
    answer(&mut scene, "Create worktrees");
    let (_, details) = scene.cx.pending_prompt().expect("show incomplete checkout");
    assert!(details.contains("api  ·  Folder yes  ·  Branch yes  ·  Git yes"));
    assert!(details.contains("site  ·  Folder") && details.contains(branch));
    answer(&mut scene, "Close");
    assert_eq!(fs::read_to_string(lock).unwrap(), "occupied");
    assert_eq!(scene.field(), "keep draft");
    assert!(scene.desk(|d| d.kept.folder.is_empty()));
    assert!(!scene.asked().iter().any(|r| matches!(
        r,
        Request::New { .. } | Request::Send { .. } | Request::Ahead { .. }
    )));
}

#[gpui::test]
fn a_moved_member_does_not_redirect_files_to_an_unrelated_folder(cx: &mut TestAppContext) {
    let (_temp, home) = home();
    let mut scene = Scene::new(cx, Some(home.path().join("window.json")), vec![]);
    let root = open(&mut scene, &home);
    scene.keys("cmd-shift-e");
    scene.asked();
    let path = Path::new(&root).join("site");
    fs::rename(&path, Path::new(&root).join("retained")).unwrap();
    fs::create_dir(&path).unwrap();
    fs::write(path.join("private"), "do not use").unwrap();
    scene.press("tree-name");
    scene.press("member-site");
    scene.frame(120);
    assert_eq!(scene.model(Model::root), None);
    assert!(scene.model(|m| m.notice().is_some()));
    assert!(!scene.sees("leaf-0"));
    assert!(!scene.asked().iter().any(|r| matches!(
        r,
        Request::Follow { folder: Some(_) } | Request::Changes { .. }
    )));
}

#[gpui::test]
fn the_first_member_does_not_offer_review_to_an_agent_in_the_common_folder(
    cx: &mut TestAppContext,
) {
    let (_temp, home) = home();
    let paths = pair(&home);
    let plan =
        client::place::worktree::group::Plan::new(home.path(), "0123456789abcdef", &paths).unwrap();
    let roots = plan.create().unwrap();
    let (api, site) = (&roots[0], &roots[1]);
    for root in &roots {
        fs::write(Path::new(root).join("stock.txt"), "tea").unwrap();
    }
    let chat = |id: &str, folder: &str| Row {
        agent: "codex".into(),
        folder: folder.into(),
        checkout: folder.into(),
        project: folder.into(),
        ..row(id, 1, Status::Idle)
    };
    let mut scene = Scene::new(
        cx,
        Some(home.path().join("window.json")),
        vec![chat("a", plan.root()), chat("b", api)],
    );
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.keys("cmd-shift-g");
    for (select, root) in [
        (None, api),
        (Some("member-site"), site),
        (Some("member-api"), api),
    ] {
        if let Some(select) = select {
            scene.press("tree");
            scene.press(select);
        }
        assert_eq!(scene.model(Model::root).as_ref(), Some(root));
        scene.hear(vec![Word::News(News::Changes {
            folder: root.clone(),
            changes: Ok(Box::new(Changes {
                branch: Some(plan.branch().into()),
                work: vec![Changed {
                    path: "stock.txt".into(),
                    how: How::Changed,
                    added: 1,
                    removed: 1,
                    version: "1".into(),
                }],
                ..Default::default()
            })),
        })]);
        assert!(scene.sees("file-0"));
        assert!(!scene.sees("agent-review"), "member {select:?}");
        assert!(scene.field().is_empty());
    }
    // A different conversation works in this very checkout.
    scene.go(Page::Chat("b".into()));
    scene.tell("b", Head::default());
    scene.press("agent-review");
    scene.press("review-draft");
    assert_eq!(scene.field(), "/review");
    scene.keys("cmd-a backspace");
    scene.press("review-order");
    assert!(scene.field().contains("stock.txt"));
    scene.go(Page::Chat("a".into()));
    assert!(scene.field().is_empty());
    assert!(!scene.sees("agent-review") && !scene.sees("review-order"));
    assert!(scene.sent().is_empty());
}
