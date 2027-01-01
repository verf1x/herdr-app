// Single-page controls follow KirillSachkov/herdr-kit@0fe9b6676509f299e2064c234807dfd3fac2f44e
// (viewer.js and image-view.js, MIT, see licenses/herdr-kit-MIT.txt).
//! The pages of a PDF one under another. Those near the screen are drawn, away
//! from the window, as sharp as they are seen, and let go of when they are far.

use super::{foot, note};
use crate::changes::over;
use crate::{
    menu::links::{Asset, Verb},
    model::Model,
};
use feed::lang::book as tr;
use feed::look::Look;
use feed::{
    button,
    prints::{Print, bare},
    zoom::Zoom,
};
use gpui::prelude::*;
use gpui::{App, Entity, FocusHandle, MouseButton, MouseDownEvent, MouseUpEvent};
use gpui::{Context, RenderImage, Task, Window, div, img, px, size};
use gpui_base::{Scrollbar, VirtualListScrollHandle, v_virtual_list};
use papers::Pages;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

const WIDE: f32 = 1_100.;
const PAD: f32 = 14.;
/// Between two pages.
const GAP: f32 = 12.;
/// A panel that is pulled wider does not draw all pages anew at each point.
const STEP: f32 = 200.;
/// So many pages on each side of those on the screen are ready.
const NEAR: usize = 1;

fn resolution(panel_width: f32) -> (f32, u32) {
    let wide = (panel_width - PAD * 2.).clamp(40., WIDE);
    (wide, ((wide / STEP).ceil() * STEP * 2.) as u32)
}

type Drawn = (u32, Option<Arc<RenderImage>>);

pub struct Leaves {
    pages: Pages,
    path: PathBuf,
    model: Entity<Model>,
    focus: FocusHandle,
    single: Option<usize>,
    zoom: Zoom,
    width: f32,
    height: f32,
    drawn: HashMap<usize, Drawn>,
    wants: Vec<(usize, u32)>,
    scroll: VirtualListScrollHandle,
    _hears: Task<()>,
}

impl Leaves {
    pub fn new(
        mut pages: Pages,
        path: PathBuf,
        model: Entity<Model>,
        focus: FocusHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let _hears = Self::hear(&mut pages, cx);
        cx.on_release(|leaves, cx| {
            for image in leaves.drawn.drain().filter_map(|(_, d)| d.1) {
                cx.drop_image(image, None);
            }
        })
        .detach();
        Self {
            pages,
            path,
            model,
            focus,
            single: None,
            zoom: Zoom::default(),
            height: 0.,
            width: 0.,
            drawn: HashMap::new(),
            wants: vec![],
            scroll: VirtualListScrollHandle::new(),
            _hears,
        }
    }

    fn hear(pages: &mut Pages, cx: &mut Context<Self>) -> Task<()> {
        let (tell, told) = async_channel::unbounded();
        pages.start(super::preview_slots(cx), move |leaf| {
            let image = leaf.dots.map(|dots| bare(leaf.size, dots));
            _ = tell.try_send((leaf.page, (leaf.wide, image)));
        });
        cx.spawn(async move |leaves, cx| {
            while let Ok((page, drawn)) = told.recv().await {
                let took = leaves.update(cx, |leaves, cx| {
                    let old = leaves.drawn.insert(page, drawn);
                    if let Some(image) = old.and_then(|d| d.1) {
                        cx.drop_image(image, None);
                    }
                    cx.notify();
                });
                if took.is_err() {
                    return;
                }
            }
        })
    }

    /// The file has changed. The old pages stand until the new ones are drawn.
    pub fn take(&mut self, mut pages: Pages, cx: &mut Context<Self>) {
        self._hears = Self::hear(&mut pages, cx);
        self.pages = pages;
        self.single = self.single.filter(|&n| n < self.pages.sizes.len());
        self.zoom.reset();
        self.wants.clear();
        for drawn in self.drawn.values_mut() {
            drawn.0 = 0;
        }
        cx.notify();
    }

    pub fn fit(&mut self, width: f32, height: f32) {
        self.width = width;
        self.height = height;
    }

    /// How wide a page is, and in how many dots it is drawn.
    fn wide(&self) -> (f32, u32) {
        resolution(self.width)
    }

    fn seen(&self, sizes: &[gpui::Size<gpui::Pixels>]) -> Range<usize> {
        let place = self.scroll.base_handle();
        let top = -f32::from(place.offset().y);
        // Before the first frame: a page will be there.
        let bottom = top + f32::from(place.bounds().size.height).max(1.);
        let mut from = 0.;
        let shown = sizes.iter().map(|size| {
            let start = from;
            from += f32::from(size.height);
            from > top && start < bottom
        });
        let shown: Vec<bool> = shown.collect();
        let first = shown.iter().position(|s| *s).unwrap_or(0);
        first..first + shown[first..].iter().take_while(|s| **s).count()
    }

