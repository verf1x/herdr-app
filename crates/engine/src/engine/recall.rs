//! Read saved prompts on a separate, read-only connection. A client
//! holds at most one current search, even if a large journal takes time.

use super::Engine;
use anyhow::{Result, ensure};
use rusqlite::{Connection, InterruptHandle, OpenFlags, OptionalExtension, params};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, Mutex};
use talk::prompts::{own_words, single_line};
use talk::recall::{Answer, Hit, Key, Query};
use talk::wire::News;
use talk::{Item, Sought};

const RESULTS: usize = 60;

#[derive(Default)]
pub(super) struct Searches(BTreeMap<u64, (u64, Arc<Search>)>);

impl Searches {
    pub(super) fn cancel(&mut self, client: u64, ticket: Option<u64>) {
        if let Some((id, _)) = self.0.get(&client)
            && ticket.is_none_or(|t| t == *id)
            && let Some((_, search)) = self.0.remove(&client)
        {
            search.cancel();
        }
    }
}

#[derive(Default)]
struct Search(Mutex<State>);

#[derive(Default)]
enum State {
    #[default]
    Starting,
    Reading(InterruptHandle),
    Cancelled,
}

impl Engine {
    pub(super) fn recall(&mut self, client: u64, ticket: u64, query: Query) {
        if query == Query::Cancel {
            self.recalls.cancel(client, Some(ticket));
            return;
        }
        self.recalls.cancel(client, None);
        let work = Arc::new(Search::default());
        self.recalls.0.insert(client, (ticket, work.clone()));
        let path = self.home.journal();
        self.aside(client, move |tell| {
            let answer = work.read(&path, query).unwrap_or(Answer::Unavailable);
            if !work.cancelled() {
                tell(News::Recall { ticket, answer });
            }
        });
    }
}

impl Search {
    fn cancel(&self) {
        let old = std::mem::replace(&mut *self.0.lock().unwrap(), State::Cancelled);
        if let State::Reading(handle) = old {
            handle.interrupt();
        }
    }

    fn cancelled(&self) -> bool {
        matches!(*self.0.lock().unwrap(), State::Cancelled)
    }

