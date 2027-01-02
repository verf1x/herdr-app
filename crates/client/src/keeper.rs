use crate::{Home, local::Stream};
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};
use talk::wire::{Call, News, Opening, Refusal, Request, VERSION};
mod pending;
use pending::Pending;

/// How long a started engine may take to answer before the person hears of it.
const START: Duration = Duration::from_secs(3);
/// A cold start is usually ready in a few milliseconds. After losing a
/// connection leave time for the previous engine to let go of its lock.
const SOON: Duration = Duration::from_millis(15);
const RETRY: Duration = Duration::from_millis(300);
const LONGEST: Duration = Duration::from_secs(10);

fn later(wait: Duration) -> Duration {
    (wait * 2).min(LONGEST)
}
/// The number of what the keeper asks by itself. Nobody waits for the reply.
const OWN: u64 = 0;
/// What the log of the engine may hold before it begins anew.
const LOG: u64 = 1 << 20;

/// What the engine says, and whether there is one.
#[derive(Clone, Debug, PartialEq)]
pub enum Word {
    News(News),
    /// The engine answers. All rows and the watched chats come anew after it.
    Here,
    /// There is none, and why. It is looked for all the time.
    Away(String),
}

enum In {
    Asked(Call, Option<Opening>, Instant),
    /// From the connection of this number.
    Told(u64, News),
    Lost(u64),
    /// The program wants it no more.
    Close,
}

/// A connection to the engine that starts it when there is none and comes back
/// when it is gone. For a submission that might have reached the engine,
/// keep only the request for its receipt, even if the write was partial.
pub struct Client {
    to_keeper: Sender<In>,
    last: AtomicU64,
}

impl Client {
    /// `heard` is called on a thread of its own, in the order of the words.
    pub fn new(
        home: Home,
        start: impl Fn() -> Result<()> + Send + 'static,
        heard: impl Fn(Word) + Send + 'static,
    ) -> Self {
        Self::connect(home, start, heard, Mode::Automatic)
    }

    /// The desktop manages its visible subscriptions explicitly. Viewing
    /// still names the one conversation which owns input and private forms.
    pub fn window(
        home: Home,
        start: impl Fn() -> Result<()> + Send + 'static,
        heard: impl Fn(Word) + Send + 'static,
    ) -> Self {
        Self::connect(home, start, heard, Mode::Window)
    }

    fn connect(
        home: Home,
        start: impl Fn() -> Result<()> + Send + 'static,
        heard: impl Fn(Word) + Send + 'static,
        mode: Mode,
    ) -> Self {
        let (to_keeper, inbox) = mpsc::channel();
        let keeper = Keeper {
            home,
            start: Box::new(start),
            heard: Box::new(heard),
            to_me: to_keeper.clone(),
            asked: VecDeque::new(),
            opening: Vec::new(),
            created: None,
            probe: u64::MAX,
            watched: BTreeMap::new(),
            mode,
            number: 0,
            here: false,
            retry: RETRY,
        };
        thread::spawn(move || keeper.run(&inbox));
        Self {
            to_keeper,
            last: AtomicU64::new(OWN),
        }
    }

    /// The number that [`News::Reply`] will name.
    pub fn ask(&self, request: Request) -> u64 {
        self.ask_at(request, None)
    }

    /// Keep a desktop submission tied to the opening seen by its caller,
    /// even if the keeper has already received a later list.
    pub fn ask_at(&self, request: Request, target: Option<Opening>) -> u64 {
        let id = self.last.fetch_add(1, Relaxed) + 1;
        let _ = self
            .to_keeper
            .send(In::Asked(Call { id, request }, target, Instant::now()));
        id
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.to_keeper.send(In::Close);
    }
}

/// A subscription and its anchor, retained across connections.
#[derive(Default)]
struct Follow {
    /// Renew the same subscription until its owner explicitly replaces it.
    ticket: u64,
    start: Option<usize>,
    paused: bool,
}

impl Follow {
    fn resume(&self, id: &str) -> Call {
        let chat = id.to_owned();
        let request = match self.start {
            Some(start) => Request::WatchFrom { chat, start },
            None => Request::Watch { chat },
        };
        Call {
            id: self.ticket,
            request,
        }
    }
}

#[derive(PartialEq)]
enum Mode {
    Automatic,
    Window,
}

