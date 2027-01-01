//! The unmodified app plugin from herdr-kit/herdr/agent,
//! 2566b4ce7b71f0618f932f6798fbb02423a8b470, MIT (THIRD-PARTY-NOTICES).
//! Only the chat process gets the path. Do not load any extra files, hooks
//! or executables from an existing plugin or the user's working directory.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::LazyLock;

const DIRECTORY: &str = "chat-plugin-2566b4c";
static ASSETS: LazyLock<BTreeMap<&str, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../assets/herdr-agent.json"))
        .expect("bundled chat plugin")
});

fn matches(dir: &Path) -> bool {
    let mut expected = BTreeSet::new();
    for &name in ASSETS.keys() {
        let path = dir.join(name);
        for p in path.ancestors().take_while(|p| *p != dir) {
            expected.insert(p.to_owned());
        }
    }
    let mut pending = vec![dir.to_owned()];
    while let Some(p) = pending.pop() {
        if !fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()) {
            return false;
        }
        let Ok(entries) = fs::read_dir(p) else {
            return false;
        };
        for entry in entries {
            let Ok(entry) = entry else { return false };
            if !expected.remove(&entry.path()) {
                return false;
            }
            let Ok(t) = entry.file_type() else {
                return false;
            };
            if t.is_dir() {
                pending.push(entry.path())
            } else if !t.is_file() {
                return false;
            }
        }
    }
    expected.is_empty()
        && ASSETS.iter().all(|(name, data)| {
            let path = dir.join(name);
            fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() == data.len() as u64)
                && fs::read(path).ok().as_deref() == Some(data.as_bytes())
        })
}

pub(super) fn prepare(home: &Home) -> Result<()> {
    let dir = home.path().join(DIRECTORY);
    if !dir.try_exists()? {
        let staging = tempfile::tempdir_in(home.path())?;
        for (name, data) in ASSETS.iter() {
            let path = staging.path().join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            client::create_private(&path, data.as_bytes())?;
        }
        fs::rename(staging.path(), &dir)?;
    }
    ensure!(matches(&dir), "Unexpected chat plugin contents");
    Ok(())
}

pub(crate) fn attach(
    home: &Home,
    agent: agents::Agent,
    program: &mut agents::Program,
    bridge: &mut dyn agents::Bridge,
    previous: Option<&str>,
) {
    let dir: PathBuf = home.path().join(DIRECTORY);
    if !matches(&dir) {
        return;
    }
    let Some(path) = dir.to_str() else { return };
    let Ok(path) = crate::wsl::folder(path) else {
        return;
    };
    match agent {
        agents::Agent::Claude => {
            program
                .args
                .extend(["--plugin-dir".into(), path.into_owned()]);
            // Only grant the private CLI's read and display commands. In
            // particular, "projects" must not also match "project add".
            let bin = home.path().join("bin");
            let ours = std::env::current_exe().is_ok_and(|exe| {
                #[cfg(unix)]
                return fs::read_link(bin.join("kit")).is_ok_and(|p| p == exe);
                #[cfg(windows)]
                super::windows::same(&bin.join("kit.exe"), &exe)
            });
            if ours && std::env::join_paths([&bin]).is_ok() {
                let rules = ["threads", "projects", "help", "read:*", "find:*", "show:*"]
                    .map(|subcommand| format!("Bash(kit {subcommand})"))
                    .join(",");
                program.args.extend(["--allowedTools".into(), rules]);
            }
        }
        _ => bridge.guides(&format!("{path}/skills"), previous),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_packaged_plugin_is_loaded() {
        let folder = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&folder).unwrap();
        let home = Home::at(folder.clone()).unwrap();
        prepare(&home).unwrap();
        let root = home.path().join(DIRECTORY);
        for name in ["show", "threads", "visual"] {
            let path = root.join(format!("skills/{name}/SKILL.md"));
            assert!(
                fs::read_to_string(path)
                    .unwrap()
                    .starts_with(&format!("---\nname: {name}\n"))
            );
        }
        prepare(&home).unwrap();
        fs::write(root.join("extra"), "extra").unwrap();
        assert!(prepare(&home).is_err());
        assert_eq!(fs::read_to_string(root.join("extra")).unwrap(), "extra");
        fs::remove_dir_all(folder).unwrap();
    }
}
