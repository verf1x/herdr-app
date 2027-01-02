use super::*;
use std::fs;
mod group;

fn home() -> (tempfile::TempDir, client::Home) {
    let temp = tempfile::tempdir().unwrap();
    let profile = client::Home::at(temp.path().join("profile")).unwrap();
    (temp, profile)
}

fn scratch(scene: &mut Scene) -> String {
    scene.press("folder");
    scene.press("no-project");
    scene.frame(440);
    let path = scene.desk(|d| d.kept.folder.clone());
    assert!(std::path::Path::new(&path).is_dir(), "scratch directory");
    assert!(!scene.sees("branch") && !scene.sees("checkout") && !scene.sees("previous-branch"));
    assert!(!scene.asked.borrow().iter().any(|r| matches!(
        r,
        Request::Project { .. }
            | Request::New { .. }
            | Request::Send { .. }
            | Request::Ahead { .. }
    )));
    path
}

#[gpui::test]
fn no_project_starts_in_its_own_folder_and_can_be_promoted_in_place(cx: &mut TestAppContext) {
    let (_temp, home) = home();
    let mut scene = Scene::new(cx, Some(home.path().join("window.json")), vec![]);
    let path = scratch(&mut scene);
    assert!(path.starts_with(&client::place::wire(&home.path().join("scratch"))));
    scene.hear(vec![Word::News(News::Projects(Projects {
        used: vec![("/w/shop".into(), feed::now())],
        ..Default::default()
    }))]);
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), path);
    scene.write("shopping list");
    scene.frame(600);
    assert!(
        !scene
            .asked
            .borrow()
            .iter()
            .any(|r| matches!(r, Request::Ahead { .. }))
    );
    scene.press("send");
    let messages = scene.asked();
    let chat = messages
        .into_iter()
        .find_map(|r| match r {
            Request::New { chat, folder, .. } if folder == path => Some(chat),
            _ => None,
        })
        .expect("the selected directory");
    scene.tell(&chat, Head::default());
    scene.frame(200);
    let file = std::path::Path::new(&path).join("list.txt");
    fs::write(&file, "coffee").unwrap();
    assert!(scene.desk(|d| d.projects().iter().all(|p| p.path != path)));
    let row_id: &'static str = format!("row-{chat}").leak();
    scene.press_right(row_id);
    scene.press("make-project");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r,Request::Project{path:p,turn:Turn::Add} if *p==path))
    );
    assert!(scene.desk(|d| d.projects().iter().any(|p| p.path == path)));
    assert_eq!(scene.desk(|d| d.open().unwrap().folder.clone()), path);
    scene.press_right(row_id);
    assert!(!scene.sees("make-project"));
    scene.keys("escape");
    scene.go(Page::New);
    assert_eq!(scene.desk(|d| d.kept.folder.clone()), path);
    assert_eq!(fs::read_to_string(file).unwrap(), "coffee");
}

#[gpui::test]
fn returning_to_a_private_draft_keeps_its_files_but_a_new_thread_gets_a_new_folder(
    cx: &mut TestAppContext,
) {
    let (_temp, home) = home();
    let settings = home.path().join("window.json");
    let mut scene = Scene::new(cx, Some(settings.clone()), vec![row("a", 1, Status::Idle)]);
    scene.go(Page::New);
    scene.asked();
    let first = scratch(&mut scene);
    let file = std::path::Path::new(&first).join("list.txt");
    fs::write(&file, "coffee").unwrap();
    scene.write("stock");
    scene.frame(600);
    let mut again = Scene::new(cx, Some(settings), vec![]);
    again.frame(500);
    assert_eq!(again.desk(|d| d.kept.folder.clone()), first);
    assert_eq!(again.field(), "stock");
    again.keys("enter");
    let session = again.desk(|d| d.open().unwrap().chat.clone());
    again.tell(&session, Head::default());
    again.go(Page::New);
    assert!(again.desk(|d| d.kept.folder.is_empty()));
    again.asked();
    let second = scratch(&mut again);
    assert_ne!(first, second);
    assert_eq!(fs::read_to_string(file).unwrap(), "coffee");
}

#[gpui::test]
fn a_profile_inside_a_repository_never_becomes_a_scratch_checkout(cx: &mut TestAppContext) {
    let (temp, home) = home();
    fs::create_dir(temp.path().join(".git")).unwrap();
    let mut scene = Scene::new(cx, Some(home.path().join("window.json")), vec![]);
    scene.press("folder");
    scene.press("no-project");
    scene.frame(440);
    assert!(scene.model(|m| m.notice().is_some()));
    assert!(scene.desk(|d| d.kept.folder.is_empty()));
    assert!(!home.path().join("scratch").exists());
    assert!(!scene.asked().iter().any(|r| matches!(
        r,
        Request::Project { .. } | Request::New { .. } | Request::Ahead { .. }
    )));
}