struct Keeper {
    home: Home,
    start: Box<dyn Fn() -> Result<()> + Send>,
    heard: Box<dyn Fn(Word) + Send>,
    to_me: Sender<In>,
    asked: VecDeque<Pending>,
    /// The catalogue and rows precede the reply to Hello.
    opening: Vec<News>,
    created: Option<String>,
    probe: u64,
    watched: BTreeMap<String, Follow>,
    mode: Mode,
    /// Of the connection, for the late words of the one before.
    number: u64,
    /// It has said something: one that is just ending can still be connected to.
    here: bool,
    retry: Duration,
}

impl Keeper {
    fn run(mut self, inbox: &Receiver<In>) {
        let Some(mut stream) = self.connect(inbox) else {
            return;
        };
        let mut due = Instant::now() + START;
        loop {
            let input = self.next(inbox, &mut stream, due);
            let goes_on = match input {
                In::Asked(call, target, start) => {
                    if !self.here && !can_wait(&call, &self.heard) {
                        continue;
                    }
                    let mut changes = self.remember(call, target, start);
                    if !self.here || self.asked.back().unwrap().expired(Instant::now()).is_some() {
                        continue;
                    }
                    let request = self.asked.back_mut().unwrap().packet(
                        self.number,
                        &mut self.probe,
                        Instant::now(),
                    );
                    if changes.is_empty() {
                        stream.write_all(&request).is_ok()
                    } else {
                        changes.extend(request);
                        stream.write_all(&changes).is_ok()
                    }
                }
                In::Told(n, news) if n == self.number => self.told(news, &mut stream),
                In::Lost(n) if n == self.number => false,
                In::Told(..) | In::Lost(_) => true,
                In::Close => {
                    let _ = stream.shutdown(Shutdown::Both);
                    return;
                }
            };
            if !goes_on {
                self.asked
                    .retain(|pending| can_wait(&pending.call, &self.heard));
                let _ = stream.shutdown(Shutdown::Both);
                if self.here {
                    // The window must stop accepting new sends before the
                    // backoff, even when the very first restart succeeds.
                    let lost = std::io::Error::from(std::io::ErrorKind::ConnectionReset);
                    (self.heard)(Word::Away(lost.to_string()));
                    self.here = false;
                    self.retry = RETRY;
                }
                if !self.wait(inbox, self.retry) {
                    return;
                }
                self.retry = later(self.retry);
                match self.connect(inbox) {
                    Some(new) => {
                        stream = new;
                        due = Instant::now() + START;
                    }
                    None => return,
                }
            }
        }
    }

    /// Count through startup, lost probes and reconnect backoff. Idle
    /// connections have no deadline and do not wake up periodically.
    fn expire(&mut self, now: Instant) -> Option<Instant> {
        self.asked.retain(|pending| {
            let Some(error) = pending.expired(now) else {
                return true;
            };
            (self.heard)(Word::News(News::Reply {
                to: pending.call.id,
                error: Some(error),
            }));
            false
        });
        self.asked.iter().filter_map(|p| p.deadline).min()
    }

    fn next(&mut self, inbox: &Receiver<In>, stream: &mut Stream, greeting: Instant) -> In {
        loop {
            let now = Instant::now();
            let deadline = self.expire(now);
            let next = if self.here {
                self.asked.iter().filter_map(Pending::next_check).min()
            } else {
                Some(greeting)
            };
            let Some(at) = deadline.into_iter().chain(next).min() else {
                return inbox.recv().unwrap_or(In::Close);
            };
            if at > now {
                match inbox.recv_timeout(at - now) {
                    Ok(input) => return input,
                    Err(RecvTimeoutError::Disconnected) => return In::Close,
                    Err(RecvTimeoutError::Timeout) => continue,
                }
            }
            if !self.here {
                let log = self.home.path().join("engine.log");
                (self.heard)(Word::Away(format!(
                    "{} – {}",
                    std::io::Error::from(std::io::ErrorKind::TimedOut),
                    log.display()
                )));
                return In::Lost(self.number);
            }
            for pending in &mut self.asked {
                if pending.next_check().is_some_and(|t| t <= now) {
                    let bytes = pending.packet(self.number, &mut self.probe, now);
                    if stream.write_all(&bytes).is_err() {
                        return In::Lost(self.number);
                    }
                }
            }
        }
    }