    fn read(&self, path: &Path, query: Query) -> Result<Answer> {
        let mut db = crate::journal::connection(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        {
            let mut state = self.0.lock().unwrap();
            ensure!(!matches!(*state, State::Cancelled));
            *state = State::Reading(db.get_interrupt_handle());
        }
        // The labels and their messages have to come from the same commit.
        let snapshot = db.transaction()?;
        match query {
            Query::Cancel => Ok(Answer::Unavailable),
            Query::Read(key) => read_one(&snapshot, &key),
            Query::Search(words) => self.find(&snapshot, &words),
        }
    }

    fn find(&self, db: &Connection, words: &str) -> Result<Answer> {
        let wanted = Sought::new(words);
        let mut latest = BTreeMap::new();
        // Writer::item writes compact Serde JSON. Leave large tool bodies
        // in SQLite and still check the decoded variant before using a row.
        let mut messages = db.prepare(
            r#"SELECT chat, place, CAST(data AS BLOB) FROM items
               WHERE place>=0 AND instr(data, '"is":"user"')>0"#,
        )?;
        let mut rows = messages.query([])?;
        while let Some(row) = rows.next()? {
            ensure!(!self.cancelled());
            let Ok(item) = serde_json::from_slice::<Item>(row.get_ref(2)?.as_blob()?) else {
                continue;
            };
            let place = usize::try_from(row.get::<_, i64>(1)?)?;
            let Some(text) = own_words(&item) else {
                continue;
            };
            if !wanted.in_any(&[text]) {
                continue;
            }
            let chat = row.get::<_, String>(0)?;
            let key = (item.at, chat, place);
            if latest.len() >= RESULTS {
                if latest
                    .first_key_value()
                    .is_some_and(|(first, _)| *first > key)
                {
                    continue;
                }
                latest.pop_first();
            }
            latest.insert(
                key,
                (
                    item.id.clone(),
                    revision(text),
                    preview(text, words, &wanted),
                ),
            );
        }

        let mut hits = Vec::with_capacity(latest.len());
        let mut labels = db.prepare("SELECT CAST(data AS BLOB) FROM chats WHERE id=?1")?;
        for ((at, chat, place), (id, revision, preview)) in latest.into_iter().rev() {
            let source = labels
                .query_row([&chat], |row| {
                    Ok(serde_json::from_slice::<Source>(row.get_ref(0)?.as_blob()?).ok())
                })
                .optional()?
                .flatten();
            let Some(source) = source else { continue };
            let title = if source.name.is_empty() {
                source.title
            } else {
                source.name
            };
            hits.push(Hit {
                key: Key {
                    chat,
                    place,
                    id,
                    at,
                    revision,
                },
                preview,
                title: single_line(&title, 80),
                folder: source.folder,
                agent: source.agent,
            });
        }
        Ok(Answer::Hits(hits))
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Source {
    name: String,
    title: String,
    folder: String,
    agent: String,
}

fn revision(text: &str) -> u64 {
    let mut stamp = DefaultHasher::new();
    text.hash(&mut stamp);
    stamp.finish()
}

fn preview(text: &str, words: &str, wanted: &Sought) -> String {
    let first = single_line(text, 200);
    if wanted.in_any(&[&first]) {
        return first;
    }
    let Some(word) = words.split_whitespace().next() else {
        return first;
    };
    let lower = text.to_lowercase();
    let Some(at) = lower.find(&word.to_lowercase()) else {
        return first;
    };
    let skip = lower[..at].chars().count().saturating_sub(60);
    match text.char_indices().nth(skip) {
        Some((start, _)) if start > 0 => format!("…{}", single_line(&text[start..], 199)),
        _ => first,
    }
}

fn read_one(db: &Connection, key: &Key) -> Result<Answer> {
    let mut query =
        db.prepare("SELECT CAST(data AS BLOB) FROM items WHERE chat=?1 AND place=?2")?;
    let mut messages = query.query(params![key.chat, i64::try_from(key.place)?])?;
    if let Some(row) = messages.next()? {
        let item: Item = serde_json::from_slice(row.get_ref(0)?.as_blob()?)?;
        if item.id == key.id
            && item.at == key.at
            && let Some(text) = own_words(&item)
            && revision(text) == key.revision
        {
            return Ok(Answer::Text(text.to_owned()));
        }
    }
    Ok(Answer::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::Journal;
    use serde_json::json;
    use talk::{Body, Reached, Said};

    fn said(n: u64, text: &str) -> Item {
        Item {
            id: format!("u-{n}"),
            at: n,
            end: None,
            over: false,
            body: Body::User(Said {
                transition: None,
                text: text.into(),
                files: vec!["/w/shop/private.txt".into()],
                mid: false,
                reached: Reached::Taken,
                turn: None,
            }),
        }
    }

    fn find(path: &Path, words: &str) -> Vec<Hit> {
        let Answer::Hits(hits) = Search::default()
            .read(path, Query::Search(words.into()))
            .unwrap()
        else {
            panic!("no results")
        };
        hits
    }

    #[test]
    fn recall_only_lists_own_words_including_closed_threads_and_checks_edits_beyond_the_preview() {
        let dir = tempfile::tempdir().unwrap();
        let home = client::Home::at(dir.path().join("home")).unwrap();
        let path = home.journal();
        let mut writer = Journal::open(&path).unwrap();
        let long = format!("{}\nКупи молоко\n", "слово ".repeat(120));
        writer
            .save(|db| {
                db.chat(
                    "a",
                    &json!({"agent":"one", "folder":"/w/shop", "name":"shop"}),
                )?;
                db.item("a", 0, &said(1, "Молоко"))?;
                db.item("a", 1, &said(2, " "))?;
                db.item(
                    "a",
                    2,
                    &said(3, r#"<thread kind="handoff">Молоко</thread>"#),
                )?;
                db.item(
                    "a",
                    3,
                    &Item {
                        body: Body::Text {
                            text: "молоко".into(),
                        },
                        ..said(4, "ignored")
                    },
                )?;
                db.closed(
                    "b",
                    &json!({"agent":"two", "folder":"/w/site", "title":"site"}),
                    6,
                )?;
                db.item("b", 0, &said(5, &long))
            })
            .unwrap();
        let all = find(&path, "");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].title, "site");
        assert_eq!(all[1].title, "shop");
        assert!(all[0].preview.chars().count() <= 201);
        assert!(!all[0].preview.contains("молоко"));
        let hits = find(&path, "МОЛОКО купи");
        assert_eq!(hits.len(), 1);
        assert!(hits[0].preview.contains("Купи молоко"));
        assert!(
            !serde_json::to_string(&hits)
                .unwrap()
                .contains("private.txt")
        );
        let read = || {
            Search::default()
                .read(&path, Query::Read(hits[0].key.clone()))
                .unwrap()
        };
        assert_eq!(read(), Answer::Text(long.clone()));
        assert!(writer.closed::<serde_json::Value>("b").is_ok());
        writer
            .save(|db| db.item("b", 0, &said(5, &(long + "Edited."))))
            .unwrap();
        assert_eq!(read(), Answer::Unavailable);
        writer.remove("b").unwrap();
        assert_eq!(read(), Answer::Unavailable);
    }

    #[test]
    fn recall_limits_newest_matches_after_filtering_and_cancels_only_its_client_and_ticket() {
        let dir = tempfile::tempdir().unwrap();
        let home = client::Home::at(dir.path().join("home")).unwrap();
        let path = home.journal();
        let mut writer = Journal::open(&path).unwrap();
        writer
            .save(|db| {
                for chat in ["a", "z"] {
                    db.chat(chat, &json!({}))?;
                    for n in 0..55 {
                        let at = if chat == "a" { 100 + n } else { n };
                        db.item(chat, n as usize, &said(at, &format!("note {at}.")))?;
                    }
                }
                Ok(())
            })
            .unwrap();
        let hits = find(&path, "");
        assert_eq!(hits.len(), RESULTS);
        assert_eq!(hits.first().unwrap().key.at, 154);
        assert_eq!(hits.last().unwrap().key.at, 50);
        assert_eq!(find(&path, "note 0.").last().unwrap().key.at, 0);

        let mut searches = Searches::default();
        let work = Arc::new(Search::default());
        searches.0.insert(1, (5, work.clone()));
        searches.cancel(2, None);
        searches.cancel(1, Some(4));
        assert!(!work.cancelled());
        searches.cancel(1, Some(5));
        assert!(work.cancelled());
        assert!(work.read(&path, Query::Search(String::new())).is_err());
    }
}
