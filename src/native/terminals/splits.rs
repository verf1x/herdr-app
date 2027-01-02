//! A main terminal is one sidebar row with a Herdr layout tree. The row id
//! survives the exit of the first shell. A page belongs to one machine.
//! Only live addresses that Core still reports as main shells return.
use super::*;
use crate::layout::{Axis, Content, Node, Size};
use gpui::{AnyElement, Bounds, Pixels, canvas};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

pub(super) type Groups = BTreeMap<String, Group>;
type Rects = Rc<RefCell<BTreeMap<String, Bounds<Pixels>>>>;

fn leaf(key: &str) -> Node {
    Node::block(
        key,
        Content::Terminal {
            terminal: key.into(),
        },
    )
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Group {
    tree: Node,
    pub active: String,
    #[serde(skip)]
    recent: Vec<String>,
    #[serde(skip)]
    rects: Rects,
}

impl From<(Node, String)> for Group {
    fn from((tree, active): (Node, String)) -> Self {
        Self {
            tree,
            recent: vec![active.clone()],
            active,
            rects: Default::default(),
        }
    }
}
impl Group {
    pub fn persisted(self) -> (Node, String) {
        (self.tree, self.active)
    }
    pub fn new(key: &str) -> Self {
        Self {
            tree: leaf(key),
            active: key.to_owned(),
            recent: vec![key.to_owned()],
            rects: Default::default(),
        }
    }
    pub fn leaves(&self) -> Vec<String> {
        self.tree.terminals().iter().map(|n| n.id.clone()).collect()
    }
    pub fn contains(&self, id: &str) -> bool {
        self.tree.find(id).is_some_and(|n| n.terminal() == Some(id))
    }
    pub fn select(&mut self, key: &str) {
        self.active = key.to_owned();
        self.recent.retain(|p| p != key);
        self.recent.push(key.to_owned());
    }
    pub fn split(&mut self, old: &str, key: &str, axis: Axis) -> bool {
        if !self.contains(old) || self.contains(key) {
            return false;
        }
        let added = self
            .tree
            .split(old, axis, leaf(key), format!("split/{key}"));
        if added {
            self.select(key)
        }
        added
    }
    /// False means the last shell went away.
    pub fn remove(&mut self, id: &str) -> bool {
        if self.tree.id == id {
            return false;
        }
        self.tree.remove(id);
        // Herdr preserves the layout root. Here the page owns that identity,
        // so the last surviving child must become the new root as well.
        while self.tree.axis().is_some() && self.tree.children().len() == 1 {
            self.tree = self.tree.children_mut().unwrap().remove(0);
            self.tree.size = None;
        }
        self.recent.retain(|p| p != id);
        self.rects.borrow_mut().remove(id);
        if self.active == id {
            let next = self.recent.last().cloned().or_else(|| self.leaves().pop());
            let Some(key) = next else { return false };
            self.select(&key);
        }
        true
    }
    fn neighbor(&self, dir: &str) -> Option<String> {
        let rects = self.rects.borrow();
        crate::window::nearest(
            *rects.get(&self.active)?,
            dir,
            rects
                .iter()
                .filter(|(k, _)| **k != self.active)
                .map(|(k, v)| (k.clone(), *v)),
            &self.recent,
        )
    }
    fn valid(&self) -> bool {
        let mut keys = BTreeSet::new();
        self.contains(&self.active)
            && self.tree.walk().into_iter().all(|n| {
                let weight = match n.size {
                    Some(Size::Weight { weight }) => weight,
                    None => 1.,
                    _ => return false,
                };
                weight.is_finite()
                    && weight > 0.
                    && weight <= 1.
                    && keys.insert(n.id.as_str())
                    && n.floating.is_empty()
                    && !n.hidden
                    && if n.axis().is_some() {
                        n.id.starts_with("split/") && n.children().len() >= 2
                    } else {
                        !n.id.is_empty() && n.terminal() == Some(n.id.as_str())
                    }
            })
    }
}

/// A stale or unrelated address cannot attach to two different pages.
pub(super) fn restore(
    saved: &BTreeMap<String, serde_json::Value>,
    expected: &mut BTreeMap<String, Option<String>>,
) -> Groups {
    let mut groups = Groups::new();
    let mut reserved: BTreeSet<_> = expected.keys().cloned().collect();
    for (key, value) in saved {
        let Some(from) = expected.get(key).cloned() else {
            continue;
        };
        let Ok(group) = serde_json::from_value::<Group>(value.clone()) else {
            continue;
        };
        let leaves = group.leaves();
        let machine = remote::machine(key);
        if !group.valid()
            || leaves
                .iter()
                .any(|a| remote::machine(a) != machine || (a != key && reserved.contains(a)))
        {
            continue;
        }
        expected.remove(key);
        for address in leaves {
            reserved.insert(address.clone());
            expected.insert(address, from.clone());
        }
        groups.insert(key.clone(), group);
    }
    groups
}

pub(super) fn prune(groups: &mut Groups, stale: &mut BTreeMap<String, Option<String>>) {
    let mut lost = vec![];
    groups.retain(|key, g| {
        for leaf in g.leaves() {
            if let Some(from) = stale.remove(&leaf)
                && !g.remove(&leaf)
            {
                lost.push((key.clone(), from));
                return false;
            }
        }
        true
    });
    stale.extend(lost)
}
impl Terminals {
    pub(in crate::native) fn search_splits(
        owner: &Entity<Self>,
        cx: &gpui::App,
    ) -> Vec<desk::SplitPane> {
        let terminals = owner.read(cx);
        let mut panes = Vec::new();
        for (page, group) in &terminals.groups {
            if group.tree.axis().is_none() {
                continue;
            }
            for address in group.leaves() {
                let Some(pane) = terminals.main.get(&address) else {
                    continue;
                };
                let view = pane.view.read(cx);
                if view.ended.is_some() || terminals.returning.contains_key(&address) {
                    continue;
                }
                let folder = view.cwd.as_ref().unwrap_or(&pane.folder);
                let program = pane.program.as_deref().unwrap_or_else(|| tr::TERMINAL.get());
                let owner = owner.downgrade();
                let key = page.clone();
                panes.push(desk::SplitPane {
                    page: page.clone(),
                    view: pane.view.entity_id(),
                    title: format!("{program} · {address}"),
                    folder: folder.to_string_lossy().into_owned(),
                    select: Box::new(move |cx| {
                        let _ = owner.update(cx, |p, cx| p.select_main(&key, &address, cx));
                    }),
                });
            }
        }
        panes
    }

    pub(super) fn group_key(&self, address: &str) -> String {
        self.groups
            .iter()
            .find(|(_, g)| g.contains(address))
            .map_or_else(|| address.into(), |(k, _)| k.clone())
    }
    pub(super) fn save_group(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(model) = self.model.as_ref().and_then(gpui::WeakEntity::upgrade) else {
            return;
        };
        let Some(group) = self.groups.get(key) else {
            return;
        };
        model.update(cx, |m, cx| {
            if group.tree.id == key {
                m.desk.kept.console_layouts.remove(key);
            } else if let Ok(saved) = serde_json::to_value(group) {
                m.desk.kept.console_layouts.insert(key.to_owned(), saved);
            }
            m.save(cx)
        });
        self.share_seen(cx);
        self.sync_group(key, cx);
        cx.notify();
    }

    pub(super) fn group_agent(&self, group: &Group) -> Option<desk::TerminalAgent> {
        self.agents
            .get(&group.active)
            .or_else(|| {
                group
                    .leaves()
                    .into_iter()
                    .filter(|id| self.main.contains_key(id))
                    .find_map(|id| self.agents.get(&id))
            })
            .cloned()
            .map(|mut agent| {
                if agent.probe.key != group.active {
                    agent.pane = None;
                }
                agent
            })
    }

    pub(super) fn sync_group(&self, key: &str, cx: &mut Context<Self>) {
        let Some(model) = self.model.as_ref().and_then(gpui::WeakEntity::upgrade) else {
            return;
        };
        let Some(group) = self.groups.get(key) else {
            return;
        };
        let Some(pane) = self.main.get(&group.active) else {
            return;
        };
        if self.returning.keys().any(|id| group.contains(id)) {
            return;
        }
        let agent = self.group_agent(group);
        let cwd = pane.view.read(cx).cwd.clone();
        model.update(cx, |m, cx| {
            m.console_agent(key, agent, cx);
            m.console_activity(key, pane.program.clone(), cwd.as_deref(), cx)
        });
    }
    pub(super) fn select_main(&mut self, key: &str, leaf: &str, cx: &mut Context<Self>) {
        if let Some(group) = self.groups.get_mut(key)
            && group.active != leaf
            && group.contains(leaf)
        {
            group.select(leaf);
            self.save_group(key, cx);
        }
    }
    /// Only the page on screen can be split. For Close, the side panel
    /// owns its keyboard even when another terminal is visible in the middle.
    pub(in crate::native) fn shortcut(
        &mut self,
        page: Option<&str>,
        command: desk::ConsoleKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use desk::ConsoleKey::*;
        let closing = matches!(command, CloseTab | ClosePane);
        let focused = |pane: &Pane| {
            pane.view
                .read(cx)
                .focus_target(cx)
                .contains_focused(window, cx)
        };
        if closing && self.panes.get(self.selected).is_some_and(focused) {
            self.close(cx);
            return true;
        }
        let Some(key) = page else { return false };
        let Some(group) = self.groups.get(key) else {
            return false;
        };
        if closing && !self.main.get(&group.active).is_some_and(focused) {
            return false;
        }
        let action = match command {
            Above | Below if group.tree.axis().is_none() => return false,
            Above => "pane.go:up",
            Below => "pane.go:down",
            SplitRight => "pane.split:right",
            SplitDown => "pane.split:down",
            ClosePane => "pane.close",
            CloseTab => "native.end-terminal",
        };
        self.main_action(key, action, window, cx)
    }

    pub(super) fn main_action(
        &mut self,
        key: &str,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(group) = self.groups.get(key) else {
            return false;
        };
        let address = group.active.clone();
        let Some(pane) = self.main.get(&address) else {
            return false;
        };
        match action {
            "pane.split:right" | "pane.split:down" => {
                let axis = if action.ends_with("right") {
                    Axis::Row
                } else {
                    Axis::Column
                };
                let path = pane
                    .view
                    .read(cx)
                    .cwd
                    .clone()
                    .unwrap_or_else(|| pane.folder.clone());
                let what = match remote::machine(&address) {
                    Some(machine) => Launch::Remote {
                        machine: machine.to_owned(),
                        folder: path.to_str().filter(|s| !s.is_empty()).map(str::to_owned),
                    },
                    None => Launch::In(path),
                };
                self.start_main(&what, Some((key.into(), address, axis)), window, cx);
            }
            "pane.close" => self.close_pane(&address, cx),
            "native.end-terminal" => self.close_console(key, cx),
            "pane.zoom" => {
                if group.tree.axis().is_some() {
                    self.zoom = if self.zoom.as_deref() == Some(key) {
                        None
                    } else {
                        Some(key.into())
                    };
                    self.share_seen(cx);
                    cx.notify()
                }
            }
            _ if action.starts_with("pane.go:") => {
                let dir = &action["pane.go:".len()..];
                if let Some(target) = group.neighbor(dir) {
                    self.select_main(key, &target, cx)
                } else if group.tree.axis().is_none() && matches!(dir, "up" | "down") {
                    if dir == "up" {
                        window.dispatch_action(Box::new(desk::PreviousThread), cx)
                    } else {
                        window.dispatch_action(Box::new(desk::NextThread), cx)
                    }
                } else {
                    // There is no neighbour at this edge of a split.
                    return matches!(dir, "up" | "down");
                }
            }
            _ => return center::command(pane.view.clone(), action, window, cx),
        }
        true
    }
    pub(super) fn draw_main(&self, key: &str, cx: &Context<center::Center>) -> Option<AnyElement> {
        let group = self.groups.get(key)?;
        let node = if self.zoom.as_deref() == Some(key) {
            group.tree.find(&group.active)?
        } else {
            &group.tree
        };
        Some(self.draw_node(key, group, node, cx))
    }
    fn draw_node(
        &self,
        key: &str,
        group: &Group,
        node: &Node,
        cx: &Context<center::Center>,
    ) -> AnyElement {
        let weight = match node.size {
            Some(Size::Weight { weight }) => weight,
            _ => 1.,
        };
        let frame = div()
            .flex()
            .flex_1()
            .flex_grow(weight)
            .min_w_0()
            .min_h_0()
            .overflow_hidden();
        if let Some(axis) = node.axis() {
            return frame
                .when(axis == Axis::Column, |d| d.flex_col())
                .gap(px(2.))
                .bg(Look::of(cx).border)
                .children(
                    node.children()
                        .iter()
                        .map(|n| self.draw_node(key, group, n, cx)),
                )
                .into_any_element();
        }
        let Some(pane) = self.main.get(&node.id) else {
            return frame.into_any_element();
        };
        let rects = group.rects.clone();
        let address = node.id.clone();
        let leaf = node.id.clone();
        let page = key.to_owned();
        let is_split = group.tree.axis().is_some();
        let active = group.active == node.id;
        let look = Look::of(cx);
        frame
            .relative()
            .bg(look.back)
            .when(is_split, |d| {
                d.border_1()
                    .border_color(if active { look.focus } else { look.back })
            })
            .debug_selector(|| format!("main-pane-{}", node.id))
            .capture_any_mouse_down(cx.listener(move |s, _, _, cx| {
                s.owner.update(cx, |p, cx| p.select_main(&page, &leaf, cx))
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        rects.borrow_mut().insert(address, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(crate::window::shown_terminal(&pane.view, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};
    #[test]
    fn splits_keep_one_page_across_exit_restore_and_neighbor_focus() {
        let mut group = Group::new("one");
        assert!(group.split("one", "two", Axis::Row));
        assert!(group.split("two", "three", Axis::Column));
        for (id, x, y, w, h) in [
            ("one", 0., 0., 250., 400.),
            ("two", 252., 0., 250., 199.),
            ("three", 252., 201., 250., 199.),
        ] {
            group.rects.borrow_mut().insert(
                id.into(),
                Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
            );
        }
        assert_eq!(group.neighbor("up").as_deref(), Some("two"));
        assert_eq!(group.neighbor("left").as_deref(), Some("one"));
        let saved = BTreeMap::from([("one".into(), json!(&group))]);
        let mut expected = BTreeMap::from([("one".into(), Some("shop".into()))]);
        let mut groups = restore(&saved, &mut expected);
        assert_eq!(expected.len(), 3);
        assert_eq!(groups["one"].active, "three");
        expected.remove("two");
        prune(&mut groups, &mut expected);
        assert!(expected.is_empty());
        assert_eq!(groups["one"].active, "two");
        assert_eq!(groups["one"].leaves(), ["two"]);
        let saved = BTreeMap::from([("one".into(), json!(&groups["one"]))]);
        let mut expected = BTreeMap::from([("one".into(), Some("shop".into()))]);
        let mut groups = restore(&saved, &mut expected);
        assert_eq!(expected.keys().next().unwrap(), "two");
        prune(&mut groups, &mut expected);
        assert!(groups.is_empty());
        assert_eq!(expected.keys().next().unwrap(), "one");
    }
    #[test]
    fn a_split_always_stays_on_its_own_machine() {
        for second in ["t2", "site/t2", "shop/t2"] {
            let mut g = Group::new("shop/t1");
            assert!(g.split("shop/t1", second, Axis::Row));
            let mut expected = BTreeMap::from([("shop/t1".into(), None)]);
            let saved = BTreeMap::from([("shop/t1".into(), json!(&g))]);
            let groups = restore(&saved, &mut expected);
            assert_eq!(groups.contains_key("shop/t1"), second == "shop/t2");
            assert_eq!(expected.contains_key(second), second == "shop/t2");
        }
    }

    #[test]
    fn no_layout_can_claim_another_pages_terminal() {
        let mut g = Group::new("one");
        assert!(g.split("one", "two", Axis::Row));
        let mut expected = BTreeMap::from([("one".into(), None), ("two".into(), None)]);
        let saved = BTreeMap::from([("one".into(), json!(&g))]);
        assert!(restore(&saved, &mut expected).is_empty());
        assert_eq!(expected.len(), 2);
    }
}
