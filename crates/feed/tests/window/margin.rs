//! Count measurements in the same list that hosts the feed. A 200px
//! viewport holds twenty rows and has a 32-row margin on each side.
use super::*;
use gpui::{ListAlignment, ListState, ScrollDelta, ScrollEvent, list};

struct Sample {
    list: ListState,
    frames: Rc<RefCell<Vec<Vec<usize>>>>,
}
impl Render for Sample {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.frames.borrow_mut().push(vec![]);
        let frames = self.frames.clone();
        list(self.list.clone(), move |index, _, _| {
            frames.borrow_mut().last_mut().unwrap().push(index);
            div()
                .debug_selector(|| format!("sample-{index}"))
                .w_full()
                .h(px(10.))
                .into_any_element()
        })
        .w(px(380.))
        .h(px(200.))
    }
}

fn wheel(cx: &mut VisualTestContext, dy: f32) {
    cx.simulate_event(ScrollEvent {
        position: point(px(120.), px(140.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
        ..Default::default()
    });
    rest(cx);
}

fn rest(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
}

#[gpui::test]
fn the_margin_refills_in_portions_and_only_near_its_edge(cx: &mut TestAppContext) {
    for from_end in [true, false] {
        let list = ListState::new(1_000, ListAlignment::Top, px(0.)).with_paged_overdraw(
            1.6,
            0.6,
            20,
            std::time::Duration::from_secs(1),
        );
        if from_end {
            list.scroll_to_end();
        }
        let frames = Rc::new(RefCell::new(vec![]));
        let root = cx.add_window(|_, _| Sample {
            list: list.clone(),
            frames: frames.clone(),
        });
        let mut cx = VisualTestContext::from_window(root.into(), cx);
        rest(&mut cx);
        let draws = frames.take();
        let index = |i| if from_end { 999 - i } else { i };
        let direction = if from_end { 1. } else { -1. };
        let visible = |travel| if from_end { 980 - travel } else { travel };
        assert_eq!(list.item_count(), 1_000);
        assert_eq!(list.logical_scroll_top().item_ix, visible(0));
        let start = draws.iter().find(|f| !f.is_empty()).unwrap();
        assert_eq!(*start, (0..40).map(index).collect::<Vec<_>>());
        assert!(draws.iter().flatten().any(|&i| i == index(51)));
        assert!(!draws.iter().flatten().any(|&i| i == index(52)));
        assert_eq!(draws.last().unwrap().len(), 20);
        // 12 rows of the 32 remain, exactly the 0.6 screen reserve.
        wheel(&mut cx, direction * 200.);
        assert_eq!(list.logical_scroll_top().item_ix, visible(20));
        let draws = frames.take();
        assert!(draws.iter().all(|f| f.len() == 20), "{from_end} {draws:?}");
        // One more row triggers the next portion.
        wheel(&mut cx, direction * 10.);
        let draws = frames.take();
        assert_eq!(list.logical_scroll_top().item_ix, visible(21));
        assert_eq!(draws.iter().map(Vec::len).max(), Some(40));
        assert!(draws.iter().flatten().any(|&i| i == index(72)));
        assert!(!draws.iter().flatten().any(|&i| i == index(73)));
        // The measured stretch is still there after leaving and returning.
        let extent = list.max_offset_for_scrollbar().y;
        wheel(&mut cx, -direction * 210.);
        assert_eq!(list.logical_scroll_top().item_ix, visible(0));
        assert_eq!(list.max_offset_for_scrollbar().y, extent);
        assert_eq!(list.item_count(), 1_000);
        assert!(frames.take().iter().all(|f| f.len() == 20));
    }
}

#[gpui::test]
fn a_slow_row_leaves_the_rest_of_the_margin_for_the_next_frame(cx: &mut TestAppContext) {
    let list = ListState::new(1_000, ListAlignment::Top, px(0.)).with_paged_overdraw(
        1.6,
        0.6,
        20,
        std::time::Duration::ZERO,
    );
    let frames = Rc::new(RefCell::new(vec![]));
    let root = cx.add_window(|_, _| Sample {
        list,
        frames: frames.clone(),
    });
    let mut cx = VisualTestContext::from_window(root.into(), cx);
    rest(&mut cx);
    let draws = frames.take();
    assert!(draws.len() >= 4);
    for (n, frame) in draws.iter().filter(|v| !v.is_empty()).take(4).enumerate() {
        assert_eq!(frame.len(), 21);
        assert_eq!(frame[20], 20 + n);
    }
}

#[gpui::test]
fn the_first_wheel_stroke_can_pass_unmeasured_rows_and_reach_the_end(cx: &mut TestAppContext) {
    let list = ListState::new(1_000, ListAlignment::Top, px(0.))
        .with_paged_overdraw(1.6, 0.6, 20, std::time::Duration::ZERO)
        .with_estimated_height(px(10.));
    let frames = Rc::new(RefCell::new(vec![]));
    let root = cx.add_window(|_, _| Sample {
        list: list.clone(),
        frames: frames.clone(),
    });
    let mut cx = VisualTestContext::from_window(root.into(), cx);
    rest(&mut cx);
    let extent = || list.max_offset_for_scrollbar().y;
    assert_eq!(extent(), px(9_800.));
    assert!(frames.take().iter().flatten().all(|i| *i < 40));
    wheel(&mut cx, -8_000.);
    assert_eq!(list.logical_scroll_top().item_ix, 800);
    assert_eq!(extent(), px(9_800.));
    list.splice(1_000..1_000, 100);
    assert_eq!(extent(), px(10_800.));
    wheel(&mut cx, -3_000.);
    assert_eq!(list.logical_scroll_top().item_ix, 1_080);
    assert!(frames.take().iter().flatten().any(|i| *i == 1_099));
    wheel(&mut cx, 10_800.);
    assert_eq!(list.logical_scroll_top().item_ix, 0);
    assert_eq!(extent(), px(10_800.));
}

#[gpui::test]
fn the_next_wheel_stroke_fits_even_when_the_refill_is_slow(cx: &mut TestAppContext) {
    let list = ListState::new(1_000, ListAlignment::Top, px(120.)).with_paged_overdraw(
        1.6,
        0.6,
        20,
        std::time::Duration::ZERO,
    );
    list.scroll_to_end();
    let frames = Rc::new(RefCell::new(vec![]));
    let root = cx.add_window(|_, _| Sample {
        list: list.clone(),
        frames: frames.clone(),
    });
    let mut cx = VisualTestContext::from_window(root.into(), cx);
    cx.run_until_parked();
    let draws = frames.take();
    let first = draws.iter().find(|f| !f.is_empty()).unwrap();
    assert_eq!(first.len(), 32);
    let at = list.logical_scroll_top();
    let mut distance = 0;
    for direction in [1, -1] {
        for _ in 0..12 {
            distance += direction * 117;
            cx.simulate_event(ScrollEvent {
                position: point(px(120.), px(140.)),
                delta: ScrollDelta::Pixels(point(px(0.), px((direction * 117) as f32))),
                ..Default::default()
            });
            cx.run_until_parked();
            let top = list.logical_scroll_top();
            assert_eq!(
                px((top.item_ix * 10) as f32) + top.offset_in_item,
                px((9800 - distance) as f32)
            );
        }
    }
    assert_eq!(list.logical_scroll_top(), at);
}

#[gpui::test]
fn the_estimated_end_of_a_page_includes_the_last_real_row(cx: &mut TestAppContext) {
    for drag in [false, true] {
        let list = ListState::new(1_000, ListAlignment::Top, px(0.))
            .with_paged_overdraw(1.5, 0.6, 40, std::time::Duration::from_secs(1))
            .with_estimated_height(px(5.));
        let frames = Rc::new(RefCell::new(vec![]));
        let root = cx.add_window(|_, _| Sample {
            list: list.clone(),
            frames: frames.clone(),
        });
        let mut cx = VisualTestContext::from_window(root.into(), cx);
        rest(&mut cx);
        if drag {
            list.scrollbar_drag_started();
            let frozen = list.max_offset_for_scrollbar().y;
            list.set_offset_from_scrollbar(point(px(0.), -frozen));
            rest(&mut cx);
            assert_eq!(list.max_offset_for_scrollbar().y, frozen);
            list.scrollbar_drag_ended();
        } else {
            wheel(&mut cx, -50_000.);
        }
        assert_eq!(list.logical_scroll_top().item_ix, 980);
        assert!(frames.take().last().unwrap().contains(&999));
        wheel(&mut cx, 50.);
        assert_eq!(list.logical_scroll_top().item_ix, 975);
    }
}

#[gpui::test]
fn admitting_hidden_rows_for_selection_keeps_the_visible_row_under_the_pointer(
    cx: &mut TestAppContext,
) {
    let list = ListState::new(300, ListAlignment::Top, px(0.)).with_estimated_height(px(10.));
    let frames = Rc::new(RefCell::new(vec![]));
    let root = cx.add_window(|_, _| Sample {
        list: list.clone(),
        frames: frames.clone(),
    });
    let mut cx = VisualTestContext::from_window(root.into(), cx);
    rest(&mut cx);
    wheel(&mut cx, -1475.);
    let at = cx.debug_bounds("sample-153").unwrap();
    let height = list.max_offset_for_scrollbar().y;
    assert!(cx.debug_bounds("sample-0").is_none());
    list.set_paint_range(Some(0..300));
    rest(&mut cx);
    assert_eq!(cx.debug_bounds("sample-153"), Some(at));
    assert!(cx.debug_bounds("sample-0").unwrap().bottom() < at.top());
    assert!(cx.debug_bounds("sample-299").unwrap().top() > at.bottom());
    assert_eq!(list.max_offset_for_scrollbar().y, height);
    wheel(&mut cx, -29.);
    let after = cx.debug_bounds("sample-153").unwrap();
    assert_eq!(after.top(), at.top() - px(29.));
    list.set_paint_range(None);
    rest(&mut cx);
    assert_eq!(cx.debug_bounds("sample-153"), Some(after));
    assert!(cx.debug_bounds("sample-0").is_none());
    assert!(cx.debug_bounds("sample-299").is_none());
    assert_eq!(list.max_offset_for_scrollbar().y, height);
}

fn theme(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_base::init(cx);
        if std::env::var_os("HERDR_TEST_DARK").is_some() {
            Look::dark().install(cx);
        } else {
            Look::light().install(cx);
        }
    });
}

