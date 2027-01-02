use crate::*;
use talk::*;

/// A chat with an agent without its program: lines go in by hand.
pub struct Chat<B> {
    pub bridge: B,
    pub talk: Talk,
    pub settings: Settings,
    pub at: Time,
    pub unknown: Vec<String>,
}

impl<B: Bridge> Chat<B> {
    pub fn with(bridge: B, settings: Settings) -> Self {
        Self {
            bridge,
            talk: Talk::default(),
            settings,
            at: 0,
            unknown: vec![],
        }
    }

    fn apply(&mut self, heard: Heard) {
        self.at += 1;
        for event in heard.events {
            if let Event::Unknown(what) = &event {
                self.unknown.push(what.clone());
            }
            self.talk.hear(event, self.at);
        }
    }

    pub fn hear(&mut self, lines: impl IntoIterator<Item = Value>) {
        for line in lines {
            let mut out = Heard::default();
            self.bridge
                .heard(&line, &self.settings, self.at + 1, &mut out);
            self.apply(out);
        }
    }

    /// Writes what is due and answers what it wrote.
    pub fn go(&mut self, answers: &[(String, Answer)], stop: bool) -> Vec<Value> {
        let message = self.talk.due().cloned();
        let want = Want {
            settings: self.settings.clone(),
            message: message.as_ref(),
            mid: self.talk.busy(),
            answers,
            stop,
            ..Want::default()
        };
        let lines = self.bridge.next(&want);
        for line in &lines {
            let mut out = Heard::default();
            self.bridge.wrote(line, self.at + 1, &mut out);
            self.apply(out);
        }
        lines
    }

    pub fn say(&mut self, id: &str, words: &str) -> Vec<Value> {
        self.talk.queue(
            Message {
                id: id.into(),
                text: words.into(),
                ..Message::default()
            },
            true,
        );
        self.go(&[], false)
    }

    pub fn step(&self, id: &str) -> &Step {
        match &self.talk.item(id).expect("the step").body {
            Body::Step(step) => step,
            other => panic!("{other:?}"),
        }
    }

    pub fn texts(&self) -> Vec<&str> {
        self.talk
            .items()
            .iter()
            .filter_map(|i| {
                if let Body::Text { text } = &i.body {
                    Some(text.as_str())
                } else {
                    None
                }
            })
            .collect()
    }

    pub fn notes(&self) -> Vec<&Note> {
        self.talk
            .items()
            .iter()
            .filter_map(|i| {
                if let Body::Note(note) = &i.body {
                    Some(note)
                } else {
                    None
                }
            })
            .collect()
    }

    pub fn status(&self) -> Status {
        self.talk.head().status
    }
}
