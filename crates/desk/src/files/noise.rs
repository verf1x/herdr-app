//! A sound: a button, how long it is and how far it has come. It ends when its
//! file is not on the screen any more.

use super::{note, why};
use feed::icons::icon;
use feed::lang::book as tr;
use feed::look::Look;
use gpui::prelude::*;
use gpui::{App, Context, Global, Task, WeakEntity, Window, div, px};
use papers::Sound;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const WIDE: f32 = 260.;

pub struct Noise {
    path: PathBuf,
    seconds: Option<f64>,
    plays: Option<(Sound, Option<Instant>)>,
    /// Why it could not be played.
    fails: Option<String>,
    ticks: Option<Task<()>>,
}

/// The one that plays.
struct Heard(WeakEntity<Noise>);

impl Global for Heard {}

/// Only this one may go on: it is the one on the screen.
pub fn only(shown: Option<&WeakEntity<Noise>>, cx: &mut App) {
    let heard = cx.try_global::<Heard>().map(|h| h.0.clone());
    if let Some(heard) = heard.filter(|h| Some(h) != shown) {
        cx.remove_global::<Heard>();
        _ = heard.update(cx, |noise, cx| noise.stop(cx));
    }
}

pub(super) fn clock(seconds: f64) -> String {
    let all = seconds.round() as u64;
    format!("{}:{:02}", all / 60, all % 60)
}

impl Noise {
    pub fn new(path: PathBuf, seconds: Option<f64>) -> Self {
        Self {
            path,
            seconds,
            plays: None,
            fails: None,
            ticks: None,
        }
    }

    /// The file has changed.
    pub fn take(&mut self, seconds: Option<f64>, cx: &mut Context<Self>) {
        self.seconds = seconds;
        self.fails = None;
        self.stop(cx);
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        (self.plays, self.ticks) = (None, None);
        cx.notify();
    }

    fn play(&mut self, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        only(Some(&me), cx);
        cx.set_global(Heard(me));
        let (sound, start) = Sound::prepare(self.path.clone());
        self.plays = Some((sound, None));
        self.fails = None;
        cx.notify();

        // Count from the actual start, excluding time spent finding the player.
        let launch = cx.background_spawn(async move { start().map(|()| Instant::now()) });
        let step = self.seconds.unwrap_or(1.) / WIDE as f64;
        let step = Duration::from_secs_f64(step.clamp(0.05, 0.5));
        self.ticks = Some(cx.spawn(async move |noise, cx| {
            let launched = launch.await;
            let on = noise.update(cx, |noise, cx| {
                cx.notify();
                match launched {
                    Ok(time) => noise.plays.as_mut()?.1 = Some(time),
                    Err(error) => {
                        noise.plays = None;
                        noise.fails = Some(why(&error));
                        return None;
                    }
                }
                Some(())
            });
            if !matches!(on, Ok(Some(()))) {
                return;
            }
            loop {
                cx.background_executor().timer(step).await;
                let goes = noise.update(cx, |noise, cx| {
                    cx.notify();
                    let end = noise.plays.as_ref()?.0.end();
                    if let Some(end) = end {
                        noise.fails = end.err().map(|e| match e {
                            papers::Why::Damaged => tr::SOUND_COULD_NOT_BE_PLAYED.get().into(),
                            e => why(&e),
                        });
                        noise.plays = None;
                        return None;
                    }
                    Some(())
                });
                if !matches!(goes, Ok(Some(()))) {
                    return;
                }
            }
        }));
    }
}

impl Render for Noise {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let since = self
            .plays
            .as_ref()
            .and_then(|p| p.1)
            .map(|start| start.elapsed().as_secs_f64());
        let share = match (since, self.seconds) {
            (Some(since), Some(all)) if all > 0. => (since / all).min(1.) as f32,
            _ => 0.,
        };
        let on = self.plays.is_some();
        let words = match (since, self.seconds) {
            (Some(since), Some(all)) => Some(format!("{} / {}", clock(since.min(all)), clock(all))),
            (Some(since), None) => Some(clock(since)),
            (None, all) => all.map(clock),
        };
        let (mark, tip) = match on {
            true => ("square", tr::STOP.get()),
            false => ("play", tr::PLAY.get()),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(14.))
            .child(
                div()
                    .id("play")
                    .role(gpui::Role::Button)
                    .aria_label(tip)
                    .debug_selector(|| if on { "play-on" } else { "play" }.into())
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(52.))
                    .rounded(px(26.))
                    .bg(look.text)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.85))
                    .tooltip(feed::says(tip.into()))
                    .on_click(cx.listener(|noise, _, _, cx| match noise.plays {
                        Some(_) => noise.stop(cx),
                        None => noise.play(cx),
                    }))
                    .child(icon(mark, 18., look.back)),
            )
            .child(
                div()
                    .w(px(WIDE))
                    .h(px(3.))
                    .rounded(px(2.))
                    .bg(look.selected)
                    .child(
                        div()
                            .h_full()
                            .rounded(px(2.))
                            .bg(look.works)
                            .w(px(WIDE * share)),
                    ),
            )
            .children(words.map(|w| note(w, look)))
            .children(self.fails.clone().map(|why| {
                div()
                    .debug_selector(|| "play-fails".into())
                    .text_size(px(12.5))
                    .text_color(look.bad)
                    .child(why)
            }))
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::*;

    #[cfg(unix)]
    #[gpui::test]
    fn a_sound_ends_when_another_file_is_on_the_screen(cx: &mut gpui::TestAppContext) {
        let new = || Noise::new("/w/shop/a.mp3".into(), Some(60.));
        let (one, other) = (cx.new(|_| new()), cx.new(|_| new()));
        cx.update(|cx| {
            let player = std::process::Command::new("sleep").arg("60").spawn();
            let sound = Sound::by(player.unwrap());
            one.update(cx, |noise, _| {
                noise.plays = Some((sound, Some(Instant::now())))
            });
            cx.set_global(Heard(one.downgrade()));
            // It is drawn again and again while it plays.
            only(Some(&one.downgrade()), cx);
            assert!(one.read(cx).plays.is_some());
            only(Some(&other.downgrade()), cx);
            assert!(one.read(cx).plays.is_none());
        });
    }

    #[test]
    fn a_length_is_told_in_minutes() {
        assert_eq!(super::clock(1.65), "0:02");
        assert_eq!(super::clock(754.2), "12:34");
    }
}
