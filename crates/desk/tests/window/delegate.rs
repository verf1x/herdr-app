use super::*;
use feed::lang::book as tr;

fn model_mention(scene: &mut Scene) {
    scene.write("@big:codex");
    scene.frame(220);
    scene.press("hint-0");
    scene.frame(220);
    assert!(scene.sees("delegate-review"));
    scene.press("delegate-add");
    scene.frame(220);
    assert!(scene.sees("inline: @big:codex"));
}

fn sends(scene: &mut Scene) -> Vec<Request> {
    scene
        .asked()
        .into_iter()
        .filter(|r| {
            matches!(
                r,
                Request::Send { .. }
                    | Request::Schedule { .. }
                    | Request::New { .. }
                    | Request::Pass { .. }
                    | Request::Set { .. }
            )
        })
        .collect()
}

#[gpui::test]
fn mention_previews_a_literal_command_and_places_only_text_in_the_draft(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    model_mention(&mut scene);
    assert!(sends(&mut scene).is_empty());
    assert_eq!(scene.desk(|d| d.settings()), Settings::default());
    let command = "kit new --report --agent codex --model big -";
    assert!(scene.field().contains(command));
    let task = "Check the literal $(cart) and 'orders'.";
    scene.write(task);
    let text = scene.field();
    assert!(text.ends_with(task));
    scene.keys("enter");
    let requests = sends(&mut scene);
    assert!(
        matches!(&requests[..],[Request::Send{chat,message,..}] if chat=="a" && message.text==text),
        "{requests:?}"
    );
}

#[gpui::test]
fn mention_keeps_the_file_first_and_cancelling_cannot_change_a_word(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.write("See @big");
    scene.hear(vec![Word::News(News::Found {
        folder: "/w/shop".into(),
        words: "big".into(),
        files: vec!["src/big.rs".into()],
    })]);
    scene.press("hint-1");
    scene.frame(220);
    scene.press("delegate-cancel");
    assert_eq!(scene.field(), "See @big");
    scene.keys("backspace");
    scene.write("g");
    scene.press("hint-0");
    assert_eq!(scene.field(), "See @src/big.rs ");
    assert!(sends(&mut scene).is_empty());
}

#[gpui::test]
fn a_new_access_level_or_missing_model_needs_another_selection(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    model_mention(&mut scene);
    let before = scene.field();
    let mut changed = row("a", 1, Status::Idle);
    changed.settings.access = Some(Access::Full);
    scene.rows(vec![changed], &[]);
    scene.keys("cmd-l enter");
    assert_eq!(scene.field(), before);
    assert!(sends(&mut scene).is_empty());
    assert!(scene.model(|m| {
        m.notice()
            .is_some_and(|n| n.body == tr::DELEGATE_ACCESS.get())
    }));
    scene.rows(vec![row("a", 1, Status::Idle)], &[]);
    let mut codex = agent("codex");
    codex.models.clear();
    scene.hear(vec![Word::News(News::Agent(codex))]);
    scene.keys("cmd-l enter");
    assert_eq!(scene.field(), before);
    assert!(sends(&mut scene).is_empty());
    assert!(scene.model(|m| {
        m.notice()
            .is_some_and(|n| n.body == tr::DELEGATE_UNAVAILABLE.get())
    }));
}

#[gpui::test]
fn no_fallback_to_more_powerful_modes_or_unsafe_catalogue_ids(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let mut codex = agent("codex");
    codex.acp = Some(Box::new(AcpInfo {
        modes: vec![Access::Full],
        install: String::new(),
        site: String::new(),
        minimum: String::new(),
        login: vec![],
        resume: vec![],
    }));
    scene.hear(vec![Word::News(News::Agent(codex))]);
    scene.write("@big:codex");
    scene.keys("enter");
    assert_eq!(scene.field(), "@big:codex");
    assert!(scene.model(|m| {
        m.notice()
            .is_some_and(|n| n.body == tr::DELEGATE_ACCESS.get())
    }));
    let mut unsafe_agent = agent("codex");
    unsafe_agent.models[0].id = "big;echo".into();
    scene.hear(vec![Word::News(News::Agent(unsafe_agent))]);
    scene.keys("cmd-a");
    scene.write("@big;echo:codex");
    scene.press("hint-0");
    assert_eq!(scene.field(), "@big;echo:codex");
    assert!(!scene.sees("delegate-review") && sends(&mut scene).is_empty());
}

#[gpui::test]
fn a_replaced_catalogue_while_reading_the_preview_cannot_insert_a_chip(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.write("@big:codex");
    scene.keys("enter");
    scene.frame(220);
    let mut codex = agent("codex");
    codex.models.clear();
    scene.hear(vec![Word::News(News::Agent(codex))]);
    scene.press("delegate-add");
    assert_eq!(scene.field(), "@big:codex");
    assert!(sends(&mut scene).is_empty());
}

#[gpui::test]
fn enter_on_an_unavailable_pair_does_not_send_it_as_an_ordinary_message(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.write("@absent:codex");
    scene.keys("enter");
    assert_eq!(scene.field(), "@absent:codex");
    assert!(sends(&mut scene).is_empty());
    assert!(scene.model(|m| {
        m.notice()
            .is_some_and(|n| n.body == tr::DELEGATE_UNAVAILABLE.get())
    }));
}
