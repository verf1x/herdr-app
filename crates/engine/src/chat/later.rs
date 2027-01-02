//! Transfer a scheduled draft to the ordinary durable queue exactly once.
//! Nothing here reads a file or starts a process on the engine thread.
use super::*;
use talk::dispatch::{After, Destination, Later, Paused, When};

/// Do not evict an outstanding acknowledgement to make room for a new one.
const RECEIPTS: usize = 128;

fn fingerprint(id: &str) -> [u8; 16] {
    Sha256::digest(id)[..16].try_into().expect("half digest")
}

/// A receipt exists only in this engine. Recovery of a host cannot
/// mint another one from the historical lines it replays.
#[derive(Default)]
pub(super) enum Receipt {
    #[default]
    None,
    Sent(String),
    Taken {
        token: [u8; 16],
        claims: Vec<[u8; 16]>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Appointment {
    draft: Later,
    /// Compare the profile across relaunches without journalling a program,
    /// its arguments or any environment variable.
    profile: [u8; 32],
    // Older drafts that lack identity information cannot authorize a file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    stamps: Vec<attachments::Stamp>,
    /// Retain the target turn until the asynchronous checks also pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target_turn: Option<u64>,
    /// Once the queue owns the text and files, keep only the original
    /// authorisation and message ID until the host confirms its write.
    #[serde(default)]
    queued: bool,
    /// Do not keep polling a file when the bridge is waiting for its peer.
    /// Any setup output, including a new host, requires a new file check.
    #[serde(skip)]
    last_offer: Option<(String, u64)>,
}

/// The immutable selection made by the sender, even after the queue takes the text.
pub(crate) struct Delivery<'a> {
    pub message: &'a Message,
    pub to: &'a Destination,
    pub profile: [u8; 32],
    pub stamps: &'a [attachments::Stamp],
    pub inline: bool,
}

impl Chat {
    /// Old journals still know the original deadline of an active timer.
    /// Capture it before an edit removes it or SendEarly moves it.
    pub(super) fn restore_timer(kept: &mut Kept) -> bool {
        let Some(p) = &kept.appointment else {
            return false;
        };
        if p.queued
            || p.target_turn.is_some()
            || p.draft.after.is_some()
            || !kept.accepted_timers.is_empty()
        {
            return false;
        }
        let wall = now();
        let until = p.draft.at;
        if until <= wall {
            return false;
        }
        kept.accepted_timers
            .push((fingerprint(&p.draft.message.id), until));
        true
    }

    pub(super) fn note_receipt(&mut self, event: &Event) {
        if let Event::Sent(message) | Event::Steered(message) = event {
            self.forget_delivery(&message.id);
        }
        match event {
            Event::Sent(message) if !self.kept.talk.busy() => {
                let automatic = self.kept.after_message.as_ref() == Some(&message.id);
                if automatic {
                    self.kept.after_message = None;
                }
                self.receipt = if !automatic
                    && self.caught_up
                    && self.visible()
                    && self.kept.family.parent.is_none()
                    && self
                        .kept
                        .talk
                        .head()
                        .queue
                        .iter()
                        .any(|m| m.id == message.id && dispatch::plain(m))
                    && std::env::var_os("HERDR_NATIVE_PREVIEW").is_none()
                {
                    Receipt::Sent(message.id.clone())
                } else {
                    Receipt::None
                };
            }
            Event::Taken { id, .. } if matches!(&self.receipt, Receipt::Sent(sent) if sent == id) =>
            {
                self.receipt = Receipt::Taken {
                    token: *uuid::Uuid::new_v4().as_bytes(),
                    claims: Vec::new(),
                };
            }
            Event::Ended(_)
            | Event::Refused(_)
            | Event::Gone(_)
            | Event::Unsent { .. }
            | Event::Unconfirmed { .. }
            | Event::Cleared => self.receipt = Receipt::None,
            _ => {}
        }
    }

