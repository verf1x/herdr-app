use super::*;
use talk::naming::{Outcome, Proposal};

fn preview(cx: &mut TestAppContext) -> Scene {
    let mut scene = Scene::with(cx, Head::default());
    let mut items = seek::turns(0, 3);
    let Body::User(last) = &mut items[4].body else {
        unreachable!()
    };
    last.files.push("/w/shop/private.md".into());
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items,
        head: Box::default(),
    })]);
    scene.asked();
    scene.keys("f2");
    assert!(scene.sees("title-preview") && !scene.sees("title-generate"));
    scene.press("title-preview");
    assert!(scene.sees("title-prompt"));
    assert!(scene.asked().is_empty());
    scene
}

fn start(scene: &mut Scene) -> (u64, Proposal) {
    scene.press("title-generate");
    assert!(!scene.sees("title-generate") && !scene.sees("title-accept"));
    let mut calls = scene.asked();
    assert_eq!(calls.len(), 1);
    let Request::SuggestTitle { ticket, proposal } = calls.pop().unwrap() else {
        panic!()
    };
    (ticket, *proposal)
}

fn answer(scene: &mut Scene, ticket: u64) {
    scene.hear(vec![Word::News(News::TitleSuggestion {
        ticket,
        result: Outcome::Suggested("Cart layout".into()),
    })]);
}

#[gpui::test]
fn the_preview_and_the_name_need_two_separate_confirmations(cx: &mut TestAppContext) {
    let mut scene = preview(cx);
    scene.press("title-model");
    scene.press("title-style");
    scene.write("Short");
    assert!(scene.asked().is_empty());
    let (ticket, proposal) = start(&mut scene);
    assert_eq!(proposal.target.chat, "a");
    assert_eq!(proposal.target.to.agent, "claude");
    assert_eq!(proposal.model, "small");
    assert_eq!(proposal.style, "Short");
    assert_eq!(proposal.subject, "Order 2");
    let prompt = proposal.prompt().unwrap();
    assert!(
        !prompt.contains("Order 1")
            && !prompt.contains("private")
            && !prompt.contains("Delivery day")
    );
    answer(&mut scene, ticket + 1);
    assert!(!scene.sees("title-accept"));
    answer(&mut scene, ticket);
    assert!(scene.sees("title-accept") && scene.asked().is_empty());
    scene.press("title-accept");
    assert_eq!(
        scene.asked(),
        [Request::RenameIf {
            expected: Box::new(proposal.target),
            name: "Cart layout".into()
        }]
    );
    scene.hear(vec![Word::News(News::Reply {
        to: scene.last.get(),
        error: None,
    })]);
    assert!(!scene.sees("rename"));
}

#[gpui::test]
fn a_missing_rename_request_does_not_report_a_concurrent_title_change(cx: &mut TestAppContext) {
    let mut scene = preview(cx);
    let (ticket, _) = start(&mut scene);
    answer(&mut scene, ticket);
    scene.press("title-accept");
    scene.hear(vec![Word::News(News::Reply {
        to: scene.last.get(),
        error: Some(Refusal::NotReceived),
    })]);
    assert!(scene.sees("rename") && scene.sees("notice: Couldn't rename it"));
    assert_eq!(
        scene.model(|m| m.notice().unwrap().body.clone()),
        "The engine did not receive the request. You can try again."
    );
}

#[gpui::test]
fn the_review_only_sends_the_edited_subject_and_never_takes_over_manual_typing(
    cx: &mut TestAppContext,
) {
    let mut scene = preview(cx);
    scene.keys("cmd-a");
    scene.write("A different excerpt");
    let (ticket, proposal) = start(&mut scene);
    assert_eq!(proposal.subject, "A different excerpt");
    scene.press("rename-field");
    scene.keys("cmd-a");
    scene.write("My title");
    answer(&mut scene, ticket);
    assert!(!scene.sees("title-accept"));
    scene.keys("enter");
    assert_eq!(
        scene.asked(),
        [Request::Rename {
            chat: "a".into(),
            name: "My title".into()
        }]
    );
}

#[gpui::test]
fn another_window_changing_the_name_invalidates_the_suggestion(cx: &mut TestAppContext) {
    let mut scene = preview(cx);
    let (ticket, _) = start(&mut scene);
    answer(&mut scene, ticket);
    assert!(scene.sees("title-accept"));
    let mut same = row("a", 1, Status::Idle);
    same.name_revision = 2;
    scene.rows(vec![same], &[]);
    assert!(!scene.sees("title-accept") && !scene.sees("title-generate"));
    assert!(scene.asked().is_empty());
}

#[gpui::test]
fn the_provider_is_never_installed_or_contacted_for_a_remote_rename(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let mut codex = agent("codex");
    codex.installed = false;
    scene.hear(vec![Word::News(News::Agent(codex))]);
    scene.keys("f2");
    assert!(scene.sees("rename") && !scene.sees("title-preview"));
    scene.keys("escape");
    scene.hear(vec![Word::News(News::Agent(agent("codex")))]);
    let mut remote = row("a", 1, Status::Idle);
    remote.folder = "hc://other/shop".into();
    scene.rows(vec![remote], &[]);
    scene.keys("f2");
    assert!(scene.sees("rename") && !scene.sees("title-preview"));
    assert!(
        scene
            .asked()
            .iter()
            .all(|r| !matches!(r, Request::SuggestTitle { .. } | Request::RenameIf { .. }))
    );
}

#[gpui::test]
fn closing_the_dialog_or_losing_the_reply_never_repeats_a_paid_request(cx: &mut TestAppContext) {
    let mut scene = preview(cx);
    let (ticket, _) = start(&mut scene);
    scene.hear(vec![Word::News(News::Reply {
        to: scene.last.get(),
        error: Some(Refusal::Restarting),
    })]);
    assert!(scene.sees("title-generate"));
    answer(&mut scene, ticket);
    assert!(!scene.sees("title-accept"));
    let (ticket, _) = start(&mut scene);
    scene.keys("escape");
    assert!(!scene.sees("rename"));
    scene.keys("f2");
    assert!(scene.sees("title-preview"));
    answer(&mut scene, ticket);
    assert!(!scene.sees("title-accept"));
    assert!(
        scene
            .asked()
            .iter()
            .all(|r| !matches!(r, Request::SuggestTitle { .. } | Request::RenameIf { .. }))
    );
}

#[gpui::test]
fn a_missing_or_ambiguous_title_catalogue_keeps_manual_rename(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let mut other = agent("other");
    other.can.titles = true;
    scene.hear(vec![Word::News(News::Agent(other.clone()))]);
    scene.asked();
    scene.keys("f2");
    assert!(scene.sees("rename") && !scene.sees("title-preview"));
    scene.keys("escape");
    let mut first = agent("codex");
    first.can.titles = false;
    scene.hear(vec![Word::News(News::Agent(first))]);
    scene.keys("f2");
    assert!(scene.sees("title-preview"));
    scene.keys("escape");
    other.can.titles = false;
    scene.hear(vec![Word::News(News::Agent(other))]);
    scene.keys("f2");
    assert!(scene.sees("rename") && !scene.sees("title-preview"));
    assert!(scene.asked().is_empty());
}
