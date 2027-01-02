//! A file argument is a request to show it. Preserve the actual viewer
//! (including its arguments and exit status) for everything else.
use super::{Home, Kit, Result, call, caller};
use anyhow::{Context, bail, ensure};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(super) const NAMES: &[&str] = &[
    "open",
    "code",
    "code-insiders",
    "cursor",
    "codium",
    "windsurf",
    "idea",
    "webstorm",
    "subl",
    "zed",
    "xdg-open",
];

fn locate(word: &str) -> Result<(PathBuf, Option<u32>)> {
    ensure!(!word.is_empty(), "Choose a file");
    let path = if word.starts_with("file://") {
        url::Url::parse(word)?
            .to_file_path()
            .ok()
            .context("Expected a local file URL")?
    } else {
        ensure!(
            !word.contains("://") && !word.starts_with("mailto:"),
            "Put the link in your answer"
        );
        std::path::absolute(word)?
    };
    let mut name = path.to_str().context("Expected a UTF-8 path")?;
    let mut line = None;
    for _ in 0..=2 {
        if Path::new(name).exists() {
            return Ok((name.into(), line));
        }
        let Some((rest, number)) = name.rsplit_once(':') else {
            break;
        };
        let Ok(at) = number.parse::<u32>() else { break };
        name = rest;
        line = Some(at.max(1));
    }
    bail!("Missing file: {word}")
}

pub(super) fn show(paths: &[String]) -> Result<Kit> {
    let (first, rest) = paths.split_first().context("Choose a file")?;
    let (path, line) = locate(first)?;
    // Validate the entire command before asking a window to open anything.
    for other in rest {
        locate(other)?;
    }
    Ok(show_first(&path, line, !rest.is_empty()))
}

fn show_first(path: &Path, line: Option<u32>, more: bool) -> Kit {
    Kit::Show {
        path: client::place::wire(path),
        line,
        more,
    }
}

fn viewer(name: &str) -> bool {
    let app = name.rsplit('/').next().unwrap_or(name).to_lowercase();
    matches!(
        app.trim_end_matches(".app"),
        "preview"
            | "textedit"
            | "finder"
            | "visual studio code"
            | "visual studio code - insiders"
            | "code"
            | "zed"
            | "vscodium"
            | "cursor"
            | "windsurf"
            | "webstorm"
            | "sublime text"
            | "intellij idea"
            | "quicktime player"
            | "safari"
            | "google chrome"
            | "google chrome canary"
            | "firefox"
            | "chromium"
            | "microsoft edge"
            | "opera"
            | "arc"
            | "dia"
            | "brave browser"
    )
}

fn file_request(name: &str, args: &[String]) -> Option<Kit> {
    let mut first = None;
    let mut more = false;
    let mut tokens = args.iter();
    while let Some(token) = tokens.next() {
        if token.starts_with('-') {
            let switch = token.as_str();
            let accepted = match name {
                "xdg-open" => false,
                "open" if switch == "-a" => viewer(tokens.next()?),
                "open" => matches!(switch, "-g" | "-n" | "-e" | "-F" | "-R" | "-t"),
                _ => matches!(
                    switch,
                    "--goto"
                        | "-g"
                        | "--add"
                        | "-a"
                        | "--reuse-window"
                        | "-r"
                        | "--new-window"
                        | "-n"
                ),
            };
            if !accepted {
                return None;
            }
            continue;
        }
        let (path, line) = locate(token).ok()?;
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        if matches!(
            ext.as_str(),
            "dmg"
                | "app"
                | "mpkg"
                | "pkg"
                | "command"
                | "scpt"
                | "terminal"
                | "workflow"
                | "webloc"
                | "mobileconfig"
                | "prefpane"
                | "playground"
                | "xcworkspace"
                | "xcodeproj"
        ) {
            return None;
        }
        if first.is_some() {
            more = true;
        } else {
            first = Some((path, line));
        }
    }
    first.map(|(path, line)| show_first(&path, line, more))
}

// Aliases can outlive a settings change. Read only the preference, so
// running agents pick it up without restarting or reloading a chat.
fn intercept(home: &Home) -> bool {
    #[derive(serde::Deserialize)]
    struct Preferences {
        #[serde(default)]
        ignore_viewer_commands: bool,
    }

    std::fs::read(home.path().join("window.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Preferences>(&bytes).ok())
        .is_none_or(|prefs| !prefs.ignore_viewer_commands)
}

pub fn dispatch(name: &str) {
    let Some(name) = Path::new(name)
        .file_name()
        .and_then(|f| f.to_str())
        .map(|n| {
            if cfg!(windows) {
                n.strip_suffix(".exe").unwrap_or(n)
            } else {
                n
            }
        })
        .filter(|n| NAMES.contains(n))
    else {
        return;
    };
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if caller().is_some_and(|id| !id.is_empty())
        && let Ok(home) = Home::find()
        && intercept(&home)
        // The window protocol needs UTF-8. External viewers get the original argv.
        && let Ok(words) = args
            .iter()
            .cloned()
            .map(|s| s.into_string())
            .collect::<Result<Vec<_>, _>>()
        && let Some(show) = file_request(name, &words)
    {
        match home.engine().and_then(|engine| call(&engine, show)) {
            Ok(answer) => {
                println!("{answer}");
                std::process::exit(0)
            }
            Err(e) => eprintln!("Could not show the file here: {e}"),
        }
    }
    let this = std::env::current_exe().and_then(std::fs::canonicalize).ok();
    let path = std::env::var_os("PATH").unwrap_or_default();
    #[cfg(unix)]
    let mut denied = None;
    for dir in std::env::split_paths(&path) {
        #[cfg(windows)]
        let Some(candidate) = crate::programs::in_dir(&dir, name) else {
            continue;
        };
        #[cfg(unix)]
        let candidate = dir.join(name);
        if !candidate.is_file() || candidate.canonicalize().ok() == this {
            continue;
        }
        #[cfg(windows)]
        if this
            .as_ref()
            .is_some_and(|p| super::windows::same(p, &candidate))
        {
            continue;
        }
        #[cfg(windows)]
        let error = match Command::new(candidate).args(&args).status() {
            Ok(status) => std::process::exit(status.code().unwrap_or(1)),
            Err(error) => error,
        };
        #[cfg(unix)]
        let error = {
            let error = Command::new(candidate).args(&args).exec();
            // Like execvp, keep searching on EACCES but remember it for the exit status.
            if error.kind() == std::io::ErrorKind::PermissionDenied {
                denied = Some(error);
                continue;
            }
            error
        };
        eprintln!("{name}: {error}");
        std::process::exit(126)
    }
    #[cfg(unix)]
    if let Some(error) = denied {
        eprintln!("{name}: {error}");
        std::process::exit(126)
    }
    eprintln!("{name}: command not found");
    std::process::exit(127)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_request_for_a_file_uses_the_window() {
        let request = |name: &str, args: &str| {
            file_request(
                name,
                &args
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
            )
        };
        for name in NAMES {
            assert!(matches!(
                request(name, "Cargo.toml:12:8"),
                Some(Kit::Show { line: Some(12), .. })
            ));
            for external in [
                "",
                "--wait Cargo.toml",
                "--install-extension Cargo.toml",
                "https://example.com",
                "mailto:a@example.com",
                "--extra Cargo.toml",
            ] {
                assert!(request(name, external).is_none());
            }
        }
        assert!(request("open", "-a Preview Cargo.toml").is_some());
        assert!(request("open", "-a Shop Cargo.toml").is_none());
        assert!(request("code", "--goto Cargo.toml:20").is_some());
    }
}
