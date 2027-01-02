//! A frame between words can draw a different sidebar while replaying
//! the entire feed. On the next word the feed replays just its settled row.
use super::*;
use gpui::{AnyView, StyleRefinement, TextAlign, canvas, deferred};

#[derive(Clone, Copy)]
enum Sidebar {
    Titles(usize),
    Widths(usize),
    Buttons(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Pass {
    Normal,
    Deferred,
    Retry,
    NewFonts,
}

struct Shop {
    neighbour: Entity<Column>,
    sidebar: Sidebar,
    column: Entity<Column>,
    retry: bool,
}

struct Column {
    renders: usize,
    row: AnyView,
    deferred: bool,
}

#[derive(Default)]
struct Order {
    renders: usize,
    clicks: usize,
}

fn wrap(window: &Window, width: f32) -> gpui::WrappedLine {
    let text = "shop delivery";
    let run = window.text_style().to_run(text.len());
    window
        .text_system()
        .shape_text(text.into(), px(14.), &[run], Some(px(width)), None)
        .unwrap()
        .pop()
        .unwrap()
}

impl Sidebar {
    fn draw(self) -> impl IntoElement {
        let sidebar = div().size(px(100.));
        match self {
            Self::Titles(count) => sidebar.child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        for i in 0..count {
                            let name = format!("shop {i}");
                            let run = window.text_style().to_run(name.len());
                            window
                                .text_system()
                                .shape_line(name.into(), px(14.), &[run], None);
                        }
                    },
                )
                .size_full(),
            ),
            Self::Widths(count) => sidebar.child(
                canvas(
                    move |_, window, _| {
                        // The same word at several widths changes just the wrapped layouts.
                        for i in 0..count {
                            wrap(window, 40. + i as f32);
                        }
                    },
                    |_, _, _, _| {},
                )
                .size_full(),
            ),
            Self::Buttons(count) => sidebar.children((0..count).map(|i| {
                div()
                    .id(("shop", i))
                    .debug_selector(|| format!("shop-{i}"))
                    .size(px(20.))
                    .bg(test_look().side)
                    .on_click(|_, _, _| {})
            })),
        }
    }
}

impl Render for Shop {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let column = self.column.clone();
        let retry = self.retry;
        div()
            .flex()
            .child(
                self.neighbour
                    .clone()
                    .cached(StyleRefinement::default().size(px(30.))),
            )
            .child(self.sidebar.draw())
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let mut prepare = |window: &mut Window| {
                            let mut view = column
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .retain_children()
                                .into_any_element();
                            view.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
                            view
                        };
                        if retry {
                            // Like a list resolving a child's autoscroll request.
                            let _: Result<(), ()> = window.transact(|window| {
                                prepare(window);
                                Err(())
                            });
                        }
                        prepare(window)
                    },
                    |_, mut view, window, cx| view.paint(window, cx),
                )
                .size(px(100.)),
            )
    }
}

impl Render for Column {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        let row = self
            .row
            .clone()
            .cached(StyleRefinement::default().size_full())
            .retain_children();
        if self.deferred {
            deferred(row).into_any_element()
        } else {
            row.into_any_element()
        }
    }
}

impl Render for Order {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        // A retry can invalidate a view's drawing but must keep widget state.
        let focus = window.use_keyed_state("order-focus", cx, |window, cx| {
            let handle = cx.focus_handle();
            handle.focus(window, cx);
            handle
        });
        div()
            .id("order")
            .track_focus(focus.read(cx))
            .debug_selector(|| "order".into())
            .size_full()
            .bg(test_look().raised)
            .text_color(test_look().text)
            .on_click(cx.listener(|row, _, _, _| row.clicks += 1))
            .child(
                canvas(
                    |_, window, _| wrap(window, 100.),
                    |bounds, title, window, cx| {
                        title
                            .paint(bounds.origin, px(20.), TextAlign::Left, None, window, cx)
                            .unwrap();
                        let run = window.text_style().to_run("order".len());
                        let line =
                            window
                                .text_system()
                                .shape_line("order".into(), px(14.), &[run], None);
                        let origin = bounds.origin + point(px(0.), px(40.));
                        line.paint(origin, px(20.), TextAlign::Left, None, window, cx)
                            .unwrap();
                    },
                )
                .size_full(),
            )
    }
}

