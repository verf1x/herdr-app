//! What Claude Code writes of a conversation on the disk. Only read, never written.

use super::past::is_typed;
use crate::{attach, list, text};
use memchr::memmem;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use talk::{Live, clip, neat};

/// What was said first stands near the beginning, but a picture may come before it.
const HEAD: [u64; 3] = [32 * 1024, 256 * 1024, 4 * 1024 * 1024];
/// The longest first message that is a title.
const LONGEST: usize = 80;
/// The title stands near the end: Claude Code writes it anew as the file grows.
const TAIL: u64 = 512 * 1024;

/// What a file says of its conversation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub folder: String,
    pub title: String,
    pub branch: Option<String>,
    /// The program that began it.
    pub app: String,
}

/// None: nobody has said anything there.
pub(crate) fn card(path: &Path) -> Option<Card> {
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let mut read = |from: u64, most: u64| {
        let mut part = vec![];
        file.seek(SeekFrom::Start(from)).ok()?;
        (&mut file).take(most).read_to_end(&mut part).ok()?;
        Some(String::from_utf8_lossy(&part).into_owned())
    };
    let mut first = First::default();
    for most in HEAD {
        first = First::of(&read(0, most)?);
        if first.is_whole() || size <= most {
            break;
        }
    }
    let tail = read(size.saturating_sub(TAIL), TAIL)?;
    let said = || Some(first.said?).filter(|s| !s.is_empty());
    Some(Card {
        title: title_in(&tail).or_else(said)?,
        branch: branch_in(&tail),
        folder: first.folder?,
        app: first.app,
    })
}

/// What the first lines of a file tell.
#[derive(Default)]
struct First {
    folder: Option<String>,
    said: Option<String>,
    app: String,
}

impl First {
    fn of(head: &str) -> Self {
        let mut first = Self::default();
        let lines = head
            .lines()
            .filter(|l| l.contains("\"cwd\"") || l.contains("\"user\""));
        for line in lines.filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
            if first.folder.is_none() {
                first.folder = line["cwd"].as_str().map(str::to_owned);
            }
            if first.app.is_empty() {
                first.app = text(&line, "entrypoint").to_owned();
            }
            let own = ["isMeta", "isSidechain", "isCompactSummary"];
            if first.said.is_none() && line["type"] == "user" && own.iter().all(|o| line[o] != true)
            {
                let content = &line["message"]["content"];
                let told = list(content).any(|b| b["type"] == "tool_result");
                let said = attach::received(content).filter(|s| !told && is_typed(s));
                first.said = said.map(|(words, _)| clip(&neat(attach::titled(&words)), LONGEST));
            }
            if first.is_whole() {
                break;
            }
        }
        first
    }

    fn is_whole(&self) -> bool {
        self.folder.is_some() && self.said.is_some()
    }
}

/// The branch it was on last. `HEAD` says that there was none.
fn branch_in(tail: &str) -> Option<String> {
    let last = tail.rsplit("\"gitBranch\":\"").next()?;
    let branch = last.split_once('"')?.0;
    let some = last.len() < tail.len() && !branch.is_empty() && branch != "HEAD";
    some.then(|| branch.to_owned())
}

/// Conversations that some program has open right now, by their names: the
/// program's number, what it is and the name it shows.
pub(crate) fn live() -> Vec<(String, u32, Live, Option<String>)> {
    let files = folder().and_then(|f| std::fs::read_dir(f.join("sessions")).ok());
    let one = |entry: std::fs::DirEntry| {
        let open: Value = serde_json::from_slice(&std::fs::read(entry.path()).ok()?).ok()?;
        // One that is made up says nothing.
        let given = matches!(text(&open, "nameSource"), "auto" | "user");
        let name = open["name"].as_str().filter(|_| given).map(str::to_owned);
        let live = Live {
            app: open["entrypoint"].as_str().unwrap_or("cli").to_owned(),
            busy: open["status"] == "busy",
        };
        let pid = u32::try_from(open["pid"].as_u64()?).ok()?;
        Some((open["sessionId"].as_str()?.to_owned(), pid, live, name))
    };
    files
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(one)
        .collect()
}

/// The title Claude Code made up, or that was given to it with `/rename`.
pub(crate) fn title(session: &str) -> Option<String> {
    let mut file = File::open(file(session)?).ok()?;
    let size = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(TAIL))).ok()?;
    let mut tail = vec![];
    file.take(TAIL).read_to_end(&mut tail).ok()?;
    title_in(&String::from_utf8_lossy(&tail))
}

/// The record that stood right before a message: a conversation that is cut
/// after it has nothing of the message and of what came later.
pub(crate) fn before(file: &Path, message: &str) -> Option<String> {
    let mut file = BufReader::with_capacity(1 << 20, File::open(file).ok()?);
    let named = memmem::Finder::new(message.as_bytes());
    let mut line = vec![];
    while crate::record_line(&mut file, u64::MAX, &mut line, std::slice::from_ref(&named)).ok()? > 0
    {
        // Those that came after it name it, too.
        if named.find(&line).is_some()
            && let Ok(record) = serde_json::from_slice::<Value>(&line)
            && record["uuid"] == message
        {
            return record["parentUuid"].as_str().map(str::to_owned);
        }
    }
    None
}