struct Paragraphs;

impl Render for Paragraphs {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        use gpui_base::text::TextView;
        // The middle paragraph paints last. The file's reading order is
        // still the order of its lines, including a backwards selection.
        div()
            .size_full()
            .child(gpui_base::TextSelectionLayer)
            .children([(0, "One"), (2, "Three"), (1, "Two")].map(|(i, text)| {
                div()
                    .absolute()
                    .left(px(30.))
                    .top(px(20. + 40. * i as f32))
                    .w(px(200.))
                    .child(TextView::markdown(text, text).selection_order((1 << 63) | i))
            }))
    }
}

#[gpui::test]
fn the_file_keeps_its_order_when_the_middle_paragraph_paints_last(cx: &mut TestAppContext) {
    theme(cx);
    let root = cx.add_window(|_, _| Paragraphs);
    let mut cx = VisualTestContext::from_window(root.into(), cx);
    rest(&mut cx);
    let first = point(px(30.), px(32.));
    let last = point(px(160.), px(112.));
    let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::default());
    for (from, to) in [(first, last), (last, first)] {
        cx.simulate_mouse_down(from, left, none);
        cx.simulate_mouse_move(to, left, none);
        cx.simulate_mouse_up(to, left, none);
        rest(&mut cx);
        let text = cx.update(gpui_base::TextSelection::selected_text);
        assert_eq!(
            text.split_whitespace().collect::<Vec<_>>(),
            ["One", "Two", "Three"]
        );
    }
}