    fn active_receipt(&self) -> Option<[u8; 16]> {
        if let Receipt::Taken { token, .. } = self.receipt
            && self.caught_up
            && self.visible()
            && self.link.is_some()
            && self.kept.talk.busy()
            && self.kept.terminal.is_none()
            && self.live.is_none()
            && self.stop.is_none()
            && self.ending.is_none()
            && !self.kept.reads
            && self.kept.changes.original().is_none()
            && self.kept.changes.waiting.is_empty()
        {
            return Some(token);
        }
        None
    }

    pub(super) fn completion(&self) -> Option<[u8; 16]> {
        let head = self.kept.talk.head();
        // Claude can acknowledge the prompt before naming its new session.
        if head.status != Status::Working
            || !head.asks.is_empty()
            || head.hold.is_some()
            || self.kept.talk.turns() == 0
            || self.kept.talk.session.as_deref().is_none_or(str::is_empty)
        {
            return None;
        }
        self.active_receipt()
    }

    // A question can briefly block a live source without changing its turn.
    pub fn running(&self, after: &After) -> bool {
        self.list_turn() == after.turn && self.active_receipt() == Some(after.token)
    }

    /// An After request can recur only while this very receipt is alive.
    /// Returning the draft releases the turn for a new message, not a replay.
    pub fn new_claim(&self, target: &str, message: &str) -> Result<Option<[u8; 16]>, Refusal> {
        let Receipt::Taken { claims, .. } = &self.receipt else {
            return Err(Refusal::Over);
        };
        let key = fingerprint(&format!("{}:{target}{message}", target.len()));
        if claims.contains(&key) {
            Ok(None)
        } else if claims.len() >= RECEIPTS {
            Err(Refusal::PendingWork)
        } else {
            Ok(Some(key))
        }
    }

    pub fn remember_claim(&mut self, key: [u8; 16]) {
        if let Receipt::Taken { claims, .. } = &mut self.receipt {
            claims.push(key);
        }
    }

    pub fn event_target(&self, turn: u64) -> bool {
        let talk = &self.kept.talk;
        self.visible()
            && self.list_turn() == turn
            && talk.head().queue.is_empty()
            && talk.head().asks.is_empty()
            && !talk.queue_paused()
            && After::target(&self.row())
    }

    pub fn completed(&mut self, token: [u8; 16], wall: Time) -> bool {
        if self
            .later()
            .is_none_or(|p| p.paused.is_some() || p.after.as_ref().is_none_or(|a| a.token != token))
        {
            return false;
        }
        if let Err(why) = self.ready_later() {
            self.pause_later(why);
            return false;
        }
        let p = &mut self.kept.appointment.as_mut().expect("waiting draft").draft;
        p.after = None;
        p.at = wall;
        self.talk().refresh();
        true
    }

    pub fn later(&self) -> Option<&Later> {
        self.kept
            .appointment
            .as_ref()
            .filter(|p| !p.queued)
            .map(|p| &p.draft)
    }

    pub(super) fn queued_schedule(&self) -> Option<&str> {
        self.kept
            .appointment
            .as_ref()
            .filter(|p| p.queued)
            .map(|p| p.draft.message.id.as_str())
            .or_else(|| {
                self.kept
                    .after_message
                    .as_deref()
                    .filter(|id| self.kept.talk.head().queue.iter().any(|m| m.id == *id))
            })
    }

    fn same_destination(&self, to: &Destination) -> bool {
        // A prepared agent can have received the id of a fresh local
        // session before the first prompt leaves the new-thread screen.
        let first = to.session.is_none()
            && self.kept.talk.turns() == 0
            && !self.kept.found
            && self.kept.start.is_none()
            && !self.kept.changes.any()
            && self.kept.clear_ticket.is_none()
            && !self.kept.talk.heard();
        to.agent == self.kept.agent
            && to.settings == self.kept.settings
            && to.folder == self.kept.folder
            && (first || to.session == self.kept.talk.session)
    }

    pub(super) fn destination(&self, to: &Destination) -> Result<(), Refusal> {
        if self.kept.terminal.is_some() {
            return Err(Refusal::InTerminal);
        }
        if self.live.is_some() {
            return Err(Refusal::InUse);
        }
        if !self.same_destination(to)
            || self.kept.changes.original().is_some()
            || !self.kept.changes.waiting.is_empty()
        {
            return Err(Refusal::Over);
        }
        if self.kept.redo.is_some()
            || self.ending.is_some()
            || self.kept.family.starting
            || self.kept.family.retry.is_some()
            || self.kept.reads
            || self.stop.is_some()
            || self.kept.changes.urgent.is_some()
        {
            return Err(Refusal::PendingWork);
        }
        Ok(())
    }

