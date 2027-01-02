//! Mouse and stream updates around the reader's first unseen row.
use super::*;

fn divider(scene: &mut Scene, before: usize) -> gpui::Pixels {
    let b = scene
        .cx
        .debug_bounds("new-messages")
        .expect("visible divider");
    let row = scene
        .feed
        .read_with(&scene.cx, |f, _| f.list().bounds_for_item(before).unwrap());
    assert_eq!(b.top(), row.top());
    assert!(b.bottom() <= row.bottom());
    b.top()
}

fn add(scene: &mut Scene, n: usize, item: Item) {
    scene.hear(Update {
        items: vec![(n, item)],
        ..Update::default()
    });
}

fn wheel(scene: &mut Scene, by: f32) {
    scene.cx.simulate_event(gpui::ScrollEvent {
        position: point(px(300.), px(180.)),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(by))),
        ..Default::default()
    });
    scene.rest();
}

#[gpui::test]
fn selected_words_stay_above_the_first_new_paragraph_until_a_press(cx: &mut TestAppContext) {
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![said("u", "review"), text("r", "Read cart.")],
    );
    scene.head(Head {
        status: Status::Working,
        ..Head::default()
    });
    scene.select((1, 10.), (1, 10.), 1);
    assert!(
        scene
            .feed
            .read_with(&scene.cx, |f, _| f.list().is_following_tail())
    );
    assert_eq!(scene.select((1, 10.), (1, 10.), 2), "Read");
    assert!(
        !scene
            .feed
            .read_with(&scene.cx, |f, _| f.list().is_following_tail())
    );
    let top = scene.at(1, 0., 0.);
    let grow = |s: &mut Scene, more: &str| {
        s.hear(Update {
            grown: vec![Grown {
                place: 1,
                more: more.into(),
            }],
            ..Update::default()
        })
    };
    grow(&mut scene, " Another sentence.");
    assert!(!scene.sees("new-messages"));
    assert!(scene.sees("to-end"));
    grow(&mut scene, "\n\nNext paragraph.");
    let at = divider(&mut scene, 2);
    grow(&mut scene, "\n\nOne more.");
    assert_eq!(divider(&mut scene, 2), at);
    assert_eq!(scene.at(1, 0., 0.), top);
    let copy = scene.cx.update(gpui_base::TextSelection::selected_text);
    assert_eq!(copy.trim_end(), "Read");
    scene.click("to-end");
    assert!(!scene.sees("new-messages") && !scene.sees("to-end"));
    grow(&mut scene, "\n\nFollowing.");
    assert!(!scene.sees("new-messages"));
}

#[gpui::test]
fn the_line_survives_counting_earlier_items_but_never_a_replacement(cx: &mut TestAppContext) {
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![said("u", "review"), text("r", "Read cart.")],
    );
    wheel(&mut scene, 15.);
    add(&mut scene, 2, text("reply", "New answer."));
    let at = divider(&mut scene, 2);
    add(&mut scene, 3, text("later", "One more."));
    assert_eq!(divider(&mut scene, 2), at);
    scene.feed.update(&mut scene.cx, |f, cx| f.counted(600, cx));
    scene.rest();
    assert_eq!(divider(&mut scene, 2), at);
    scene.hear(Update {
        cut: Some(602),
        items: vec![(
            602,
            Item {
                at: AT + 1,
                ..text("reply", "Replacement")
            },
        )],
        ..Update::default()
    });
    assert!(!scene.sees("new-messages"));
    add(&mut scene, 603, text("new", "Next answer."));
    divider(&mut scene, 3);
    add(
        &mut scene,
        603,
        text("changed", "Same index, different reply."),
    );
    assert!(!scene.sees("new-messages"));
    add(&mut scene, 604, text("last", "Last answer."));
    divider(&mut scene, 4);
}

#[gpui::test]
fn folding_moves_the_line_to_the_run_and_the_wheel_clears_it_at_the_end(cx: &mut TestAppContext) {
    let command = |id| item(id, Body::Step(step(run(id), StepState::Done)));
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![said("u", "review"), command("check 1"), command("check 2")],
    );
    scene.head(Head {
        status: Status::Working,
        ..Head::default()
    });
    scene.click("steps: 2 steps");
    add(&mut scene, 3, command("check 3"));
    divider(&mut scene, 4);
    scene.click("steps: 3 steps");
    divider(&mut scene, 1);
    scene.click("steps: 3 steps");
    divider(&mut scene, 4);
    wheel(&mut scene, -100.);
    assert!(!scene.sees("new-messages") && !scene.sees("to-end"));
}

#[gpui::test]
fn a_hidden_reply_marks_its_beginning_without_changing_follow_mode(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![said("u", "review")]);
    scene
        .feed
        .update(&mut scene.cx, |f, cx| f.on_screen(false, cx));
    add(&mut scene, 1, text("reply", "Cart changes."));
    add(&mut scene, 2, text("later", "Delivery changes."));
    scene
        .feed
        .update(&mut scene.cx, |f, cx| f.on_screen(true, cx));
    scene.rest();
    divider(&mut scene, 1);
    assert!(
        scene
            .feed
            .read_with(&scene.cx, |f, _| f.list().is_following_tail())
    );
    wheel(&mut scene, -20.);
    assert!(!scene.sees("new-messages"));
}