/// Where Claude Code keeps what is its own.
pub(crate) fn folder() -> Option<PathBuf> {
    if let Some(home) = crate::LINUX_HOME.get() {
        return Some(home.join(".claude"));
    }
    let own = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty());
    Some(match own {
        Some(own) => PathBuf::from(own),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".claude"),
    })
}

/// The folder of a project is named by its path, in a way that has changed
/// before; the session is looked for by its own name.
pub(crate) fn file(session: &str) -> Option<PathBuf> {
    let name = format!("{session}.jsonl");
    let projects = std::fs::read_dir(folder()?.join("projects")).ok()?;
    projects
        .flatten()
        .map(|project| project.path().join(&name))
        .find(|p| p.is_file())
}

fn title_in(tail: &str) -> Option<String> {
    let last = |kind: &str, field: &str| {
        let lines = tail.lines().rev().filter(|l| l.contains(kind));
        lines
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|line| line["type"] == kind)
            .map(|line| text(&line, field).trim().to_owned())
            .filter(|title| !title.is_empty())
    };
    last("custom-title", "customTitle").or_else(|| {
        last("ai-title", "aiTitle")
            .map(|name| attach::titled(&name).to_owned())
            .filter(|name| !name.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_says_what_the_conversation_is_about() {
        let file = std::env::temp_dir().join(format!("hn-card-{}.jsonl", std::process::id()));
        let of = |lines: &[String]| {
            std::fs::write(&file, lines.join("\n")).unwrap();
            card(&file)
        };
        let said = |words: &str, branch: &str| {
            format!(
                r#"{{"type":"user","cwd":"/w/shop","entrypoint":"cli","message":{{"content":"{words}"}},"gitBranch":"{branch}"}}"#
            )
        };
        let long = said(&"x".repeat(300_000), "main");
        let meta = r#"{"type":"user","isMeta":true,"cwd":"/w/shop","message":{"content":"no"}}"#;
        let title = r#"{"type":"ai-title","aiTitle":"Login page"}"#;
        assert_eq!(of(&[meta.into(), said("<command-name>x", "main")]), None);
        let one = of(&[
            meta.into(),
            said("# Fix it\\nplease", "main"),
            said("b", "HEAD"),
        ]);
        let one = one.unwrap();
        assert_eq!((&one.title[..], &one.folder[..]), ("Fix it …", "/w/shop"));
        assert_eq!((one.branch, &one.app[..]), (None, "cli"));
        let far = of(&[long, title.into()]).unwrap();
        assert_eq!(
            (&far.title[..], far.branch.as_deref()),
            ("Login page", Some("main"))
        );
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_conversation_is_cut_after_the_record_before_a_message() {
        let file = std::env::temp_dir().join(format!("hn-before-{}.jsonl", std::process::id()));
        let lines = [
            r#"{"type":"user","uuid":"u1","parentUuid":null}"#,
            r#"{"type":"assistant","uuid":"a1","parentUuid":"u1"}"#,
            r#"{"type":"user","uuid":"u2","parentUuid":"a1"}"#,
            r#"{"type":"assistant","uuid":"a2","parentUuid":"u2"}"#,
        ];
        std::fs::write(&file, lines.join("\n")).unwrap();
        let of = |message| before(&file, message);
        assert_eq!(
            (of("u2").as_deref(), of("u1"), of("u3")),
            (Some("a1"), None, None)
        );
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn the_last_title_counts_and_the_persons_before_all() {
        assert_eq!(
            title_in(r#"{"type":"ai-title","aiTitle":"Shop <about-this-c"}"#).as_deref(),
            Some("Shop")
        );
        assert_eq!(
            title_in(r#"{"type":"custom-title","customTitle":"Shop <about-this-c"}"#).as_deref(),
            Some("Shop <about-this-c")
        );
        let made = r#"{"type":"ai-title","aiTitle":"Login page"}"#;
        let anew = r#"{"type":"ai-title","aiTitle":"Login and logout"}"#;
        let own = r#"{"type":"custom-title","customTitle":"Door"}"#;
        // Someone speaks of a title: that is none.
        let talk =
            r#"{"type":"user","message":{"content":"what is an ai-title? a custom-title?"}}"#;
        let of = |lines: &[&str]| title_in(&lines.join("\n"));
        assert_eq!(of(&["cut\"}", talk]), None);
        assert_eq!(of(&[made, talk]).as_deref(), Some("Login page"));
        assert_eq!(of(&[made, anew]).as_deref(), Some("Login and logout"));
        assert_eq!(of(&[own, anew, talk]).as_deref(), Some("Door"));
    }
}