    fn remember(&mut self, call: Call, target: Option<Opening>, start: Instant) -> Vec<u8> {
        let mut changes = Vec::new();
        let mut pending = Pending::new(call, target, start);
        match &pending.call.request {
            Request::Viewing { chat } if self.mode == Mode::Automatic => {
                for (id, follow) in &mut self.watched {
                    let pause = chat.as_ref() != Some(id);
                    if follow.paused != pause {
                        follow.paused = pause;
                        let subscription = if pause {
                            Call {
                                id: OWN,
                                request: Request::Unwatch { chat: id.clone() },
                            }
                        } else {
                            follow.resume(id)
                        };
                        changes.extend(line(&subscription));
                    }
                }
            }
            // What is watched is asked for anew on every connection.
            Request::Watch { chat } => {
                let follow = self.watched.entry(chat.clone()).or_default();
                follow.ticket = pending.call.id;
                follow.paused = false;
            }
            Request::WatchFrom { chat, start } => {
                self.watched.insert(
                    chat.clone(),
                    Follow {
                        ticket: pending.call.id,
                        start: Some(*start),
                        paused: false,
                    },
                );
            }
            Request::Unwatch { chat } => {
                self.watched.remove(chat);
                if self.created.as_ref() == Some(chat) {
                    self.created = None;
                }
            }
            _ => {}
        }
        if let Some(chat) = pending.call.request.closing() {
            if self.created.as_deref() == Some(chat) {
                self.created = None;
            }
            pending.closing_watch = self.watched.get(chat).map(|w| (chat.to_owned(), w.ticket));
        }
        self.asked.push_back(pending);
        changes
    }

    /// Whether the connection goes on.
    fn told(&mut self, news: News, stream: &mut Stream) -> bool {
        if !self.here {
            return match news {
                News::Reply {
                    to: OWN,
                    error: None,
                } => self.ready(stream).is_ok(),
                News::Reply {
                    to: OWN,
                    error: Some(error),
                } => {
                    if error == Refusal::Version {
                        // Only request handover. Never expose a queued write to this engine.
                        let _ = stream.write_all(&line(&Call {
                            id: OWN,
                            request: Request::Leave,
                        }));
                    }
                    false
                }
                News::Reply { .. } => true,
                _ => {
                    self.opening.push(news);
                    true
                }
            };
        }
        match &news {
            News::Chat {
                chat, start, head, ..
            } => {
                let Some(follow) = self.watched.get_mut(chat).filter(|f| !f.paused) else {
                    return true;
                };
                if head.watch.is_some_and(|ticket| ticket != follow.ticket) {
                    // A late first page cannot change the point we resume from.
                    return true;
                }
                follow.start = Some(*start);
            }
            News::Update { chat, .. } | News::Counted { chat, .. }
                if self.watched.get(chat).is_none_or(|f| f.paused) =>
            {
                return true;
            }
            News::Counted { chat, added } => {
                if let Some(place) = self.watched.get_mut(chat).and_then(|w| w.start.as_mut()) {
                    *place = place.saturating_add(*added);
                }
            }
            News::Older { chat, start, .. } => {
                if let Some(place) = self.watched.get_mut(chat).filter(|f| !f.paused) {
                    place.start = Some(*start);
                }
            }
            _ => {}
        }
        if let News::Created {
            to,
            opening,
            original,
        } = news
        {
            // A probe has a connection-local number. The window knows
            // only the original New or Copy ticket, even on reconnect.
            if let Some(pending) = self.asked.iter().find(|p| p.answers(self.number, to)) {
                (self.heard)(Word::News(News::Created {
                    to: pending.call.id,
                    opening,
                    original,
                }));
            }
            return true;
        }
        let News::Reply { to, error } = news else {
            (self.heard)(Word::News(news));
            return true;
        };
        if to == OWN {
            return true;
        }
        let place = self.asked.iter().position(|p| p.answers(self.number, to));
        let Some(pending) = place.and_then(|n| self.asked.remove(n)) else {
            return true;
        };
        let reconnected = pending.reconnected(self.number);
        let call = pending.call;
        let error = match (&call.request, error) {
            // Only our own immediately preceding creation makes a repeated
            // New harmless. Another window's thread must remain a refusal.
            (_, Some(Refusal::Exists))
                if self.mode == Mode::Automatic
                    && pending.creating.is_some()
                    && self.created == pending.creating =>
            {
                None
            }
            (Request::Receipt { .. }, Some(Refusal::Unknown | Refusal::Version))
                if to != call.id =>
            {
                Some(Refusal::Unconfirmed)
            }
            _ => error,
        };
        if error.is_none() && pending.creating.is_some() {
            self.created = pending.creating;
        }
        (self.heard)(Word::News(News::Reply { to: call.id, error }));
        if error.is_none()
            && let Some((chat, ticket)) = pending.closing_watch
            && self.watched.get(&chat).is_some_and(|w| w.ticket == ticket)
        {
            let follow = self.watched.remove(&chat).expect("same ticket");
            // A reconnect may already have resumed this ticket on the
            // new socket before its receipt arrived on that socket.
            if reconnected && !follow.paused {
                return stream
                    .write_all(&line(&Call {
                        id: OWN,
                        request: Request::Unwatch { chat },
                    }))
                    .is_ok();
            }
        }
        true
    }