    fn see(&mut self, seen: Range<usize>, cx: &mut Context<Self>) {
        let dots = self.wide().1;
        let dots = if self.single.is_some() {
            dots.max(1000)
        } else {
            dots
        };
        let last = self.pages.sizes.len();
        let after = seen.end..(seen.end + NEAR).min(last);
        let before = seen.start.saturating_sub(NEAR)..seen.start;
        let near = before.start..after.end;
        let is_new = |n: &usize| self.drawn.get(n).is_none_or(|d| d.0 != dots);
        let wants = seen.chain(after).chain(before).filter(is_new);
        let wants: Vec<_> = wants.map(|n| (n, dots)).collect();
        if wants != self.wants {
            self.wants = wants.clone();
            self.pages.want(wants);
        }
        // A page takes some ten megabytes.
        let far: Vec<_> = self
            .drawn
            .keys()
            .filter(|n| !near.contains(n))
            .copied()
            .collect();
        for page in far {
            if let Some((_, Some(image))) = self.drawn.remove(&page) {
                cx.drop_image(image, None);
            }
        }
    }
}

impl Leaves {
    /// Use the bitmap already drawn by the PDF worker. Moving to a different
    /// page while its menu is up must not change what a command will copy.
    fn asset(&self, n: usize) -> Option<Asset> {
        let (width, image) = self.drawn.get(&n)?;
        if *width == 0 {
            return None;
        }
        let mut asset = Asset::new(self.path.to_string_lossy());
        let stem = self.path.file_stem()?.to_string_lossy();
        asset.suggested = Some(format!("{stem}-{}.png", n + 1));
        asset.rendered = Some(image.as_ref()?.clone());
        Some(asset)
    }

    pub fn copy(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(n) = self.single else { return false };
        if let Some(asset) = self.asset(n) {
            self.model.update(cx, |model, cx| {
                asset.action(Verb::Image).run(model, window, cx)
            });
        }
        true
    }

    fn set(&mut self, n: Option<usize>, cx: &mut Context<Self>) {
        self.zoom.reset();
        self.single = n;
        cx.notify();
    }

    /// The scroll handle stays with the list while one page is enlarged.
    pub fn turn(&mut self, step: i32, cx: &mut Context<Self>) -> bool {
        let Some(n) = self.single else { return false };
        if step == 0 {
            self.set(None, cx);
        } else if let Some(next) = n.checked_add_signed(step as isize)
            && next < self.pages.sizes.len()
        {
            self.set(Some(next), cx);
        }
        true
    }

    fn tools(&self, n: usize, look: Look, cx: &mut Context<Self>) -> gpui::Div {
        let action = |id: &'static str, icon: &str, label: &str, verb: Verb| {
            button((id, n).into(), icon, label, look)
                .debug_selector(move || format!("{id}-{n}"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |pages, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(asset) = pages.asset(n) {
                        pages.model.update(cx, |model, cx| {
                            asset.action(verb.clone()).run(model, window, cx)
                        });
                    }
                }))
        };
        div()
            .absolute()
            .bottom(px(6.))
            .right(px(6.))
            .flex()
            .p(px(2.))
            .gap(px(1.))
            .border_1()
            .border_color(look.border)
            .rounded(px(8.))
            .bg(look.over)
            .invisible()
            .group_hover("pdf-sheet", |s| s.visible())
            .child(action(
                "page-copy",
                "copy",
                tr::COPY_IMAGE.get(),
                Verb::Image,
            ))
            .child(action(
                "page-download",
                "download",
                tr::SAVE_TO_DOWNLOADS.get(),
                Verb::Download,
            ))
    }

    fn menu(&self, n: usize, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut App) {
        if let Some(asset) = self.asset(n) {
            asset.menu(&self.model, at, window, cx);
        }
    }

    fn one(&mut self, n: usize, look: Look, cx: &mut Context<Self>) -> gpui::Div {
        self.see(n..n + 1, cx);
        let room = size(
            (self.width - 2. * PAD).max(1.),
            (self.height - 2. * PAD - 30.).max(1.),
        );
        let leaf = self.drawn.get(&n);
        let print = leaf.and_then(|(_, image)| {
            let image = image.clone()?;
            let size = image.size(0);
            Some(Print {
                width: size.width.0 as f32,
                height: size.height.0 as f32,
                image,
                draws: false,
            })
        });
        let (body, zoom) = if let Some(print) = print {
            let lens = self.zoom.view(&print, room);
            let image = lens.image(print, "pdf-page", cx).on_mouse_up(
                MouseButton::Right,
                cx.listener(move |pages, e: &MouseUpEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    pages.menu(n, e.position, window, cx);
                }),
            );
            (image.into_any_element(), Some(lens.controls(look, cx)))
        } else if leaf.is_some() {
            (
                note(tr::THIS_PAGE_COULD_NOT_BE_DRAWN.get().into(), look).into_any_element(),
                None,
            )
        } else {
            (super::opening(look), None)
        };
        let turn = |id: &'static str, icon: &str, tip: &str, step| {
            button(id.into(), icon, tip, look)
                .debug_selector(move || id.into())
                .on_click(cx.listener(move |pages, _, window, cx| {
                    pages.focus.focus(window, cx);
                    pages.turn(step, cx);
                }))
        };
        let all = self.pages.sizes.len();
        let count = format!("{} {} {all}", n + 1, tr::OF.get());
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .debug_selector(move || format!("single-{n}"))
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(body),
            )
            .child(
                foot(look)
                    .px(px(6.))
                    .gap(px(2.))
                    .child(turn("page-all", "list", tr::ALL_PAGES.get(), 0))
                    .when(n > 0, |d| {
                        d.child(turn("page-prev", "chevron-left", tr::PREVIOUS.get(), -1))
                    })
                    .child(div().flex_1().min_w_0().truncate().child(count))
                    .when(n + 1 < all, |d| {
                        d.child(turn("page-next", "chevron-right", tr::NEXT_RESULT.get(), 1))
                    })
                    .children(zoom),
            )
    }
}

