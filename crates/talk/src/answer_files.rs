//! A path is part of an answer only after an explicit selection on that
//! question. An ordinary message with files has a different destination.
use super::{Answer, Ask, AskWhat, Time, dispatch::Destination, snapshot, wire::Row};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX: usize = 100;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub chat: String,
    pub opened: Time,
    pub turn: u64,
    pub to: Destination,
    pub ask: Ask,
}

fn local(name: &str) -> bool {
    !name.is_empty()
        && !["hc://", "//", r"\\"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        && !name.chars().any(char::is_control)
}

impl Target {
    pub fn new(row: &Row, ask: &Ask) -> Option<Self> {
        if row.terminal.is_some()
            || row.live.is_some()
            || row.reading
            || snapshot::is_view(&row.chat)
            || !local(&row.folder)
            || row.project.starts_with("hc://")
            || ask.id.is_empty()
        {
            return None;
        }
        let AskWhat::Questions { questions } = &ask.what else {
            return None;
        };
        let mut unique = BTreeSet::new();
        if !questions.iter().any(|q| q.attachments)
            || questions
                .iter()
                .any(|q| q.id.is_empty() || !unique.insert(&q.id))
        {
            return None;
        }
        Some(Self {
            chat: row.chat.clone(),
            opened: row.opened,
            turn: row.turn,
            to: row.into(),
            ask: ask.clone(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WithFiles {
    pub expected: Target,
    pub answers: BTreeMap<String, Vec<String>>,
    pub files: BTreeMap<String, Vec<String>>,
}

impl WithFiles {
    /// For the bounded reader. Do not inspect supplied paths unless these
    /// are valid file questions with a nonempty answer for every step.
    pub fn paths(&self) -> Vec<String> {
        let AskWhat::Questions { questions } = &self.expected.ask.what else {
            return vec![];
        };
        if self.answers.len() != questions.len()
            || self.files.is_empty()
            || self.files.len() > questions.len()
        {
            return vec![];
        }
        let mut paths = Vec::new();
        let mut seen = 0;
        for question in questions {
            let Some(answer) = self.answers.get(&question.id) else {
                return vec![];
            };
            let Some(files) = self.files.get(&question.id) else {
                if answer.is_empty() {
                    return vec![];
                }
                continue;
            };
            seen += 1;
            if !question.attachments || files.is_empty() || files.len() > MAX - paths.len() {
                return vec![];
            }
            for file in files {
                if !local(file) || !std::path::Path::new(file).is_absolute() {
                    return vec![];
                }
                paths.push(file.clone());
            }
        }
        if seen != self.files.len() {
            return vec![];
        }
        paths
    }

    /// The bridge expects ordinary answer strings. Keep the appended paths
    /// quoted and independent of the person's option labels or free text.
    pub fn into_answer(mut self) -> Option<Answer> {
        if self.paths().is_empty() {
            return None;
        }
        for (id, files) in self.files {
            let answer = self.answers.get_mut(&id)?;
            let list = serde_json::to_string(&files).ok()?;
            answer.push(format!("Files: {list}"));
        }
        Some(Answer::Chosen(self.answers))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Question;

    fn form() -> WithFiles {
        let make = |id: &str, attachments| Question {
            id: id.into(),
            header: String::new(),
            text: id.into(),
            many: false,
            attachments,
            options: vec![],
        };
        let row = Row {
            chat: "a".into(),
            agent: "codex".into(),
            folder: "/w/shop".into(),
            ..Default::default()
        };
        let ask = Ask {
            id: "once".into(),
            from: None,
            what: AskWhat::Questions {
                questions: vec![make("code", true), make("color", false)],
            },
        };
        let name = if cfg!(windows) {
            "C:/shop/a file"
        } else {
            "/w/shop/a file"
        };
        WithFiles {
            expected: Target::new(&row, &ask).unwrap(),
            answers: BTreeMap::from([
                ("code".into(), vec![]),
                ("color".into(), vec!["red".into()]),
            ]),
            files: BTreeMap::from([("code".into(), vec![name.into()])]),
        }
    }

    #[test]
    fn only_a_custom_answer_accepts_local_paths_and_the_limit_covers_the_form() {
        let mut reply = form();
        let path = reply.paths().pop().unwrap();
        let Answer::Chosen(answer) = reply.clone().into_answer().unwrap() else {
            panic!()
        };
        assert_eq!(answer["color"], ["red"]);
        assert!(answer["code"][0].contains(&path));
        reply.files.insert("code".into(), vec![path.clone(); MAX]);
        assert_eq!(reply.paths().len(), MAX);
        reply.files.get_mut("code").unwrap().push(path.clone());
        assert!(reply.paths().is_empty());
        for key in ["color", "unknown"] {
            let mut reply = form();
            reply.files.insert(key.into(), vec![path.clone()]);
            assert!(reply.into_answer().is_none());
        }
        for wrong in [
            "relative",
            "hc://shop/a",
            "//wsl.localhost/shop/a",
            "/w/shop/x\ny",
        ] {
            let mut reply = form();
            reply.files.insert("code".into(), vec![wrong.into()]);
            assert!(reply.paths().is_empty());
        }
    }

    #[test]
    fn legacy_questions_do_not_advertise_file_support() {
        let old = r#"{"id":"q","text":"Which?","options":[]}"#;
        let question: Question = serde_json::from_str(old).unwrap();
        assert!(!question.attachments);
        assert_eq!(serde_json::to_string(&question).unwrap(), old);
    }
}
