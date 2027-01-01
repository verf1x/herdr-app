//! A confirmation belongs to one window and one fresh reading. Only the
//! wire copy gets an offer, so a saved plan can never authorize a reset.

use super::*;
use plans::Attempt;
use talk::ResetState;
use uuid::Uuid;

const ATTEMPT: &str = "codex reset";

#[derive(Default)]
pub(super) struct Controls {
    offers: BTreeMap<u64, [u8; 16]>,
    balance: Option<plans::Balance>,
    pending: Option<Attempt>,
    retrying: bool,
}

impl Controls {
    pub(super) fn open(journal: &Journal, plans: &mut [(String, Plan)]) -> Result<Self> {
        let pending = journal.fact::<Option<Attempt>>(ATTEMPT)?.flatten();
        if let Some((_, plan)) = plans.iter_mut().find(|(agent, _)| agent == "codex")
            && let Some(reset) = &mut plan.resets
        {
            reset.offer = None;
            reset.state = if pending.is_some() {
                ResetState::Unknown
            } else if reset.state == ResetState::Unverified {
                ResetState::Unverified
            } else {
                ResetState::Ready
            };
        }
        Ok(Self {
            pending,
            ..Default::default()
        })
    }

    pub(super) fn forget(&mut self, client: u64) {
        self.offers.remove(&client);
    }

    fn authorized(&self) -> Option<&plans::Balance> {
        self.balance
            .as_ref()
            .filter(|b| b.can_confirm() && self.pending.as_ref().is_none_or(|p| p.matches(b)))
    }
}

impl Engine {
    pub(super) fn using_reset(&self) -> bool {
        self.asks_plans
            && self
                .plans
                .iter()
                .any(|(_, p)| p.resets.is_some_and(|r| r.state == ResetState::Running))
    }

    pub(super) fn codex_profile_changed(&mut self) {
        // A pooled reader can still be connected to the previous account.
        self.codex_reads = Default::default();
        self.plans_asked = None;
        self.resets.balance = None;
        if let Some((_, codex)) = self.plans.iter_mut().find(|(agent, _)| agent == "codex")
            && let Some(reset) = &mut codex.resets
            && reset.state != ResetState::Running
        {
            reset.state = ResetState::Changed;
            self.show_plans();
        }
    }

    pub(super) fn use_reset(&mut self, client: u64, offer: [u8; 16]) -> Result<Option<Refusal>> {
        if !self.clients.get(client).is_some_and(|c| c.known) {
            return Ok(Some(Refusal::Unknown));
        }
        let at = self
            .plans
            .iter()
            .position(|(agent, plan)| agent == "codex" && plans::current(plan));
        let Some((balance, at)) = self.resets.authorized().zip(at).filter(|(b, _)| {
            !self.asks_plans
                && self.resets.offers.get(&client) == Some(&offer)
                && programs::profile_key("codex") == Some(b.profile)
        }) else {
            self.known_plans(client);
            return Ok(Some(Refusal::Over));
        };
        let balance = balance.clone();
        let plans = self.plans.clone();
        self.resets.retrying = self.resets.pending.is_some();
        let attempt = self.resets.pending.get_or_insert_with(|| balance.attempt());
        // Commit before starting the only worker allowed to send the write.
        // On restart the key is available solely for another confirmation.
        self.journal.learn(ATTEMPT, attempt)?;
        let attempt = attempt.clone();
        let home = self.home.clone();
        let to_me = self.to_me.clone();
        self.plans[at].1.resets.as_mut().expect("offered").state = ResetState::Running;
        self.asks_plans = true;
        self.show_plans();
        thread::spawn(move || {
            let _ = to_me.send(In::Plans(plans::redeem(
                plans, at, balance, &home, &attempt,
            )));
        });
        Ok(None)
    }

    pub(super) fn learn_plans(&mut self, report: plans::Report) -> Result<()> {
        let plans::Report {
            mut plans,
            balance,
            outcome,
        } = report;
        if plans.iter().any(|(agent, plan)| {
            self.plans
                .iter()
                .any(|(old, known)| agent == old && plan.limits != known.limits)
        }) {
            self.token_reads.changed();
        }
        if let Some(state) = outcome
            && state != ResetState::Unknown
            && !(state == ResetState::Changed && self.resets.retrying)
        {
            self.resets.pending = None;
            self.journal.learn(ATTEMPT, &self.resets.pending)?;
        }
        let balance = balance.filter(|b| programs::profile_key("codex") == Some(b.profile));
        if let Some(attempt) = &self.resets.pending
            && let Some((_, codex)) = plans.iter_mut().find(|(agent, _)| agent == "codex")
            && let Some(credits) = &mut codex.resets
        {
            // The last credit can disappear with the lost reply. An empty
            // list from a server without account IDs proves no change of login.
            credits.state = if balance
                .as_ref()
                .is_some_and(|b| b.can_confirm() && !attempt.matches(b))
            {
                ResetState::Changed
            } else {
                ResetState::Unknown
            };
        }
        // A failed preflight explains the change but grants no new offer.
        self.resets.balance = balance.filter(|_| outcome != Some(ResetState::Changed));
        self.journal.learn("plans", &plans)?;
        (self.plans, self.asks_plans) = (plans, false);
        self.show_plans();
        Ok(())
    }

    pub(super) fn known_plans(&mut self, client: u64) {
        let mut plans = self.plans.clone();
        if !self.asks_plans
            && self.resets.authorized().is_some()
            && self.clients.get(client).is_some_and(|c| c.known)
            && let Some((_, codex)) = plans.iter_mut().find(|(agent, _)| agent == "codex")
            && plans::current(codex)
            && let Some(credits) = &mut codex.resets
            && (credits.count > 0 || credits.state == ResetState::Unknown)
        {
            let offer = self
                .resets
                .offers
                .entry(client)
                .or_insert_with(|| Uuid::new_v4().into_bytes());
            credits.offer = Some(*offer);
        }
        self.clients.tell(
            client,
            &News::Plans {
                plans,
                asking: self.asks_plans,
            },
        );
    }

    pub(super) fn show_plans(&mut self) {
        self.resets.offers.clear();
        for client in self.clients.everyone() {
            self.known_plans(client);
        }
    }
}
