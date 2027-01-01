//! An engine of its own for each test, with stand-ins for agents.

use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use talk::wire::*;
use talk::*;

pub struct Rig {
    pub root: PathBuf,
    pub engine: Child,
    replacements: Arc<Mutex<Option<Vec<Child>>>>,
    limits: &'static str,
    /// With the agents of this computer, not with stand-ins.
    real: bool,
}

/// Cargo may place test binaries in deps/ or build/<crate>/<hash>/out/.
fn built() -> PathBuf {
    let me = std::env::current_exe().unwrap();
    me.ancestors()
        .find(|dir| dir.join(".cargo-lock").is_file())
        .expect("Cargo profile directory")
        .to_owned()
}

/// The engine that was built together with the tests, also with those of the window.
pub fn program() -> PathBuf {
    built().join("herdr-native-engine")
}

/// Write a program for a test, by another process. One that a parallel test is
/// starting would keep our own handle open, and Linux runs no file that is
/// open for writing.
pub fn script(path: &Path, body: &str) {
    let write = "printf %s \"$2\" > \"$1\" && chmod 700 \"$1\"";
    let mut writer = std::process::Command::new("/bin/sh");
    writer.args(["-c", write, "sh"]).arg(path).arg(body);
    assert!(writer.status().unwrap().success());
}

/// Milliseconds for a deaf agent, an idle one and an engine nobody needs.
pub const USUAL: &str = "300,600000,600000";

impl Rig {
    pub fn new(name: &str, limits: &'static str) -> Self {
        // The label describes a scenario. Parallel tests can share that label.
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let root = std::env::temp_dir().join(format!("hn-{}-{name}", &nonce[..10]));
        Self::in_dir(root, limits)
    }

    fn in_dir(root: PathBuf, limits: &'static str) -> Self {
        Self::with_setup(root, limits, |_| {})
    }

    pub fn with_setup(
        root: PathBuf,
        limits: &'static str,
        setup: impl FnOnce(&std::path::Path),
    ) -> Self {
        let stand_in = built().join("examples/stand-in");
        assert!(
            stand_in.is_file(),
            "missing {} – build the stand-in for this profile first",
            stand_in.display()
        );
        std::fs::create_dir(&root).expect("a new private test directory");
        for folder in ["home/.local/bin", "agent", "work"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for agent in ["claude", "codex"] {
            let name = root.join("home/.local/bin").join(agent);
            std::os::unix::fs::symlink(&stand_in, name).unwrap();
        }
        setup(&root);
        Self::start(root, limits, false)
    }

    pub fn install_acp(&self, sub: &str, bin: &str) {
        let dir = self.root.join("home").join(sub);
        std::fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(built().join("examples/stand-in"), dir.join(bin)).unwrap();
    }

    /// The real agents, in a folder of its own. They write their sessions down
    /// where they always do.
    pub fn real(name: &str, limits: &'static str) -> Self {
        let root = std::env::temp_dir().join(format!("hn-{}-{name}", std::process::id()));
        std::fs::create_dir_all(root.join("work")).unwrap();
        Self::start(root, limits, true)
    }

    fn start(root: PathBuf, limits: &'static str, real: bool) -> Self {
        let engine = Self::engine(&root, limits, real);
        let rig = Self {
            root,
            engine,
            replacements: Arc::new(Mutex::new(Some(Vec::new()))),
            limits,
            real,
        };
        rig.wait_for_engine();
        rig
    }

    pub fn command(root: &std::path::Path, limits: &str) -> std::process::Command {
        let mut engine = std::process::Command::new(if root.join("agent/pooled").exists() {
            root.join("agent/launcher")
        } else {
            program()
        });
        engine
            .env_clear()
            .env(
                "PATH",
                std::env::join_paths([root.join("commands"), "/usr/bin".into(), "/bin".into()])
                    .unwrap(),
            )
            .env("HOME", root.join("home"))
            .env("HERDR_NATIVE_HOME", root.join("state"))
            .env("HERDR_NATIVE_LIMITS", limits)
            .env("STAND_IN_HOME", root.join("agent"))
            .stdin(Stdio::null());
        if root.join("agent/record-protocol").exists() {
            engine.env("HERDR_NATIVE_LOG", "1");
        }
        if root.join("agent/profile-test").exists() {
            engine.env("SHOP_SOURCE", "fake-launch-value-only");
        }
        if root.join("agent/pooled").exists() {
            engine.env("HERDR_NATIVE_SHARED_CODEX", "1");
        }
        if root.join("agent/retire-after-crash").exists() {
            engine.env("HERDR_NATIVE_ON_CRASH", "stop");
        }
        if root.join("agent/acp-environment").exists() {
            engine
                .env("COPILOT_ALLOW_ALL", "true")
                .env("COPILOT_ASSISTED_APPROVAL", "true")
                .env("OPENCODE_CONFIG_CONTENT", r#"{"model":"shop","permissions":[{"action":"read","effect":"allow","resource":"work"}]}"#);
        }
        engine
    }

    fn engine(root: &std::path::Path, limits: &str, real: bool) -> Child {
        if !real {
            return Self::command(root, limits).arg("engine").spawn().unwrap();
        }
        std::process::Command::new(program())
            .arg("engine")
            .env("HERDR_NATIVE_HOME", root.join("state"))
            .env("HERDR_NATIVE_LIMITS", limits)
            .env_remove("HERDR_NATIVE_LOG")
            .stdin(Stdio::null())
            .spawn()
            .unwrap()
    }

    /// The window can live longer than the test. Only a child we own
    /// can be stopped at teardown, never a PID found in a file.
    pub fn starter(&self) -> impl Fn() -> anyhow::Result<()> + Send + 'static {
        let root = self.root.clone();
        let pending = self.replacements.clone();
        let limits = self.limits;
        move || {
            let mut slot = pending.lock().unwrap();
            let children = slot
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("the test is over"))?;
            children.push(Rig::command(&root, limits).arg("engine").spawn()?);
            Ok(())
        }
    }

