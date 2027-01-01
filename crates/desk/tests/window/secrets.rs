//! Use synthetic text, the test clipboard and a disposable destination.
use super::*;
use std::fs;
use std::path::Path;
use talk::secrets::{Card, Form, Notice, Step};

fn show(ticket: &str) -> Word {
    Word::News(News::Secret(Notice::Open(Box::new(Card {
        chat: "a".into(),
        turn: 7,
        opened: 1,
        agent: "claude".into(),
        ticket: ticket.into(),
        form: Form {
            names: vec!["SHOP".into(), "SITE".into()],
            purpose: "Try the cart".into(),
        },
    }))))
}

fn start(cx: &mut TestAppContext, root: &Path) -> Scene {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let work = root.join("shop");
    fs::create_dir(&work).unwrap();
    let mut chat = row("a", 1, Status::Working);
    chat.folder = work.to_str().unwrap().into();
    chat.project = chat.folder.clone();
    let mut scene = Scene::new(cx, Some(root.join("window.json")), vec![chat]);
    scene.go(Page::Chat("a".into()));
    scene.tell(
        "a",
        Head {
            status: Status::Working,
            ..Default::default()
        },
    );
    scene.write("normal draft");
    scene.hear(vec![show("first")]);
    scene.frame(650);
    assert!(scene.sees("private-request"));
    assert!(!scene.sees("private-form"));
    scene.asked();
    scene
}

fn choose(scene: &mut Scene, path: &Path) {
    scene.press("private-pick");
    assert!(scene.cx.did_prompt_for_new_path());
    scene
        .cx
        .simulate_new_path_selection(|_| Some(path.to_owned()));
    scene.frame(120);
}

fn action(scene: &mut Scene, want: Step) {
    let calls = scene.asked();
    assert_eq!(
        calls,
        [Request::Secret {
            ticket: "first".into(),
            step: want
        }]
    );
}

fn fill(scene: &mut Scene, path: &Path) {
    scene.press("private-request");
    assert!(scene.sees("private-form") && !scene.sees("private-save"));
    choose(scene, path);
    assert!(scene.sees("private-target"));
    scene.press("private-field-0");
    scene.write("example-value");
    scene.press("private-field-1");
    scene.write("cart");
}

fn confirm(scene: &mut Scene) -> u64 {
    scene.press("private-save");
    action(scene, Step::Claim);
    scene.last.get()
}

#[gpui::test]
fn the_private_card_writes_only_after_a_current_exclusive_receipt(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shop.env");
    let mut scene = start(cx, dir.path());
    scene.adapter(true);
    fill(&mut scene, &path);
    let tree = serde_json::to_string(&scene.tree()).unwrap();
    assert!(tree.contains("SHOP") && !tree.contains("example-value"));
    scene
        .cx
        .write_to_clipboard(gpui::ClipboardItem::new_string("kept".into()));
    scene.press("private-field-0");
    scene.keys("cmd-a cmd-c cmd-x");
    assert_eq!(
        scene
            .cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .as_deref(),
        Some("kept")
    );
    assert_eq!(scene.field(), "normal draft");
    let to = confirm(&mut scene);
    assert!(!path.exists());
    scene.hear(vec![Word::News(News::Reply {
        to: to + 30,
        error: None,
    })]);
    assert!(!path.exists());
    scene.hear(vec![Word::News(News::Reply { to, error: None })]);
    scene.frame(1000);
    assert_eq!(
        fs::read(&path).unwrap(),
        b"SHOP='example-value'\nSITE='cart'\n"
    );
    action(&mut scene, Step::Saved);
    assert!(!scene.sees("private-form") && !scene.sees("private-request"));
    assert_eq!(scene.field(), "normal draft");
    let settings = scene.model(|m| serde_json::to_string(&m.desk.kept).unwrap());
    assert!(!settings.contains("example-value") && !settings.contains("shop.env"));
}

#[gpui::test]
fn invalid_destinations_or_multiline_values_cannot_silently_change_the_result(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let mut scene = start(cx, dir.path());
    let path = dir.path().join("private.env");
    fs::write(&path, "keep").unwrap();
    scene.press("private-request");
    choose(&mut scene, &path);
    assert!(scene.sees("private-error") && !scene.sees("private-save"));
    choose(&mut scene, &dir.path().join("new.env"));
    scene.press("private-save");
    assert!(scene.sees("private-error"));
    scene.press("private-field-0");
    scene
        .cx
        .write_to_clipboard(gpui::ClipboardItem::new_string("first\nsecond".into()));
    scene.keys("cmd-v");
    scene.press("private-field-1");
    scene.write("sample");
    scene.press("private-save");
    assert!(scene.sees("private-error"));
    assert!(scene.asked().is_empty());
    scene.keys("escape");
    action(&mut scene, Step::Decline);
    assert!(!scene.sees("private-form"));
    assert_eq!(fs::read_to_string(path).unwrap(), "keep");
    assert!(!dir.path().join("new.env").exists());
    assert_eq!(scene.field(), "normal draft");
}

#[gpui::test]
fn a_withdrawal_mid_word_cannot_send_the_rest_to_the_chat(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut scene = start(cx, dir.path());
    scene.press("private-request");
    scene.press("private-field-0");
    scene.write("private");
    scene.hear(vec![Word::News(News::Secret(Notice::Closed {
        ticket: "first".into(),
    }))]);
    assert!(!scene.sees("private-form"));
    scene.write("suffix");
    scene.keys("enter");
    assert_eq!(scene.field(), "normal draft");
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn a_new_private_request_cannot_inherit_the_first_forms_contents_or_grant(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut scene = start(cx, dir.path());
    let path = dir.path().join("shop.env");
    fill(&mut scene, &path);
    let to = confirm(&mut scene);
    scene.hear(vec![
        Word::News(News::Secret(Notice::Closed {
            ticket: "first".into(),
        })),
        show("second"),
        Word::News(News::Reply { to, error: None }),
    ]);
    assert!(!scene.sees("private-form") && !path.exists());
    scene.frame(230);
    scene.press("private-request");
    choose(&mut scene, &path);
    scene.press("private-save");
    assert!(scene.sees("private-error") && scene.asked().is_empty());
    scene.hear(vec![Word::Away("offline".into())]);
    assert!(!scene.sees("private-form") && !path.exists() && scene.asked().is_empty());
}

#[gpui::test]
fn a_decline_a_lost_claim_and_a_late_conflict_never_overwrite_another_file(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let mut scene = start(cx, dir.path());
    scene.press("private-decline");
    action(&mut scene, Step::Decline);
    let path = dir.path().join("shop.env");
    for error in [Some(Refusal::Over), None] {
        scene.hear(vec![show("first")]);
        scene.frame(230);
        fill(&mut scene, &path);
        let to = confirm(&mut scene);
        if error.is_none() {
            fs::write(&path, "from another window").unwrap();
        }
        scene.hear(vec![Word::News(News::Reply { to, error })]);
        scene.frame(400);
        assert!(!scene.sees("private-form"));
        if error.is_some() {
            assert!(!path.exists() && scene.asked().is_empty());
        } else {
            assert_eq!(fs::read_to_string(&path).unwrap(), "from another window");
            action(&mut scene, Step::Decline);
        }
    }
}
