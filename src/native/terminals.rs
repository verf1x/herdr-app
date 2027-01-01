//! A native side panel backed by Herdr Core and the same Ghostty view as the
//! main app. Hiding the panel does not close its terminals.
mod agents;
pub(super) mod alerts;
pub(super) mod center;
mod links;
mod live;
mod quote;
mod remote;
mod seen;
mod slots;
mod splits;
use crate::{
    hc::Core,
    terminal::{self, TerminalEvent, TerminalView},
};
use desk::{Guest, Launch, Model};
use feed::{lang::book as tr, look::Look};
use gpui::{Context, Entity, SharedString, Window, div, prelude::*, px};
pub(super) use links::Open;
use serde_json::json;
use std::{path::PathBuf, sync::Arc};

fn shell_keys(mac: bool) -> Vec<String> {
    let modifier = if mac { "ctrl" } else { "alt" };
    let mut keys: Vec<_> = (1..=9).map(|d| format!("{modifier}-{d}")).collect();
    if !mac {
        for letter in 'a'..='z' {
            keys.push(format!("ctrl-{letter}"));
            keys.push(format!("alt-{letter}"));
        }
    }
    keys
}

#[test]
fn shell_programs_keep_letters_and_the_other_digit_keys() {
    for mac in [true, false] {
        let keys = shell_keys(mac);
        for n in 1..=9 {
            assert_eq!(keys.contains(&format!("alt-{n}")), !mac);
            assert_eq!(keys.contains(&format!("ctrl-{n}")), mac);
            assert!(!keys.contains(&format!("cmd-{n}")));
        }
        for key in ["ctrl-l", "ctrl-q", "alt-b", "ctrl-w"] {
            assert_eq!(keys.contains(&key.to_owned()), !mac);
        }
        assert!(!keys.contains(&"ctrl-shift-i".to_owned()));
    }
}

/// Reuse the terminal section from Herdr. The desk owns the window keys.
pub(super) fn bind(
    keys: &serde_json::Value,
    shortcuts: &mut Vec<(String, String)>,
    cx: &mut gpui::App,
) {
    desk::remote::install(cx, remote::project::reader);
    desk::install_worktree_guard(cx, |tree| {
        let rows = Core::connect()?.call("terminal.list", json!({}))?;
        checkout_idle(tree, &rows)
    });
    // The local find field and the shell both own Escape. In particular it
    // must not stop a turn in the chat behind a terminal.
    cx.bind_keys([gpui::KeyBinding::new(
        "escape",
        gpui::NoAction,
        Some("Terminal"),
    )]);
    // Also cover user bindings. Terminal-specific actions below may explicitly
    // override this (e.g. Ctrl-V to paste an image).
    let context =
        std::rc::Rc::new(gpui::KeyBindingContextPredicate::parse("Terminal").expect("terminal"));
    let reserved = shell_keys(cfg!(target_os = "macos"));
    for key in &reserved {
        if let Ok(binding) = gpui::KeyBinding::load(
            key,
            Box::new(gpui::NoAction),
            Some(context.clone()),
            false,
            None,
            cx,
        ) {
            cx.bind_keys([binding]);
        }
    }
    let defaults: serde_json::Value =
        serde_json::from_str(crate::keys::DEFAULTS).expect("shipped keys");
    let mut panes = Vec::new();
    for (section, fallback) in [(&keys["global"], false), (&defaults["global"], true)] {
        for (key, value) in section.as_object().into_iter().flatten() {
            if desk::window_key(key)
                || reserved.contains(key)
                || (fallback && keys["global"].get(key).is_some())
            {
                continue;
            }
            if let Some(action) = value.as_str().filter(|a| {
                matches!(
                    *a,
                    "pane.split:right"
                        | "pane.split:down"
                        | "pane.close"
                        | "pane.zoom"
                        | "pane.go:left"
                        | "pane.go:right"
                        | "pane.go:up"
                        | "pane.go:down"
                )
            }) {
                panes.push((key, action));
            }
        }
    }
    for (key, action) in panes {
        let context =
            gpui::KeyBindingContextPredicate::parse("MainConsole > Terminal").expect("terminal");
        if let Ok(binding) = gpui::KeyBinding::load(
            key,
            Box::new(herdr_shell::action::ShellAction::new(action.to_owned())),
            Some(std::rc::Rc::new(context)),
            false,
            None,
            cx,
        ) {
            cx.bind_keys([binding]);
            shortcuts.push((action.to_owned(), key.clone()));
        }
    }
    let section = keys
        .get("terminal")
        .filter(|v| v.is_object())
        .unwrap_or(&defaults["terminal"]);
    for (key, value) in section.as_object().into_iter().flatten() {
        if !value.as_str().is_some_and(|s| {
            s.starts_with("terminal.") || s.starts_with("send:") || s == "terminal"
        }) {
            continue;
        }
        let text = json!({"terminal":{(key):value}}).to_string();
        match crate::keys::parse(&text, cx) {
            Ok(bindings) => {
                if !bindings.is_empty()
                    && let Some(action) = value.as_str()
                    && action != "terminal"
                {
                    // The text of a custom send binding can be private.
                    let id = if action.starts_with("send:") {
                        "terminal.send"
                    } else {
                        action
                    };
                    shortcuts.push((id.to_owned(), key.clone()));
                }
                cx.bind_keys(bindings);
            }
            Err(error) => eprintln!("terminal key {key}: {error}"),
        }
    }
}

pub(super) fn tab() -> Guest {
    Guest {
        id: "terminal".into(),
        name: String::new(),
        title: tr::TERMINAL.en.into(),
        icon: Some("terminal.svg".into()),
        width: 580.,
        props: json!({"tab":{"title":{"en":tr::TERMINAL.en,"ru":tr::TERMINAL.ru}}}),
    }
}

