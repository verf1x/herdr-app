//! Commands between threads. A single engine turn resolves the target, checks
//! the relationship and changes it. Replies wait for the journal commit.
mod delegated;
use super::{Engine, brief, history};
use crate::{chat::Chat, kit::output::Output, past, programs};
use agents::Agent;
use anyhow::{Context, Result, bail, ensure};
use std::path::Path;
use std::time::{Duration, Instant};
use talk::kit::{Kit, Mode, Pick, StartThread, Through};
use talk::wire::{News, Request, Row, Turn};
use talk::{Ended, Message, Settings, Status, base, clip};

fn id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].into()
}

fn state(row: &Row) -> &'static str {
    match row.status {
        Status::Working => "working",
        Status::Blocked => "asks the user",
        Status::Idle => match row.ended {
            Ended::Done => "done",
            Ended::No => "new",
            Ended::Stopped => "stopped",
            Ended::Broken => "broke off",
        },
    }
}

fn describe(row: &Row) -> String {
    format!(
        "{}  {}  {}  {}  {:?}",
        row.chat,
        row.agent,
        state(row),
        base(&row.project),
        row.title.words().unwrap_or_default()
    )
}

fn wrap(row: &Row, kind: &str, text: &str, note: &str) -> String {
    envelope(row, kind, text, note, None)
}

