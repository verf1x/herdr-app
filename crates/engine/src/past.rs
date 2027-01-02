//! All past conversations on this computer: one list for the search and for the
//! projects a person works in. A file that has not changed is never read twice,
//! not even by the next engine.

pub(crate) mod earlier;
pub(crate) mod terminals;
use crate::codex_reads::Reads;
use agents::{Agent, Card, Opened};
use anyhow::{Result, anyhow};
use client::place;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};
use talk::{Event, Past, Sought, Time, base};

/// A failed or slow refresh can delay the next request, but only a successful
/// answer extends the lifetime of the last session list.
#[derive(Default)]
pub(crate) struct AcpList {
    pub asked: Option<Instant>,
    loaded: Option<Instant>,
}

impl AcpList {
    pub fn received(&mut self, now: Instant) {
        self.asked = Some(now);
        self.loaded = Some(now);
    }

    pub fn recently_asked(&self, now: Instant) -> bool {
        self.asked
            .is_some_and(|at| now.duration_since(at) < Duration::from_secs(60))
    }

    pub fn expired(&self, now: Instant) -> bool {
        self.loaded
            .is_some_and(|at| now.duration_since(at) >= Duration::from_secs(3600))
    }
}

/// Files are read by so many at once.
const HANDS: usize = 4;
/// Of an agent that has to be asked for its conversations.
const MOST: usize = 1_000;
/// Told for one search.
const FOUND: usize = 60;
/// A project stays among those in use for so long.
pub const LATELY: Time = 14 * 24 * 3600 * 1000;
/// Where scripts and tests run agents: no projects.
const SCRATCH: [&str; 5] = [
    "/tmp/",
    "/private/tmp/",
    "/private/var/",
    "/var/folders/",
    "/var/tmp/",
];

/// What is known from the times before.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    #[serde(skip)]
    loaded: bool,
    /// By the file: when it was changed, how long it was, what it says.
    files: HashMap<PathBuf, (u64, u64, Option<Card>)>,
    /// Of the agents that are asked.
    asked: BTreeMap<String, Vec<Past>>,
}

impl Known {
    /// What an engine before this one knew.
    pub fn load(&mut self, file: &Path) {
        if !self.loaded {
            let kept = std::fs::read(file).ok();
            let kept = kept.and_then(|k| serde_json::from_slice(&k).ok());
            *self = kept.unwrap_or_default();
            self.loaded = true;
        }
    }

    /// It can be made anew at any time: a loss is no harm.
    fn save(&self, file: &Path) {
        let kept = serde_json::to_vec(self).expect("plain data");
        if let Err(e) = client::replace_private(file, &kept) {
            eprintln!("{}: {e}", file.display());
        }
    }

    /// The conversations of an agent as they were known last.
    pub fn list(&self, agent: Agent, ours: &HashSet<String>) -> Vec<Past> {
        match agent.keeps_files() {
            true => {
                let all = self.files.iter();
                let cards = all.filter_map(|(f, (at, _, card))| Some((f, *at, card.as_ref()?)));
                listed(agent, cards, ours)
            }
            false => self.asked.get(agent.id()).cloned().unwrap_or_default(),
        }
    }
}

/// Reads what has changed since. Blocks: not for the thread of the engine.
pub fn read(
    known: &Mutex<Known>,
    keep: &Path,
    agent: Agent,
    ours: &HashSet<String>,
    reads: &Reads,
) -> Vec<Past> {
    let known = || known.lock().expect("no panic with it held");
    if agent.keeps_files() {
        let files = agent.records().map(|r| files(&r)).unwrap_or_default();
        let stale: Vec<_> = {
            let known = known();
            let same = |f: &&(PathBuf, u64, u64)| {
                known
                    .files
                    .get(&f.0)
                    .is_some_and(|k| (k.0, k.1) == (f.1, f.2))
            };
            files.iter().filter(|f| !same(f)).cloned().collect()
        };
        let cards = cards(agent, &stale);
        let mut known = known();
        let there: HashSet<&PathBuf> = files.iter().map(|f| &f.0).collect();
        let had = known.files.len();
        known.files.retain(|f, _| there.contains(f));
        let changed = had != known.files.len() || !stale.is_empty();
        for ((file, at, size), card) in stale.into_iter().zip(cards) {
            known.files.insert(file, (at, size, card));
        }
        if changed {
            known.save(keep);
        }
        return known.list(agent, ours);
    }
    match ask(agent, reads) {
        Ok(list) => {
            let mut known = known();
            if known.asked.get(agent.id()) != Some(&list) {
                known.asked.insert(agent.id().to_owned(), list.clone());
                known.save(keep);
            }
            list
        }
        Err(e) => {
            eprintln!("{} past: {e:#}", agent.id());
            known().list(agent, ours)
        }
    }
}

