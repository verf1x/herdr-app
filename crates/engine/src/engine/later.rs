//! Wake only for an armed local draft or an outstanding path check.
//! Release and cancellation run on the engine thread and share its journal.
use super::*;
use crate::chat::{Delivery, attachments};
use talk::dispatch::{After, Paused};

const CHECK: Duration = Duration::from_secs(3);
// Recheck the wall clock after sleep and before a distant appointment.
const RECHECK: u64 = 60_000;

struct Job {
    chat: String,
    serial: u64,
    folder: String,
    agent: String,
    profile: [u8; 32],
    files: Vec<String>,
    stamps: Vec<attachments::Stamp>,
    inline: bool,
    by: Instant,
}

pub(super) struct Checked {
    chat: String,
    serial: u64,
    result: Result<Vec<Picture>, Paused>,
}

struct Pending {
    id: String,
    serial: u64,
    by: Instant,
}

struct Write {
    pending: Pending,
    inline: bool,
    ready: Option<Vec<Picture>>,
}

#[derive(Default)]
struct Readers {
    serial: u64,
    jobs: Option<mpsc::SyncSender<Job>>,
}

impl Readers {
    fn submit(
        &mut self,
        chat: &str,
        delivery: Delivery<'_>,
        output: &mpsc::Sender<In>,
        home: &Home,
    ) -> Pending {
        self.serial = self.serial.wrapping_add(1);
        let mut pending = Pending {
            id: delivery.message.id.clone(),
            serial: self.serial,
            by: Instant::now() + CHECK,
        };
        let job = Job {
            chat: chat.into(),
            serial: pending.serial,
            by: pending.by,
            folder: delivery.to.folder.clone(),
            agent: delivery.to.agent.clone(),
            profile: delivery.profile,
            files: delivery.message.files.clone(),
            stamps: delivery.stamps.to_vec(),
            inline: delivery.inline,
        };
        let jobs = self
            .jobs
            .get_or_insert_with(|| readers(output.clone(), home));
        if jobs.try_send(job).is_err() {
            pending.by = Instant::now();
        }
        pending
    }
}

impl Job {
    fn inspect(&self, home: &Home) -> Result<Vec<Picture>, Paused> {
        let pictures = attachments::verify(&self.files, &self.stamps, self.inline, self.by)?;
        if Instant::now() >= self.by || folders::destination(home.path(), &self.folder).is_err() {
            return Err(Paused::Unavailable);
        }
        // Saving a profile and refreshing the engine are separate requests.
        // The actor independently checks its active profile before every write.
        if programs::saved_profile_key(home, &self.agent) != Some(self.profile) {
            return Err(Paused::Changed);
        }
        Ok(pictures)
    }
}

impl Checked {
    fn before(self, by: Instant) -> Result<Vec<Picture>, Paused> {
        if Instant::now() < by {
            self.result
        } else {
            Err(Paused::Unavailable)
        }
    }
}

#[derive(Default)]
pub(super) struct Checks {
    // The usual engine loop does not scan every saved session for timers.
    pub(super) armed: BTreeSet<String>,
    // One source, one destination. Neither has a clock while waiting.
    destinations: BTreeMap<String, String>,
    sources: BTreeMap<String, String>,
    readers: Readers,
    pending: BTreeMap<String, Pending>,
    writes: BTreeMap<String, Write>,
    // A long-running turn can span the deadline. The engine is awake
    // and still owns the draft. A restart loses this observation.
    waiting: BTreeMap<String, (String, Time)>,
}

impl Checks {
    /// Validate at the last opportunity, including after setup or replay.
    /// A result belongs to one attempt in one pass through the engine.
    pub(super) fn may_write(
        &mut self,
        chat: &str,
        delivery: Delivery<'_>,
        output: &mpsc::Sender<In>,
        home: &Home,
    ) -> Option<Vec<Picture>> {
        if let Some(write) = self.writes.get_mut(chat)
            && write.pending.id == delivery.message.id
            && write.inline == delivery.inline
        {
            if Instant::now() >= write.pending.by {
                write.ready = None;
                return None;
            }
            let pictures = write.ready.take()?;
            self.writes.remove(chat);
            return Some(pictures);
        }
        let inline = delivery.inline;
        let pending = self.readers.submit(chat, delivery, output, home);
        self.writes.insert(
            chat.into(),
            Write {
                pending,
                inline,
                ready: None,
            },
        );
        None
    }

    pub(super) fn restore(&mut self, id: &str, chat: &mut Chat, wall: Time) -> bool {
        let Some(draft) = chat.later().filter(|d| d.paused.is_none()) else {
            return false;
        };
        let pause = if draft.after.is_some() {
            Paused::Interrupted
        } else if !chat.knows_attachments() {
            Paused::Changed
        } else if draft.at <= wall && (!chat.triggered() || wall - draft.at > RECHECK) {
            Paused::Missed
        } else {
            // A committed event resumes only its pending validation,
            // inside the same freshness window used by the running engine.
            self.armed.insert(id.into());
            return false;
        };
        chat.pause_later(pause);
        true
    }

