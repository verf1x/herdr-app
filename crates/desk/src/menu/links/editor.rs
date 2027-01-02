//! Choosing an editor does not probe it or change the system's file handler.
//! Only the separate menu action launches a program, using an installed path.
#[cfg(target_os = "macos")]
use super::platform;
use feed::lang::book as tr;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Editor {
    Code,
    Cursor,
    Zed,
    Sublime,
    #[default]
    #[serde(other)]
    System,
}

impl Editor {
    pub(crate) const CHOICES: [Self; 5] = [
        Self::System,
        Self::Code,
        Self::Cursor,
        Self::Zed,
        Self::Sublime,
    ];

    pub(crate) fn system(&self) -> bool {
        *self == Self::System
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::System => tr::DEFAULT.get(),
            Self::Code => "VS Code",
            Self::Cursor => "Cursor",
            Self::Zed => "Zed",
            Self::Sublime => "Sublime Text",
        }
    }

    pub(crate) fn control(self) -> &'static str {
        match self {
            Self::System => "editor-system",
            Self::Code => "editor-code",
            Self::Cursor => "editor-cursor",
            Self::Zed => "editor-zed",
            Self::Sublime => "editor-sublime",
        }
    }

    fn locations(self) -> Vec<(PathBuf, &'static str)> {
        let mut places = Vec::new();
        #[cfg(target_os = "macos")]
        {
            let bundle = match self {
                Self::System => return places,
                Self::Code => "Visual Studio Code.app",
                Self::Cursor => "Cursor.app",
                Self::Zed => "Zed.app",
                Self::Sublime => "Sublime Text.app",
            };
            places.push((PathBuf::from("/Applications"), bundle));
            if let Some(home) = std::env::home_dir() {
                places.push((home.join("Applications"), bundle));
            }
        }
        #[cfg(windows)]
        {
            let program = match self {
                Self::System => return places,
                Self::Code => "Microsoft VS Code/Code.exe",
                Self::Cursor => "cursor/Cursor.exe",
                Self::Zed => "Zed/Zed.exe",
                Self::Sublime => "Sublime Text/sublime_text.exe",
            };
            if let Some(path) = std::env::var_os("LOCALAPPDATA") {
                places.push((PathBuf::from(path).join("Programs"), program));
            }
            for var in ["ProgramFiles", "ProgramFiles(x86)"] {
                if let Some(path) = std::env::var_os(var) {
                    places.push((PathBuf::from(path), program));
                }
            }
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let (binary, extra) = match self {
                Self::System => return places,
                Self::Code => ("bin/code", "visual-studio-code/code"),
                Self::Cursor => ("bin/cursor", "cursor/cursor"),
                Self::Zed => ("bin/zed", "zed/zed"),
                Self::Sublime => ("bin/subl", "sublime_text/sublime_text"),
            };
            if let Some(home) = std::env::home_dir() {
                places.push((home.join(".local"), binary));
            }
            places.push(("/usr/local".into(), binary));
            places.push(("/usr".into(), binary));
            places.push(("/opt".into(), extra));
        }
        places
    }
}

fn installed(root: &Path, relative: &str, project: Option<&Path>) -> Option<PathBuf> {
    if !root.is_absolute() {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let path = root.join(relative).canonicalize().ok()?;
    if !path.starts_with(&root) || project.is_some_and(|p| path.starts_with(p)) {
        return None;
    }
    #[cfg(target_os = "macos")]
    return (path.extension().is_some_and(|s| s == "app")
        && path.join("Contents/Info.plist").is_file())
    .then_some(path);
    #[cfg(not(target_os = "macos"))]
    {
        let meta = path.metadata().ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o111 == 0 {
                return None;
            }
        }
        meta.is_file().then_some(path)
    }
}