    /// Looks for the engine, starts it, and tells it all that has no answer.
    fn connect(&mut self, inbox: &Receiver<In>) -> Option<Stream> {
        let mut began = Instant::now();
        let mut started = false;
        let mut away = String::new();
        let mut pause = SOON;
        loop {
            match self.greet() {
                Ok(stream) => return Some(stream),
                Err(_) if !started => {
                    started = true;
                    if let Err(error) = (self.start)() {
                        away = self.away(away, format!("{error:#}"));
                        pause = RETRY;
                    }
                }
                Err(error) if began.elapsed() >= START => {
                    // It may have ended because another one was still there.
                    (began, started) = (Instant::now(), false);
                    // Why it did not start says more than that nobody answers.
                    if away.is_empty() {
                        let log = self.home.path().join("engine.log");
                        away = self.away(away, format!("{error:#} – {}", log.display()));
                        pause = RETRY;
                    }
                }
                Err(_) => {}
            }
            let wait = if away.is_empty() {
                pause.min(START.saturating_sub(began.elapsed()))
            } else {
                pause
            };
            if !self.wait(inbox, wait) {
                return None;
            }
            pause = if away.is_empty() {
                later(pause).min(RETRY)
            } else {
                later(pause)
            };
        }
    }

    /// New requests do not shorten the pause or postpone the next attempt.
    fn wait(&mut self, inbox: &Receiver<In>, duration: Duration) -> bool {
        let until = Instant::now() + duration;
        loop {
            let now = Instant::now();
            let wake = self.expire(now).unwrap_or(until).min(until);
            if now >= until {
                break;
            }
            match inbox.recv_timeout(wake - now) {
                Ok(In::Asked(call, target, start)) if can_wait(&call, &self.heard) => {
                    self.remember(call, target, start);
                }
                Ok(In::Close) | Err(RecvTimeoutError::Disconnected) => return false,
                Err(RecvTimeoutError::Timeout) => continue,
                _ => {}
            }
        }
        true
    }

    /// Says once why there is no engine.
    fn away(&self, before: String, why: String) -> String {
        if before != why {
            (self.heard)(Word::Away(why.clone()));
        }
        why
    }

    fn ready(&mut self, stream: &mut Stream) -> std::io::Result<()> {
        self.here = true;
        (self.heard)(Word::Here);
        for news in self.opening.drain(..) {
            (self.heard)(Word::News(news));
        }
        self.asked.retain(|pending| {
            !matches!(
                pending.call.request,
                Request::Watch { .. } | Request::WatchFrom { .. } | Request::History { .. }
            )
        });
        // Do not turn the later calls into probes until their own write.
        for pending in &mut self.asked {
            let now = Instant::now();
            if pending.expired(now).is_none() {
                let bytes = pending.packet(self.number, &mut self.probe, now);
                stream.write_all(&bytes)?;
            }
        }
        // After the rest: a chat may be one it has not heard of yet.
        for (chat, follow) in self.watched.iter().filter(|(_, f)| !f.paused) {
            stream.write_all(&line(&follow.resume(chat)))?;
        }
        Ok(())
    }

    fn greet(&mut self) -> Result<Stream> {
        let mut stream = crate::connect(self.home.engine()?)?;
        stream.set_write_timeout(Some(START))?;
        self.number += 1;
        let hello = Request::Hello { version: VERSION };
        self.opening.clear();
        self.created = None;
        let lines = line(&Call {
            id: OWN,
            request: hello,
        });
        let read = stream.try_clone()?;
        stream.write_all(&lines)?;
        self.here = false;
        let (to_me, n) = (self.to_me.clone(), self.number);
        thread::spawn(move || {
            let mut input = BufReader::new(read);
            let mut line = vec![];
            while matches!(input.read_until(b'\n', &mut line), Ok(1..)) {
                // One of a newer engine that this side does not know.
                if let Ok(news) = serde_json::from_slice(&line)
                    && to_me.send(In::Told(n, news)).is_err()
                {
                    return;
                }
                line.clear();
            }
            let _ = to_me.send(In::Lost(n));
        });
        Ok(stream)
    }
}

