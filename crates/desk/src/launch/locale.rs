//! A preference chosen in the window wins over a late host response.

use crate::Model;
use gpui::{App, AppContext, Entity};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

static WINDOWS: OnceLock<String> = OnceLock::new();

pub(crate) fn speak(choice: Option<&str>) {
    let forced = std::env::var("HERDR_NATIVE_LANG").ok();
    let tag = select(
        forced.as_deref(),
        choice,
        WINDOWS.get().map(String::as_str),
        sys_locale::get_locale,
    );
    feed::lang::speak(&tag);
}

fn select(
    forced: Option<&str>,
    choice: Option<&str>,
    host: Option<&str>,
    system: impl FnOnce() -> Option<String>,
) -> String {
    // sys-locale uses the first preferred language on Apple and Windows.
    forced
        .or(choice)
        .or(host)
        .map(str::to_owned)
        .or_else(system)
        .unwrap_or_default()
}

fn inside_windows(linux: bool, distribution: bool, release: impl FnOnce() -> String) -> bool {
    linux && (distribution || release().to_ascii_lowercase().contains("microsoft"))
}

pub(crate) fn in_wsl() -> bool {
    static WSL: OnceLock<bool> = OnceLock::new();
    *WSL.get_or_init(|| {
        inside_windows(
            cfg!(target_os = "linux"),
            std::env::var_os("WSL_DISTRO_NAME").is_some()
                || std::env::var_os("WSL_INTEROP").is_some(),
            || std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default(),
        )
    })
}

pub(super) fn watch_host(model: &Entity<Model>, cx: &mut App) {
    if !in_wsl() || std::env::var_os("HERDR_NATIVE_LANG").is_some() {
        return;
    }
    let pending = cx.background_spawn(async {
        let mut command = Command::new("powershell.exe");
        command.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-UICulture).Name",
        ]);
        read_tag(&mut command, Duration::from_secs(2))
    });
    let model = model.downgrade();
    cx.spawn(async move |cx| {
        if let Some(tag) = pending.await {
            let _ = WINDOWS.set(tag);
            let _ = model.update(cx, |model, cx| {
                if model.desk.kept.language.is_none() {
                    let before = feed::lang::is_russian();
                    speak(None);
                    if feed::lang::is_russian() != before {
                        model.language_changed(cx);
                    }
                }
            });
        }
    })
    .detach();
}

/// A broken interop installation must not hold up the window.
fn read_tag(command: &mut Command, limit: Duration) -> Option<String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let output = child.wait_with_output().ok()?;
                let tag = std::str::from_utf8(&output.stdout)
                    .ok()?
                    .trim_start_matches('\u{feff}')
                    .trim();
                return (!tag.is_empty()
                    && tag.len() <= 64
                    && tag.split('-').all(|part| {
                        !part.is_empty() && part.bytes().all(|c| c.is_ascii_alphanumeric())
                    }))
                .then(|| tag.to_owned());
            }
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_late_windows_language_respects_a_choice_and_the_preview_override() {
        assert!(!inside_windows(false, true, || unreachable!()));
        assert!(inside_windows(true, true, || unreachable!()));
        assert!(inside_windows(true, false, || {
            "5.15.0-microsoft-standard-WSL2".into()
        }));
        assert!(!inside_windows(true, false, || "6.9.4".into()));
        assert_eq!(select(None, None, None, || None), "");
        assert_eq!(select(None, None, None, || Some("en-GB".into())), "en-GB");
        assert_eq!(
            select(None, None, Some("ru-RU"), || Some("en".into())),
            "ru-RU"
        );
        assert_eq!(
            select(None, Some("en"), Some("ru-RU"), || unreachable!()),
            "en"
        );
        assert_eq!(
            select(Some("ru"), Some("en"), Some("en-US"), || unreachable!()),
            "ru"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_host_may_be_missing_slow_or_have_no_ui_language() {
        let run = |script| {
            read_tag(
                Command::new("/bin/sh").args(["-c", script]),
                Duration::from_secs(2),
            )
        };
        assert_eq!(run("printf 'ru-RU\\r\\n'").as_deref(), Some("ru-RU"));
        assert!(run("printf 'problem\\nru-RU'").is_none());
        assert!(run("exit 0").is_none());
        assert!(run("printf ru; exit 1").is_none());
        assert!(
            read_tag(
                &mut Command::new("/missing/shop/powershell.exe"),
                Duration::from_secs(2)
            )
            .is_none()
        );
        assert!(read_tag(Command::new("/bin/sleep").arg("3"), Duration::ZERO).is_none());
    }
}
