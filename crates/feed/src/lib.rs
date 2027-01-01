//! The feed of a conversation. [`Blocks`] cuts growing Markdown into blocks,
//! [`Words`] cuts a text into pieces of a row, [`Rows`] lays a conversation out
//! as rows, [`Feed`] draws those on screen.
//!
//! A row is one block of Markdown, a piece of a long code block, or one step of
//! an agent, never a whole answer: only what is on screen is parsed and laid
//! out, so an answer costs the same at its first word and at its last.

pub use phrases::{acts, lang};
mod blocks;
pub mod code;
mod draft;
pub mod drawings;
pub mod icons;
pub mod look;
pub mod perf;
pub mod places;
pub mod prints;
mod rows;
mod sheet;
mod view;
mod visual;
mod words;
pub mod zoom;

pub use blocks::Blocks;
pub use draft::{can_style_draft, draft_styles};
pub use rows::{Change, Part, Row, Rows, changed, time};
pub use sheet::{Picked, Sheet};
pub use view::{
    Branch, Feed, FeedEvent, FillingFor, PageMark, PictureAction, ReadingMark, Tip, Under, WIDTH,
    button, change, clock, keys, now, says,
};
pub use words::{Piece, Words};
