//! All generated review prompts remain in an ordinary editable field.
use super::*;

fn codex(cx: &mut TestAppContext) -> Scene {
    let mut chat = row("a", 1, Status::Idle);
    chat.agent = "codex".into();
    let mut scene = Scene::new(cx, None, vec![chat]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.keys("cmd-shift-g");
    scene.changes(state());
    scene.diff("a.rs", "1");
    scene.asked();
    scene
}

#[gpui::test]
fn a_pending_file_selection_cannot_turn_into_a_review_attachment(cx: &mut TestAppContext) {
    let mut scene = codex(cx);
    scene.press("agent-review");
    scene.press("attach");
    scene.press("review-draft");
    assert_eq!(scene.field(), "/review");
    scene.chose_file("/w/shop/cart.txt");
    assert!(scene.desk(|d| d.draft().files.is_empty()));
    assert!(scene.sent().is_empty());
    scene.keys("cmd-l enter");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Send { chat, message, .. }
        if chat == "a" && message.text == "/review" && message.files.is_empty()))
    );
}

#[gpui::test]
fn the_agent_action_prepares_a_review_and_cannot_overwrite_another_draft(cx: &mut TestAppContext) {
    let mut scene = codex(cx);
    scene.press("agent-review");
    scene.press("review-draft");
    assert_eq!(scene.field(), "/review");
    assert!(scene.sent().is_empty());
    scene.keys("end");
    scene.write(" please");
    let draft = scene.field();
    scene.press("review-order");
    assert_eq!(scene.field(), draft);
    assert!(scene.sent().is_empty());
    scene.press("review-close");
    assert!(!scene.sees("review-draft"));
}

#[gpui::test]
fn another_agent_gets_the_selected_files_as_data_and_never_a_provider_command(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.press("agent-review");
    scene.press("review-draft");
    let text = scene.field();
    assert!(
        text.contains("a.rs") && text.contains("Cargo.lock"),
        "{text}"
    );
    assert!(!text.starts_with('/'));
    assert!(scene.sent().is_empty());
}

fn order_reply(scene: &mut Scene, prompt: String, answer: String) {
    let body = talk::Body::User(talk::Said {
        transition: None,
        text: prompt,
        files: vec![],
        mid: false,
        reached: talk::Reached::Taken,
        turn: Some("turn".into()),
    });
    let items = [body, talk::Body::Text { text: answer }]
        .into_iter()
        .enumerate()
        .map(|(i, body)| talk::Item {
            id: format!("r{i}"),
            at: 2 + i as u64,
            end: Some(4),
            over: i == 1,
            body,
        })
        .collect();
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items,
        head: Box::new(Head::default()),
    })]);
}

#[gpui::test]
fn the_guide_visits_only_versions_in_the_requested_comparison(cx: &mut TestAppContext) {
    let mut scene = codex(cx);
    scene.press("agent-review");
    scene.press("review-order");
    let prompt = scene.field();
    assert!(!prompt.is_empty());
    scene.keys("cmd-l enter");
    assert_eq!(scene.sent(), [(prompt.trim().to_owned(), false)]);
    assert!(scene.field().is_empty());
    let id = prompt
        .split("\"guide\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let answer = serde_json::json!({"guide":id,"steps":[{"file":2,"why":"begin with the test"}]})
        .to_string();
    let path =
        |scene: &Scene| scene.model(|m| m.checkout().unwrap().active.as_ref().map(|k| k.1.clone()));
    order_reply(&mut scene, "unrelated".into(), answer.clone());
    scene.press("guide-open");
    assert!(!scene.sees("guide-forward"));
    order_reply(&mut scene, prompt, answer);
    scene.press("guide-open");
    assert!(scene.sees("guide-forward"));
    assert_eq!(path(&scene).as_deref(), Some("b.rs"));
    scene.press("guide-forward");
    assert_eq!(path(&scene).as_deref(), Some("a.rs"));
    scene.press("guide-back");
    assert_eq!(path(&scene).as_deref(), Some("b.rs"));
    let mut next = state();
    next.work[1].version = "2".into();
    scene.changes(next);
    assert!(!scene.sees("guide-forward"));
    scene.press("agent-review");
    scene.press("guide-open");
    assert!(!scene.sees("guide-forward"));
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn a_catalogue_without_native_review_never_receives_the_command(cx: &mut TestAppContext) {
    let mut scene = codex(cx);
    let mut provider = agent("codex");
    provider.can.review = false;
    scene.hear(vec![Word::News(News::Agent(provider))]);
    scene.press("agent-review");
    scene.press("review-draft");
    assert!(scene.field().contains("a.rs"));
    assert!(!scene.field().starts_with('/'));
    assert!(scene.sent().is_empty());
}
