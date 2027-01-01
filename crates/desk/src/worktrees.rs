//! Choosing a place for a new conversation never switches an existing checkout.
pub(crate) mod actions;
use crate::{
    Draft, Model, Page,
    menu::{Do, Line, Lines},
};
use feed::lang::book as tr;
use gpui::Context;
use std::time::{Duration, Instant};
use talk::{
    Tree,
    kit::{Kit, StartThread},
    wire::{Request, VERSION},
};

// These place names stay in English in either language, as in the Kit picker.
pub(crate) const NEW_TREE: &str = "New work tree";

#[derive(Default)]
pub(crate) struct Places {
    folder: String,
    asked: Option<Instant>,
    pub trees: Vec<Tree>,
    branches: Vec<String>,
    pub new: bool,
    pub base: Option<String>,
    pending: Option<(String, Draft, u64)>,
    /// Labels only. A send or a click must never reuse the previous checkout.
    pub previous: Option<(String, &'static str, &'static str, gpui::Task<()>)>,
}

impl Places {
    pub fn starting(&self) -> bool {
        self.pending.is_some()
    }

    pub fn current(&self) -> Option<&Tree> {
        self.trees
            .iter()
            .find(|tree| tree.path == self.folder)
            .or_else(|| self.trees.first())
    }

    pub fn linked(&self) -> bool {
        self.current()
            .is_some_and(|here| Some(here) != self.trees.first())
    }

    /// Staying after a change of base goes to that branch's own checkout.
    fn stay(&self) -> Option<&Tree> {
        match &self.base {
            Some(name) => self
                .trees
                .iter()
                .find(|tree| tree.branch.as_ref() == Some(name))
                .or_else(|| self.trees.first()),
            None => self.current(),
        }
    }

    fn home_if_gone(&mut self, folder: &mut String) {
        if let Some(main) = self.trees.first()
            && self.linked()
            && *folder == self.folder
            && !std::path::Path::new(folder).is_dir()
        {
            folder.clone_from(&main.path);
            self.folder.clone_from(folder);
            self.new = false;
            self.base = None;
            self.asked = None;
        }
    }

    fn branch(&self) -> Option<&str> {
        self.base
            .as_deref()
            .or_else(|| self.current()?.branch.as_deref())
    }

    pub fn checkout_icon(&self) -> &'static str {
        if self.new || self.linked() {
            "worktree"
        } else {
            "folder"
        }
    }

    pub fn checkout_label(&self) -> &'static str {
        if self.new {
            NEW_TREE
        } else if self.linked() {
            "Current work tree"
        } else {
            "Current checkout"
        }
    }

    pub fn caption(&self) -> String {
        let name = self.branch().unwrap_or("HEAD");
        if self.new {
            format!("{} {name}", tr::FROM.get())
        } else {
            name.to_string()
        }
    }

    fn choices(&self) -> Vec<&str> {
        let mut names = vec![];
        if let Some(name) = self.branch() {
            names.push(name);
        }
        for name in self
            .trees
            .iter()
            .filter_map(|tree| tree.branch.as_deref())
            .chain(self.branches.iter().map(String::as_str))
        {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }
}

pub(crate) fn branches(model: &Model, query: &str) -> Lines {
    let places = &model.places;
    let names = places.choices();
    let find = (names.len() > 8).then_some(tr::FIND_BRANCH);
    let query = query.to_lowercase();
    let all = names
        .into_iter()
        .filter(|n| n.to_lowercase().contains(&query))
        .take(60)
        .map(|name| {
            let line = Line::pick(
                name,
                Some(name) == places.branch(),
                Do::Base(name.to_owned()),
            )
            .with("git-branch");
            if places
                .trees
                .iter()
                .skip(1)
                .any(|tree| tree.branch.as_deref() == Some(name))
            {
                line.tail("work tree")
            } else {
                line
            }
        })
        .collect();
    Lines {
        all,
        find,
        ..Default::default()
    }
}

pub(crate) fn checkout(model: &Model, _: &str) -> Lines {
    let places = &model.places;
    let linked = places.stay() != places.trees.first();
    let stay = if linked {
        "Current work tree"
    } else {
        "Current checkout"
    };
    vec![
        Line::pick(stay, !places.new, Do::Separate(false)).with(if linked {
            "worktree"
        } else {
            "folder"
        }),
        Line::pick(NEW_TREE, places.new, Do::Separate(true))
            .with("worktree")
            .about(tr::UNCOMMITTED_CHANGES_STAY_HERE.get()),
    ]
    .into()
}

