// File and browser choices match KirillSachkov/herdr-kit@0fe9b6676509f299e2064c234807dfd3fac2f44e
// (openers.js, MIT, see licenses/herdr-kit-MIT.txt).
//! System handlers. Only registered programs and the user's picker choose the app.
//! No path, URL or application name is interpolated into a command language.
use feed::places::file_url;
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handler {
    pub name: String,
    pub path: PathBuf,
    pub default: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    File(PathBuf),
    Browser(PathBuf, String),
    Web(String),
    External(String),
}

impl Target {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::File(path) => Some(path),
            _ => None,
        }
    }

    pub fn browser(&self) -> bool {
        matches!(self, Self::Web(_) | Self::Browser(..))
    }

    pub fn address(&self) -> String {
        match self {
            Self::Browser(path, suffix) => file_url(&path.to_string_lossy(), suffix),
            Self::Web(s) | Self::External(s) => s.clone(),
            Self::File(p) => p.to_string_lossy().into_owned(),
        }
    }

    /// Check at the time of launching, even after a long application picker.
    /// Both network mounts and WSL path conversion can take time.
    pub fn resolve(self) -> io::Result<Self> {
        let (path, suffix) = match self {
            Self::File(path) => (path, None),
            Self::Browser(path, suffix) => (path, Some(suffix)),
            _ => return Ok(self),
        };
        if !path.is_absolute() || (!path.is_file() && (suffix.is_some() || !path.is_dir())) {
            return Err(io::ErrorKind::NotFound.into());
        }
        #[cfg(not(target_os = "macos"))]
        let path = if windows() {
            super::windows::local(&path)?
        } else {
            path
        };
        Ok(match suffix {
            Some(suffix) => Self::Browser(path, suffix),
            None => Self::File(path),
        })
    }
}

pub fn windows() -> bool {
    cfg!(windows) || crate::launch::in_wsl()
}

fn unique(mut apps: Vec<Handler>) -> Vec<Handler> {
    apps.sort_by_key(|a| (!a.default, a.name.to_lowercase()));
    let mut names = BTreeSet::new();
    apps.retain(|a| {
        !a.name.is_empty() && !a.path.as_os_str().is_empty() && names.insert(a.name.to_lowercase())
    });
    apps
}

pub fn handlers(path: Option<&Path>) -> io::Result<Vec<Handler>> {
    #[cfg(target_os = "macos")]
    let list = super::apple::apps(path)?;
    #[cfg(not(target_os = "macos"))]
    let list = if windows() {
        super::windows::browsers()?
    } else {
        super::xdg::apps(path)?
    };
    Ok(unique(list))
}

pub(super) fn status(command: &mut Command) -> io::Result<ExitStatus> {
    client::background(command)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
}

pub fn checked(command: &mut Command) -> io::Result<()> {
    let result = status(command)?;
    if result.success() {
        Ok(())
    } else {
        Err(io::Error::other(result.to_string()))
    }
}

pub fn open(target: Target, app: Option<PathBuf>) -> io::Result<()> {
    let app = if target.browser() && app.is_none() {
        handlers(None)
            .ok()
            .and_then(|list| list.into_iter().find(|a| a.default))
            .map(|a| a.path)
    } else {
        app
    };
    #[cfg(target_os = "macos")]
    {
        checked(&mut mac_command(&target, app.as_deref()))
    }
    #[cfg(not(target_os = "macos"))]
    if windows() {
        super::windows::open(&target, app.as_deref())
    } else {
        super::xdg::open(&target, app.as_deref())
    }
}

#[cfg(any(test, target_os = "macos"))]
fn mac_command(target: &Target, app: Option<&Path>) -> Command {
    let mut launch = Command::new("/usr/bin/open");
    if let Some(app) = app {
        launch.arg("-a").arg(app);
    }
    if target.path().is_none() {
        launch.arg("-u");
    }
    launch.arg(target.address());
    launch
}

pub fn copy_file(path: &Path) -> io::Result<()> {
    if !path.is_absolute() || !(path.is_file() || path.is_dir()) {
        return Err(io::ErrorKind::NotFound.into());
    }
    #[cfg(target_os = "macos")]
    {
        super::apple::file(path)
    }
    #[cfg(not(target_os = "macos"))]
    if windows() {
        super::windows::copy_file(path)
    } else {
        let url = file_url(&path.to_string_lossy(), "");
        super::xdg::put("text/uri-list", format!("{url}\r\n").as_bytes())
    }
}

pub fn copy_pixels(png: &[u8]) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        super::apple::pixels(png)
    }
    #[cfg(not(target_os = "macos"))]
    if windows() {
        super::windows::copy_pixels(png)
    } else {
        super::xdg::put("image/png", png)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_first_registration_of_a_browser_is_listed() {
        let app = |s: &str, default| Handler {
            name: s.to_owned(),
            path: s.into(),
            default,
        };
        assert_eq!(
            unique(vec![app("A", false), app("B", false), app("b", true)]),
            [app("b", true), app("A", false)]
        );
    }

    #[test]
    fn a_browser_receives_one_complete_address_even_with_quotes() {
        let page = "file:///shop/price%23now.html?q=it's%20here#total";
        let app = Path::new("/Applications/Shop Browser.app");
        let target = Target::Browser("/shop/price#now.html".into(), "?q=it's%20here#total".into());
        let command = mac_command(&target, Some(app));
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["-a", app.to_str().unwrap(), "-u", page]
        );
        let name = "/shop/a ' # /--help";
        let command = mac_command(&Target::File(name.into()), None);
        assert_eq!(command.get_args().collect::<Vec<_>>(), [name]);
    }
}
