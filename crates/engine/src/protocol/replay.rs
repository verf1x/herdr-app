//! Replay only the projected messages, never the process that sent them.
//! The baseline is the result of reading that same projection at export time.
//! It can catch protocol regressions without storing any original events.
use super::{Frame, Trace, shape::Shape};
use agents::{Agent, Begin, Heard};
use anyhow::{Context, Result, ensure};
use talk::{End, Event, Settings};

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Kind {
    Offers,
    Servers,
    Goal,
    GoalControls,
    Suggestion,
    Began,
    Done,
    Stopped,
    Failed,
    Rests,
    Sent,
    Compacting,
    Steered,
    Unconfirmed,
    Taken,
    Unsent,
    Refused,
    ReasoningDelta,
    AnswerDelta,
    Reasoning,
    Answer,
    Answered,
    Step,
    Output,
    StepUpdate,
    StepEnded,
    Job,
    JobUpdate,
    JobBackground,
    JobLog,
    JobEnded,
    Inner,
    InnerEnded,
    Asked,
    Unasked,
    Tasks,
    Context,
    ResetModel,
    Model,
    Session,
    Title,
    Cleared,
    Held,
    Freed,
    Note,
    NoteOnce,
    Gone,
    Replied,
    Unknown,
}

impl Trace {
    // Listing and exporting a valid older sample must remain possible
    // even if the current version of a bridge behaves differently.
    pub fn filter(&mut self, recording: bool) -> Result<()> {
        ensure!(
            self.version == 1 && !self.frames.is_empty() && self.frames.len() <= super::ROWS,
            "Invalid protocol sample"
        );
        Agent::find(&self.agent).context("Unknown agent in protocol sample")?;
        let mut shape = Shape::default();
        for (i, frame) in self.frames.iter_mut().enumerate() {
            let projected = shape
                .packet(&frame.packet)
                .context("Unsupported protocol data")?;
            if recording {
                frame.packet = projected;
            } else {
                ensure!(
                    frame.packet == projected,
                    "Unfiltered protocol data on line {}",
                    i + 1
                );
            }
        }
        Ok(())
    }

    pub fn replay(&mut self, recording: bool) -> Result<()> {
        let agent = Agent::find(&self.agent).context("Unknown agent in protocol sample")?;
        let settings = Settings::default();
        let (_, mut bridge) = agent.begin(&Begin::New("sample".into()), &settings, ".", vec![]);
        for (
            i,
            Frame {
                out,
                packet,
                events,
            },
        ) in self.frames.iter_mut().enumerate()
        {
            let mut heard = Heard::default();
            let at = i as u64 + 1;
            if *out {
                bridge.wrote(packet, at, &mut heard);
            } else {
                bridge.heard(packet, &settings, at, &mut heard);
            }
            let mut observed: Vec<_> = heard.events.iter().map(kind).collect();
            if heard.offers.is_some() {
                observed.push(Kind::Offers);
            }
            if heard.servers.is_some() {
                observed.push(Kind::Servers);
            }
            if recording {
                *events = observed;
            } else {
                ensure!(
                    *events == observed,
                    "Protocol replay differed at line {}",
                    i + 1
                );
            }
        }
        Ok(())
    }
}

fn kind(event: &Event) -> Kind {
    use Event::*;
    match event {
        Goal(_) => Kind::Goal,
        GoalControls => Kind::GoalControls,
        Suggestion(_) => Kind::Suggestion,
        Began => Kind::Began,
        Ended(End::Done) => Kind::Done,
        Ended(End::Stopped) => Kind::Stopped,
        Ended(End::Broken(_)) => Kind::Failed,
        Rests => Kind::Rests,
        Sent(_) => Kind::Sent,
        Compacting { .. } => Kind::Compacting,
        Steered(_) => Kind::Steered,
        Unconfirmed { .. } => Kind::Unconfirmed,
        Taken { .. } => Kind::Taken,
        Unsent { .. } => Kind::Unsent,
        Refused(_) => Kind::Refused,
        Grew { thought: true, .. } => Kind::ReasoningDelta,
        Grew { .. } => Kind::AnswerDelta,
        Said { thought: true, .. } => Kind::Reasoning,
        Said { .. } => Kind::Answer,
        Answered => Kind::Answered,
        Step { .. } => Kind::Step,
        Prints { .. } => Kind::Output,
        StepUpdate { .. } => Kind::StepUpdate,
        StepEnded { .. } => Kind::StepEnded,
        Job(_) => Kind::Job,
        JobNow { .. } => Kind::JobUpdate,
        JobBack { .. } => Kind::JobBackground,
        JobLog { .. } => Kind::JobLog,
        JobEnded { .. } => Kind::JobEnded,
        Inner { .. } => Kind::Inner,
        InnerEnded { .. } => Kind::InnerEnded,
        Asked(_) => Kind::Asked,
        Unasked { .. } => Kind::Unasked,
        Tasks(_) => Kind::Tasks,
        Context { .. } => Kind::Context,
        ResetModel => Kind::ResetModel,
        Model(_) => Kind::Model,
        Session(_) => Kind::Session,
        Title(_) => Kind::Title,
        Cleared => Kind::Cleared,
        Held(_) => Kind::Held,
        Freed => Kind::Freed,
        Note(_) => Kind::Note,
        NoteOnce(_) => Kind::NoteOnce,
        Gone(_) => Kind::Gone,
        Replied { .. } => Kind::Replied,
        Unknown(_) => Kind::Unknown,
    }
}