    pub(super) fn hide_claimed(&self, row: &mut Row) {
        if row.completion.is_some() && self.destinations.contains_key(&row.chat) {
            row.completion = None;
        }
    }

    pub(super) fn unwatch(&mut self, target: &str, touched: &mut BTreeSet<String>) {
        if let Some(source) = self.sources.remove(target) {
            self.destinations.remove(&source);
            touched.insert(source);
        }
    }

    pub(super) fn arm(&mut self, id: &str, chat: &Chat, touched: &mut BTreeSet<String>) {
        self.unwatch(id, touched);
        let Some(draft) = chat.later().filter(|d| d.paused.is_none()) else {
            return;
        };
        if let Some(after) = &draft.after {
            self.armed.remove(id);
            self.pending.remove(id);
            self.waiting.remove(id);
            self.destinations.insert(after.chat.clone(), id.into());
            self.sources.insert(id.into(), after.chat.clone());
            touched.insert(after.chat.clone());
        } else {
            self.armed.insert(id.into());
        }
    }
}

/// Two bounded readers keep a stalled volume out of the engine loop.
/// A late result cannot act on a different draft in the same window.
fn readers(output: mpsc::Sender<In>, home: &Home) -> mpsc::SyncSender<Job> {
    let (writer, jobs) = mpsc::sync_channel::<Job>(32);
    let jobs = Arc::new(Mutex::new(jobs));
    for _ in 0..2 {
        let jobs = jobs.clone();
        let output = output.clone();
        let home = home.clone();
        thread::spawn(move || {
            loop {
                let job = jobs.lock().expect("draft checks").recv();
                let Ok(job) = job else { return };
                let result = job.inspect(&home);
                let _ = output.send(In::CheckedDraft(Checked {
                    chat: job.chat,
                    serial: job.serial,
                    result,
                }));
            }
        });
    }
    writer
}

impl Engine {
    /// Validate the observed turn after the folder worker. A stale
    /// request cannot attach to the next turn or an imported row.
    pub(super) fn accepts_after(&self, id: &str, message: &str, after: &After) -> bool {
        let Some(target) = self.chats.get(id) else {
            return false;
        };
        if target.already(message) {
            return true;
        }
        if let Some(draft) = target.later() {
            return draft.message.id == message
                && (draft.after.as_ref() == Some(after) || target.triggered());
        }
        if self.drafts.destinations.contains_key(&after.chat)
            || self.drafts.sources.contains_key(&after.chat)
            || self.drafts.destinations.contains_key(id)
            || !target.event_target(after.target_turn)
        {
            return false;
        }
        self.chats.get(&after.chat).is_some_and(|source| {
            source.later().is_none()
                && source.running(after)
                && After::new(&source.row(), Some(&target.row())).as_ref() == Some(after)
        })
    }

    /// Take the edge before touching the destination. Only the matching
    /// Ended(Done) from the current host can arm the ordinary draft checks.
    pub(super) fn finish_after(&mut self, source: &str, success: Option<[u8; 16]>) {
        let Some(target) = self.drafts.destinations.remove(source) else {
            return;
        };
        self.drafts.sources.remove(&target);
        self.touched.insert(source.into());
        let Some(chat) = self.chats.get_mut(&target) else {
            return;
        };
        let Some(after) = chat.later().and_then(|draft| draft.after.as_ref()) else {
            return;
        };
        if after.chat != source {
            return;
        }
        if let Some(token) = success.filter(|t| *t == after.token) {
            if chat.completed(token, now()) {
                self.drafts.armed.insert(target.clone());
            }
        } else {
            chat.pause_later(Paused::Interrupted);
        }
        self.touched.insert(target);
        self.save_now = true;
    }

    /// Inspect only changed endpoints, without polling hosts or timers.
    /// A pending question in the source is still part of the same turn.
    pub(super) fn check_after(&mut self) {
        if self.drafts.destinations.is_empty() {
            return;
        }
        let mut interrupted = Vec::new();
        for id in &self.touched {
            if let Some(target) = self.drafts.destinations.get(id) {
                let pending = self
                    .chats
                    .get(target)
                    .and_then(|c| c.later())
                    .and_then(|d| d.after.as_ref());
                if !pending
                    .is_some_and(|after| self.chats.get(id).is_some_and(|c| c.running(after)))
                {
                    interrupted.push(id.clone());
                }
            } else if let Some(source) = self.drafts.sources.get(id) {
                let current = self.chats.get(id).is_some_and(|chat| {
                    chat.later().is_some_and(|d| {
                        d.paused.is_none()
                            && d.after
                                .as_ref()
                                .is_some_and(|a| chat.event_target(a.target_turn))
                    })
                });
                if !current {
                    interrupted.push(source.clone());
                }
            }
        }
        for source in interrupted {
            self.finish_after(&source, None);
        }
    }

