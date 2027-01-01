//! A conversation with an agent, the same for all of them.
//!
//! A bridge turns what its agent wrote into [`Event`]s, [`Talk`] puts them in
//! order and is the only one that decides whether a turn goes on. Words for
//! the person are made by the window: here are only facts.
//!
//! Nothing here looks at a clock or makes up an id, so the same events always
//! give the same conversation. That is how a broken turn is recovered.

pub mod answer_files;
mod diff;
pub mod dispatch;
mod edit;
mod event;
pub mod goal;
pub mod history;
mod item;
pub mod kit;
pub mod naming;
mod offer;
mod past;
mod phrase;
mod plan;
pub mod prompts;
pub mod recall;
pub mod review;
pub mod secrets;
pub mod snapshot;
mod state;
mod title;
pub mod tools;
mod update;
pub mod usage;
pub mod wire;

pub use diff::*;
pub use edit::{Edit, Line, Mark};
pub use event::{End, Event};
pub use item::*;
pub use offer::*;
pub use past::{Live, Past, Sought, TerminalProbe, base};
pub use phrase::Phrase;
pub use plan::{Limit, Plan, ResetState, Resets, Stretch, returns};
pub use state::{Ended, Status, Talk};
pub use title::{Title, is_picture, neat, one_line};
pub use update::{Grown, Head, Update};

/// The first `max` characters, with a sign that there were more.
pub fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// The last characters of a text that goes on: `max` of them at most.
pub fn keep_end(text: &mut String, max: usize) {
    if text.len() > max {
        let from = (text.len() - max..text.len()).find(|&at| text.is_char_boundary(at));
        text.drain(..from.unwrap_or(text.len()));
    }
}

/// A long output without its middle: why a command ended stands at its end.
pub fn clip_middle(text: &str) -> String {
    const HEAD: usize = 4_000;
    const TAIL: usize = 8_000;
    let count = text.chars().count();
    if count <= HEAD + TAIL {
        return text.to_owned();
    }
    let at = |n: usize| text.char_indices().nth(n).map_or(text.len(), |c| c.0);
    let (head, tail) = (&text[..at(HEAD)], &text[at(count - TAIL)..]);
    // Whole lines on both sides of the gap, if there are any.
    let head = head.rsplit_once('\n').map_or(head, |x| x.0);
    let tail = tail.split_once('\n').map_or(tail, |x| x.1);
    let left_out = count - head.chars().count() - tail.chars().count();
    format!("{head}\n… {left_out} …\n{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_texts_are_cut_between_characters() {
        assert_eq!(
            (clip("привет", 3).as_str(), clip("при", 3).as_str()),
            ("при…", "при")
        );
        let mut end = "ааабв".to_owned();
        keep_end(&mut end, 5);
        assert_eq!(end, "бв");
        let long: String = (0..4_000).map(|n| format!("line {n}\n")).collect();
        let short = clip_middle(&long);
        assert!(
            short.starts_with("line 0\n")
                && short.ends_with("line 3999\n")
                && short.chars().count() < 12_100
        );
        assert!(
            short
                .lines()
                .all(|l| l.starts_with("line ") || l.starts_with('…'))
        );
    }
}
