//! The way through what an agent asks: one question after another, then all
//! the answers at once.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::{Duration, Instant};
use talk::*;

/// A press so soon after a card appeared was meant for the one before.
const GUARD: Duration = Duration::from_millis(350);

/// One card per watch, with a separate slot for a child on the parent's page.
/// A withdrawal must retire the instance even if the same question comes
/// back before GPUI draws the next frame.
#[derive(Default)]
pub(crate) struct Form(RefCell<Option<Instance>>);

/// The immutable card shared by the watch, the picker and a pending reply.
#[derive(Debug, PartialEq)]
pub(crate) struct Card {
    pub chat: String,
    pub turn: u64,
    pub ask: Ask,
}

struct Instance {
    card: Rc<Card>,
    saved: Option<Box<Walk>>,
}

impl Form {
    pub fn follow(&self, walk: &Walk) {
        self.0.replace(Some(Instance {
            card: walk.card.clone(),
            saved: None,
        }));
    }

    pub fn retain(&mut self, current: impl FnOnce(&Card) -> bool) {
        self.0.get_mut().take_if(|f| !current(&f.card));
    }

    pub fn current(&self, card: &Rc<Card>) -> bool {
        self.0
            .borrow()
            .as_ref()
            .is_some_and(|f| Rc::ptr_eq(&f.card, card))
    }

    pub fn leave(&self, walk: Walk) {
        if let Some(f) = self.0.borrow_mut().as_mut()
            && Rc::ptr_eq(&f.card, &walk.card)
        {
            f.saved = Some(Box::new(walk));
        }
    }

    pub fn take(&self) -> Option<Walk> {
        self.0.borrow_mut().as_mut()?.saved.take().map(|w| *w)
    }
}

/// Where the person is in one [`Ask`].
#[derive(Clone, Debug, PartialEq)]
pub struct Walk {
    pub(crate) card: Rc<Card>,
    /// Which question is on the screen.
    pub at: usize,
    pub ticked: BTreeSet<usize>,
    /// Kept separate until the form goes to the agent in one request.
    pub earlier: Vec<crate::notes::Note>,
    pub(crate) files: Option<crate::composer::answer_files::Selection>,
    answers: BTreeMap<String, Vec<String>>,
    since: Instant,
}

impl Walk {
    pub fn new(chat: &str, ask: &Ask, turn: u64, now: Instant) -> Self {
        Self {
            card: Rc::new(Card {
                chat: chat.to_owned(),
                ask: ask.clone(),
                turn,
            }),
            at: 0,
            ticked: BTreeSet::new(),
            earlier: vec![],
            files: None,
            answers: BTreeMap::new(),
            since: now,
        }
    }

    pub fn returning(mut self, now: Instant) -> Self {
        self.since = now;
        self
    }

    /// Whether a press is meant for what is on the screen.
    pub fn is_ready(&self, now: Instant) -> bool {
        now.duration_since(self.since) >= GUARD
    }

    /// A press on an option: the answer where there can be one, a tick where
    /// there can be many. Some: all questions have their answers.
    pub fn pick(&mut self, questions: &[Question], option: usize, now: Instant) -> Option<Answer> {
        let question = questions.get(self.at)?;
        if question.many {
            if !self.ticked.remove(&option) {
                self.ticked.insert(option);
            }
            return None;
        }
        let choice = question.options.get(option)?;
        self.next(questions, Some(&choice.label), now)
    }

    /// Goes on with what is ticked and with the person's own words.
    pub fn next(
        &mut self,
        questions: &[Question],
        words: Option<&str>,
        now: Instant,
    ) -> Option<Answer> {
        let question = questions.get(self.at)?;
        let ticked = self.ticked.iter().filter_map(|&n| question.options.get(n));
        let mut answer: Vec<String> = ticked.map(|o| o.label.clone()).collect();
        answer.extend(words.map(str::to_owned));
        if answer.is_empty()
            && self
                .files
                .as_ref()
                .is_none_or(|f| f.paths(&question.id).is_empty())
        {
            return None;
        }
        // The engine retires the card. Until then a refusal must leave the
        // earlier steps and the final checkboxes exactly as they were.
        if self.at + 1 == questions.len() {
            let mut answers = self.answers.clone();
            answers.insert(question.id.clone(), answer);
            return Some(Answer::Chosen(answers));
        }
        self.answers.insert(question.id.clone(), answer);
        self.ticked.clear();
        self.at += 1;
        self.since = now;
        None
    }
}

/// What words in the field say to an ask that is not a question: not this, but that.
pub fn refuse(words: &str) -> Answer {
    Answer::Deny(words.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(id: &str, many: bool) -> Question {
        let option = |label: &str| Choice {
            label: label.into(),
            about: String::new(),
        };
        Question {
            id: id.into(),
            header: String::new(),
            text: String::new(),
            many,
            attachments: false,
            options: ["a", "b", "c"].map(option).into(),
        }
    }

    #[test]
    fn questions_go_one_after_another_and_the_answers_together() {
        let questions = [
            question("1", false),
            question("2", true),
            question("3", false),
        ];
        let ask = Ask {
            id: "x".into(),
            from: None,
            what: AskWhat::Questions {
                questions: questions.to_vec(),
            },
        };
        let start = Instant::now();
        let mut walk = Walk::new("shop", &ask, 1, start);
        assert!(!walk.is_ready(start) && walk.is_ready(start + GUARD));
        assert_eq!(walk.pick(&questions, 1, start + GUARD), None);
        // The next question is another card: the same press must not answer it.
        assert!(walk.at == 1 && !walk.is_ready(start + GUARD));
        assert_eq!(walk.next(&questions, None, start), None);
        for option in [2, 0, 1, 0] {
            assert_eq!(walk.pick(&questions, option, start), None);
        }
        assert_eq!((walk.at, walk.ticked.len()), (1, 2));
        assert_eq!(walk.next(&questions, Some("and d"), start), None);
        let answers = |all: &[(&str, &[&str])]| {
            let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
            Answer::Chosen(all.iter().map(|a| (a.0.to_owned(), own(a.1))).collect())
        };
        assert_eq!(
            walk.next(&questions, Some("mine"), start),
            Some(answers(&[
                ("1", &["b"]),
                ("2", &["b", "c", "and d"]),
                ("3", &["mine"])
            ]))
        );
        assert_eq!(walk.at, 2);
        assert_eq!(
            walk.pick(&questions, 0, start),
            Some(answers(&[
                ("1", &["b"]),
                ("2", &["b", "c", "and d"]),
                ("3", &["a"])
            ]))
        );
    }
}
