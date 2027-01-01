//! Observe the separate profile while this shell exists. Watch directories,
//! not individual files, so an editor can replace a file by renaming it.
use super::*;
use notify::{EventKind, RecursiveMode, Watcher as _};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

const SETTLE: Duration = Duration::from_millis(100);

struct Changes {
    watcher: notify::RecommendedWatcher,
    wake: async_channel::Receiver<()>,
    reset: Arc<AtomicBool>,
}

impl Changes {
    fn settle(&mut self, root: &Path) {
        let _ = self.wake.try_recv();
        if self.reset.swap(false, Ordering::AcqRel) {
            files(&mut self.watcher, root);
        }
    }
}

fn files(watcher: &mut notify::RecommendedWatcher, root: &Path) {
    for name in ["themes", "layouts"] {
        let path = root.join(name);
        let _ = watcher.unwatch(&path);
        if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            let _ = watcher.watch(&path, RecursiveMode::NonRecursive);
        }
    }
}

fn read(root: &Path, appearance: WindowAppearance) -> Option<settings::NativeTheme> {
    let person = std::fs::read_to_string(root.join("settings.json")).ok()?;
    let style = std::fs::read(root.join("layouts/kit.json")).ok()?;
    let dark = matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    settings::NativeTheme::read(&person, &serde_json::from_slice(&style).ok()?, dark)
}

fn listen(root: &Path) -> notify::Result<Changes> {
    let (wake, changes) = async_channel::bounded(1);
    let base = root.to_path_buf();
    let reset = Arc::new(AtomicBool::new(false));
    let directories = reset.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let mut relevant = true;
        let mut reattach = true;
        if let Ok(event) = event
            && !event.need_rescan()
        {
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            relevant = false;
            reattach = false;
            for path in event
                .paths
                .iter()
                .filter_map(|p| p.strip_prefix(&base).ok())
            {
                reattach |= path == Path::new("themes") || path == Path::new("layouts");
                relevant |= path == Path::new("settings.json")
                    || path == Path::new("layouts/kit.json")
                    || path.starts_with("themes") && path.extension().is_some_and(|e| e == "json");
            }
        }
        if reattach {
            directories.store(true, Ordering::Release);
        }
        if relevant || reattach {
            let _ = wake.try_send(());
        }
    })?;
    watcher.watch(root, RecursiveMode::NonRecursive)?;
    files(&mut watcher, root);
    Ok(Changes {
        watcher,
        wake: changes,
        reset,
    })
}

#[cfg(not(test))]
pub(in crate::native) fn watch(window: &Window, cx: &mut Context<Shell>) {
    let Ok(root) = mods::app_dir().canonicalize() else {
        return;
    };
    let Ok(mut changes) = listen(&root) else {
        return;
    };
    let task = cx.spawn_in(window, async move |shell, cx| {
        while changes.wake.recv().await.is_ok() {
            cx.background_executor().timer(SETTLE).await;
            changes.settle(&root);
            let Ok(mode) = shell.update_in(cx, |_, window, _| window.appearance()) else {
                break;
            };
            let folder = root.clone();
            let next = cx
                .background_executor()
                .spawn(async move { read(&folder, mode) })
                .await;
            let Some(next) = next.filter(|_| changes.wake.is_empty()) else {
                continue;
            };
            let _ = shell.update_in(cx, |_, window, cx| {
                if mode == window.appearance()
                    && let Some(dark) = next.install()
                {
                    colours(dark).install(cx);
                    cx.refresh_windows();
                }
            });
        }
    });
    cx.on_release(move |_, _| drop(task)).detach();
}

#[cfg(test)]
mod tests;
