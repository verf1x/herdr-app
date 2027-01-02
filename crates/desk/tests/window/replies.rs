use super::*;
use gpui::{MouseButton, point, px};

fn select(scene: &mut Scene) {
    let at = |i, x| {
        let b = scene.shell.read_with(&scene.cx, |shell, cx| {
            shell
                .model
                .read(cx)
                .here()
                .unwrap()
                .feed
                .read(cx)
                .list()
                .bounds_for_item(i)
                .unwrap()
        });
        let left = b.left() + (b.size.width - b.size.width.min(px(feed::WIDTH))) / 2. + px(16.);
        point(left + px(x), b.top() + px(16.))
    };
    let from = at(0, -8.);
    let to = at(1, 200.);
    scene
        .cx
        .simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    scene
        .cx
        .simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    scene
        .cx
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    scene.cx.run_until_parked();
}

#[gpui::test]
fn selected_words_become_editable_lines_and_leave_attachments_alone(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![
            back::text("answer", "First **paragraph**.\n\nSecond line.\n\nMore."),
            back::text("next", "Another message."),
        ],
        head: Box::default(),
    })]);
    scene.press("attach");
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec!["/shop/plan.md".into()]));
    scene.cx.run_until_parked();
    scene.write("private draft");
    scene.frame(240);
    select(&mut scene);
    scene.press_right("message-menu-1");
    assert!(!scene.sees("quote-selection"));
    scene.keys("escape");
    select(&mut scene);
    scene.press_right("message-menu-0");
    scene.press("quote-selection");
    assert_eq!(
        scene.field(),
        "private draft\n\n> First paragraph.\n> \n> Second line.\n\n"
    );
    assert!(scene.sees("file: plan.md"));
    scene.write("My question");
    assert!(scene.field().ends_with("\n\nMy question"));
    assert!(scene.sent().is_empty());
}