impl Model {
    pub(crate) fn branches(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.desk.page != Page::New {
            return;
        }
        if self.desk.scratch(&self.desk.kept.folder) || self.desk.workspace(&self.desk.kept.folder)
        {
            self.places = Places {
                pending: self.places.pending.take(),
                ..Default::default()
            };
            return;
        }
        let folder = &mut self.desk.kept.folder;
        if let Some((path, main)) = &self.desk.kept.linked
            && path == folder
            && !std::path::Path::new(path).is_dir()
        {
            folder.clone_from(main);
            self.desk.kept.linked = None;
        }
        self.places.home_if_gone(folder);
        if *folder != self.places.folder {
            let previous = if folder.is_empty() {
                None
            } else if self.places.trees.is_empty() {
                self.places.previous.take()
            } else {
                let clear = cx.spawn(async move |model, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    let _ = model.update(cx, |model, cx| {
                        model.places.previous = None;
                        cx.notify();
                    });
                });
                Some((
                    self.places.caption(),
                    self.places.checkout_label(),
                    self.places.checkout_icon(),
                    clear,
                ))
            };
            self.places = Places {
                previous,
                folder: folder.clone(),
                pending: self.places.pending.take(),
                ..Default::default()
            };
        }
        let now = cx.background_executor().now();
        if folder.is_empty()
            || !force
                && self
                    .places
                    .asked
                    .is_some_and(|a| now.duration_since(a) < Duration::from_secs(60))
        {
            return;
        }
        self.places.asked = Some(now);
        let folder = folder.clone();
        self.ask(Request::Branches { folder });
    }

    pub(crate) fn know_branches(
        &mut self,
        folder: String,
        trees: Vec<Tree>,
        branches: Vec<String>,
    ) {
        if folder != self.places.folder {
            return;
        }
        self.places.previous = None;
        self.places.trees = trees;
        if self.places.linked() {
            self.desk.kept.linked = Some((folder, self.places.trees[0].path.clone()));
        }
        self.places.branches = branches;
        if self.places.trees.is_empty() {
            self.places.new = false;
            self.places.base = None;
        }
    }

    pub(crate) fn pick_branch(&mut self, name: String, cx: &mut Context<Self>) {
        if !self.places.new
            && let Some(tree) = self
                .places
                .trees
                .iter()
                .find(|t| t.branch.as_ref() == Some(&name))
        {
            self.use_checkout(tree.path.clone(), cx);
        } else {
            self.places.new = true;
            self.places.base = Some(name);
        }
        self.start_ahead(cx);
        cx.notify();
    }

    fn use_checkout(&mut self, path: String, cx: &mut Context<Self>) {
        self.desk.kept.folder.clone_from(&path);
        self.places.folder = path;
        self.places.base = None;
        self.places.home_if_gone(&mut self.desk.kept.folder);
        self.desk.kept.linked = self.places.linked().then(|| {
            (
                self.places.folder.clone(),
                self.places.trees[0].path.clone(),
            )
        });
        self.look_beside(cx);
        self.save(cx);
    }

    pub(crate) fn separate(&mut self, separate: bool, cx: &mut Context<Self>) {
        if self.places.new == separate {
            return;
        }
        self.places.new = separate;
        if separate {
            self.places.base = self.places.branch().map(str::to_owned);
        } else if let Some(tree) = self.places.stay() {
            self.use_checkout(tree.path.clone(), cx);
        }
        self.start_ahead(cx);
        cx.notify();
    }

    pub(crate) fn begin_tree(
        &mut self,
        draft: Draft,
        text: String,
        notes: Vec<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.places.starting() || self.transfer.is_some() {
            return false;
        }
        let Some(agent) = self.desk.agent_here() else {
            return false;
        };
        let folder = self.desk.kept.folder.clone();
        let new = StartThread {
            agent: Some(agent.agent.clone()),
            settings: Some(self.desk.settings()),
            text,
            files: draft.files.clone(),
            worktree: true,
            from: self.places.base.clone(),
            ..Default::default()
        };
        let id = self.ask_with_notes(
            Request::Kit {
                version: VERSION,
                caller: None,
                folder: folder.clone(),
                command: Kit::New(Box::new(new)),
            },
            &notes,
            cx,
        );
        self.places.pending = Some((folder, draft, id));
        self.save(cx);
        cx.notify();
        true
    }

    pub(crate) fn tree_ready(&mut self, result: Result<String, String>, cx: &mut Context<Self>) {
        let Some((folder, draft, id)) = self.places.pending.take() else {
            return;
        };
        self.finish_notes(id, result.is_ok(), cx);
        let here = self.desk.page == Page::New && self.desk.kept.folder == folder;
        self.places.asked = None;
        match result {
            Ok(chat) => {
                if self.places.folder == folder {
                    self.places.new = false;
                    self.places.base = None;
                }
                if here && self.desk.row(&chat).is_some() {
                    let later = self.desk.draft();
                    self.desk.keep_draft(Draft::default());
                    self.desk.put_back(Some(&chat), later);
                    self.go(Page::Chat(chat), cx);
                }
            }
            Err(reason) => {
                if self.desk.page == Page::New {
                    self.restore_words(draft, cx);
                } else {
                    self.desk.put_back(None, draft);
                }
                self.say(reason, cx);
            }
        }
        self.branches(true, cx);
        self.save(cx);
        cx.notify();
    }
}
