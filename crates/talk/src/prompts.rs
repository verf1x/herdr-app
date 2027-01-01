// Adapted from KirillSachkov/herdr-kit@fceaae27b3f0d7435d512a1f23f1cd91d58eeb40
// (prompts.js, rail.js and chat/outline.rs, MIT, see licenses/herdr-kit-MIT.txt).
//! Small, display-only entries in a conversation index. Selection always uses
//! the original message id. Never ship a tool body, a thought or a full reply.

use crate::{Body, Item, Time, kit::Letter};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prompt {
    pub id: String,
    pub at: Time,
    /// Absolute item place, including steps and replies.
    pub place: usize,
    pub text: String,
    /// Older messages have no local items from which to draw a preview.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reply: String,
    /// The indexed range ends during this turn. Its reply can continue in
    /// the first loaded items, unless a thread card started another turn.
    #[serde(default, skip_serializing_if = "crate::item::is_false")]
    pub continues: bool,
}

pub fn single_line(text: &str, limit: usize) -> String {
    let mut blank = false;
    let mut out = String::new();
    let mut left = limit;
    for c in text.chars() {
        if c.is_whitespace() {
            blank = !out.is_empty();
            continue;
        }
        if blank {
            if left < 2 {
                break;
            }
            out.push(' ');
            left -= 1;
            blank = false;
        }
        if left == 0 {
            break;
        }
        out.push(c);
        left -= 1;
    }
    out
}

fn own_message(item: &Item) -> Option<&crate::Said> {
    let Body::User(said) = &item.body else {
        return None;
    };
    let text = said.text.trim();
    if text.starts_with("<thread kind=") || Letter::parse(text).is_some() {
        return None;
    }
    Some(said)
}

/// A recall always returns the original words. Neither a thread card
/// nor the file name used as a fallback in the rail is part of a draft.
pub fn own_words(item: &Item) -> Option<&str> {
    let text = &own_message(item)?.text;
    (!text.trim().is_empty()).then_some(text)
}

impl Prompt {
    pub fn from_item(place: usize, item: &Item) -> Option<Self> {
        let said = own_message(item)?;
        let text = said.text.trim();
        let text = if text.is_empty() {
            said.files
                .first()
                .and_then(|path| path.rsplit(['/', '\\']).next())
                .unwrap_or_default()
        } else {
            text
        };
        Some(Self {
            id: item.id.clone(),
            at: item.at,
            place,
            text: single_line(text, 200),
            reply: String::new(),
            continues: false,
        })
    }
}

/// Accept one item at a time so even a cold journal can be indexed in a pass.
#[derive(Default)]
pub struct Outline {
    pub prompts: Vec<Prompt>,
}

impl Outline {
    pub fn push(&mut self, place: usize, item: &Item) {
        match &item.body {
            Body::User(_) => {
                if let Some(prev) = self.prompts.last_mut() {
                    prev.continues = false;
                }
                if let Some(mut prompt) = Prompt::from_item(place, item) {
                    prompt.continues = true;
                    self.prompts.push(prompt);
                }
            }
            Body::Text { text } if !text.trim().is_empty() => {
                if let Some(prompt) = self.prompts.last_mut().filter(|p| p.continues) {
                    prompt.reply = single_line(text, 400);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Reached, Said};

    #[test]
    fn only_a_person_and_the_last_reply_in_the_same_turn_are_indexed() {
        let user = |text: &str, files: Vec<String>| {
            Body::User(Said {
                text: text.into(),
                files,
                transition: None,
                mid: false,
                reached: Reached::Taken,
                turn: None,
            })
        };
        let mut index = Outline::default();
        for (n, body) in [
            user(" Ask \n for  prices ", vec![]),
            Body::Text {
                text: "Progress".into(),
            },
            Body::Text {
                text: "  Final\nanswer".into(),
            },
            Body::Thought {
                text: "private".into(),
            },
            user("", vec![r"C:\shop\bag.png".into()]),
            user(" <thread kind=\"report\">\nupdate\n</thread>", vec![]),
            Body::Text {
                text: "Later".into(),
            },
        ]
        .into_iter()
        .enumerate()
        {
            index.push(
                n,
                &Item {
                    id: n.to_string(),
                    at: n as u64,
                    body,
                    end: None,
                    over: false,
                },
            );
        }
        let [first, file] = &index.prompts[..] else {
            panic!("two prompts")
        };
        assert_eq!(
            (first.text.as_str(), first.reply.as_str()),
            ("Ask for prices", "Final answer")
        );
        assert_eq!(
            (
                file.id.as_str(),
                file.place,
                file.text.as_str(),
                file.reply.as_str()
            ),
            ("4", 4, "bag.png", "")
        );
        assert!(!first.continues && !file.continues);
        assert_eq!(single_line("  abc \n  xy  ", 4), "abc");
        assert_eq!(single_line(&"🪴".repeat(300), 200), "🪴".repeat(200));
    }
}