    pub fn socket(&self) -> PathBuf {
        self.home().engine().unwrap()
    }

    pub fn home(&self) -> client::Home {
        client::Home::at(self.root.join("state")).unwrap()
    }

    fn wait_for_engine(&self) {
        until("the engine listens", || {
            UnixStream::connect(self.socket()).is_ok()
        });
    }

    /// As a crash does: without a last word.
    pub fn crash(&mut self) {
        self.engine.kill().unwrap();
        self.engine.wait().unwrap();
    }

    /// Exercise a journal written before this chat field existed.
    pub fn reopen_without(&mut self, parent: &[&str], field: &str) {
        self.crash();
        let db = rusqlite::Connection::open(self.home().journal()).unwrap();
        let saved: String = db
            .query_row("SELECT data FROM chats WHERE id=?1", [CHAT], |row| {
                row.get(0)
            })
            .unwrap();
        let mut kept: Value = serde_json::from_str(&saved).unwrap();
        let mut object = &mut kept;
        for key in parent {
            object = &mut object[*key];
        }
        assert!(object.as_object_mut().unwrap().remove(field).is_some());
        db.execute(
            "UPDATE chats SET data=?1 WHERE id=?2",
            [kept.to_string(), CHAT.into()],
        )
        .unwrap();
        drop(db);
        self.again();
    }

    pub fn lock(&self) -> std::fs::File {
        std::fs::File::create(self.home().lock()).unwrap()
    }

    pub fn again(&mut self) {
        // A child that a crashed one was just starting answers at its socket for
        // a moment more. Not in `crash`: a client may have started another by then.
        until("the lock is free", || self.lock().try_lock().is_ok());
        self.engine = Self::engine(&self.root, self.limits, self.real);
        self.wait_for_engine();
    }

    pub fn view(&self) -> View {
        View::new(&self.socket())
    }

    /// The process of the agent that was started last.
    pub fn agent(&self) -> i32 {
        self.pid("pid")
    }

