//! A change of agent belongs to one queued message. It survives the old
//! host closing and a restart between opening the next session and sending.
use super::*;
use talk::wire::NextAgent;

#[derive(Default, Debug, Serialize, Deserialize)]
pub(super) struct Changes {
    #[serde(default)]
    pub(super) waiting: BTreeMap<String, NextAgent>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    edits: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) urgent: Option<(String, u64)>,
    #[serde(default)]
    parts: BTreeMap<String, Part>,
    #[serde(default)]
    archived: Vec<(String, String)>,
    #[serde(default)]
    joined: bool,
    opening: Option<Opening>,
    pub(super) before: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Opening {
    message: String,
    agent: String,
    old: Part,
    previous: Option<Vec<String>>,
    model: Option<String>,
    context: Option<(u64, u64)>,
    title: Option<String>,
    before: Option<String>,
    start: Option<Start>,
    found: bool,
    record: Option<u64>,
    before_plan: Option<Access>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Part {
    session: Option<String>,
    settings: Settings,
    end: usize,
}

impl Changes {
    pub(super) fn taken(&self, id: &str) -> bool {
        self.edits.iter().any(|(taken, _)| taken == id)
    }

    fn took(&mut self, id: &str, ticket: String) {
        self.edits.push((id.to_owned(), ticket));
        self.edits.drain(..self.edits.len().saturating_sub(32));
    }

    pub(super) fn fresh(&mut self) -> Self {
        Self {
            waiting: std::mem::take(&mut self.waiting),
            urgent: self.urgent.take(),
            edits: std::mem::take(&mut self.edits),
            ..Default::default()
        }
    }
    pub(super) fn original(&self) -> Option<(&str, &Settings, &Option<String>)> {
        self.opening
            .as_ref()
            .map(|o| (o.agent.as_str(), &o.old.settings, &o.old.session))
    }
    pub(super) fn any(&self) -> bool {
        self.joined || !self.parts.is_empty() || self.opening.is_some() || self.before.is_some()
    }
    pub(super) fn others(&self) -> BTreeMap<String, Settings> {
        self.parts
            .iter()
            .map(|(id, p)| (id.clone(), p.settings.clone()))
            .collect()
    }
    pub(super) fn sessions(&self) -> Vec<(String, String)> {
        self.parts
            .iter()
            .filter_map(|(id, p)| Some((id.clone(), p.session.clone()?)))
            .chain(self.archived.iter().cloned())
            .collect()
    }
}

impl Chat {
    pub(super) fn retold(&self) -> bool {
        self.kept.changes.any() || self.agent.acp().is_some()
    }

    /// The local journal is authoritative across agents. A cut must not
    /// resume any session that could still remember the removed suffix.
    pub(super) fn retell_after_cut(&mut self) {
        let kept = &mut self.kept;
        let mut archived = kept.changes.sessions();
        if let Some(session) = &kept.talk.session {
            archived.push((kept.agent.clone(), session.clone()));
        }
        kept.changes = Changes {
            archived,
            joined: true,
            before: retell(&kept.talk, &kept.id, 0),
            ..Default::default()
        };
        kept.talk.new_speaker(None);
        kept.found = false;
        kept.record = None;
        kept.earlier = None;
        self.file = None;
    }

    pub(super) fn copy_part(&self, id: String, before: Option<&str>) -> Result<Self, Refusal> {
        let kept = &self.kept;
        if let Some(id) = before {
            Self::check_boundary(&kept.talk, id)?;
        }
        let talk = kept.talk.copied(before).ok_or(Refusal::NoMessage)?;
        // The first transition after this boundary names the preceding
        // speaker, even if the same agent returned several times.
        let speaker = kept.talk.items()[talk.items().len()..]
            .iter()
            .find_map(|i| match &i.body {
                Body::User(s) => Some(&s.transition.as_ref()?.0),
                _ => None,
            })
            .unwrap_or(&kept.agent);
        let agent = Agent::find(speaker).ok_or(Refusal::NoAgent)?;
        let mut settings = kept
            .changes
            .parts
            .get(speaker)
            .map_or_else(|| kept.settings.clone(), |p| p.settings.clone());
        settings.access = Some(kept.settings.allows().min(settings.allows()));
        let mut copy = Self::new(id, agent, kept.folder.clone(), settings);
        copy.kept.name = kept.name.clone();
        copy.kept.title = kept.title.clone();
        copy.kept.wordless = kept.wordless.clone();
        copy.kept.talk = talk;
        copy.retell_after_cut();
        copy.kept.start = Some(Start::Retell);
        copy.end();
        Ok(copy)
    }

    pub(super) fn check_boundary(talk: &Talk, id: &str) -> Result<(), Refusal> {
        match talk.item(id).map(|i| &i.body) {
            Some(Body::User(s)) if s.mid => Err(Refusal::Midway),
            Some(Body::User(_)) => Ok(()),
            _ => Err(Refusal::NoMessage),
        }
    }

    pub fn pass(&mut self, message: Message, mut next: NextAgent) -> Result<(), Refusal> {
        let talk = &self.kept.talk;
        if talk.item(&message.id).is_some() || talk.head().queue.iter().any(|m| m.id == message.id)
        {
            return Ok(());
        }
        let agent = Agent::find(&next.agent).ok_or(Refusal::NoAgent)?;
        if self.kept.terminal.is_some() {
            return Err(Refusal::InTerminal);
        }
        if self.live.is_some() {
            return Err(Refusal::InUse);
        }
        if next.agent == self.kept.agent && self.kept.changes.opening.is_none() {
            return self.send(message, false);
        }
        // Never inherit a broader default from the destination agent.
        let access = self
            .kept
            .settings
            .allows()
            .min(next.settings.access.unwrap_or(self.kept.settings.allows()));
        next.settings.access = Some(access);
        next.settings.usual = None;
        if let Some(row) = agent.acp()
            && row.access(Some(access)).is_none()
        {
            return Err(Refusal::NoAgent);
        }
        let id = message.id.clone();
        self.send(message, false)?;
        self.kept.changes.waiting.insert(id, next);
        Ok(())
    }

    pub fn deliver(&mut self, id: &str, turn: u64, target: Option<&str>) -> Result<(), Refusal> {
        let talk = &self.kept.talk;
        if self.kept.terminal.is_some() {
            return Err(Refusal::InTerminal);
        }
        if self.live.is_some() {
            return Err(Refusal::InUse);
        }
        let recipient = self.kept.changes.waiting.get(id).map(|a| a.agent.as_str());
        if recipient != target || self.list_turn() != turn {
            return Err(Refusal::Over);
        }
        if self.queued_schedule() == Some(id) && !self.guards_delivery(id) {
            return Err(Refusal::Over);
        }
        let blocked = recipient.is_some() && !talk.head().jobs.is_empty();
        if self.kept.changes.opening.is_some()
            || self.kept.changes.urgent.is_some()
            || !blocked && self.waiting_slot.is_none() && talk.due().is_some_and(|m| m.id == id)
            || !talk
                .head()
                .queue
                .iter()
                .any(|m| m.id == id && (!m.now || blocked || self.waiting_slot.is_some()))
        {
            return Err(Refusal::Sent);
        }
        if recipient.is_none()
            && talk
                .head()
                .queue
                .iter()
                .any(|m| m.id == id && !self.can_deliver_now(m))
        {
            return Ok(());
        }
        if blocked {
            // The warning covers the outgoing agent's still running work.
            // Let each owner acknowledge its stop before releasing the host.
            for job in &talk.head().jobs {
                if !self.stop_jobs.contains(&job.id) {
                    self.stop_jobs.push(job.id.clone());
                }
            }
        }
        if recipient.is_some() && talk.busy() {
            self.kept.changes.urgent = Some((id.into(), turn));
            self.unsaved = true;
            self.resume_delivery();
        } else {
            let message = self.talk().unqueue(id).ok_or(Refusal::Sent)?;
            self.talk().queue(message, true);
            if blocked || self.waiting_slot.is_some() {
                self.talk().reorder(id, 0);
            }
        }
        Ok(())
    }

    /// The interrupted turn can return messages to the front of the queue.
    /// Promote the selected one by ID only after that has happened.
    fn resume_delivery(&mut self) {
        let Some((id, turn)) = &self.kept.changes.urgent else {
            return;
        };
        let talk = &self.kept.talk;
        if talk.turns() != *turn || !self.kept.changes.waiting.contains_key(id) {
            self.kept.changes.urgent = None;
            self.unsaved = true;
            return;
        }
        if talk.busy() {
            self.stop.get_or_insert_with(|| Stopping::new(*turn));
        } else if talk.idle() {
            let id = id.clone();
            self.kept.changes.urgent = None;
            if let Some(message) = self.talk().unqueue(&id) {
                self.talk().queue(message, true);
            }
        }
    }

    pub fn reorder(&mut self, id: &str, place: usize) {
        if self.kept.changes.opening.is_none() {
            self.talk().reorder(id, place);
        }
    }

    /// Save a small receipt in the same commit that removes the draft.
    /// After reconnect only the window that received it may recover it.
    pub fn edit_queued(&mut self, id: &str, agent: &str, ticket: String) -> Result<(), Refusal> {
        let changes = &self.kept.changes;
        if ticket.is_empty() || ticket.len() > 64 {
            return Err(Refusal::Over);
        }
        if let Some((taken, _)) = changes.edits.iter().find(|(_, key)| *key == ticket) {
            return (taken == id).then_some(()).ok_or(Refusal::Over);
        }
        if let Some(later) = self.later().filter(|draft| draft.message.id == id) {
            if later.to.agent != agent {
                return Err(Refusal::Over);
            }
            self.take_later();
            self.kept.changes.took(id, ticket);
            return Ok(());
        }
        let talk = &self.kept.talk;
        let recipient = changes.waiting.get(id);
        if recipient.map_or(&self.kept.agent, |next| &next.agent) != agent {
            return Err(Refusal::Over);
        }
        let blocked =
            self.waiting_slot.is_some() || recipient.is_some() && !talk.head().jobs.is_empty();
        if !blocked && talk.due().is_some_and(|m| m.id == id)
            || changes.urgent.as_ref().is_some_and(|(key, _)| key == id)
            || !talk
                .head()
                .queue
                .iter()
                .any(|m| m.id == id && (!m.now || blocked))
        {
            return Err(Refusal::Sent);
        }
        self.remove_queued(id).ok_or(Refusal::Sent)?;
        self.kept.changes.took(id, ticket);
        Ok(())
    }

    pub fn unqueue(&mut self, id: &str) -> Option<Message> {
        let scheduled = self.queued_schedule() == Some(id);
        let removed = self.remove_queued(id)?;
        if scheduled {
            // A plain deletion has no edit ticket. Remember the ID so
            // replay of Schedule cannot recreate a cancelled timer.
            self.kept.changes.took(id, String::new());
        }
        Some(removed)
    }

    fn remove_queued(&mut self, id: &str) -> Option<Message> {
        if self.queued_schedule() == Some(id)
            && (self.kept.run.is_some() && (!self.caught_up || self.flying != 0)
                || self.waiting_slot.is_none() && self.kept.talk.due().is_some_and(|m| m.id == id))
        {
            return None;
        }
        if self
            .kept
            .changes
            .opening
            .as_ref()
            .is_some_and(|o| o.message == id)
        {
            return None;
        }
        self.kept.changes.urgent.take_if(|(key, _)| key == id);
        self.kept.changes.waiting.remove(id);
        let message = self.talk().unqueue(id)?;
        self.forget_delivery(id);
        self.kept.after_message.take_if(|mark| mark == id);
        Some(message)
    }

    pub(super) fn pass_after_break(&mut self) {
        let kept = &mut self.kept;
        if self.stop.is_none()
            && kept.talk.idle()
            && kept
                .talk
                .head()
                .queue
                .first()
                .is_some_and(|m| kept.changes.waiting.contains_key(&m.id))
        {
            kept.talk.reserve_first();
            self.unsaved = true;
        }
    }

    pub(super) fn passing(&self) -> bool {
        self.kept
            .talk
            .due()
            .is_some_and(|m| self.kept.changes.waiting.contains_key(&m.id))
    }

    pub fn prepare_agent(&mut self) {
        if self.waiting_slot.is_some() {
            return;
        }
        self.resume_delivery();
        let kept = &mut self.kept;
        if kept.run.is_some()
            || kept.reads
            || kept.redo.is_some()
            || !kept.talk.idle()
            || !kept.talk.head().jobs.is_empty()
            || kept.changes.opening.is_some()
        {
            return;
        }
        let Some(id) = kept.talk.due().map(|m| m.id.clone()) else {
            return;
        };
        let Some(mut next) = kept.changes.waiting.remove(&id) else {
            return;
        };
        self.unsaved = true;
        if next.agent == kept.agent {
            return;
        }
        let Some(agent) = Agent::find(&next.agent) else {
            kept.talk.hold();
            return;
        };
        let prev = kept.changes.parts.get(&next.agent);
        let from = prev.map_or(0, |p| p.end);
        let session = prev.and_then(|p| p.session.clone());
        let before =
            std::mem::replace(&mut kept.changes.before, retell(&kept.talk, &kept.id, from));
        next.settings.access = Some(kept.settings.allows().min(next.settings.allows()));
        let old = Part {
            session: kept.talk.session.clone(),
            settings: std::mem::replace(&mut kept.settings, next.settings),
            end: kept.talk.items().len(),
        };
        // An impatient follow-up must not overtake the exact message for
        // which this agent was launched while its handshake is in flight.
        kept.talk.reserve_first();
        kept.changes.opening = Some(Opening {
            message: id,
            agent: std::mem::replace(&mut kept.agent, next.agent),
            old,
            previous: Some(kept.talk.previous.clone()),
            model: kept.talk.head().model.clone(),
            context: kept.talk.head().context,
            title: kept.talk.title.clone(),
            before,
            start: kept.start.take(),
            found: std::mem::take(&mut kept.found),
            record: kept.record.take(),
            before_plan: kept.before_plan.take(),
        });
        self.file = None;
        self.look = None;
        self.agent = agent;
        kept.talk.new_speaker(session);
    }

    pub(super) fn passing_event(&mut self, event: &Event) -> Option<(String, String)> {
        let mut mark = None;
        let kept = &mut self.kept;
        let changes = &mut kept.changes;
        if matches!(event, Event::Sent(_)) {
            changes.before = None;
        }
        // Writing to the host is provisional. Codex may still reject
        // turn/start, in which case Unsent puts the message back first.
        let opening = changes.opening.as_ref()?;
        let accepted = match event {
            Event::Taken { id, .. } => id == &opening.message,
            // A missing acknowledgement on disconnect leaves an uncertain
            // message in the transcript. Never retry it automatically.
            Event::Gone(_) | Event::Ended(_) => kept.talk.item(&opening.message).is_some(),
            _ => false,
        };
        if accepted {
            let opening = changes.opening.take().unwrap();
            if kept.talk.has_before(&opening.message) {
                mark = Some((opening.message, opening.agent.clone()));
                changes.parts.insert(opening.agent, opening.old);
            }
            changes.parts.remove(&kept.agent);
        } else if let Event::Refused(Problem { text, .. }) | Event::Gone(Problem { text, .. }) =
            event
        {
            if let Some(part) = changes.parts.get_mut(&kept.agent)
                && let Some(session) = part.session.as_deref()
                && let Some(missing) = unavailable(self.agent, session, text)
            {
                if missing {
                    // Preserve lookup by the old id. On an explicit retry a
                    // fresh session needs the full summary, not just the gap.
                    changes
                        .archived
                        .push((kept.agent.clone(), session.to_owned()));
                    part.session = None;
                    part.end = 0;
                }
                kept.talk.hear(
                    Event::Note(Note::SessionUnavailable {
                        agent: self.agent.name().into(),
                        missing,
                    }),
                    now(),
                );
            }
            self.restore_agent();
        }
        mark
    }

    pub(super) fn restore_agent(&mut self) {
        let kept = &mut self.kept;
        let changes = &mut kept.changes;
        if let Some(opening) = changes.opening.take() {
            // The new agent never received the request. Keep it queued and
            // restore the old session, even if a partial handshake ran.
            if let Some(link) = &self.link {
                self.ending = Some(Ending::Rest);
                link.end();
            }
            // Discard late lines from the retiring host. On recovery a
            // missing bridge tells the engine to finish closing that host.
            self.bridge = None;
            changes.before = opening.before;
            changes.waiting.insert(
                opening.message,
                NextAgent {
                    agent: kept.agent.clone(),
                    settings: kept.settings.clone(),
                },
            );
            self.agent = Agent::find(&opening.agent).expect("previous agent");
            kept.agent = opening.agent;
            kept.settings = opening.old.settings;
            kept.talk.new_speaker(opening.old.session);
            if let Some(previous) = opening.previous {
                kept.talk.previous = previous;
                kept.talk.title = opening.title;
            }
            if let Some(model) = opening.model {
                kept.talk.hear(Event::Model(model), now());
            }
            if let Some((used, window)) = opening.context {
                kept.talk.hear(
                    Event::Context {
                        used,
                        window: Some(window),
                    },
                    now(),
                );
            }
            kept.record = opening.record;
            kept.start = opening.start;
            kept.found = opening.found;
            kept.before_plan = opening.before_plan;
            self.file = None;
        }
    }
}

/// Only a positive reply about this exact session can retire its ID.
/// Authentication failures, active writers and timeouts are not evidence.
fn unavailable(agent: Agent, session: &str, text: &str) -> Option<bool> {
    let missing = match agent {
        Agent::Codex => "no rollout found for thread id ",
        Agent::Claude => "No conversation found with session ID: ",
        Agent::Acp(_) => return None,
    };
    if session.is_empty() {
        return None;
    }
    if text
        .lines()
        .any(|line| line.trim().strip_prefix(missing) == Some(session))
    {
        return Some(true);
    }
    let lower = text.to_ascii_lowercase();
    (text.contains(session)
        && [
            "permission denied",
            "failed to read",
            "could not read",
            "invalid data",
        ]
        .iter()
        .any(|s| lower.contains(s)))
    .then_some(false)
}

fn bounded(words: &str, limit: usize) -> String {
    match words.char_indices().nth(limit) {
        Some(_) => clip(words, limit.saturating_sub(1)),
        None => words.to_owned(),
    }
}

/// Keep the first request and the newest work, excluding thought and private
/// protocol records. A returning agent only needs the part it missed.
pub(super) fn retell(talk: &Talk, chat: &str, from: usize) -> Option<String> {
    let items = talk.items().get(from..)?;
    let first = items
        .iter()
        .position(|i| matches!(&i.body,Body::User(s) if s.reached==Reached::Taken))?;
    let last = items
        .iter()
        .rposition(|i| matches!(&i.body,Body::User(s) if !s.mid))
        .unwrap_or(first);
    let mut out = format!(
        "Conversation history for reference only. The next message is the user's request. Full transcript: kit read {chat} --all\n"
    );
    let user = |s: &Said| bounded(&format!("User: {} {}", s.text, s.files.join(" ")), 8000);
    if let Body::User(s) = &items[first].body {
        out.push_str(&user(s));
        out.push('\n');
    }
    if !talk.head().tasks.is_empty() {
        let tasks = talk
            .head()
            .tasks
            .iter()
            .map(|t| format!("{:?}: {}", t.state, t.text))
            .collect::<Vec<_>>()
            .join("\n");
        out.push_str(&bounded(&format!("Tasks:\n{tasks}\n"), 4000));
    }
    let mut left = 48_000usize.saturating_sub(out.chars().count() + 80);
    let mut tools = 8000usize;
    let mut tail = vec![];
    for (n, item) in items.iter().enumerate().skip(first + 1).rev() {
        let line = match &item.body {
            Body::User(s) if s.reached == Reached::Taken => user(s),
            Body::Text { text } => bounded(&format!("Agent: {text}"), 8000),
            Body::Step(s) => {
                let mut line = bounded(&crate::engine::history::step(&s.act), 512);
                if n > last && tools > 0 && !s.out.is_empty() {
                    let result = bounded(&s.out, tools.min(1500));
                    tools -= result.chars().count();
                    line.push_str("\nOutput: ");
                    line.push_str(&result);
                }
                line
            }
            Body::Error(e) => bounded(&e.text, 1000),
            _ => continue,
        };
        let len = line.chars().count() + 1;
        if len > left {
            out.push_str(&format!("{} earlier items omitted.\n", n - first));
            break;
        }
        tail.push(line);
        left -= len;
    }
    for line in tail.into_iter().rev() {
        out.push_str(&line);
        out.push('\n');
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changing_agent_keeps_ids_on_ambiguous_failures() {
        for text in [
            "no rollout found for thread id shop2",
            "active writer for shop",
            "failed to read unrelated file",
            "timeout: shop",
        ] {
            assert_eq!(unavailable(Agent::Codex, "shop", text), None);
        }
        assert_eq!(
            unavailable(
                Agent::Claude,
                "shop",
                "No conversation found with session ID: shop"
            ),
            Some(true)
        );
        assert_eq!(
            unavailable(Agent::Claude, "shop", "permission denied: shop.jsonl"),
            Some(false)
        );
    }

    fn words(id: &str, text: &str) -> Message {
        Message {
            id: id.into(),
            text: text.into(),
            ..Default::default()
        }
    }
    fn tell(talk: &mut Talk, id: &str, text: &str) {
        talk.hear(Event::Sent(words(id, text)), 1);
        talk.hear(
            Event::Taken {
                id: id.into(),
                turn: Some(id.into()),
            },
            2,
        );
        talk.hear(Event::Rests, 3);
    }

    #[test]
    fn changing_agent_keeps_the_first_request_latest_tools_and_tasks_in_a_bounded_summary() {
        let mut talk = Talk::default();
        tell(&mut talk, "one", "shop");
        for i in 0..15 {
            tell(&mut talk, &format!("m{i}"), &"я".repeat(9000));
        }
        let tool = |t: &mut Talk, id: &str, text: String| {
            t.hear(
                Event::Step {
                    id: id.into(),
                    act: Act::Read {
                        path: "site.rs".into(),
                    },
                    edits: vec![],
                },
                4,
            );
            t.hear(
                Event::Prints {
                    id: id.into(),
                    more: text,
                },
                5,
            );
        };
        tool(&mut talk, "old", "old output".into());
        tell(&mut talk, "last", "finish");
        talk.hear(
            Event::Said {
                id: "thought".into(),
                thought: true,
                text: "private text".into(),
            },
            6,
        );
        talk.hear(
            Event::Tasks(vec![Task {
                id: "t".into(),
                text: "check site".into(),
                state: TaskState::Now,
            }]),
            6,
        );
        for i in 0..9 {
            tool(&mut talk, &format!("p{i}"), "Ж".repeat(1700))
        }
        let text = retell(&talk, "chat", 0).unwrap();
        assert!(text.chars().count() <= 48000);
        for expected in [
            "kit read chat --all",
            "User: shop",
            "User: finish",
            "check site",
            "items omitted",
        ] {
            assert!(text.contains(expected), "{expected}");
        }
        assert!(!text.contains("private text") && !text.contains("old output"));
        assert_eq!(text.matches('Ж').count(), 7994);
        assert!(
            text.lines()
                .filter_map(|s| s.strip_prefix("Output: "))
                .all(|s| s.chars().count() <= 1500)
        );
        assert!(text.lines().all(|s| s.chars().count() <= 8000));
    }

    #[test]
    fn changing_agent_stopped_before_send_leaves_an_editable_queue() {
        let mut chat = Chat::new(
            "chat".into(),
            Agent::Claude,
            "/w/shop".into(),
            Settings::default(),
        );
        let talk = &mut chat.kept.talk;
        talk.change_session(Some("original".into()));
        talk.hear(Event::Model("small".into()), 0);
        talk.hear(
            Event::Context {
                used: 25,
                window: Some(100),
            },
            0,
        );
        tell(talk, "one", "shop");
        chat.pass(
            words("two", "site"),
            NextAgent {
                agent: "codex".into(),
                ..Default::default()
            },
        )
        .unwrap();
        chat.prepare_agent();
        chat.kept.talk.change_session(Some("unconfirmed".into()));
        chat.stop(chat.row().turn);
        assert_eq!(chat.agent, Agent::Claude);
        assert!(chat.kept.talk.previous.is_empty());
        assert_eq!(chat.kept.talk.session.as_deref(), Some("original"));
        assert_eq!(chat.kept.talk.head().model.as_deref(), Some("small"));
        assert_eq!(chat.kept.talk.head().context, Some((25, 100)));
        assert!(chat.kept.talk.due().is_none());
        assert_eq!(chat.unqueue("two").unwrap().text, "site");
        assert!(chat.kept.changes.waiting.is_empty());
    }

    #[test]
    fn changing_agent_restores_the_original_session_when_launch_fails() {
        let settings = Settings {
            model: Some("small".into()),
            access: Some(Access::Plan),
            ..Default::default()
        };
        let mut chat = Chat::new(
            "chat".into(),
            Agent::Claude,
            "/w/shop".into(),
            settings.clone(),
        );
        chat.kept.talk.change_session(Some("original".into()));
        tell(&mut chat.kept.talk, "one", "shop");
        chat.pass(
            words("two", "site"),
            NextAgent {
                agent: "codex".into(),
                ..Default::default()
            },
        )
        .unwrap();
        chat.prepare_agent();
        assert_eq!(chat.row().agent, "claude");
        assert_eq!(chat.agent, Agent::Codex);
        assert_eq!(chat.kept.settings.access, Some(Access::Plan));
        assert_eq!(chat.kept.talk.session, None);
        chat.passing_event(&Event::Refused(Problem {
            why: Why::NotInstalled,
            text: "missing".into(),
        }));
        assert_eq!(chat.agent, Agent::Claude);
        assert_eq!(chat.kept.settings, settings);
        assert_eq!(chat.kept.talk.session.as_deref(), Some("original"));
        assert!(chat.kept.changes.before.is_none());
        assert_eq!(chat.kept.talk.head().queue[0].text, "site");
    }
}
