//! Threads Codex keeps, as its app-server tells of them.

use super::{Codex, items};
use crate::{Begin, Heard, attach, list, text};
use serde_json::Value;
use talk::*;

/// The longest first message that is a title.
const LONGEST: usize = 80;

/// A thread in the list. None: nothing was said in it.
pub(crate) fn listed(thread: &Value) -> Option<Past> {
    let title = [text(thread, "name"), text(thread, "preview")]
        .into_iter()
        .map(attach::titled)
        .map(|t| neat(&attach::received(&t.into()).unwrap_or_default().0))
        .find(|t| !t.is_empty())?;
    let branch = thread["gitInfo"]["branch"].as_str();
    Some(Past {
        agent: "codex".into(),
        session: thread["id"].as_str()?.to_owned(),
        folder: thread["cwd"].as_str()?.to_owned(),
        title: clip(&title, LONGEST),
        branch: branch.filter(|b| !b.is_empty()).map(str::to_owned),
        created: thread["createdAt"]
            .as_u64()
            .unwrap_or_default()
            .saturating_mul(1000),
        updated: thread["updatedAt"].as_u64()?.saturating_mul(1000),
        ..Past::default()
    })
}

pub(crate) fn read(thread: &Value) -> Vec<(Time, Event)> {
    let mut told = vec![];
    if let Some(model) = thread["model"].as_str() {
        told.push((0, Event::Model(model.to_owned())));
    }
    let mut codex = Codex::new(&Begin::New(String::new()), text(thread, "cwd"));
    let seconds = |turn: &Value, key: &str| turn[key].as_u64().map(|s| s * 1000);
    let mut at = 0;
    for turn in list(&thread["turns"]) {
        at = seconds(turn, "startedAt").unwrap_or(at);
        let mut first = true;
        for item in list(&turn["items"]) {
            let ended = item["completedAtMs"].as_u64();
            at = ended.or(item["startedAtMs"].as_u64()).unwrap_or(at);
            let mut out = Heard::default();
            if item["type"] == "enteredReviewMode" {
                codex.reviewing = true;
                if std::mem::take(&mut first) {
                    let id = text(item, "id").to_owned();
                    let subject = text(item, "review");
                    out.tell(Event::Sent(Message {
                        id: id.clone(),
                        text: format!("/review {subject}").trim_end().to_owned(),
                        ..Message::default()
                    }));
                    out.tell(Event::Taken {
                        id,
                        turn: turn["id"].as_str().map(Into::into),
                    });
                }
            } else if item["type"] == "userMessage" {
                let Some((words, files)) = attach::received(&item["content"]) else {
                    continue;
                };
                let id = item["clientId"].as_str().unwrap_or(text(item, "id"));
                out.tell(Event::Sent(Message {
                    id: id.into(),
                    text: words,
                    files,
                    now: false,
                }));
                let turn = turn["id"].as_str().filter(|_| std::mem::take(&mut first));
                out.tell(Event::Taken {
                    id: id.into(),
                    turn: turn.map(Into::into),
                });
            } else {
                codex.item(item, true, at, &mut out);
                // Its own thread knows how it ended; here it is only over.
                if items::born(item).is_some() {
                    out.tell(Event::StepEnded {
                        id: text(item, "id").into(),
                        state: items::state(item),
                        out: String::new(),
                        edits: None,
                        pictures: vec![],
                        answers: vec![],
                    });
                }
            }
            told.extend(out.events.into_iter().map(|e| (at, e)));
        }
        at = seconds(turn, "completedAt").unwrap_or(at);
        let mut out = Heard::default();
        codex.kids.clear();
        codex.turn_over(turn, &mut out);
        told.extend(out.events.into_iter().map(|e| (at, e)));
        // A stopped one keeps the queue waiting, and here there is none.
        told.push((at, Event::Rests));
    }
    told
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_thread_comes_back_turn_by_turn() {
        let thread = json!({"id": "t", "cwd": "/w/shop", "model": "big", "turns": [
            {"id": "a", "status": "completed", "startedAt": 10, "completedAt": 19, "items": [
                {"type": "userMessage", "id": "u1", "clientId": "m1", "content": [{"type": "text", "text": "look\n\n[File: /w/a.rs]"}], "startedAtMs": 10_000},
                {"type": "commandExecution", "id": "c1", "command": "/bin/zsh -lc ls", "status": "failed", "aggregatedOutput": "no", "processId": "p", "completedAtMs": 12_000},
                {"type": "userMessage", "id": "u2", "content": [{"type": "text", "text": "and here"}]},
                {"type": "subAgentActivity", "id": "k", "kind": "started", "agentThreadId": "x", "agentPath": "/root/find_it"},
                {"type": "agentMessage", "id": "w1", "text": "Done", "phase": "final_answer", "completedAtMs": 18_000},
            ]},
            {"id": "b", "status": "failed", "error": {"message": "used up", "codexErrorInfo": "usageLimitExceeded"}, "items": [
                {"type": "userMessage", "id": "u3", "content": [{"type": "text", "text": "more"}]},
            ]},
        ]});
        let mut talk = Talk::default();
        for (at, event) in read(&thread) {
            assert!(!matches!(event, Event::Unknown(_)), "{event:?}");
            talk.hear(event, at);
        }
        let user = |n: usize| match &talk.items()[n].body {
            Body::User(s) => (s.text.as_str(), s.turn.as_deref(), s.mid),
            other => panic!("{other:?}"),
        };
        assert_eq!(user(0), ("look", Some("a"), false));
        assert_eq!(user(2), ("and here", None, true));
        assert_eq!(user(5), ("more", Some("b"), false));
        let state = |n: usize| match &talk.items()[n].body {
            Body::Step(s) => s.state,
            other => panic!("{other:?}"),
        };
        assert_eq!((state(1), state(3)), (StepState::Failed, StepState::Done));
        assert_eq!(
            (talk.items()[4].end, talk.ended()),
            (Some(19_000), Ended::Broken)
        );
        assert!(talk.quiet() && talk.head().jobs.is_empty());
        assert_eq!(talk.head().model.as_deref(), Some("big"));
    }

    #[test]
    fn a_listed_thread_has_a_name_or_its_first_words() {
        let thread = |name: Value, preview: &str| json!({"id": "t", "cwd": "/w/shop", "name": name, "preview": preview, "updatedAt": 7, "gitInfo": {"branch": "main"}});
        let of = |v: Value| listed(&v).map(|p| p.title);
        assert_eq!(
            of(thread(Value::Null, "# Fix it\nnow")).as_deref(),
            Some("Fix it …")
        );
        assert_eq!(of(thread("Login".into(), "x")).as_deref(), Some("Login"));
        assert_eq!(of(thread(Value::Null, " ")), None);
        let one = listed(&thread(Value::Null, "x")).unwrap();
        assert_eq!((one.branch.as_deref(), one.updated), (Some("main"), 7_000));
    }
}
