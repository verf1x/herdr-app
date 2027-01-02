//! Commit a switch with a single rename. The old program and all user data
//! remain where they are. A marker makes an interrupted switch recoverable.
use crate::{
    Build, Change, Layout, Phase, Problem, Result, State,
    network::{Network, regular},
    package,
    service::{self, Exchange},
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::path::Path;
use talk::wire::Transition;

#[derive(Serialize, Deserialize)]
struct Switch {
    old: Option<Build>,
    new: Build,
}

impl Layout {
    pub(crate) fn recover(&self, state: &State) -> Result<()> {
        let marker = self.updates().join("switch.json");
        if marker.try_exists()? {
            let swap: Switch = serde_json::from_reader(regular(&marker)?.take(16384))
                .map_err(|_| Problem::Storage)?;
            let previous = state.installed.as_ref() == swap.old.as_ref();
            if !previous && state.installed.as_ref() != Some(&swap.new) {
                return Err(Problem::Installation);
            }
            if self.points_to(state.installed.as_ref()).is_err() {
                let other = if previous {
                    Some(&swap.new)
                } else {
                    swap.old.as_ref()
                };
                self.points_to(other)?;
                if let Some(active) = state.installed.as_ref() {
                    package::inspect(&self.place(active)?, active)?;
                }
                self.activate(state.installed.as_ref())?;
            }
            fs::remove_file(marker)?;
        }
        self.points_to(state.installed.as_ref())
    }

    /// Pruning is limited to known retired digests. Nothing chosen by the
    /// caller or found by scanning a parent directory is deleted.
    fn prune(&self, previous: &State, next: &State) {
        for build in &previous.backups {
            if next.installed.as_ref() == Some(build) || next.backups.contains(build) {
                continue;
            }
            if let Ok(path) = self.place(build)
                && package::inspect(&path, build).is_ok()
            {
                let _ = fs::remove_dir_all(path);
            }
        }
    }

    fn switch(
        &self,
        old: &State,
        new: &State,
        build: &Build,
        wire: u32,
        transition: Transition,
    ) -> Result<()> {
        let marker = self.updates().join("switch.json");
        let bytes = serde_json::to_vec(&Switch {
            old: old.installed.clone(),
            new: build.clone(),
        })
        .map_err(|_| Problem::Storage)?;
        let prior = old
            .installed
            .as_ref()
            .map(|b| package::inspect(&self.place(b)?, b))
            .transpose()?;
        // Reserve the state file and the recovery record before the engine
        // is allowed to leave. The old file remains authoritative until the
        // exchange has succeeded.
        let staged = self.updates().join("next.json");
        client::replace_private(
            &staged,
            &serde_json::to_vec(new).map_err(|_| Problem::Storage)?,
        )?;
        let result = (|| {
            client::create_private(&marker, &bytes)?;
            let exchange = Exchange::begin(self, transition)?;
            let changed = (|| {
                self.activate(Some(build))?;
                service::check(&self.selected()?, wire)?;
                exchange.resume(wire, || {
                    fs::rename(&staged, self.updates().join("state.json"))?;
                    Ok(())
                })
            })();
            if changed.is_err() {
                self.activate(old.installed.as_ref())?;
                if let Some(previous) = prior {
                    exchange.resume(previous.wire, || Ok(()))?;
                }
            }
            changed
        })();
        let _ = fs::remove_file(staged);
        if result.is_ok() || self.points_to(old.installed.as_ref()).is_ok() {
            let _ = fs::remove_file(marker);
        }
        result
    }
}

pub(crate) struct Install<'a> {
    pub layout: &'a Layout,
    pub net: &'a Network,
    pub now: u64,
    pub phase: &'a dyn Fn(Phase),
}

impl Install<'_> {
    pub(crate) fn apply(
        &self,
        state: &mut State,
        build: &Build,
        change: Change,
        local: Option<&Path>,
        idle: bool,
    ) -> Result<()> {
        let layout = self.layout;
        let target = layout.place(build)?;
        if state.installed.as_ref() == Some(build) {
            return Ok(());
        }
        let restore = change == Change::Restored;
        if restore {
            if state.backups.first().ok_or(Problem::NoBackup)? != build {
                return Err(Problem::Changed);
            }
        } else {
            state.confirm(build)?;
        }
        if idle {
            // Avoid a download while a queued installation must wait.
            if let Some(report) = service::report(layout)?
                && !report.busy.is_empty()
            {
                return Err(Problem::Busy(report.busy.join(", ")));
            }
        }
        let stage = if restore {
            None
        } else {
            let root = layout.updates();
            if local.is_none() {
                (self.phase)(Phase::Fetching);
                self.net.cache(&root, build)?;
            }
            (self.phase)(Phase::Verifying);
            let signed = self.net.verify(&root, build, local)?;
            Some(package::unpack(layout, build, signed)?)
        };
        let dir = stage.as_ref().map_or(target.as_path(), |t| t.path());
        let wire = package::inspect(dir, build)?.wire;
        let transition = Transition {
            next: Some(wire),
            idle,
        };
        service::ready(layout, transition)?;
        (self.phase)(Phase::Installing);
        service::check(dir, wire)?;
        let mut prepared = false;
        if let Some(stage) = stage {
            if target.try_exists()? {
                package::inspect(&target, build)?;
            } else {
                fs::rename(stage.path(), &target)?;
                prepared = true;
            }
        }
        let mut next = state.clone();
        next.record(change, build.clone(), self.now);
        if let Err(problem) = layout.switch(state, &next, build, wire, transition) {
            if prepared && layout.points_to(state.installed.as_ref()).is_ok() {
                let _ = fs::remove_dir_all(&target);
            }
            if problem == Problem::Startup {
                state.record(Change::Reverted, build.clone(), self.now);
                layout.save(state)?;
            }
            return Err(problem);
        }
        layout.prune(state, &next);
        Network::clear(&layout.updates());
        *state = next;
        Ok(())
    }
}
