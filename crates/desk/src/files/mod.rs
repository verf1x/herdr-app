//! The files of the checkout beside the conversation: a tree with a search, and
//! an open file that can be read, edited and commented on.

mod doc;
mod edits;
mod grid;
mod leaves;
mod live;
mod manage;
mod noise;
mod paint;
mod paper;
mod timing;
pub use timing::time_file_work;
mod tree;
mod view;

use crate::panel::Tab;
pub(crate) use edits::Edits;
use feed::lang::book as tr;
use feed::look::{Look, SMALL};
use gpui::prelude::*;
use gpui::{Div, div, px};
pub use live::Browser;
pub use noise::only as hush_all_but;
use papers::Why;
pub use view::FilesView;

/// A line of the tree, and the width of the tree beside an open file.
const ROW: f32 = 27.;
const NAMES: f32 = 270.;

/// A file or a folder to be shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    /// In the checkout, or its whole path, with a source range or page suffix.
    pub place: feed::places::Place,
    /// Where “back” leads.
    pub from: Option<Tab>,
    /// A request from this chat may not take focus or follow the user elsewhere.
    pub source: Option<String>,
}

#[derive(Default)]
struct Slots(papers::Slots);
impl gpui::Global for Slots {}

/// The worker queue belongs to the GPUI app, so all of its windows share it.
pub fn preview_slots(cx: &mut gpui::App) -> papers::Slots {
    cx.default_global::<Slots>().0.clone()
}

pub fn keys(cx: &mut gpui::App) {
    view::keys(cx);
    live::keys(cx);
}

/// In place of a file that takes its time.
fn opening(look: Look) -> gpui::AnyElement {
    div()
        .debug_selector(|| "paper-opens".into())
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .text_color(look.dim)
        .child(feed::icons::spinner(13., look.dim))
        .child(tr::OPENING.get())
        .into_any_element()
}

/// The line under a table, pages or a picture that tells how many there are.
fn foot(look: Look) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(30.))
        .px(px(14.))
        .border_t_1()
        .border_color(look.border)
        .text_size(px(SMALL))
        .text_color(look.dim)
}

fn note(words: String, look: Look) -> Div {
    div().text_size(px(SMALL)).text_color(look.dim).child(words)
}

/// Why a file is not shown.
fn why(why: &Why) -> String {
    match why {
        Why::Gone => tr::THERE_IS_NO_SUCH_FILE.get(),
        Why::Shut(why) => {
            let words = tr::FILE_COULD_NOT_BE_READ.get();
            return format!("{words}: {why}");
        }
        Why::Locked => tr::UNREADABLE_DOCUMENT.get(),
        Why::Password => tr::PDF_IS_PROTECTED_BY_PASSWORD.get(),
        Why::NotSuch => tr::WHAT_IS_INSIDE_IS_NOT_WHAT.get(),
        Why::Damaged => tr::FILE_IS_DAMAGED.get(),
        Why::Empty => tr::THERE_IS_NOTHING_IN_FILE.get(),
        Why::OnlyMac => tr::THIS_FORMAT_OPENS_ONLY_ON_MACOS.get(),
        Why::Nothing => tr::UNSUPPORTED_PREVIEW.get(),
        Why::Mute => tr::PLAYER_UNAVAILABLE.get(),
        Why::TooLarge => tr::OVER_PREVIEW_LIMIT.get(),
        Why::Long => tr::IT_TOOK_TOO_LONG_TO_OPEN.get(),
    }
    .to_owned()
}
