use crate::update::News;
use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// The end of what a running step printed that is kept.
const PRINTED: usize = 12_000;
/// Steps of a sub-agent shown in its row.
const INNER: usize = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Idle,
    Working,
    /// Something waits for the person.
    Blocked,
}

/// How the last turn ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    /// There was none, or it goes on.
    #[default]
    No,
    Done,
    /// By the person.
    Stopped,
    Broken,
}

/// A conversation: what was said, what goes on, what waits for the person.
///
/// Serialized without its items: a journal keeps those one by one, and
/// [`Talk::load`] puts them back.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Talk {
    #[serde(flatten)]
    head: Head,
    /// The agent's name of the conversation.
    #[serde(default)]
    pub session: Option<String>,
    /// Earlier sessions still identify the thread after a restart or rewrite.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous: Vec<String>,
    /// The title the agent gave it.
    #[serde(default)]
    pub title: Option<String>,
    /// Which turn this is: a late “stop” must not hit the next one.
    #[serde(default)]
    turns: u64,
    /// Messages written to the agent that it has not taken yet.
    #[serde(default)]
    sent: Vec<String>,
    /// A native compaction has a receipt but no user message. Its outcome
    /// keeps the request ID for replay after a disconnect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    manual: Option<String>,
    /// The queue may not go by itself: a turn goes on, was stopped or broke off.
    #[serde(default)]
    waits: bool,
    /// A recovered child failed while the parent could still be working.
    /// Finishing that turn is not permission to send its report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    paused_report: Option<String>,
    /// The agent rests, but a message was on its way to it.
    #[serde(default)]
    rested: bool,
    /// Blocked with no turn going on: a sub-agent that outlived its own asks.
    #[serde(default)]
    between: bool,
    /// Where the items of this turn begin.
    #[serde(default)]
    from: usize,
    /// How many items got an id here.
    #[serde(default)]
    named: u64,
    #[serde(skip)]
    items: Vec<Item>,
    #[serde(skip)]
    places: HashMap<String, usize>,
    #[serde(skip)]
    news: News,
}

impl Talk {
    pub fn new_speaker(&mut self, session: Option<String>) {
        self.change_session(session);
        self.set(|h| {
            h.goal = None;
            h.suggestion = None;
            h.model = None;
            h.context = None;
            h.hold = None;
        });
    }

    pub fn change_session(&mut self, next: Option<String>) {
        if self.session == next {
            return;
        }
        if let Some(old) = self.session.take().filter(|s| !s.is_empty())
            && !self.previous.contains(&old)
        {
            self.previous.push(old);
        }
        self.previous.retain(|s| Some(s) != next.as_ref());
        self.session = next;
        if self.head.goal.is_some() || self.head.suggestion.is_some() {
            self.set(|h| {
                h.goal = None;
                h.suggestion = None;
            });
        }
    }

