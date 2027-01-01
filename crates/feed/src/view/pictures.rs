// Linked thumbnails follow KirillSachkov/herdr-kit@0fe9b6676509f299e2064c234807dfd3fac2f44e
// (prose.js, MIT, see licenses/herdr-kit-MIT.txt).
//! Pictures in their rows, and one of them large over the conversation.

use super::bits::*;
use super::*;
use crate::places::Picture;
use crate::prints::{Print, Prints, Room, Seen};
use gpui::{Animation, AnimationExt, FocusHandle, KeyBinding, actions, img, pulsating_between};

actions!(
    feed,
    [ClosePicture, EarlierPicture, LaterPicture, CopyPicture]
);

const GAP: f32 = 8.;
/// Beside and over a large picture.
const AROUND: (f32, f32) = (64., 110.);
const BAR: f32 = 48.;

pub(super) fn keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", ClosePicture, Some("Picture")),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-c"
            } else {
                "ctrl-c"
            },
            CopyPicture,
            Some("Picture"),
        ),
        KeyBinding::new("left", EarlierPicture, Some("Picture")),
        KeyBinding::new("right", LaterPicture, Some("Picture")),
    ]);
}

/// A picture to be drawn in a row.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Shot {
    path: String,
    /// The path as it was written.
    named: String,
    link: Option<String>,
    wide: Option<f32>,
}

impl Shot {
    pub(super) fn of(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            named: path.to_owned(),
            link: None,
            wide: None,
        }
    }

    pub(super) fn in_text(picture: &Picture, folder: &str) -> Self {
        Self {
            path: places::resolve(folder, &picture.path),
            named: picture.path.clone(),
            link: picture.link.clone(),
            wide: picture.wide,
        }
    }
}

/// The picture that lies over the conversation, among those of its row.
pub(super) struct Large {
    row: Vec<Shot>,
    n: usize,
    at: Time,
    focus: FocusHandle,
    back: Option<FocusHandle>,
    zoom: crate::zoom::Zoom,
}

/// The size of a picture that has so much room.
fn fit(print: &Print, wide: Option<f32>, room: f32, tall: f32) -> (f32, f32) {
    let width = wide.unwrap_or(print.width).min(room);
    let share = (width / print.width).min(tall / print.height);
    (print.width * share, print.height * share)
}

impl Feed {
    /// The width of the column of words.
    pub(super) fn column(&self) -> f32 {
        match self.page {
            Some(_) => f32::from(self.size.width) - page::LANE - page::END,
            None => f32::from(self.size.width).min(WIDTH) - 2. * SIDE,
        }
    }

    /// Pictures side by side. `at`: the time of what they stand in.
    pub(super) fn shots(
        &self,
        row: Vec<Shot>,
        at: Time,
        tall: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.shots_in(self.column(), row, at, tall, cx)
    }

    pub(super) fn shots_in(
        &self,
        column: f32,
        row: Vec<Shot>,
        at: Time,
        tall: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let across = if column < 480. { 2 } else { 3 }.min(row.len()).max(1);
        // Whole points, or the last one of a row falls to the next.
        let room = ((column - GAP * (across - 1) as f32) / across as f32).floor();
        let row = Arc::new(row);
        let all = (0..row.len()).map(|n| self.shot(&row, n, at, (room, tall), cx));
        let all: Vec<_> = all.collect();
        div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(px(GAP))
            .children(all)
            .into_any_element()
    }

    /// What a step made or looked at.
    pub(super) fn made(&self, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let Body::Step(step) = &item.body else {
            return div().into_any_element();
        };
        let tall = if step.pictures.len() > 1 { 190. } else { 420. };
        let row = step.pictures.iter().map(|p| Shot::of(p)).collect();
        let row = self.shots(row, item.at, tall, cx);
        div().py(px(6.)).child(row).into_any_element()
    }

