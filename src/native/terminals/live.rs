//! A single Core subscription feeds visible and parked terminals. No per-tab timer.
use super::*;
use crate::hc::{EventLines, Stream};
use std::collections::HashMap;

#[derive(Default, Debug, Eq, PartialEq)]
pub(super) struct Status {
    pub(super) program: Option<String>,
    pub(super) cwd: Option<PathBuf>,
}

pub(super) fn status(row: &serde_json::Value) -> Status {
    let fg = &row["foreground"];
    let program = fg["name"]
        .as_str()
        .map(|name| name.trim_start_matches('-'))
        .filter(|name| {
            !matches!(
                name.to_ascii_lowercase().as_str(),
                "" | "sh"
                    | "bash"
                    | "zsh"
                    | "fish"
                    | "nu"
                    | "dash"
                    | "ksh"
                    | "tcsh"
                    | "pwsh"
                    | "powershell"
                    | "powershell.exe"
                    | "pwsh.exe"
                    | "login"
            )
        })
        .map(str::to_owned);
    let cwd = [&fg["cwd"], &row["cwd"]]
        .into_iter()
        .filter_map(|path| path.as_str())
        .find(|path| feed::places::absolute(path))
        .map(PathBuf::from);
    Status { program, cwd }
}

struct Channel(Arc<Core>, u32);

impl Drop for Channel {
    fn drop(&mut self) {
        self.0.detach(self.1);
    }
}

impl Terminals {
    pub(super) fn watch(&mut self, core: Arc<Core>, cx: &mut Context<Self>) {
        if self.watcher.is_some() {
            return;
        }
        self.watcher = Some(cx.spawn(async move |panel, cx| {
            let mut first = Some(core);
            let mut pause = 250u64;
            loop {
                if first.is_none() {
                    let wait = std::time::Duration::from_millis(pause);
                    cx.background_executor().timer(wait).await;
                    let Ok(active) = panel.update(cx, |p, _| {
                        if p.waiting.is_empty()
                            && p.main.is_empty()
                            && p.panes.is_empty()
                            && p.others.is_empty()
                        {
                            p.watcher = None;
                            false
                        } else {
                            true
                        }
                    }) else {
                        return;
                    };
                    if !active {
                        return;
                    }
                    pause = (pause * 2).min(10000);
                }
                let link = first.take();
                let subscribe = cx.background_executor().spawn(async move {
                    let core = match link {
                        Some(c) => c,
                        None => Core::connect()?,
                    };
                    let (channel, events, snapshot) = core.subscribe()?;
                    anyhow::Ok((core, channel, events, snapshot))
                });
                let Ok((core, channel, events, snapshot)) = subscribe.await else {
                    continue;
                };
                let _channel = Channel(core.clone(), channel);
                let mut lines = EventLines::new(&snapshot);
                let mut offered = std::collections::BTreeSet::new();
                'stream: loop {
                    let rows = lines.live();
                    if panel
                        .update(cx, |panel, cx| {
                            let seen = lines.take_seen();
                            let reset = seen.1;
                            panel.reading.received(seen);
                            if panel.main_core.is_some() {
                                panel.main_core = Some(core.clone());
                            }
                            if reset {
                                offered.clear();
                                if panel.core.is_some() {
                                    panel.core = Some(core.clone());
                                }
                            }
                            panel.recover(&core, &rows, reset, &mut offered, cx);
                            panel.apply_live(&rows, cx);
                        })
                        .is_err()
                    {
                        return;
                    }
                    loop {
                        let Ok(Stream::Data(bytes)) = events.recv().await else {
                            break 'stream;
                        };
                        pause = 250;
                        let update = lines.push(&bytes);
                        core.credit(channel, bytes.len());
                        if update.terminals {
                            break;
                        }
                    }
                }
            }
        }));
    }

    /// Only a new snapshot or a machine appearing in the stream can
    /// start a lookup. A busy shell must not trigger one RPC per update.
    pub(super) fn recover(
        &mut self,
        core: &Arc<Core>,
        rows: &serde_json::Value,
        reset: bool,
        offered: &mut std::collections::BTreeSet<String>,
        cx: &mut Context<Self>,
    ) {
        if self.waiting.is_empty() && !reset {
            return;
        }
        let mut online = std::collections::BTreeSet::new();
        for row in rows["terminals"].as_array().into_iter().flatten() {
            let Some(key) = row["address"].as_str() else {
                continue;
            };
            if let Some(name) = remote::machine(key) {
                if self.waiting.contains(name) {
                    online.insert(name);
                }
                if row["labels"]["native_machine"] != name {
                    continue;
                }
            }
            if !reset {
                continue;
            }
            let pane = match row["labels"]["native"].as_str() {
                Some("main") => self.main.get(key),
                Some("terminal") => self
                    .panes
                    .iter()
                    .chain(self.others.values().flat_map(|(panes, _)| panes))
                    .find(|p| p.view.read(cx).address == key),
                _ => None,
            };
            if let Some(pane) = pane {
                let view = pane.view.read(cx);
                if view.lost || view.ended.is_some() {
                    pane.view
                        .update(cx, |v, cx| v.reattach_if_needed(core.clone(), cx));
                }
            }
        }
        offered.retain(|name| online.contains(name.as_str()));
        self.retry_remote(
            core.clone(),
            online
                .into_iter()
                .filter(|name| offered.insert((*name).to_owned())),
            cx,
        );
    }

    pub(super) fn apply_live(&mut self, rows: &serde_json::Value, cx: &mut Context<Self>) {
        let mut states = HashMap::new();
        let mut reports = HashMap::new();
        for row in rows["terminals"].as_array().into_iter().flatten() {
            if !matches!(row["labels"]["native"].as_str(), Some("terminal" | "main")) {
                continue;
            }
            let Some(address) = row["address"].as_str() else {
                continue;
            };
            if let Some(machine) = remote::machine(address)
                && row["labels"]["native_machine"] != machine
            {
                continue;
            }
            states.insert(address, status(row));
            if let Some(mut agent) = agents::activity(row) {
                self.reading.apply(address, &mut agent);
                reports.insert(address.to_owned(), agent);
            }
        }
        let mut changed = std::collections::BTreeSet::new();
        for key in self.main.keys() {
            if reports.get(key) != self.agents.get(key) {
                changed.insert(key.clone());
            }
        }
        self.changed_agents(&reports, cx);
        self.agents = reports;
        let mut redraw = false;
        for pane in self
            .panes
            .iter_mut()
            .chain(self.others.values_mut().flat_map(|(panes, _)| panes))
            .chain(self.main.values_mut())
        {
            let view = pane.view.read(cx);
            let Some(now) = states.remove(view.address.as_str()) else {
                continue;
            };
            let moved = now.cwd != view.cwd;
            if moved || pane.program != now.program {
                redraw = true;
                changed.insert(view.address.clone());
                pane.program = now.program;
                if moved {
                    pane.view.update(cx, |v, _| v.cwd = now.cwd);
                }
            }
        }
        if !changed.is_empty() {
            self.share_seen(cx);
            for (key, group) in &self.groups {
                if changed.iter().any(|id| group.contains(id)) {
                    self.sync_group(key, cx);
                }
            }
        }
        if redraw {
            cx.notify()
        }
    }
}

