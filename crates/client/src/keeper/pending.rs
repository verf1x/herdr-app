//! Keep a queued request intact until its first write. From that moment
//! onwards even a failed write may have reached the engine. A reconnect
//! or a silent peer can only cause a status read.
use super::{Call, Duration, Instant, Refusal, Request, line};
use talk::wire::{Opening, Operation, WindowCall};

const SILENCE: Duration = Duration::from_secs(10);
const LIMIT: Duration = Duration::from_secs(60);

pub(super) struct Pending {
    pub call: Call,
    target_opening: Option<Opening>,
    pub creating: Option<String>,
    /// The visible page may change while this close is in flight.
    pub closing_watch: Option<(String, u64)>,
    /// The original call number is meaningful only on this connection.
    first: Option<u64>,
    pub deadline: Option<Instant>,
    check: Option<Instant>,
    /// Only probes on this socket can still answer. One per silence
    /// interval plus the initial reconnect probe, all within LIMIT.
    probes: Vec<u64>,
    connection: u64,
}

impl Pending {
    pub fn new(call: Call, target_opening: Option<Opening>, start: Instant) -> Self {
        let creating = match &call.request {
            Request::New { chat, .. } => Some(chat.clone()),
            _ => None,
        };
        let deadline = call.request.needs_receipt().then_some(start + LIMIT);
        Self {
            call,
            target_opening,
            creating,
            closing_watch: None,
            deadline,
            first: None,
            check: None,
            probes: Vec::new(),
            connection: 0,
        }
    }

    pub fn next_check(&self) -> Option<Instant> {
        self.check
            .zip(self.deadline)
            .map(|(check, deadline)| check.min(deadline))
    }

    pub fn reconnected(&self, number: u64) -> bool {
        self.first.is_some_and(|first| first != number)
    }

    pub fn expired(&self, now: Instant) -> Option<Refusal> {
        self.deadline.filter(|end| now >= *end).map(|_| {
            if self.first.is_some() {
                Refusal::Unconfirmed
            } else {
                Refusal::NotReceived
            }
        })
    }

    pub fn answers(&self, number: u64, to: u64) -> bool {
        (self.connection == number && self.probes.contains(&to))
            || (self.call.id == to && (self.first == Some(number) || self.check.is_none()))
    }

    /// The caller decrements the private probe counter from the far end
    /// of the number space. Window numbers increase from one.
    pub fn packet(&mut self, number: u64, counter: &mut u64, now: Instant) -> Vec<u8> {
        self.first.get_or_insert(number);
        if self.check.is_some() {
            self.check = Some(now + SILENCE);
            *counter -= 1;
            if self.connection != number {
                self.connection = number;
                self.probes.clear();
            }
            self.probes.push(*counter);
            return line(&Call {
                id: *counter,
                request: self.call.request.clone(),
            });
        }
        if !self.call.request.needs_receipt() {
            return line(&self.call);
        }
        self.check = Some(now + SILENCE);
        let elapsed = now.saturating_duration_since(self.deadline.expect("submission") - LIMIT);
        let mark = Operation {
            issued: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .saturating_sub(elapsed)
                .as_millis() as u64,
            nonce: *uuid::Uuid::new_v4().as_bytes(),
        };
        let request = std::mem::replace(&mut self.call.request, Request::Receipt { of: mark });
        line(&WindowCall {
            id: self.call.id,
            mark: Some(mark),
            target_opening: self.target_opening.take(),
            request,
        })
    }
}

#[test]
fn the_minute_is_counted_from_submission_even_across_reconnections() {
    let start = Instant::now();
    let mut counter = u64::MAX;
    let mut attempt = Pending::new(
        Call {
            id: 1,
            request: Request::Send {
                chat: "shop".into(),
                message: talk::Message {
                    id: "1".into(),
                    text: "check".into(),
                    ..Default::default()
                },
                now: false,
            },
        },
        None,
        start,
    );
    assert_eq!(
        attempt.expired(start + Duration::from_secs(60)),
        Some(Refusal::NotReceived)
    );
    let _ = attempt.packet(1, &mut counter, start);
    for (number, second) in [(2, 19), (3, 32), (4, 59)] {
        let _ = attempt.packet(number, &mut counter, start + Duration::from_secs(second));
    }
    assert_eq!(attempt.next_check(), Some(start + Duration::from_secs(60)));
    assert_eq!(attempt.expired(start + Duration::from_millis(59_999)), None);
    assert_eq!(
        attempt.expired(start + Duration::from_secs(60)),
        Some(Refusal::Unconfirmed)
    );
}
