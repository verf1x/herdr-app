//! Relay a private form only to the windows already looking at this turn.
//! There is no transcript item, replay or durable request.
use super::{Chat, Clients, Engine, News, Refusal, folders};
use anyhow::{Context, Result, ensure};
use std::time::{Duration, Instant};
use talk::secrets::{Card, Form, Notice, Step};

const TIME: Duration = Duration::from_secs(90);
const CLOSED: &str =
    "The private request closed without confirmation. Do not ask for values in chat.";

pub(super) struct Pending {
    card: Card,
    host: String,
    caller: u64,
    viewers: Vec<u64>,
    claimed: bool,
    until: Instant,
}

impl Pending {
    fn live(&self, chat: Option<&Chat>) -> bool {
        chat.is_some_and(|c| {
            c.kept.created == self.card.opened
                && c.kept.agent == self.card.agent
                && c.list_turn() == self.card.turn
                && c.asking_host() == Some(self.host.as_str())
        })
    }

    fn closed(&self) -> News {
        News::Secret(Notice::Closed {
            ticket: self.card.ticket.clone(),
        })
    }

    fn finish(&self, clients: &Clients, saved: bool) {
        clients.tell_all(&self.viewers, &self.closed());
        let result = if saved {
            Ok(format!(
                "Saved names: {}. Do not read the file or print the values.",
                self.card.form.names.join(", ")
            ))
        } else {
            Err(CLOSED.to_owned())
        };
        clients.tell(self.caller, &News::Printed { result });
    }
}

impl Engine {
    pub(super) fn secret_request(&mut self, client: u64, id: &str, form: Form) -> Result<()> {
        ensure!(form.valid(), "Invalid variable names or purpose");
        ensure!(
            client::wsl::current().is_none(),
            "Private requests need a local thread"
        );
        let now = Instant::now();
        self.secret_deadline(now);
        ensure!(
            self.secrets
                .iter()
                .all(|p| p.card.chat != id && p.caller != client),
            "A private request is already open"
        );
        let chat = self.chats.get(id).context("The thread is closed")?;
        let host = chat.asking_host().context("No active agent turn")?;
        let card = Card {
            chat: id.to_owned(),
            ticket: uuid::Uuid::new_v4().to_string(),
            agent: chat.kept.agent.clone(),
            opened: chat.kept.created,
            turn: chat.list_turn(),
            form,
        };
        ensure!(
            folders::local(&chat.kept.folder)
                && card.matches(&chat.row())
                && !self.closing.contains_key(id),
            "Private requests need a local thread"
        );
        let viewers = self.clients.viewers(id);
        ensure!(
            !viewers.is_empty() && !viewers.contains(&client),
            "Open the thread in a desktop window first. Do not ask for values in chat."
        );
        self.clients.tell_all(
            &viewers,
            &News::Secret(Notice::Open(Box::new(card.clone()))),
        );
        self.secrets.push(Pending {
            card,
            host: host.to_owned(),
            caller: client,
            viewers,
            claimed: false,
            until: now + TIME,
        });
        Ok(())
    }

    pub(super) fn secret_step(&mut self, client: u64, ticket: &str, step: Step) -> Option<Refusal> {
        self.secret_deadline(Instant::now());
        let Some(index) = self
            .secrets
            .iter()
            .position(|p| p.card.ticket == ticket && p.viewers.contains(&client))
        else {
            return Some(Refusal::Over);
        };
        let pending = &mut self.secrets[index];
        match step {
            Step::Claim if !pending.claimed => {
                let closed = pending.closed();
                pending.viewers.retain(|&id| {
                    if id != client {
                        self.clients.tell(id, &closed);
                    }
                    id == client
                });
                pending.claimed = true;
            }
            Step::Saved if !pending.claimed => return Some(Refusal::Over),
            Step::Decline | Step::Saved => {
                self.secrets
                    .swap_remove(index)
                    .finish(&self.clients, step == Step::Saved);
            }
            Step::Claim => return Some(Refusal::Over),
        }
        None
    }

    pub(super) fn secret_deadline(&mut self, now: Instant) -> Option<Instant> {
        let mut next = None::<Instant>;
        self.secrets.retain_mut(|p| {
            if now >= p.until
                || self.clients.get(p.caller).is_none()
                || self.closing.contains_key(&p.card.chat)
                || !p.live(self.chats.get(&p.card.chat))
            {
                p.finish(&self.clients, false);
                return false;
            }
            p.viewers.retain(|&id| {
                let stays = self
                    .clients
                    .get(id)
                    .is_some_and(|v| v.known && v.viewing.as_ref() == Some(&p.card.chat));
                if !stays {
                    self.clients.tell(
                        id,
                        &News::Secret(Notice::Closed {
                            ticket: p.card.ticket.clone(),
                        }),
                    );
                }
                stays
            });
            if p.viewers.is_empty() {
                p.finish(&self.clients, false);
                return false;
            }
            next = Some(next.map_or(p.until, |at| at.min(p.until)));
            true
        });
        next
    }
}