/// The files of conversations, not those of sub-agents.
fn files(folder: &Path) -> Vec<(PathBuf, u64, u64)> {
    let projects = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let inside = projects.filter_map(|p| std::fs::read_dir(p.path()).ok());
    let file = |entry: std::fs::DirEntry| {
        let path = entry.path();
        let name = path.file_name()?.to_str()?;
        if !name.ends_with(".jsonl") || name.starts_with("agent-") {
            return None;
        }
        let about = entry.metadata().ok()?;
        let at = about.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some((path, at.as_millis() as u64, about.len()))
    };
    inside.flatten().flatten().filter_map(file).collect()
}

fn cards(agent: Agent, files: &[(PathBuf, u64, u64)]) -> Vec<Option<Card>> {
    let (next, all) = (AtomicUsize::new(0), Mutex::new(vec![None; files.len()]));
    thread::scope(|scope| {
        for _ in 0..HANDS.min(files.len()) {
            scope.spawn(|| {
                loop {
                    let n = next.fetch_add(1, Relaxed);
                    let Some(file) = files.get(n) else { return };
                    let card = agent.card(&file.0);
                    all.lock().expect("no panic with it held")[n] = card;
                }
            });
        }
    });
    all.into_inner().expect("no panic with it held")
}

fn listed<'a>(
    agent: Agent,
    cards: impl Iterator<Item = (&'a PathBuf, u64, &'a Card)>,
    ours: &HashSet<String>,
) -> Vec<Past> {
    let one = |(file, at, card): (&PathBuf, u64, &Card)| {
        let session = file.file_stem()?.to_str()?;
        card.is_talk(ours.contains(session)).then(|| Past {
            agent: agent.id().into(),
            session: session.into(),
            folder: card.folder.clone(),
            title: card.title.clone(),
            branch: card.branch.clone(),
            updated: at,
            ..Past::default()
        })
    };
    cards.filter_map(one).collect()
}

fn ask(agent: Agent, reads: &Reads) -> Result<Vec<Past>> {
    if crate::programs::find(agent.id()).is_none() {
        return Ok(vec![]);
    }
    let read = reads.begin();
    let mut reply = read.first(agent.asks_past())?;
    let mut all = vec![];
    loop {
        let told = agent
            .listed(&reply)
            .ok_or_else(|| anyhow!("unexpected list reply"))?;
        let (more, older) = told.map_err(|e| anyhow!(e))?;
        let some = !more.is_empty();
        all.extend(more);
        match older.filter(|_| some && all.len() < MOST) {
            Some(from) => reply = read.send(agent.asks_older(&from))?,
            None => return Ok(all),
        }
    }
}

/// A conversation as it was, and how long its file is.
pub fn conversation(
    agent: Agent,
    session: &str,
    reads: &Reads,
) -> Result<(Vec<(Time, Event)>, u64)> {
    if agent.keeps_files() {
        let record = earlier::Record::file(session, false)?;
        return Ok((record.events, record.size));
    }
    let reply = reads.begin().first(agent.asks_one(session))?;
    let told = agent
        .told(&reply)
        .ok_or_else(|| anyhow!("unexpected history reply"))?;
    Ok((told.map_err(|e| anyhow!(e))?, 0))
}

/// Another program has it open and lives.
pub fn opened() -> Vec<Opened> {
    let all = Agent::PRIMARY.into_iter().flat_map(Agent::opened);
    #[cfg(unix)]
    let live = all.filter(|o| unsafe { libc::kill(o.pid as i32, 0) } == 0);
    #[cfg(windows)]
    let live = all.filter(|o| crate::kin::alive(o.pid));
    live.collect()
}

/// A chat of this app, open or closed.
#[derive(Clone, Debug, Default)]
pub struct Ours {
    pub past: Past,
    /// Every name it had: it is found by each.
    pub names: Vec<String>,
    pub previous: Vec<String>,
    pub cleared: Vec<(String, String)>,
    pub parts: Vec<(String, String)>,
    pub closed_with: Option<String>,
    /// Its agent runs here.
    pub runs: bool,
}

/// The projects of folders, looked up once each.
#[derive(Default)]
pub struct Projects(HashMap<String, (String, bool)>);

impl Projects {
    /// The project, and whether it is one: it is there, and not for scratch.
    fn of(&mut self, folder: &str) -> &(String, bool) {
        self.0.entry(folder.to_owned()).or_insert_with(|| {
            let project = place::project(folder);
            // One that lives in such a place itself has its projects there.
            let home = crate::wsl::agent_home().unwrap_or_default();
            let is_scratch = |s: &&&str| project.starts_with(**s) && !home.starts_with(**s);
            let scratch = SCRATCH.iter().any(|s| is_scratch(&s)) || project == "/tmp";
            let is = !scratch && Path::new(&project).is_dir();
            (project, is)
        })
    }
}

