//! The native window owns the tab bar. An installed mod owns its view.
use crate::{Draft, Model, Shell, Tab, model::Happened};

use gpui::{AnyView, App, Context, Window};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq)]
pub struct Guest {
    pub id: String,
    pub name: String,
    pub title: String,
    pub icon: Option<String>,
    pub width: f32,
    pub props: Value,
}

impl Guest {
    pub fn label(&self) -> String {
        let locale = if feed::lang::is_russian() { "ru" } else { "en" };
        self.label_in(locale).to_owned()
    }

    pub(crate) fn label_in(&self, locale: &str) -> &str {
        self.props["tab"]["title"][locale]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.title)
    }
}

fn name(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

pub fn guests(layout: &Value) -> Vec<Guest> {
    fn body(v: &Value) -> Option<&Vec<Value>> {
        let children = v.get("children")?.as_array()?;
        if v["id"] == "panel-body" {
            Some(children)
        } else {
            children.iter().find_map(body)
        }
    }
    let mut ids = BTreeSet::new();
    body(layout)
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let id = v["id"].as_str()?;
            let content = &v["content"];
            let module = content["mod"].as_str()?;
            let props = &content["props"];
            let tab = &props["tab"];
            if v["type"] != "block"
                || !name(id)
                || !name(module)
                || !tab.is_object()
                || matches!(id, "files" | "changes" | "terminal")
            {
                return None;
            }
            let title = &tab["title"];
            let locale = if feed::lang::is_russian() { "ru" } else { "en" };
            let title = title[locale]
                .as_str()
                .or_else(|| title["en"].as_str())
                .or_else(|| title.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(id);
            let icon = tab["icon"].as_str().filter(|s| {
                s.starts_with(&format!("mods/{module}/"))
                    && !s.contains("..")
                    && !s.contains('\\')
                    && s.ends_with(".svg")
            });
            let width = tab["width"].as_f64().unwrap_or(420.).clamp(300., 1600.) as f32;
            ids.insert(id).then(|| Guest {
                id: id.into(),
                name: module.into(),
                title: title.into(),
                icon: icon.map(String::from),
                props: props.clone(),
                width,
            })
        })
        .collect()
}

pub type Mount = Box<dyn FnMut(&Guest, &mut Window, &mut App) -> Result<AnyView, String>>;
/// Active shortcuts contributed by the terminal and installed panels.
#[derive(Default)]
pub struct PanelKeys {
    pub tabs: Vec<(String, String)>,
    pub commands: Vec<(String, String)>,
}

#[derive(Default)]
pub(crate) struct Tabs {
    pub commands: Vec<(String, Vec<String>)>,
    pub guests: Vec<Guest>,
    pub shortcuts: std::collections::BTreeMap<String, Vec<String>>,
    pub mount: Option<Mount>,
    pub shown: Option<(usize, Result<AnyView, String>)>,
}

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace=desk,no_json)]
pub struct Visit(pub String);