    pub fn pid(&self, file: &str) -> i32 {
        let mut pid = None;
        // Another agent may be writing it anew.
        until("a pid", || {
            let words = std::fs::read_to_string(self.root.join("agent").join(file));
            pid = words.ok().and_then(|w| w.parse().ok());
            pid.is_some()
        });
        pid.unwrap()
    }

    fn host_folder(&self) -> PathBuf {
        self.home()
            .host("00000000")
            .unwrap()
            .parent()
            .unwrap()
            .to_owned()
    }

    pub fn hosts(&self) -> usize {
        let all = std::fs::read_dir(self.host_folder()).unwrap();
        use std::os::unix::fs::FileTypeExt;
        all.flatten()
            .filter(|f| f.file_name() != "engine" && f.file_type().is_ok_and(|t| t.is_socket()))
            .count()
    }
}

#[test]
fn the_host_is_counted_even_if_only_its_socket_needs_the_short_path() {
    // At 103 bytes the engine socket still fits but an eight-byte host id
    // needs the fallback folder. The test must wait for the real host.
    let tmp = std::fs::canonicalize("/tmp").unwrap();
    let len = 103 - tmp.as_os_str().len() - "/state/run/engine".len() - 1;
    let label = format!("hn-{}", uuid::Uuid::new_v4().simple());
    let root = tmp.join(format!("{label:x<len$}"));
    let rig = Rig::in_dir(root, USUAL);
    assert_eq!(rig.socket().as_os_str().len(), 103);
    assert_ne!(rig.socket().parent().unwrap(), rig.host_folder());
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("1", "shop", true);
    view.answered("shop");
    assert_eq!(rig.hosts(), 1);
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = self.engine.kill();
        let _ = self.engine.wait();
        for mut child in self.replacements.lock().unwrap().take().unwrap() {
            let _ = child.kill();
            let _ = child.wait();
        }
        // Agents live on without the engine: that is the point of a host.
        for name in ["pid", "shell"] {
            let pid = std::fs::read_to_string(self.root.join("agent").join(name));
            if let Ok(pid) = pid.unwrap_or_default().parse::<i32>()
                && ours(pid)
            {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
        let run = self.host_folder();
        for host in std::fs::read_dir(&run).unwrap().flatten() {
            if let Ok(mut host) = UnixStream::connect(host.path()) {
                let _ = host.write_all(format!("after 0\nend\nack {}\n", u64::MAX).as_bytes());
                // It has heard all of it once it closes its end.
                let _ = host.set_read_timeout(Some(Duration::from_secs(6)));
                let _ = std::io::copy(&mut host, &mut std::io::sink());
            }
        }
        if run.starts_with("/tmp") {
            let _ = std::fs::remove_dir_all(run);
        }
        // What a real agent said is worth a look.
        if !std::thread::panicking() && !self.real {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

/// Whether the process is there and one that these tests start.
fn ours(pid: i32) -> bool {
    let ps = std::process::Command::new("ps")
        .args(["-o", "stat=,args=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let line = String::from_utf8_lossy(&ps.stdout).trim().to_owned();
    !line.starts_with('Z') && (line.contains("/hn-") || line.contains("sleep 300"))
}

pub fn alive(pid: i32) -> bool {
    ours(pid)
}

pub fn until(what: &str, mut is: impl FnMut() -> bool) {
    let till = Instant::now() + Duration::from_secs(8);
    while !is() {
        assert!(Instant::now() < till, "not in 8 s: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// What a window knows.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub ports: Vec<talk::wire::PortList>,
    pub merges: Vec<(u64, Option<Box<talk::wire::MergeSides>>)>,
    pub maintenance: Vec<Maintenance>,
    pub language: Option<Language>,
    pub branches: Vec<(String, Vec<talk::Tree>, Vec<String>)>,
    pub shown: Vec<(String, String, Option<u32>)>,
    pub outputs: Vec<Result<String, String>>,
    pub secrets: Vec<talk::secrets::Notice>,
    /// The chat that is looked at.
    pub of: String,
    pub rows: Vec<Row>,
    pub revision: [u64; 2],
    pub changed_rows: Vec<String>,
    pub agents: Vec<AgentRow>,
    pub failed_starts: Vec<(String, Problem)>,
    pub catalogues: std::collections::BTreeMap<String, usize>,
    pub items: Vec<Item>,
    pub head: Head,
    /// Correlation is part of the envelope, never part of chat content.
    watch: Option<u64>,
    pub start: usize,
    pub updates: usize,
    pub pages: usize,
    /// Full pages already delivered at the first return from a terminal.
    pub pages_at_return: Option<usize>,
    replies: Vec<(u64, Option<Refusal>)>,
    pub older: Vec<Item>,
    pub history: Option<(u64, Option<talk::history::Page>)>,
    pub outline: Option<(usize, Vec<talk::prompts::Prompt>)>,
    pub recall: Option<(u64, talk::recall::Answer)>,
    pub title_suggestions: Vec<(u64, talk::naming::Outcome)>,
    /// The words of the last search in the chat and what says them.
    pub looked: Option<(String, Vec<usize>)>,
    /// Answers about commands and files, in their order.
    pub commands: Vec<(String, Option<Vec<Command>>)>,
    pub tools: Vec<talk::tools::List>,
    pub found: Vec<(String, Vec<String>)>,
    pub lines: Vec<(String, Vec<Hit>)>,
    pub work: talk::wire::Work,
    pub plans: Vec<(String, Plan)>,
    pub asks_plans: bool,
    pub tokens: Vec<(String, Vec<u64>)>,
    pub model_usage: Vec<talk::usage::Series>,
    pub past: Vec<Past>,
    pub terminals: Option<(u64, Vec<(String, Past)>)>,
    /// The words of the last answer about past conversations, and whether more comes.
    pub sought: Option<(String, bool)>,
    pub is: Vec<(String, String)>,
    pub projects: Projects,
    /// How often the followed folder moved, and what git told of it last.
    pub moves: usize,
    pub changes: Option<Result<Changes, Trouble>>,
    pub commit: Option<Vec<Changed>>,
    pub reviews: Vec<(String, u64, Result<talk::review::Report, talk::Trouble>)>,
    pub diffs: Vec<(String, String, Diff)>,
    /// What jobs have printed.
    pub printed: Vec<Option<String>>,
}

pub struct View {
    stream: UnixStream,
    seen: Arc<(Mutex<Seen>, Condvar)>,
    calls: u64,
}

impl Drop for View {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

pub const CHAT: &str = "c1";

impl View {
    pub fn new(socket: &std::path::Path) -> Self {
        let mut view = Self::connection(socket);
        assert_eq!(view.ask(Request::Hello { version: VERSION }), None);
        view
    }

    pub fn connection(socket: &std::path::Path) -> Self {
        let stream = client::connect(socket).unwrap();
        let seen = Arc::new((Mutex::new(Seen::watching(CHAT)), Condvar::new()));
        let (input, to) = (stream.try_clone().unwrap(), seen.clone());
        std::thread::spawn(move || {
            for line in BufReader::new(input).lines().map_while(Result::ok) {
                let news = serde_json::from_str(&line).unwrap();
                to.0.lock().unwrap().hear(news);
                to.1.notify_all();
            }
        });
        Self {
            stream,
            seen,
            calls: 0,
        }
    }

    pub fn raw(&mut self, line: Value) {
        writeln!(self.stream, "{line}").unwrap();
    }

    /// Waits for the reply.
    pub fn ask(&mut self, request: Request) -> Option<Refusal> {
        self.calls += 1;
        let id = self.calls;
        self.raw(serde_json::to_value(Call { id, request }).unwrap());
        self.reply(id)
    }

    pub fn history(
        &mut self,
        cursor: talk::history::Cursor,
        limit: usize,
    ) -> Option<talk::history::Page> {
        let ticket = self.calls + 1;
        let chat = self.now().of;
        assert_eq!(
            self.ask(Request::History {
                chat,
                read: talk::history::Read {
                    cursor,
                    limit,
                    ticket
                }
            }),
            None
        );
        let (got, page) = self.now().history.expect("answered before the receipt");
        assert_eq!(got, ticket);
        page
    }

    pub fn reply(&self, id: u64) -> Option<Refusal> {
        let find = |s: &Seen| s.replies.iter().find(|r| r.0 == id).map(|r| r.1);
        find(&self.till("a reply", |s| find(s).is_some())).unwrap()
    }

    pub fn replied(&self, id: u64) -> bool {
        self.seen
            .0
            .lock()
            .unwrap()
            .replies
            .iter()
            .any(|r| r.0 == id)
    }

    pub fn now(&self) -> Seen {
        self.seen.0.lock().unwrap().clone()
    }

    pub fn till(&self, what: &str, is: impl Fn(&Seen) -> bool) -> Seen {
        self.within(8, what, is)
    }

    pub fn within(&self, seconds: u64, what: &str, is: impl Fn(&Seen) -> bool) -> Seen {
        let till = Instant::now() + Duration::from_secs(seconds);
        let mut seen = self.seen.0.lock().unwrap();
        while !is(&seen) {
            let left = till.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "not in {seconds} s: {what}\n{seen:#?}");
            seen = self.seen.1.wait_timeout(seen, left).unwrap().0;
        }
        seen.clone()
    }

    /// A chat with the agent, looked at.
    pub fn begin(&mut self, rig: &Rig, agent: &str) {
        let folder = rig.root.join("work").to_string_lossy().into_owned();
        let new = Request::New {
            chat: CHAT.into(),
            agent: agent.into(),
            folder,
            settings: Settings::default(),
        };
        assert_eq!(self.ask(new), None);
        self.watch();
    }

    pub fn set(&mut self, settings: Settings) {
        let set = Request::Set {
            chat: self.of(),
            settings,
        };
        assert_eq!(self.ask(set), None);
    }

    fn of(&self) -> String {
        self.now().of
    }

    /// Looks at another chat from now on.
    pub fn turn_to(&mut self, chat: &str) {
        self.seen.0.lock().unwrap().of = chat.into();
        self.watch();
    }

    pub fn rewrite(&mut self, instead: &str, id: &str, text: &str) -> Option<Refusal> {
        let message = Message {
            id: id.into(),
            text: text.into(),
            ..Message::default()
        };
        self.ask(Request::Rewrite {
            chat: self.of(),
            instead: instead.into(),
            message,
        })
    }

    pub fn copy(&mut self, chat: &str, before: Option<&str>) -> Option<Refusal> {
        self.ask(Request::Copy {
            chat: chat.into(),
            of: self.of(),
            before: before.map(Into::into),
        })
    }

    pub fn watch(&mut self) {
        assert_eq!(self.ask(Request::Watch { chat: self.of() }), None);
    }

    pub fn send(&mut self, id: &str, text: &str, now: bool) {
        let message = Message {
            id: id.into(),
            text: text.into(),
            ..Message::default()
        };
        let send = Request::Send {
            chat: self.of(),
            message,
            now,
        };
        assert_eq!(self.ask(send), None);
    }

    pub fn stop(&mut self) {
        let turn = self.now().row().turn;
        let stop = Request::Stop {
            chat: self.of(),
            turn,
        };
        assert_eq!(self.ask(stop), None);
    }

    pub fn answer(&mut self, answer: Answer) {
        let ask = self.now().head.asks[0].id.clone();
        let answer = Request::Answer {
            chat: self.of(),
            ask,
            answer,
        };
        assert_eq!(self.ask(answer), None);
    }

    pub fn agents(&self, agent: &str) -> AgentRow {
        let agents = self.now().agents;
        agents.into_iter().find(|a| a.agent == agent).unwrap()
    }

    /// The answer to a message is whole.
    /// The feed update and the sidebar row are separate packets. A short
    /// turn can finish in the same frame as the handoff.
    pub fn answered_by(&self, text: &str, agent: &str) -> Seen {
        self.answered(text);
        self.till(&format!("answer by {agent}"), |s| {
            s.row().agent == agent && s.row().status == Status::Idle
        })
    }

    pub fn answered(&self, text: &str) -> Seen {
        let done = format!("Done: {text}");
        self.till(&done, |s| {
            s.head.status == Status::Idle && s.texts().contains(&done.as_str())
        })
    }
}

#[test]
fn each_first_page_identifies_the_watch_it_answers() {
    let rig = Rig::new("watch-ticket", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    let first = view.calls;
    assert_eq!(view.now().watch, Some(first));
    assert_eq!(
        view.ask(Request::WatchFrom {
            chat: CHAT.into(),
            start: 0
        }),
        None
    );
    assert_eq!(view.now().watch, Some(first + 1));
}

#[test]
fn a_late_packet_only_changes_the_chat_it_names() {
    let mut seen = Seen::watching(CHAT);
    let snapshot = |chat: &str, start| News::Chat {
        chat: chat.into(),
        start,
        items: vec![],
        head: Box::new(Head {
            earlier: true,
            ..Head::default()
        }),
    };
    let update = |chat: &str| News::Update {
        chat: chat.into(),
        update: Box::new(Update {
            head: Some(Head {
                status: Status::Working,
                ..Head::default()
            }),
            ..Update::default()
        }),
    };
    seen.hear(snapshot(CHAT, 10));
    seen.of = "site".into();
    seen.hear(snapshot("site", 20));
    seen.hear(update(CHAT));
    seen.hear(News::Counted {
        chat: CHAT.into(),
        added: 5,
    });
    seen.hear(snapshot(CHAT, 15));
    assert_eq!((seen.start, seen.updates), (20, 0));
    assert!(seen.head.earlier);
    assert_eq!(seen.head.status, Status::Idle);
    seen.hear(News::Counted {
        chat: "site".into(),
        added: 5,
    });
    assert_eq!(seen.start, 25);
    assert!(!seen.head.earlier);
    seen.hear(update("site"));
    assert_eq!((seen.head.status, seen.updates), (Status::Working, 1));
}

impl Seen {
    pub(super) fn watching(chat: &str) -> Self {
        Self {
            of: chat.into(),
            ..Self::default()
        }
    }

    pub(super) fn hear(&mut self, news: News) {
        match news {
            // A client can keep several watches. Only the selected one owns
            // this transcript, including late reads after switching chats.
            News::Chat { ref chat, .. }
            | News::Update { ref chat, .. }
            | News::Counted { ref chat, .. }
            | News::Older { ref chat, .. }
            | News::History { ref chat, .. }
            | News::Outline { ref chat, .. }
            | News::Looked { ref chat, .. }
            | News::Job { ref chat, .. }
                if chat != &self.of => {}
            News::Maintenance(report) => self.maintenance.push(report),
            News::Phone { .. } | News::Created { .. } => {}
            News::Ports(ports) => self.ports.push(ports),
            News::Merge { tag, sides } => self.merges.push((tag, sides)),
            News::StartFailed { chat, problem } => self.failed_starts.push((chat, problem)),
            News::Language { choice } => self.language = Some(choice),
            News::Branches {
                folder,
                trees,
                branches,
            } => self.branches.push((folder, trees, branches)),
            News::Show { chat, path, line } => self.shown.push((chat, path, line)),
            News::Printed { result } => self.outputs.push(result),
            News::Secret(notice) => self.secrets.push(notice),
            News::Reply { to, error } => self.replies.push((to, error)),
            News::Rows {
                revision,
                rows,
                gone,
            } => {
                assert!(revision > self.revision);
                self.revision = revision;
                self.changed_rows = rows.iter().map(|r| r.chat.clone()).collect();
                if self.pages_at_return.is_none()
                    && rows.iter().any(|r| r.chat == self.of && r.live.is_none())
                    && self
                        .rows
                        .iter()
                        .any(|r| r.chat == self.of && r.live.is_some())
                {
                    self.pages_at_return = Some(self.pages);
                }
                self.rows
                    .retain(|r| !gone.contains(&r.chat) && !rows.iter().any(|n| n.chat == r.chat));
                self.rows.extend(rows);
            }
            News::Agent(row) => {
                *self.catalogues.entry(row.agent.clone()).or_default() += 1;
                self.agents.retain(|a| a.agent != row.agent);
                self.agents.push(row);
            }
            News::Chat {
                start,
                items,
                mut head,
                ..
            } => {
                self.watch = head.watch.take();
                self.pages += 1;
                (self.start, self.items, self.head) = (start, items, *head);
            }
            News::Update { mut update, .. } => {
                if let Some(cut) = &mut update.cut {
                    self.start = self.start.min(*cut);
                    *cut -= self.start;
                }
                update.items.retain(|(n, _)| *n >= self.start);
                for (n, _) in &mut update.items {
                    *n -= self.start;
                }
                update.grown.retain(|g| g.place >= self.start);
                for g in &mut update.grown {
                    g.place -= self.start;
                }
                self.updates += 1;
                update.apply(&mut self.items, &mut self.head);
            }
            News::Counted { added, .. } => {
                self.start += added;
                self.head.earlier = false;
            }
            News::Older { items, .. } => self.older = items,
            News::History { ticket, page, .. } => self.history = Some((ticket, page)),
            News::Outline {
                before, prompts, ..
            } => self.outline = Some((before, prompts)),
            News::Looked { words, places, .. } => self.looked = Some((words, places)),
            News::Tools(list) => self.tools.push(list),
            News::Commands {
                folder, commands, ..
            } => self.commands.push((folder, commands)),
            News::Recall { ticket, answer } => self.recall = Some((ticket, answer)),
            News::TitleSuggestion { ticket, result } => {
                self.title_suggestions.push((ticket, result))
            }
            News::Found { words, files, .. } => self.found.push((words, files)),
            News::Lines { words, lines, .. } => self.lines.push((words, lines)),
            News::Work(work) => self.work = *work,
            News::Plans { plans, asking } => (self.plans, self.asks_plans) = (plans, asking),
            News::Tokens { used, models, .. } => {
                self.tokens = used;
                self.model_usage = models;
            }
            News::Past {
                words,
                found,
                looking,
            } => (self.past, self.sought) = (found, Some((words, looking))),
            News::TerminalSessions {
                generation,
                sessions,
            } => self.terminals = Some((generation, sessions)),
            News::Is { asked, chat } => self.is.push((asked, chat)),
            News::Projects(projects) => self.projects = projects,
            News::Moved { .. } => self.moves += 1,
            News::Changes { changes, .. } => self.changes = Some(changes.map(|c| *c)),
            News::Commit { files, .. } => self.commit = files.ok(),
            News::Review { chat, tag, answer } => self.reviews.push((chat, tag, answer)),
            News::Diffs { diffs, .. } => self.diffs.extend(diffs),
            News::Job { text, .. } => self.printed.push(text),
        }
    }

    pub fn row(&self) -> &Row {
        self.rows.iter().find(|r| r.chat == self.of).expect("a row")
    }

    pub fn texts(&self) -> Vec<&str> {
        let text = |i: &'_ Item| matches!(i.body, Body::Text { .. });
        self.items
            .iter()
            .filter(|i| text(i))
            .map(|i| match &i.body {
                Body::Text { text } => text.as_str(),
                _ => unreachable!(),
            })
            .collect()
    }

    pub fn said(&self, id: &str) -> Option<&Said> {
        self.items
            .iter()
            .find(|i| i.id == id)
            .map(|i| match &i.body {
                Body::User(said) => said,
                other => panic!("{other:?}"),
            })
    }

    pub fn steps(&self) -> Vec<&Step> {
        let step = |i: &'_ Item| matches!(i.body, Body::Step(_));
        self.items
            .iter()
            .filter(|i| step(i))
            .map(|i| match &i.body {
                Body::Step(step) => step,
                _ => unreachable!(),
            })
            .collect()
    }

    pub fn problem(&self) -> Option<&Problem> {
        self.items.iter().rev().find_map(|i| match &i.body {
            Body::Error(problem) => Some(problem),
            _ => None,
        })
    }
}
