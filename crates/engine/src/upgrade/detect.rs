//! Evidence is a known global installation layout, not a program's output,
//! the name of its shim or whichever package manager is first on PATH.
use super::{Agent, Path, wire};
use crate::chat::attachments::{self, Stamp};
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Method {
    Claude,
    Codex,
    Brew,
    Npm,
    Winget,
}
impl Method {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Brew => "Homebrew",
            Self::Npm => "npm",
            Self::Winget => "WinGet",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub method: Method,
    pub path: String,
    pub target: String,
    pub argv: Vec<String>,
    files: Vec<(String, Stamp)>,
}
impl Plan {
    pub fn display(&self, windows: bool) -> String {
        let quoted = self
            .argv
            .iter()
            .map(|word| {
                let single = if windows { "''" } else { "'\\''" };
                format!("'{}'", word.replace('\'', single))
            })
            .collect::<Vec<_>>()
            .join(" ");
        if windows {
            format!("& {quoted}")
        } else {
            quoted
        }
    }
}

#[derive(Default)]
pub(super) struct Machine {
    pub guest: Option<&'static client::wsl::Machine>,
    pub windows: bool,
    pub home: String,
    pub system: String,
    pub programs: String,
    pub local: String,
    pub roaming: String,
}

// Prevent a filename from changing the way a confirmation is displayed or
// adding another directory to a package manager's search path.
fn plain(s: &str, windows: bool) -> bool {
    !s.chars().any(|c| {
        c.is_control()
            || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' |
        '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{fffd}')
    }) && if windows {
        s.as_bytes().get(1..3) == Some(b":/") && !s.contains(';')
    } else {
        s.starts_with('/') && !s.contains(':')
    }
}

fn release(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_digit())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

pub(super) fn cask<'a>(
    agent: Agent,
    path: &str,
    target: &'a str,
) -> Option<(&'static str, &'a str)> {
    let base = ["/opt/homebrew", "/usr/local"]
        .into_iter()
        .find(|base| path == format!("{base}/bin/{}", agent.id()))?;
    let (name, rest) = target
        .strip_prefix(&format!("{base}/Caskroom/"))?
        .split_once('/')?;
    if !matches!(
        (agent, name),
        (Agent::Claude, "claude-code" | "claude-code@latest") | (Agent::Codex, "codex")
    ) {
        return None;
    }
    let (version, executable) = rest.split_once('/')?;
    let known = match agent {
        Agent::Claude => executable == "claude",
        Agent::Codex => matches!(
            executable,
            "bin/codex" | "codex" | "codex-x86_64-apple-darwin" | "codex-aarch64-apple-darwin"
        ),
        Agent::Acp(_) => false,
    };
    if !release(version) || !known {
        return None;
    }
    Some((base, name))
}

impl Machine {
    pub fn current() -> Option<Self> {
        if let Some(guest) = client::wsl::current() {
            return Some(Self {
                guest: Some(guest),
                home: guest.home.clone(),
                ..Self::default()
            });
        }
        Self::host()
    }

    #[cfg(unix)]
    fn host() -> Option<Self> {
        let home = wire(&std::env::home_dir()?.canonicalize().ok()?);
        Some(Self {
            home,
            ..Self::default()
        })
    }

    #[cfg(windows)]
    fn host() -> Option<Self> {
        use windows_sys::{
            Win32::{
                System::Com::CoTaskMemFree,
                UI::Shell::{
                    FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramFiles,
                    FOLDERID_RoamingAppData, FOLDERID_Windows, SHGetKnownFolderPath,
                },
            },
            core::GUID,
        };

        // Locate installers in the profile and system trees returned by
        // Windows, even if a shell changed ProgramFiles or LOCALAPPDATA.
        fn known(id: GUID) -> Option<String> {
            let mut raw = std::ptr::null_mut();
            // SAFETY: the current user's token is indicated by null. On
            // success Windows provides a NUL-terminated UTF-16 allocation.
            // Copy before freeing and release any result even on failure.
            let folder = unsafe {
                let status = SHGetKnownFolderPath(&id, 0, std::ptr::null_mut(), &mut raw);
                let name = if status == 0 && !raw.is_null() {
                    let mut len = 0;
                    while *raw.add(len) != 0 {
                        len += 1;
                    }
                    String::from_utf16(std::slice::from_raw_parts(raw, len)).ok()
                } else {
                    None
                };
                CoTaskMemFree(raw.cast());
                name?
            };
            let path = Path::new(&folder);
            if !path.is_absolute() {
                return None;
            }
            let name = wire(&path.canonicalize().ok()?);
            plain(&name, true).then_some(name)
        }
        Some(Self {
            windows: true,
            guest: None,
            home: known(FOLDERID_Profile)?,
            system: known(FOLDERID_Windows)?,
            programs: known(FOLDERID_ProgramFiles)?,
            local: known(FOLDERID_LocalAppData)?,
            roaming: known(FOLDERID_RoamingAppData)?,
        })
    }