#[derive(Debug, Clone, PartialEq)]
pub enum Launch {
    Shell,
    Agent(Box<AgentTerminal>),
    In(std::path::PathBuf),
    /// A named Core machine supplies both its own shell and its home.
    Remote {
        machine: String,
        folder: Option<String>,
    },
    Worktree {
        folder: std::path::PathBuf,
        base: Option<String>,
    },
    /// Only after reviewing both the literal script and its target.
    Command {
        checkout: Box<client::place::worktree::Checkout>,
        script: String,
    },
    /// A fixed engine operation for one built-in agent ID.
    Upgrade(String),
    Login(Vec<String>),
    Install(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentTerminal {
    pub agent: String,
    pub settings: talk::Settings,
    pub folder: String,
    pub resume: Option<(String, String)>,
    /// A separate checkout, optionally based on a specific branch.
    pub tree: Option<Option<String>>,
}

/// Only identity, folder and order are used by the shared list layout.
pub struct Console(pub(crate) talk::wire::Row);
impl Console {
    /// A page keeps its row even if its first shell has exited.
    pub fn on_page(mut self, key: &str) -> Self {
        self.0.chat = key.to_owned();
        self
    }

    /// Remote rows have no local folder or checkout. Their cwd is for
    /// display and for starting another shell on that same machine.
    pub fn remote(key: String, folder: String, opened: u64) -> Option<Self> {
        let (machine, leaf) = key.split_once('/')?;
        if machine.is_empty() || leaf.is_empty() || leaf.contains('/') {
            return None;
        }
        Some(Self(talk::wire::Row {
            project: format!("hc://{machine}"),
            chat: key,
            line: folder,
            opened,
            updated: opened,
            ..Default::default()
        }))
    }

    pub fn new(key: String, folder: String, opened: u64) -> Self {
        #[cfg(windows)]
        let folder = client::place::wire(std::path::Path::new(&folder));
        let place = client::place::locate(&folder);
        Self(talk::wire::Row {
            chat: key,
            branch: place.branch(),
            project: place.project,
            line: folder.clone(),
            checkout: place.checkout,
            folder,
            opened,
            updated: opened,
            ..Default::default()
        })
    }
}
impl AgentTerminal {
    pub fn private_home() -> anyhow::Result<std::path::PathBuf> {
        Ok(client::Home::find()?.path().to_owned())
    }
    pub fn argv(&self) -> anyhow::Result<Vec<String>> {
        let home = client::Home::find()?;
        let engine = crate::engine_path()?;
        anyhow::ensure!(engine.is_file(), "Missing herdr-native-engine");
        let mut words = vec![
            engine.to_string_lossy().into_owned(),
            "terminal".into(),
            home.path().to_string_lossy().into_owned(),
            self.agent.clone(),
            serde_json::to_string(&self.settings)?,
        ];
        if let Some((chat, session)) = &self.resume {
            words.extend([
                "resume".into(),
                chat.clone(),
                session.clone(),
                uuid::Uuid::new_v4().to_string(),
            ]);
        } else if let Some(branch) = &self.tree {
            words.push("tree".into());
            words.extend(branch.clone());
        }
        Ok(words)
    }
}

impl Shell {
    pub fn guest_visible(&self, id: &str, cx: &App) -> bool {
        self.model.read(cx).desk.kept.panel.tab == Some(Tab::Guest)
            && self
                .tabs
                .shown
                .as_ref()
                .is_some_and(|(i, _)| self.tabs.guests[*i].id == id)
    }
    pub fn install_guests(&mut self, guests: Vec<Guest>, mount: Mount, cx: &mut Context<Self>) {
        self.model.update(cx, |m, cx| {
            m.terminal = guests.iter().any(|g| g.id == "terminal");
            cx.notify();
        });
        self.tabs = Tabs {
            guests,
            shortcuts: Default::default(),
            commands: Vec::new(),
            mount: Some(mount),
            shown: None,
        };
        cx.notify();
    }

    pub fn turn_guest_off(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).desk.kept.panel.tab == Some(Tab::Guest) {
            self.turn_panel(Tab::Guest, window, cx);
            self.tabs.shown = None;
            cx.notify();
        }
    }

    pub fn guest_key(&mut self, id: &str, key: &str) {
        self.tabs
            .shortcuts
            .entry(id.into())
            .or_default()
            .push(crate::keys::plain(key));
    }

    pub fn visit(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.guests.iter().position(|g| g.id == id) else {
            return;
        };
        if self.model.read(cx).desk.kept.panel.tab != Some(Tab::Guest)
            || self.tabs.shown.as_ref().is_none_or(|(i, _)| *i != index)
        {
            let Some(mount) = &mut self.tabs.mount else {
                return;
            };
            let view = mount(&self.tabs.guests[index], window, cx);
            self.tabs.shown = Some((index, view));
            self.model.update(cx, |m, cx| {
                m.terminal_directory = None;
                m.show_panel(Tab::Guest, cx)
            });
        } else {
            self.turn_guest_off(window, cx);
        }
        cx.notify();
    }
}

#[derive(Deserialize)]
struct Message {
    what: String,
    row: Value,
    at: u64,
}

impl Model {
    pub fn remote_machine(&self) -> Option<&str> {
        self.desk.console()?.project.strip_prefix("hc://")
    }

    pub fn panel_project(&self) -> &str {
        match self.desk.console() {
            Some(r) if self.remote_machine().is_some() => &r.project,
            Some(r) => &r.line,
            None => self
                .desk
                .open()
                .map_or(&self.desk.kept.folder, |r| &r.folder),
        }
    }

    pub fn terminal_hint() -> String {
        crate::keys::hint("terminal")
    }

    pub fn connected_machines(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        if self.machines != names {
            self.machines = names;
            if self
                .menu
                .as_ref()
                .is_some_and(|m| m.of == "terminal-folders")
            {
                crate::menu::refresh(self, false, cx);
                cx.notify();
            }
        }
    }

    pub(crate) fn new_shell(&self) -> Launch {
        let folder = self.terminal_folder();
        if let Some(machine) = self.remote_machine() {
            Launch::Remote {
                machine: machine.into(),
                folder: (!folder.is_empty()).then(|| folder.into()),
            }
        } else if folder.is_empty() {
            Launch::Shell
        } else {
            Launch::In(folder.into())
        }
    }