    pub fn already(&self, id: &str) -> bool {
        let talk = &self.kept.talk;
        talk.head().queue.iter().any(|m| m.id == id)
            || talk.item(id).is_some()
            || talk.compacting_request(id)
            || self.kept.changes.taken(id)
    }

    pub(super) fn expire_timers(&mut self, wall: Time) {
        self.kept.accepted_timers.retain(|(_, until)| *until > wall);
    }

    pub fn schedule(
        &mut self,
        message: Message,
        to: Destination,
        when: When,
        wall: Time,
        stamps: Vec<attachments::Stamp>,
    ) -> Result<(), Refusal> {
        if let Some(previous) = self.later() {
            if previous.message == message && previous.to == to {
                return Ok(());
            }
            return Err(Refusal::PendingWork);
        }
        if self.already(&message.id) {
            return Ok(());
        }
        self.expire_timers(wall);
        let key = fingerprint(&message.id);
        if self.kept.accepted_timers.iter().any(|(id, _)| *id == key) {
            return Ok(());
        }
        if self.queued_schedule().is_some() {
            return Err(Refusal::PendingWork);
        }
        self.destination(&to)?;
        let head = self.kept.talk.head();
        if self.is_bare_copy()
            || !head.asks.is_empty()
            || head.hold.is_some()
            || self.kept.talk.queue_paused()
        {
            return Err(Refusal::PendingWork);
        }
        if message.now || !dispatch::plain(&message) || crate::wsl::message(&message).is_err() {
            return Err(Refusal::Unknown);
        }
        let at = when.deadline(wall).ok_or(Refusal::Over)?;
        let profile = programs::profile_key(&to.agent).ok_or(Refusal::NoAgent)?;
        let paused = (stamps.len() != message.files.len()).then_some(Paused::Changed);
        let after = match &when {
            When::After(after) => Some(after.clone()),
            _ => {
                if self.kept.accepted_timers.len() >= RECEIPTS {
                    return Err(Refusal::PendingWork);
                }
                // SendEarly replaces the visible deadline, but the original
                // Schedule can still arrive from another window until then.
                let until = match when {
                    When::Undo(click) => click.saturating_add(When::GRACE),
                    _ => at,
                };
                self.kept.accepted_timers.push((key, until));
                None
            }
        };
        let target_turn = after.as_ref().map(|a| a.target_turn);
        self.kept.appointment = Some(Box::new(Appointment {
            draft: Later {
                message,
                to,
                at,
                undo: matches!(when, When::Undo(_)),
                after,
                paused,
            },
            profile,
            stamps,
            target_turn,
            queued: false,
            last_offer: None,
        }));
        self.restored_empty = false;
        self.talk().refresh();
        Ok(())
    }

    pub fn pause_later(&mut self, why: Paused) {
        if let Some(p) = &mut self.kept.appointment
            && !p.queued
            && p.draft.paused.is_none()
        {
            p.draft.paused = Some(why);
            self.talk().refresh();
        }
    }

    pub(super) fn take_later(&mut self) {
        self.kept.appointment = None;
        self.talk().refresh();
    }

    /// The receipt was accepted and saved alongside the source's end.
    /// No later event can arm this destination again.
    pub fn triggered(&self) -> bool {
        self.kept
            .appointment
            .as_ref()
            .is_some_and(|p| p.target_turn.is_some() && p.draft.after.is_none() && p.draft.at > 0)
    }

    pub fn knows_attachments(&self) -> bool {
        self.kept
            .appointment
            .as_ref()
            .is_some_and(|p| p.stamps.len() == p.draft.message.files.len())
    }