fn between_words(cx: &mut TestAppContext, before: Sidebar, after: Sidebar, pass: Pass) {
    let row = cx.new(|_| Order::default());
    let column = cx.new(|_| Column {
        renders: 0,
        row: row.clone().into(),
        deferred: pass == Pass::Deferred,
    });
    let outer = cx.new(|_| Column {
        renders: 0,
        row: column.clone().into(),
        deferred: false,
    });
    let neighbour = cx.new(|cx| Column {
        renders: 0,
        row: cx.new(|_| gpui::EmptyView).into(),
        deferred: false,
    });
    let (shop, cx) = cx.add_window_view(|_, _| Shop {
        neighbour: neighbour.clone(),
        sidebar: before,
        column: outer,
        retry: false,
    });
    let order = cx.debug_bounds("order").unwrap();
    let focus = cx.update(|window, cx| window.focused(cx)).unwrap();
    if pass == Pass::NewFonts {
        // Advance the actual window's font generation without a platform font fixture.
        cx.update(|window, _| window.text_system().add_fonts(Vec::new()).unwrap());
    }
    shop.update(cx, |shop, cx| {
        shop.sidebar = after;
        shop.retry = pass == Pass::Retry;
        cx.notify();
    });
    cx.run_until_parked();
    let columns = column.read_with(cx, |column, _| column.renders);
    let rows = row.read_with(cx, |row, _| row.renders);
    if pass != Pass::Retry {
        assert_eq!((columns, rows), (1, 1));
    }
    shop.update(cx, |shop, _| shop.retry = false);
    column.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(
        column.read_with(cx, |column, _| column.renders),
        columns + 1
    );
    assert_eq!(row.read_with(cx, |row, _| row.renders), rows);
    assert_eq!(neighbour.read_with(cx, |column, _| column.renders), 1);
    let painted = cx.update(|window, _| {
        window
            .painted_quads()
            .iter()
            .any(|q| q.background.as_solid() == Some(test_look().raised))
    });
    let position = cx.debug_bounds("order");
    let focused = cx.update(|window, _| focus.is_focused(window) && focus.is_rendered(window));
    cx.simulate_click(order.center(), Modifiers::default());
    assert_eq!(row.read_with(cx, |row, _| row.clicks), 1);
    assert_eq!(position, Some(order));
    assert!(painted);
    assert!(focused);
}

#[gpui::test]
fn a_retained_row_survives_fewer_lines_painted_before_the_feed(cx: &mut TestAppContext) {
    between_words(cx, Sidebar::Titles(3), Sidebar::Titles(0), Pass::Normal);
}

#[gpui::test]
fn a_retained_row_survives_fewer_wrap_widths_before_the_feed(cx: &mut TestAppContext) {
    between_words(cx, Sidebar::Widths(4), Sidebar::Widths(3), Pass::Normal);
}

#[gpui::test]
fn more_sidebar_buttons_leave_the_same_order_clickable(cx: &mut TestAppContext) {
    between_words(cx, Sidebar::Buttons(1), Sidebar::Buttons(3), Pass::Normal);
}

#[gpui::test]
fn a_deferred_order_keeps_its_own_click_between_words(cx: &mut TestAppContext) {
    between_words(cx, Sidebar::Buttons(1), Sidebar::Buttons(3), Pass::Deferred);
}

#[gpui::test]
fn an_unchanged_frame_between_words_keeps_the_settled_row(cx: &mut TestAppContext) {
    between_words(cx, Sidebar::Titles(1), Sidebar::Titles(1), Pass::Normal);
}

#[gpui::test]
fn retrying_prepaint_does_not_move_the_same_row_twice(cx: &mut TestAppContext) {
    between_words(cx, Sidebar::Buttons(1), Sidebar::Buttons(3), Pass::Retry);
}

#[gpui::test]
fn reloading_fonts_between_words_keeps_the_order_clickable(cx: &mut TestAppContext) {
    between_words(cx, Sidebar::Titles(3), Sidebar::Titles(0), Pass::NewFonts);
}