pub(super) fn label<'a>(name: &'a str, counts: &mut HashMap<&'a str, usize>) -> String {
    let n = counts.entry(name).or_default();
    *n += 1;
    if *n == 1 {
        name.into()
    } else {
        format!("{name} {n}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_terminal_tracks_drives_and_shares_but_ignores_drive_relative_names() {
        let folder = r"D:\Shop tools";
        let share = r"\\server\shop\site";
        let mut row = json!({"foreground":{"cwd":folder}, "cwd":share});
        assert_eq!(status(&row).cwd, Some(folder.into()));
        row["foreground"]["cwd"] = json!("D:shop");
        assert_eq!(status(&row).cwd, Some(share.into()));
        row["cwd"] = json!("shop");
        assert_eq!(status(&row).cwd, None);
    }

    #[test]
    fn foreground_and_folder_name_tabs_and_number_repeated_names() {
        for name in [
            "-bash",
            "sh",
            "zsh",
            "fish",
            "nu",
            "dash",
            "ksh",
            "tcsh",
            "pwsh",
            "PowerShell",
            "powershell.exe",
            "pwsh.exe",
            "login",
            "",
        ] {
            let row = json!({"foreground":{"name":name}, "cwd":"/shop"});
            assert_eq!(
                status(&row),
                Status {
                    program: None,
                    cwd: Some("/shop".into())
                }
            );
        }
        let row = json!({"foreground":{"name":"cargo","cwd":"/shop/site"}, "cwd":"/shop"});
        assert_eq!(
            status(&row),
            Status {
                program: Some("cargo".into()),
                cwd: Some("/shop/site".into())
            }
        );
        let mut counts = HashMap::new();
        assert_eq!(
            ["shop", "cargo", "shop", "shop", "cargo"].map(|s| label(s, &mut counts)),
            ["shop", "cargo", "shop 2", "shop 3", "cargo 2"]
        );
    }
}
