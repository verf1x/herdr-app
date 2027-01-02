//! The first row of a long final answer is a reading position.
use super::*;

fn position(scene: &Scene) -> (usize, gpui::Pixels, bool) {
    scene.feed.read_with(&scene.cx, |f, _| {
        let at = f.list().logical_scroll_top();
        (at.item_ix, at.offset_in_item, f.list().is_following_tail())
    })
}

fn start(scene: &mut Scene) {
    scene
        .feed
        .update(&mut scene.cx, |f, _| f.hold_long_answers(true));
    scene.head(Head {
        status: Status::Working,
        ..Default::default()
    });
}

fn finish(scene: &mut Scene, at: usize, reply: Item) {
    scene.hear(Update {
        items: vec![(at, over(reply))],
        head: Some(Head::default()),
        ..Default::default()
    });
}

fn table() -> String {
    format!(
        "| Item | Price |\n|---|---|\n{}",
        "| Cart | 42 |\n".repeat(420)
    )
}

fn code() -> String {
    format!("```rust\n{}```", "let cart = 42;\n".repeat(420))
}

#[gpui::test]
fn the_first_answer_paragraph_survives_folding_a_long_table_code_and_a_reconnect(
    cx: &mut TestAppContext,
) {
    let before = vec![
        said("u", "review"),
        text("intro", "Looking at the shop."),
        item("step", Body::Step(step(run("check"), StepState::Done))),
        text("r", "Result"),
    ];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), before.clone());
    start(&mut scene);
    let response = text("details", &format!("{}\n\n{}", table(), code()));
    scene.hear(Update {
        items: vec![(4, response.clone())],
        ..Default::default()
    });
    assert!(position(&scene).2);
    finish(&mut scene, 4, response.clone());
    let first = position(&scene);
    assert_eq!(first, (2, px(0.), false));
    assert_eq!(
        scene
            .feed
            .read_with(&scene.cx, |f, _| f.rows().get(first.0).place),
        3
    );
    assert!(scene.sees("to-end"));
    let mut saved = before;
    saved.push(over(response));
    scene.feed.update(&mut scene.cx, |f, cx| {
        f.on_screen(false, cx);
        f.reconnect(saved.clone(), &Head::default(), cx);
        f.on_screen(true, cx);
    });
    scene.rest();
    assert_eq!(position(&scene), first);
    scene.feed.update(&mut scene.cx, |f, cx| {
        f.rewatch(30, saved, &Head::default(), cx)
    });
    scene.rest();
    assert_eq!(position(&scene), first);
    scene.click("to-end");
    assert!(position(&scene).2 && !scene.sees("to-end"));
}

#[gpui::test]
fn an_answer_beginning_with_a_large_code_block_or_table_starts_on_its_first_piece(
    cx: &mut TestAppContext,
) {
    for value in [
        code(),
        table(),
        "Long words in a single paragraph. ".repeat(600),
    ] {
        let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![said("u", "show")]);
        start(&mut scene);
        finish(&mut scene, 1, text("a", &value));
        assert_eq!(position(&scene), (1, px(0.), false));
        assert!(scene.sees("to-end"));
        scene.click("to-end");
        assert!(position(&scene).2);
    }
}

#[gpui::test]
fn short_answers_follow_and_reading_by_hand_is_never_repositioned(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![said("u", "show")]);
    start(&mut scene);
    finish(&mut scene, 1, text("one", "short"));
    assert!(position(&scene).2 && !scene.sees("to-end"));
    scene.hear(Update {
        items: vec![
            (2, said("u2", "again")),
            (3, text("two", &"Item.\n\n".repeat(110))),
        ],
        head: Some(Head {
            status: Status::Working,
            ..Default::default()
        }),
        ..Default::default()
    });
    scene.cx.simulate_event(gpui::ScrollEvent {
        position: point(px(300.), px(180.)),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(250.))),
        ..Default::default()
    });
    scene.rest();
    let read = position(&scene);
    assert!(!read.2 && read.0 > 5);
    finish(&mut scene, 3, text("two", &"Item.\n\n".repeat(155)));
    assert_eq!(position(&scene), read);
    scene.click("to-end");
    assert!(position(&scene).2);
}

#[gpui::test]
fn an_empty_continuation_does_not_replay_the_last_long_answer(cx: &mut TestAppContext) {
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![said("u", "show"), over(text("a", &table()))],
    );
    start(&mut scene);
    scene.head(Head::default());
    assert!(position(&scene).2 && !scene.sees("to-end"));
    // An actual completion can arrive before the idle head.
    scene.hear(Update {
        items: vec![(2, said("u2", "again")), (3, over(text("b", &code())))],
        head: Some(Head {
            status: Status::Working,
            ..Default::default()
        }),
        ..Default::default()
    });
    scene.head(Head::default());
    let top = position(&scene);
    assert!(!top.2 && scene.sees("to-end"));
    assert_eq!(
        scene
            .feed
            .read_with(&scene.cx, |f, _| f.rows().get(top.0).place),
        3
    );
}
