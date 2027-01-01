//! Only the names, purpose and outcome of a local private form cross the wire.
//! The values and the destination belong to the desktop window alone.
use crate::{Status, Time, snapshot, wire::Row};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Form {
    pub names: Vec<String>,
    pub purpose: String,
}

impl Form {
    pub fn valid(&self) -> bool {
        (1..=8).contains(&self.names.len())
            && self.names.iter().enumerate().all(|(i, name)| {
                (1..=80).contains(&name.len())
                    && name.bytes().enumerate().all(|(at, c)| {
                        c == b'_' || c.is_ascii_alphabetic() || at > 0 && c.is_ascii_digit()
                    })
                    && !self.names[..i].iter().any(|s| s.eq_ignore_ascii_case(name))
            })
            && self.purpose.len() <= 960
            && self.purpose.chars().count() <= 240
            && !self.purpose.chars().any(|c| {
                c.is_control()
                    || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}'
                    | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub ticket: String,
    pub chat: String,
    pub agent: String,
    pub opened: Time,
    pub turn: u64,
    pub form: Form,
}

impl Card {
    pub fn matches(&self, row: &Row) -> bool {
        row.chat == self.chat
            && row.opened == self.opened
            && row.turn == self.turn
            && row.agent == self.agent
            && row.status == Status::Working
            && !snapshot::is_view(&row.chat)
            && !row.reading
            && row.live.is_none()
            && row.terminal.is_none()
            && !row.folder.is_empty()
            && [&row.folder, &row.project, &row.checkout].iter().all(|s| {
                !["hc://", "//", r"\\"]
                    .iter()
                    .any(|prefix| s.starts_with(prefix))
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Notice {
    Open(Box<Card>),
    Closed { ticket: String },
}

/// Claim is a one-shot handshake immediately before writing. A different
/// window cannot complete or dismiss a claimed request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    Claim,
    Saved,
    Decline,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_short_list_of_distinct_names_and_a_single_line_cross_the_wire() {
        let form = |names: &[&str], purpose: &str| Form {
            names: names.iter().map(|name| name.to_string()).collect(),
            purpose: purpose.into(),
        };
        assert!(form(&["SHOP_KEY", "_area2"], "Оплата в магазине").valid());
        for names in [
            &[][..],
            &[""],
            &["1key"],
            &["NAME=value"],
            &["A\nB"],
            &["key", "KEY"],
            &["a-b"],
            &["КЛЮЧ"],
            &["a", "b", "c", "d", "e", "f", "g", "h", "i"],
        ] {
            assert!(!form(names, "").valid(), "{names:?}");
        }
        for purpose in ["two\nlines", "hide\u{202e}direction", &"x".repeat(241)] {
            assert!(!form(&["KEY"], purpose).valid());
        }
        for extra in ["path", "value", "default"] {
            let input = serde_json::json!({"names":["KEY"],"purpose":"shop", (extra):"example"});
            assert!(serde_json::from_value::<Form>(input).is_err());
        }
    }

    #[test]
    fn actions_are_valid_only_for_the_original_local_turn() {
        let card = Card {
            ticket: "a".into(),
            chat: "shop".into(),
            agent: "codex".into(),
            opened: 4,
            turn: 5,
            form: Form::default(),
        };
        let row = Row {
            chat: "shop".into(),
            agent: "codex".into(),
            folder: "/shop".into(),
            opened: 4,
            turn: 5,
            status: Status::Working,
            ..Row::default()
        };
        assert!(card.matches(&row));
        for other in [
            Row {
                opened: 8,
                ..row.clone()
            },
            Row {
                turn: 6,
                ..row.clone()
            },
            Row {
                status: Status::Idle,
                ..row.clone()
            },
            Row {
                agent: "kimi".into(),
                ..row.clone()
            },
            Row {
                terminal: Some("t".into()),
                ..row.clone()
            },
            Row {
                folder: "hc://remote/shop".into(),
                ..row
            },
        ] {
            assert!(!card.matches(&other));
        }
    }
}
