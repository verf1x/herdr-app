//! Browser discovery and pipe setup adapted from KirillSachkov/herdr-kit
//! ee91d78220cf5ca15662f83687308ade901e33b2, src/web.rs (MIT, see
//! licenses/herdr-kit-MIT.txt). The app never connects to an existing browser.

use std::ffi::OsString;
use std::io::{self, PipeReader, PipeWriter};
use std::path::{Path, PathBuf};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) use windows::{Process, spawn};

#[cfg(not(windows))]
pub(super) fn program() -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH")?;
    let names = [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "microsoft-edge",
        "microsoft-edge-stable",
        "brave-browser",
    ];
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| names.map(|name| dir.join(name)))
        .find(|bin| {
            bin.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

#[cfg(windows)]
pub(super) fn program() -> Option<PathBuf> {
    let names = [
        r"Google\Chrome\Application\chrome.exe",
        r"Microsoft\Edge\Application\msedge.exe",
        r"BraveSoftware\Brave-Browser\Application\brave.exe",
        r"Chromium\Application\chrome.exe",
    ];
    ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| names.map(|name| dir.join(name)))
        .find(|bin| bin.is_file())
}

fn args(profile: &Path) -> Vec<OsString> {
    let mut args = [
        "--headless=new",
        "--remote-debugging-pipe",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-extensions",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-default-apps",
        "--disable-sync",
        "--disable-features=MediaRouter,OptimizationHints,Translate",
        "--disable-breakpad",
        "--disable-crash-reporter",
        "--disable-dev-shm-usage",
    ]
    .map(OsString::from)
    .to_vec();
    #[cfg(unix)]
    args.push("--no-startup-window".into());
    #[cfg(windows)]
    args.extend(["--enable-automation".into(), "--noerrdialogs".into()]);
    let mut dir = OsString::from("--user-data-dir=");
    dir.push(profile);
    args.push(dir);
    #[cfg(target_os = "macos")]
    args.push("--use-mock-keychain".into());
    #[cfg(test)]
    args.push("--mute-audio".into());
    #[cfg(all(test, windows))]
    {
        args.push("--disable-gpu".into());
        args.push("--enable-logging".into());
        args.push("--v=1".into());
        let mut log = OsString::from("--log-file=");
        log.push(profile.join("startup.log"));
        args.push(log);
    }
    args
}

#[cfg(unix)]
pub(super) struct Process(std::process::Child);

#[cfg(unix)]
impl Process {
    pub fn ended(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(Some(_)))
    }

    pub fn stop(&mut self) {
        if !self.ended() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[cfg(test)]
    pub fn pid(&self) -> u32 {
        self.0.id()
    }
}

#[cfg(unix)]
pub(super) fn spawn(bin: &Path, profile: &Path) -> io::Result<(Process, PipeReader, PipeWriter)> {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let (read, send) = io::pipe()?;
    let (hear, write) = io::pipe()?;
    let mut cmd = Command::new(bin);
    cmd.args(args(profile))
        .env_clear()
        .current_dir(profile)
        .envs(
            ["PATH", "LANG", "LC_ALL", "TZ", "XDG_RUNTIME_DIR"]
                .into_iter()
                .filter_map(|key| Some((key, std::env::var_os(key)?))),
        )
        .env("HOME", profile)
        .env("XDG_CONFIG_HOME", profile)
        .env("XDG_CACHE_HOME", profile)
        .env("TMPDIR", profile)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let (r, w) = (read.as_raw_fd(), write.as_raw_fd());
    // SAFETY: the two live descriptors are inherited at fork. Only
    // async-signal-safe descriptor operations run before exec. Duplicate
    // both first because either original could be descriptor 3 or 4.
    unsafe {
        cmd.pre_exec(move || {
            let from = libc::fcntl(r, libc::F_DUPFD_CLOEXEC, 10);
            let to = libc::fcntl(w, libc::F_DUPFD_CLOEXEC, 10);
            if from < 0 || to < 0 || libc::dup2(from, 3) < 0 || libc::dup2(to, 4) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok((Process(cmd.spawn()?), hear, send))
}