    pub(super) fn shot(
        &self,
        row: &Arc<Vec<Shot>>,
        n: usize,
        at: Time,
        (room, tall): (f32, f32),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (look, shot) = (Look::of(cx), &row[n]);
        match Prints::see(&shot.path, at, Room::Row, cx) {
            Seen::Here(print) => {
                let (w, h) = fit(&print, shot.wide, room, tall);
                let row = row.clone();
                let tools = (w >= 100. && h >= 58.).then(|| {
                    let action = |id: &'static str, icon: &str, label: &str, what| {
                        let path = shot.path.clone();
                        button(id.into(), icon, label, look)
                            .debug_selector(move || format!("{id}-{n}"))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(FeedEvent::Picture(path.clone(), what));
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
                        .group_hover("shot", |s| s.visible())
                        .child(action(
                            "shot-copy",
                            "copy",
                            tr::COPY_IMAGE.get(),
                            PictureAction::Copy,
                        ))
                        .child(action(
                            "shot-download",
                            "download",
                            tr::SAVE_TO_DOWNLOADS.get(),
                            PictureAction::Download,
                        ))
                });
                div()
                    .id(named(&shot.path, &format!("shot-{at}-{n}")))
                    .group("shot")
                    .relative()
                    .flex_none()
                    .child(img(print.image).size_full().rounded(px(9.)))
                    .children(tools)
                    .on_mouse_up(
                        gpui::MouseButton::Right,
                        Self::picture_menu(shot.path.clone(), shot.link.clone(), cx),
                    )
                    .debug_selector(|| format!("shot-{n}"))
                    .role(if shot.link.is_some() {
                        gpui::Role::Link
                    } else {
                        gpui::Role::Button
                    })
                    .aria_label(shot.named.clone())
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(9.))
                    .cursor_pointer()
                    // Preserve the focus to return to when the gallery closes.
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |feed, event, window, cx| {
                        if let Some(link) = &row[n].link {
                            feed.follow(link, event, cx);
                        } else {
                            feed.enlarge(row.to_vec(), n, at, window, cx);
                        }
                    }))
                    .into_any_element()
            }
            Seen::Coming => {
                let breath = Animation::new(Duration::from_millis(1600));
                let breath = breath.repeat().with_easing(pulsating_between(0.4, 1.));
                let pending = div()
                    .debug_selector(|| format!("waiting-for-picture-{n}"))
                    .w(px(room.min(320.)))
                    .h(px(tall.min(200.)))
                    .rounded(px(9.))
                    .bg(look.raised);
                if cx.reduce_motion() {
                    return pending.into_any_element();
                }
                pending
                    .with_animation(
                        named(&shot.path, &format!("wait-{at}-{n}")),
                        breath,
                        |d, share| d.opacity(share),
                    )
                    .into_any_element()
            }
            Seen::None => {
                let words = tr::THERE_IS_NO_PICTURE.get();
                let words = format!("{words} {}", shot.named);
                small(look)
                    .debug_selector(|| format!("missing-picture: {}", shot.named))
                    .max_w(px(room))
                    .child(words)
                    .into_any_element()
            }
        }
    }

    fn enlarge(
        &mut self,
        row: Vec<Shot>,
        n: usize,
        at: Time,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = cx.focus_handle();
        let back = window.focused(cx);
        focus.focus(window, cx);
        self.large = Some(Large {
            row,
            n,
            at,
            focus,
            back,
            zoom: Default::default(),
        });
        cx.notify();
    }

    pub fn close_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(back) = self.large.take().and_then(|l| l.back) {
            back.focus(window, cx);
        }
        cx.notify();
    }

    fn leaf(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some(large) = &mut self.large {
            let to = large.n.saturating_add_signed(by);
            let n = to.min(large.row.len() - 1);
            if n != large.n {
                large.zoom.reset();
                large.n = n;
            }
            cx.notify();
        }
    }

    /// The path of the picture that is shown large, and its place in the row.
    pub fn enlarged(&self) -> Option<(&str, usize)> {
        let large = self.large.as_ref()?;
        Some((&large.row[large.n].path, large.n))
    }

    pub(super) fn large(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (look, large) = (Look::of(cx), self.large.as_ref()?);
        let shot = &large.row[large.n];
        // The one of the row stands until the whole one is read.
        let mut seen = Prints::see(&shot.path, large.at, Room::Whole, cx);
        if !matches!(seen, Seen::Here(_)) {
            seen = Prints::see(&shot.path, large.at, Room::Row, cx);
        }
        let room = f32::from(self.size.width) - AROUND.0;
        let tall = f32::from(self.size.height) - AROUND.1;
        let mut controls = None;
        let picture = match seen {
            Seen::Here(print) => {
                let lens = large
                    .zoom
                    .view(&print, gpui::size(room.max(40.), tall.max(40.)));
                controls = Some(lens.controls(look, cx));
                let path = shot.path.clone();
                lens.image(print, "large-picture", cx)
                    .on_mouse_up(
                        gpui::MouseButton::Right,
                        cx.listener(move |_, e: &gpui::MouseUpEvent, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            cx.emit(FeedEvent::Picture(
                                path.clone(),
                                PictureAction::Menu(e.position),
                            ));
                        }),
                    )
                    .into_any_element()
            }
            Seen::Coming => div().into_any_element(),
            Seen::None => {
                let words = tr::THERE_IS_NO_PICTURE.get();
                let words = format!("{words} {}", shot.named);
                small(look).child(words).into_any_element()
            }
        };
        let many = large.row.len() > 1;
        let count = many.then(|| {
            let words = format!("{} {} {}", large.n + 1, tr::OF.get(), large.row.len());
            small(look)
                .debug_selector(|| format!("picture: {words}"))
                .px(px(6.))
                .child(words)
        });
        let path = shot.path.clone();
        let copy = |id: &'static str, glyph: &str, label: &str, verb: PictureAction| {
            let path = path.clone();
            button(id.into(), glyph, label, look)
                .debug_selector(move || id.into())
                .on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(FeedEvent::Picture(path.clone(), verb))),
                )
        };
        let wide = room > 446.;
        let save = wide.then(|| {
            copy(
                "large-download",
                "download",
                tr::SAVE_TO_DOWNLOADS.get(),
                PictureAction::Download,
            )
        });
        let pixels = wide.then(|| {
            copy(
                "large-copy",
                "copy",
                tr::COPY_IMAGE.get(),
                PictureAction::Copy,
            )
        });
        let more = button("large-more".into(), "more", tr::FILE_ACTIONS.get(), look)
            .debug_selector(|| "large-more".into())
            .on_click(cx.listener(|feed, event: &gpui::ClickEvent, _, cx| {
                if let Some((path, _)) = feed.enlarged() {
                    cx.emit(FeedEvent::Picture(
                        path.to_owned(),
                        PictureAction::Menu(event.position()),
                    ));
                }
            }));
        let tip = tr::OPEN_IN_HERDR.get();
        let open = button("large-open".into(), "panel-right", tip, look)
            .debug_selector(|| "large-open".into())
            .on_click(cx.listener(move |feed, _, window, cx| {
                feed.close_picture(window, cx);
                cx.emit(FeedEvent::Open(crate::places::Place::file(
                    path.clone(),
                    None,
                )));
            }));
        let close = button("large-close".into(), "x", tr::CLOSE.get(), look)
            .debug_selector(|| "large-close".into())
            .on_click(cx.listener(|feed, _, window, cx| feed.close_picture(window, cx)));
        let side = |id: &'static str, mark, tip: &str, by: isize| {
            let at = large.n as isize + by;
            let round = button(id.into(), mark, tip, look)
                .debug_selector(|| id.into())
                .size(px(36.))
                .rounded_full()
                .border_1()
                .border_color(look.border)
                .bg(look.over)
                .shadow_md()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |feed, _, _, cx| feed.leaf(by, cx)));
            let place = div().absolute().top_0().bottom_0().flex().items_center();
            (0..large.row.len() as isize)
                .contains(&at)
                .then(|| place.child(round))
        };
        let (left, right) = (
            side("large-left", "arrow-left", tr::PREVIOUS.get(), -1),
            side("large-right", "arrow-right", tr::NEXT_RESULT.get(), 1),
        );
        let layer = div()
            .id("picture")
            .debug_selector(|| "picture".into())
            .key_context("Picture")
            .track_focus(&large.focus)
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .bg(look.back.opacity(0.96))
            .on_action(cx.listener(|feed, _: &CopyPicture, _, cx| {
                if let Some((path, _)) = feed.enlarged() {
                    cx.stop_propagation();
                    cx.emit(FeedEvent::Picture(path.to_owned(), PictureAction::Copy));
                }
            }))
            .on_action(
                cx.listener(|feed, _: &ClosePicture, window, cx| feed.close_picture(window, cx)),
            )
            .on_action(cx.listener(|feed, _: &EarlierPicture, _, cx| feed.leaf(-1, cx)))
            .on_action(cx.listener(|feed, _: &LaterPicture, _, cx| feed.leaf(1, cx)))
            // Letters are not for the field that is behind.
            .on_key_down(|event, _, cx| {
                let keys = &event.keystroke.modifiers;
                if !keys.platform && !keys.control {
                    cx.stop_propagation();
                }
            })
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|feed, _, window, cx| feed.close_picture(window, cx)),
            )
            .child(
                div()
                    .h(px(BAR))
                    .flex_none()
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(controls)
                    .children(count)
                    .children(pixels)
                    .children(save)
                    .child(more)
                    .child(open)
                    .child(close),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .pb(px(BAR / 2.))
                    .child(picture)
                    .children(left.map(|d| d.left(px(14.))))
                    .children(right.map(|d| d.right(px(14.)))),
            );
        Some(layer.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_fits_its_room_and_is_not_stretched() {
        let print = |width, height| Print {
            image: Arc::new(gpui::RenderImage::new(vec![])),
            width,
            height,
            draws: false,
        };
        assert_eq!(fit(&print(100., 50.), None, 700., 420.), (100., 50.));
        assert_eq!(fit(&print(1400., 700.), None, 700., 420.), (700., 350.));
        assert_eq!(fit(&print(1000., 2100.), None, 700., 420.), (200., 420.));
        assert_eq!(
            fit(&print(1000., 500.), Some(300.), 700., 420.),
            (300., 150.)
        );
    }
}
