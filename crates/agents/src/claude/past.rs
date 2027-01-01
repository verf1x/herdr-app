//! A conversation read back from the file Claude Code keeps of it.

use super::{Claude, problem};
use crate::{Heard, attach, list, text};
use memchr::memmem::Finder;
use serde_json::Value;
use std::collections::HashMap;
use talk::*;

/// Most of a file is bookkeeping: lines without any of these are not parsed.
const MARKS: [&str; 4] = [
    r#""type":"user""#,
    r#""type":"assistant""#,
    "compact_boundary",
    "queued_command",
];
/// How Claude Code begins what it writes in the person's name.
const NOISE: [&str; 6] = [
    "<command-",
    "<local-command",
    "<task-notification",
    "<system-reminder",
    "<bash-",
    "Caveat:",
];
const INTERRUPTED: &str = "[Request interrupted";

pub(crate) struct Reader {
    pub(crate) marks: [Finder<'static>; 4],
    told: Vec<(Time, Event)>,
    /// Knows the steps and the tasks.
    claude: Claude,
    /// Messages of the person by what they follow: where they begin, and the
    /// tasks at that moment. One more at the same place: the person went back.
    asked: HashMap<String, (usize, Vec<Task>)>,
    busy: bool,
    /// The tail is already on screen. Only emit the events before it.
    prefix: Option<usize>,
    /// The message of the agent that was a whole answer.
    whole: Option<String>,
    model: String,
    at: Time,
}

impl Reader {
    pub(crate) fn new() -> Self {
        Self {
            marks: MARKS.map(Finder::new),
            told: vec![],
            claude: Claude::default(),
            asked: HashMap::new(),
            busy: false,
            prefix: None,
            whole: None,
            model: String::new(),
            at: 0,
        }
    }

    pub(crate) fn line(&mut self, line: &[u8]) {
        if !self.marks.iter().any(|m| m.find(line).is_some()) {
            return;
        }
        let Ok(line) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        if line["isSidechain"] == true {
            return;
        }
        let at = time(&line).unwrap_or(self.at);
        let attached = &line["attachment"];
        if line["subtype"] == "compact_boundary" {
            let sizes = &line["compactMetadata"];
            let note = Note::Compacted {
                from: sizes["preTokens"].as_u64(),
                to: sizes["postTokens"].as_u64(),
            };
            self.told.push((at, Event::Note(note)));
        } else if attached["type"] == "queued_command" {
            // Said while the agent worked.
            if attached["commandMode"] == "prompt" {
                self.said(&line, &attached["prompt"], at);
            }
        } else {
            match text(&line, "type") {
                "user" => self.user(&line, at),
                "assistant" => self.assistant(&line, at),
                _ => {}
            }
        }
        self.at = at;
    }

    pub(crate) fn mark_tail(&mut self) {
        self.prefix = Some(self.told.len());
    }

    /// The end of the record closes the last turn. The boundary of a
    /// previous page does not: the first line there may finish a command
    /// that only exists here, or the next message may end a whole answer.
    pub(crate) fn end(mut self) -> Vec<(Time, Event)> {
        self.close(End::Done);
        if let Some(mut n) = self.prefix {
            while let Some((_, Event::StepEnded { .. } | Event::Ended(_) | Event::Rests)) =
                self.told.get(n)
            {
                n += 1;
            }
            self.told.truncate(n);
        }
        self.told
    }

    fn close(&mut self, end: End) {
        self.whole = None;
        if std::mem::take(&mut self.busy) {
            self.told.push((self.at, Event::Ended(end)));
            self.told.push((self.at, Event::Rests));
        }
    }

    fn user(&mut self, line: &Value, at: Time) {
        let content = &line["message"]["content"];
        if list(content).any(|b| b["type"] == "tool_result") {
            let mut line = line.clone();
            line["tool_use_result"] = line["toolUseResult"].take();
            let mut out = Heard::default();
            self.claude.results(&line, None, &mut out);
            let events = out.events.into_iter().map(|e| (at, e));
            return self.told.extend(events);
        }
        let first = content.as_str().or(content[0]["text"].as_str());
        if first.is_some_and(|w| w.starts_with(INTERRUPTED)) {
            self.at = at;
            return self.close(End::Stopped);
        }
        if ["isMeta", "isCompactSummary"]
            .iter()
            .all(|own| line[own] != true)
        {
            self.said(line, content, at);
        }
    }

