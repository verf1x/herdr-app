//! A manually requested title uses one temporary provider slot. Validate
//! again before the only turn and once more before accepting the name.
use super::{Agent, Engine, In, News, Refusal};
use std::sync::mpsc;
use std::time::Duration;
use talk::naming::{Outcome, Proposal, Target};

mod codex;

pub(super) enum Stage {
    Before {
        client: u64,
        target: Target,
        model: String,
        ready: mpsc::Sender<bool>,
    },
    Done {
        client: u64,
        ticket: u64,
        target: Target,
        result: Outcome,
    },
}

impl Engine {
    fn title_current(&mut self, client: u64, target: &Target) -> bool {
        client::wsl::current().is_none()
            && self.clients.get(client).is_some_and(|c| c.known)
            && self
                .chats
                .get(&target.chat)
                .filter(|c| c.visible())
                .and_then(|chat| Target::new(&chat.row()))
                .as_ref()
                == Some(target)
    }

    fn title_model(&self, model: &str) -> bool {
        let codex = self.agent(Agent::Codex);
        codex.installed && codex.models.iter().any(|m| m.id == model)
    }

    pub(super) fn title_stage(&mut self, stage: Stage) {
        match stage {
            Stage::Before {
                client,
                target,
                model,
                ready,
            } => {
                let _ = ready.send(self.title_current(client, &target) && self.title_model(&model));
            }
            Stage::Done {
                client,
                ticket,
                target,
                result,
            } => {
                self.end_title();
                let result = if self.title_current(client, &target) {
                    result
                } else {
                    Outcome::Changed
                };
                self.clients
                    .tell(client, &News::TitleSuggestion { ticket, result });
            }
        }
    }

    pub(super) fn suggest_title(&mut self, client: u64, ticket: u64, proposal: &Proposal) {
        let Some(prompt) = proposal.prompt() else {
            self.clients.tell(
                client,
                &News::TitleSuggestion {
                    ticket,
                    result: Outcome::Unavailable,
                },
            );
            return;
        };
        let target = proposal.target.clone();
        let model = proposal.model.clone();
        let rejected = if !self.title_current(client, &target) {
            Some(Outcome::Changed)
        } else if !self.title_model(&model) {
            Some(Outcome::Unavailable)
        } else if !self.begin_title() {
            Some(Outcome::Busy)
        } else {
            None
        };
        if let Some(result) = rejected {
            self.clients
                .tell(client, &News::TitleSuggestion { ticket, result });
            return;
        }
        let to_me = self.to_me.clone();
        let job = std::thread::Builder::new()
            .name("title".into())
            .spawn(move || {
                let before = || {
                    let (ready, answer) = mpsc::channel();
                    let stage = Stage::Before {
                        client,
                        target: target.clone(),
                        model: model.clone(),
                        ready,
                    };
                    to_me.send(In::Title(Box::new(stage))).is_ok()
                        && answer.recv_timeout(Duration::from_secs(2)) == Ok(true)
                };
                let name = std::panic::catch_unwind(|| codex::generate(&model, &prompt, before))
                    .unwrap_or_default();
                let result = name.map(Outcome::Suggested).unwrap_or(Outcome::Unavailable);
                let _ = to_me.send(In::Title(Box::new(Stage::Done {
                    client,
                    ticket,
                    target,
                    result,
                })));
            });
        if job.is_err() {
            self.end_title();
            self.clients.tell(
                client,
                &News::TitleSuggestion {
                    ticket,
                    result: Outcome::Unavailable,
                },
            );
        }
    }

    pub(super) fn apply_title(
        &mut self,
        client: u64,
        target: &Target,
        name: &str,
    ) -> Option<Refusal> {
        if !self.title_current(client, target) || talk::naming::clean(name).as_deref() != Some(name)
        {
            return Some(Refusal::Over);
        }
        let chat = self.chats.get_mut(&target.chat).expect("current chat");
        chat.rename(name);
        self.touched.insert(target.chat.clone());
        self.save_now = true;
        None
    }
}
