//! This state can live only as long as a single desktop connection.
//! The private fields and the destination never enter the window model.
use super::{Model, Request};
use talk::secrets::{Card, Notice, Step};

#[derive(Default)]
pub(super) struct Pending {
    card: Option<Box<Card>>,
    claim: Option<u64>,
    granted: bool,
}

impl Model {
    pub(crate) fn secret_busy(&self) -> bool {
        self.secrets.claim.is_some() || self.secrets.granted
    }

    pub(crate) fn secret_card(&self) -> Option<&Card> {
        self.secrets.card.as_deref().filter(|card| {
            self.desk.page.chat() == Some(&card.chat)
                && self
                    .desk
                    .row(&card.chat)
                    .is_some_and(|row| card.matches(row))
        })
    }

    pub(super) fn secret_notice(&mut self, notice: Notice) {
        match notice {
            Notice::Open(card) => {
                if self.desk.page.chat() != Some(&card.chat)
                    || !card.form.valid()
                    || client::wsl::current().is_some()
                {
                    self.ask(Request::Secret {
                        ticket: card.ticket,
                        step: Step::Decline,
                    });
                    return;
                }
                self.secrets = Pending {
                    card: Some(card),
                    ..Pending::default()
                };
            }
            Notice::Closed { ticket } => self.forget_secret(&ticket),
        }
    }

    pub(super) fn secret_reply(&mut self, ok: bool) {
        self.secrets.claim = None;
        if ok {
            self.secrets.granted = true;
        } else {
            self.secrets = Pending::default();
        }
    }

    pub(super) fn claiming(&self, id: u64) -> bool {
        self.secrets.claim == Some(id)
    }

    fn forget_secret(&mut self, ticket: &str) {
        if self
            .secrets
            .card
            .as_ref()
            .is_some_and(|c| c.ticket == ticket)
        {
            self.secrets = Pending::default();
        }
    }

    pub(crate) fn claim_secret(&mut self, ticket: &str) -> bool {
        if self.secrets.claim.is_some()
            || self.secrets.granted
            || self.secret_card().is_none_or(|card| card.ticket != ticket)
        {
            return false;
        }
        self.secrets.claim = Some(self.request(Request::Secret {
            ticket: ticket.to_owned(),
            step: Step::Claim,
        }));
        true
    }

    pub(crate) fn secret_granted(&self, ticket: &str) -> bool {
        self.secrets.granted && self.secret_card().is_some_and(|card| card.ticket == ticket)
    }

    pub(crate) fn finish_secret(&mut self, ticket: &str, saved: bool) {
        if self
            .secrets
            .card
            .as_ref()
            .is_some_and(|c| c.ticket == ticket)
            && (!saved || self.secrets.granted)
        {
            self.forget_secret(ticket);
            self.ask(Request::Secret {
                ticket: ticket.to_owned(),
                step: if saved { Step::Saved } else { Step::Decline },
            });
        }
    }
}