struct Counter(usize);
impl Render for Counter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0 += 1;
        div().child("Adjacent paragraph")
    }
}

struct Ordered(Entity<Counter>);
impl Render for Ordered {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let text =
            gpui_base::text::TextView::markdown("read-me", "One two three").selection_order(1);
        div()
            .size_full()
            .child(gpui_base::TextSelectionLayer)
            .child(div().mt(px(20.)).ml(px(30.)).child(text))
            .child(
                self.0
                    .clone()
                    .cached(gpui::StyleRefinement::default().w(px(250.)).h(px(45.))),
            )
    }
}

#[gpui::test]
fn releasing_an_ordered_paragraph_leaves_its_cached_neighbour_alone(cx: &mut TestAppContext) {
    theme(cx);
    let count = cx.new(|_| Counter(0));
    let root = cx.add_window(|_, _| Ordered(count.clone()));
    let mut cx = VisualTestContext::from_window(root.into(), cx);
    rest(&mut cx);
    let first = point(px(30.), px(32.));
    let last = point(px(205.), px(32.));
    let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::default());
    cx.simulate_mouse_down(first, left, none);
    cx.simulate_mouse_move(last, left, none);
    rest(&mut cx);
    let before = count.read_with(&cx, |n, _| n.0);
    assert!(before > 0);
    cx.simulate_mouse_up(last, left, none);
    rest(&mut cx);
    assert_eq!(
        cx.update(gpui_base::TextSelection::selected_text)
            .trim_end(),
        "One two three"
    );
    assert_eq!(count.read_with(&cx, |n, _| n.0), before);
}