    pub(crate) fn terminal_folder(&self) -> &str {
        if let Some(shell) = self.desk.console() {
            return &shell.line;
        }
        if self.desk.kept.panel.tab == Some(Tab::Guest)
            && let Some(path) = self
                .terminal_directory
                .as_deref()
                .and_then(std::path::Path::to_str)
        {
            return path;
        }
        self.desk
            .open()
            .map_or(&self.desk.kept.folder, |row| &row.folder)
    }

    pub fn on_screen(&self) -> Value {
        if self.remote_machine().is_some() {
            return json!({"away":true});
        }
        let dir = |path: &str| (!path.is_empty()).then(|| path.to_owned());
        if let Some(console) = self.desk.console() {
            let here = self.focused_agent(&console.chat);
            return json!({"cwd":dir(&console.line),"agent":here.map(|a|a.0),"chat":false,"pane":here.map(|a|a.1)});
        }
        match self.desk.open() {
            Some(r) => json!({"cwd":dir(&r.folder),"agent":r.agent,"chat":true,"pane":null}),
            None => {
                json!({"cwd":dir(&self.desk.kept.folder),"agent":self.desk.agent_here().map(|a|&a.agent),"chat":true,"pane":null})
            }
        }
    }

    pub fn copy_for_terminal(&mut self, words: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(words));
        self.say(
            feed::lang::book::NO_AGENT_READY_FOR_PASTE_TEXT.get().into(),
            cx,
        );
    }

    pub(crate) fn paste_agent(
        &mut self,
        lease: String,
        words: String,
        notes: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if self.terminal && !lease.is_empty() {
            cx.emit(Happened::PasteAgent {
                lease,
                words,
                notes,
            });
        } else {
            self.copy_for_terminal(words, cx);
        }
    }

    /// The timestamp belongs to the sender. Refreshing a view must not insert text twice.
    pub fn from_guest(&mut self, message: Value, last: &mut u64, cx: &mut Context<Self>) {
        let Ok(Message { what, row, at }) = serde_json::from_value(message) else {
            return;
        };
        let now = feed::now();
        // Writers can increment the millisecond to break ties. A corrupt
        // future stamp must not disable later requests for this window.
        if at <= *last || at.saturating_sub(now) > 5_000 {
            return;
        }
        *last = at;
        let age = now.saturating_sub(at);
        if age > 5_000 || (what == "words" && age > 3_000) {
            return;
        }
        match what.as_str() {
            "agent" if !row["ask"].is_null() => cx.emit(Happened::Give(row)),
            "words" => {
                if let Some(text) = row["text"].as_str().filter(|s| !s.is_empty()) {
                    if let Some(lease) = self.desk.shown_row().and_then(|r| r.terminal.clone()) {
                        return self.paste_agent(lease, text.into(), vec![], cx);
                    }
                    if self.desk.page.terminal().is_some()
                        || self.desk.page.chat().is_some_and(talk::snapshot::is_view)
                        || self.desk.agent_here().is_none()
                    {
                        return self.copy_for_terminal(text.into(), cx);
                    }
                    let add = Draft {
                        text: text.into(),
                        files: vec![],
                    };
                    if row["first"] == true {
                        cx.emit(Happened::Words(add));
                    } else {
                        cx.emit(Happened::Append(add));
                    }
                }
            }
            "file" if !self.desk.kept.ignore_panel_files => {
                if let Some(path) = row["path"].as_str().filter(|s| !s.is_empty()) {
                    self.open_file(path, None, None, cx);
                }
            }
            "thread" => {
                if let Some(id) = row["id"].as_str().filter(|s| !s.is_empty()) {
                    self.visit_thread(id, cx);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_installed_panel_blocks_get_one_button() {
        let notes = json!({"id":"notes","type":"block","content":{"mod":"notes","props":{"option":7,"tab":{"title":{"en":"Notes"},"icon":"mods/notes/book.svg"}}}});
        let mut bad = notes.clone();
        bad["content"]["mod"] = json!("../other");
        let layout = json!({"children":[notes,{"id":"panel-body","children":[bad,notes,notes,{"type":"block","content":{"mod":"extra"}}]}]});
        let all = guests(&layout);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].props["option"], 7);
        assert_eq!(all[0].width, 420.);
        assert_eq!(all[0].title, "Notes");
        assert_eq!(all[0].icon.as_deref(), Some("mods/notes/book.svg"));
    }
}
