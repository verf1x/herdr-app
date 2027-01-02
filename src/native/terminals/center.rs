//! Plain terminals are pages. Their lifetime is independent of the side panel.
mod restore;

use super::*;
use desk::{Console, Happened};
use std::collections::BTreeMap;

pub(in crate::native) struct Center {
    pub(super) owner: Entity<Terminals>,
    model: Entity<Model>,
    focus: bool,
    shown: Option<String>,
}

impl Center {
    pub(in crate::native) fn new(
        owner: Entity<Terminals>,
        model: Entity<Model>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&model, |s: &mut Self, model, event, cx| {
            if matches!(event, Happened::Page | Happened::Field) {
                s.focus = model.read(cx).desk.page.terminal().is_some();
                cx.notify();
            }
            if let Happened::ReturnConsole(choice) = event {
                s.owner
                    .update(cx, |p, cx| p.back_to_chat(&model, choice.clone(), cx));
            }
            if let Happened::UnreadConsole(target, turn) = event {
                s.owner.update(cx, |p, cx| p.mark_unread(target, *turn, cx));
            }
            if let Happened::EndConsole(key) = event {
                s.owner.update(cx, |p, cx| p.close_console(key, cx));
            }
        })
        .detach();
        cx.observe(&model, |s: &mut Self, model, cx| {
            let selected = model.read(cx).console_in_front();
            if selected != s.owner.read(cx).reading.page.as_deref() {
                let key = selected.map(str::to_owned);
                s.owner.update(cx, |p, cx| {
                    p.reading.page = key;
                    p.share_seen(cx);
                });
            }
        })
        .detach();
        cx.observe(&owner, |_: &mut Self, _, cx| cx.notify())
            .detach();
        if !model.read(cx).desk.kept.consoles.is_empty() {
            owner.update(cx, |p, cx| p.restore(&model, cx));
        }
        Self {
            owner,
            model,
            focus: true,
            shown: None,
        }
    }
}

impl Render for Center {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.model.read(cx).desk.page.terminal();
        let panel = self.owner.read(cx);
        let active = selected
            .and_then(|key| panel.groups.get(key))
            .map(|g| g.active.clone());
        let next = std::mem::take(&mut self.focus) || self.shown != active;
        let view = selected.and_then(|key| panel.draw_main(key, cx));
        if next && let Some(pane) = active.as_ref().and_then(|id| panel.main.get(id)) {
            pane.view.read(cx).focus_target(cx).focus(window, cx);
        }
        self.shown = active;
        div()
            .key_context("MainConsole")
            .flex()
            .debug_selector(|| "main-terminal".into())
            .size_full()
            .overflow_hidden()
            .on_action(
                cx.listener(|s, action: &herdr_shell::action::ShellAction, window, cx| {
                    let Some(key) = s.model.read(cx).desk.page.terminal().map(str::to_owned) else {
                        return cx.propagate();
                    };
                    if !s
                        .owner
                        .update(cx, |p, cx| p.main_action(&key, action.id(), window, cx))
                    {
                        cx.propagate()
                    }
                }),
            )
            .children(view)
    }
}

pub(super) fn command(
    view: Entity<TerminalView>,
    id: &str,
    window: &mut Window,
    cx: &mut gpui::App,
) -> bool {
    view.update(cx, |v, cx| {
        match id {
            "terminal.search" => v.open_search(window, cx),
            "terminal.copy" => return v.copy(cx),
            "terminal.paste" => v.paste(cx),
            "terminal.paste_image" => v.paste_image(cx),
            "terminal.select_all" => v.select_all(cx),
            _ => return false,
        }
        true
    })
}

struct Started {
    address: String,
    folder: PathBuf,
    from: Option<String>,
    row: Console,
    activity: Option<desk::TerminalAgent>,
}