/// A command waiting before the greeting is as unsafe to replay as one
/// that lost its connection after a write. Complete it on this connection.
fn can_wait(call: &Call, heard: &dyn Fn(Word)) -> bool {
    if !matches!(
        call.request,
        Request::Kit { .. }
            | Request::Close { .. }
            | Request::StopAndClose { .. }
            | Request::CloseIf { .. }
            | Request::ResumeInterrupted { .. }
            | Request::JoinQueue { .. }
            | Request::SendEarly { .. }
            | Request::Goal { .. }
            | Request::AnswerFiles { .. }
            | Request::Secret { .. }
            | Request::SuggestTitle { .. }
            | Request::RenameIf { .. }
            | Request::ContinueAfterLimit { .. }
            | Request::UseReset { .. }
            | Request::WorkSettings { .. }
            | Request::Ports { .. }
            | Request::StopLarge { .. }
            | Request::Review {
                action: talk::review::Action::Apply { .. }
                    | talk::review::Action::Preview { .. }
                    | talk::review::Action::Rewind { .. }
                    | talk::review::Action::RewindApply { .. },
                ..
            }
    ) {
        return true;
    }
    heard(Word::News(News::Reply {
        to: call.id,
        error: Some(Refusal::Restarting),
    }));
    false
}

fn line(call: &impl serde::Serialize) -> Vec<u8> {
    let mut line = serde_json::to_vec(call).expect("plain data");
    line.push(b'\n');
    line
}

#[cfg(unix)]
fn engine_log(home: &Home) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let log = home.path().join("engine.log");
    let fresh = log.metadata().is_ok_and(|m| m.len() > LOG);
    Ok(File::options()
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .create(true)
        .append(!fresh)
        .write(true)
        .truncate(fresh)
        .open(log)?)
}

#[cfg(windows)]
fn engine_log(home: &Home) -> Result<File> {
    use std::io::{Seek, SeekFrom};
    let mut log = crate::private::open_rw(&home.path().join("engine.log"))?;
    if log.metadata()?.len() > LOG {
        log.set_len(0)?;
    } else {
        log.seek(SeekFrom::End(0))?;
    }
    Ok(log)
}

