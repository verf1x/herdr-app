//! Explicit actions on the user's own drafts. An answer to a question,
//! a handover or a command has its own delivery rules.
use crate::{Message, Settings, Time, kit, wire::Row};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Destination {
    pub agent: String,
    pub folder: String,
    pub session: Option<String>,
    pub settings: Settings,
}

impl From<&Row> for Destination {
    fn from(row: &Row) -> Self {
        Self {
            agent: row.agent.clone(),
            folder: row.folder.clone(),
            session: row.session.clone(),
            settings: row.settings.clone(),
        }
    }
}

/// A single, already running turn. Its opaque receipt is never an agent
/// session, a process identifier or a value supplied by an agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct After {
    pub chat: String,
    pub turn: u64,
    pub target_turn: u64,
    pub token: [u8; 16],
}

impl After {
    pub fn local(folder: &str) -> bool {
        let bytes = folder.as_bytes();
        let absolute = folder.starts_with('/')
            || bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'/' | b'\\');
        absolute
            && !folder.starts_with("//")
            && !folder.starts_with("/\\")
            && !folder.chars().any(char::is_control)
    }

    fn eligible(row: &Row) -> bool {
        !row.chat.is_empty()
            && !crate::snapshot::is_view(&row.chat)
            && !row.agent.is_empty()
            && row.live.is_none()
            && row.terminal.is_none()
            && row.parent.is_none()
            && !row.reading
            && !row.copy
            && row.recipients.is_empty()
            && Self::local(&row.folder)
            && (row.project.is_empty() || Self::local(&row.project))
            && (row.checkout.is_empty() || Self::local(&row.checkout))
    }

    pub fn target(row: &Row) -> bool {
        row.status == crate::Status::Idle && Self::eligible(row)
    }

    pub fn new(row: &Row, target: Option<&Row>) -> Option<Self> {
        if target.is_some_and(|dest| {
            row.chat == dest.chat
                || row.agent == dest.agent && row.session == dest.session
                || !Self::target(dest)
        }) || row.turn == 0
            || row.status != crate::Status::Working
            || row.session.as_ref().is_none_or(String::is_empty)
            || !Self::eligible(row)
        {
            return None;
        }
        Some(Self {
            chat: row.chat.clone(),
            turn: row.turn,
            target_turn: target.map_or(0, |dest| dest.turn),
            token: row.completion?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum When {
    /// The local click time bounds a retry before the engine knew of it.
    Undo(Time),
    At(Time),
    After(After),
}

impl When {
    pub const GRACE: Time = 5_000;
    pub const YEAR: Time = 365 * 24 * 60 * 60 * 1_000;

    /// Zero reserves a receipt-based draft without arming a timer.
    pub fn deadline(&self, now: Time) -> Option<Time> {
        match *self {
            Self::Undo(clicked) if clicked.abs_diff(now) < Self::GRACE => {
                now.checked_add(Self::GRACE)
            }
            Self::Undo(_) => None,
            Self::After(_) => Some(0),
            Self::At(at) => (at > now && at - now <= Self::YEAR).then_some(at),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Paused {
    Missed,
    Changed,
    Interrupted,
    Unavailable,
}

/// The message remains here until the engine moves it to the ordinary
/// queue or honours one window's request to take it back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Later {
    pub message: Message,
    pub to: Destination,
    pub at: Time,
    pub undo: bool,
    pub paused: Option<Paused>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<After>,
}

pub fn plain(message: &Message) -> bool {
    !message.id.is_empty()
        && !message.id.starts_with("reply/")
        && ordinary(&message.text, &message.files)
}

pub fn ordinary(text: &str, files: &[String]) -> bool {
    let words = text.trim();
    let command = words
        .split_whitespace()
        .next()
        .and_then(|word| word.strip_prefix('/'))
        .is_some_and(|name| !name.contains('/'));
    (!words.is_empty() || !files.is_empty()) && !command && kit::Letter::parse(words).is_none()
}

pub fn combinable(queue: &[Message]) -> bool {
    queue.len() > 1 && queue.iter().all(|m| !m.now && plain(m))
}

/// Preserve both text and attachment order, including file-only drafts.
pub fn combine(queue: &[Message], id: String) -> Option<Message> {
    if !combinable(queue) || id.is_empty() || queue.iter().any(|m| m.id == id) {
        return None;
    }
    let mut result = Message {
        id,
        ..Default::default()
    };
    for part in queue {
        if !part.text.is_empty() {
            if !result.text.is_empty() {
                result.text.push_str("\n\n");
            }
            result.text.push_str(&part.text);
        }
        result.files.extend_from_slice(&part.files);
    }
    plain(&result).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(id: &str, text: &str, files: &[&str]) -> Message {
        Message {
            id: id.into(),
            text: text.into(),
            files: files.iter().map(|name| (*name).into()).collect(),
            now: false,
        }
    }

    #[test]
    fn only_a_distinct_active_local_turn_can_grant_a_receipt() {
        let target = Row {
            chat: "site".into(),
            folder: "/shop".into(),
            agent: "codex".into(),
            turn: 8,
            ..Row::default()
        };
        let row = Row {
            chat: "source".into(),
            session: Some("session".into()),
            turn: 3,
            completion: Some([1; 16]),
            status: crate::Status::Working,
            ..target.clone()
        };
        let receipt = After::new(&row, Some(&target)).unwrap();
        assert_eq!((receipt.turn, receipt.target_turn), (3, 8));
        assert_eq!(After::new(&row, None).unwrap().target_turn, 0);
        assert!(After::new(&row, Some(&row)).is_none());
        let alias = Row {
            session: row.session.clone(),
            ..target.clone()
        };
        assert!(After::new(&row, Some(&alias)).is_none());
        assert!(
            After::new(
                &row,
                Some(&Row {
                    chat: row.chat.clone(),
                    ..target.clone()
                })
            )
            .is_none()
        );
        assert!(
            After::new(
                &row,
                Some(&Row {
                    folder: "hc://elsewhere/shop".into(),
                    ..target
                })
            )
            .is_none()
        );
        for edit in [
            |r: &mut Row| r.completion = None,
            |r: &mut Row| r.turn = 0,
            |r: &mut Row| r.session = None,
            |r: &mut Row| r.chat = format!("kit-view-{}", "a".repeat(32)),
            |r: &mut Row| r.reading = true,
            |r: &mut Row| r.parent = Some("parent".into()),
            |r: &mut Row| r.copy = true,
            |r: &mut Row| r.terminal = Some("terminal".into()),
            |r: &mut Row| {
                r.live = Some(crate::Live {
                    app: "cli".into(),
                    busy: false,
                })
            },
            |r: &mut Row| r.status = crate::Status::Idle,
            |r: &mut Row| r.status = crate::Status::Blocked,
            |r: &mut Row| r.folder = "hc://elsewhere/shop".into(),
            |r: &mut Row| r.project = "//server/share".into(),
            |r: &mut Row| r.checkout = r"\\server\share".into(),
        ] {
            let mut other = row.clone();
            edit(&mut other);
            assert!(After::new(&other, None).is_none());
        }
        assert!(After::local("D:/shop"));
        assert!(After::local(r"D:\shop"));
    }

    #[test]
    fn one_turn_keeps_each_paragraph_and_file_in_queue_order() {
        let q = [
            draft("a", "Read", &["/shop/one"]),
            draft("b", "", &["/shop/two"]),
            draft("c", "  compare\n  both", &["/shop/three"]),
        ];
        let joined = combine(&q, "new".into()).unwrap();
        assert_eq!(joined.text, "Read\n\n  compare\n  both");
        assert_eq!(joined.files, ["/shop/one", "/shop/two", "/shop/three"]);
        assert!(combine(&q, "b".into()).is_none());
        assert!(combine(&q[..1], "new".into()).is_none());
    }

    #[test]
    fn never_join_an_action_with_another_prompt() {
        let ordinary = draft("b", "Later", &[]);
        for first in [
            draft("a", "/compact now", &[]),
            draft("a", "/review --base main", &[]),
            draft("reply/1/a", "result", &[]),
            draft("a", "  ", &[]),
            Message {
                now: true,
                ..draft("a", "going", &[])
            },
        ] {
            assert!(!combinable(&[first, ordinary.clone()]));
        }
    }

    #[test]
    fn choose_once_in_the_future_or_hold_for_five_seconds_from_acceptance() {
        assert_eq!(When::Undo(60).deadline(70), Some(5070));
        assert_eq!(When::Undo(60).deadline(5060), None);
        assert_eq!(When::At(69).deadline(70), None);
        assert_eq!(When::At(70).deadline(70), None);
        assert_eq!(When::At(71).deadline(70), Some(71));
        assert_eq!(When::At(When::YEAR + 71).deadline(70), None);
        assert_eq!(When::Undo(Time::MAX).deadline(Time::MAX), None);
    }
}