/// Even a hidden split or a shell opened from another window can still
/// own the checkout. A remote cwd is never a path on this machine.
fn checkout_idle(tree: &std::path::Path, list: &serde_json::Value) -> anyhow::Result<()> {
    let rows = list["terminals"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Missing list of terminals"))?;
    let canonical = tree.canonicalize().ok();
    let inside = |path: &str| {
        let guest = desk::wsl().and_then(|g| g.paths.windows(path));
        let path = std::path::Path::new(guest.as_deref().unwrap_or(path));
        path.starts_with(tree)
            || canonical.as_ref().is_some_and(|root| {
                path.is_absolute() && path.canonicalize().is_ok_and(|at| at.starts_with(root))
            })
    };
    for row in rows {
        if row["state"] != "live" {
            continue;
        }
        let address = row["address"]
            .as_str()
            .filter(|a| !a.is_empty())
            .ok_or_else(|| anyhow::anyhow!("Missing terminal address"))?;
        if address.contains('/') {
            continue;
        }
        let paths = [
            &row["cwd"],
            &row["foreground"]["cwd"],
            &row["labels"]["native_project"],
        ];
        anyhow::ensure!(
            !paths.iter().filter_map(|s| s.as_str()).any(inside),
            "{}",
            tr::CHECKOUT_IN_USE.get()
        );
    }
    Ok(())
}

fn folder(current: Option<PathBuf>, project: &str) -> Result<PathBuf, String> {
    let dir = current
        .or_else(|| (!project.is_empty()).then(|| PathBuf::from(project)))
        .or_else(|| match desk::wsl() {
            Some(guest) => guest.paths.windows(&guest.home).map(PathBuf::from),
            None => std::env::home_dir(),
        })
        .ok_or_else(|| tr::NO_HOME_FOLDER.get().to_owned())?;
    let valid = desk::wsl().is_none_or(|guest| {
        dir.to_str()
            .and_then(|path| guest.paths.from_windows(path))
            .is_some()
    });
    if valid && dir.is_absolute() && dir.is_dir() {
        Ok(dir)
    } else {
        Err(format!("{} – {}", tr::FOLDER_IS_GONE.get(), dir.display()))
    }
}

/// Only a CLI which opted into bracketed paste can receive a draft.
/// A shell or a disconnected terminal must never interpret it as input.
pub(crate) fn agent_draft(vt: &crate::vt::Vt, words: &str) -> Option<Vec<u8>> {
    if words.is_empty()
        || words
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return None;
    }
    let bytes = vt.paste_bytes(&words.replace("\r\n", "\n").replace('\r', "\n"));
    (bytes.starts_with(b"\x1b[200~") && bytes.ends_with(b"\x1b[201~")).then_some(bytes)
}

struct Session {
    lease: Option<String>,
    address: String,
    project: String,
    path: PathBuf,
    resumed: bool,
}

/// A chat can end only its own local CLI. The address, active tab and
/// selected folder may all have changed since the terminal was opened.
fn return_chat(core: &Core, lease: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!lease.is_empty(), "Missing terminal ID");
    let list = core.call("terminal.list", json!({}))?;
    let rows = list["terminals"].as_array().into_iter().flatten();
    let mut matching = rows.filter(|r| {
        r["state"] == "live"
            && matches!(r["labels"]["native"].as_str(), Some("terminal" | "main"))
            && r["labels"]["native_lease"] == lease
    });
    let address = matching
        .next()
        .and_then(|row| row["address"].as_str())
        .filter(|s| !s.is_empty() && !s.contains('/'));
    let Some(address) = address else {
        anyhow::bail!("{}", tr::TERMINAL_IS_NO_LONGER_HERE.get());
    };
    anyhow::ensure!(matching.next().is_none(), "Duplicate terminal ID");
    let params = json!({"terminal":address});
    let now = core.call("terminal.get", params.clone())?;
    anyhow::ensure!(
        now["state"] == "live"
            && now["address"] == address
            && matches!(now["labels"]["native"].as_str(), Some("terminal" | "main"))
            && now["labels"]["native_lease"] == lease,
        "The terminal changed"
    );
    core.call("terminal.kill", params)?;
    Ok(())
}

pub(super) fn finish(lease: String, model: Entity<Model>, cx: &mut gpui::App) {
    let target = lease.clone();
    let end = cx.background_executor().spawn(async move {
        let core = Core::connect()?;
        return_chat(&core, &target)
    });
    cx.spawn(async move |cx| {
        let result = end.await;
        let _ = model.update(cx, |m, cx| match result {
            Ok(())
                if m.desk
                    .open()
                    .is_some_and(|r| r.terminal.as_ref() == Some(&lease)) =>
            {
                cx.emit(desk::Happened::Field)
            }
            Err(error) => m.failure(error.to_string(), cx),
            _ => {}
        });
    })
    .detach();
}

