// Adapted from KirillSachkov/herdr-kit@fceaae27b3f0d7435d512a1f23f1cd91d58eeb40
// (updates.js and ru.js, MIT, see licenses/herdr-kit-MIT.txt).
//! The update task belongs to the window model, not to the popup. Dismissing
//! a dialog never cancels a transfer or the rollback of a failed startup.
mod panel;
use crate::{Happened, Model, over};
use feed::lang::book as tr;
use gpui::prelude::*;
use gpui::{App, Context, Entity, Task, Window};
use refresh::{Action, Build, Layout, Notice, Phase, Problem, Report, State};
use std::time::Duration;

enum Event {
    Progress(Phase),
    Finished(Box<refresh::Result<Report>>),
}

/// A single response stream, including progress, for a native update host.
pub struct UpdateReply(async_channel::Sender<Event>);
impl UpdateReply {
    pub fn progress(&self, phase: Phase) {
        let _ = self.0.try_send(Event::Progress(phase));
    }
    pub fn finish(self, result: refresh::Result<Report>) {
        let _ = self.0.try_send(Event::Finished(Box::new(result)));
    }
}

type Run = Box<dyn Fn(Action, u64, UpdateReply)>;

#[derive(Default)]
pub(crate) struct Updates {
    state: State,
    run: Option<Run>,
    busy: Option<Phase>,
    failure: Option<Problem>,
    clock: Option<Task<()>>,
}
impl Updates {
    pub(crate) fn ready(&self) -> bool {
        self.run.is_some() && self.busy.is_none()
    }

    pub(crate) fn failed(&self) -> bool {
        self.failure.is_some()
    }

    pub fn visible(&self) -> bool {
        self.state.visible(feed::now() / 1000)
    }
}

pub(crate) fn watch(model: &mut Model, cx: &mut Context<Model>) {
    let Some(layout) = Layout::for_window() else {
        return;
    };
    let Ok(state) = layout.state() else {
        model.updates.failure = Some(Problem::Storage);
        return;
    };
    let jobs = cx.background_executor().clone();
    model.watch_updates(
        state,
        move |action, at, reply| {
            let installed = layout.clone();
            jobs.spawn(async move {
                let result = installed.run(action, at, |phase| reply.progress(phase));
                reply.finish(result);
            })
            .detach();
        },
        cx,
    );
}

impl Model {
    pub fn watch_updates(
        &mut self,
        state: State,
        run: impl Fn(Action, u64, UpdateReply) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.updates.state = state;
        self.updates.run = Some(Box::new(run));
        self.updates.clock = Some(cx.spawn(async move |model, cx| {
            let mut delay = 12;
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(delay))
                    .await;
                if model
                    .update(cx, |m, cx| m.update_build(Action::Tick, cx))
                    .is_err()
                {
                    break;
                }
                delay = 15 * 60;
            }
        }));
        self.refresh_updates(cx);
    }

    fn refresh_updates(&self, cx: &mut Context<Self>) {
        cx.emit(Happened::Updates);
        cx.notify();
    }

    pub(crate) fn update_build(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(run) = self
            .updates
            .run
            .as_ref()
            .filter(|_| self.updates.busy.is_none())
        else {
            return;
        };
        let background = matches!(action, Action::Tick);
        let installed = matches!(action, Action::Install(_) | Action::Restore(_));
        self.updates.busy = Some(match action {
            Action::Fetch(_) | Action::Install(_) => Phase::Fetching,
            Action::Local(..) | Action::Restore(_) => Phase::Verifying,
            _ => Phase::Checking,
        });
        if !background {
            self.updates.failure = None;
        }
        let (send, events) = async_channel::unbounded();
        run(action, feed::now() / 1000, UpdateReply(send));
        self.refresh_updates(cx);
        cx.spawn(async move |model, cx| {
            let result = loop {
                match events.recv().await {
                    Ok(Event::Progress(phase)) => {
                        if model
                            .update(cx, |model, cx| {
                                model.updates.busy = Some(phase);
                                model.refresh_updates(cx);
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    Ok(Event::Finished(result)) => break *result,
                    Err(_) => break Err(Problem::Storage),
                }
            };
            let _ = model.update(cx, |model, cx| {
                model.updates.busy = None;
                match result {
                    Ok(report) => {
                        model.updates.state = report.state;
                        if let Some(notice) = report.notice {
                            model.update_notice(notice, cx);
                        } else if installed {
                            model.say(
                                format!("{}. {}", tr::UP_SUCCESS.get(), tr::UP_RESTART.get()),
                                cx,
                            );
                        }
                    }
                    Err(error) if !background => model.updates.failure = Some(error),
                    Err(_) => {}
                }
                model.refresh_updates(cx);
            });
        })
        .detach();
    }

    fn update_notice(&mut self, notice: Notice, cx: &mut Context<Self>) {
        let model = cx.weak_entity();
        let show = move |window: &mut Window, cx: &mut App| {
            if let Some(model) = model.upgrade() {
                open(&model, window, cx);
            }
        };
        match notice {
            Notice::Available(build) => self.attention(
                tr::UP_AVAILABLE.get().into(),
                format!("{} · {}", short(&build), tr::UP_OPEN.get()),
                show,
                cx,
            ),
            Notice::Installed(build) => self.attention(
                tr::UP_SUCCESS.get().into(),
                format!("{} · {}", short(&build), tr::UP_RESTART.get()),
                show,
                cx,
            ),
            Notice::Failed(build, problem) => self.warn(
                tr::UP_FAILED.get(),
                format!("{} · {}", short(&build), reason(&problem)),
                cx,
            ),
        }
    }
}

pub(crate) fn open(model: &Entity<Model>, window: &mut Window, cx: &mut App) {
    over::open(
        model,
        "updates-panel",
        over::Place::Center,
        window,
        cx,
        |window, cx| panel::Panel::new(model.clone(), window, cx),
    );
}

fn short(build: &Build) -> String {
    if let Some((branch, commit)) = build
        .tag
        .strip_prefix("build-")
        .and_then(|s| s.rsplit_once('-'))
        && commit.len() == 40
        && commit.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return format!("{branch} · {}", &commit[..8]);
    }
    build.tag.clone()
}

fn reason(problem: &Problem) -> String {
    match problem {
        Problem::Source => tr::UP_SOURCE,
        Problem::Interval => tr::UP_INTERVAL,
        Problem::NoBuild => tr::UP_NO_BUILD,
        Problem::Platform => tr::UP_PLATFORM,
        Problem::Download => tr::UP_LOAD_FAILED,
        Problem::Checksum => tr::UP_CHECKSUM,
        Problem::MissingGh => tr::UP_GH,
        Problem::Proof => tr::UP_PROOF,
        Problem::Changed => tr::UP_CHANGED,
        Problem::Package => tr::UP_PACKAGE,
        Problem::Startup => tr::UP_STARTUP,
        Problem::Locked => tr::UP_LOCKED,
        Problem::NoBackup => tr::UP_NO_BACKUP,
        Problem::Busy(names) => return format!("{} {}", tr::UP_BUSY.get(), names),
        Problem::Preparing => tr::UP_PREPARING,
        Problem::Engine => tr::UP_ENGINE,
        Problem::Window => tr::UP_WINDOW,
        Problem::Installation => tr::UP_UNMANAGED,
        Problem::Storage => tr::UP_STORAGE,
    }
    .get()
    .into()
}
