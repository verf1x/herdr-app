//! Project recipes live only in window.json. An explicit confirmation
//! binds the displayed command and file list to one verified checkout.
mod guard;
mod view;

use crate::{Launch, Model, over};
use anyhow::{Result, ensure};
use client::{
    Home,
    place::worktree::{self, Action, Checkout, Saved},
};
use feed::lang::book as tr;
use gpui::{App, Context, Entity, Focusable, WeakEntity, Window, prelude::*};
use gpui_base::input::{InputState, TextareaState};
pub use guard::install_worktree_guard;
use std::path::{Path, PathBuf};

struct Inventory {
    home: Home,
    trees: Vec<Checkout>,
    archives: Vec<Saved>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Run(usize),
    Archive,
    Restore(usize),
    Remove(usize),
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Screen {
    #[default]
    List,
    Edit(Option<usize>),
    Review(Operation),
}

#[derive(Clone, Copy)]
enum Pick {
    Close,
    Back,
    Refresh,
    Select(usize),
    Edit(Option<usize>),
    Save,
    Review(Operation),
    Confirm(Operation, bool),
}

struct Actions {
    model: WeakEntity<Model>,
    profile: PathBuf,
    project: String,
    commands: Vec<Action>,
    inventory: Option<Inventory>,
    target: usize,
    screen: Screen,
    busy: bool,
    cancelled: bool,
    problem: Option<String>,
    controls: over::Controls,
    name: Entity<InputState>,
    command: Entity<InputState>,
    files: Entity<TextareaState>,
}

pub(crate) fn available(model: &Model, project: &str) -> bool {
    model.terminal
        && Path::new(project).is_absolute()
        && std::env::var_os("HERDR_NATIVE_PREVIEW").is_none()
        && model.desk.projects().iter().any(|p| p.path == project)
}

pub(crate) fn open(model: Entity<Model>, project: String, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        let state = model.read(cx);
        if !available(state, &project) {
            return;
        }
        let Some(profile) = state.home_folder().map(PathBuf::from) else {
            return;
        };
        let commands = state
            .desk
            .kept
            .project_actions
            .get(&project)
            .cloned()
            .unwrap_or_default();
        over::open(
            &model,
            "project-actions",
            over::Place::Center,
            window,
            cx,
            |window, cx| {
                let name = crate::words::search_field(&model, tr::ACTION_NAME, window, cx);
                let command = crate::words::search_field(&model, tr::COMMAND, window, cx);
                let files = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 5));
                cx.observe_window_activation(window, |v: &mut Actions, window, _| {
                    if !window.is_window_active() {
                        v.cancelled = true;
                    }
                })
                .detach();
                cx.observe_window_visibility(window, |v: &mut Actions, _, window, _| {
                    if !window.is_visible() {
                        v.cancelled = true;
                    }
                })
                .detach();
                let mut view = Actions {
                    model: model.downgrade(),
                    profile,
                    project,
                    commands,
                    inventory: None,
                    target: 0,
                    screen: Screen::List,
                    busy: false,
                    cancelled: false,
                    problem: None,
                    controls: Default::default(),
                    name,
                    command,
                    files,
                };
                view.load(cx);
                view
            },
        );
    });
}