    fn local_path(&self, path: &str) -> Option<String> {
        if !plain(path, self.windows) {
            return None;
        }
        match self.guest {
            Some(m) => m.paths.windows(path),
            None => Some(path.to_owned()),
        }
    }

    fn resolved(&self, path: &str) -> Option<String> {
        let name = wire(&Path::new(&self.local_path(path)?).canonicalize().ok()?);
        let target = match self.guest {
            Some(m) => m.paths.from_windows(&name)?,
            None => name,
        };
        plain(&target, self.windows).then_some(target)
    }

    fn proof(&self, files: &[String]) -> Option<Vec<(String, Stamp)>> {
        let names = files
            .iter()
            .map(|path| self.local_path(path))
            .collect::<Option<Vec<_>>>()?;
        let stamps = attachments::inspect(&names, Instant::now() + Duration::from_secs(5))?;
        Some(names.into_iter().zip(stamps).collect())
    }

    pub fn inspect(&self, agent: Agent, path: &str) -> Option<Plan> {
        if !plain(&self.home, self.windows) {
            return None;
        }
        let mut target = self.resolved(path)?;
        if self.windows
            && agent == Agent::Claude
            && path == target
            && path == format!("{}/.local/bin/claude.exe", self.home)
        {
            // A native Windows installer can create a hard link. A copy
            // with matching contents is not evidence of this relationship.
            let folder = format!("{}/.local/share/claude/versions", self.home);
            if self.resolved(&folder)? != folder {
                return None;
            }
            let (_, original) = self.proof(&[target])?.pop()?;
            target = std::fs::read_dir(&folder)
                .ok()?
                .take(128)
                .find_map(|file| {
                    let file = file.ok()?;
                    if !release(file.file_name().to_str()?) {
                        return None;
                    }
                    let candidate = wire(&file.path());
                    let (name, stamp) = self.proof(&[candidate])?.pop()?;
                    (stamp == original).then_some(name)
                })?;
        }
        let mut files = vec![target.clone()];
        let (method, argv) = self
            .native(agent, path, &target)
            .or_else(|| self.brew(agent, path, &target, &mut files))
            .or_else(|| self.winget(agent, path, &target, &mut files))
            .or_else(|| self.npm(agent, path, &target, &mut files))?;
        Some(Plan {
            method,
            argv,
            path: path.into(),
            target,
            files: self.proof(&files)?,
        })
    }

    fn native(&self, agent: Agent, path: &str, target: &str) -> Option<(Method, Vec<String>)> {
        let suffix = if self.windows { ".exe" } else { "" };
        let bin = format!("{}{suffix}", agent.id());
        let home = &self.home;
        if path != format!("{home}/.local/bin/{bin}") && path != target {
            return None;
        }
        let (method, tail) = match agent {
            Agent::Claude => (
                Method::Claude,
                target.strip_prefix(&format!("{home}/.local/share/claude/versions/"))?,
            ),
            Agent::Codex => {
                let folder = target
                    .strip_prefix(&format!("{home}/.codex/packages/standalone/releases/"))?
                    .strip_suffix(&format!("/{bin}"))?;
                (Method::Codex, folder.strip_suffix("/bin").unwrap_or(folder))
            }
            Agent::Acp(_) => return None,
        };
        if !release(tail) {
            return None;
        }
        Some((method, vec![target.into(), "update".into()]))
    }

    fn brew(
        &self,
        agent: Agent,
        path: &str,
        target: &str,
        files: &mut Vec<String>,
    ) -> Option<(Method, Vec<String>)> {
        if self.windows {
            return None;
        }
        let (base, name) = cask(agent, path, target)?;
        let brew = format!("{base}/bin/brew");
        let binary = self.resolved(&brew)?;
        if binary != brew && binary != format!("{base}/Homebrew/bin/brew") {
            return None;
        }
        files.push(binary);
        Some((
            Method::Brew,
            vec![brew, "upgrade".into(), "--cask".into(), name.into()],
        ))
    }

    fn winget(
        &self,
        agent: Agent,
        path: &str,
        target: &str,
        files: &mut Vec<String>,
    ) -> Option<(Method, Vec<String>)> {
        if !self.windows || agent != Agent::Claude {
            return None;
        }
        let root = format!("{}/Microsoft", self.local);
        if path != format!("{root}/WinGet/Links/claude.exe") {
            return None;
        }
        let (source, exe) = target
            .strip_prefix(&format!("{root}/WinGet/Packages/Anthropic.ClaudeCode_"))?
            .split_once('/')?;
        if !source.starts_with("Microsoft.Winget.Source_") || exe != "claude.exe" {
            return None;
        }
        let app = self.resolved(&format!("{root}/WindowsApps/winget.exe"))?;
        let (release, file) = app
            .strip_prefix(&format!(
                "{}/WindowsApps/Microsoft.DesktopAppInstaller_",
                self.programs
            ))?
            .split_once('/')?;
        if !release.ends_with("__8wekyb3d8bbwe") || !file.eq_ignore_ascii_case("winget.exe") {
            return None;
        }
        files.push(app.clone());
        Some((
            Method::Winget,
            vec![
                app,
                "upgrade".into(),
                "--id".into(),
                "Anthropic.ClaudeCode".into(),
                "--exact".into(),
            ],
        ))
    }