fn restored(
    rows: &serde_json::Value,
    expected: &mut BTreeMap<String, Option<String>>,
) -> Vec<Started> {
    let mut list = Vec::new();
    for row in rows["terminals"].as_array().into_iter().flatten() {
        if row["labels"]["native"] != "main" || row["state"] != "live" {
            continue;
        }
        let Some(address) = row["address"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        if !expected.contains_key(address) {
            continue;
        }
        let opened = row["created_ms"].as_u64().unwrap_or_default();
        let folder = row["labels"]["native_project"].as_str().unwrap_or_default();
        let cwd = row["cwd"].as_str().unwrap_or(folder);
        let console = if let Some(machine) = remote::machine(address) {
            if !remote::valid_address(address) || row["labels"]["native_machine"] != machine {
                continue;
            }
            let Some(console) = Console::remote(address.into(), cwd.into(), opened) else {
                continue;
            };
            console
        } else if std::path::Path::new(folder).is_absolute()
            && row["labels"]["native_machine"].is_null()
        {
            Console::new(address.into(), folder.into(), opened)
        } else {
            continue;
        };
        list.push(Started {
            address: address.into(),
            folder: cwd.into(),
            from: expected.remove(address).unwrap(),
            row: console,
            activity: agents::activity(row),
        });
    }
    list
}

impl Terminals {
    pub(in crate::native) fn main_shell(
        &mut self,
        what: &Launch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_main(what, None, window, cx);
    }

    pub(super) fn start_main(
        &mut self,
        what: &Launch,
        split: Option<(String, String, crate::layout::Axis)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(model) = self.model.as_ref().and_then(gpui::WeakEntity::upgrade) else {
            return;
        };
        let desk = &model.read(cx).desk;
        let page = desk.page.clone();
        let mut agent = match what {
            Launch::Agent(_) | Launch::Command { .. }
                if std::env::var_os("HERDR_NATIVE_PREVIEW").is_some() =>
            {
                model.update(cx, |m, cx| {
                    m.say(tr::DEMO_NO_AGENT_TERMINALS.get().into(), cx)
                });
                return;
            }
            Launch::Agent(agent) => Some(agent.clone()),
            _ => None,
        };
        let (at, tree) = match what {
            Launch::Agent(a) => (
                (!a.folder.is_empty()).then(|| a.folder.clone().into()),
                agent.as_mut().and_then(|a| a.tree.take()),
            ),
            Launch::In(path) => (Some(path.clone()), None),
            Launch::Command { checkout, .. } => (Some(checkout.path.clone().into()), None),
            Launch::Worktree { folder, base } => (Some(folder.clone()), Some(base.clone())),
            _ => (None, None),
        };
        let recipe = matches!(what, Launch::Command { .. }).then(|| what.clone());
        let remote = match what {
            Launch::Remote { machine, folder } => Some((machine.clone(), folder.clone())),
            _ => None,
        };
        let project = desk
            .open()
            .map_or_else(|| desk.kept.folder.clone(), |r| r.folder.clone());
        let display = terminal::initial_display(window);
        let core = self.main_core.clone().or_else(|| self.core.clone());
        let from = agent
            .as_ref()
            .and_then(|a| a.resume.as_ref().map(|(chat, _)| chat.clone()))
            .or_else(|| page.chat().map(str::to_string));
        let start = cx.background_executor().spawn(async move {
            let core = match core {
                Some(core) => core,
                None => Core::connect()?,
            };
            if let Some((machine, directory)) = remote {
                let (address, dir) = remote::run(&core, &machine, directory, display)?;
                let row = Console::remote(address.clone(), dir.clone(), feed::now())
                    .ok_or_else(|| anyhow::anyhow!("Invalid remote terminal address"))?;
                return Ok((
                    core,
                    Started {
                        address,
                        folder: dir.into(),
                        from,
                        row,
                        activity: None,
                    },
                ));
            }
            let path = folder(at, &project).map_err(anyhow::Error::msg)?;
            let mut labels = json!({"native":"main","herdr.seen":"0"});
            let command = if let Some(a) = agent {
                let cmd = a.argv()?;
                labels["native_agent"] = json!(a.agent);
                if let Some((_, session)) = a.resume {
                    labels["native_session"] = json!(session);
                    labels["native_lease"] = json!(cmd.last());
                } else {
                    labels["native_direct"] = json!("1");
                }
                Some(cmd)
            } else {
                None
            };
            let path = if let Some(base) = tree {
                let out = crate::spawn::command(desk::engine_path()?)
                    .current_dir(&path)
                    .arg("worktree")
                    .args(base)
                    .stdin(std::process::Stdio::null())
                    .output()?;
                anyhow::ensure!(
                    out.status.success(),
                    "{}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
                serde_json::from_slice(&out.stdout)?
            } else {
                path
            };
            let command = match (command, recipe.as_ref()) {
                (Some(command), None) => command,
                (None, Some(run @ Launch::Command { checkout, script })) => {
                    anyhow::ensure!(
                        !script.trim().is_empty()
                            && !script.chars().any(char::is_control)
                            && path == std::path::Path::new(&checkout.path)
                            && !checkout.locked,
                        "Invalid project command"
                    );
                    checkout.verify()?;
                    local_argv(run, &path)?
                }
                (None, None) => local_argv(&Launch::Shell, &path)?,
                _ => anyhow::bail!("Invalid terminal launch"),
            };
            let dir = path.to_string_lossy().into_owned();
            labels["native_project"] = json!(dir);
            let address = core.run(
                command,
                Some(dir.clone()),
                labels.clone(),
                None,
                Some((80, 24)),
                display,
            )?;
            let opened = feed::now();
            let activity = agents::activity(
                &json!({"address":address,"cwd":dir,"created_ms":opened,"labels":labels}),
            );
            let row = Console::new(address.clone(), dir, opened);
            anyhow::Ok((
                core,
                Started {
                    address,
                    folder: path,
                    from,
                    row,
                    activity,
                },
            ))
        });
        cx.spawn(async move |owner, cx| {
            let result = start.await;
            let _ = owner.update(cx, |p, cx| match result {
                Ok((core, started)) => {
                    let mut show = model.read(cx).desk.page == page;
                    if let Some((key, leaf, axis)) = split
                        && let Some(group) = p.groups.get_mut(&key)
                        && group.split(&leaf, &started.address, axis)
                    {
                        p.zoom = None;
                        show = false;
                    }
                    p.attach_main(core, started, &model, show, false, cx)
                }
                Err(e) => model.update(cx, |m, cx| m.failure(format!("{e:#}"), cx)),
            });
        })
        .detach();
    }

    fn attach_main(
        &mut self,
        core: Arc<Core>,
        started: Started,
        model: &Entity<Model>,
        show: bool,
        resume: bool,
        cx: &mut Context<Self>,
    ) {
        let Started {
            address,
            folder,
            from,
            row,
            activity,
        } = started;
        self.watch(core.clone(), cx);
        self.main_core = Some(core.clone());
        let view = cx
            .new(|cx| TerminalView::attach_with_mode(core, address.clone(), (80, 24), resume, cx));
        view.update(cx, |v, _| {
            v.cwd = Some(folder.clone());
            v.remote_urls_only = true;
            *v.link_handlers.borrow_mut() = links::handlers();
        });
        cx.subscribe(&view, |p, v, event, cx| {
            let key = v.read(cx).address.clone();
            match event {
                TerminalEvent::Ended => p.remove_main(&key, cx),
                TerminalEvent::Notice { title, body } => p.terminal_notice(title, body, cx),
                TerminalEvent::Link(click) => {
                    if let Some(target) = links::destination(&key, click) {
                        cx.emit(Open(target))
                    }
                }
                _ => {}
            }
        })
        .detach();
        let key = self.group_key(&address);
        self.groups
            .entry(key.clone())
            .or_insert_with(|| splits::Group::new(&address));
        if let Some(agent) = activity {
            self.agents.entry(address.clone()).or_insert(agent);
        }
        let lease = self
            .agents
            .get(&address)
            .and_then(desk::TerminalAgent::draft_id);
        self.main.insert(
            address,
            Pane {
                lease,
                program: None,
                folder,
                view,
            },
        );
        model.update(cx, |m, cx| {
            m.attach_console(row.on_page(&key), from, show, cx)
        });
        self.save_group(&key, cx);
        cx.notify();
    }

    fn remove_main(&mut self, address: &str, cx: &mut Context<Self>) {
        if let Some(ended) = self.returning.get_mut(address) {
            *ended = true;
            return;
        }
        if self.main.remove(address).is_none() {
            return;
        }
        self.agents.remove(address);
        self.reading.forget(address);
        self.forget_alerts(address, cx);
        let key = self.group_key(address);
        let key = key.as_str();
        if self
            .groups
            .get_mut(key)
            .is_some_and(|group| group.remove(address))
        {
            self.save_group(key, cx);
            return;
        }
        self.groups.remove(key);
        if self.zoom.as_deref() == Some(key) {
            self.zoom = None;
        }
        if let Some(model) = self.model.as_ref().and_then(gpui::WeakEntity::upgrade) {
            model.update(cx, |m, cx| m.console_ended(key, cx));
            cx.notify();
        }
    }

    fn back_to_chat(
        &mut self,
        model: &Entity<Model>,
        choice: desk::ReturnConsole,
        cx: &mut Context<Self>,
    ) {
        if !model.read(cx).can_return(&choice) {
            return;
        }
        let Some(core) = self.main_core.clone() else {
            return;
        };
        let Some(agent) = self
            .groups
            .get(&choice.key)
            .and_then(|g| self.group_agent(g))
        else {
            return;
        };
        let leaf = agent.probe.key.clone();
        if leaf.contains('/')
            || agent.probe.agent != choice.agent
            || self.returning.contains_key(&leaf)
        {
            return;
        }
        let Some(view) = self.main.get(&leaf).map(|p| p.view.clone()) else {
            return;
        };
        self.returning.insert(leaf.clone(), false);
        let page = model.read(cx).desk.page.clone();
        let model = model.clone();
        let killed = cx.background_executor().spawn(async move {
            let params = json!({"terminal":agent.probe.key});
            let current = core.call("terminal.get", params.clone())?;
            anyhow::ensure!(
                agents::can_close(&current, &agent),
                "{}",
                tr::TERMINAL_CHANGED.get()
            );
            core.call("terminal.kill", params)
        });
        cx.spawn(async move |owner, cx| {
            let result = killed.await;
            let _ = owner.update(cx, |p, cx| {
                let ended = p.returning.remove(&leaf).unwrap_or_default();
                if !p.main.get(&leaf).is_some_and(|pane| pane.view == view) {
                    return;
                }
                match result {
                    Ok(_) => {
                        let next = model.update(cx, |m, _| {
                            if m.desk.page == page {
                                m.take_return(&choice)
                            } else {
                                None
                            }
                        });
                        p.remove_main(&leaf, cx);
                        if let Some(next) = next {
                            model.update(cx, next);
                        }
                    }
                    Err(e) => {
                        if ended {
                            p.remove_main(&leaf, cx);
                        } else {
                            p.sync_group(&choice.key, cx);
                        }
                        model.update(cx, |m, cx| m.failure(e.to_string(), cx))
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn close_console(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(group) = self.groups.get(key) {
            for leaf in group.leaves() {
                self.close_pane(&leaf, cx)
            }
        }
    }

    pub(super) fn close_pane(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(pane) = self.main.get(key) else {
            return;
        };
        let Some(core) = self.main_core.clone() else {
            return;
        };
        let address = key.to_owned();
        let view = pane.view.clone();
        let end = cx
            .background_executor()
            .spawn(async move { core.call("terminal.kill", json!({"terminal":address})) });
        cx.spawn(async move |owner, cx| {
            let result = end.await;
            let _ = owner.update(cx, |p, cx| {
                let key = view.read(cx).address.clone();
                if !p.main.get(&key).is_some_and(|pane| pane.view == view) {
                    return;
                }
                match result {
                    Ok(_) => p.remove_main(&key, cx),
                    Err(e) => {
                        if let Some(model) = p.model.as_ref().and_then(gpui::WeakEntity::upgrade) {
                            model.update(cx, |m, cx| m.failure(e.to_string(), cx))
                        }
                    }
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_remembered_remote_shell_must_match_its_machine() {
        let mut expected = BTreeMap::from([
            ("shop/t1".into(), None),
            ("site/t1".into(), None),
            ("t1".into(), None),
        ]);
        let rows: Vec<_> = ["shop/t1","site/t1","t1","shop/t2"].into_iter().map(|id|
            json!({"address":id,"cwd":"/work/site","labels":{"native":"main","native_machine":"shop","native_project":"/work/site"},"state":"live"})
        ).collect();
        let shells = restored(&json!({"terminals":rows}), &mut expected);
        assert_eq!(shells.len(), 1);
        assert_eq!(shells[0].address, "shop/t1");
        assert_eq!(shells[0].folder, PathBuf::from("/work/site"));
        assert_eq!(expected.len(), 2);
    }

    #[test]
    fn only_remembered_local_main_shells_return() {
        let folder = if cfg!(windows) { r"C:\shop" } else { "/shop" };
        let mut expected = BTreeMap::new();
        let mut rows = vec![];
        for (key, native, state) in [
            ("a", "main", "live"),
            ("b", "terminal", "live"),
            ("c", "main", "ended"),
            ("server/d", "main", "live"),
            ("e", "main", "live"),
            ("f", "main", "live"),
        ] {
            let project = if key == "f" { "relative" } else { folder };
            rows.push(json!({"address":key,"labels":{"native":native,"native_project":project},"state":state}));
            if key != "e" {
                expected.insert(key.to_string(), Some("shop".to_string()));
            }
        }
        let shells = restored(&json!({"terminals":rows}), &mut expected);
        assert_eq!(shells.len(), 1);
        assert_eq!(shells[0].address, "a");
        assert_eq!(shells[0].folder, PathBuf::from(folder));
        assert_eq!(shells[0].from.as_deref(), Some("shop"));
        assert_eq!(expected.len(), 4);
    }
}