fn envelope(row: &Row, kind: &str, text: &str, note: &str, next: Option<&str>) -> String {
    let clean = |s: &str| s.replace('"', "'").replace(['<', '>', '\n', '\r'], " ");
    let title = clean(row.title.words().unwrap_or_default());
    let project = clean(base(&row.project));
    let summary = next
        .map(|s| format!(" next=\"{}\"", clean(&clip(s.trim(), 160))))
        .unwrap_or_default();
    let end = match (kind, row.ended) {
        ("report", Ended::Broken) => " end=\"error\"",
        ("report", _) => " end=\"ok\"",
        _ => "",
    };
    format!(
        "<thread kind=\"{kind}\" id=\"{}\" agent=\"{}\" title=\"{title}\" project=\"{project}\"{end}{summary}>\n{}\n<note>{note}</note>\n</thread>",
        clean(&row.chat),
        clean(&row.agent),
        text.trim()
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProjectUse {
    Start,
    Add,
    Remove,
}

pub(super) fn project_for_start(name: &str, cwd: &str, known: &[String]) -> Result<String> {
    resolve(name, cwd, known, ProjectUse::Start)
}

fn resolve(name: &str, cwd: &str, known: &[String], action: ProjectUse) -> Result<String> {
    ensure!(!name.trim().is_empty(), "Name a project");
    let translated;
    let name = if let Some(guest) = client::wsl::current()
        && name.starts_with('/')
        && !name.starts_with("//")
    {
        translated = guest
            .paths
            .windows(name)
            .context("Not a WSL project path")?;
        translated.as_str()
    } else {
        name
    };
    #[cfg(windows)]
    let name = client::place::wire(Path::new(name));
    #[cfg(windows)]
    let name = name.as_str();
    let path = if name == "~" || name.starts_with("~/") {
        crate::wsl::agent_home()
            .context("No home folder")?
            .join(name[1..].trim_start_matches('/'))
    } else {
        Path::new(cwd).join(name)
    };
    crate::wsl::folder(&client::place::wire(&path))?;
    if name.contains('/')
        || matches!(name, "." | ".." | "~")
        || action == ProjectUse::Add && path.exists()
    {
        // A project may have moved. Match its recorded path before touching
        // the disk, treating "./shop/" and "shop" as the same path.
        if action == ProjectUse::Remove
            && let Some(recorded) = known.iter().find(|p| Path::new(p) == path)
        {
            return Ok(recorded.clone());
        }
        match path.metadata() {
            Ok(info) => ensure!(
                info.is_dir(),
                "{} is a file. A project is a folder",
                path.display()
            ),
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && super::folders::local(&client::place::wire(&path)) =>
            {
                bail!("There is no folder {}", path.display())
            }
            Err(e) => bail!("Cannot open the folder {}: {e}", path.display()),
        }
        return Ok(client::place::wire(&path.canonicalize()?));
    }
    let lower = name.to_lowercase();
    let names = known
        .iter()
        .filter(|p| {
            base(p).to_lowercase() == lower
                && (action == ProjectUse::Remove || Path::new(p).is_dir())
        })
        .cloned()
        .collect::<Vec<_>>();
    match names.as_slice() {
        [path] => Ok(path.clone()),
        [] => bail!(
            "Unknown project {name}. Known projects: {}",
            known.iter().map(|p| base(p)).collect::<Vec<_>>().join(", ")
        ),
        _ => bail!(
            "Several projects are called {name}. Give a path: {}",
            names.join(", ")
        ),
    }
}

/// Only the window can supply these. An agent's kit new command cannot
/// turn a child into an independent source or select a paid speed.
#[derive(Default)]
pub(super) struct Selection {
    pick: Option<Box<Pick>>,
    next: Option<String>,
}

impl Selection {
    fn through(&self) -> Option<&Through> {
        self.pick.as_ref()?.through.as_ref()
    }
}

pub(super) struct Pending {
    chat: String,
    folder: String,
    turn: u64,
    created: talk::Time,
    copy: bool,
    new: StartThread,
    selection: Selection,
}

impl Engine {
    /// The window can have survived the loss of a journal record. A
    /// deliberate close or an unreadable record is not a request to reopen.
    pub(super) fn recover(
        &mut self,
        client: u64,
        past: &talk::Past,
    ) -> Result<Option<talk::wire::Refusal>> {
        use talk::wire::Refusal;
        let Some(old) = &past.chat else {
            return Ok(Some(Refusal::NoChat));
        };
        if old.is_empty()
            || talk::snapshot::is_view(old)
            || past.session.is_empty()
            || self.journal.contains(old)?
            || self.chats.contains_key(old)
            || self.closed.contains_key(old)
        {
            return Ok(Some(Refusal::NoChat));
        }
        let chat = if let Some(known) = self.chat_of(&past.agent, &past.session) {
            let Some(current) = self.chats.get(&known).filter(|c| c.visible()) else {
                return Ok(Some(Refusal::NoChat));
            };
            // Another window won this race. Tell the matching row before
            // redirecting, even if its first broadcast has not been flushed.
            let row = current.row();
            if row.copy
                || row.terminal.is_some()
                || row.agent != past.agent
                || row.session.as_deref() != Some(&past.session)
            {
                return Ok(Some(Refusal::NoChat));
            }
            self.tell_rows(Some(client), vec![row], vec![]);
            known
        } else {
            let new = id();
            let open = Request::Open {
                chat: new.clone(),
                agent: past.agent.clone(),
                session: past.session.clone(),
                folder: past.folder.clone(),
                title: past.title.clone(),
                terminal_opened: (past.created != 0).then_some(past.created),
            };
            if let Some(why) = self.asked(client, open)? {
                return Ok(Some(why));
            }
            self.save()?;
            new
        };
        self.clients.tell(
            client,
            &News::Is {
                asked: old.clone(),
                chat,
            },
        );
        Ok(None)
    }

    pub(super) fn close_children(&mut self, client: u64, parent: &str) -> Result<()> {
        let children = self
            .chats
            .iter()
            .filter(|(_, c)| c.kept.family.parent.as_deref() == Some(parent))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for chat in children {
            if !self.fill(&chat)? {
                continue;
            }
            let child = self.chats.get_mut(&chat).unwrap();
            let head = child.kept.talk.head();
            if child.kept.family.starting || !child.can_close() || !head.queue.is_empty() {
                child.family().parent = None;
                child.family().owes = false;
                self.touched.insert(chat);
            } else {
                child.family().closed_with = Some(parent.into());
                self.asked(client, Request::Close { chat })?;
            }
        }
        Ok(())
    }

    pub(super) fn projects_for_kit(&self) -> Vec<String> {
        let mut result = vec![];
        let p = &self.projects;
        for path in p
            .pinned
            .iter()
            .chain(&p.added)
            .chain(p.used.iter().map(|t| &t.0))
        {
            if !p.hidden.contains(path) && !result.contains(path) {
                result.push(path.clone());
            }
        }
        result
    }

    pub(super) fn target(&self, key: &str) -> Result<Option<String>> {
        ensure!(!key.is_empty(), "Missing thread ID");
        if self.chats.get(key).is_some_and(Chat::visible) || self.closed.contains_key(key) {
            return Ok(Some(key.into()));
        }
        let (agent, sid) = key
            .split_once(':')
            .map_or((None, key), |(a, s)| (Some(a), s));
        ensure!(!sid.is_empty(), "Missing session ID");
        let matches = |a: &str, session: &str, previous: &[String], parts: &[(String, String)]| {
            let named = |id: &str| agent.is_none_or(|want| want == id);
            if sid == session && named(a) {
                return true;
            }
            if parts.iter().any(|(_, s)| s == sid) {
                return parts.iter().any(|(id, s)| s == sid && named(id));
            }
            named(a) && previous.iter().any(|old| old == sid)
        };
        let open = self.chats.iter().filter(|(_, c)| {
            c.visible()
                && matches(
                    &c.kept.agent,
                    c.kept.talk.session.as_deref().unwrap_or_default(),
                    &c.kept.talk.previous,
                    &c.prior_parts(),
                )
        });
        let closed = self
            .closed
            .iter()
            .filter(|(_, c)| matches(&c.past.agent, &c.past.session, &c.previous, &c.parts));
        let mut ids = open.map(|(id, _)| id).chain(closed.map(|(id, _)| id));
        let first = ids.next().cloned();
        ensure!(
            ids.next().is_none(),
            "Several threads share this session. Use the thread ID"
        );
        Ok(first)
    }

    pub(super) fn kit(
        &mut self,
        client: u64,
        caller: Option<String>,
        folder: String,
        command: Kit,
    ) {
        let response = self.execute(client, caller, folder, command);
        self.print_result(client, response);
    }

    pub(super) fn print_result(&mut self, client: u64, response: Result<Option<String>>) {
        if let Some(result) = response.transpose() {
            self.replies.push((
                client,
                News::Printed {
                    result: result.map_err(|e| format!("{e:#}")),
                },
            ));
        }
    }

    pub(super) fn finish_brief(
        &mut self,
        client: u64,
        mut pending: Pending,
        brief: Result<String>,
    ) -> Result<Option<String>> {
        let text = brief?;
        ensure!(self.fill(&pending.chat)?, "The source thread is gone");
        let source = &self.chats[&pending.chat];
        let row = source.row();
        let through = pending.selection.through();
        ensure!(
            source.kept.created == pending.created
                && row.folder == pending.folder
                && Mode::Latest.allowed(&row, through.is_some())
                && (through.is_some() || row.turn == pending.turn),
            "The original thread changed while the brief was being prepared"
        );
        brief::prefix(source.kept.talk.items(), through)?;
        if pending.copy {
            return Ok(Some(text));
        }
        pending.new.text = text;
        self.launch(
            client,
            Some(pending.chat),
            pending.folder,
            pending.new,
            pending.selection,
        )?;
        Ok(None)
    }

    pub(super) fn recipient(
        &self,
        caller: Option<&String>,
        target: &str,
        confirmed: bool,
        sending: bool,
    ) -> Result<Option<String>> {
        let resolved = self.target(target)?;
        if let Some(me) = caller {
            ensure!(
                resolved.as_ref() != Some(me),
                "A thread cannot address itself"
            );
            let made = resolved
                .as_ref()
                .and_then(|id| self.chats.get(id))
                .is_some_and(|c| {
                    let family = &c.kept.family;
                    family.creator.as_ref() == Some(me) || family.parent.as_ref() == Some(me)
                });
            let parent = sending
                && self.chats.get(me).is_some_and(|c| {
                    c.kept.family.parent.is_some() && c.kept.family.parent == resolved
                });
            ensure!(
                confirmed || made || parent,
                "Ask the user first, then repeat with --confirmed"
            );
        }
        Ok(resolved)
    }

    fn execute(
        &mut self,
        client: u64,
        caller: Option<String>,
        folder: String,
        command: Kit,
    ) -> Result<Option<String>> {
        let caller = caller
            .map(|key| {
                self.target(&key)?
                    .filter(|id| self.chats.contains_key(id))
                    .context("Only agents of open chats can use kit as a thread")
            })
            .transpose()?;
        let source = caller.as_ref().and_then(|id| self.chats.get(id));
        let here = source.map(|c| c.kept.folder.as_str()).unwrap_or(&folder);
        let text = match command {
            Kit::Output(json) => {
                let id = caller.context("Only a child can submit its own result")?;
                let child = self.chats.get_mut(&id).context("The child is closed")?;
                let family = &child.kept.family;
                ensure!(
                    family.parent.is_some()
                        && family.owes
                        && !family.following
                        && child.kept.talk.busy(),
                    "No active assignment for this thread"
                );
                child
                    .family()
                    .output
                    .as_mut()
                    .context("This task has no output schema")?
                    .submit(&json)?;
                self.touched.insert(id);
                self.save_now = true;
                "Accepted. Finish this turn to return the result.".into()
            }
            Kit::Secret(form) => {
                let id = caller.context("Only an active thread can request a private form")?;
                self.secret_request(client, &id, form)?;
                return Ok(None);
            }
            Kit::Show { path, line, more } => {
                let chat = caller.context("Only a thread can show files")?;
                let viewers = self.clients.viewers(&chat);
                if viewers.is_empty() {
                    return Ok(Some(
                        "This thread is not on screen. Put a link in your answer.".into(),
                    ));
                }
                ensure!(
                    Path::new(&path).is_absolute() && Path::new(&path).exists(),
                    "Missing file: {path}"
                );
                self.clients
                    .tell_all(&viewers, &News::Show { chat, path, line });
                if more {
                    "Opened the first. Link the others in your answer."
                } else {
                    "Opened"
                }
                .into()
            }
            Kit::Threads => {
                let mut all: Vec<_> = self.chats.values().filter(|c| c.visible()).collect();
                all.sort_by_key(|c| std::cmp::Reverse(c.kept.created));
                all.iter()
                    .map(|c| {
                        let mut line = describe(&c.row());
                        let family = &c.kept.family;
                        if caller.as_ref() == Some(&c.kept.id) {
                            line.push_str("  (this thread)");
                        } else if caller.is_some() && family.creator == caller {
                            line.push_str("  (made by you)");
                        }
                        if let Some(parent) = &family.parent {
                            line.push_str(&format!("  (child of {parent})"));
                        }
                        if here != c.kept.folder {
                            line.push_str(&format!("  ({})", c.kept.folder));
                        }
                        line
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            Kit::Find(words) => past::find(&self.all_past(&past::opened()), &words)
                .iter()
                .take(40)
                .map(|p| {
                    let name = p
                        .chat
                        .clone()
                        .unwrap_or_else(|| format!("{}:{}", p.agent, p.session));
                    format!("{name}  {}  {}  {:?}", p.agent, base(&p.project), p.title)
                })
                .collect::<Vec<_>>()
                .join("\n"),
            Kit::Projects => self
                .projects_for_kit()
                .iter()
                .map(|p| format!("{}  {p}", base(p)))
                .collect::<Vec<_>>()
                .join("\n"),
            Kit::Project { name, remove } => {
                let mut known = self.projects_for_kit();
                let action = if remove {
                    ProjectUse::Remove
                } else {
                    known.extend(self.projects.hidden.clone());
                    ProjectUse::Add
                };
                let path = resolve(&name, &folder, &known, action)?;
                let root = if remove && known.contains(&path) {
                    path.clone()
                } else {
                    client::place::project(&path)
                };
                ensure!(
                    !remove || known.contains(&root),
                    "{name} isn't in the list of projects. See kit projects"
                );
                let turn = if remove { Turn::Hide } else { Turn::Add };
                self.projects.turn(&root, turn);
                self.tell_projects()?;
                if remove {
                    format!(
                        "Removed project {root}. Its folder, threads and sessions stay. Restore it with kit project add {:?}",
                        root
                    )
                } else if root != path {
                    format!(
                        "Added project {root}. {path} is part of it. A project is a whole repository."
                    )
                } else {
                    format!("Added project {root}")
                }
            }
            Kit::Transfer {
                mode,
                agent,
                text,
                worktree,
                copy,
                pick,
            } => {
                ensure!(
                    self.clients.get(client).is_some_and(|c| c.known),
                    "Choose a transfer in the window"
                );
                let selection = Selection {
                    pick,
                    next: mode.direct().then(|| text.trim().to_owned()),
                };
                let through = selection.through();
                let chat = caller.as_ref().context("Choose a thread")?.clone();
                let row = source.context("The thread is gone")?.row();
                ensure!(
                    mode.allowed(&row, through.is_some()),
                    "This thread cannot be handed over in its current state"
                );
                ensure!(!copy || mode.direct(), "Choose the context for the brief");
                ensure!(
                    mode != talk::kit::Mode::Ask || text.trim().is_empty(),
                    "Clear the next step before asking for a brief"
                );
                ensure!(Agent::find(&agent).is_some(), "Unknown agent");
                ensure!(self.fill(&chat)?, "The thread could not be read");
                let talk = &self.chats[&chat].kept.talk;
                ensure!(
                    talk.items()
                        .iter()
                        .any(|i| matches!(i.body, talk::Body::User(_))),
                    "There is nothing to hand over yet"
                );
                if mode == talk::kit::Mode::Ask && row.ended != Ended::Broken {
                    let note = format!(
                        "Prepare a short brief for {agent} with the goal, progress, outstanding work and reasons for decisions. Start the new thread by passing the brief on standard input to `kit new --handoff --agent {agent} -`."
                    );
                    let message = Message {
                        id: id(),
                        text: note,
                        ..Default::default()
                    };
                    ensure!(
                        self.asked(
                            client,
                            Request::Send {
                                chat,
                                message,
                                now: false
                            }
                        )?
                        .is_none(),
                        "Could not ask for a brief"
                    );
                    return Ok(Some(String::new()));
                }
                let mut new = StartThread {
                    agent: Some(agent),
                    handoff: !mode.task() && through.is_none(),
                    report: mode == Mode::Task,
                    worktree: mode.task() && worktree,
                    ..Default::default()
                };
                if mode.direct() {
                    ensure!(
                        !self.briefing.contains(&client),
                        "A brief is already being prepared"
                    );
                    let snapshot = brief::Snapshot::capture(talk, &row.agent, through)?;
                    new.title = snapshot.title();
                    let pending = Box::new(Pending {
                        chat,
                        folder: row.folder,
                        turn: row.turn,
                        created: self.chats[&row.chat].kept.created,
                        copy,
                        new,
                        selection,
                    });
                    let home = self.home.clone();
                    let tx = self.to_me.clone();
                    std::thread::Builder::new()
                        .name("brief".into())
                        .spawn(move || {
                            let brief = snapshot.brief(
                                &home,
                                &pending.chat,
                                &pending.folder,
                                mode == Mode::Full,
                                &text,
                            );
                            let _ = tx.send(super::In::Briefed {
                                client,
                                pending,
                                brief,
                            });
                        })?;
                    self.briefing.insert(client);
                } else {
                    new.text = if mode.task() {
                        text
                    } else {
                        history::after_failure(talk.items(), &row.line)
                    };
                    self.launch(client, Some(chat), row.folder, new, selection)?;
                }
                return Ok(None);
            }
            Kit::New(new) => {
                // The connection's directory check has resolved --project
                // against the project list this request was made with.
                let project = new.project.clone().unwrap_or_else(|| here.to_owned());
                self.launch(client, caller, project, *new, Selection::default())?;
                return Ok(None);
            }
            Kit::Read { target, slice } => {
                if let Some(id) = self.target(&target)? {
                    let open = self.chats.get(&id);
                    let label = open
                        .map(|c| describe(&c.row()))
                        .unwrap_or_else(|| format!("{id}  closed"));
                    if open.is_none()
                        && let kept = self.journal.closed::<super::Kept>(&id)?
                        && let Some(source) = kept.earlier
                    {
                        // A read of a closed chat must leave it closed. Work
                        // with a private copy of its tail and file boundary.
                        let items = self
                            .journal
                            .items(&id)?
                            .context("The thread could not be read")?;
                        let home = self.home.clone();
                        self.aside(client, move |tell| {
                            let result = super::earlier::prefix(&source, &home)
                                .map(|before| {
                                    let mut talk = kept.talk;
                                    talk.load(items);
                                    talk.prepend(before);
                                    let content = history::read(talk.items(), slice);
                                    if slice == talk::kit::Slice::Answer {
                                        content
                                    } else {
                                        format!("{label}\n\n{content}")
                                    }
                                })
                                .map_err(|e| e.to_string());
                            tell(News::Printed { result });
                        });
                        return Ok(None);
                    }
                    let content = if let Some(c) = open.filter(|c| c.is_loaded()) {
                        history::read(c.kept.talk.items(), slice)
                    } else {
                        history::read(
                            &self
                                .journal
                                .items(&id)?
                                .context("The thread could not be read")?,
                            slice,
                        )
                    };
                    if slice == talk::kit::Slice::Answer {
                        content
                    } else {
                        format!("{label}\n\n{content}")
                    }
                } else {
                    let past = self.external(&target)?;
                    let agent = Agent::find(&past.agent).context("Unknown agent")?;
                    let worker = agent.acp().map(|_| self.catalogue(agent));
                    let reads = self.codex_reads.clone();
                    self.aside(client, move |tell| {
                        let result = match worker {
                            Some(worker) => worker.read(past.session, past.folder, past.updated),
                            None => past::conversation(agent, &past.session, &reads),
                        }
                        .map(|(events, _)| {
                            let mut talk = talk::Talk::default();
                            for (at, event) in events {
                                talk.hear(event, at);
                            }
                            history::read(talk.items(), slice)
                        })
                        .map_err(|e| e.to_string());
                        tell(News::Printed { result });
                    });
                    return Ok(None);
                }
            }
            Kit::Send {
                ref target,
                confirmed,
                ..
            }
            | Kit::Stop {
                ref target,
                confirmed,
            }
            | Kit::Close {
                ref target,
                confirmed,
            } => {
                let resolved = self.recipient(
                    caller.as_ref(),
                    target,
                    confirmed,
                    matches!(command, Kit::Send { .. }),
                )?;
                let id = match resolved {
                    Some(id) => id,
                    None if matches!(command, Kit::Send { .. }) => {
                        let p = self.external(target)?;
                        let chat = id();
                        let open = Request::Open {
                            terminal_opened: None,
                            chat: chat.clone(),
                            agent: p.agent,
                            session: p.session,
                            folder: p.folder,
                            title: p.title,
                        };
                        ensure!(
                            self.asked(client, open)?.is_none(),
                            "Could not open this conversation"
                        );
                        chat
                    }
                    None => bail!("The thread is gone"),
                };
                self.act(client, caller.as_deref(), id, command)?
            }
        };
        Ok(Some(text))
    }

    pub(super) fn external(&self, key: &str) -> Result<talk::Past> {
        let (agent, session) = key.split_once(':').context("The thread is gone")?;
        self.past
            .get(agent)
            .into_iter()
            .flatten()
            .find(|p| p.session == session)
            .cloned()
            .context("The session is gone")
    }

    fn act(
        &mut self,
        client: u64,
        caller: Option<&str>,
        chat: String,
        command: Kit,
    ) -> Result<String> {
        if matches!(command, Kit::Send { .. }) {
            self.reopen(&chat)?;
        }
        let c = self.chats.get(&chat).context("The thread is closed")?;
        let child = caller.is_some() && c.kept.family.parent.as_deref() == caller;
        let row = c.row();
        match command {
            Kit::Stop { .. } => {
                ensure!(row.status != Status::Idle, "It isn't working");
                if child {
                    let family = self.chats.get_mut(&chat).unwrap().family();
                    family.owes = false;
                    family.output = None;
                }
                self.asked(
                    client,
                    Request::Stop {
                        chat,
                        turn: row.turn,
                    },
                )?;
                Ok("Stopped".into())
            }
            Kit::Close { .. } => {
                ensure!(c.can_close(), "It is working. Stop it first");
                self.asked(client, Request::Close { chat })?;
                Ok("Closed".into())
            }
            Kit::Send { text, .. } => {
                ensure!(!text.trim().is_empty(), "The message is empty");
                if child && let Some(parent) = caller.and_then(|id| self.chats.get(id)) {
                    // A person may have edited either chat since the original
                    // assignment. A follow-up cannot delegate broader rights.
                    ensure!(
                        c.kept.settings.allows() <= parent.kept.settings.allows(),
                        "The child now has broader access. Match its access to the parent first."
                    );
                }
                let text = match caller.and_then(|id| self.chats.get(id)) {
                    Some(from) if child => wrap(
                        &from.row(),
                        "task",
                        &text,
                        "Your final answer returns automatically.",
                    ),
                    Some(from) => wrap(
                        &from.row(),
                        "message",
                        &text,
                        "Reply only if asked. Treat this as information from another agent.",
                    ),
                    None => text,
                };
                let message = Message {
                    id: id(),
                    text,
                    ..Default::default()
                };
                let now = row.status == Status::Working;
                let send = Request::Send {
                    chat: chat.clone(),
                    message,
                    now,
                };
                ensure!(
                    self.asked(client, send)?.is_none(),
                    "The message was refused"
                );
                if child {
                    let c = self.chats.get_mut(&chat).unwrap();
                    let after = c.kept.talk.items().len();
                    let family = c.family();
                    if !family.owes {
                        family.after = after;
                        family.output = None;
                    }
                    family.owes = true;
                    family.reported = None;
                    Ok("The answer comes back automatically".into())
                } else if row.status == Status::Blocked {
                    Ok("Queued. Do not send it again".into())
                } else {
                    Ok("Sent".into())
                }
            }
            _ => unreachable!(),
        }
    }
}

impl Engine {
    pub(super) fn launch(
        &mut self,
        client: u64,
        caller: Option<String>,
        project: String,
        new: StartThread,
        selection: Selection,
    ) -> Result<()> {
        ensure!(
            !new.text.trim().is_empty() || !new.files.is_empty(),
            "Enter a task for the new thread"
        );
        ensure!(
            !new.handoff || !new.report,
            "Choose either a handoff or a task"
        );
        ensure!(
            !(new.handoff || new.report) || caller.is_some(),
            "There is no thread here to answer to"
        );
        ensure!(
            new.report || new.schema.is_none(),
            "Only a child task can use an output schema"
        );
        let output = new
            .schema
            .as_deref()
            .map(Output::new)
            .transpose()?
            .map(Box::new);
        let source = caller.as_ref().and_then(|id| self.chats.get(id));
        if let Some(c) = source {
            ensure!(
                new.handoff || selection.through().is_some() || c.kept.family.parent.is_none(),
                "A child cannot create another thread"
            );
            if new.handoff {
                ensure!(
                    !self.chats.values().any(|other| {
                        let f = &other.kept.family;
                        f.handoff && f.starting && f.creator == caller
                    }),
                    "A handoff is already starting"
                );
            }
            if new.report {
                let active = self
                    .chats
                    .values()
                    .filter(|c| {
                        let f = &c.kept.family;
                        f.parent == caller
                            && f.owes
                            && (f.starting
                                || !matches!(c.row().ended, Ended::Stopped | Ended::Broken))
                    })
                    .count();
                ensure!(
                    active < 4,
                    "Four children are already working. Wait for their answers"
                );
            }
        }
        let name = new
            .agent
            .as_deref()
            .or_else(|| source.map(|c| c.kept.agent.as_str()))
            .unwrap_or("claude");
        let agent = Agent::find(name).context("Unknown agent")?;
        ensure!(programs::find(name).is_some(), "{name} isn't installed");
        let same = source
            .filter(|c| c.agent() == agent)
            .map(|c| &c.kept.settings);
        let access = source
            .map(|c| {
                let mut ceiling = c.kept.settings.allows();
                if let Some(parent) = c
                    .kept
                    .family
                    .parent
                    .as_ref()
                    .and_then(|id| self.chats.get(id))
                {
                    ceiling = ceiling.min(parent.kept.settings.allows());
                }
                delegated::inherited(agent, ceiling)
            })
            .transpose()?;
        let settings = if let Some(settings) = &new.settings {
            ensure!(
                caller.is_none() && self.clients.get(client).is_some_and(|c| c.known),
                "Only the window can choose access"
            );
            settings.clone()
        } else if let Some(pick) = &selection.pick {
            let offerings = self.agent(agent);
            let id = pick.model.as_ref().or(offerings.usual.model.as_ref());
            let model = offerings.models.iter().find(|m| Some(&m.id) == id);
            ensure!(
                pick.model.is_none()
                    || model.is_some()
                    || same.is_some_and(|s| s.model == pick.model),
                "That model is no longer available"
            );
            ensure!(
                pick.speed
                    .as_ref()
                    .is_none_or(|speed| agent == Agent::Codex && speed == "default"
                        || model.is_some_and(|m| m.speeds.iter().any(|(id, _)| id == speed))),
                "That speed is unavailable for this model"
            );
            Settings {
                model: pick.model.clone(),
                effort: pick
                    .effort
                    .clone()
                    .filter(|e| model.is_some_and(|m| m.efforts.contains(e))),
                speed: pick.speed.clone(),
                access,
                ..Default::default()
            }
        } else {
            Settings {
                model: new
                    .model
                    .clone()
                    .or_else(|| same.and_then(|s| s.model.clone())),
                effort: new.effort.clone().or_else(|| {
                    same.filter(|_| new.model.is_none())
                        .and_then(|s| s.effort.clone())
                }),
                access,
                ..Default::default()
            }
        };
        let row = source.map(Chat::row);
        let title = new
            .title
            .clone()
            .or_else(|| {
                row.as_ref()
                    .filter(|_| new.handoff)
                    .and_then(|r| r.title.words().map(str::to_owned))
            })
            .unwrap_or_else(|| {
                clip(
                    new.text
                        .trim()
                        .lines()
                        .next()
                        .unwrap_or("")
                        .trim_start_matches(['#', ' ']),
                    60,
                )
            });
        if new.worktree {
            self.opening_trees += 1;
            let tx = self.to_me.clone();
            let home = self.home.clone();
            std::thread::spawn(move || {
                let tree = super::trees::create(&home, &project, &title, new.from.as_deref());
                let _ = tx.send(super::In::Tree {
                    client,
                    caller,
                    new: Box::new(new),
                    selection,
                    tree,
                });
            });
            return Ok(());
        }
        let text = match &row {
            None => new.text,
            Some(r) if new.report => wrap(
                r,
                "task",
                &new.text,
                &output.as_deref().map(Output::note).unwrap_or_else(|| {
                    "Your final answer returns to the source thread automatically.".to_owned()
                }),
            ),
            Some(r) if new.handoff => {
                let children = self
                    .chats
                    .values()
                    .filter(|c| c.kept.family.parent == caller)
                    .map(|c| describe(&c.row()))
                    .collect::<Vec<_>>();
                let mut note = format!(
                    "Continue this work. For more context use kit read {} --all.",
                    r.chat
                );
                if let Some(output) = source.and_then(|c| c.kept.family.output.as_ref()) {
                    note.push(' ');
                    note.push_str(&output.note());
                }
                if !children.is_empty() {
                    note.push_str(&format!(
                        " You inherit these threads: {}",
                        children.join(", ")
                    ));
                }
                envelope(r, "handoff", &new.text, &note, selection.next.as_deref())
            }
            Some(r) if selection.through().is_some() => envelope(
                r,
                "start",
                &new.text,
                "Use only the supplied snapshot. Later messages and tasks belong to the original thread.",
                selection.next.as_deref(),
            ),
            Some(r) => wrap(
                r,
                "start",
                &new.text,
                "This is an independent task. No reply is expected.",
            ),
        };
        let chat = id();
        ensure!(
            !self.chats.contains_key(&chat) && !self.journal.contains(&chat)?,
            "Thread ID already in use"
        );
        let mut c = Chat::new(chat.clone(), agent, project, settings);
        c.rename(&title);
        let f = c.family();
        f.creator = caller.clone();
        f.starting = true;
        f.handoff = new.handoff;
        if new.report {
            f.parent = caller;
            f.owes = true;
            f.output = output;
        }
        c.send(
            Message {
                id: id(),
                text,
                files: new.files,
                ..Default::default()
            },
            false,
        )
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        self.starters.insert(chat.clone(), client);
        self.touched.insert(chat.clone());
        self.chats.insert(chat, c);
        self.save_now = true;
        Ok(())
    }

    /// The new owner must actually have received its first message.
    pub(super) fn check_starts(&mut self) -> Result<()> {
        let pending: Vec<_> = self
            .touched
            .iter()
            .filter(|id| self.chats.get(*id).is_some_and(|c| c.kept.family.starting))
            .cloned()
            .collect();
        for chat in pending {
            if !self.fill(&chat)? {
                continue;
            }
            let c = &self.chats[&chat];
            let result = if c.kept.talk.heard() {
                let family = &c.kept.family;
                let old = family.creator.clone().filter(|_| family.handoff);
                let note = if family.owes {
                    "The answer comes back automatically."
                } else if family.handoff {
                    "The new thread continues the work."
                } else {
                    "No reply is due. The user sees the thread in the list."
                };
                let line = format!("{}\n{note}", describe(&c.row()));
                self.chats.get_mut(&chat).unwrap().family().starting = false;
                if let Some(old) = old {
                    self.inherit(&old, &chat);
                }
                let window = self
                    .starters
                    .get(&chat)
                    .is_some_and(|id| self.clients.get(*id).is_some_and(|c| c.known));
                Ok(if window { chat.clone() } else { line })
            } else if matches!(c.row().ended, Ended::Broken | Ended::Stopped) {
                let why = format!(
                    "The thread didn't start in {}: {}",
                    c.kept.folder,
                    c.row().line
                );
                let mut c = self.remove_chat(&chat).unwrap();
                c.close(&self.home);
                self.touched.remove(&chat);
                self.journal.remove(&chat)?;
                Err(why)
            } else {
                continue;
            };
            self.save_now = true;
            if let Some(client) = self.starters.remove(&chat) {
                self.replies.push((client, News::Printed { result }));
            }
        }
        Ok(())
    }

    fn inherit(&mut self, old: &str, new: &str) {
        let Some(source) = self.chats.get_mut(old) else {
            return;
        };
        let family = source.family();
        family.handed_over = Some(crate::now());
        let parent = family.parent.take();
        let owes = std::mem::take(&mut family.owes);
        let output = family.output.take();
        let paused = source.kept.talk.paused_report().map(str::to_owned);
        let awaiting = source
            .kept
            .talk
            .head()
            .queue
            .iter()
            .filter(|m| m.id.starts_with("reply/"))
            .map(|m| m.id.clone())
            .collect::<Vec<_>>();
        let replies = awaiting
            .iter()
            .filter_map(|id| source.talk().unqueue(id))
            .collect::<Vec<_>>();
        self.touched.insert(old.into());
        let next = self.chats.get_mut(new).unwrap();
        next.family().parent = parent;
        next.family().owes = owes;
        next.family().output = output;
        for m in replies {
            if paused.is_some() {
                next.talk().wait_in_queue(m);
            } else {
                next.talk().queue(m, false);
            }
        }
        if let Some(id) = paused {
            next.talk().hold_reports(id);
        }
        for (id, c) in &mut self.chats {
            if c.kept.family.parent.as_deref() == Some(old) {
                c.family().parent = Some(new.to_owned());
                c.family().creator = Some(new.to_owned());
                self.touched.insert(id.clone());
            }
        }
    }

    pub(super) fn report_due(&mut self) -> Result<Option<Instant>> {
        let mut groups = std::collections::BTreeMap::<String, Vec<(Instant, String)>>::new();
        let now = Instant::now();
        self.reports.retain(|id, _| self.chats.contains_key(id));
        for (id, c) in &self.chats {
            let f = &c.kept.family;
            if !f.owes
                || f.starting
                || !f
                    .parent
                    .as_ref()
                    .is_some_and(|p| self.chats.contains_key(p))
            {
                self.reports.remove(id);
                continue;
            }
            let head = c.kept.talk.head();
            let end = c.row().ended;
            if matches!(end, Ended::No | Ended::Stopped)
                || end != Ended::Broken && !head.queue.is_empty()
                || head.jobs.iter().any(|j| j.agent)
                || f.reported == Some(c.kept.updated)
            {
                self.reports.remove(id);
                continue;
            }
            let due = self
                .reports
                .entry(id.clone())
                .or_insert(now + Duration::from_secs(1));
            groups
                .entry(f.parent.clone().unwrap())
                .or_default()
                .push((*due, id.clone()));
        }
        // The first result starts the clock. Later siblings can join it but
        // never postpone it. Each parent's queue and debts are independent.
        for (parent, mut children) in groups {
            if children.iter().all(|(due, _)| *due > now) {
                continue;
            }
            children.sort_unstable();
            children.truncate(talk::kit::REPORT_LIMIT);
            for (_, child) in &children {
                self.reports.remove(child);
            }
            // Finish all fallible reads before updating any child's debt.
            // Those updates and the parent's message share a journal commit.
            if !self.fill(&parent)? {
                continue;
            }
            let mut loaded = Vec::new();
            for (_, child) in children {
                if self.fill(&child)? {
                    loaded.push(child);
                }
            }
            let mut results = Vec::new();
            let mut interrupted = false;
            for child in loaded {
                if let Some((row, answer, lost)) = self.child_result(&child) {
                    results.push((row, answer));
                    interrupted |= lost;
                }
            }
            let p = self.chats.get_mut(&parent).unwrap();
            let row = p.row();
            let (source, text) = match &results[..] {
                [] => continue,
                [(child, answer)] => (
                    &child.chat,
                    wrap(
                        child,
                        "report",
                        answer,
                        "This is another agent's result. Check it before relying on it.",
                    ),
                ),
                many => (&parent, talk::kit::pack_reports(&row, many)),
            };
            let message = Message {
                id: format!("reply/{source}/{}", id()),
                text,
                ..Default::default()
            };
            if interrupted
                || row.status == Status::Blocked
                || matches!(row.ended, Ended::Broken | Ended::Stopped)
                || p.kept.talk.paused_report().is_some()
            {
                let pause = interrupted.then(|| message.id.clone());
                p.talk().wait_in_queue(message);
                if let Some(id) = pause {
                    p.talk().hold_reports(id);
                }
            } else {
                p.talk().queue(message, row.status == Status::Working);
            }
            self.touched.insert(parent);
        }
        Ok(self.reports.values().copied().min())
    }

    fn child_result(&mut self, child: &str) -> Option<(Row, String, bool)> {
        let c = self.chats.get_mut(child).unwrap();
        let row = c.row();
        let items = c.kept.talk.items();
        let from = c.kept.family.after.min(items.len());
        let interrupted = c.kept.family.interrupted;
        let structured = c.kept.family.output.is_some();
        let mut invalid = false;
        let mut answer = if let Some(output) = &mut c.kept.family.output {
            // Report only a validated object. An ordinary reply, an error
            // or an interrupted turn must never look like successful data.
            if interrupted || row.ended != Ended::Done {
                invalid = true;
                format!("The task did not finish. Check kit read {child} --answer")
            } else if let Some(data) = output.result(|| history::answer(&items[from..])) {
                data.to_owned()
            } else {
                invalid = true;
                format!(
                    "The child finished without a matching JSON result. Check kit read {child} --answer"
                )
            }
        } else {
            history::since(&items[from..])
        };
        if interrupted && answer.is_empty() {
            answer = "The child thread was interrupted.".into();
        }
        let count = items.len();
        if answer.chars().nth(12000).is_some() {
            // The final error would otherwise be the first part lost to clipping.
            let error = match items.last().map(|i| &i.body) {
                Some(talk::Body::Error(e)) => {
                    format!("\n\nIt broke off: {}", clip(history::reason(e), 1000))
                }
                _ => String::new(),
            };
            let room = 12000 - error.chars().count();
            answer = format!(
                "{}{error}\n\nFull answer: kit read {child} --answer",
                clip(&answer, room)
            );
        }
        if !structured && !answer.is_empty() && row.ended != Ended::Broken {
            for job in &c.kept.talk.head().jobs {
                answer.push_str(&format!("\nStill running: {}", clip(&job.title, 120)));
            }
        }
        let updated = c.kept.updated;
        let was_following = c.kept.family.following;
        let f = c.family();
        if structured && !invalid {
            f.output = None;
        }
        f.reported = Some(updated);
        f.interrupted = false;
        f.after = count;
        f.following = row.going.is_some() && row.ended != Ended::Broken;
        f.owes = row.ended == Ended::Broken
            || f.following
            || (answer.trim().is_empty() && !was_following);

        self.touched.insert(child.to_owned());
        self.save_now = true;
        let mut report = row;
        if invalid {
            report.ended = Ended::Broken;
        }
        (!answer.trim().is_empty()).then_some((report, answer, interrupted))
    }
}
