//! Shared read marks, following docs/labels.md. A label changed on another
//! screen must not be overwritten by every repaint of this one.
use super::*;
use desk::TerminalAgent;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Reading {
    pub page: Option<String>,
    looked: HashMap<String, u64>,
    pending: HashMap<String, u64>,
    writing: HashMap<String, Writing>,
}

enum Mark {
    Seen(u64),
    Unread(Box<TerminalAgent>, u64),
}

struct Writing {
    lowering: bool,
    next: Option<Mark>,
}

impl Writing {
    fn ends_unread(&self) -> bool {
        match self.next {
            None => self.lowering,
            Some(Mark::Seen(_)) => false,
            Some(Mark::Unread(..)) => true,
        }
    }
}

impl Reading {
    pub fn forget(&mut self, id: &str) {
        self.looked.remove(id);
        self.pending.remove(id);
        if let Some(write) = self.writing.get_mut(id) {
            write.next = None;
        }
    }

    /// The highest label in a burst acknowledges our raise even when the
    /// last event in the same burst was a deliberate lower from a phone.
    pub fn received(&mut self, (highest, reset): (HashMap<String, u64>, bool)) {
        self.pending
            .retain(|id, n| !reset && highest.get(id).is_none_or(|s| s < n));
    }

    pub fn apply(&self, id: &str, agent: &mut TerminalAgent) {
        if let Some(&n) = self.pending.get(id) {
            agent.seen = agent.seen.max(Some(n));
            if let Some(turn) = agent.turn {
                agent.unread = agent.seen.is_some_and(|s| s < turn);
            }
        }
    }

    fn raises(
        &mut self,
        visible: &[String],
        agents: &mut HashMap<String, TerminalAgent>,
    ) -> Vec<(String, u64)> {
        self.looked
            .retain(|id, _| visible.contains(id) && agents.contains_key(id));
        let mut writes = Vec::new();
        for id in visible {
            let Some(agent) = agents.get_mut(id) else {
                continue;
            };
            let Some(turn) = agent.turn else { continue };
            if self.looked.get(id) == Some(&turn) {
                continue;
            }
            self.looked.insert(id.clone(), turn);
            if agent.seen.is_some_and(|s| s >= turn)
                && !self.writing.get(id).is_some_and(Writing::ends_unread)
            {
                continue;
            }
            self.pending.insert(id.clone(), turn);
            self.apply(id, agent);
            writes.push((id.clone(), turn));
        }
        writes
    }
}

fn label(core: &Core, id: &str, turn: u64) -> anyhow::Result<()> {
    core.call(
        "terminal.label",
        json!({"terminal":id,"labels":{"herdr.seen":turn.to_string()}}),
    )?;
    Ok(())
}

fn lower(core: &Core, agent: &TerminalAgent, turn: u64) -> anyhow::Result<()> {
    let id = &agent.probe.key;
    let row = core.call("terminal.get", json!({"terminal":id}))?;
    anyhow::ensure!(
        turn > 0
            && agent.turn == Some(turn)
            && row["turn"] == turn
            && agents::can_close(&row, agent),
        "{}",
        tr::TERMINAL_CHANGED.get()
    );
    label(core, id, turn - 1)
}

impl Terminals {
    pub(super) fn share_seen(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.main_core.clone() else {
            return;
        };
        let group = self.reading.page.as_ref().and_then(|k| self.groups.get(k));
        let visible = match group {
            Some(g) if self.zoom.is_some() && self.zoom == self.reading.page => {
                vec![g.active.clone()]
            }
            Some(g) => g.leaves(),
            None => Vec::new(),
        };
        let writes = self.reading.raises(&visible, &mut self.agents);
        if writes.is_empty() {
            return;
        }
        if let Some(page) = &self.reading.page {
            self.sync_group(page, cx);
        }
        for (id, turn) in writes {
            self.write_mark(core.clone(), id, Mark::Seen(turn), cx);
        }
    }

    /// Keep writes in press order for each terminal. While one is in
    /// flight only the last requested state still needs writing.
    fn write_mark(&mut self, core: Arc<Core>, id: String, mark: Mark, cx: &mut Context<Self>) {
        if let Some(write) = self.reading.writing.get_mut(&id) {
            write.next = Some(mark);
            return;
        }
        let lowering = matches!(mark, Mark::Unread(..));
        self.reading.writing.insert(
            id.clone(),
            Writing {
                lowering,
                next: None,
            },
        );
        let address = id.clone();
        let writer = core.clone();
        let write = cx.background_executor().spawn(async move {
            match mark {
                Mark::Seen(turn) => (turn, label(&writer, &address, turn)),
                Mark::Unread(agent, turn) => (turn, lower(&writer, &agent, turn)),
            }
        });
        cx.spawn(async move |owner, cx| {
            let (turn, result) = write.await;
            let _ = owner.update(cx, |p, cx| {
                let Some(write) = p.reading.writing.remove(&id) else {
                    return;
                };
                if let Some(next) = write.next {
                    p.write_mark(p.main_core.clone().unwrap_or(core), id, next, cx);
                    return;
                }
                if lowering {
                    if p.reading.pending.get(&id) == Some(&turn) {
                        p.reading.pending.remove(&id);
                    }
                    if let Err(e) = result
                        && let Some(model) = p.model.as_ref().and_then(gpui::WeakEntity::upgrade)
                    {
                        model.update(cx, |m, cx| m.failure(e.to_string(), cx));
                    }
                } else if result.is_err() && p.reading.pending.get(&id) == Some(&turn) {
                    p.reading.forget(&id);
                }
            });
        })
        .detach();
    }