    pub(super) fn draft_clock(&mut self, next: &mut Vec<Instant>, at: Instant, wall: Time) -> bool {
        let room = self.turn_room();
        let checks = &mut self.drafts;
        checks.writes.retain(|id, write| {
            let Some(chat) = self.chats.get_mut(id) else {
                return false;
            };
            if write.ready.is_some() || !chat.guards_delivery(&write.pending.id) {
                return false;
            }
            if at < write.pending.by {
                next.push(write.pending.by);
                return true;
            }
            if chat.withdraw_delivery(Paused::Unavailable) {
                self.save_now = true;
                self.touched.insert(id.clone());
            }
            false
        });
        checks.armed.retain(|id| {
            let Some(chat) = self.chats.get_mut(id) else {
                checks.pending.remove(id);
                checks.waiting.remove(id);
                return false;
            };
            let Some(draft) = chat
                .later()
                .filter(|draft| draft.paused.is_none() && draft.after.is_none())
            else {
                checks.pending.remove(id);
                checks.waiting.remove(id);
                return false;
            };
            if draft.at > wall {
                checks.waiting.remove(id);
                next.push(at + Duration::from_millis((draft.at - wall).min(RECHECK)));
                return true;
            }
            let last = checks
                .waiting
                .get(id)
                .filter(|(message, _)| message == &draft.message.id)
                .map_or(draft.at, |(_, last)| *last);
            let state = if wall.saturating_sub(last) > RECHECK {
                Paused::Missed
            } else if chat.waiting_to_check_files() || !room && !draft.message.files.is_empty() {
                checks.pending.remove(id);
                match checks.waiting.get_mut(id) {
                    Some((message, last)) if message == &draft.message.id => *last = wall,
                    _ => {
                        checks
                            .waiting
                            .insert(id.clone(), (draft.message.id.clone(), wall));
                    }
                }
                next.push(at + Duration::from_millis(RECHECK / 2));
                return true;
            } else if let Some(check) = checks.pending.get(id).filter(|p| p.id == draft.message.id)
            {
                if at < check.by {
                    next.push(check.by);
                    return true;
                }
                Paused::Unavailable
            } else {
                let delivery = chat.draft_delivery().expect("armed draft");
                let check = checks.readers.submit(id, delivery, &self.to_me, &self.home);
                next.push(check.by);
                checks.pending.insert(id.clone(), check);
                return true;
            };
            checks.pending.remove(id);
            checks.waiting.remove(id);
            chat.pause_later(state);
            self.save_now = true;
            self.touched.insert(id.clone());
            false
        });
        !checks.armed.is_empty() || !checks.writes.is_empty()
    }

    pub(super) fn checked_draft(&mut self, result: Checked) -> Result<()> {
        let id = result.chat.clone();
        if let Some(write) = self.drafts.writes.get_mut(&id)
            && write.pending.serial == result.serial
        {
            if let Some(chat) = self.chats.get_mut(&id)
                && chat.guards_delivery(&write.pending.id)
            {
                match result.before(write.pending.by) {
                    Ok(pictures) => write.ready = Some(pictures),
                    Err(reason) => self.save_now |= chat.withdraw_delivery(reason),
                }
                self.touched.insert(id);
            }
            return Ok(());
        }
        if self
            .drafts
            .pending
            .get(&id)
            .is_none_or(|check| check.serial != result.serial)
        {
            return Ok(());
        }
        let check = self.drafts.pending.remove(&id).expect("same draft");
        // Another checked draft may have taken the last slot in this
        // inbox batch. Keep the original file stamps for a fresh check.
        self.admit_turns();
        let Some(chat) = self.chats.get(&id) else {
            return Ok(());
        };
        if !chat.later().is_some_and(|p| {
            p.message.id == check.id && p.paused.is_none() && p.after.is_none() && p.at <= now()
        }) {
            return Ok(());
        }
        if !self.turn_room() && chat.later().is_some_and(|p| !p.message.files.is_empty()) {
            return Ok(());
        }
        if !self.fill(&id)? {
            return Ok(());
        }
        let Some(chat) = self.chats.get_mut(&id) else {
            return Ok(());
        };
        if chat.waiting_to_check_files() {
            return Ok(());
        }
        let released = result.before(check.by).and_then(|_| {
            chat.has_more();
            chat.is_live(Self::other(&past::opened(), chat));
            chat.release_later()
        });
        match released {
            Err(reason) => chat.pause_later(reason),
            Ok(()) => {
                if chat.kept.family.following {
                    chat.family().owes = false;
                    chat.family().following = false;
                }
                if chat.agent().acp().is_some()
                    && let Some(session) = chat.kept.talk.session.clone()
                {
                    let agent = chat.agent();
                    self.source_advanced(agent, &session, &check.id);
                }
            }
        }
        self.touched.insert(id);
        self.save_now = true;
        Ok(())
    }
}
