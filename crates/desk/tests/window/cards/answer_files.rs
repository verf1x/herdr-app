//! A question's own attachments go only with its answer.
use super::*;
use talk::answer_files::WithFiles;

fn custom(texts: &[&str]) -> Ask {
    let mut ask = question("q", texts);
    let AskWhat::Questions { questions } = &mut ask.what else {
        unreachable!()
    };
    for question in questions {
        question.attachments = true;
    }
    ask
}

fn paths(scene: &mut Scene, names: &[&str]) {
    scene.press("answer-attach");
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(names.iter().map(PathBuf::from).collect()));
    scene.cx.run_until_parked();
    scene.frame(240);
}

fn replies(scene: &mut Scene) -> Vec<WithFiles> {
    scene
        .asked()
        .into_iter()
        .filter_map(|request| match request {
            Request::AnswerFiles { chat, reply } => {
                assert_eq!(chat, reply.expected.chat);
                Some(*reply)
            }
            Request::Answer { .. } | Request::Send { .. } => {
                panic!("a different answer left the window")
            }
            _ => None,
        })
        .collect()
}

const FIRST: &str = if cfg!(windows) {
    "C:/shop/first file.png"
} else {
    "/w/shop/first file.png"
};
const LAST: &str = if cfg!(windows) {
    "C:/shop/last.txt"
} else {
    "/w/shop/last.txt"
};

#[gpui::test]
fn an_unconfirmed_file_answer_keeps_the_words_but_requires_a_fresh_selection(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::with(cx, blocked(vec![custom(&["first"])]));
    paths(&mut scene, &[FIRST]);
    scene.write("read this");
    look_at_the_card();
    scene.press("next");
    assert_eq!(replies(&mut scene)[0].paths(), [FIRST]);
    no(&mut scene, Refusal::Unconfirmed);
    assert_eq!(scene.field(), "read this");
    assert!(!scene.sees("answer-file-0"));
    scene.keys("enter");
    assert_eq!(scene.field(), "read this");
    assert!(scene.answers().is_empty());
    assert!(replies(&mut scene).is_empty());
    paths(&mut scene, &[LAST]);
    scene.keys("enter");
    let sent = replies(&mut scene);
    assert_eq!(sent[0].paths(), [LAST]);
    assert_eq!(sent[0].answers["first"], ["read this"]);
}

#[gpui::test]
fn an_unconfirmed_earlier_file_is_reselected_from_the_final_choice(cx: &mut TestAppContext) {
    let mut ask = custom(&["first", "last"]);
    let AskWhat::Questions { questions } = &mut ask.what else {
        unreachable!()
    };
    questions[1].attachments = false;
    let mut scene = Scene::with(cx, blocked(vec![ask]));
    paths(&mut scene, &[FIRST]);
    scene.write("look here");
    scene.keys("enter");
    scene.frame(240);
    look_at_the_card();
    scene.press("option-0");
    assert_eq!(replies(&mut scene)[0].paths(), [FIRST]);
    let to = scene.last.get();
    scene.go(Page::New);
    scene.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::Unconfirmed),
    })]);
    scene.go(Page::Chat("a".into()));
    scene.frame(240);
    look_at_the_card();
    scene.press("option-0");
    assert!(replies(&mut scene).is_empty());
    scene.press("answer-replace-0");
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec![PathBuf::from(LAST)]));
    scene.cx.run_until_parked();
    scene.press("option-0");
    let sent = replies(&mut scene);
    assert_eq!(sent[0].paths(), [LAST]);
    assert_eq!(sent[0].files["first"], [LAST]);
    assert_eq!(sent[0].answers["first"], ["look here"]);
    assert_eq!(sent[0].answers["last"], ["red"]);
}