impl Render for Leaves {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        if let Some(n) = self.single {
            return self.one(n, look, cx);
        }
        let (wide, _) = self.wide();
        let high = |(w, h): &(f32, f32)| (h * wide / w.max(1.)).round();
        let sizes = self.pages.sizes.iter().map(high);
        let sizes = sizes.map(|high| size(px(0.), px(high + GAP)));
        let sizes: Rc<Vec<_>> = Rc::new(sizes.collect());
        let heights = sizes.clone();
        // The list draws its first page on every frame, too, to measure it: what
        // is on the screen is told by the scroll, not by what is asked to be drawn.
        self.see(self.seen(&sizes), cx);
        let list = v_virtual_list(
            cx.entity(),
            "leaves",
            sizes,
            move |leaves: &mut Self, range, _, cx| {
                let leaf = |n: usize| {
                    let image = leaves.drawn.get(&n).map(|d| d.1.clone());
                    let page = div()
                        .debug_selector(|| {
                            let is = matches!(image, Some(Some(_)));
                            format!("page-{n}{}", if is { "" } else { "-waits" })
                        })
                        .w(px(wide))
                        .h(heights[n].height - px(GAP))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(look.border)
                        .overflow_hidden()
                        .bg(look.hover)
                        .map(|page| match image {
                            Some(Some(image)) => {
                                let height = f32::from(heights[n].height) - GAP;
                                let tools = (wide >= 100. && height >= 58.)
                                    .then(|| leaves.tools(n, look, cx));
                                page.id(("page", n))
                                    .relative()
                                    .group("pdf-sheet")
                                    .cursor_pointer()
                                    .role(gpui::Role::Button)
                                    .aria_label(format!(
                                        "{} {} {}",
                                        n + 1,
                                        tr::OF.get(),
                                        leaves.pages.sizes.len()
                                    ))
                                    .on_click(cx.listener(move |pages, _, window, cx| {
                                        pages.focus.focus(window, cx);
                                        pages.set(Some(n), cx);
                                    }))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(
                                            move |pages, e: &MouseDownEvent, window, cx| {
                                                window.prevent_default();
                                                cx.stop_propagation();
                                                pages.menu(n, e.position, window, cx);
                                            },
                                        ),
                                    )
                                    .child(img(image).size_full())
                                    .children(tools)
                                    .into_any_element()
                            }
                            Some(None) => page
                                .p(px(PAD))
                                .child(note(tr::THIS_PAGE_COULD_NOT_BE_DRAWN.get().into(), look))
                                .into_any_element(),
                            None => page.into_any_element(),
                        });
                    div().w_full().flex().justify_center().child(page)
                };
                range.map(leaf).collect::<Vec<_>>()
            },
        );
        let count = tr::PAGES_COUNT.show(self.pages.sizes.len() as u64);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .debug_selector(|| "leaves".into())
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(list.track_scroll(&self.scroll).size_full())
                    .child(over(Scrollbar::vertical(&self.scroll))),
            )
            .child(
                foot(look)
                    .debug_selector(|| format!("pdf-count: {}", self.pages.sizes.len()))
                    .child(count),
            )
    }
}

#[test]
fn the_display_width_is_capped_and_rendering_moves_in_steps() {
    assert_eq!(resolution(28.), (40., 400));
    assert_eq!(resolution(428.), (400., 800));
    assert_eq!(resolution(429.), (401., 1200));
    assert_eq!(resolution(1920.), (1100., 2400));
}
