//! The bounded folder reader has checked all the paths. The actual
//! question may have changed while that reader was outside the engine.
use super::*;
use talk::answer_files::{Target, WithFiles};

impl Chat {
    pub fn answer_files(
        &mut self,
        mut reply: WithFiles,
        inspected: usize,
        mark: Option<talk::wire::Operation>,
    ) -> Result<(), Refusal> {
        if inspected == 0 || inspected != reply.paths().len() {
            return Err(Refusal::FolderUnavailable);
        }
        reply.expected.ask.id = self
            .provider_id(&reply.expected.ask.id)
            .ok_or(Refusal::Answered)?;
        let id = &reply.expected.ask.id;
        let mut current = self.kept.talk.head().asks.iter().filter(|a| &a.id == id);
        let Some(ask) = current.next() else {
            return Err(Refusal::Answered);
        };
        if current.next().is_some()
            || self.answers.iter().any(|(a, _)| a == id)
            || self.ending.is_some()
            || self.stop.is_some()
            || self.kept.changes.original().is_some()
            || self.link.is_none()
            || self.kept.run.is_none()
            || !self.caught_up
            || Target::new(&self.row(), ask).as_ref() != Some(&reply.expected)
        {
            return Err(Refusal::NotWaiting);
        }
        let id = id.clone();
        let answer = reply.into_answer().ok_or(Refusal::NotWaiting)?;
        if !self.answer_provider(id.clone(), answer) {
            return Err(Refusal::Answered);
        }
        self.kept
            .run
            .as_mut()
            .expect("live host")
            .file_answers
            .insert(id, mark);
        Ok(())
    }
}
