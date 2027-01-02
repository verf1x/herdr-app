use super::*;
use std::path::Path;
use talk::history::{Cursor, Read};

fn choose(scene: &mut Scene, want: &str) {
    let (_, warning) = scene.cx.pending_prompt().expect("explicit warning");
    assert!(warning.contains(want), "{warning}");
    scene.cx.simulate_prompt_answer("Choose file…");
    scene.cx.run_until_parked();
}

fn export(scene: &mut Scene, path: &Path) {
    scene.press_right("row-live");
    scene.press("export-thread");
    choose(scene, "secrets");
    assert!(scene.cx.did_prompt_for_new_path());
    scene
        .cx
        .simulate_new_path_selection(|_| Some(path.to_owned()));
    scene.cx.run_until_parked();
}

fn import(scene: &mut Scene, path: &Path) {
    scene.press("preferences");
    scene.press("settings-storage");
    scene.press("storage-import-thread");
    choose(scene, "reading and search");
    assert!(scene.cx.did_prompt_for_paths());
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec![path.to_owned()]));
    scene.cx.run_until_parked();
    scene.frame(200);
}

fn request(scene: &mut Scene) -> Read {
    scene
        .asked()
        .into_iter()
        .find_map(|r| match r {
            Request::History { chat, read } if chat == "live" => Some(read),
            _ => None,
        })
        .expect("one page, independent of the current viewport")
}

fn response(scene: &mut Scene, read: &Read, start: usize, text: &str, newer: usize) {
    let item = Item {
        id: format!("private-{start}"),
        at: start as u64 + 1,
        end: None,
        over: true,
        body: Body::Text {
            text: text.to_owned(),
        },
    };
    scene.hear(vec![Word::News(News::History {
        chat: "live".into(),
        ticket: read.ticket,
        page: Some(history::Page {
            start,
            items: vec![item],
            newer,
        }),
    })]);
}

#[gpui::test]
fn export_pages_do_not_move_the_reader_and_an_import_is_local_even_after_restart(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("shop.jsonl.gz");
    let profile = temp.path().join("window.json");
    let mut scene = Scene::new(
        cx,
        Some(profile.clone()),
        vec![row("live", 1, Status::Idle)],
    );
    scene.press("row-live");
    scene.tell("live", Head::default());
    scene.write("draft stays here");
    export(&mut scene, &file);
    let first = request(&mut scene);
    assert_eq!(first.cursor, Cursor::First);
    let rich = "Stock ![image](https://shop.invalid/cart.png)\n[read](file:///w/shop/cart.rs)";
    response(&mut scene, &first, 0, rich, 1);
    let second = request(&mut scene);
    assert!(matches!(&second.cursor,Cursor::After(key) if key.id=="private-0" && key.at==Some(1)));
    assert_ne!(first.ticket, second.ticket);
    assert!(!file.exists());
    response(&mut scene, &second, 1, "More stock", 0);
    assert!(file.is_file());
    assert_eq!(scene.field(), "draft stays here");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("live".into()));
    assert_eq!(item(&scene), None);
    scene.asked.take();
    import(&mut scene, &file);
    // Leaving the live thread stops exactly its subscription. Every other
    // request still has to pass the offline reader checks below.
    let stopped = scene
        .asked
        .borrow_mut()
        .extract_if(.., |r| matches!(r, Request::Unwatch {chat} if chat=="live"))
        .count();
    assert_eq!(stopped, 1);
    let id = scene.desk(|d| d.open().unwrap().chat.clone());
    assert!(snapshot::is_view(&id));
    assert!(scene.desk(|d| {
        let r = d.open().unwrap();
        r.folder.is_empty()
            && r.project.is_empty()
            && r.session.is_none()
            && r.live.is_none()
            && r.terminal.is_none()
    }));
    assert!(scene.sees("kit-snapshot") && scene.sees("archive-0"));
    assert_eq!(item(&scene).as_deref(), Some(rich));
    // The local reader ignores a conflicting row or payload from a live client.
    scene.rows(vec![row(&id, 4, Status::Working)], &[&id]);
    scene.tell(&id, Head::default());
    assert_eq!(item(&scene).as_deref(), Some(rich));
    assert!(scene.desk(|d| d.open().unwrap().folder.is_empty()));
    scene.keys("cmd-f");
    scene.write("stock");
    scene.frame(210);
    assert_eq!(
        scene.model(|m| m.seeks.as_ref().and_then(|s| s.places.clone())),
        Some(vec![0, 1])
    );
    scene.keys("escape");
    local(&mut scene);
    let saved = temp
        .path()
        .join("thread-views")
        .join(format!("{id}.jsonl.gz"));
    let stamp = saved.metadata().unwrap().modified().unwrap();
    import(&mut scene, &file);
    assert_eq!(
        scene.desk(|d| d
            .rows()
            .iter()
            .filter(|r| snapshot::is_view(&r.chat))
            .count()),
        1
    );
    assert_eq!(saved.metadata().unwrap().modified().unwrap(), stamp);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat(id.clone()));
    scene.frame(600);
    let settings = fs::read_to_string(&profile).unwrap();
    assert!(!settings.contains("shop.invalid"));
    let mut next = Scene::new(cx, Some(profile), vec![row("live", 1, Status::Idle)]);
    next.frame(200);
    assert_eq!(next.desk(|d| d.page.clone()), Page::Chat(id));
    assert_eq!(item(&next).as_deref(), Some(rich));
    local(&mut next);
    next.press("row-live");
    next.tell("live", Head::default());
    assert_eq!(next.field(), "draft stays here");
    assert!(next.model(|m| m.draft_target().is_some()));
    next.asked.take();
    next.keys("cmd-k");
    assert!(
        next.asked()
            .iter()
            .any(|r| matches!(r, Request::Past { .. }))
    );
}