    /// Keep a file-backed prompt in the tray while a previous turn or
    /// queue entry runs. Verify its files when they can actually be given.
    pub fn waiting_to_check_files(&self) -> bool {
        let talk = &self.kept.talk;
        let head = talk.head();
        self.later().is_some_and(|p| !p.message.files.is_empty())
            && (talk.busy() || !head.queue.is_empty())
            && head.asks.is_empty()
            && head.hold.is_none()
            && !talk.queue_paused()
            && self.stop.is_none()
    }

    fn ready_later(&self) -> Result<(), Paused> {
        // An older journal could carry an unverified queue entry and
        // another timer simultaneously. Keep both available for review.
        if self.queued_schedule().is_some() {
            return Err(Paused::Interrupted);
        }
        if !self.knows_attachments() {
            return Err(Paused::Changed);
        }
        let p = self.kept.appointment.as_ref().ok_or(Paused::Changed)?;
        self.destination(&p.draft.to).map_err(|why| match why {
            Refusal::Over => Paused::Changed,
            _ => Paused::Interrupted,
        })?;
        if p.target_turn.is_some_and(|turn| !self.event_target(turn))
            || programs::profile_key(&p.draft.to.agent) != Some(p.profile)
        {
            return Err(Paused::Changed);
        }
        let talk = &self.kept.talk;
        let head = talk.head();
        if !self.visible()
            || !head.asks.is_empty()
            || head.hold.is_some()
            || !self.answers.is_empty()
            || talk.queue_paused()
            || talk.paused_report().is_some()
            || self.kept.run.is_some() && (!self.caught_up || self.link.is_none())
        {
            return Err(Paused::Interrupted);
        }
        Ok(())
    }

    pub fn send_early(&mut self, id: &str, wall: Time) -> Result<(), Refusal> {
        let Some(p) = self.later().filter(|p| p.message.id == id) else {
            return Err(Refusal::Sent);
        };
        if p.after.is_some() && p.paused.is_some() {
            return Err(Refusal::PendingWork);
        }
        if p.after.is_none() && p.at <= wall && p.paused.is_none() {
            return Ok(());
        }
        if let Err(why) = self.ready_later() {
            self.pause_later(why);
            return Err(if why == Paused::Changed {
                Refusal::Over
            } else {
                Refusal::PendingWork
            });
        }
        let p = &mut self.kept.appointment.as_mut().unwrap().draft;
        p.paused = None;
        p.after = None;
        p.at = wall;
        self.talk().refresh();
        Ok(())
    }

    /// The caller has just checked the files off-thread. The question,
    /// selected profile and permissions may have changed in the meantime.
    pub fn release_later(&mut self) -> Result<(), Paused> {
        self.ready_later()?;
        let message = self.later().ok_or(Paused::Changed)?.message.clone();
        if self.already(&message.id) {
            return Err(Paused::Changed);
        }
        let automatic = self
            .kept
            .appointment
            .as_ref()
            .is_some_and(|p| p.target_turn.is_some());
        let mark = automatic.then(|| message.id.clone());
        self.send(message, false).map_err(|_| Paused::Interrupted)?;
        if let Some(mark) = mark {
            self.kept.after_message = Some(mark);
        }
        let p = self.kept.appointment.as_mut().expect("checked draft");
        p.queued = true;
        p.last_offer = None;
        p.draft.message.text = String::new();
        p.draft.message.files = Vec::new();
        self.talk().refresh();
        Ok(())
    }

    pub(super) fn forget_delivery(&mut self, id: &str) {
        if self.guards_delivery(id) {
            self.kept.appointment = None;
            self.unsaved = true;
        }
    }

    pub fn guards_delivery(&self, id: &str) -> bool {
        self.kept.appointment.as_ref().is_some_and(|p| p.guards(id))
    }

    pub fn draft_delivery(&self) -> Option<Delivery<'_>> {
        let p = self.kept.appointment.as_ref().filter(|p| !p.queued)?;
        Some(p.delivery(&p.draft.message, false))
    }
}

impl Appointment {
    pub(super) fn guards(&self, id: &str) -> bool {
        self.queued && self.draft.message.id == id
    }

    pub(super) fn delivery<'a>(&'a self, message: &'a Message, inline: bool) -> Delivery<'a> {
        Delivery {
            message,
            to: &self.draft.to,
            profile: self.profile,
            stamps: &self.stamps,
            inline,
        }
    }

