//! Words looked for in a conversation, in any case.

use crate::{Act, Body, Item};
use std::ops::Range;

/// A text to be found as it is, only the case does not matter.
#[derive(Clone, Debug, PartialEq)]
pub struct Phrase {
    /// In small letters.
    signs: Vec<char>,
    /// Of the first sign, small and large: its last byte and how many it has.
    /// The last one tells letters apart, the first is the same for all of an alphabet.
    first: [(u8, usize); 2],
}

fn small(c: char) -> char {
    match c {
        'A'..='Z' => c.to_ascii_lowercase(),
        _ if c.is_ascii() => c,
        _ => c.to_lowercase().next().unwrap_or(c),
    }
}

impl Phrase {
    /// None: there is nothing to look for.
    pub fn new(typed: &str) -> Option<Self> {
        let signs: Vec<char> = typed.trim().chars().map(small).collect();
        let last = |c: char| {
            let mut bytes = [0; 4];
            let bytes = c.encode_utf8(&mut bytes).as_bytes();
            (bytes[bytes.len() - 1], bytes.len())
        };
        let first = *signs.first()?;
        let large = first.to_uppercase().next().unwrap_or(first);
        Some(Self {
            first: [last(first), last(large)],
            signs,
        })
    }

    /// Where it is for the first time from a byte on.
    pub fn find(&self, text: &str, from: usize) -> Option<Range<usize>> {
        let bytes = text.as_bytes();
        let [(a, _), (b, _)] = self.first;
        let mut at = from;
        while let Some(skip) = bytes[at..].iter().position(|x| *x == a || *x == b) {
            let end = at + skip + 1;
            for (byte, len) in self.first {
                let start = end.checked_sub(len).filter(|s| *s >= from);
                if bytes[end - 1] == byte
                    && let Some(start) = start.filter(|s| text.is_char_boundary(*s))
                    && let Some(len) = self.begins(&text[start..])
                {
                    return Some(start..start + len);
                }
            }
            at = end;
        }
        None
    }

    /// How many bytes of a text that begins with it are its own.
    fn begins(&self, text: &str) -> Option<usize> {
        let mut signs = text.char_indices();
        for sign in &self.signs {
            if small(signs.next()?.1) != *sign {
                return None;
            }
        }
        Some(signs.next().map_or(text.len(), |(at, _)| at))
    }

    pub fn all<'a>(&'a self, text: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
        let mut from = 0;
        std::iter::from_fn(move || {
            let range = self.find(text, from)?;
            from = range.end;
            Some(range)
        })
    }

    pub fn is_in(&self, text: &str) -> bool {
        self.find(text, 0).is_some()
    }

    /// Whether an item says it: a message, the words of the agent, what a step
    /// did and what came of it.
    pub fn is_said(&self, item: &Item) -> bool {
        match &item.body {
            Body::User(said) => self.is_in(&said.text),
            Body::Text { text } | Body::Thought { text } => self.is_in(text),
            Body::Step(step) => {
                // The list of tasks stands apart from the conversation.
                !matches!(step.act, Act::Tasks)
                    && (self.is_done(&step.act) || self.is_in(&step.out))
            }
            _ => false,
        }
    }

    fn is_done(&self, act: &Act) -> bool {
        let all = |texts: &[&str]| texts.iter().any(|t| self.is_in(t));
        match act {
            Act::Run { command, about } => all(&[command, about]),
            Act::Read { path } | Act::Edit { path } | Act::Write { path } => all(&[path]),
            Act::Search { what, place } => all(&[what, place]),
            Act::Web { what } => all(&[what]),
            Act::Agent { about, prompt } => all(&[about, prompt]),
            Act::Tell { about, text } => all(&[about, text]),
            Act::Ask { questions, answers } => {
                questions.iter().any(|q| self.is_in(q)) || answers.iter().any(|a| self.is_in(&a.1))
            }
            Act::Plan { text } => all(&[text]),
            Act::Tasks => false,
            Act::Skill { name } => all(&[name]),
            Act::Picture { prompt } => all(&[prompt]),
            Act::Other { name, input } => all(&[name, input]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phrase_is_found_in_any_case_and_language() {
        let of = |typed: &str, text: &str| -> Vec<String> {
            let phrase = Phrase::new(typed).unwrap();
            phrase.all(text).map(|r| text[r].to_owned()).collect()
        };
        assert_eq!(
            of("cart", "Cart, CART and a carton"),
            ["Cart", "CART", "cart"]
        );
        assert_eq!(
            of("корзина", "Корзина – КОРЗИНА, корзины"),
            ["Корзина", "КОРЗИНА"]
        );
        assert_eq!(of("  a b ", "a b a  b"), ["a b"]);
        assert_eq!(of("aa", "aaaaa"), ["aa", "aa"]);
        assert_eq!(of("→ x", "→ X → y"), ["→ X"]);
        assert_eq!(of("ы", "–ы"), ["ы"]);
        assert_eq!(of("é", "É e"), ["É"]);
        assert_eq!(Phrase::new("  "), None);
        // A sign of many bytes is never cut.
        assert!(of("Б", "жбан 😀 Ω ﷺ").len() == 1);
    }

    /// The same as the slow way, whatever the text.
    #[test]
    fn it_finds_what_plain_search_finds() {
        let text = "Да, да: ДАДА даd aA ddà ДЁд дедД";
        for typed in ["да", "д", "дд", "a", "ад", "дё", "à", ", "] {
            let phrase = Phrase::new(typed).unwrap();
            let plain = text.to_lowercase().matches(typed).count();
            assert_eq!(phrase.all(text).count(), plain, "{typed}");
        }
    }
}