#[gpui::test]
fn the_default_list_keeps_twenty_pixels_per_wheel_line(cx: &mut TestAppContext) {
    let list = ListState::new(100, ListAlignment::Top, px(200.));
    let root = cx.add_window(|_, _| Sample {
        list: list.clone(),
        frames: Default::default(),
    });
    let mut cx = VisualTestContext::from_window(root.into(), cx);
    rest(&mut cx);
    cx.simulate_event(ScrollEvent {
        position: point(px(120.), px(140.)),
        delta: ScrollDelta::Lines(point(0., -3.)),
        ..Default::default()
    });
    rest(&mut cx);
    assert_eq!(list.scroll_px_offset_for_scrollbar().y, px(-60.));
}

#[gpui::test]
fn chat_wheel_lines_match_kit_and_pixel_scroll_stays_exact(cx: &mut TestAppContext) {
    // Markdown folds single newlines. Use enough separate paragraphs to
    // fill the test viewport and leave room for both wheel directions.
    let long = |id: &str| over(text(id, &"Words and words.\n\n".repeat(60)));
    let items = vec![said("u", "go"), long("a"), said("v", "more"), over(text("b", "Short answer.\n\n".repeat(6).as_str()))];
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    let size = scene.cx.update(|w, _| w.viewport_size());
    let position = point(size.width / 2., size.height / 2.);
    let list = scene.feed.read_with(&scene.cx, |f, _| f.list().clone());
    assert!(list.scroll_px_offset_for_scrollbar().y < px(-123.));
    // Virtualized rows can change the scrollbar estimate as they are measured.
    // Track a visible message through the wheel events instead.
    let start = scene.cx.debug_bounds("bubble-v").unwrap().top();
    let mut scroll = |delta| {
        scene.cx.simulate_event(ScrollEvent {
            position,
            delta,
            ..Default::default()
        });
        scene.rest();
        scene.cx.debug_bounds("bubble-v").unwrap().top() - start
    };
    assert_eq!(scroll(ScrollDelta::Lines(point(0., 3.))), px(63.));
    assert_eq!(scroll(ScrollDelta::Pixels(point(px(0.), px(60.)))), px(123.));
    assert_eq!(scroll(ScrollDelta::Lines(point(0., -3.))), px(60.));

    // The floating button owns clicks, but the chat still owns the wheel.
    let position = scene.cx.debug_bounds("to-end").unwrap().center();
    scene.cx.simulate_mouse_move(position, None, Modifiers::default());
    scene.rest();
    scene.cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., 3.)),
        ..Default::default()
    });
    scene.rest();
    let after = scene.cx.debug_bounds("bubble-v").unwrap().top();
    assert_eq!(after - start, px(123.));
}