    pub(super) fn mark_unread(
        &mut self,
        target: &desk::ReturnConsole,
        turn: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.main_core.clone() else {
            return;
        };
        let Some(agent) = self
            .groups
            .get(&target.key)
            .and_then(|g| self.group_agent(g))
        else {
            return;
        };
        if agent.turn != Some(turn) || agent.probe.agent != target.agent || turn == 0 {
            return;
        }
        let Some(model) = self.model.as_ref().and_then(gpui::WeakEntity::upgrade) else {
            return;
        };
        if model.read(cx).unread_target(&target.key).as_ref() != Some(&(target.clone(), turn)) {
            return;
        }
        let id = agent.probe.key.clone();
        self.write_mark(core, id, Mark::Unread(Box::new(agent), turn), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hc::with_test_rpc;

    fn row(turn: u64) -> serde_json::Value {
        json!({"address":"t1","state":"live","labels":{"native":"main","herdr.seen":"1"},"turn":turn,"status":"done","foreground":{"argv":["codex"],"pid":4}})
    }

    #[test]
    fn one_write_per_visit_and_turn_even_if_a_phone_marks_it_unread() {
        let mut reading = Reading::default();
        let mut agents = HashMap::from([
            ("t1".into(), agents::activity(&row(2)).unwrap()),
            ("t2".into(), agents::activity(&row(2)).unwrap()),
        ]);
        let visible = ["t1".to_string()];
        assert_eq!(reading.raises(&visible, &mut agents), [("t1".into(), 2)]);
        assert!(!agents["t1"].unread);
        assert!(agents["t2"].unread);
        let mut before_ack = agents::activity(&row(2)).unwrap();
        reading.apply("t1", &mut before_ack);
        assert!(!before_ack.unread);
        reading.received((HashMap::from([("t1".into(), 2)]), false));
        let mut lowered = agents::activity(&row(2)).unwrap();
        reading.apply("t1", &mut lowered);
        agents.insert("t1".into(), lowered);
        assert!(reading.raises(&visible, &mut agents).is_empty());
        assert!(agents["t1"].unread);
        assert!(reading.raises(&[], &mut agents).is_empty());
        assert_eq!(reading.raises(&visible, &mut agents), [("t1".into(), 2)]);
        agents.insert("t1".into(), agents::activity(&row(3)).unwrap());
        assert_eq!(reading.raises(&visible, &mut agents), [("t1".into(), 3)]);
        reading.received((HashMap::new(), true));
        assert!(reading.pending.is_empty());
    }

    #[gpui::test]
    fn an_unread_click_follows_a_read_in_flight_and_a_return_can_overtake_it(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext as _;
        let (send, recv) = std::sync::mpsc::channel();
        let core = with_test_rpc(move |request| {
            if request["method"] == "terminal.get" {
                return Some(Ok(row(3)));
            }
            assert_eq!(request["method"], "terminal.label");
            let turn = request["params"]["labels"]["herdr.seen"].as_str().unwrap();
            send.send(turn.to_owned()).unwrap();
            Some(Ok(json!({})))
        });
        let owner = cx.new(|_| Terminals::default());
        let shown = ["t1".to_string()];
        let agent = agents::activity(&row(3)).unwrap();
        owner.update(cx, |p, cx| {
            p.agents.insert("t1".into(), agent.clone());
            assert_eq!(
                p.reading.raises(&shown, &mut p.agents),
                [("t1".to_owned(), 3)]
            );
            p.write_mark(core.clone(), "t1".into(), Mark::Seen(3), cx);
            p.write_mark(
                core.clone(),
                "t1".into(),
                Mark::Unread(Box::new(agent.clone()), 3),
                cx,
            );
            assert!(p.reading.writing["t1"].ends_unread());
        });
        cx.run_until_parked();
        assert_eq!(recv.try_iter().collect::<Vec<_>>(), ["3", "2"]);
        owner.update(cx, |p, cx| {
            assert!(p.reading.pending.is_empty() && p.reading.writing.is_empty());
            p.write_mark(
                core.clone(),
                "t1".into(),
                Mark::Unread(Box::new(agent), 3),
                cx,
            );
            assert!(p.reading.raises(&[], &mut p.agents).is_empty());
            for (id, turn) in p.reading.raises(&shown, &mut p.agents) {
                p.write_mark(core.clone(), id, Mark::Seen(turn), cx);
            }
            assert!(!p.reading.writing["t1"].ends_unread());
        });
        cx.run_until_parked();
        assert_eq!(recv.try_iter().collect::<Vec<_>>(), ["2", "3"]);
        owner.read_with(cx, |p, _| assert!(p.reading.writing.is_empty()));
    }

    #[test]
    fn only_a_current_idle_agent_allows_a_lower_write() {
        let (send, recv) = std::sync::mpsc::channel();
        let mut current = row(3);
        let core = with_test_rpc(move |request| {
            if request["method"] == "terminal.get" {
                let report = current.clone();
                current["turn"] = json!(4);
                return Some(Ok(report));
            }
            send.send(request).unwrap();
            Some(Ok(json!({})))
        });
        let agent = agents::activity(&row(3)).unwrap();
        lower(&core, &agent, 3).unwrap();
        assert!(lower(&core, &agent, 3).is_err());
        let request = recv.try_recv().unwrap();
        assert_eq!(request["method"], "terminal.label");
        assert_eq!(
            request["params"],
            json!({"terminal":"t1","labels":{"herdr.seen":"2"}})
        );
        assert!(recv.try_recv().is_err());
    }
}