#[gpui::test]
fn separate_steps_keep_their_files_and_words_through_a_refusal(cx: &mut TestAppContext) {
    let ask = custom(&["first", "last"]);
    let mut scene = Scene::with(cx, blocked(vec![ask.clone()]));
    paths(&mut scene, &[FIRST, FIRST]);
    assert!(scene.sees("answer-file-0") && !scene.sees("answer-file-1"));
    look_at_the_card();
    scene.press("next");
    scene.frame(240);
    assert!(scene.sees("asks: last") && !scene.sees("answer-file-0"));
    assert!(replies(&mut scene).is_empty());
    paths(&mut scene, &[LAST]);
    scene.write("add this");
    look_at_the_card();
    scene.press("next");
    let sent = replies(&mut scene);
    assert_eq!(sent.len(), 1);
    let reply = &sent[0];
    assert_eq!(reply.expected.ask, ask);
    assert_eq!(reply.paths(), [FIRST, LAST]);
    assert_eq!(reply.files["first"], [FIRST]);
    assert_eq!(reply.files["last"], [LAST]);
    assert!(reply.answers["first"].is_empty());
    assert_eq!(reply.answers["last"], ["add this"]);
    assert!(scene.field().is_empty());
    scene.press("next");
    assert!(replies(&mut scene).is_empty());
    no(&mut scene, Refusal::FolderUnavailable);
    assert_eq!(scene.field(), "add this");
    assert!(scene.sees("answer-file-0"));
    assert!(replies(&mut scene).is_empty());
    scene.keys("enter");
    assert_eq!(replies(&mut scene), sent);
    no(&mut scene, Refusal::Restarting);
    assert_eq!(scene.field(), "add this");
    assert!(replies(&mut scene).is_empty());
}

#[gpui::test]
fn a_missing_earlier_file_can_be_replaced_from_a_choice_only_step(cx: &mut TestAppContext) {
    let mut ask = custom(&["first", "last"]);
    let AskWhat::Questions { questions } = &mut ask.what else {
        unreachable!()
    };
    questions[1].attachments = false;
    let mut scene = Scene::with(cx, blocked(vec![ask]));
    paths(&mut scene, &[FIRST]);
    scene.write("look here");
    scene.keys("enter");
    scene.frame(240);
    assert!(scene.sees("answer-replace-0") && !scene.sees("answer-attach"));
    look_at_the_card();
    scene.press("option-0");
    assert_eq!(replies(&mut scene)[0].paths(), [FIRST]);
    no(&mut scene, Refusal::FolderUnavailable);
    scene.press("answer-replace-0");
    scene.cx.simulate_path_prompt_response(|_| None);
    scene.cx.run_until_parked();
    assert!(scene.sees("answer-replace-0"));
    scene.press("answer-replace-0");
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec![PathBuf::from(LAST)]));
    scene.cx.run_until_parked();
    assert!(replies(&mut scene).is_empty());
    scene.press("option-0");
    let sent = replies(&mut scene);
    assert_eq!(sent[0].paths(), [LAST]);
    assert_eq!(sent[0].files["first"], [LAST]);
    assert_eq!(sent[0].answers["first"], ["look here"]);
    assert_eq!(sent[0].answers["last"], ["red"]);
}

#[gpui::test]
fn ordinary_attachments_are_left_alone_by_the_file_button_on_the_card(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, blocked(vec![custom(&["first"])]));
    paths(&mut scene, &[FIRST]);
    scene.write("keep this");
    let composer = scene.shell.read_with(&scene.cx, |s, _| s.composer.clone());
    composer.update(&mut scene.cx, |c, cx| c.attach(&[PathBuf::from(LAST)], cx));
    scene.cx.run_until_parked();
    scene.frame(240);
    look_at_the_card();
    scene.press("next");
    let sent = replies(&mut scene);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].paths(), [FIRST]);
    assert!(sent[0].answers["first"].is_empty());
    assert_eq!(scene.field(), "keep this");
    assert_eq!(
        composer.read_with(&scene.cx, |c, cx| c.draft(cx).files),
        [LAST]
    );
}