fn existing(list: &serde_json::Value) -> Vec<Session> {
    let mut rows: Vec<_> = list["terminals"].as_array().into_iter().flatten().collect();
    rows.sort_by_key(|row| row["created_ms"].as_u64().unwrap_or_default());
    rows.into_iter()
        .filter_map(|row| {
            let labels = &row["labels"];
            if labels["native"] != "terminal" || row["state"] != "live" {
                return None;
            }
            let address = row["address"].as_str()?;
            if address.contains('/') {
                return None;
            }
            let project = labels["native_project"].as_str()?;
            Some(Session {
                lease: labels["native_lease"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                address: address.into(),
                project: project.into(),
                path: row["cwd"].as_str().unwrap_or(project).into(),
                resumed: true,
            })
        })
        .collect()
}

struct Pane {
    lease: Option<String>,
    program: Option<String>,
    folder: PathBuf,
    view: Entity<TerminalView>,
}

#[derive(Default)]
pub(super) struct Terminals {
    model: Option<gpui::WeakEntity<Model>>,
    watcher: Option<gpui::Task<()>>,
    discovering: Option<gpui::Task<()>>,
    /// Machines whose saved terminal pages could not yet be checked.
    waiting: std::collections::BTreeSet<String>,
    agents: std::collections::HashMap<String, desk::TerminalAgent>,
    reading: seen::Reading,
    alerts: alerts::Alerts,
    /// Addresses whose exit belongs to a switch to chat. True if Ended
    /// arrived before Core replied to the kill request.
    returning: std::collections::HashMap<String, bool>,
    main: std::collections::BTreeMap<String, Pane>,
    main_core: Option<Arc<Core>>,
    groups: splits::Groups,
    zoom: Option<String>,
    panes: Vec<Pane>,
    others: std::collections::BTreeMap<String, (Vec<Pane>, usize)>,
    selected: usize,
    tabs: gpui::ScrollHandle,
    shown: Option<gpui::EntityId>,
    quote: quote::Quote,
    cleanup: Arc<std::sync::atomic::AtomicUsize>,
    core: Option<Arc<Core>>,
    starting: bool,
    error: Option<String>,
    focus: bool,
    pub(super) project: String,
}

pub(super) struct Empty;
impl gpui::EventEmitter<Open> for Terminals {}
impl gpui::EventEmitter<Empty> for Terminals {}

fn windows_shell() -> bool {
    cfg!(windows) && crate::wsl::active().is_none()
}

fn login_shell(sh: String, windows: bool) -> Vec<String> {
    vec![sh, if windows { "-NoLogo" } else { "-l" }.into()]
}

fn local_argv(what: &Launch, directory: &std::path::Path) -> anyhow::Result<Vec<String>> {
    if let Launch::Upgrade(agent) = what {
        // The helper uses native argv even if the agent lives in WSL.
        // Its cwd is the private profile, never a project or a checkout.
        let engine = desk::engine_path()?;
        #[cfg(test)]
        let engine = if engine.parent().is_some_and(|p| p.ends_with("deps")) {
            engine
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join(engine.file_name().unwrap())
        } else {
            engine
        };
        anyhow::ensure!(engine.is_file(), "Missing herdr-native-engine");
        return Ok(vec![
            engine
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Invalid engine path"))?
                .into(),
            "agent-update".into(),
            directory
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Invalid home"))?
                .into(),
            agent.clone(),
            if feed::lang::is_russian() { "ru" } else { "en" }.into(),
        ]);
    }
    // Agent terminals use the Windows engine for their journal and lease.
    // It starts the CLI in the same Linux as the conversational agents.
    if let Some(guest) = desk::wsl()
        && !matches!(what, Launch::Agent(_))
    {
        // The upstream fallback for an unfamiliar shell exports the
        // launcher's PATH. A Linux command must keep its Linux search path.
        let shell = if matches!(
            what,
            Launch::Login(_) | Launch::Install(_) | Launch::Command { .. }
        ) && !matches!(
            guest.shell.rsplit('/').next(),
            Some("sh" | "bash" | "zsh" | "dash" | "ksh" | "fish")
        ) {
            "/bin/sh".into()
        } else {
            guest.shell.clone()
        };
        let command = argv(shell, what, false)?;
        return guest.interactive(
            directory
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Invalid WSL folder"))?,
            &command,
        );
    }
    argv(crate::window::shell(), what, windows_shell())
}

fn argv(sh: String, what: &Launch, windows: bool) -> anyhow::Result<Vec<String>> {
    let powershell = |sh, line| {
        vec![
            sh,
            "-NoLogo".into(),
            "-NoExit".into(),
            "-Command".into(),
            line,
        ]
    };
    Ok(match what {
        Launch::Upgrade(_) => anyhow::bail!("An agent update needs a private home"),
        Launch::Agent(agent) => return agent.argv(),
        Launch::Shell | Launch::In(_) => login_shell(sh, windows),
        Launch::Remote { .. } | Launch::Worktree { .. } => {
            anyhow::bail!("A new worktree needs a main terminal")
        }
        Launch::Login(cmd) if windows => powershell(sh, crate::programs::powershell_line(cmd)),
        Launch::Install(recipe) | Launch::Command { script: recipe, .. } if windows => {
            powershell(sh, recipe.clone())
        }
        Launch::Login(cmd) => crate::window::unix_agent_argv(sh, cmd.clone(), true),
        // An installer from the profile table or a user-confirmed recipe.
        // Project files, transcript text and session IDs are never scripts.
        Launch::Install(recipe) | Launch::Command { script: recipe, .. } => {
            crate::window::unix_agent_argv(
                sh,
                vec!["/bin/sh".into(), "-c".into(), recipe.clone()],
                true,
            )
        }
    })
}
fn remember(choices: &mut Vec<(String, String)>, project: &str, address: &str) {
    choices.retain(|(dir, _)| dir != project);
    choices.push((project.into(), address.into()));
    choices.drain(..choices.len().saturating_sub(50));
}

impl Terminals {
    pub(super) fn new(model: &Entity<Model>, cx: &mut Context<Self>) -> Self {
        Self::watch_draft(model, cx);
        Self {
            model: Some(model.downgrade()),
            ..Default::default()
        }
    }

    fn remember_selected(&self, cx: &mut Context<Self>) {
        let Some(model) = self.model.as_ref().and_then(gpui::WeakEntity::upgrade) else {
            return;
        };
        let Some(pane) = self.panes.get(self.selected) else {
            return;
        };
        let address = pane.view.read(cx).address.clone();
        model.update(cx, |model, cx| {
            remember(&mut model.desk.kept.terminals, &self.project, &address);
            model.save(cx);
        });
    }

    pub(super) fn open(
        &mut self,
        model: &Entity<Model>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.protect();
        self.follow(model.read(cx).panel_project().to_owned(), cx);
        if self.project.starts_with("hc://") {
            return;
        }
        if self.panes.is_empty() && !self.starting && self.error.is_none() {
            self.begin(&Launch::Shell, true, window, cx);
        } else {
            self.focus = true;
            cx.notify();
        }
    }

    pub(super) fn current(&self, cx: &gpui::App) -> Option<PathBuf> {
        let p = self.panes.get(self.selected)?;
        Some(
            p.view
                .read(cx)
                .cwd
                .clone()
                .unwrap_or_else(|| p.folder.clone()),
        )
    }

    pub(super) fn refresh_theme(&self, cx: &gpui::App) {
        for pane in self
            .panes
            .iter()
            .chain(self.others.values().flat_map(|(panes, _)| panes))
            .chain(self.main.values())
        {
            pane.view.read(cx).refresh_theme();
        }
    }

    /// A draft is only for the selected agent, never another split, a shell
    /// that took its place, or a terminal from a different owner.
    pub(super) fn paste_main(
        &self,
        key: &str,
        lease: &str,
        words: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(group) = self.groups.get(key) else {
            return false;
        };
        let Some(pane) = self.main.get(&group.active) else {
            return false;
        };
        if lease.is_empty()
            || pane.lease.as_deref() != Some(lease)
            || self
                .agents
                .get(&group.active)
                .and_then(desk::TerminalAgent::draft_id)
                .as_deref()
                != Some(lease)
            || self
                .main
                .values()
                .filter(|p| p.lease.as_deref() == Some(lease))
                .count()
                != 1
            || !pane.view.read(cx).paste_agent_draft(words)
        {
            return false;
        }
        pane.view.read(cx).focus_target(cx).focus(window, cx);
        true
    }

    pub(super) fn paste_draft(&mut self, lease: &str, words: &str, cx: &mut Context<Self>) -> bool {
        let mut matches = self
            .panes
            .iter()
            .enumerate()
            .filter(|(_, pane)| pane.lease.as_deref() == Some(lease));
        let Some((index, pane)) = matches.next() else {
            return false;
        };
        if lease.is_empty()
            || matches.next().is_some()
            || !pane.view.read(cx).paste_agent_draft(words)
        {
            return false;
        }
        self.selected = index;
        self.focus = true;
        self.remember_selected(cx);
        cx.notify();
        true
    }

    pub(super) fn refocus(&self, window: &mut Window, cx: &mut gpui::App) {
        if let Some(pane) = self.panes.get(self.selected) {
            pane.view.read(cx).focus_target(cx).focus(window, cx);
        }
    }

    pub(super) fn follow(&mut self, next: String, cx: &mut Context<Self>) {
        if next == self.project {
            return;
        }
        self.protect();
        let old = std::mem::replace(&mut self.project, next);
        if !self.panes.is_empty() {
            self.others
                .insert(old, (std::mem::take(&mut self.panes), self.selected));
        }
        (self.panes, self.selected) = self.others.remove(&self.project).unwrap_or_default();
        self.error = None;
        self.focus = false;
        cx.notify();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.begin(&Launch::Shell, false, window, cx);
    }

    pub(super) fn launch(&mut self, what: &Launch, window: &mut Window, cx: &mut Context<Self>) {
        self.begin(what, false, window, cx);
    }

    fn begin(&mut self, what: &Launch, reopen: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.starting || matches!(what, Launch::Command { .. }) {
            return;
        }
        if matches!(
            what,
            Launch::Install(_) | Launch::Login(_) | Launch::Upgrade(_) | Launch::Agent(_)
        ) && std::env::var_os("HERDR_NATIVE_PREVIEW").is_some()
        {
            self.error = Some(tr::DEMO_AGENT_LIMITATIONS.get().into());
            cx.notify();
            return;
        }
        let current = match what {
            Launch::Agent(a) if !a.folder.is_empty() => Some(a.folder.clone().into()),
            Launch::Upgrade(_) => match desk::AgentTerminal::private_home() {
                Ok(home) => Some(home),
                Err(_) => {
                    self.error = Some(tr::NO_HOME_FOLDER.get().to_owned());
                    cx.notify();
                    return;
                }
            },
            Launch::In(folder) => Some(folder.clone()),
            _ => None,
        };
        let path = match folder(current, &self.project) {
            Ok(path) => path,
            Err(words) => {
                self.error = Some(format!("{} – {words}", tr::COULDNT_OPEN_TERMINAL.get()));
                cx.notify();
                return;
            }
        };
        let core = self.core.clone();
        let display = terminal::initial_display(window);
        self.starting = true;
        self.error = None;
        cx.notify();
        let project = self.project.clone();
        let owner = project.clone();
        let mut labels = json!({"native":"terminal","native_project":project,"herdr.seen":"0"});
        let resumed = matches!(what,Launch::Agent(agent) if agent.resume.is_some());
        let command = local_argv(what, &path);
        let visible = self
            .panes
            .get(self.selected)
            .map(|p| p.view.read(cx).address.clone());
        let start = cx.background_executor().spawn(async move {
            let command = command?;
            let lease = command.last().filter(|_| resumed).cloned();
            if let Some(id) = &lease {
                labels["native_lease"] = json!(id);
            }
            let restore = core.is_none();
            let core = match core {
                Some(core) => core,
                None => Core::connect()?,
            };
            let list = core.call("terminal.list", json!({}))?;
            let mut sessions = existing(&list);
            let launch = !reopen || !sessions.iter().any(|session| session.project == owner);
            if launch {
                slots::make_room(&core, &list, &mut sessions, visible.as_deref())?;
            }
            if !restore {
                sessions.clear();
            }
            if launch {
                let address = core.run(
                    command,
                    Some(path.to_string_lossy().into_owned()),
                    labels,
                    None,
                    Some((80, 24)),
                    display,
                )?;
                sessions.push(Session {
                    lease,
                    address,
                    project: owner,
                    path,
                    resumed: false,
                });
            }
            anyhow::Ok((core, sessions))
        });
        cx.spawn(async move |panel, cx| {
            let result = start.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.starting = false;
                match result {
                    Ok((core, sessions)) => {
                        panel.watch(core.clone(), cx);
                        for session in sessions {
                            panel.attach(core.clone(), session, cx);
                        }
                    }
                    Err(error) if project == panel.project => {
                        panel.error = Some(format!("{error:#}"))
                    }
                    Err(error) => eprintln!("{error:#}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn attach(&mut self, core: Arc<Core>, session: Session, cx: &mut Context<Self>) {
        let Session {
            lease,
            address,
            path,
            project,
            resumed,
        } = session;
        self.core = Some(core.clone());
        let view =
            cx.new(|cx| TerminalView::attach_with_mode(core, address, (80, 24), resumed, cx));
        cx.subscribe(&view, |panel, view, event, cx| match event {
            TerminalEvent::Ended => panel.remove(&view, cx),
            TerminalEvent::SelectionChanged => panel.selection_changed(&view, cx),
            TerminalEvent::Notice { title, body } => panel.terminal_notice(title, body, cx),
            TerminalEvent::Link(click) => {
                if let Some(target) = links::destination(&view.read(cx).address, click) {
                    cx.emit(Open(target));
                }
            }
            _ => {}
        })
        .detach();
        view.update(cx, |v, _| {
            v.cwd = Some(path.clone());
            *v.link_handlers.borrow_mut() = links::handlers();
        });
        let pane = Pane {
            lease,
            folder: path,
            view,
            program: None,
        };
        let visible = project == self.project;
        let (panes, selected) = if visible {
            self.focus = true;
            (&mut self.panes, &mut self.selected)
        } else {
            let (panes, index) = self.others.entry(project.clone()).or_default();
            (panes, index)
        };
        // Core lists the oldest first. Keep the saved pane once seen, or
        // fall through to the newest when that address no longer exists.
        let saved = self
            .model
            .as_ref()
            .and_then(gpui::WeakEntity::upgrade)
            .and_then(|model| {
                model
                    .read(cx)
                    .desk
                    .kept
                    .terminals
                    .iter()
                    .find(|(dir, _)| dir == &project)
                    .map(|(_, addr)| addr.clone())
            });
        if !resumed
            || !panes
                .get(*selected)
                .is_some_and(|p| Some(&p.view.read(cx).address) == saved.as_ref())
        {
            *selected = panes.len();
        }
        panes.push(pane);
        if visible && !resumed {
            self.remember_selected(cx);
        }
    }

    fn remove(&mut self, view: &Entity<TerminalView>, cx: &mut Context<Self>) {
        let remove = |panes: &mut Vec<Pane>, selected: &mut usize| {
            let i = panes.iter().position(|p| p.view == *view)?;
            panes.remove(i);
            let active = i == *selected;
            if i < *selected || *selected == panes.len() {
                *selected = selected.saturating_sub(1);
            }
            Some(active)
        };
        if let Some(active) = remove(&mut self.panes, &mut self.selected) {
            if self.panes.is_empty() && !self.starting {
                cx.emit(Empty);
            }
            if active {
                self.remember_selected(cx);
            }
            self.focus = active;
            cx.notify();
        } else {
            self.others.retain(|_, (panes, index)| {
                remove(panes, index);
                !panes.is_empty()
            });
        }
    }

    fn protect(&self) {
        self.cleanup
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    pub(super) fn vacated(&self, folder: &str, visible: bool, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let panes = if self.project == folder {
            &self.panes
        } else if let Some((panes, _)) = self.others.get(folder) {
            panes
        } else {
            return;
        };
        let addresses = panes
            .iter()
            .enumerate()
            .filter(|(index, _)| !(visible && self.project == folder && self.selected == *index))
            .map(|(_, pane)| pane.view.read(cx).address.clone())
            .collect::<std::collections::HashSet<_>>();
        if addresses.is_empty() {
            return;
        }
        let generation = self.cleanup.clone();
        let ticket = generation.load(std::sync::atomic::Ordering::SeqCst);
        let folder = folder.to_string();
        cx.background_executor()
            .spawn(async move {
                slots::retire(&core, &folder, &addresses, || {
                    generation.load(std::sync::atomic::Ordering::SeqCst) == ticket
                });
            })
            .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        let Some(pane) = self.panes.get(self.selected) else {
            return;
        };
        let Some(core) = self.core.clone() else {
            return;
        };
        let view = pane.view.clone();
        let address = view.read(cx).address.clone();
        let end = cx
            .background_executor()
            .spawn(async move { core.call("terminal.kill", json!({"terminal":address})) });
        cx.spawn(async move |panel, cx| {
            let result = end.await;
            let _ = panel.update(cx, |p, cx| match result {
                Ok(_) => p.remove(&view, cx),
                Err(_) if !p.panes.iter().any(|pane| pane.view == view) => {}
                Err(e) => {
                    p.error = Some(e.to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Render for Terminals {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        if self.project.starts_with("hc://") {
            let hint = Model::terminal_hint();
            let words = if hint.is_empty() {
                tr::THREAD_IS_ON_ANOTHER_MACHINE.get().to_owned()
            } else {
                format!("{} {hint}", tr::REMOTE_TERMINAL_HINT.get())
            };
            return div()
                .debug_selector(|| "remote-terminal".into())
                .size_full()
                .p(px(12.))
                .bg(look.back)
                .text_size(px(13.))
                .text_color(look.muted)
                .child(words);
        }
        let mut counts = std::collections::HashMap::new();
        let tabs = self
            .panes
            .iter()
            .enumerate()
            .map(|(index, p)| {
                let cwd = p.view.read(cx).cwd.as_deref().unwrap_or(&p.folder);
                let name = p
                    .program
                    .as_deref()
                    .or_else(|| cwd.file_name()?.to_str())
                    .unwrap_or("/");
                let title = live::label(name, &mut counts);
                let busy = p.program.is_some();
                let color = if busy { look.good } else { look.dim };
                div()
                    .id(("terminal", index))
                    .role(gpui::Role::Tab)
                    .aria_label(title.clone())
                    .aria_description(cwd.to_string_lossy().into_owned())
                    .aria_selected(self.selected == index)
                    .debug_selector(move || format!("terminal-{index}"))
                    .flex_none()
                    .max_w(px(190.))
                    .tooltip(feed::says(cwd.to_string_lossy().into_owned()))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(self.selected == index, |d| {
                        d.bg(look.selected).text_color(look.text)
                    })
                    .hover(|s| s.bg(look.hover))
                    .child(feed::icons::icon("terminal", 13., color))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .debug_selector(move || format!("terminal-running-{index}-{busy}"))
                            .child(SharedString::from(title)),
                    )
                    .on_click(cx.listener(move |p, _, _, cx| {
                        p.protect();
                        p.selected = index;
                        p.remember_selected(cx);
                        p.focus = true;
                        cx.notify();
                    }))
            })
            .collect::<Vec<_>>();
        let add = feed::button("new-terminal".into(), "plus", tr::NEW_TERMINAL.get(), look)
            .debug_selector(|| "new-terminal".into())
            .on_click(cx.listener(|p, _, w, cx| p.start(w, cx)));
        let close = feed::button("end-terminal".into(), "x", tr::CLOSE_TERMINAL.get(), look)
            .debug_selector(|| "end-terminal".into())
            .on_click(cx.listener(|p, _, _, cx| p.close(cx)));
        let quote = self.quote_button(look, cx);
        let active = self.panes.get(self.selected);
        let selected = active.map(|pane| pane.view.entity_id());
        if self.shown != selected {
            self.shown = selected;
            self.tabs.scroll_to_item(self.selected);
        }
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .p(px(5.))
            .gap(px(4.))
            .child(
                div()
                    .id("terminal-tabs")
                    .track_scroll(&self.tabs)
                    .flex()
                    .min_w_0()
                    .gap(px(4.))
                    .overflow_x_scroll()
                    .children(tabs),
            )
            .children(quote)
            .child(add.flex_none())
            .when(self.starting, |d| {
                d.child(feed::icons::spinner(14., look.dim))
            })
            .when(active.is_some(), |d| d.child(close.flex_none()));
        if std::mem::take(&mut self.focus)
            && let Some(pane) = active
        {
            pane.view.read(cx).focus_target(cx).focus(window, cx);
        }

        div()
            .debug_selector(|| "native-terminals".into())
            .on_action(cx.listener(
                |panel, action: &herdr_shell::action::ShellAction, window, cx| {
                    let Some(pane) = panel.panes.get(panel.selected) else {
                        return cx.propagate();
                    };
                    let handled = center::command(pane.view.clone(), action.id(), window, cx);
                    if !handled {
                        cx.propagate();
                    }
                },
            ))
            .size_full()
            .flex()
            .flex_col()
            .bg(look.back)
            .text_size(px(13.))
            .text_color(look.muted)
            .child(bar)
            .when(
                active.is_none() && !self.starting && self.error.is_none(),
                |d| {
                    d.child(
                        div()
                            .id("open-shell")
                            .debug_selector(|| "open-shell".into())
                            .cursor_pointer()
                            .p(px(12.))
                            .hover(|s| s.bg(look.hover))
                            .child(format!("{} – {}", tr::OPEN_TERMINAL.get(), self.project))
                            .on_click(cx.listener(|p, _, w, cx| p.start(w, cx))),
                    )
                },
            )
            .children(self.error.as_ref().map(|e| {
                div()
                    .debug_selector(|| "terminal-error".into())
                    .p(px(10.))
                    .text_color(look.bad)
                    .child(e.clone())
            }))
            .children(active.map(|pane| {
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(crate::window::shown_terminal(&pane.view, cx))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn last_fifty_terminal_choices_survive_a_window_restart() {
        let mut kept = desk::Kept::default();
        for n in 0..51 {
            remember(&mut kept.terminals, &format!("/shop{n}"), "t1");
        }
        remember(&mut kept.terminals, "/shop1", "t2");
        let text = serde_json::to_string(&kept).unwrap();
        let kept: desk::Kept = serde_json::from_str(&text).unwrap();
        assert_eq!(kept.terminals.len(), 50);
        assert_eq!(kept.terminals.first().unwrap().0, "/shop2");
        assert_eq!(
            kept.terminals.last().unwrap(),
            &("/shop1".into(), "t2".into())
        );
    }

    #[gpui::test]
    #[ignore = "scripts/test-native-terminal provides a private Core"]
    fn only_the_restored_cli_gets_the_unsubmitted_draft(cx: &mut gpui::TestAppContext) {
        use std::{fs, time::Duration};
        let home = std::env::home_dir().unwrap().canonicalize().unwrap();
        assert!(
            home.starts_with("/private/tmp")
                || home.starts_with("/tmp")
                || home.starts_with(std::env::temp_dir().canonicalize().unwrap())
        );
        assert!(std::env::var("HC_SESSION").unwrap().starts_with("test-"));
        cx.executor().allow_parking();
        let root = home.join("paste");
        fs::create_dir(&root).unwrap();
        let core = Core::connect().unwrap();
        let mut own = vec![];
        for (file, lease) in [("plain", None), ("agent", Some("shop-cli"))] {
            // Both pseudo-terminals accept bracketed paste. Neither executes input.
            let script = format!("stty raw -echo; printf '\\033[?2004h'; exec cat > {file}");
            let mut labels = json!({"native":"terminal","native_project":root});
            if let Some(id) = lease {
                labels["native_lease"] = json!(id);
            }
            own.push(
                core.run(
                    vec!["/bin/sh".into(), "-c".into(), script],
                    Some(root.to_string_lossy().into_owned()),
                    labels,
                    None,
                    None,
                    json!({}),
                )
                .unwrap(),
            );
        }
        let sessions = existing(&core.call("terminal.list", json!({})).unwrap());
        cx.update(|cx| {
            gpui_base::init(cx);
            if std::env::var_os("NATIVE_DARK").is_some() {
                Look::dark()
            } else {
                Look::light()
            }
            .install(cx);
        });
        let window = cx.add_window(|_, cx| {
            let mut panel = Terminals {
                project: root.to_string_lossy().into_owned(),
                ..Default::default()
            };
            for session in sessions.into_iter().filter(|s| own.contains(&s.address)) {
                panel.attach(core.clone(), session, cx);
            }
            assert_eq!(panel.panes.len(), 2);
            panel.selected = panel.panes.iter().position(|p| p.lease.is_some()).unwrap();
            panel
        });
        let panel = window.root(cx).unwrap();
        let cx = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        let wait = |cx: &mut gpui::VisualTestContext| {
            std::thread::sleep(Duration::from_millis(25));
            cx.executor().advance_clock(Duration::from_millis(25));
            cx.run_until_parked();
        };
        let mut sent = false;
        for _ in 0..120 {
            wait(cx);
            sent = cx.update(|_, cx| {
                panel.update(cx, |p, cx| {
                    assert!(!p.paste_draft("stale", "wrong", cx));
                    let cli = p.panes.iter().position(|p| p.lease.is_some()).unwrap();
                    p.selected = 1 - cli;
                    let sent = p.paste_draft("shop-cli", "review\nshop", cx);
                    if sent {
                        assert_eq!(p.selected, cli);
                    }
                    p.selected = cli;
                    sent
                })
            });
            if sent {
                break;
            }
        }
        assert!(sent);
        for _ in 0..120 {
            wait(cx);
            if fs::read(root.join("agent")).is_ok_and(|v| !v.is_empty()) {
                break;
            }
        }
        assert_eq!(
            fs::read(root.join("agent")).unwrap(),
            b"\x1b[200~review\nshop\x1b[201~"
        );
        assert!(fs::read(root.join("plain")).unwrap().is_empty());
        for address in own {
            core.call("terminal.kill", json!({"terminal":address}))
                .unwrap();
        }
    }

    #[test]
    fn agent_drafts_require_bracketed_paste_and_never_press_enter() {
        let mut vt = crate::vt::Vt::new(80, 24);
        assert!(agent_draft(&vt, "shop\nsite").is_none());
        vt.write(b"\x1b[?2004h");
        assert_eq!(
            agent_draft(&vt, "shop\r\nsite").unwrap(),
            b"\x1b[200~shop\nsite\x1b[201~"
        );
        for text in ["", "a\x1b[201~\rb", "a\u{9b}201~", "\u{3}"] {
            assert!(agent_draft(&vt, text).is_none());
        }
        vt.write(b"\x1b[?2004l");
        assert!(agent_draft(&vt, "shop").is_none());
    }

    #[test]
    fn archive_guard_includes_hidden_local_shells_and_ignores_remote_names() {
        let tree = std::env::temp_dir().join("shop checkout");
        let child = tree.join("site");
        let idle = json!({"terminals":[
            {"state":"finished","address":"t1","cwd":tree},
            {"state":"live","address":"other/t2","cwd":child,"labels":{"native_project":tree}},
            {"state":"live","address":"t3","cwd":tree.with_file_name("shop checkout 2")}
        ]});
        assert!(checkout_idle(&tree, &idle).is_ok());
        assert!(checkout_idle(&tree, &json!({})).is_err());
        assert!(checkout_idle(&tree, &json!({"terminals":[{"state":"live"}]})).is_err());
        for mut row in [
            json!({"cwd":child}),
            json!({"foreground":{"cwd":child}}),
            json!({"labels":{"native_project":tree}}),
        ] {
            row["address"] = json!("t4");
            row["state"] = json!("live");
            assert!(checkout_idle(&tree, &json!({"terminals":[row]})).is_err());
        }
    }

    #[test]
    fn restore_only_live_local_side_terminals() {
        let labels =
            json!({"native":"terminal","native_project":"/shop","native_lease":"shop-cli"});
        let rows = json!({"terminals":[
            {"state":"live","address":"t1","cwd":"/shop/site","labels":labels},
            {"state":"finished","address":"t2","labels":labels},
            {"state":"live","address":"other/t3","labels":labels},
            {"state":"live","address":"t4","labels":{}}
        ]});
        let sessions = existing(&rows);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].address, "t1");
        assert_eq!(sessions[0].lease.as_deref(), Some("shop-cli"));
        assert_eq!(sessions[0].path, PathBuf::from("/shop/site"));
        assert!(sessions[0].resumed);
    }

    #[test]
    fn login_and_install_are_arguments_to_the_login_shell() {
        let login = argv(
            "/bin/zsh".into(),
            &Launch::Login(vec!["agent".into(), "auth".into(), "login".into()]),
            false,
        )
        .unwrap();
        assert_eq!(login[1], "-lic");
        assert!(login[2].contains("exec"));
        assert_eq!(login[4..], ["agent", "auth", "login"]);
        let install = argv(
            "/bin/sh".into(),
            &Launch::Install("install site".into()),
            false,
        )
        .unwrap();
        assert_eq!(install[4..], ["/bin/sh", "-c", "install site"]);
    }

    #[test]
    fn windows_shell_stays_open_after_login_and_keeps_each_word_literal() {
        let run = |what| argv("powershell.exe".into(), &what, true).unwrap();
        assert_eq!(run(Launch::Shell), ["powershell.exe", "-NoLogo"]);
        let cmd = vec![
            r"C:\Shop tools\agent.cmd".into(),
            "auth".into(),
            "shop '$x'".into(),
        ];
        let login = run(Launch::Login(cmd));
        assert_eq!(
            login[..4],
            ["powershell.exe", "-NoLogo", "-NoExit", "-Command"]
        );
        assert_eq!(
            login[4],
            r"& 'C:\Shop tools\agent.cmd' 'auth' 'shop ''$x'''"
        );
        let install = run(Launch::Install("npm install -g shop".into()));
        assert_eq!(install[..4], login[..4]);
        assert_eq!(install[4], "npm install -g shop");
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "supply HERDR_TEST_PWSH for a real PowerShell")]
    fn powershell_accepts_another_command_after_a_login_command() -> anyhow::Result<()> {
        use std::{
            env, fs,
            io::Write,
            path::PathBuf,
            process::Stdio,
            time::{Duration, Instant},
        };
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        #[cfg(windows)]
        let shell = PathBuf::from(env::var("SystemRoot")?)
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        #[cfg(not(windows))]
        let shell = PathBuf::from(env::var("HERDR_TEST_PWSH")?);
        let dir = env::temp_dir().join(format!("shop login {}", std::process::id()));
        fs::create_dir(&dir)?;
        let root = Scratch(dir);
        // A harmless stand-in for interactive login. Dollar signs and
        // quotes in the agent's arguments must reach it unchanged.
        let login = Launch::Login(vec!["Write-Output".into(), "shop '$x' and tea".into()]);
        let args = argv(shell.to_string_lossy().into(), &login, true)?;
        let mut child = crate::spawn::command(&args[0])
            .arg("-NoProfile")
            .args(&args[1..])
            .current_dir(&root.0)
            .env("HOME", &root.0)
            .env("USERPROFILE", &root.0)
            .env("APPDATA", &root.0)
            .env("LOCALAPPDATA", &root.0)
            .env("XDG_CACHE_HOME", &root.0)
            .env("POWERSHELL_TELEMETRY_OPTOUT", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        // Echoing the second command at the prompt is not enough. Only its
        // evaluation prints the joined words.
        let write = child
            .stdin
            .take()
            .unwrap()
            .write_all(b"Write-Output ('shop ' + 'ready')\r\nexit 0\r\n");
        // Only a hang may end this. PowerShell 5.1 on GitHub's Windows ARM64
        // spends 18–30 s of processor time on loading its first module.
        let until = Instant::now() + Duration::from_secs(120);
        while child.try_wait()?.is_none() {
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("PowerShell did not accept exit after the login command");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let output = child.wait_with_output()?;
        write?;
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{text}");
        let (_, prompt) = text
            .split_once("shop '$x' and tea")
            .expect("literal arguments");
        assert!(prompt.contains("shop ready"), "{text}");
        Ok(())
    }

    #[test]
    fn new_terminal_follows_the_visible_folder_and_refuses_a_missing_folder() {
        let dir = crate::test_tmp();
        let project = dir.to_str().unwrap();
        assert_eq!(folder(None, project).unwrap(), dir);
        assert_eq!(folder(Some(dir.clone()), "/missing-site").unwrap(), dir);
        assert_eq!(folder(None, "").unwrap(), std::env::home_dir().unwrap());
        let gone = dir.join("absent-shop");
        assert!(
            folder(None, gone.to_str().unwrap())
                .unwrap_err()
                .contains("absent-shop")
        );
    }

    #[gpui::test]
    fn terminal_buttons_open_select_and_close_only_the_chosen_shell(cx: &mut gpui::TestAppContext) {
        use gpui::{MouseButton, VisualTestContext};
        // The RPC double uses a real worker thread.
        cx.executor().allow_parking();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut channel = 0;
        let core = crate::hc::with_test_rpc(move |request| {
            let method = request["method"].as_str().unwrap_or("");
            if method == "terminal.run" || method == "terminal.kill" {
                tx.send(request.clone()).unwrap();
            }
            Some(Ok(match method {
                "terminal.run" => {
                    channel += 1;
                    json!({"address":format!("shop{channel}")})
                }
                "terminal.attach" => json!({"channel":channel}),
                _ => json!({}),
            }))
        });
        cx.update(|cx| {
            gpui_base::init(cx);
            if std::env::var_os("NATIVE_DARK").is_some() {
                Look::dark()
            } else {
                Look::light()
            }
            .install(cx);
        });
        let window = cx.add_window(|_, _| Terminals {
            core: Some(core),
            project: crate::test_tmp().to_string_lossy().into_owned(),
            ..Default::default()
        });
        let panel = window.root(cx).unwrap();
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let click = |name: &'static str, cx: &mut VisualTestContext| {
            let at = cx.debug_bounds(name).expect(name).center();
            cx.simulate_mouse_down(at, MouseButton::Left, Default::default());
            cx.simulate_mouse_up(at, MouseButton::Left, Default::default());
            cx.run_until_parked();
        };
        let local = panel.read_with(cx, |p, _| p.project.clone());
        panel.update(cx, |p, cx| p.follow("hc://shop".into(), cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("remote-terminal").is_some());
        assert!(cx.debug_bounds("new-terminal").is_none());
        assert!(rx.try_recv().is_err());
        panel.update(cx, |p, cx| p.follow(local, cx));
        cx.run_until_parked();
        for count in 1..=2 {
            click("new-terminal", cx);
            let request = rx.try_recv().unwrap();
            assert_eq!(
                request["params"]["cwd"],
                crate::test_tmp().to_str().unwrap()
            );
            assert_eq!(request["params"]["argv"][0], crate::window::shell());
            assert_eq!(panel.read_with(cx, |p, _| p.panes.len()), count);
        }
        click("terminal-0", cx);
        panel.update(cx, |p, cx| p.follow("/site".into(), cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("end-terminal").is_none());
        assert!(cx.debug_bounds("open-shell").is_some());
        assert!(rx.try_recv().is_err());
        let gone = crate::test_tmp().join("missing-shop");
        panel.update(cx, |p, cx| {
            p.follow(gone.to_string_lossy().into_owned(), cx)
        });
        cx.run_until_parked();
        click("open-shell", cx);
        assert!(cx.debug_bounds("terminal-error").is_some());
        assert!(panel.read_with(cx, |p, _| {
            p.error
                .as_deref()
                .is_some_and(|s| s.contains("missing-shop"))
        }));
        assert!(rx.try_recv().is_err());
        panel.update(cx, |p, cx| {
            p.follow(crate::test_tmp().to_string_lossy().into_owned(), cx)
        });
        cx.run_until_parked();
        click("end-terminal", cx);
        let killed = rx.try_recv().unwrap();
        assert_eq!(killed["method"], "terminal.kill");
        assert_eq!(killed["params"]["terminal"], "shop1");
        panel.read_with(cx, |p, cx| {
            assert_eq!(p.panes.len(), 1);
            assert_eq!(p.panes[p.selected].view.read(cx).address, "shop2");
        });
    }
}
