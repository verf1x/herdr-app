//! What a thread is called until its agent or the person gives it a name.

use crate::{Message, clip};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Longer ones are cut.
const LONGEST: usize = 60;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Title {
    /// Nothing was said yet.
    #[default]
    None,
    Words(String),
    /// Its first message has no words. What to call that is for the window.
    Pictures,
    Files,
}

impl Title {
    pub fn of(message: &Message) -> Self {
        let opening = crate::kit::Letter::opening(&message.text);
        let words = neat(opening);
        let short = words.strip_suffix(" …");
        let line = short.unwrap_or(&words).trim_end_matches(':');
        // A heading followed by a blank line (including the localized code
        // comments heading) is already a complete title.
        let heading = opening
            .strip_prefix(line)
            .is_some_and(|tail| tail.starts_with(":\n\n") || tail.starts_with(":\r\n\r\n"));
        let words = if short.is_some() && !line.is_empty() && !heading {
            format!("{line} …")
        } else {
            line.to_owned()
        };
        if !words.is_empty() {
            return Self::Words(clip(&words, LONGEST));
        }
        match &message.files[..] {
            // A place of a picture in the words, with nothing else there.
            [] if message.text.trim().is_empty() => Self::None,
            files if files.iter().all(|f| is_picture(f)) => Self::Pictures,
            _ => Self::Files,
        }
    }

    pub fn words(&self) -> Option<&str> {
        match self {
            Self::Words(words) => Some(words),
            _ => None,
        }
    }
}

/// The first line that says something, without what is only noise in a list:
/// marks of pictures, of a heading, the beginning of an address.
pub fn neat(text: &str) -> String {
    let lines = text.trim().split(['\r', '\n']).map(|line| {
        let line = without_pictures(line);
        let line = line.trim().trim_start_matches('#').trim_start();
        let address = ["https://", "http://"]
            .iter()
            .find_map(|scheme| line.strip_prefix(scheme))
            .unwrap_or(line);
        address.strip_prefix("www.").unwrap_or(address).to_owned()
    });
    let mut lines = lines.filter(|line| !line.is_empty());
    let Some(mut first) = lines.next() else {
        return String::new();
    };
    if lines.next().is_some() {
        first.push_str(" …");
    }
    first
}

/// Leave room for only the first line in a sidebar row.
pub fn one_line(text: &str) -> String {
    let text = text.trim();
    match text.split_once(['\r', '\n']) {
        Some((line, _)) => format!("{} …", line.trim_end()),
        None => text.to_owned(),
    }
}

/// `[Image #1]` is how agents write that a picture stood there.
fn without_pictures(line: &str) -> String {
    const MARK: &str = "[Image #";
    let (mut left, mut rest) = (String::new(), line);
    while let Some((before, after)) = rest.split_once(MARK) {
        let digits = after.trim_start_matches(|c: char| c.is_ascii_digit());
        left.push_str(before);
        match digits.strip_prefix(']') {
            Some(after_mark) if digits.len() < after.len() => rest = after_mark.trim_start(),
            _ => {
                left.push_str(MARK);
                rest = after;
            }
        }
    }
    left + rest
}

pub fn is_picture(path: &str) -> bool {
    let kind = Path::new(path).extension().and_then(|e| e.to_str());
    ["png", "jpg", "jpeg", "gif", "webp"]
        .iter()
        .any(|k| kind.is_some_and(|kind| kind.eq_ignore_ascii_case(k)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str, files: &[&str]) -> Title {
        Title::of(&Message {
            text: text.into(),
            files: files.iter().map(|f| f.to_string()).collect(),
            ..Message::default()
        })
    }

    #[test]
    fn a_title_is_the_first_words_without_noise() {
        let words = |text| of(text, &["/a.png"]).words().map(str::to_owned);
        for (text, title) in [
            ("[Image #1] Move the button", "Move the button"),
            ("Like [Image #12] here", "Like here"),
            ("https://www.site.test/a", "site.test/a"),
            ("[Image #1] www.site.test/a", "site.test/a"),
            ("Check www.site.test/a", "Check www.site.test/a"),
            ("http://site.test", "site.test"),
            ("\n  \n## Fix it\nand that", "Fix it …"),
            ("First\rSecond", "First …"),
            (
                "Comments on the code:\n\na.rs:1\n> name",
                "Comments on the code",
            ),
            (
                "Комментарии к коду:\r\n\r\na.rs:1\r\n> name",
                "Комментарии к коду",
            ),
            ("Please fix:\nthe totals", "Please fix …"),
            ("[Image #1]\nWhy is it red?", "Why is it red?"),
            ("[Image #x] [Image #]", "[Image #x] [Image #]"),
        ] {
            assert_eq!(words(text).as_deref(), Some(title), "{text}");
        }
        assert_eq!(words(&"я".repeat(70)), Some("я".repeat(60) + "…"));
    }

    #[test]
    fn the_heading_of_a_thread_uses_the_message_without_the_envelope() {
        let line = "<thread kind=\"report\" id=\"c\" agent=\"claude\" title=\"Review\" project=\"shop\" end=\"ok\">\nCheck totals\n<note>Internal</note>\n</thread>";
        assert_eq!(of(line, &[]).words(), Some("Check totals"));
        let start = line
            .replace("report", "start")
            .replace("end=\"ok\"", "next=\"Send invoice\"");
        assert_eq!(of(&start, &[]).words(), Some("Send invoice"));
        assert_eq!(crate::kit::Letter::visible(&start), "Check totals");
        assert_eq!(
            crate::kit::Letter::visible(&format!("before {start}")),
            format!("before {start}")
        );
    }

    #[test]
    fn a_message_without_words_is_called_by_its_files() {
        assert_eq!(of("", &["/a.PNG", "/b.webp"]), Title::Pictures);
        assert_eq!(of("[Image #1]", &["/a.png"]), Title::Pictures);
        assert_eq!(of("[Image #1] [Image #2]", &[]), Title::Pictures);
        assert_eq!(of(" ", &["/a.png", "/b.rs"]), Title::Files);
        assert_eq!(of(" ", &[]), Title::None);
    }
}
