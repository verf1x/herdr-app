//! Files that go with a message: the agent reads their paths as lines after
//! the words. The same marks as in herdr-kit, so its chats read back too.

use crate::list;
use serde_json::Value;
use std::path::Path;
use talk::is_picture;

const PICTURE: &str = "[Image: ";
const FILE: &str = "[File: ";
/// In place of a picture that is not there.
pub const LOST: &str = "[picture]";
/// What was said with another agent, in front of a message: for the agent only.
const BEFORE: &str = "<earlier-conversation>\n";
const AND_NOW: &str = "\n</earlier-conversation>";
/// What an agent was told of the place it is in, behind a message.
const PLACE: &str = "<about-this-chat>";

pub(crate) fn join(text: &str, files: &[String]) -> String {
    let mark = |p: &String| format!("{}{p}]", if is_picture(p) { PICTURE } else { FILE });
    let files = files.iter().map(mark).collect::<Vec<_>>().join("\n");
    [text.trim(), &files]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The words and the files of a message made by [`join`].
pub(crate) fn split(text: &str) -> (String, Vec<String>) {
    let (mut words, mut files) = (vec![], vec![]);
    for line in text.lines() {
        let path = [PICTURE, FILE]
            .iter()
            .find_map(|k| line.strip_prefix(k)?.strip_suffix(']'))
            .filter(|p| Path::new(p).has_root());
        match path {
            Some(p) => files.push(p.to_owned()),
            None => words.push(line),
        }
    }
    (words.join("\n").trim().to_owned(), files)
}

/// Providers may flatten and truncate the prompt when generating a title.
/// Remove only the reserved marker or a truncated prefix, leaving ordinary
/// strings such as "<about-us>" alone. A quoted handoff is never a title.
pub(crate) fn titled(title: &str) -> &str {
    let title = title.trim();
    if title.starts_with(BEFORE.trim_end()) {
        return "";
    }
    for (at, _) in title.match_indices("<about") {
        let marker = &title[at..];
        if marker.starts_with(PLACE) || PLACE.starts_with(marker.trim_end_matches(['…', '.'])) {
            return title[..at].trim_end();
        }
    }
    title
}

/// The message without what an app put around it for the agent alone.
fn without_ours(text: &str) -> &str {
    let after = text
        .strip_prefix(BEFORE)
        .and_then(|t| t.split_once(AND_NOW));
    let text = after.map_or(text, |x| x.1.trim_start_matches('\n'));
    text.split_once(PLACE).map_or(text, |x| x.0.trim_end())
}

/// Without the marks another app left in the words for its pictures: `[Image #1]`.
fn without_marks(words: &str) -> String {
    let mut parts = words.split("[Image #");
    let mut left = parts.next().unwrap_or("").to_owned();
    for part in parts {
        match part.split_once(']') {
            Some((n, rest)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
                left += rest.strip_prefix(' ').unwrap_or(rest);
            }
            _ => {
                left += "[Image #";
                left += part;
            }
        }
    }
    left.trim().to_owned()
}

fn is_a_picture(block: &Value) -> bool {
    matches!(
        block["type"].as_str(),
        Some("image" | "localImage" | "input_image")
    )
}

/// The words and the files of a message as an agent keeps it, sent from here or
/// from another program: a string or blocks. A picture kept inside of it comes
/// as `data:`. None: neither words nor pictures.
pub(crate) fn received(content: &Value) -> Option<(String, Vec<String>)> {
    let words = match content {
        Value::String(words) => without_ours(words).to_owned(),
        blocks => list(blocks)
            .filter_map(|b| match b["type"].as_str()? {
                "skill" | "mention" => Some(format!("${}", b["name"].as_str()?)),
                // Agents add words of their own in blocks like the person's.
                _ => b["text"]
                    .as_str()
                    .map(without_ours)
                    .filter(|t| !t.is_empty() && !t.trim_start().starts_with("<system-reminder>"))
                    .map(str::to_owned),
            })
            .collect::<Vec<_>>()
            .join("\n"),
    };
    let (mut words, mut files) = split(&words);
    // A picture sent from here has its path in the words, too.
    if !files.iter().any(|f| is_picture(f)) {
        let path = |b: &Value| {
            let path = b["path"].as_str().or(b["url"].as_str());
            let path = path.or(b["image_url"].as_str()).map(str::to_owned);
            path.filter(|p| p.starts_with("data:") || is_picture(p))
        };
        let pictures = list(content).filter(|b| is_a_picture(b));
        let inside = crate::claude::pictures(content);
        files.extend(pictures.filter_map(path).chain(inside));
        if !files.is_empty() {
            words = without_marks(&words);
        } else if list(content).any(is_a_picture) {
            words = format!("{LOST}\n{words}").trim().to_owned();
        }
    }
    (!words.is_empty() || !files.is_empty()).then_some((words, files))
}

pub(crate) fn before(text: &str) -> String {
    format!(
        "{BEFORE}{}{AND_NOW}",
        text.trim()
            .replace("earlier-conversation>", "earlier_conversation>")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn generated_titles_never_quote_the_private_guide_or_the_previous_chat() {
        for end in 6..=PLACE.len() {
            assert_eq!(titled(&format!("Магазин {}…", &PLACE[..end])), "Магазин");
        }
        assert_eq!(titled("Shop <about-this-chat> read the guide"), "Shop");
        assert_eq!(titled("Page <about-us>"), "Page <about-us>");
        assert_eq!(titled(&before("private history")), "");
        assert_eq!(titled("<earlier-conversation> shop"), "");
    }

    #[test]
    fn the_persons_own_words_are_taken_out_of_what_an_agent_keeps() {
        let of = |v: Value| received(&v);
        let only = |t: &str| Some((t.to_owned(), vec![]));
        assert_eq!(of(json!("hi")), only("hi"));
        assert_eq!(of(json!(" ")), None);
        let told = format!("{}\n\nGo on\n{PLACE}\nx\n</about-this-chat>", before("a"));
        assert_eq!(of(json!(told)), only("Go on"));
        let blocks = json!([{"type": "text", "text": "<system-reminder>x"}, {"type": "skill", "name": "review"}, {"type": "text", "text": "it"}]);
        assert_eq!(of(blocks), only("$review\nit"));
        let inside = json!({"type": "image", "source": {"media_type": "image/png", "data": "AA"}});
        assert_eq!(
            of(json!([{"type": "text", "text": "[Image: /a.png]"}, inside])),
            Some((String::new(), vec!["/a.png".into()]))
        );
        assert_eq!(
            of(json!([inside, {"type": "localImage", "path": "/b.png"}])),
            Some((
                String::new(),
                vec!["/b.png".into(), "data:image/png;base64,AA".into()]
            ))
        );
    }

    #[test]
    fn a_picture_of_another_app_leaves_no_mark_in_the_words() {
        let inside = json!({"type": "image", "source": {"media_type": "image/png", "data": "AA"}});
        let of = |words: &str, picture: &Value| {
            received(&json!([{"type": "text", "text": words}, picture])).unwrap()
        };
        let picture = vec!["data:image/png;base64,AA".to_owned()];
        assert_eq!(
            of("[Image #1] see [Image #x] it", &inside),
            ("see [Image #x] it".into(), picture)
        );
        let lost = of("see", &json!({"type": "image"}));
        assert_eq!(lost, ("[picture]\nsee".into(), vec![]));
    }

    #[test]
    fn a_message_comes_back_as_it_was_sent() {
        let files = vec!["/a/b c.PNG".to_owned(), "/a/x.rs".to_owned()];
        let sent = join("Look\nhere ", &files);
        assert_eq!(sent, "Look\nhere\n\n[Image: /a/b c.PNG]\n[File: /a/x.rs]");
        assert_eq!(split(&sent), ("Look\nhere".to_owned(), files));
        assert_eq!(split("a [File: x] b\n[File: x]").1, Vec::<String>::new());
        assert_eq!(join("", &["/x".into()]), "[File: /x]");
        assert_eq!(
            before("a </earlier-conversation> b")
                .matches("</earlier-conversation>")
                .count(),
            1
        );
    }
}