fn command(program: &Path, path: &Path) -> Command {
    #[cfg(target_os = "macos")]
    let mut launch = {
        let mut c = Command::new("/usr/bin/open");
        c.arg("-a").arg(program).arg("--");
        c
    };
    #[cfg(not(target_os = "macos"))]
    let mut launch = Command::new(program);
    launch
        .current_dir(program.parent().expect("installed editor"))
        .arg(path);
    launch
}

pub(super) fn open(editor: Editor, path: &Path, project: Option<&str>) -> io::Result<()> {
    if !path.is_absolute() || !path.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let project = project.map(std::fs::canonicalize).transpose()?;
    let Some(program) = editor
        .locations()
        .into_iter()
        .find_map(|(root, relative)| installed(&root, relative, project.as_deref()))
    else {
        return Err(io::Error::other(tr::EDITOR_MISSING.with(editor.name())));
    };
    let mut launch = command(&program, path);
    #[cfg(target_os = "macos")]
    return platform::checked(&mut launch);
    #[cfg(not(target_os = "macos"))]
    {
        // A single-instance application can run for hours. Don't keep an
        // executor worker waiting on its main process.
        use std::process::Stdio;
        let child = client::background(&mut launch)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        #[cfg(unix)]
        std::thread::Builder::new()
            .name("editor".into())
            .spawn(move || {
                let mut child = child;
                let _ = child.wait();
            })?;
        #[cfg(windows)]
        drop(child);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_a_known_editor_id_adds_an_action() {
        for value in [
            "../shop",
            "code --install-extension plugin",
            "custom",
            "system",
        ] {
            let json = serde_json::to_string(value).unwrap();
            assert_eq!(
                serde_json::from_str::<Editor>(&json).unwrap(),
                Editor::System
            );
        }
        assert!(Editor::System.locations().is_empty());
        for editor in Editor::CHOICES {
            assert_eq!(
                serde_json::from_str::<Editor>(&serde_json::to_string(&editor).unwrap()).unwrap(),
                editor
            );
        }
    }

    fn program(root: &Path) -> &'static str {
        #[cfg(target_os = "macos")]
        {
            fs::create_dir_all(root.join("Shop.app/Contents")).unwrap();
            fs::write(root.join("Shop.app/Contents/Info.plist"), "app").unwrap();
            "Shop.app"
        }
        #[cfg(not(target_os = "macos"))]
        {
            let path = root.join("Shop.exe");
            fs::write(&path, "program").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            }
            "Shop.exe"
        }
    }

    #[test]
    fn an_absent_editor_does_not_try_the_project_or_another_application() {
        let base = tempfile::tempdir().unwrap();
        let shop = tempfile::tempdir().unwrap();
        let project = shop.path().canonicalize().unwrap();
        let name = program(&project);
        assert!(installed(base.path(), name, Some(&project)).is_none());
        assert!(installed(&project, name, Some(&project)).is_none());
        assert!(installed(Path::new("."), name, None).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(project.join(name), base.path().join(name)).unwrap();
            assert!(installed(base.path(), name, None).is_none());
        }
    }

    #[test]
    fn an_editor_takes_one_absolute_file_argument_even_with_spaces_and_punctuation() {
        let temp = tempfile::tempdir().unwrap();
        let name = program(temp.path());
        let installed = installed(temp.path(), name, None).unwrap();
        let path = temp.path().join("-a $(anything) & stock.md");
        let launch = command(&installed, &path);
        let args = launch.get_args().collect::<Vec<_>>();
        #[cfg(target_os = "macos")]
        {
            assert_eq!(launch.get_program(), "/usr/bin/open");
            assert_eq!(
                args,
                [
                    "-a".as_ref(),
                    installed.as_os_str(),
                    "--".as_ref(),
                    path.as_os_str()
                ]
            );
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert_eq!(launch.get_program(), installed.as_os_str());
            assert_eq!(args, [path.as_os_str()]);
        }
        assert_eq!(launch.get_current_dir(), installed.parent());
    }
}