    fn npm(
        &self,
        agent: Agent,
        path: &str,
        target: &str,
        files: &mut Vec<String>,
    ) -> Option<(Method, Vec<String>)> {
        // Only a static, single-package recipe in our built-in table can
        // supply a package name. Never run the install recipe itself.
        let (bin, package) = match agent {
            Agent::Claude => ("claude", "@anthropic-ai/claude-code"),
            Agent::Codex => ("codex", "@openai/codex"),
            Agent::Acp(_) => {
                let row = agent.acp()?;
                (row.bin, row.install.strip_prefix("npm install -g ")?)
            }
        };
        if !package
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'/' | b'@' | b'_'))
        {
            return None;
        }
        let prefix = if self.windows {
            format!("{}/npm", self.roaming)
        } else {
            let dir = path.strip_suffix(&format!("/bin/{bin}"))?;
            let nvm = dir
                .strip_prefix(&format!("{}/.nvm/versions/node/v", self.home))
                .is_some_and(release);
            if !nvm
                && !matches!(dir, "/usr" | "/usr/local" | "/opt/homebrew")
                && dir != format!("{}/.npm-global", self.home)
                && dir != format!("{}/.local", self.home)
            {
                return None;
            }
            dir.to_owned()
        };
        let lib = if self.windows {
            &prefix
        } else {
            &format!("{prefix}/lib")
        };
        let folder = format!("{lib}/node_modules/{package}");
        let manifest = format!("{folder}/package.json");
        if self.resolved(&manifest)? != manifest {
            return None;
        }
        let local = self.local_path(&manifest)?;
        let info = std::fs::symlink_metadata(&local).ok()?;
        if !info.is_file() || info.len() > 128 * 1024 {
            return None;
        }
        let data: serde_json::Value = serde_json::from_slice(&std::fs::read(&local).ok()?).ok()?;
        if data.get("name")?.as_str()? != package {
            return None;
        }
        let command = data.get("bin")?;
        let relative = command
            .as_str()
            .or_else(|| command.get(bin)?.as_str())?
            .trim_start_matches("./");
        let entry = format!("{folder}/{relative}");
        if self.resolved(&entry)? != entry {
            return None;
        }
        if self.windows {
            // Do not execute .cmd wrappers. Codex is located directly at
            // the architecture-specific binary under its npm package.
            if agent != Agent::Codex || path != target || !["x64", "arm64"].into_iter().any(|cpu| {
                let arch = if cpu == "x64" { "x86_64" } else { "aarch64" };
                target == format!("{folder}/node_modules/@openai/codex-win32-{cpu}/vendor/{arch}-pc-windows-msvc/codex/codex.exe")
            }) { return None; }
            files.push(entry);
        } else if target != entry {
            return None;
        }
        let (node, cli) = self.npm_manager(&prefix)?;
        files.extend([manifest, node.clone(), cli.clone()]);
        Some((
            Method::Npm,
            vec![
                node,
                cli,
                "install".into(),
                "--global".into(),
                "--prefix".into(),
                prefix,
                format!("{package}@latest"),
            ],
        ))
    }

    fn npm_manager(&self, prefix: &str) -> Option<(String, String)> {
        if self.windows {
            let root = format!("{}/nodejs", self.programs);
            let node = format!("{root}/node.exe");
            let cli = format!("{root}/node_modules/npm/bin/npm-cli.js");
            return (self.resolved(&node)? == node && self.resolved(&cli)? == cli)
                .then_some((node, cli));
        }
        let manager = |root: &str| {
            let node = self.resolved(&format!("{root}/bin/node"))?;
            let cli = self.resolved(&format!("{root}/bin/npm"))?;
            let in_cellar = |path: &str, suffix: &str| {
                let Some(relative) = path.strip_prefix(&format!("{root}/Cellar/node/")) else {
                    return false;
                };
                let Some(version) = relative.strip_suffix(suffix) else {
                    return false;
                };
                release(version)
            };
            let runtime = node == format!("{root}/bin/node") || in_cellar(&node, "/bin/node");
            let npm = cli == format!("{root}/lib/node_modules/npm/bin/npm-cli.js")
                || (root == "/usr" && cli == "/usr/share/nodejs/npm/bin/npm-cli.js")
                || in_cellar(&cli, "/lib/node_modules/npm/bin/npm-cli.js")
                || in_cellar(&cli, "/libexec/lib/node_modules/npm/bin/npm-cli.js");
            if !runtime || !npm {
                return None;
            }
            Some((node, cli))
        };
        if prefix == format!("{}/.npm-global", self.home)
            || prefix == format!("{}/.local", self.home)
        {
            ["/opt/homebrew", "/usr/local", "/usr"]
                .into_iter()
                .find_map(manager)
        } else {
            manager(prefix)
        }
    }
}
