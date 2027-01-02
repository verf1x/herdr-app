//! Optional, one-time import before a trial starts. Enumerate files only for
//! agents in Kit's lists, never run them or open a socket to the old profile.
use agents::{Agent, Archive};
use anyhow::{Result, ensure};
use client::{Home, create_private};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use talk::{Ended, Item, Settings, Time, Title, snapshot, wire::Row};

type Key = (String, String);

#[derive(Default, Deserialize)]
#[serde(default)]
struct Record {
    agent: String,
    id: String,
    session: Option<String>,
    fork: Option<String>,
    before: Option<serde_json::Value>,
    parent: Option<String>,
    from: Option<String>,
    project: String,
    cwd: String,
    branch: Option<String>,
    title: String,
    named: bool,
    updated: Time,
    created: Time,
    made: Time,
    open: Time,
    closed: Time,
    end: String,
    model: Option<String>,
    effort: Option<String>,
    line: String,
}

impl Record {
    fn key(&self) -> Key {
        (
            self.agent.clone(),
            self.session
                .clone()
                .unwrap_or_else(|| format!("chat:{}", self.id)),
        )
    }
    fn add_history(&mut self, past: Record) {
        if !self.named && !past.title.is_empty() {
            self.title = past.title;
        }
        self.updated = self.updated.max(past.updated);
        self.created = past.created;
        self.branch = self.branch.take().or(past.branch);
        if self.cwd.is_empty() {
            self.cwd = past.cwd;
        }
        if self.project.is_empty() {
            self.project = past.project;
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Selected {
    chat: Option<String>,
    agent: Option<String>,
    session: Option<String>,
}

#[derive(Deserialize)]
struct Choices {
    #[serde(rename = "kit.open")]
    selected: Option<Selected>,
    #[serde(rename = "kit.pins.threads", default)]
    pins: Option<Vec<Record>>,
}

pub struct Total {
    pub rows: usize,
    pub open: usize,
    pub loaded: usize,
}

// Files are never followed through a link. In particular a session ID from
// the list cannot expand into a path. Avoid even opening pipes and devices.
pub(super) fn regular(path: &Path) -> Result<File> {
    let before = path.symlink_metadata()?;
    ensure!(before.is_file() && before.nlink() == 1, "not a record");
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    // SAFETY: geteuid has no arguments or preconditions.
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && (before.dev(), before.ino()) == (meta.dev(), meta.ino())
            && meta.uid() == unsafe { libc::geteuid() },
        "not a local record"
    );
    Ok(file)
}

fn dir(base: &Path, path: &str) -> Result<PathBuf> {
    let mut at = base.to_owned();
    for piece in path.split('/') {
        at.push(piece);
        ensure!(at.symlink_metadata()?.is_dir(), "redirected source");
    }
    Ok(at)
}

fn read<T: serde::de::DeserializeOwned>(path: PathBuf) -> Result<T> {
    let file = regular(&path)?;
    let max = 64 * 1024 * 1024;
    ensure!(file.metadata()?.len() <= max, "oversized list");
    Ok(serde_json::from_reader(BufReader::new(file.take(max)))?)
}

/// The optional second UUID names the rollout, never its conversation.
/// A timestamp cannot itself contain another UUID.
fn codex_session(name: &str) -> Option<&str> {
    let name = name.strip_suffix(".zst").unwrap_or(name);
    let stem = name.strip_prefix("rollout-")?.strip_suffix(".jsonl")?;
    let valid = |id: &str| id.len() == 36 && uuid::Uuid::parse_str(id).is_ok();
    let first = match stem.split_once('_') {
        Some((thread, rollout)) if valid(rollout) => thread,
        Some(_) => return None,
        None => stem,
    };
    let (prefix, thread) = first.split_at_checked(first.len().checked_sub(36)?)?;
    let stamp = prefix.strip_suffix('-')?;
    (!stamp.is_empty() && stamp.len() < 36 && valid(thread)).then_some(thread)
}

fn find(folder: &Path, agent: Agent, depth: u8, wanted: &mut HashMap<Key, Option<PathBuf>>) {
    let Ok(files) = folder.read_dir() else { return };
    for file in files.flatten() {
        let Ok(kind) = file.file_type() else { continue };
        if depth > 0 && kind.is_dir() {
            find(&file.path(), agent, depth - 1, wanted);
        } else if depth == 0 && kind.is_file() {
            let path = file.path();
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let session = match agent {
                Agent::Claude => name.strip_suffix(".jsonl"),
                Agent::Codex => codex_session(name),
                Agent::Acp(_) => None,
            };
            let Some(session) = session else { continue };
            let key = (agent.id().into(), session.to_owned());
            if let std::collections::hash_map::Entry::Occupied(mut entry) = wanted.entry(key) {
                if entry.get().is_some() {
                    // A second record in another folder is ambiguous.
                    // Keep the row but never pick a transcript by readdir order.
                    entry.remove();
                } else {
                    entry.insert(Some(path));
                }
            }
        }
    }
}

fn messages(path: &Path, agent: Agent, session: &str) -> Result<Vec<Item>> {
    let file = regular(path)?;
    // Stop at the observed size even while an agent keeps appending.
    let len = file.metadata()?.len();
    let input = file.take(len);
    if agent == Agent::Codex && path.extension().is_some_and(|s| s == "zst") {
        return compressed(input, session, 256 * 1024 * 1024);
    }
    transcript(input, agent, session)
}

fn compressed(input: impl Read, session: &str, budget: u64) -> Result<Vec<Item>> {
    let mut decoder = zstd::stream::read::Decoder::new(input)?;
    decoder.window_log_max(25)?; // No more than 32 MiB of decoder history.
    // One byte beyond the limit distinguishes an exact fit from a partial
    // record. The decoder must reach the end of every frame successfully.
    let mut decoded = decoder.take(budget + 1);
    let items = transcript(&mut decoded, Agent::Codex, session)?;
    ensure!(decoded.limit() > 0, "oversized compressed session");
    Ok(items)
}

fn transcript(input: impl Read, agent: Agent, session: &str) -> Result<Vec<Item>> {
    // Skip an incomplete last object and oversized lines such as image dumps.
    let mut input = BufReader::with_capacity(128 * 1024, input);
    let mut archive = Archive::default();
    let mut line = Vec::new();
    const MAX: u64 = 32 * 1024 * 1024;
    loop {
        line.clear();
        let size = input.by_ref().take(MAX).read_until(b'\n', &mut line)?;
        if size == 0 {
            break;
        }
        if size as u64 == MAX && !line.ends_with(b"\n") {
            input.skip_until(b'\n')?;
            continue;
        }
        ensure!(
            archive.checked_line(agent, &line, Some(session)),
            "unrelated session"
        );
    }
    Ok(archive.finish())
}

pub fn import(home: &Path, profile: &Path, target: &Home) -> Result<Total> {
    let lock = target.open_lock()?;
    lock.try_lock()?;
    let destination = target.path().join(snapshot::DIR);
    let marker = target.path().join(snapshot::MARKER);
    ensure!(
        !target.journal().try_exists()? && !destination.try_exists()? && !marker.try_exists()?,
        "expected a new trial"
    );
    let now = jiff::Timestamp::now().as_millisecond() as Time;
    let kit = dir(home, ".local/state/herdr-kit")?;
    let chats: Vec<Record> = read(kit.join("chats.json"))?;
    let sessions: Vec<Record> = read(kit.join("sessions.json"))?;
    let choices: Choices = read(profile.join("shared.json"))?;
    let mut records = BTreeMap::<Key, Record>::new();
    for chat in chats {
        records.insert(chat.key(), chat);
    }
    for past in sessions {
        match records.entry(past.key()) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(past);
            }
            std::collections::btree_map::Entry::Occupied(mut found) => {
                found.get_mut().add_history(past)
            }
        }
    }
    let mut pins = HashMap::new();
    for (n, pin) in choices.pins.into_iter().flatten().enumerate() {
        pins.insert(pin.key(), n as Time + 1);
        records.entry(pin.key()).or_insert(pin);
    }
    let mut wanted: HashMap<Key, Option<PathBuf>> =
        records.keys().map(|k| (k.clone(), None)).collect();
    let mut local = HashMap::new();
    for r in records.values() {
        if !r.id.is_empty() {
            // Older chat lists may reuse a local id. Do not lose one of
            // the rows or attach its children to an unrelated conversation.
            local
                .entry(r.id.clone())
                .and_modify(|id| *id = None)
                .or_insert_with(|| Some(new_id()));
        }
        if let Some(fork) = &r.fork {
            wanted.insert((r.agent.clone(), fork.clone()), None);
        }
    }
    for (path, agent, depth) in [
        (".claude/projects", Agent::Claude, 1),
        (".codex/sessions", Agent::Codex, 3),
        (".codex/archived_sessions", Agent::Codex, 0),
    ] {
        if let Ok(folder) = dir(home, path) {
            find(&folder, agent, depth, &mut wanted);
        }
    }
    let mut index = snapshot::Index {
        at: now,
        ..snapshot::Index::default()
    };
    let mut total = Total {
        rows: records.len(),
        loaded: 0,
        open: 0,
    };
    let temp = tempfile::Builder::new()
        .prefix("import-")
        .tempdir_in(target.path())?;
    for (key, r) in records {
        let unique = local.get(&r.id).and_then(Option::as_ref);
        let chat = unique.cloned().unwrap_or_else(new_id);
        let selected = choices.selected.as_ref().is_some_and(|s| {
            unique.is_some() && s.chat.as_ref().is_some_and(|c| !c.is_empty() && c == &r.id)
                || s.session.is_some()
                    && s.session == r.session
                    && s.agent.as_ref() == Some(&r.agent)
        });
        if selected {
            index.selected = Some(chat.clone());
        }
        let pinned = pins.get(&key).copied().unwrap_or_default();
        let updated = r.updated.max(r.made).max(r.created);
        let mut opened = if r.closed == 0 { r.open } else { 0 };
        if opened == 0 && (pinned > 0 || selected) {
            opened = updated.max(1);
        }
        total.open += usize::from(opened > 0);

        // A copy with no turn of its own can display the source. Never
        // display later turns for a copy cut before a particular message.
        let source = match (&r.session, &r.fork, &r.before) {
            (None, Some(fork), None) => (r.agent.clone(), fork.clone()),
            _ => key,
        };
        let items = wanted
            .get(&source)
            .and_then(Option::as_ref)
            .and_then(|path| messages(path, Agent::find(&r.agent)?, &source.1).ok())
            .unwrap_or_default();
        if !items.is_empty() {
            total.loaded += 1;
        }
        create_private(&temp.path().join(&chat), &serde_json::to_vec(&items)?)?;
        let title = if r.named {
            r.title
        } else {
            talk::neat(&r.title)
        };
        let title = if title.is_empty() {
            Title::None
        } else {
            Title::Words(title)
        };
        index.rows.push(Row {
            chat,
            agent: r.agent,
            title,
            folder: r.cwd,
            project: r.project,
            branch: r.branch,
            parent: r.parent.and_then(|id| local.get(&id)?.clone()),
            handoff_from: r.from.and_then(|id| local.get(&id)?.clone()),
            settings: Settings {
                model: r.model,
                effort: r.effort,
                ..Default::default()
            },
            line: talk::clip(&r.line, 300),
            opened,
            pinned,
            updated,
            ended: match r.end.as_str() {
                "ok" => Ended::Done,
                "stopped" => Ended::Stopped,
                "error" => Ended::Broken,
                _ => Ended::No,
            },
            ..Row::default()
        });
    }
    create_private(
        &temp.path().join(snapshot::INDEX),
        &serde_json::to_vec(&index)?,
    )?;
    fs::rename(temp.path(), &destination)?;
    create_private(&marker, b"1")?;
    Ok(total)
}

