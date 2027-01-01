//! A review is an editable draft for one precise comparison. A guide
//! can only reorder the numbered files from that draft. Nothing received
//! from an agent becomes a path, a command or an automatic action.
mod order;

use super::{Checkout, Diff, Happened, Key, Model, Request, Scope, View, Wanted};
use crate::model::DraftRecipient;
use feed::lang::book as tr;
use gpui::Context;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use talk::review::Target;
use talk::{How, Mark};

const FILES: usize = 96;
const NAMES: usize = 24 * 1024;
const PATCHES: usize = 32 * 1024;

pub(crate) struct Guide {
    owner: DraftRecipient,
    view: View,
    base: Option<String>,
    target: Option<Target>,
    files: Vec<Entry>,
    id: String,
    steps: Vec<order::Step>,
    at: usize,
}

struct Entry {
    key: Key,
    version: String,
    new: bool,
    label: String,
    // A previous turn may be impossible to reconstruct from today's disk.
    patch: Option<String>,
    requested: bool,
}

impl Guide {
    fn new(c: &Checkout, owner: DraftRecipient) -> Self {
        let changes = c.changes.as_ref().expect("a comparison");
        let base = changes.base.clone();
        let target = match &c.view {
            View::Work => Some(Target::UncommittedChanges),
            View::All if changes.done.is_empty() => Some(Target::UncommittedChanges),
            View::All if changes.work.is_empty() => {
                base.clone().map(|branch| Target::BaseBranch { branch })
            }
            View::Commit(sha, _) => Some(Target::Commit { sha: sha.clone() }),
            _ => None,
        };
        // Associate a reply with the same workspace, comparison, versions
        // and order. The tag is for freshness, never for authorization.
        let mut stamp = DefaultHasher::new();
        (&c.root, &base).hash(&mut stamp);
        let mut files = Vec::new();
        let mut total = 0;
        'sections: for section in c.sections.iter() {
            for (i, file) in section.files.iter().enumerate() {
                let key = section.key(i);
                // Keep chat and snapshot ids local. Paths are quoted so that
                // a newline in a file name cannot create another list entry.
                let area = match &key.0 {
                    Scope::Work => "worktree".into(),
                    Scope::Branch => "branch".into(),
                    Scope::Commit(id) => format!("commit {}", serde_json::to_string(id).unwrap()),
                    Scope::Turn { .. } => "turn".into(),
                };
                let label = format!(
                    "{}  {area}  {}  +{} -{}",
                    files.len() + 1,
                    serde_json::to_string(&file.path).unwrap(),
                    file.added,
                    file.removed
                );
                total += label.len() + 1;
                if files.len() == FILES || total > NAMES {
                    files.clear();
                    break 'sections;
                }
                (&key, &file.version).hash(&mut stamp);
                files.push(Entry {
                    key,
                    version: file.version.clone(),
                    new: file.how == How::New,
                    label,
                    patch: None,
                    requested: false,
                });
            }
        }
        let id = format!("{:016x}", stamp.finish());
        Self {
            owner,
            view: c.view.clone(),
            base,
            target,
            files,
            id,
            steps: vec![],
            at: 0,
        }
    }

    pub(super) fn matches(&self, c: &Checkout) -> bool {
        c.error.is_none()
            && self.view == c.view
            && self.base.as_ref() == c.changes.as_ref().and_then(|v| v.base.as_ref())
    }

    pub fn is_saved_turn(&self) -> bool {
        matches!(self.view, View::Turn { .. })
    }

    pub fn has_list(&self) -> bool {
        !self.files.is_empty()
    }

    pub fn ready(&self) -> bool {
        !self.is_saved_turn() || self.files.iter().all(|e| e.patch.is_some())
    }

    pub fn selected(&self) -> Option<(usize, usize, &str, &str)> {
        let step = self.steps.get(self.at)?;
        let reason = if step.why.is_empty() {
            tr::REVIEW_UNRANKED.get()
        } else {
            &step.why
        };
        Some((
            self.at + 1,
            self.steps.len(),
            &self.files[step.file].key.1,
            reason,
        ))
    }

    pub(super) fn collect(&mut self, key: &Key, diff: &Diff) {
        if !self.is_saved_turn() || self.ready() {
            return;
        }
        let limit = (PATCHES / self.files.len().max(1)).min(8 * 1024);
        if let Some(entry) = self
            .files
            .iter_mut()
            .find(|f| f.key == *key && f.patch.is_none())
        {
            entry.patch = Some(excerpt(diff, limit));
        }
    }

    fn prompt(&self, plan: bool, review: bool) -> Option<String> {
        if !self.ready() {
            return None;
        }
        if !plan
            && review
            && let Some(target) = &self.target
        {
            let cmd = target.command();
            if Target::parse(&cmd).is_some() {
                return Some(cmd);
            }
        }
        if !self.has_list() {
            return None;
        }
        let mut text = if plan {
            tr::REVIEW_PROMPT_ORDER
        } else {
            tr::REVIEW_PROMPT
        }
        .get()
        .to_owned();
        if plan {
            text.push_str(&format!(
                "\n{{\"guide\":\"{}\",\"steps\":[{{\"file\":1,\"why\":\"…\"}}]}}",
                self.id
            ));
        }
        let scope = if self.is_saved_turn() {
            tr::REVIEW_PROMPT_TURN
        } else {
            tr::REVIEW_PROMPT_DISK
        }
        .get();
        text.push_str("\n\n");
        text.push_str(scope);
        if self.files.iter().any(|e| matches!(e.key.0, Scope::Branch))
            && let Some(base) = &self.base
        {
            text.push_str(&format!(
                "\nbase = {}",
                serde_json::to_string(base).unwrap()
            ));
        }
        for f in &self.files {
            text.push('\n');
            text.push_str(&f.label);
            if let Some(patch) = &f.patch {
                text.push('\n');
                text.push_str(patch);
            }
        }
        Some(text)
    }
}