#[gpui::test]
fn the_picker_and_the_selection_do_not_follow_a_replacement_question(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, blocked(vec![custom(&["first"])]));
    scene.press("answer-attach");
    scene.write("waiting");
    scene.keys("enter");
    assert_eq!(scene.field(), "waiting");
    update(&mut scene, blocked(vec![custom(&["replacement"])]));
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec![PathBuf::from(FIRST)]));
    scene.cx.run_until_parked();
    scene.frame(240);
    assert!(scene.sees("asks: replacement") && !scene.sees("answer-file-0"));
    paths(&mut scene, &[LAST]);
    assert!(scene.sees("answer-file-0"));
    update(&mut scene, blocked(vec![custom(&["first"])]));
    assert!(!scene.sees("answer-file-0"));
    update(&mut scene, blocked(vec![question("q", &["first"])]));
    assert!(!scene.sees("answer-attach"));
    assert_eq!(scene.field(), "waiting");
    assert!(replies(&mut scene).is_empty());
}

#[gpui::test]
fn a_first_step_attachment_belongs_to_one_local_chat_only(cx: &mut TestAppContext) {
    let mut remote = row("c", 3, Status::Blocked);
    remote.folder = "hc://else/shop".into();
    remote.project = remote.folder.clone();
    let mut scene = Scene::new(
        cx,
        None,
        vec![
            row("a", 1, Status::Blocked),
            row("b", 2, Status::Blocked),
            remote,
        ],
    );
    let head = blocked(vec![custom(&["first"])]);
    for chat in ["c", "b", "a"] {
        scene.go(Page::Chat(chat.into()));
        scene.tell(chat, head.clone());
        assert_eq!(scene.sees("answer-attach"), chat != "c");
    }
    paths(&mut scene, &[FIRST]);
    scene.press("row-b");
    assert!(!scene.sees("answer-file-0"));
    scene.press("row-a");
    scene.frame(240);
    assert!(scene.sees("answer-file-0"));
    let mut changed = row("a", 1, Status::Blocked);
    changed.turn += 1;
    scene.rows(vec![changed], &[]);
    assert!(!scene.sees("answer-file-0"));
    assert!(replies(&mut scene).is_empty());
}

#[gpui::test]
fn a_pasted_picture_is_private_until_submitted_and_dropped_on_removal(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("pasted");
    let mut scene = Scene::new(
        cx,
        Some(dir.path().join("window.json")),
        vec![row("a", 1, Status::Blocked)],
    );
    scene.go(Page::Chat("a".into()));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(4, 3)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    let bytes = bytes.into_inner();
    scene
        .cx
        .write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            bytes.clone(),
        )));
    scene.tell("a", blocked(vec![custom(&["first"])]));
    assert!(!folder.exists());
    scene.press("answer-paste");
    scene.frame(240);
    let file = std::fs::read_dir(&folder)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    scene.press("answer-file-0");
    assert!(!file.exists() && !scene.sees("answer-file-0"));
    scene.press("answer-paste");
    scene.frame(240);
    look_at_the_card();
    scene.press("next");
    let sent = replies(&mut scene);
    assert_eq!(sent.len(), 1);
    let path = PathBuf::from(&sent[0].paths()[0]);
    assert_eq!(path.parent(), Some(folder.as_path()));
    update(&mut scene, Head::default());
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}

#[cfg(target_os = "linux")]
#[test]
fn wsl_answers_accept_only_the_current_distribution() {
    let dir = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .env("HOME", dir.path())
        .env("HERDR_APP_HOME", dir.path().join("app"))
        .env("HERDR_NATIVE_HOME", dir.path().join("engine"))
        .env("HC_SESSION", "test-wsl-answer")
        .env("WSL_DISTRO_NAME", "Shop")
        .args(["--exact", "cards::answer_files::wsl_answer", "--ignored"])
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
}

#[cfg(target_os = "linux")]
#[gpui::test]
#[ignore = "the parent test supplies a private WSL distribution"]
fn wsl_answer(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, blocked(vec![custom(&["first"])]));
    paths(&mut scene, &[r"\\wsl.localhost\Other\w\wrong.txt"]);
    assert!(!scene.sees("answer-file-0"));
    paths(&mut scene, &[r"\\wsl.localhost\Shop\w\shop\first file.png"]);
    assert!(scene.sees("answer-file-0"));
    scene.write("look here");
    look_at_the_card();
    scene.press("next");
    assert_eq!(replies(&mut scene)[0].paths(), [FIRST]);
}