    pub(super) fn verify_write(
        &mut self,
        message: &Message,
        run: &Run,
        waiting: bool,
        inline: bool,
        check: impl FnOnce(Delivery<'_>) -> Option<Vec<Picture>>,
    ) -> Option<Vec<Picture>> {
        if waiting
            || self
                .last_offer
                .as_ref()
                .is_some_and(|(host, n)| host == &run.host && *n == run.seen)
        {
            return None;
        }
        let pictures = check(self.delivery(message, inline))?;
        self.last_offer = Some((run.host.clone(), run.seen));
        Some(pictures)
    }
}

impl Chat {
    /// Do not withdraw a prompt while its write is in flight or the host
    /// may still replay it. Sent removes the guard in that same transaction.
    pub fn review_delivery(&mut self) -> bool {
        if self.kept.run.is_some() && (!self.caught_up || self.flying != 0) {
            return false;
        }
        let Some(p) = self.kept.appointment.as_ref().filter(|p| p.queued) else {
            return self.review_old_trigger();
        };
        if self.same_destination(&p.draft.to)
            && p.target_turn
                .is_none_or(|turn| self.kept.talk.turns() == turn)
            && programs::profile_key(&p.draft.to.agent) == Some(p.profile)
        {
            return false;
        }
        self.withdraw_delivery(Paused::Changed)
    }

    /// Before wire 53 a confirmed event left just its message ID in the
    /// journal. There is no way to recover the original permissions. Keep
    /// it editable and intercept it again if a later turn releases the queue.
    fn review_old_trigger(&mut self) -> bool {
        let Some(id) = self.kept.after_message.as_deref() else {
            return false;
        };
        let talk = &mut self.kept.talk;
        if talk.item(id).is_some() || self.kept.changes.taken(id) {
            talk.unqueue(id);
        } else if talk.head().queue.iter().any(|m| m.id == id) {
            if talk.due().is_none_or(|m| m.id != id) {
                return false;
            }
            self.talk().hold();
            return true;
        }
        self.kept.after_message = None;
        self.unsaved = true;
        true
    }

    pub fn withdraw_delivery(&mut self, why: Paused) -> bool {
        let Some(p) = self.kept.appointment.as_mut().filter(|p| p.queued) else {
            return false;
        };
        let id = &p.draft.message.id;
        let Some(mut message) = self.kept.talk.unqueue(id) else {
            return false;
        };
        self.kept.after_message.take_if(|mark| mark == id);
        message.now = false;
        p.draft.message = message;
        p.queued = false;
        p.draft.paused = Some(why);
        self.talk().refresh();
        true
    }

    pub fn join_queue(
        &mut self,
        to: &Destination,
        turn: u64,
        expected: &[Message],
        ticket: String,
    ) -> Result<(), Refusal> {
        self.destination(to)?;
        if self.list_turn() != turn
            || self.already(&ticket)
            || self.later().is_some_and(|p| p.message.id == ticket)
        {
            return Err(Refusal::Over);
        }
        let talk = &self.kept.talk;
        let head = talk.head();
        // Waiting for capacity makes the first item editable. It is
        // still marked due internally so it can start when admitted.
        let same = if self.waiting_slot.is_some() {
            head.queue.len() == expected.len()
                && head.queue.iter().zip(expected).all(|(m, shown)| {
                    !shown.now && m.id == shown.id && m.text == shown.text && m.files == shown.files
                })
        } else {
            head.queue == expected && talk.due().is_none()
        };
        if !same
            || self.queued_schedule().is_some()
            || self.flying != 0
            || !head.asks.is_empty()
            || head.hold.is_some()
            || !self.answers.is_empty()
            || talk.paused_report().is_some()
        {
            return Err(Refusal::PendingWork);
        }
        let message = dispatch::combine(expected, ticket).ok_or(Refusal::Over)?;
        // Validate and insert the replacement before dropping any draft.
        // No other request or host write can run in the middle.
        self.send(message, true)?;
        for part in expected {
            self.talk().unqueue(&part.id);
        }
        Ok(())
    }
}
