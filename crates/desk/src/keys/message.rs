//! Message actions have narrower focus than window commands. Their defaults
//! follow the project's Send preference, while explicit keys are global.
use super::{MAC, Mapping, NOW, Table, plain, send_key, stroke};
use feed::lang::book as tr;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MessageKey {
    Send,
    Now,
    Line,
    Stop,
    Earlier,
    Later,
    PageUp,
    PageDown,
    First,
    Last,
}

use MessageKey::*;

pub(super) const MESSAGES: [MessageKey; 10] = [
    Send, Now, Line, Stop, Earlier, Later, PageUp, PageDown, First, Last,
];

impl MessageKey {
    pub(super) fn id(self) -> &'static str {
        match self {
            Send => "send",
            Now => "now",
            Line => "newline",
            Stop => "stop",
            Earlier => "earlier-draft",
            Later => "later-draft",
            PageUp => "pageup",
            PageDown => "pagedown",
            First => "first",
            Last => "last",
        }
    }

    pub(super) fn title(self) -> tr::Text {
        match self {
            Send => tr::SEND,
            Now => tr::SEND_NOW_IN_MIDDLE_OF_WORK,
            Line => tr::NEW_LINE,
            Stop => tr::STOP_AGENT,
            Earlier => tr::EARLIER_MESSAGES_IN_EMPTY_FIELD,
            Later => tr::KEY_LATER_DRAFT,
            PageUp => tr::KEY_PAGE_UP,
            PageDown => tr::KEY_PAGE_DOWN,
            First => tr::KEY_FIRST_MESSAGE,
            Last => tr::TO_LAST_MESSAGE,
        }
    }

    pub(super) fn default_key(self, modified: bool) -> &'static str {
        match self {
            Send => send_key(modified, false),
            Now => send_key(modified, true),
            Line if modified => "enter",
            Line => "shift-enter",
            Stop => "escape",
            Earlier => "up",
            Later => "down",
            PageUp => "pageup",
            PageDown => "pagedown",
            First => "home",
            Last => "end",
        }
    }

    pub(crate) fn chords(self, modified: bool) -> Vec<String> {
        NOW.with_borrow(|a| a.messages[usize::from(modified)][self.id()].clone())
    }

    pub(super) fn labels(self, modified: bool, most: usize) -> Vec<String> {
        NOW.with_borrow(|a| {
            a.messages[usize::from(modified)][self.id()]
                .iter()
                .take(most)
                .map(|key| plain(key))
                .collect()
        })
    }

    pub(crate) fn hint(self, modified: bool) -> Option<String> {
        NOW.with_borrow(|a| {
            a.messages[usize::from(modified)][self.id()]
                .first()
                .map(|key| plain(key))
        })
    }

    pub(crate) fn tip(self, modified: bool, words: &str) -> String {
        match self.hint(modified) {
            Some(key) => format!("{words}  {key}"),
            None => words.to_owned(),
        }
    }
}

/// A hand-edited file must not turn an ordinary character into a send.
/// Apply the same restriction as the recorder to extra shortcuts.
pub(super) fn valid(id: &str, key: &str) -> bool {
    let Some(action) = MESSAGES.into_iter().find(|action| action.id() == id) else {
        return true;
    };
    if key == action.default_key(false) || key == action.default_key(true) {
        return true;
    }
    !key.contains(char::is_whitespace)
        && stroke(MAC, key).is_some_and(|s| {
            let m = s.modifiers;
            // Option composes ordinary characters on Mac.
            let typing = MAC && m.alt && !m.control && !m.platform && s.key.chars().count() == 1;
            !typing && super::candidate(&s).is_some()
        })
}

pub(super) fn table(own: &Mapping, modified: bool) -> Table {
    MESSAGES
        .into_iter()
        .map(|action| {
            let id = action.id();
            let mut keys: Vec<_> = own
                .iter()
                .filter(|(k, a)| a.as_deref() == Some(id) && valid(id, k))
                .map(|(k, _)| k.clone())
                .collect();
            let default = action.default_key(modified);
            if !own.contains_key(default) {
                keys.push(default.to_owned());
            }
            if action == Line && modified && !own.contains_key("shift-enter") {
                keys.push("shift-enter".into());
            }
            (id.to_owned(), keys)
        })
        .collect()
}

/// Only explicit chords need extra bindings. Keep the platform's Enter
/// path for defaults so composition and completion still run first.
pub(crate) fn custom() -> Vec<(String, MessageKey)> {
    NOW.with_borrow(|active| {
        active
            .overrides
            .iter()
            .filter_map(|(key, value)| {
                let id = value.as_deref()?;
                let action = MESSAGES.into_iter().find(|action| action.id() == id)?;
                valid(id, key).then(|| (key.clone(), action))
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_send_modes_keep_custom_keys_and_all_nulls() {
        let own = Mapping::from([
            ("f12".into(), Some("send".into())),
            ("f9".into(), Some("now".into())),
            (send_key(true, false).into(), None),
            ("shift-enter".into(), None),
        ]);
        let plain = table(&own, false);
        assert_eq!(plain["send"], ["f12", "enter"]);
        assert_eq!(plain["now"], ["f9"]);
        assert!(plain["newline"].is_empty());
        let modified = table(&own, true);
        assert_eq!(modified["send"], ["f12"]);
        assert_eq!(modified["now"], ["f9", send_key(true, true)]);
        assert_eq!(modified["newline"], ["enter"]);
        assert!(!valid("now", "x"));
        assert!(!valid("send", "x f5"));
        assert!(!valid("send", "tab"));
        assert!(!valid("send", "shift-ю"));
        if MAC {
            assert!(!valid("now", "alt-g"));
        }
    }
}