fn new_id() -> String {
    format!("{}{}", snapshot::PREFIX, uuid::Uuid::new_v4().simple())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::symlink;

    struct Example {
        home: tempfile::TempDir,
        profile: PathBuf,
        kit: PathBuf,
        target: Home,
    }
    impl Example {
        fn new() -> Result<Self> {
            let home = tempfile::tempdir()?;
            let profile = home.path().join(".config/shop");
            let kit = home.path().join(".local/state/herdr-kit");
            let target = Home::at(home.path().join("trial"))?;
            fs::create_dir_all(&profile)?;
            fs::create_dir_all(&kit)?;
            fs::write(kit.join("sessions.json"), "[]")?;
            fs::write(kit.join("chats.json"), "[]")?;
            fs::write(
                profile.join("shared.json"),
                r#"{"kit.open":null,"kit.pins.threads":null}"#,
            )?;
            Ok(Self {
                home,
                profile,
                kit,
                target,
            })
        }
        fn run(&self) -> Result<Total> {
            import(self.home.path(), &self.profile, &self.target)
        }
    }

    #[test]
    fn list_and_chat_share_a_read_only_copy_even_when_busy() -> Result<()> {
        let demo = Example::new()?;
        let source = demo.home.path();
        let other = "00000000-0000-4000-8000-000000000001";
        let sessions = json!([
            {"session":"running","agent":"claude","cwd":"/shop","project":"/shop","title":"Old title","updated":80,"live":{"busy":true}},
            {"session":other,"agent":"codex","project":"/site","title":"Site","updated":50,"branch":"fix"}
        ]);
        fs::write(demo.kit.join("sessions.json"), sessions.to_string())?;
        let chats = json!([
            {"id":"private-id","session":"running","agent":"claude","title":"Cart","named":true,"updated":71,"open":64,"queue":["private"],"end":"working"},
            {"id":"another","fork":"running","agent":"claude","title":"Copy","open":74,"parent":"private-id"},
            {"id":"missing","session":"absent","agent":"claude","open":50,"closed":51,"title":"Missing"}
        ]);
        fs::write(demo.kit.join("chats.json"), chats.to_string())?;
        fs::write(demo.profile.join("shared.json"),json!({"kit.open":{"chat":"private-id"},"kit.pins.threads":[{"agent":"codex","session":other}],"kit.drafts":{"private-id":"private"}}).to_string())?;
        let dir = source.join(".claude/projects/shop");
        fs::create_dir_all(&dir)?;
        let line =
            b"{\"type\":\"user\",\"message\":{\"content\":\"Order\"}}\n{\"type\":\"assistant\"";
        fs::write(dir.join("running.jsonl"), line)?;
        fs::write(dir.join("unrelated.jsonl"), b"private")?;
        let codex = source.join(".codex/sessions/2026/01/01");
        fs::create_dir_all(&codex)?;
        fs::write(
            codex.join(format!("rollout-at-{other}.jsonl")),
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"Site"}}"#,
        )?;
        let total = demo.run()?;
        assert_eq!((total.rows, total.open, total.loaded), (4, 3, 3));
        assert!(demo.run().is_err());
        assert!(!demo.target.journal().exists());
        assert_eq!(fs::read(dir.join("running.jsonl"))?, line);
        assert_eq!(
            fs::read_to_string(demo.kit.join("chats.json"))?,
            chats.to_string()
        );
        let target = demo.target.path().join(snapshot::DIR);
        let index: snapshot::Index = read(target.join(snapshot::INDEX))?;
        let row = index
            .rows
            .iter()
            .find(|r| Some(&r.chat) == index.selected.as_ref())
            .unwrap();
        assert_eq!(row.title, Title::Words("Cart".into()));
        assert_eq!(row.updated, 80);
        assert_eq!(row.folder, "/shop");
        assert_eq!(row.status, talk::Status::Idle);
        assert!(
            index
                .rows
                .iter()
                .any(|r| r.parent.as_ref() == Some(&row.chat))
        );
        assert!(
            index
                .rows
                .iter()
                .any(|r| r.opened == 0 && r.title == Title::Words("Missing".into()))
        );
        assert!(
            index
                .rows
                .iter()
                .any(|r| r.pinned > 0 && r.branch.as_deref() == Some("fix"))
        );
        for row in &index.rows {
            assert!(snapshot::is_view(&row.chat));
            assert!(row.session.is_none() && row.live.is_none() && row.terminal.is_none());
            let items: Vec<Item> = read(target.join(&row.chat))?;
            assert_eq!(items.len(), usize::from(row.opened > 0));
        }
        for f in target.read_dir()? {
            let f = f?;
            let text = fs::read_to_string(f.path())?;
            assert_eq!(f.metadata()?.mode() & 0o077, 0);
            assert!(
                !text.contains("private") && !text.contains("running") && !text.contains(other)
            );
        }
        Ok(())
    }

    #[test]
    fn a_mixed_codex_record_imports_only_the_turns_that_remain() -> Result<()> {
        let demo = Example::new()?;
        let session = "00000000-0000-4000-8000-000000000002";
        fs::write(
            demo.kit.join("chats.json"),
            json!([{"id":"shop","agent":"codex","session":session,"open":2}]).to_string(),
        )?;
        let dir = demo.home.path().join(".codex/sessions/2026/01/01");
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("rollout-at-{session}.jsonl"));
        let source = r#"{"type":"event_msg","payload":{"type":"task_started"}}
{"type":"event_msg","payload":{"type":"user_message","message":"Check cart"}}
{"type":"event_msg","payload":{"type":"agent_message","message":"Cart ready"}}
{"type":"event_msg","payload":{"type":"task_complete"}}
{"type":"event_msg","payload":{"type":"turn_started"}}
{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","content":"private"}}}
{"type":"event_msg","payload":{"type":"thread_rolled_back","num_turns":1}}
{"type":"event_msg","payload":{"type":"turn_started"}}
{"type":"response_item","payload":{"type":"message","role":"user","content":"private"}}
{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","content":"Check site"}}}
{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"AgentMessage","text":"Site ready"}}}
{"type":"event_msg","payload":{"type":"thread_rolled_back""#;
        fs::write(&path, source)?;
        assert_eq!(demo.run()?.loaded, 1);
        assert_eq!(fs::read_to_string(path)?, source);
        let target = demo.target.path().join(snapshot::DIR);
        let index: snapshot::Index = read(target.join(snapshot::INDEX))?;
        let items: Vec<Item> = read(target.join(&index.rows[0].chat))?;
        assert!(!serde_json::to_string(&items)?.contains("private"));
        let words = items
            .iter()
            .map(|item| match &item.body {
                talk::Body::User(said) => said.text.as_str(),
                talk::Body::Text { text } => text.as_str(),
                _ => panic!("unexpected snapshot item"),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            words,
            ["Check cart", "Cart ready", "Check site", "Site ready"]
        );
        Ok(())
    }

    #[test]
    fn a_rollout_id_must_never_identify_a_different_thread() -> Result<()> {
        let dual = format!("{}_{}", key(1), key(2));
        let invalid = format!("{}_broken_{}", key(1), key(4));
        let ambiguous = format!("{}-{}", key(1), key(6));
        let mut joined = record(5, "private");
        joined.extend(record(1, "private"));
        let imported = codex_records(
            &[1, 2, 3, 4, 5, 6],
            [
                (rollout(ACTIVE, &dual), record(1, "Cart")),
                (rollout(ACTIVE, &key(3)), record(1, "private")),
                (rollout(ACTIVE, &invalid), record(4, "private")),
                (rollout(ACTIVE, &key(5)), joined),
                (rollout(ACTIVE, &ambiguous), record(6, "private")),
            ],
        )?;
        assert_eq!(imported[&1], ["Cart"]);
        for id in 2..=6 {
            assert!(imported[&id].is_empty());
        }
        Ok(())
    }

    #[test]
    fn archived_codex_sessions_are_flat_and_duplicates_are_ambiguous() -> Result<()> {
        let imported = codex_records(
            &[1, 2, 3],
            [
                (rollout(ARCHIVED, &key(1)), record(1, "Site")),
                (rollout(ACTIVE, &key(2)), record(2, "private")),
                (rollout(ARCHIVED, &key(2)), record(2, "private")),
                (
                    rollout("archived_sessions/extra", &key(3)),
                    record(3, "private"),
                ),
            ],
        )?;
        assert_eq!(imported[&1], ["Site"]);
        assert!(imported[&2].is_empty() && imported[&3].is_empty());
        Ok(())
    }

    #[test]
    fn a_compressed_record_must_fit_as_a_whole_across_all_frames() -> Result<()> {
        let line = record(1, "Cart");
        let limit = line.len() as u64;
        let mut frames = zstd::encode_all(line.as_slice(), 1)?;
        assert_eq!(compressed(frames.as_slice(), &key(1), limit)?.len(), 1);
        frames.extend(zstd::encode_all(line.as_slice(), 1)?);
        assert!(compressed(frames.as_slice(), &key(1), limit).is_err());
        frames.pop();
        assert!(compressed(frames.as_slice(), &key(1), 2 * limit).is_err());
        Ok(())
    }

    #[test]
    fn compressed_codex_records_must_be_complete_and_match_their_thread() -> Result<()> {
        let dual = format!("{}_{}", key(2), key(3));
        let path = |folder, id: &str| format!("{}.zst", rollout(folder, id));
        let compress = |id, words| zstd::encode_all(record(id, words).as_slice(), 1);
        let mut cut = compress(5, "private")?;
        cut.pop();
        let imported = codex_records(
            &[1, 2, 3, 4, 5, 6, 7],
            [
                (path(ACTIVE, &key(1)), compress(1, "Cart")?),
                (path(ARCHIVED, &dual), compress(2, "Site")?),
                (path(ARCHIVED, &key(4)), b"broken".to_vec()),
                (path(ACTIVE, &key(5)), cut),
                (path(ACTIVE, &key(6)), compress(3, "private")?),
                (path(ACTIVE, &key(7)), compress(7, "private")?),
                (rollout(ACTIVE, &key(7)), record(7, "private")),
            ],
        )?;
        assert_eq!(imported[&1], ["Cart"]);
        assert_eq!(imported[&2], ["Site"]);
        for id in 3..=7 {
            assert!(imported[&id].is_empty());
        }
        Ok(())
    }

    const ACTIVE: &str = "sessions/2026/01/01";
    const ARCHIVED: &str = "archived_sessions";

    fn key(n: u8) -> String {
        format!("00000000-0000-4000-8000-{n:012}")
    }

    fn rollout(folder: &str, id: &str) -> String {
        format!("{folder}/rollout-2026-01-01T10-00-00-{id}.jsonl")
    }

    fn record(id: u8, words: &str) -> Vec<u8> {
        let meta = json!({"type":"session_meta","payload":{"id":key(id),"history_base":"private"}});
        let message = json!({"type":"event_msg","payload":{"type":"user_message","message":words}});
        format!("{meta}\n{message}\n").into_bytes()
    }

    fn codex_records(
        ids: &[u8],
        files: impl IntoIterator<Item = (String, Vec<u8>)>,
    ) -> Result<BTreeMap<u8, Vec<String>>> {
        let demo = Example::new()?;
        let rows: Vec<_> = ids
            .iter()
            .map(|&id| json!({"id":key(id),"agent":"codex","session":key(id),"open":id}))
            .collect();
        fs::write(demo.kit.join("chats.json"), serde_json::to_vec(&rows)?)?;
        for (name, data) in files {
            let path = demo.home.path().join(".codex").join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, data)?;
        }
        assert_eq!(demo.run()?.rows, ids.len());
        let target = demo.target.path().join(snapshot::DIR);
        let index: snapshot::Index = read(target.join(snapshot::INDEX))?;
        let mut result = BTreeMap::new();
        for row in index.rows {
            let items: Vec<Item> = read(target.join(row.chat))?;
            assert!(!serde_json::to_string(&items)?.contains("private"));
            let text = items
                .into_iter()
                .map(|item| match item.body {
                    talk::Body::User(said) => said.text,
                    _ => panic!("unexpected snapshot item"),
                })
                .collect();
            result.insert(row.opened as u8, text);
        }
        Ok(result)
    }

    #[test]
    fn duplicate_names_and_hard_links_cannot_substitute_another_transcript() -> Result<()> {
        let demo = Example::new()?;
        let source = demo.home.path();
        let private = source.join("other");
        fs::write(
            &private,
            r#"{"type":"user","message":{"content":"unrelated"}}"#,
        )?;
        for name in ["shop", "site"] {
            let folder = source.join(".claude/projects").join(name);
            fs::create_dir_all(&folder)?;
            fs::copy(&private, folder.join("duplicate.jsonl"))?;
        }
        fs::hard_link(&private, source.join(".claude/projects/shop/link.jsonl"))?;
        let list = json!([
            {"id":"one","agent":"claude","session":"duplicate","open":1,"cwd":"/Volumes/backup/shop"},
            {"id":"one","agent":"claude","session":"link","open":2,"cwd":"/Volumes/backup/site"},
            {"id":"two","agent":"claude","session":"missing","parent":"one","open":3}
        ]).to_string();
        fs::write(demo.kit.join("chats.json"), &list)?;
        let result = demo.run()?;
        assert_eq!((result.rows, result.open, result.loaded), (3, 3, 0));
        let target = demo.target.path().join(snapshot::DIR);
        let index: snapshot::Index = read(target.join(snapshot::INDEX))?;
        assert_eq!(index.rows.len(), 3);
        assert!(index.rows.iter().all(|r| r.parent.is_none()));
        assert!(
            index
                .rows
                .iter()
                .any(|r| r.folder == "/Volumes/backup/shop")
        );
        assert!(
            index
                .rows
                .iter()
                .any(|r| r.folder == "/Volumes/backup/site")
        );
        for row in &index.rows {
            assert_eq!(fs::read(target.join(&row.chat))?, b"[]");
        }
        assert_eq!(fs::read_to_string(demo.kit.join("chats.json"))?, list);
        assert!(demo.target.path().join(snapshot::MARKER).is_file());
        assert_eq!(fs::metadata(&private)?.nlink(), 2);
        Ok(())
    }

    #[test]
    fn no_redirected_files_or_live_trial() -> Result<()> {
        let demo = Example::new()?;
        let source = demo.home.path();
        let dir = source.join(".claude/projects/shop");
        fs::create_dir_all(&dir)?;
        let private = source.join("other");
        fs::write(
            &private,
            r#"{"type":"user","message":{"content":"private"}}"#,
        )?;
        symlink(&private, dir.join("session.jsonl"))?;
        fs::write(
            demo.kit.join("chats.json"),
            json!([{"id":"test","session":"session","agent":"claude","open":2}]).to_string(),
        )?;
        let lock = demo.target.open_lock()?;
        lock.try_lock()?;
        assert!(demo.run().is_err());
        // A process another test is starting can still hold a copy of the handle.
        lock.unlock()?;
        assert_eq!(demo.run()?.loaded, 0);

        let busy = Example::new()?;
        fs::write(busy.target.journal(), "in use")?;
        assert!(busy.run().is_err());
        assert_eq!(fs::read_to_string(busy.target.journal())?, "in use");
        let redirected = Example::new()?;
        fs::remove_file(redirected.kit.join("chats.json"))?;
        symlink(private, redirected.kit.join("chats.json"))?;
        assert!(redirected.run().is_err());
        assert!(!redirected.target.path().join(snapshot::DIR).exists());
        Ok(())
    }
}
