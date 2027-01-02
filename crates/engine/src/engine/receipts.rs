//! A submission and its result belong to one journal transaction. The
//! window can therefore lose its socket or the engine itself after the
//! commit without depending on the current contents of a chat or queue.
use super::{Engine, Journal, News, Refusal, Result, Time, now};
use crate::journal::Writer;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use talk::wire::{Opening, Operation, WindowCall};

const NAME: &str = "desktop receipts";
const CAPACITY: usize = 4096;
const ACCEPT: Time = 60_000;
const KEEP: Time = 2 * ACCEPT;

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Receipts {
    results: Vec<(Operation, Option<Refusal>)>,
    // Once we discard evidence, absence cannot prove non-delivery.
    through: Time,
    #[serde(skip)]
    pub changed: bool,
    #[serde(skip)]
    files: BTreeMap<String, Waiting>,
    // An opening is meaningful in this engine alone. Keep the additional
    // evidence private and no longer than the corresponding receipt.
    #[serde(skip)]
    pub(super) created: BTreeMap<Operation, (Opening, Time)>,
}

struct Waiting {
    chat: String,
    client: u64,
    to: u64,
    mark: Option<Operation>,
}

impl Receipts {
    pub fn load(journal: &Journal) -> Result<Self> {
        let mut receipts: Self = journal.fact(NAME)?.unwrap_or_default();
        receipts.trim(now());
        Ok(receipts)
    }

    pub fn save(&self, to: &Writer) -> Result<()> {
        if self.changed {
            to.learn(NAME, self)?;
        }
        Ok(())
    }

    pub fn resolve(&mut self, mark: Operation, error: Option<Refusal>) {
        if let Ok(at) = self.results.binary_search_by_key(&mark, |pair| pair.0) {
            self.results[at].1 = error;
            self.changed = true;
        }
    }

    /// None is a new, usable mark. Only a query can return a saved success.
    fn result(&self, mark: Operation, wall: Time) -> Option<Option<Refusal>> {
        if mark.issued > wall || wall - mark.issued >= KEEP {
            return Some(Some(Refusal::Unconfirmed));
        }
        let place = self.results.binary_search_by_key(&mark, |pair| pair.0);
        match place {
            Ok(at) => Some(self.results[at].1),
            Err(_) if mark.issued <= self.through || wall - mark.issued >= ACCEPT => {
                Some(Some(Refusal::Unconfirmed))
            }
            Err(_) => None,
        }
    }

    pub(super) fn record(&mut self, mark: Operation, result: Option<Refusal>, wall: Time) {
        let at = self.results.partition_point(|pair| pair.0 < mark);
        self.results.insert(at, (mark, result));
        self.changed = true;
        self.trim(wall);
    }

    pub fn expires(&self) -> Option<Time> {
        self.results
            .first()
            .map(|(mark, _)| mark.issued.saturating_add(KEEP))
    }

    pub fn trim(&mut self, wall: Time) {
        let expired = self
            .results
            .partition_point(|pair| pair.0.issued <= wall.saturating_sub(KEEP));
        let remove = expired.max(self.results.len().saturating_sub(CAPACITY));
        if remove > 0 {
            self.through = self.through.max(self.results[remove - 1].0.issued);
            for (mark, _) in self.results.drain(..remove) {
                self.created.remove(&mark);
            }
            self.changed = true;
        }
    }
}

impl Engine {
    /// File checks can't be replayed after a crash. Reserve the receipt
    /// before writing, and commit success only with the host's cursor.
    pub(super) fn await_file(
        &mut self,
        chat: String,
        token: String,
        client: u64,
        to: u64,
        mark: Option<Operation>,
    ) {
        if let Some(mark) = mark {
            self.receipts
                .record(mark, Some(Refusal::Unconfirmed), now());
        }
        self.receipts.files.insert(
            token,
            Waiting {
                chat,
                client,
                to,
                mark,
            },
        );
    }

    pub(super) fn finish_file(&mut self, token: &str, error: Option<Refusal>) {
        if let Some(waiting) = self.receipts.files.remove(token) {
            if let Some(mark) = waiting.mark {
                self.receipts.resolve(mark, error);
            }
            self.complete(waiting.client, waiting.to, None, error);
        }
    }

    pub(super) fn withdraw_files(&mut self) {
        let gone: Vec<_> = self
            .receipts
            .files
            .iter()
            .filter(|(token, waiting)| {
                !self
                    .chats
                    .get(&waiting.chat)
                    .is_some_and(|chat| chat.file_pending(token))
            })
            .map(|(token, _)| token.clone())
            .collect();
        for token in gone {
            self.finish_file(&token, Some(Refusal::Unconfirmed));
        }
    }