/// Everything of the agents, and what this app knows better: newest first, a
/// conversation once.
pub fn merge(
    agents: impl Iterator<Item = Past>,
    ours: Vec<Ours>,
    opened: &[Opened],
    projects: &mut Projects,
) -> Vec<Ours> {
    let cleared: HashSet<_> = ours
        .iter()
        .flat_map(|o| o.cleared.iter().cloned())
        .collect();
    let earlier = ours
        .iter()
        .flat_map(|o| o.parts.iter().cloned())
        .collect::<HashSet<_>>();
    let mut by_session = HashMap::<_, Vec<Ours>>::new();
    for one in ours {
        let key = (one.past.agent.clone(), one.past.session.clone());
        by_session.entry(key).or_default().push(one);
    }
    let mut seen = HashSet::new();
    let mut all: Vec<Ours> = vec![];
    for mut past in agents {
        if let Some(guest) = client::wsl::current() {
            if past.folder.starts_with('/') && !past.folder.starts_with("//") {
                let Some(host) = guest.paths.windows(&past.folder) else {
                    continue;
                };
                past.folder = host;
            } else if guest.paths.from_windows(&past.folder).is_none() {
                continue;
            }
        }
        #[cfg(windows)]
        {
            past.folder = place::wire(Path::new(&past.folder));
        }
        let key = (past.agent.clone(), past.session.clone());
        if earlier.contains(&key) || !seen.insert(key.clone()) {
            continue;
        }
        let here = by_session.get_mut(&key).and_then(Vec::pop);
        let (project, is) = projects.of(&past.folder);
        if !is && here.is_none() && !cleared.contains(&key) {
            continue;
        }
        past.project = project.clone();
        let mut one = here.unwrap_or_default();
        one.names.push(past.title.clone());
        // One of ours was renamed, or named by us.
        if !one.past.title.is_empty() {
            past.title = one.past.title.clone();
        }
        past.updated = past.updated.max(one.past.updated);
        past.chat = one.past.chat.take();
        one.past = past;
        all.push(one);
    }
    for mut one in by_session.into_values().flatten() {
        #[cfg(windows)]
        {
            one.past.folder = place::wire(Path::new(&one.past.folder));
        }
        one.past.project = projects.of(&one.past.folder).0.clone();
        all.push(one);
    }
    for one in all.iter_mut().filter(|o| !o.runs) {
        let open = opened
            .iter()
            .find(|o| o.agent.id() == one.past.agent && o.session == one.past.session);
        if let Some(open) = open {
            one.past.live = Some(open.live.clone());
            if let Some(name) = open.name.clone().filter(|_| one.past.chat.is_none()) {
                one.names.push(std::mem::replace(&mut one.past.title, name));
            }
        }
    }
    all.sort_by_key(|one| std::cmp::Reverse(one.past.updated));
    all
}

pub fn find(all: &[Ours], words: &str) -> Vec<Past> {
    let sought = Sought::new(words);
    let fits = |o: &&Ours| {
        let mut texts = vec![&o.past.title[..], base(&o.past.project)];
        texts.extend(o.names.iter().chain(&o.previous).map(String::as_str));
        texts.extend(o.parts.iter().map(|(_, id)| id.as_str()));
        texts.extend(o.past.chat.as_deref());
        texts.push(&o.past.session);
        sought.in_any(&texts)
    };
    let found = all.iter().filter(fits).take(FOUND);
    found.map(|o| o.past.clone()).collect()
}

/// Where the person has worked lately, the newest first.
pub fn used(all: &[Ours], projects: &mut Projects, now: Time) -> Vec<(String, Time)> {
    let mut seen = HashSet::new();
    let late = all.iter().map(|o| &o.past);
    let late = late.take_while(|p| now.saturating_sub(p.updated) < LATELY);
    late.filter(|p| seen.insert(p.project.clone()) && projects.of(&p.folder).1)
        .map(|p| (p.project.clone(), p.updated))
        .collect()
}

#[test]
fn acp_search_reuses_an_answer_for_a_minute_and_expires_it_after_an_hour() {
    let mut list = AcpList::default();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    assert!(!list.recently_asked(start));
    list.received(start);
    assert!(list.recently_asked(at(59_999)));
    assert!(!list.recently_asked(at(60_000)));
    list.asked = Some(at(3_599_000));
    assert!(!list.expired(at(3_599_999)));
    assert!(list.recently_asked(at(3_600_000)) && list.expired(at(3_600_000)));
    list.received(at(3_602_000));
    assert!(!list.expired(at(3_602_000)));
    assert!(list.recently_asked(at(3_661_999)));
    assert!(!list.recently_asked(at(3_662_000)));
}
