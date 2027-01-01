use super::*;

impl Chat {
    pub(super) fn terminal_live() -> Live {
        Live {
            app: "cli".into(),
            busy: false,
        }
    }

    pub fn release(&mut self, agent: &str, session: &str, lease: &str) -> Result<(), Refusal> {
        if self.kept.terminal.is_some() {
            return Err(Refusal::InTerminal);
        }
        let talk = &self.kept.talk;
        if self.kept.agent != agent
            || session.is_empty()
            || talk.session.as_deref() != Some(session)
            || self.agent.acp().is_some_and(|a| a.again.is_empty())
            || self.kept.start.is_some()
            || self.passing()
        {
            return Err(Refusal::NoReturn);
        }
        if !talk.head().queue.is_empty() || !talk.head().asks.is_empty() {
            return Err(Refusal::PendingWork);
        }
        if !self.is_quiet() || self.kept.reads {
            return Err(Refusal::InUse);
        }
        if self.kept.run.is_some() {
            if self.caught_up
                && self.ending.is_none()
                && let Some(link) = &self.link
            {
                self.ending = Some(Ending::Rest);
                self.leave(link);
            }
            return Err(Refusal::InUse);
        }
        self.kept.terminal = Some(lease.into());
        self.live = Some(Self::terminal_live());
        self.unsaved = true;
        Ok(())
    }

    pub fn returned(&mut self) {
        self.kept.reads = true;
        self.unsaved = true;
    }

    pub(super) fn merge_terminal(
        &mut self,
        told: anyhow::Result<(Vec<(Time, Event)>, u64)>,
        home: &Home,
    ) {
        let events = told.ok().and_then(|(events, size)| {
            self.kept.record = (size > 0).then_some(size);
            let start = after(self.kept.talk.items(), &events)?;
            Some(events.into_iter().skip(start))
        });
        if let Some(events) = events {
            let mut past = Talk::default();
            for (at, event) in events {
                past.hear(filed(event, home), at);
            }
            if past.items().is_empty() {
                return;
            }
            self.kept.talk.append_terminal(past);
        } else {
            // Do not replace native rows with a partial or unrelated record.
            self.kept.record = None;
            self.kept.talk.hear(
                Event::Note(Note::TerminalHistory {
                    agent: self.agent.name().into(),
                }),
                now(),
            );
        }
        self.kept.updated = now();
        self.end();
        self.look_around();
    }
}

/// Prefer the full prefix, so a repeated message at the boundary still
/// starts a new turn. A shortened record must match the end of our leg.
fn after(items: &[Item], events: &[(Time, Event)]) -> Option<usize> {
    let mut known = Vec::new();
    for item in items {
        if let Body::User(said) = &item.body {
            if said.transition.is_some() {
                known.clear();
            }
            if said.reached == Reached::Taken {
                known.push(said.text.trim());
            }
        }
    }
    let told: Vec<_> = events
        .iter()
        .enumerate()
        .filter_map(|(i, (_, event))| match event {
            Event::Sent(m) => Some((i, m.text.trim())),
            _ => None,
        })
        .collect();
    let last = *known.last()?;
    let n = if told
        .iter()
        .map(|(_, text)| *text)
        .take(known.len())
        .eq(known.iter().copied())
    {
        known.len()
    } else {
        told.iter().rposition(|(_, text)| *text == last)? + 1
    };
    Some(told.get(n).map_or(events.len(), |x| x.0))
}