    pub(super) fn receipt(&mut self, client: u64, to: u64, mark: Operation) -> Option<Refusal> {
        if !self.clients.get(client).is_some_and(|c| c.known) {
            return Some(Refusal::Unknown);
        }
        let wall = now();
        if let Some(result) = self.receipts.result(mark, wall) {
            if result.is_none()
                && let Some(&(opening, original)) = self.receipts.created.get(&mark)
            {
                self.replies.push((
                    client,
                    News::Created {
                        to,
                        opening,
                        original,
                    },
                ));
            }
            return result;
        }
        // A folder check or a prefix read on another connection can still
        // finish later. Close this mark before returning the negative reply.
        let missing = Some(Refusal::NotReceived);
        self.receipts.record(mark, missing, wall);
        self.save_now = true;
        missing
    }

    /// Check again whenever control returns from a reader. Nothing else can
    /// take the same mark between this decision and the journal transaction.
    pub(super) fn may_submit(&mut self, client: u64, call: &WindowCall) -> bool {
        if let Some(mark) = call.mark {
            let error = if !call.request.needs_receipt()
                || !self.clients.get(client).is_some_and(|c| c.known)
            {
                Some(Refusal::Unknown)
            } else {
                self.receipts
                    .result(mark, now())
                    .map(|result| result.unwrap_or(Refusal::Unconfirmed))
            };
            if let Some(error) = error {
                self.complete(client, call.id, None, Some(error));
                return false;
            }
        }
        // Check before even an implicit reopen (Pass can need a prefix
        // read first). A failed check is this submission's durable result.
        let Some(expected) = call.target_opening else {
            return true;
        };
        let error = match call.request.submission_target() {
            None => Refusal::Unknown,
            Some(id) => match self.chats.get(id).filter(|c| c.visible()) {
                None => Refusal::NoChat,
                Some(chat)
                    if expected.matches(
                        self.revision[0],
                        chat.opening,
                        chat.created_by,
                        client,
                    ) =>
                {
                    return true;
                }
                Some(_) => Refusal::Over,
            },
        };
        self.complete(client, call.id, call.mark, Some(error));
        false
    }

    pub(super) fn complete(
        &mut self,
        client: u64,
        to: u64,
        mark: Option<Operation>,
        error: Option<Refusal>,
    ) {
        if let Some(mark) = mark {
            self.receipts.record(mark, error, now());
            self.save_now = true;
        }
        self.replies.push((client, News::Reply { to, error }));
    }
}

#[test]
fn old_journals_expire_evidence_and_never_reopen_evicted_marks() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("store");
    let mut journal = Journal::open(&file).unwrap();
    let mut ledger = Receipts::load(&journal).unwrap();
    let unknown = Some(Some(Refusal::Unconfirmed));
    let mark = |issued, n: u128| Operation {
        issued,
        nonce: n.to_be_bytes(),
    };
    let wall = now();
    let past = wall - 120_001;
    assert_eq!(ledger.result(mark(past, 1), past + 59_999), None);
    assert_eq!(ledger.result(mark(past, 1), past + 60_000), unknown);
    ledger.record(mark(past, 1), None, past);
    assert_eq!(ledger.result(mark(past, 1), past + 119_999), Some(None));
    assert_eq!(ledger.result(mark(past, 1), past + 120_000), unknown);
    journal.save(|to| ledger.save(to)).unwrap();
    let mut ledger = Receipts::load(&journal).unwrap();
    // Discarding expired evidence also protects against a clock moving back.
    assert_eq!(ledger.result(mark(past, 1), past), unknown);
    for n in 0..=CAPACITY {
        ledger.record(
            mark(wall, n as u128),
            (n == 1).then_some(Refusal::NoChat),
            wall,
        );
    }
    assert_eq!(ledger.results.len(), CAPACITY);
    journal.save(|to| ledger.save(to)).unwrap();
    drop(journal);
    let journal = Journal::open(&file).unwrap();
    let ledger = Receipts::load(&journal).unwrap();
    assert_eq!(ledger.result(mark(wall, 0), wall), unknown);
    assert_eq!(
        ledger.result(mark(wall, 1), wall),
        Some(Some(Refusal::NoChat))
    );
    assert_eq!(ledger.result(mark(wall, 2), wall), Some(None));
    assert_eq!(ledger.result(mark(wall, u128::MAX), wall), unknown);
    assert_eq!(ledger.result(mark(wall + 1, 0), wall + 1), None);
}