#[gpui::test]
fn cancelled_and_stale_exports_never_write_a_partial_file(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("shop.jsonl.gz");
    let mut scene = Scene::new(
        cx,
        Some(temp.path().join("window.json")),
        vec![row("live", 1, Status::Idle)],
    );
    scene.press_right("row-live");
    scene.press("export-thread");
    scene.cx.simulate_prompt_answer("Cancel");
    scene.cx.run_until_parked();
    assert!(!scene.cx.did_prompt_for_new_path());
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::History { .. }))
    );
    export(&mut scene, &file);
    let first = request(&mut scene);
    response(&mut scene, &first, 0, "Stock", 1);
    let last = request(&mut scene);
    scene.rows(vec![row("live", 2, Status::Idle)], &[]);
    response(&mut scene, &last, 1, "New owner", 0);
    assert!(!file.exists());
    export(&mut scene, &file);
    let next = request(&mut scene);
    scene.hear(vec![Word::Away("break".into())]);
    response(&mut scene, &next, 0, "Late", 0);
    assert!(!file.exists());
}

const SHOP: &str = "kit-view-13ee75a88d8d5109c6050e94d88d5a59";
fn shop_source(root: &Path) -> std::path::PathBuf {
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;
    let path = root.join("Shop.jsonl.gz");
    let mut compressed = GzEncoder::new(Vec::new(), Compression::fast());
    compressed
        .write_all(
            br#"{"format":"herdr-thread-v1","messages":1,"title":"Shop"}
{"author":"person","text":"Hello","at":7}
"#,
        )
        .unwrap();
    fs::write(&path, compressed.finish().unwrap()).unwrap();
    path
}

fn remove_prompt(scene: &mut Scene) {
    scene.press_right("row-kit-view-13ee75a88d8d5109c6050e94d88d5a59");
    scene.press("remove-copy");
    let (_, warning) = scene.cx.pending_prompt().expect("explicit confirmation");
    assert!(
        warning.contains("Shop") && warning.contains(SHOP) && warning.contains("original"),
        "{warning}"
    );
}

#[gpui::test]
fn closing_cancel_and_restart_preserve_a_copy_until_explicit_removal(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let profile = root.join("window.json");
    let source = shop_source(root);
    let original = fs::read(&source).unwrap();
    let saved = root.join("thread-views").join(format!("{SHOP}.jsonl.gz"));
    let mut scene = Scene::new(cx, Some(profile.clone()), vec![]);
    import(&mut scene, &source);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat(SHOP.into()));
    let copy = fs::read(&saved).unwrap();
    remove_prompt(&mut scene);
    scene.cx.simulate_prompt_answer("Cancel");
    scene.cx.run_until_parked();
    scene.keys("cmd-w");
    assert!(scene.desk(|d| d.row(SHOP).is_none()));
    assert_eq!(fs::read(&saved).unwrap(), copy);
    scene.keys("cmd-shift-t");
    scene.frame(210);
    assert!(scene.sees("kit-snapshot"));
    remove_prompt(&mut scene);
    scene.cx.simulate_prompt_answer("Delete imported copy");
    scene.cx.run_until_parked();
    scene.frame(210);
    assert!(!saved.exists());
    assert_eq!(fs::read(&source).unwrap(), original);
    assert!(!scene.sees("kit-snapshot"));
    scene.keys("cmd-shift-t");
    assert!(scene.desk(|d| d.row(SHOP).is_none()));
    assert!(
        scene
            .asked()
            .iter()
            .all(|r| !format!("{r:?}").contains(snapshot::PREFIX))
    );
    drop(scene);
    let mut again = Scene::new(cx, Some(profile), vec![]);
    assert!(again.desk(|d| d.row(SHOP).is_none()));
    again.keys("cmd-shift-t");
    assert!(again.desk(|d| d.row(SHOP).is_none()));
    import(&mut again, &source);
    assert_eq!(again.desk(|d| d.page.clone()), Page::Chat(SHOP.into()));
    assert_eq!(fs::read(&saved).unwrap(), copy);
}

#[gpui::test]
fn removal_leaves_kit_views_and_a_changed_copy_untouched(cx: &mut TestAppContext) {
    let temp = fixture(2);
    let root = temp.path();
    let kit = root.join(snapshot::DIR).join(id(1));
    let before = fs::read(&kit).unwrap();
    let mut scene = Scene::new(cx, Some(root.join("window.json")), vec![]);
    scene.press_right("row-kit-view-00000000000000000000000000000001");
    assert!(!scene.sees("remove-copy"));
    scene.keys("escape");
    let source = shop_source(root);
    import(&mut scene, &source);
    let saved = root.join("thread-views").join(format!("{SHOP}.jsonl.gz"));
    remove_prompt(&mut scene);
    fs::write(&saved, b"changed").unwrap();
    scene.cx.simulate_prompt_answer("Delete imported copy");
    scene.cx.run_until_parked();
    scene.frame(220);
    assert_eq!(fs::read(&saved).unwrap(), b"changed");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat(SHOP.into()));
    assert_eq!(fs::read(&kit).unwrap(), before);
    local(&mut scene);
}
