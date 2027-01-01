//! A panel can ask for settings for a new thread. Only the panel can start it.
use crate::menu::{self, Do, Line, Lines};
use crate::{Desk, Happened, Model, choices};
use feed::lang::book as tr;
use gpui::Context;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use talk::{Settings, wire::AgentRow};

pub(crate) struct Give {
    ask: Value,
    agent: String,
    changes: BTreeMap<String, Settings>,
    tree: Option<bool>,
    transfer: Option<gpui::WeakEntity<crate::transfer::Choose>>,
    agent_only: bool,
}

impl Give {
    pub fn new(row: &Value, desk: &Desk) -> Self {
        Self {
            ask: row["ask"].clone(),
            agent: desk.kept.agent.clone(),
            changes: BTreeMap::new(),
            tree: (row["tree"] == true).then_some(false),
            transfer: None,
            agent_only: false,
        }
    }

    pub(crate) fn for_transfer(
        transfer: gpui::WeakEntity<crate::transfer::Choose>,
        agent: String,
        changes: BTreeMap<String, Settings>,
        agent_only: bool,
    ) -> Self {
        Self {
            ask: Value::Null,
            agent,
            changes,
            tree: None,
            transfer: Some(transfer),
            agent_only,
        }
    }

    pub(crate) fn heading(&self) -> Option<&'static str> {
        self.transfer.as_ref().map(|_| {
            if self.agent_only {
                tr::AGENT.get()
            } else {
                tr::AGENT_AND_MODEL.get()
            }
        })
    }

    fn selected<'a>(&self, desk: &'a Desk) -> Option<&'a AgentRow> {
        desk.agent(&self.agent)
            .filter(|a| a.installed)
            .or_else(|| desk.agents.iter().find(|a| a.installed))
    }

    fn settings(&self, desk: &Desk, agent: &str) -> Settings {
        self.changes
            .get(agent)
            .or_else(|| {
                desk.kept
                    .choices
                    .get(agent)
                    .filter(|_| self.transfer.is_none())
            })
            .cloned()
            .unwrap_or_default()
    }

    pub fn lines(&self, model: &Model, words: &str) -> Lines {
        let desk = &model.desk;
        let Some(agent) = self.selected(desk) else {
            let mut list = vec![Line::Say(tr::NO_AGENT_IS_INSTALLED.get().into())];
            list.extend(choices::agent_lines(model));
            return list.into();
        };
        let settings = self.settings(desk, &agent.agent);
        let known = Desk::known(agent, settings.model.as_deref());
        let whole = menu::is_whole(model, "give");
        let mut all: Vec<_> = desk
            .agents
            .iter()
            .filter(|a| a.installed)
            .map(|a| {
                Line::pick(
                    a.name.clone(),
                    a.agent == agent.agent,
                    Do::Agent(a.agent.clone()),
                )
                .with(feed::icons::agent_mark(&a.agent))
            })
            .collect();
        if self.agent_only {
            return Lines {
                all,
                foot: vec![],
                find: None,
            };
        }
        all.push(Line::Rule);
        if agent.models.is_empty() {
            all.push(Line::Say(tr::AGENT_CHOOSES_MODEL_ITSELF.get().into()));
        }
        let costs = self.transfer.is_some().then_some(agent.can.speed_costs);
        choices::models(agent, known, &settings, costs, whole, words, &mut all);
        let mut foot = vec![Line::Rule];
        if let Some(tree) = self.tree {
            foot.push(
                Line::pick(crate::worktrees::NEW_TREE, tree, Do::Separate(!tree)).with("worktree"),
            );
        }
        if self.transfer.is_some() {
            foot.clear();
        } else {
            foot.push(Line::pick(tr::START_THREAD.get(), false, Do::Give));
        }
        Lines {
            all,
            foot,
            find: (whole && agent.models.len() > choices::MANY).then_some(tr::FIND_MODEL),
        }
    }

    pub fn choose(&mut self, desk: &Desk, act: Do) {
        let Some(agent) = self.selected(desk) else {
            return;
        };
        let mut settings = self.settings(desk, &agent.agent);
        match act {
            Do::Agent(id) => {
                self.agent = id;
                return;
            }
            Do::Separate(on) => {
                self.tree = self.tree.map(|_| on);
                return;
            }
            Do::Model(id) => {
                if self.transfer.is_some() && settings.model != id {
                    settings.speed = settings.speed.filter(|s| s == "default");
                }
                settings.model = id;
                if let Some(m) = Desk::known(agent, settings.model.as_deref()) {
                    settings.effort = settings.effort.filter(|e| m.efforts.contains(e));
                    settings.speed = settings
                        .speed
                        .filter(|s| s == "default" || m.speeds.iter().any(|(id, _)| id == s));
                } else {
                    settings.effort = None;
                    settings.speed = None;
                }
            }
            Do::Speed(speed) if self.transfer.is_some() => settings.speed = speed,
            Do::Effort(effort) => settings.effort = effort,
            _ => return,
        }
        self.changes.insert(agent.agent.clone(), settings);
    }

    pub fn submit(self, model: &mut Model, cx: &mut Context<Model>) {
        let Some(agent) = self.selected(&model.desk).map(|a| a.agent.clone()) else {
            return;
        };
        if let Some(owner) = self.transfer {
            let _ = owner.update(cx, |dialog, cx| dialog.picked(agent, self.changes, cx));
            return;
        }
        let settings = self.settings(&model.desk, &agent);
        model.desk.kept.agent = agent.clone();
        if self.changes.contains_key(&agent) {
            model
                .desk
                .kept
                .choices
                .insert(agent.clone(), settings.clone());
        }
        model.save(cx);
        cx.emit(Happened::Given(
            json!({"ask":self.ask,"agent":agent,"model":settings.model,
            "effort":settings.effort,"worktree":self.tree.unwrap_or(false)}),
        ));
    }
}
