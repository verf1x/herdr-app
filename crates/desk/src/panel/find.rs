//! Search the selected comparison in its displayed file order. Reuse open
//! diffs. For closed ones, keep only the matching line numbers after reading
//! a small batch. A search must not expand, colour or retain the whole tree.
use super::{Checkout, Diff, Key, Model, Request, Scope, Section, Wanted};
use gpui::Context;
use std::rc::Rc;
use talk::{How, Mark};

const BATCH: usize = 4;
const PAGE: usize = 100;
const LIMIT: usize = 4096;

#[derive(Clone)]
pub(crate) struct Hit {
    pub key: Rc<Key>,
    pub line: Option<usize>,
}

pub(crate) struct Find {
    words: String,
    next: (usize, usize),
    left: usize,
    waiting: Vec<(Key, String)>,
    hits: Vec<Hit>,
    at: usize,
    pub more: bool,
    pub done: bool,
    pub cut: bool,
}

impl Find {
    fn new(words: String) -> Self {
        Self {
            words,
            next: (0, 0),
            left: PAGE,
            waiting: vec![],
            hits: vec![],
            at: 0,
            more: false,
            done: false,
            cut: false,
        }
    }

    pub fn hit(&self) -> Option<&Hit> {
        self.hits.get(self.at)
    }

    pub fn count(&self) -> (usize, usize) {
        (
            if self.hits.is_empty() { 0 } else { self.at + 1 },
            self.hits.len(),
        )
    }

    fn collect(&mut self, key: Key, diff: &Diff) {
        if self.hits.len() >= LIMIT {
            self.cut = true;
            return;
        }
        let key = Rc::new(key);
        if key.1.to_lowercase().contains(&self.words) {
            self.hits.push(Hit {
                key: key.clone(),
                line: None,
            });
        }
        for (line, row) in diff.lines.iter().enumerate() {
            if self.hits.len() >= LIMIT {
                self.cut = true;
                break;
            }
            if row.mark != Mark::Gap && row.text.to_lowercase().contains(&self.words) {
                self.hits.push(Hit {
                    key: key.clone(),
                    line: Some(line),
                });
            }
        }
        self.cut |= diff.cut;
    }

    fn file(&self, sections: &[Section]) -> Option<Key> {
        let (s, f) = self.next;
        let section = sections.get(s)?;
        section.files.get(f).map(|_| section.key(f))
    }
}

impl Checkout {
    pub(crate) fn found(&self) -> Option<&Hit> {
        self.find.as_ref()?.hit()
    }

    pub(super) fn restart_search(&mut self) {
        if let Some(search) = self.find.take() {
            self.find = Some(Find::new(search.words));
        }
    }

    pub(super) fn scanned(&mut self, key: &Key, version: &str, diff: &Diff) {
        let Some(find) = &mut self.find else { return };
        if let Some(i) = find
            .waiting
            .iter()
            .position(|(k, v)| k == key && v == version)
        {
            find.waiting.remove(i);
            let first = find.hits.is_empty();
            find.collect(key.clone(), diff);
            if first && !find.hits.is_empty() {
                self.show_hit();
            }
        }
    }

    /// Show the selected match even under a collapsed directory or an
    /// automatically folded long file. Other folds keep their state.
    fn show_hit(&mut self) {
        let Some(key) = self.found().map(|h| (*h.key).clone()) else {
            return;
        };
        self.closed.retain(|(scope, dir)| {
            scope != &key.0
                || !key
                    .1
                    .strip_prefix(dir.trim_end_matches('/'))
                    .is_some_and(|rest| rest.starts_with('/'))
        });
        self.active = Some(key.clone());
        self.before = None;
        self.folds.insert(key, false);
        self.stamp += 1;
    }

    pub(super) fn advance_search(&mut self) -> Option<Request> {
        let find = self.find.as_mut()?;
        if !find.waiting.is_empty() || find.done || find.more {
            return None;
        }
        let first = find.hits.is_empty();
        let mut batch = Vec::new();
        let mut scope: Option<Scope> = None;
        while let Some(key) = find.file(&self.sections) {
            let (s, f) = find.next;
            let file = &self.sections[s].files[f];
            if find.hits.len() >= LIMIT {
                find.cut = true;
                find.done = true;
                break;
            }
            if find.left == 0 {
                find.more = true;
                break;
            }
            let shown = self.diffs.get(&key).filter(|d| d.version == file.version);
            let asked = self.asked.get(&key) == Some(&file.version);
            // Do not interleave cached lines with an outstanding batch, or
            // a press on Next could skip a match that has not arrived yet.
            if !find.waiting.is_empty()
                && (shown.is_some() || asked || scope.as_ref() != Some(&key.0))
            {
                break;
            }
            find.next = if f + 1 == self.sections[s].files.len() {
                (s + 1, 0)
            } else {
                (s, f + 1)
            };
            find.left -= 1;
            if let Some(shown) = shown {
                find.collect(key, &shown.diff);
                continue;
            }
            find.waiting.push((key.clone(), file.version.clone()));
            if asked {
                break;
            }
            scope = Some(key.0);
            batch.push(Wanted {
                path: key.1,
                new: file.how == How::New,
                version: file.version.clone(),
            });
            if batch.len() == BATCH {
                break;
            }
        }
        if find.file(&self.sections).is_none() && find.waiting.is_empty() {
            find.done = true
        }
        if first && !find.hits.is_empty() {
            self.show_hit()
        }
        Some(Request::Diffs {
            folder: self.root.clone(),
            scope: scope?,
            files: batch,
        })
    }
}

impl Model {
    pub(crate) fn search_changes(&mut self, words: &str, cx: &mut Context<Self>) {
        if let Some(c) = self.checkout_mut() {
            let words = words.trim().to_lowercase();
            c.find = (!words.is_empty()).then(|| Find::new(words));
            self.want_diffs();
            cx.notify();
        }
    }

    pub(crate) fn next_change(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(c) = self.checkout_mut() else { return };
        let Some(find) = c.find.as_mut() else { return };
        if by == 0 {
            if !find.more {
                return;
            }
            find.left = PAGE;
            find.more = false;
        } else if !find.hits.is_empty() {
            find.at = (find.at as isize + by).rem_euclid(find.hits.len() as isize) as usize;
            c.show_hit();
        }
        self.want_diffs();
        cx.notify();
    }
}