impl Actions {
    fn load(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        self.problem = None;
        self.screen = Screen::List;
        self.controls.scroll.set_offset(Default::default());
        let profile = self.profile.clone();
        let project = self.project.clone();
        let task = cx.background_executor().spawn(async move {
            let home = Home::at(profile)?;
            let trees = worktree::list(&project)?;
            let archives = worktree::saved(&home, &project)?;
            anyhow::Ok(Inventory {
                home,
                trees,
                archives,
            })
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                match result {
                    Ok(inventory) => {
                        let current = v.inventory.as_ref().and_then(|i| i.trees.get(v.target));
                        v.target = inventory
                            .trees
                            .iter()
                            .position(|t| Some(t) == current)
                            .unwrap_or_default();
                        v.inventory = Some(inventory);
                    }
                    Err(e) => {
                        v.problem = Some(format!("{e:#}"));
                        v.inventory = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn edit(&mut self, which: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let value = which
            .and_then(|n| self.commands.get(n))
            .cloned()
            .unwrap_or_default();
        self.name
            .update(cx, |f, cx| f.set_value(value.name, window, cx));
        self.command
            .update(cx, |f, cx| f.set_value(value.command, window, cx));
        self.files
            .update(cx, |f, cx| f.set_value(value.files.join("\n"), window, cx));
        self.screen = Screen::Edit(which);
        self.name.focus_handle(cx).focus(window, cx);
    }

    fn commit(&mut self, model: &Entity<Model>, commands: Vec<Action>, cx: &mut Context<Self>) {
        if commands != self.commands {
            self.commands = commands;
            model.update(cx, |m, cx| {
                let kept = &mut m.desk.kept.project_actions;
                if self.commands.is_empty() {
                    kept.remove(&self.project);
                } else {
                    kept.insert(self.project.clone(), self.commands.clone());
                }
                m.save(cx);
            });
        }
        self.screen = Screen::List;
    }

    fn save(&mut self, model: &Entity<Model>, cx: &mut Context<Self>) {
        let Screen::Edit(index) = self.screen else {
            return;
        };
        let value = Action {
            name: self.name.read(cx).value().trim().to_owned(),
            command: self.command.read(cx).value().to_string(),
            files: self
                .files
                .read(cx)
                .value()
                .lines()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect(),
        };
        if !value.valid()
            || self
                .commands
                .iter()
                .enumerate()
                .any(|(i, a)| Some(i) != index && value.name == a.name)
        {
            self.problem = Some(tr::CHECK_PROJECT_ACTION.get().into());
            return;
        }
        let mut commands = self.commands.clone();
        match index {
            Some(i) => commands[i] = value,
            None => commands.push(value),
        }
        self.commit(model, commands, cx)
    }

    fn current(&self, model: &Model, cx: &Context<Self>) -> bool {
        model
            .over
            .as_ref()
            .is_some_and(|o| o.contains(cx.entity_id()))
            && available(model, &self.project)
            && model.home_folder() == Some(&self.profile)
            && model
                .desk
                .kept
                .project_actions
                .get(&self.project)
                .map(Vec::as_slice)
                .unwrap_or_default()
                == self.commands
    }

    fn pick(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self.model.upgrade() else {
            return;
        };
        if matches!(pick, Pick::Close) {
            return over::close(&model, window, cx);
        }
        if self.busy {
            return;
        }
        self.problem = None;
        if !self.current(model.read(cx), cx) {
            self.problem = Some(tr::ACTION_CHANGED.get().into());
            cx.notify();
            return;
        }
        let before = self.screen;
        match pick {
            Pick::Close => return,
            Pick::Refresh => self.load(cx),
            Pick::Back => self.screen = Screen::List,
            Pick::Select(n) => self.target = n,
            Pick::Edit(which) => self.edit(which, window, cx),
            Pick::Save => self.save(&model, cx),
            Pick::Review(what) => self.screen = Screen::Review(what),
            Pick::Confirm(what, only) => {
                if before != Screen::Review(what) {
                    return;
                }
                if let Operation::Remove(index) = what {
                    let mut commands = self.commands.clone();
                    commands.remove(index);
                    self.commit(&model, commands, cx);
                } else if let Err(e) = self.begin(what, only, &model, window, cx) {
                    self.problem = Some(format!("{e:#}"));
                }
            }
        }
        if before != self.screen {
            self.controls.scroll.set_offset(Default::default());
        }
        cx.notify();
    }

    fn begin(
        &mut self,
        op: Operation,
        only: bool,
        model: &Entity<Model>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(
            window.is_window_active() && window.is_visible(),
            "{}",
            tr::ACTION_CHANGED.get()
        );
        let Some(inventory) = self.inventory.as_ref() else {
            return Ok(());
        };
        let home = inventory.home.clone();
        let tree = inventory.trees[self.target].clone();
        let archived = (op == Operation::Archive).then(|| tree.clone());
        let guard = if op == Operation::Archive {
            Some(guard::Guard::take(model.read(cx), &tree, cx)?)
        } else {
            None
        };
        let saved = if let Operation::Restore(n) = op {
            Some(inventory.archives[n].clone())
        } else {
            None
        };
        let action = if let Operation::Run(n) = op {
            Some(self.commands[n].clone())
        } else {
            None
        };
        let task = cx.background_executor().spawn(async move {
            if let Some(guard) = guard {
                worktree::archive(&home, &tree, || guard.check(&home, &tree))?;
            } else if let Some(saved) = saved {
                worktree::restore(&home, &saved)?;
            } else if let Some(mut action) = action {
                if only {
                    action.files.clear();
                }
                worktree::prepare(&home, &tree, &action)?;
                if !action.command.trim().is_empty() {
                    return anyhow::Ok(Some(Launch::Command {
                        checkout: Box::new(tree),
                        script: action.command,
                    }));
                }
            }
            Ok(None)
        });
        self.busy = true;
        self.cancelled = false;
        let owner = model.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            // A confirmed move may have finished while the popup was gone.
            if matches!(result, Ok(None)) {
                let _ = owner.update(cx, |m, cx| {
                    if matches!(op, Operation::Archive | Operation::Restore(_)) {
                        if let Some(tree) = archived
                            && let Some(branch) = tree.branch
                            && m.places
                                .trees
                                .first()
                                .is_some_and(|t| t.path == tree.project)
                            && m.places.base.as_ref() == Some(&branch)
                        {
                            m.places.base = None;
                        }
                        m.places.asked = None;
                        m.branches(true, cx);
                        m.save(cx);
                    }
                    m.say(tr::ACTION_DONE.get().into(), cx);
                });
            }
            let _ = this.update_in(cx, |v, window, cx| {
                let Some(model) = v.model.upgrade() else {
                    return;
                };
                v.busy = false;
                match result {
                    Err(e) => v.problem = Some(format!("{e:#}")),
                    Ok(Some(command)) => {
                        // A close, a focus loss or a replaced menu disarms
                        // the pending launch, even if the copies succeeded.
                        if v.cancelled
                            || !window.is_window_active()
                            || !window.is_visible()
                            || !v.current(model.read(cx), cx)
                        {
                            v.problem = Some(tr::ACTION_CHANGED.get().into());
                        } else {
                            over::close(&model, window, cx);
                            model.update(cx, |m, cx| m.launch(command, cx));
                        }
                    }
                    Ok(None) => v.load(cx),
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
}