    fn said(&mut self, line: &Value, content: &Value, at: Time) {
        let Some((words, files)) = attach::received(content).filter(is_typed) else {
            return;
        };
        let mid = line["attachment"].is_object();
        if !mid || self.whole.is_some() {
            self.close(End::Done);
        }
        if let Some(after) = line["parentUuid"].as_str().filter(|_| !mid) {
            match self.asked.get(after) {
                Some((place, tasks)) => {
                    self.told.truncate(*place);
                    if let Some(end) = &mut self.prefix {
                        *end = (*end).min(*place);
                    }
                    self.claude.tasks = tasks.clone();
                }
                None => {
                    let place = (self.told.len(), self.claude.tasks.clone());
                    self.asked.insert(after.to_owned(), place);
                }
            }
        }
        let id = text(line, "uuid").to_owned();
        let message = Message {
            id: id.clone(),
            text: words,
            files,
            now: false,
        };
        self.told.push((at, Event::Sent(message)));
        self.told.push((
            at,
            Event::Taken {
                turn: Some(id.clone()),
                id,
            },
        ));
        self.busy = true;
    }

    fn assistant(&mut self, line: &Value, at: Time) {
        let (id, message) = (text(line, "uuid"), &line["message"]);
        let name = text(message, "id");
        if self.whole.as_deref().is_some_and(|w| w != name) {
            self.close(End::Done);
        }
        if !std::mem::replace(&mut self.busy, true) {
            // It went on by itself: something in the background reported back.
            self.told.push((at, Event::Began));
        }
        let mut out = Heard::default();
        for (n, block) in list(&message["content"]).enumerate() {
            let id = format!("{id}:{n}");
            let words = |key: &str| Some(text(block, key).to_owned()).filter(|t| !t.is_empty());
            let said = match text(block, "type") {
                "tool_use" => {
                    self.claude.step(block, &mut out);
                    None
                }
                "text" if line["isApiErrorMessage"] == true => {
                    let words = words("text").unwrap_or_default();
                    let problem = problem(text(line, "error"), words.clone(), words, None);
                    self.at = at;
                    return self.close(End::Broken(problem));
                }
                "text" => words("text").map(|text| (false, text)),
                "thinking" => words("thinking").map(|text| (true, text)),
                _ => None,
            };
            out.events
                .extend(said.map(|(thought, text)| Event::Said { id, thought, text }));
        }
        let model = text(message, "model");
        if !model.is_empty() && !model.starts_with('<') && model != self.model {
            self.model = model.to_owned();
            out.tell(Event::Model(model.to_owned()));
        }
        let used = super::used(&message["usage"]);
        if used > 0 {
            out.tell(Event::Context { used, window: None });
        }
        self.told.extend(out.events.into_iter().map(|e| (at, e)));
        if message["stop_reason"] == "end_turn" {
            self.whole = Some(name.to_owned());
        }
    }
}

/// What the person said, not what Claude Code wrote in their name.
pub(crate) fn is_typed((words, _): &(String, Vec<String>)) -> bool {
    let words = words.trim_start();
    !words.starts_with(INTERRUPTED) && !NOISE.iter().any(|n| words.starts_with(n))
}

fn time(line: &Value) -> Option<Time> {
    let at: jiff::Timestamp = line["timestamp"].as_str()?.parse().ok()?;
    u64::try_from(at.as_millisecond()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(lines: &[&str]) -> Talk {
        let mut reader = Reader::new();
        lines.iter().for_each(|l| reader.line(l.as_bytes()));
        let mut talk = Talk::default();
        for (at, event) in reader.end() {
            talk.hear(event, at);
        }
        talk
    }

    fn told(talk: &Talk) -> Vec<String> {
        let word = |i: &Item| match &i.body {
            Body::User(s) if s.mid => format!("+{}", s.text),
            Body::User(s) => format!(">{}", s.text),
            Body::Text { text } => text.clone(),
            Body::Thought { text } => format!("({text})"),
            Body::Step(s) => format!("{:?}={}", s.state, s.out),
            Body::Note(n) => format!("{n:?}"),
            Body::Error(p) => format!("{:?}", p.why),
        };
        talk.items().iter().map(word).collect()
    }

    const ASKED: &str = r#"{"type":"user","uuid":"u1","parentUuid":null,"timestamp":"2026-01-01T00:00:00Z","message":{"content":"one"}}"#;

    #[test]
    fn a_conversation_comes_back_as_it_was_on_the_screen() {
        let talk = read(&[
            r#"{"type":"mode","mode":"x"}"#,
            ASKED,
            r#"{"type":"user","uuid":"m","isMeta":true,"message":{"content":"not said"}}"#,
            r#"{"type":"user","uuid":"c","message":{"content":"<command-name>/model</command-name>"}}"#,
            r#"{"type":"assistant","uuid":"a1","timestamp":"2026-01-01T00:00:01Z","message":{"id":"m1","model":"big","usage":{"input_tokens":5},"content":[{"type":"thinking","thinking":"hm"}],"stop_reason":"tool_use"}}"#,
            r#"{"type":"assistant","uuid":"a2","timestamp":"2026-01-01T00:00:02Z","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}],"stop_reason":"tool_use"}}"#,
            r#"{"type":"attachment","uuid":"q","attachment":{"type":"queued_command","commandMode":"prompt","prompt":"more"}}"#,
            r#"{"type":"attachment","uuid":"n","attachment":{"type":"queued_command","commandMode":"task-notification","prompt":"x"}}"#,
            r#"{"type":"user","uuid":"r1","timestamp":"2026-01-01T00:00:03Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"a.rs"}]},"toolUseResult":{"task":{"id":"1","subject":"Fix"}}}"#,
            r#"{"type":"assistant","uuid":"s","isSidechain":true,"message":{"content":[{"type":"text","text":"of a helper"}]}}"#,
            r#"{"type":"assistant","uuid":"a3","timestamp":"2026-01-01T00:00:09Z","message":{"id":"m2","content":[{"type":"text","text":"Done"}],"stop_reason":"end_turn"}}"#,
            r#"{"type":"assistant","uuid":"a4","message":{"id":"m3","content":[{"type":"text","text":"The job is over"}],"stop_reason":"end_turn"}}"#,
            r#"{"type":"system","subtype":"compact_boundary","uuid":"b","compactMetadata":{"preTokens":9,"postTokens":2}}"#,
            r#"{"type":"user","uuid":"h","isCompactSummary":true,"message":{"content":"a summary"}}"#,
        ]);
        let told = told(&talk);
        assert_eq!(
            told[..6],
            [
                ">one",
                "(hm)",
                "Done=a.rs",
                "+more",
                "Done",
                "The job is over"
            ]
        );
        assert_eq!(
            (told.len(), &told[6][..]),
            (7, "Compacted { from: Some(9), to: Some(2) }")
        );
        let done = &talk.items()[4];
        // The answer took nine seconds, and what follows is said by itself.
        assert_eq!(
            (done.over, done.end.unwrap() - talk.items()[0].at),
            (true, 9_000)
        );
        let head = talk.head();
        assert_eq!((head.status, talk.turns()), (Status::Idle, 2));
        assert_eq!((head.model.as_deref(), head.tasks.len()), (Some("big"), 1));
        assert_eq!(head.context.map(|c| c.0), Some(5));
        assert!(talk.heard() && talk.quiet());
    }

    #[test]
    fn a_message_said_anew_replaces_what_followed_it() {
        let first = [
            ASKED,
            r#"{"type":"assistant","uuid":"a1","parentUuid":"u1","message":{"id":"m1","content":[{"type":"text","text":"1"}]}}"#,
            r#"{"type":"user","uuid":"u2","parentUuid":"a1","message":{"content":"two"}}"#,
            r#"{"type":"assistant","uuid":"a2","parentUuid":"u2","message":{"id":"m2","content":[{"type":"text","text":"2"}]}}"#,
            r#"{"type":"user","uuid":"u3","parentUuid":"a1","message":{"content":"three"}}"#,
        ];
        assert_eq!(told(&read(&first)), [">one", "1", ">three"]);
        assert_eq!(told(&read(&first[..4])), [">one", "1", ">two", "2"]);
    }

    #[test]
    fn a_stop_and_an_error_end_a_turn() {
        let talk = read(&[
            ASKED,
            r#"{"type":"assistant","uuid":"a2","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}"#,
            r#"{"type":"user","uuid":"i","message":{"content":[{"type":"text","text":"[Request interrupted by user for tool use]"}]}}"#,
            r#"{"type":"user","uuid":"u2","parentUuid":"i","message":{"content":[{"type":"text","text":"go on"},{"type":"image","source":{"media_type":"image/png","data":"AA"}}]}}"#,
            r#"{"type":"assistant","uuid":"e","isApiErrorMessage":true,"error":"rate_limit","message":{"id":"m2","model":"<synthetic>","content":[{"type":"text","text":"used up"}]}}"#,
            "{\"type\":\"user\" broken",
        ]);
        assert_eq!(
            told(&talk),
            [
                ">one",
                "Stopped=",
                "Stopped",
                ">go on",
                "Limit { until: None }"
            ]
        );
        assert_eq!(
            (talk.ended(), talk.head().model.clone()),
            (Ended::Broken, None)
        );
        assert!(
            matches!(&talk.items()[3].body, Body::User(s) if s.files == ["data:image/png;base64,AA"])
        );
    }
}