    pub fn head(&self) -> &Head {
        &self.head
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn locate(&self, key: &crate::history::Anchor) -> Option<usize> {
        self.places
            .get(&key.id)
            .copied()
            .filter(|&n| key.matches(&self.items[n]))
    }

    pub fn item(&self, id: &str) -> Option<&Item> {
        self.places.get(id).map(|&n| &self.items[n])
    }

    /// Import completed terminal turns. History sources may reuse local IDs
    /// (including on a different leg), so allocate fresh item IDs here. Keep
    /// provider turn IDs in Said for rewind, and keep the live head local.
    pub fn append_terminal(&mut self, past: Talk) {
        if past.items.is_empty() {
            return;
        }
        self.from = self.items.len() + past.from;
        self.turns += past.turns;
        for mut item in past.items {
            let at = self.items.len();
            item.id = self.name();
            while self.places.contains_key(&item.id) {
                item.id = self.name();
            }
            self.places.insert(item.id.clone(), at);
            self.items.push(item);
            self.news.item(at);
        }
        self.set(|h| {
            h.tasks = past.head.tasks;
            h.context = past.head.context;
            h.since = past.head.since;
        });
    }

    pub fn turns(&self) -> u64 {
        self.turns
    }

    pub fn idle(&self) -> bool {
        self.head.status == Status::Idle
    }

    /// A turn goes on: a message given now goes into it.
    pub fn busy(&self) -> bool {
        !self.idle() && !self.between
    }

    /// The agent has heard the person at least once: it has the conversation, too.
    pub fn heard(&self) -> bool {
        let taken = |i: &Item| matches!(&i.body, Body::User(s) if s.reached == Reached::Taken);
        self.items.iter().any(taken)
    }

    /// A message was given to the agent, and nothing has come of it.
    pub fn is_unheard(&self) -> bool {
        self.busy() && !self.sent.is_empty() && self.latest().is_empty() && self.head.hold.is_none()
    }

    /// Nothing goes on and nothing waits: the agent's program may end.
    pub fn quiet(&self) -> bool {
        self.idle() && self.head.jobs.is_empty() && self.due().is_none()
    }

    /// What this turn has brought so far, or the last one.
    pub fn latest(&self) -> &[Item] {
        self.items.get(self.from..).unwrap_or_default()
    }

    /// One line about it for a list: how the last answer began, or why it broke off.
    pub fn line(&self) -> String {
        if !self.idle() {
            return String::new();
        }
        let said = match self.items.last().map(|i| &i.body) {
            Some(Body::Error(e)) => first_words(&e.text),
            _ => self
                .items
                .iter()
                .rev()
                .take_while(|i| !matches!(i.body, Body::User(_)))
                .find_map(|i| match &i.body {
                    Body::Text { text } => Some(first_words(text).unwrap_or_default()),
                    _ => None,
                }),
        };
        clip(&said.unwrap_or_default(), 140)
    }

    pub fn ended(&self) -> Ended {
        if !self.idle() || self.items.is_empty() {
            return Ended::No;
        }
        match self.items.last().map(|i| &i.body) {
            Some(Body::Error(_)) => Ended::Broken,
            Some(Body::Note(Note::Stopped)) => Ended::Stopped,
            _ => Ended::Done,
        }
    }

    /// One line about what it asks of the person.
    pub fn asks(&self) -> String {
        let words = match self.head.asks.first().map(|a| &a.what) {
            Some(AskWhat::Questions { questions }) => questions.first().map(|q| q.text.as_str()),
            Some(AskWhat::Leave { act, why, .. }) => match act {
                Act::Run { command, .. } => Some(command.as_str()),
                Act::Edit { path } | Act::Write { path } | Act::Read { path } => {
                    Some(path.as_str())
                }
                _ => Some(why.as_str()),
            },
            Some(AskWhat::Rights { why, .. }) => Some(why.as_str()),
            Some(AskWhat::Plan { text }) => Some(text.as_str()),
            None => None,
        };
        clip(&words.and_then(first_words).unwrap_or_default(), 140)
    }

    /// What the views have not heard of yet.
    pub fn update(&mut self) -> Update {
        let head = &self.head;
        self.news.take(&self.items, || head.clone())
    }

    /// Prefix a suffix that may already have a live speaker. A late stop
    /// still refers to the same turn. The local counter is not a file index.
    /// The engine has drained the previous update before moving the places.
    pub fn prepend(&mut self, earlier: Talk) -> usize {
        let mut items = earlier.items;
        let count = items.len();
        self.named = self.named.max(earlier.named);
        for item in &mut items {
            // Generated note IDs in the two slices can coincide.
            if self.places.contains_key(&item.id) {
                loop {
                    item.id = self.name();
                    if !self.places.contains_key(&item.id) && !earlier.places.contains_key(&item.id)
                    {
                        break;
                    }
                }
            }
        }
        items.append(&mut self.items);
        self.items = items;
        self.from += count;
        self.find_places();
        count
    }

    /// The items a journal kept.
    pub fn load(&mut self, items: Vec<Item>) {
        self.items = items;
        self.find_places();
        self.news = News::default();
        self.news.head = true;
        self.news.cut(0, self.items.len());
    }

    // The queue. A message always goes through it: it is on the disk before
    // the agent hears it, and leaves the queue when it was written to the agent.

    /// A message of the person. `now`: it does not wait for the end of the turn.
    /// With no turn going on it goes at once, whatever waits in the queue, unless
    /// another one is about to begin a turn.
    pub fn queue(&mut self, message: Message, now: bool) {
        self.head.suggestion = None;
        let begins = self.due().is_some_and(|m| m.id != message.id);
        // A manual compaction occupies a whole turn, including the time
        // before the agent acknowledges it and after it reports the summary.
        let now = if self.idle() {
            now || !begins
        } else {
            now && !self.compacting() && !compacts(&message.text)
        };
        self.head.queue.retain(|m| m.id != message.id);
        if now {
            self.paused_report = None;
            let at = self.head.queue.iter().take_while(|m| m.now).count();
            self.head.queue.insert(at, Message { now, ..message });
        } else {
            self.head.queue.push(Message { now, ..message });
        }
        self.news.head = true;
    }

    /// A reply that must wait for the person, even between turns.
    pub fn wait_in_queue(&mut self, mut message: Message) {
        message.now = false;
        self.head.queue.push(message);
        self.news.head = true;
    }

    /// Takes a message out of the queue.
    pub fn unqueue(&mut self, id: &str) -> Option<Message> {
        let n = self.head.queue.iter().position(|m| m.id == id)?;
        self.news.head = true;
        self.paused_report.take_if(|paused| paused == id);
        Some(self.head.queue.remove(n))
    }

    /// Moves a message of the queue to another place in it, behind those that
    /// go at once.
    pub fn reorder(&mut self, id: &str, place: usize) {
        if let Some(n) = self.head.queue.iter().position(|m| m.id == id) {
            self.news.head = true;
            let queue = &mut self.head.queue;
            let message = queue.remove(n);
            let first = queue.iter().take_while(|m| m.now && !message.now).count();
            queue.insert(place.clamp(first, queue.len()), message);
        }
    }

    pub fn compacting_request(&self, id: &str) -> bool {
        self.manual.as_deref() == Some(id)
    }

    pub fn compacting(&self) -> bool {
        self.manual.is_some()
            || self.head.hold == Some(Hold::Compact)
            || self
                .going()
                .is_some_and(|item| matches!(&item.body, Body::User(s) if compacts(&s.text)))
    }

    /// The message the agent should be given next.
    pub fn due(&self) -> Option<&Message> {
        let first = self.head.queue.first()?;
        // The previous turn may have started since the message was queued.
        if !self.idle() && (self.compacting() || compacts(&first.text)) {
            return None;
        }
        (first.now || self.idle() && !self.waits && self.paused_report.is_none()).then_some(first)
    }

    pub fn hold_reports(&mut self, id: String) {
        self.paused_report = Some(id);
        self.head.queue.iter_mut().for_each(|m| m.now = false);
        self.news.head = true;
    }

    pub fn paused_report(&self) -> Option<&str> {
        self.paused_report.as_deref()
    }

    /// A stop or refusal can outlive the last visible turn. An active turn
    /// or a message already on its way takes priority over that pause.
    pub fn queue_paused(&self) -> bool {
        (self.waits || self.paused_report.is_some())
            && self.idle()
            && self.sent.is_empty()
            && self.head.queue.first().is_some_and(|m| !m.now)
    }

    /// The engine will fill in updated fields specific to this view.
    pub fn refresh(&mut self) {
        self.news.head = true;
    }

    /// The agent is already being opened for this message.
    pub fn reserve_first(&mut self) {
        if let Some(first) = self.head.queue.first_mut() {
            first.now = true;
            self.news.head = true;
        }
    }

    /// The queue waits for the person, whatever was to go at once.
    pub fn hold(&mut self) {
        self.head.queue.iter_mut().for_each(|m| m.now = false);
        self.waits = true;
        self.news.head = true;
    }

    /// Goes back: forgets an item and all after it.
    pub fn forget(&mut self, id: &str) {
        let Some(&n) = self.places.get(id) else {
            return;
        };
        self.items.truncate(n);
        self.find_places();
        self.from = self.from.min(n);
        self.head.tasks.clear();
        self.news.cut(n, n);
        self.news.head = true;
    }

    /// The message that began the turn that goes on.
    pub fn going(&self) -> Option<&Item> {
        let first = self.from.checked_sub(1).filter(|_| self.busy());
        let item = self.items.get(first?)?;
        matches!(item.body, Body::User(_)).then_some(item)
    }

    /// Whether the agent has heard or done anything before an item.
    pub fn has_before(&self, id: &str) -> bool {
        let before = &self.items[..self.places.get(id).map_or(0, |&n| n)];
        before.iter().any(|i| match &i.body {
            Body::User(said) => said.reached == Reached::Taken,
            body => !matches!(body, Body::Error(_) | Body::Note(_)),
        })
    }

    /// The same conversation up to an item, or whole. Nothing goes on in it.
    pub fn copied(&self, before: Option<&str>) -> Option<Talk> {
        let end = match before {
            Some(id) => *self.places.get(id)?,
            None => self.items.len(),
        };
        let mut talk = Talk {
            title: self.title.clone(),
            ..Talk::default()
        };
        if end == self.items.len() {
            (talk.head.tasks, talk.head.context) = (self.head.tasks.clone(), self.head.context);
        }
        talk.head.model = self.head.model.clone();
        talk.load(self.items[..end].to_vec());
        for item in &mut talk.items {
            // What still goes on does so there.
            if let Body::Step(step) = &mut item.body
                && step.state == StepState::Runs
            {
                (step.back, step.job, step.state) = (false, None, StepState::Stopped);
            }
        }
        talk.from = end;
        Some(talk)
    }

    // What the agent does.

    pub fn hear(&mut self, event: Event, at: Time) {
        match event {
            Event::Goal(goal) => self.set(|h| h.goal = goal),
            Event::GoalControls => self.refresh(),
            Event::Suggestion(suggestion) => {
                if self.idle()
                    && self.head.queue.is_empty()
                    && self.head.asks.is_empty()
                    && self.head.hold.is_none()
                    && self.sent.is_empty()
                    && !self.compacting()
                {
                    self.set(|h| h.suggestion = Some(suggestion));
                }
            }
            Event::Began => self.begin(at),
            Event::Ended(end) => self.end(end, at),
            Event::Rests => {
                // A message on its way gets a turn of its own first.
                if self.sent.is_empty() {
                    if self.busy() {
                        self.end(End::Done, at);
                    }
                    self.news.head |= self.queue_paused();
                    self.waits = false;
                }
                self.rested = true;
            }
            Event::Sent(message) => self.said(message, self.busy(), at),
            Event::Compacting { id } => {
                self.unqueue(&id);
                self.manual = Some(id);
                self.begin(at);
                self.set(|h| h.hold = Some(Hold::Compact));
            }
            Event::Steered(message) => self.said(message, true, at),
            Event::Unconfirmed { id } => {
                self.sent.retain(|s| *s != id);
                self.said_edit(&id, |s| s.reached = Reached::Unsure);
            }
            Event::Taken { id, turn } => {
                self.sent.retain(|s| *s != id);
                self.said_edit(&id, |s| {
                    s.reached = Reached::Taken;
                    if turn.is_some() && !s.mid {
                        s.turn = turn;
                    }
                });
            }
            Event::Unsent { id } if self.compacting_request(&id) => {
                self.manual = None;
                self.freed();
                self.head.queue.insert(
                    0,
                    Message {
                        id,
                        text: COMPACT.into(),
                        ..Default::default()
                    },
                );
                self.set_status(Status::Idle, at);
                self.hold();
            }
            Event::Unsent { id } => {
                let first = self.latest_began_with(&id);
                let back = self.call_back(|s| s == id);
                self.head.queue.splice(0..0, back);
                // A turn that was only this message has not begun.
                if first && self.latest().is_empty() && !self.idle() {
                    self.set_status(Status::Idle, at);
                }
                self.waits &= !self.rested;
            }
            Event::Refused(problem) => {
                self.hold();
                let id = self.name();
                self.put(id, Body::Error(problem), at);
            }
            Event::Grew { id, thought, more } => {
                self.freed();
                match self.places.get(&id) {
                    Some(&place) => {
                        if let Body::Text { text } | Body::Thought { text } =
                            &mut self.items[place].body
                        {
                            self.news.grew(place, text.len());
                            text.push_str(&more);
                        }
                    }
                    None => self.put(id, words(thought, more), at),
                }
            }
            Event::Said { id, thought, text } => self.put(id, words(thought, text), at),
            Event::Answered => self.answered(),
            Event::Step { id, act, edits } => {
                self.freed();
                match self.step(&id, |s| (s.act, s.edits) = (act.clone(), edits.clone())) {
                    true => {}
                    false => self.put(
                        id,
                        Body::Step(Step {
                            edits,
                            ..Step::new(act)
                        }),
                        at,
                    ),
                }
            }
            Event::Prints { id, more } => {
                self.step(&id, |s| {
                    s.out.push_str(&more);
                    keep_end(&mut s.out, PRINTED);
                });
            }
            Event::StepUpdate {
                id,
                act,
                edits,
                state,
                out,
                pictures,
            } => {
                self.freed();
                self.step(&id, |s| {
                    if let Some(act) = act {
                        s.act = act;
                    }
                    if let Some(state) = state {
                        s.state = state;
                    }
                    if !edits.is_empty() {
                        s.edits = edits;
                    }
                    if !out.is_empty() {
                        s.out = out;
                    }
                    if !pictures.is_empty() {
                        s.pictures = pictures;
                    }
                });
            }
            Event::StepEnded {
                id,
                state,
                out,
                edits,
                pictures,
                answers,
            } => self.step_ended(&id, state, out, edits, pictures, answers, at),
            Event::Job(job) => {
                self.step(&job.item, |s| {
                    (s.job, s.back) = (Some(job.id.clone()), job.back);
                    s.state = StepState::Runs;
                });
                self.head.jobs.retain(|j| j.id != job.id);
                self.head.jobs.push(job);
                self.news.head = true;
            }
            Event::JobNow { id, now, tokens } => self.job(&id, |j| {
                j.now = now;
                j.tokens = tokens.or(j.tokens);
            }),
            Event::JobBack { id } => {
                self.job(&id, |j| j.back = true);
                if let Some(item) = self
                    .head
                    .jobs
                    .iter()
                    .find(|j| j.id == id)
                    .map(|j| j.item.clone())
                {
                    self.step(&item, |s| (s.back, s.state) = (true, StepState::Runs));
                }
            }
            Event::JobLog { id, log } => self.job(&id, |j| j.log = Some(log)),
            Event::JobEnded {
                id,
                item,
                state,
                out,
                log,
            } => self.job_ended(&id, item, state, out, log, at),
            Event::Inner { item, inner } => self.inner(&item, inner),
            Event::InnerEnded { item, id, state } => {
                self.step(&item, |s| {
                    if let Some(i) = s.inner.iter_mut().find(|i| i.id == id) {
                        i.state = state;
                    }
                });
            }
            Event::Asked(ask) => {
                self.head.suggestion = None;
                self.between |= self.idle();
                self.head.asks.push(ask);
                self.set_status(Status::Blocked, at);
                self.news.head = true;
            }
            Event::Unasked { id } => self.unask(|a| a.id == id, at),
            Event::Tasks(tasks) => self.set(|h| h.tasks = tasks),
            Event::Context { used, window } => self.set(|h| {
                let known = h.context.map_or(0, |c| c.1);
                h.context = Some((
                    if used > 0 {
                        used
                    } else {
                        h.context.map_or(0, |c| c.0)
                    },
                    window.unwrap_or(known),
                ));
            }),
            Event::ResetModel => self.set(|h| (h.model, h.context) = (None, None)),
            Event::Model(model) => self.set(|h| h.model = Some(model)),
            Event::Session(session) => self.change_session(Some(session)),
            Event::Title(title) => self.title = Some(title),
            Event::Cleared => {
                // A fresh history is independent. A reference to the old
                // session must not resolve to the new thread by alias.
                self.previous.clear();
                self.sent.clear();
                self.manual = None;
                self.session = None;
                self.title = None;
                self.items.clear();
                self.places.clear();
                self.from = 0;
                self.news.cut(0, 0);
                self.set(|h| {
                    h.tasks.clear();
                    h.context = None;
                    h.goal = None;
                    h.suggestion = None;
                });
                self.note(Note::Cleared, at);
            }
            Event::Held(hold) => self.set(|h| {
                h.suggestion = None;
                h.hold = Some(hold);
            }),
            Event::Freed => self.freed(),
            Event::Note(note @ Note::Compacted { .. }) if self.manual.is_some() => {
                let id = self.manual.clone().unwrap();
                self.put(id, Body::Note(note), at);
            }
            Event::Note(note) => self.note(note, at),
            Event::NoteOnce(note) => {
                if !self
                    .items
                    .iter()
                    .any(|i| matches!(&i.body, Body::Note(n) if *n == note))
                {
                    self.note(note, at);
                }
            }
            Event::Gone(why) => self.gone(why, at),
            Event::Replied { .. } | Event::Unknown(_) => {}
        }
    }

    fn begin(&mut self, at: Time) {
        self.head.suggestion = None;
        if self.idle() || self.between {
            self.from = self.items.len();
        }
        (self.between, self.waits, self.rested) = (false, true, false);
        self.set_status(
            if self.head.asks.is_empty() {
                Status::Working
            } else {
                Status::Blocked
            },
            at,
        );
    }

    /// Completed plans need not return with a new prompt or restored session.
    pub fn retire_plan(&mut self) -> bool {
        if self.head.tasks.is_empty() || self.head.tasks.iter().any(|t| t.state != TaskState::Done)
        {
            return false;
        }
        self.set(|h| h.tasks.clear());
        true
    }

    fn said(&mut self, message: Message, mid: bool, at: Time) {
        self.unqueue(&message.id);
        if !mid {
            self.retire_plan();
        }
        if !mid || self.busy() {
            self.begin(at);
        } else {
            // The final answer crossed an ACP steering write. Hold the
            // following prompt until the bridge settles this receipt.
            self.waits = true;
            self.rested = false;
        }
        self.sent.push(message.id.clone());
        self.put(
            message.id,
            Body::User(Said {
                transition: None,
                text: message.text,
                files: message.files,
                mid,
                reached: Reached::Sent,
                turn: None,
            }),
            at,
        );
        // The turn is what came after the message.
        if !mid {
            self.from = self.items.len();
        }
    }

    fn end(&mut self, end: End, at: Time) {
        self.freed();
        let stopped = end == End::Stopped;
        if end != End::Done {
            // More than one "send now" may be waiting for a receipt.
            // None may start another turn after a stop or failure.
            self.hold();
        }
        let manual = self.manual.take().filter(|id| self.item(id).is_none());
        match end {
            End::Stopped => {
                self.call_back_untaken();
                let id = manual.unwrap_or_else(|| self.name());
                self.put(id, Body::Note(Note::Stopped), at);
            }
            End::Broken(problem) => {
                let id = manual.unwrap_or_else(|| self.name());
                self.put(id, Body::Error(problem), at);
            }
            End::Done => {
                // Older providers can finish the API call without a separate item.
                if let Some(id) = manual {
                    self.put(
                        id,
                        Body::Note(Note::Compacted {
                            from: None,
                            to: None,
                        }),
                        at,
                    );
                }
            }
        }
        self.head.jobs.retain(|j| j.back);
        // A sub-agent that works on still waits for its answer.
        let Head { asks, jobs, .. } = &mut self.head;
        asks.retain(|a| !stopped && jobs.iter().any(|j| Some(&j.id) == a.from.as_ref()));
        // Whatever still runs was cut off with the turn.
        for n in self.from.min(self.items.len())..self.items.len() {
            if let Body::Step(s) = &mut self.items[n].body
                && s.state == StepState::Runs
                && !s.back
            {
                s.state = StepState::Stopped;
                self.news.item(n);
            }
        }
        // How long it took is told by its last item.
        if let Some(n) = self.items.len().checked_sub(1) {
            self.items[n].end = Some(at);
            self.news.item(n);
        }
        self.answered();
        self.between = !self.head.asks.is_empty();
        self.set_status(
            if self.between {
                Status::Blocked
            } else {
                Status::Idle
            },
            at,
        );
        self.news.head = true;
    }

    /// The program ended, and all it ran with it.
    fn gone(&mut self, problem: Problem, at: Time) {
        self.call_back_untaken();
        for id in std::mem::take(&mut self.sent) {
            self.said_edit(&id, |s| s.reached = Reached::Unsure);
        }
        if self.busy() {
            self.end(End::Broken(problem), at);
        }
        self.head.asks.clear();
        self.head.jobs.clear();
        self.between = false;
        self.set_status(Status::Idle, at);
        for n in 0..self.items.len() {
            if let Body::Step(s) = &mut self.items[n].body
                && s.back
            {
                (s.back, s.state) = (false, StepState::Stopped);
                self.items[n].end = Some(at);
                self.news.item(n);
            }
        }
        self.news.head = true;
    }

    /// What was said into the turn and the agent has not taken is in the queue
    /// again, before the rest. It waits there for the person.
    fn call_back_untaken(&mut self) {
        let mid = |i: &Item| matches!(&i.body, Body::User(s) if s.mid);
        let ids: Vec<String> = self
            .sent
            .iter()
            .filter(|id| self.item(id).is_some_and(mid))
            .cloned()
            .collect();
        let back = self.call_back(|id| ids.iter().any(|i| i == id));
        self.head.queue.splice(0..0, back);
    }

    /// Takes messages out of the conversation, as they were in the queue.
    fn call_back(&mut self, which: impl Fn(&str) -> bool) -> Vec<Message> {
        let Some(first) = self.items.iter().position(|i| which(&i.id)) else {
            return vec![];
        };
        let mut back = vec![];
        self.items.retain(|i| match &i.body {
            Body::User(s) if which(&i.id) => {
                back.push(Message {
                    id: i.id.clone(),
                    text: s.text.clone(),
                    files: s.files.clone(),
                    now: false,
                });
                false
            }
            _ => true,
        });
        self.sent.retain(|s| !which(s));
        self.from = self.from.min(self.items.len());
        self.find_places();
        self.news.cut(first, self.items.len());
        self.news.head = true;
        back
    }

    /// Whether the turn that goes on began with this message.
    fn latest_began_with(&self, id: &str) -> bool {
        self.from
            .checked_sub(1)
            .is_some_and(|n| self.items.get(n).is_some_and(|i| i.id == id))
    }

    fn answered(&mut self) {
        if let Some(n) = self.items.len().checked_sub(1)
            && !matches!(self.items[n].body, Body::User(_))
            && !self.items[n].over
        {
            self.items[n].over = true;
            self.news.item(n);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn step_ended(
        &mut self,
        id: &str,
        state: StepState,
        out: String,
        edits: Option<Vec<Edit>>,
        pictures: Vec<String>,
        answers: Vec<(String, String)>,
        at: Time,
    ) {
        let Some(&n) = self.places.get(id) else {
            return;
        };
        let Body::Step(s) = &mut self.items[n].body else {
            return;
        };
        // What went to the background answers at once and works on.
        if s.back {
            return;
        }
        let was = s.clone();
        (s.state, s.out, s.pictures) = (state, out, pictures);
        if let Some(edits) = edits {
            s.edits = edits;
        }
        if let Act::Ask { answers: a, .. } = &mut s.act {
            *a = answers;
        }
        // Agents tell of an end more than once.
        let is_told = *s == was && was.state != StepState::Runs;
        let end = &mut self.items[n].end;
        if is_told && end.is_some() {
            return;
        }
        end.get_or_insert(at);
        self.news.item(n);
    }

    fn job(&mut self, id: &str, change: impl FnOnce(&mut Job)) {
        if let Some(job) = self.head.jobs.iter_mut().find(|j| j.id == id) {
            change(job);
            self.news.head = true;
        }
    }

    fn job_ended(
        &mut self,
        id: &str,
        item: String,
        state: StepState,
        out: String,
        log: Option<String>,
        at: Time,
    ) {
        let job = self
            .head
            .jobs
            .iter()
            .position(|j| j.id == id)
            .map(|n| self.head.jobs.remove(n));
        self.unask(|a| a.from.as_deref() == Some(id), at);
        self.news.head = true;
        let item = job.map_or(item, |j| j.item);
        let Some(&n) = self.places.get(&item) else {
            return;
        };
        // One of this turn is told by the result of its step.
        if let Body::Step(s) = &mut self.items[n].body
            && s.back
        {
            (s.back, s.state) = (false, state);
            if !out.is_empty() {
                s.out = out;
            }
            s.log = log.or(s.log.take());
            self.items[n].end = Some(at);
            self.news.item(n);
        }
    }

    fn inner(&mut self, item: &str, inner: Inner) {
        self.step(item, |s| {
            match s.inner.iter_mut().find(|i| i.id == inner.id) {
                Some(i) => *i = inner,
                None => {
                    s.count += matches!(inner.what, InnerWhat::Does(_)) as u32;
                    s.inner.push(inner);
                    if s.inner.len() > INNER {
                        s.inner.remove(0);
                    }
                }
            }
        });
    }

    fn unask(&mut self, which: impl Fn(&Ask) -> bool, at: Time) {
        let had = self.head.asks.len();
        self.head.asks.retain(|a| !which(a));
        if self.head.asks.len() == had {
            return;
        }
        self.news.head = true;
        if self.head.asks.is_empty() && self.head.status == Status::Blocked {
            let next = if std::mem::take(&mut self.between) {
                Status::Idle
            } else {
                Status::Working
            };
            self.set_status(next, at);
        }
    }

    // Small things.

    fn set(&mut self, change: impl FnOnce(&mut Head)) {
        change(&mut self.head);
        self.news.head = true;
    }

    fn freed(&mut self) {
        if self.head.hold.is_some() {
            self.set(|h| h.hold = None);
        }
    }

    fn set_status(&mut self, status: Status, at: Time) {
        if self.head.status != status {
            self.turns += self.idle() as u64;
            self.set(|h| (h.status, h.since) = (status, at));
        }
    }

    fn put(&mut self, id: String, body: Body, at: Time) {
        let place = *self.places.entry(id.clone()).or_insert(self.items.len());
        match self.items.get_mut(place) {
            Some(item) => item.body = body,
            None => self.items.push(Item {
                id,
                at,
                end: None,
                over: false,
                body,
            }),
        }
        self.news.item(place);
    }

    fn name(&mut self) -> String {
        self.named += 1;
        format!("n{}", self.named)
    }

    fn note(&mut self, note: Note, at: Time) {
        let id = self.name();
        self.put(id, Body::Note(note), at);
    }

    fn step(&mut self, id: &str, change: impl FnOnce(&mut Step)) -> bool {
        let Some(&n) = self.places.get(id) else {
            return false;
        };
        let Body::Step(step) = &mut self.items[n].body else {
            return false;
        };
        change(step);
        self.news.item(n);
        true
    }

    pub fn mark_agent(&mut self, message: &str, old: String, new: String) {
        self.said_edit(message, |said| said.transition = Some(Box::new((old, new))));
    }

    fn said_edit(&mut self, id: &str, change: impl FnOnce(&mut Said)) {
        let Some(&n) = self.places.get(id) else {
            return;
        };
        if let Body::User(said) = &mut self.items[n].body {
            change(said);
            self.news.item(n);
        }
    }

    fn find_places(&mut self) {
        self.places = self
            .items
            .iter()
            .enumerate()
            .map(|(n, i)| (i.id.clone(), n))
            .collect();
    }
}

fn words(thought: bool, text: String) -> Body {
    if thought {
        Body::Thought { text }
    } else {
        Body::Text { text }
    }
}

/// The first line that has words in it, without the marks of Markdown.
fn first_words(text: &str) -> Option<String> {
    let plain = |l: &str| {
        l.trim_start_matches(['#', '>', '-', '*', ' '])
            .replace("**", "")
            .replace('`', "")
    };
    let mut lines = text.trim().split(['\r', '\n']).map(plain);
    let mut first = lines.find(|l| l.chars().any(char::is_alphanumeric))?;
    first.truncate(first.trim_end().len());
    if lines.any(|l| !l.trim().is_empty()) {
        first.push_str(" …");
    }
    Some(first)
}

#[cfg(test)]
mod tests;
