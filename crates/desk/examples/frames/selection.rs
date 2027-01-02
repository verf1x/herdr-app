//! Select across the page of 6,000 blocks, including the first frame
//! on which the current 300 blocks can all take part in the gesture.
use super::*;

pub(super) fn run(b: &mut Bench) {
    b.frame(|shell, cx| {
        shell
            .model
            .update(cx, |m, cx| m.open_file("b.md", None, None, cx))
    });
    b.cx.advance_clock(std::time::Duration::from_millis(400));
    for _ in 0..8 {
        b.timed(|_, window, cx| {
            window.simulate_next_frame(cx);
        });
    }
    b.see("page selection", "start");
    let button = gpui::MouseButton::Left;
    let down = b.timed(|_, window, cx| {
        let start = gpui::MouseDownEvent {
            button,
            position: point(px(757.), px(115.)),
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(start.to_platform_input(), cx);
    });
    let mut samples = Vec::new();
    for i in 0..100 {
        samples.push(b.timed(|_, window, cx| {
            window.simulate_next_frame(cx);
            let event = gpui::MouseMoveEvent {
                position: point(px(910.), px(171. + i as f32 * 5.)),
                pressed_button: Some(button),
                ..Default::default()
            };
            window.dispatch_event(event.to_platform_input(), cx);
        }));
        if i == 3 {
            b.see("page selection", "near");
        }
    }
    b.see("page selection", "end");
    b.tell(
        "starting a selection on a page",
        vec![down, samples.remove(0)],
        16.,
    );
    b.tell("dragging across a page", samples, 8.);
    let mut words = String::new();
    let release = b.timed(|_, window, cx| {
        let end = gpui::MouseUpEvent {
            button,
            click_count: 1,
            position: point(px(910.), px(666.)),
            ..Default::default()
        };
        window.dispatch_event(end.to_platform_input(), cx);
        words = gpui_base::TextSelection::selected_text(window, cx);
    });
    b.tell("releasing a selection on a page", vec![release], 16.);
    println!("selected {} bytes", words.len());
    assert!(words.split_whitespace().count() > 50);
}