/// Starts the engine so that it outlives this program, unless the profile
/// already has an engine owner.
pub fn start_engine(program: &Path, home: &Home) -> Result<()> {
    // Reserve the launch before probing the owner. The child may take
    // longer than START even to reach its own lock on a cold machine.
    let launch = match crate::home::Writer::take(home.open_start_lock()?) {
        Ok(guard) => guard,
        Err(std::fs::TryLockError::WouldBlock) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    // Startup takes the lock before the socket is ready. A retry in that
    // interval should wait for the owner instead of spawning a contender.
    match crate::home::Writer::take(home.open_lock()?) {
        Ok(probe) => drop(probe),
        Err(std::fs::TryLockError::WouldBlock) => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    let log = engine_log(home)?;
    let mut command = Command::new(program);
    crate::background(&mut command)
        .arg("engine")
        .env("HERDR_NATIVE_HOME", home.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    // The terminal this program was started from may close.
    #[cfg(unix)]
    unsafe {
        command.pre_exec(|| {
            // A launch from an agent must never inherit its cleanup session.
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        })
    };
    let mut engine = command
        .spawn()
        .with_context(|| format!("{}", program.display()))?;
    // Do not return while the child is still between spawn and ownership.
    // If the launching client exits in that gap, its reservation disappears
    // and a second client can start a contender beside the live child.
    let till = Instant::now() + START;
    loop {
        match home.open_lock()?.try_lock() {
            Ok(()) => {
                if let Some(status) = engine.try_wait()? {
                    bail!("engine exited before taking ownership: {status}");
                }
            }
            Err(std::fs::TryLockError::WouldBlock) => break,
            Err(error) => return Err(error.into()),
        }
        if Instant::now() >= till {
            let _ = engine.kill();
            let _ = engine.wait();
            bail!("engine did not take ownership before startup timeout");
        }
        thread::sleep(SOON);
    }
    // Somebody has to hear of its end, or it stays in the list of processes.
    thread::spawn(move || {
        let _ = engine.wait();
        drop(launch);
    });
    Ok(())
}

#[test]
fn the_private_log_starts_over_only_above_one_mib() {
    #[cfg(unix)]
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = std::env::temp_dir().join(format!("hn-log-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let home = Home::at(root.join("private")).unwrap();
    let file = engine_log(&home).unwrap();
    #[cfg(unix)]
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o077, 0);
    file.set_len(LOG).unwrap();
    engine_log(&home).unwrap().write_all(b"x").unwrap();
    assert_eq!(file.metadata().unwrap().len(), LOG + 1);
    engine_log(&home).unwrap().write_all(b"new").unwrap();
    let log = home.path().join("engine.log");
    assert_eq!(std::fs::read(&log).unwrap(), b"new");
    drop(file);
    std::fs::remove_file(&log).unwrap();
    #[cfg(unix)]
    {
        symlink(home.journal(), log).unwrap();
        assert!(engine_log(&home).is_err());
        assert!(!home.journal().exists());
    }
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn reconnect_delay_has_a_ceiling() {
    let delays = std::iter::successors(Some(RETRY), |wait| Some(later(*wait)))
        .take(8)
        .map(|d| d.as_millis())
        .collect::<Vec<_>>();
    assert_eq!(delays, [300, 600, 1200, 2400, 4800, 9600, 10000, 10000]);
}

#[test]
fn reconnect_does_not_repeat_a_work_setting_a_continuation_or_a_stop() {
    use talk::wire::Interrupted;
    let target = talk::naming::Target::new(&talk::wire::Row {
        chat: "a".into(),
        folder: "/w/shop".into(),
        ..Default::default()
    })
    .unwrap();
    for request in [
        Request::Secret {
            ticket: "t".into(),
            step: talk::secrets::Step::Claim,
        },
        Request::SuggestTitle {
            ticket: 3,
            proposal: Box::new(talk::naming::Proposal {
                target: target.clone(),
                model: "small".into(),
                subject: "Shop".into(),
                style: String::new(),
            }),
        },
        Request::RenameIf {
            expected: Box::new(target),
            name: "Shop".into(),
        },
        Request::JoinQueue {
            chat: "shop".into(),
            turn: 1,
            expected: vec![],
            ticket: "one".into(),
            to: Box::new(talk::dispatch::Destination::from(
                &talk::wire::Row::default(),
            )),
        },
        Request::Goal {
            chat: "shop".into(),
            expected: Box::new(talk::goal::Target::new(&talk::wire::Row::default(), None)),
            action: talk::goal::Action::Resume,
        },
        Request::AnswerFiles {
            chat: "shop".into(),
            reply: Box::new(talk::answer_files::WithFiles {
                expected: talk::answer_files::Target {
                    chat: "shop".into(),
                    opened: 1,
                    turn: 2,
                    to: talk::dispatch::Destination::from(&talk::wire::Row::default()),
                    ask: talk::Ask {
                        id: "q".into(),
                        from: None,
                        what: talk::AskWhat::Questions { questions: vec![] },
                    },
                },
                answers: Default::default(),
                files: Default::default(),
            }),
        },
        Request::SendEarly {
            chat: "shop".into(),
            message: "one".into(),
        },
        Request::UseReset { offer: [7; 16] },
        Request::WorkSettings {
            before: Default::default(),
            after: Default::default(),
        },
        Request::Ports {
            chat: "shop".into(),
            turn: 1,
            tag: 4,
        },
        Request::StopLarge {
            chat: "shop".into(),
            token: "once".into(),
        },
        Request::ContinueAfterLimit {
            chat: "shop".into(),
            expected: Box::new(Interrupted {
                agent: "codex".into(),
                session: "one".into(),
                turn: 1,
                updated: 1,
                settings: Default::default(),
            }),
            until: Some(5_000),
            russian: false,
        },
    ] {
        let reply = std::cell::Cell::new(false);
        assert!(!can_wait(&Call { id: 3, request }, &|word| {
            assert!(matches!(
                word,
                Word::News(News::Reply {
                    to: 3,
                    error: Some(Refusal::Restarting)
                })
            ));
            assert!(!reply.replace(true));
        }));
        assert!(reply.get());
    }
}

#[test]
fn start_engine_waits_for_the_owner_of_a_starting_profile() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = Home::at(dir.path().join("profile"))?;
    let owner = crate::home::Writer::take(home.open_lock()?)?;
    let program = dir.path().join("unused-engine");

    // The owner took the lock but has not opened the socket or announced readiness.
    start_engine(&program, &home)?;
    assert!(!home.path().join("engine.log").exists());

    // A cold profile still attempts the spawn and reports a missing binary.
    drop(owner);
    assert!(start_engine(&program, &home).is_err());
    Ok(())
}