/// Keep UTF-8 lines whole. Never incorporate binary bytes, diagnostic paths
/// or an accidentally unbounded output from a tool into the draft.
fn excerpt(diff: &Diff, limit: usize) -> String {
    let mut result = String::new();
    if diff.lines.is_empty() {
        return "[…]".into();
    }
    for line in &diff.lines {
        if result.len() + line.text.len() + 8 > limit {
            result.push_str("[…]");
            return result;
        }
        result.push(match line.mark {
            Mark::Added => '+',
            Mark::Removed => '-',
            Mark::Gap => '@',
            Mark::Same => ' ',
        });
        result.push_str(&line.text);
        result.push('\n');
    }
    if diff.cut {
        result.push_str("[…]")
    }
    result
}

impl Checkout {
    pub(super) fn guide_request(&mut self) -> Option<Request> {
        let guide = self.guide.as_mut()?;
        if !guide.is_saved_turn()
            || guide.ready()
            || guide.files.iter().any(|f| f.requested && f.patch.is_none())
        {
            return None;
        }
        let mut files = Vec::new();
        let limit = (PATCHES / guide.files.len()).min(8 * 1024);
        for entry in guide.files.iter_mut().filter(|e| e.patch.is_none()) {
            if let Some(d) = self
                .diffs
                .get(&entry.key)
                .filter(|d| d.version == entry.version)
            {
                entry.patch = Some(excerpt(&d.diff, limit));
                continue;
            }
            entry.requested = true;
            if self.asked.get(&entry.key) == Some(&entry.version) {
                continue;
            }
            files.push(Wanted {
                path: entry.key.1.clone(),
                version: entry.version.clone(),
                new: entry.new,
            });
            if files.len() == 4 {
                break;
            }
        }
        if files.is_empty() {
            return None;
        }
        Some(Request::Diffs {
            folder: self.root.clone(),
            scope: guide.files[0].key.0.clone(),
            files,
        })
    }
}

impl Model {
    pub(crate) fn guide_allowed(&self, c: &Checkout) -> bool {
        c.error.is_none()
            && c.changes.is_some()
            && !c.sections.is_empty()
            && self.can_insert()
            && self.desk.next_agent().is_none()
            && self.home().as_ref() == Some(&c.root)
    }

    pub(crate) fn guide(&self) -> Option<&Guide> {
        if !self.checkouts.all.iter().any(|c| c.guide.is_some()) {
            return None;
        }
        let c = self.checkout()?;
        let guide = c.guide.as_ref()?;
        (self.guide_allowed(c) && self.draft_recipient().as_ref() == Some(&guide.owner))
            .then_some(guide)
    }

    pub(crate) fn toggle_guide(&mut self, cx: &mut Context<Self>) {
        let open = self.guide().is_some();
        let Some(owner) = self
            .draft_recipient()
            .filter(|_| self.checkout().is_some_and(|c| self.guide_allowed(c)))
        else {
            return;
        };
        self.change_checkout(
            |c| {
                c.guide = (!open).then(|| Guide::new(c, owner));
            },
            cx,
        )
    }

    pub(crate) fn ask_for_review(&mut self, plan: bool, cx: &mut Context<Self>) {
        let Some(guide) = self.guide() else { return };
        let review = self.desk.agent_here().is_some_and(|agent| agent.can.review);
        let Some(text) = guide.prompt(plan, review) else {
            self.say(tr::REVIEW_LIMIT.get().into(), cx);
            return;
        };
        if let Some(target) = self.draft_target() {
            cx.emit(Happened::ReviewDraft(target, text));
        }
    }

    pub(crate) fn follow_guide(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(guide) = self.guide() else { return };
        let steps = if delta == 0 {
            self.here().and_then(|open| {
                order::from_reply(open.feed.read(cx).rows(), &guide.id, guide.files.len())
            })
        } else {
            None
        };
        if delta == 0 && steps.is_none() {
            self.say(tr::REVIEW_GUIDE_MISSING.get().into(), cx);
            return;
        }
        let Some(guide) = self.checkout_mut().and_then(|c| c.guide.as_mut()) else {
            return;
        };
        if let Some(steps) = steps {
            guide.steps = steps;
            guide.at = 0;
        } else if !guide.steps.is_empty() {
            guide.at = (guide.at as isize + delta).rem_euclid(guide.steps.len() as isize) as usize;
        }
        if let Some(step) = guide.steps.get(guide.at) {
            let key = guide.files[step.file].key.clone();
            self.pick(key, cx);
        }
    }
}
