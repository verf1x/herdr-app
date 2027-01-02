use super::*;

#[test]
fn confirmation_is_literal_and_does_not_accept_a_command() {
    for s in ["yes", "Y\n", "Д", "да"] {
        assert!(approved(s));
    }
    for s in ["", "\n", "no", "y; verify", "yes echo", "да\nчто-то"] {
        assert!(!approved(s));
    }
}

#[cfg(unix)]
mod local {
    use super::*;
    use std::{fs, os::unix::fs::symlink, path::PathBuf};

    struct Site {
        _root: tempfile::TempDir,
        machine: Machine,
        home: Home,
    }
    impl Site {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let folder = root
                .path()
                .canonicalize()
                .unwrap()
                .join("shop's folder & сайт");
            let home = Home::at(folder.join("private")).unwrap();
            Self {
                _root: root,
                machine: Machine {
                    home: wire(&folder),
                    ..Machine::default()
                },
                home,
            }
        }
        fn path(&self, part: &str) -> PathBuf {
            Path::new(&self.machine.home).join(part)
        }
        fn file(&self, part: &str, body: &str) -> PathBuf {
            let path = self.path(part);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            crate::test_script::write(&path, body);
            path
        }
        fn link(&self, part: &str, target: &Path) -> String {
            let path = self.path(part);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            symlink(target, &path).unwrap();
            wire(&path)
        }
        fn claude(&self) -> (String, PathBuf) {
            let agent = self.file(".local/share/claude/versions/2.1.0", FAKE);
            (self.link(".local/bin/claude", &agent), agent)
        }
        fn npm(&self) -> (String, PathBuf) {
            let root = ".nvm/versions/node/v24.0.0";
            let manager = self.file(&format!("{root}/bin/node"), FAKE);
            let cli = self.file(
                &format!("{root}/lib/node_modules/npm/bin/npm-cli.js"),
                "fake",
            );
            self.link(&format!("{root}/bin/npm"), &cli);
            let folder = format!("{root}/lib/node_modules/@openai/codex");
            self.file(
                &format!("{folder}/package.json"),
                r#"{"name":"@openai/codex","bin":{"codex":"./bin/codex.js"}}"#,
            );
            let agent = self.file(&format!("{folder}/bin/codex.js"), "unused");
            (self.link(&format!("{root}/bin/codex"), &agent), manager)
        }
        fn run(
            &self,
            agent: Agent,
            path: &str,
            confirm: impl FnOnce(&str) -> bool,
        ) -> Result<bool> {
            update(
                &self.home,
                &self.machine,
                agent,
                || Ok(Some(path.to_owned())),
                Words(false),
                |prompt| Ok(confirm(prompt)),
            )
        }
    }

    const FAKE: &str = "#!/bin/sh\nprintf '%s\\n' \"$PWD\" \"$@\" > \"$HOME/receipt\"\n";

    #[test]
    fn native_update_needs_approval_and_never_uses_a_project() {
        let s = Site::new();
        let (path, target) = s.claude();
        let receipt = s.path("receipt");
        let preview = |prompt: &str| {
            assert!(prompt.contains(&path) && prompt.contains(&wire(&target)));
            assert!(prompt.contains(" 'update'") && prompt.contains("shop'\\''s folder"));
            assert!(!receipt.exists());
        };
        assert!(
            !s.run(Agent::Claude, &path, |text| {
                preview(text);
                false
            })
            .unwrap()
        );
        assert!(
            s.run(Agent::Claude, &path, |text| {
                preview(text);
                true
            })
            .unwrap()
        );
        let body = fs::read_to_string(receipt).unwrap();
        let (work, args) = body.split_once('\n').unwrap();
        assert_eq!(args, "update\n");
        assert!(Path::new(work).starts_with(s.home.path()));
        assert!(!Path::new(work).exists());
    }

    #[test]
    fn a_changed_program_link_or_profile_cancels_the_confirmation() {
        for what in 0..3 {
            let s = Site::new();
            let (path, target) = s.claude();
            let change = || match what {
                0 => {
                    let new = s.file("replacement", FAKE);
                    fs::rename(new, &target).unwrap();
                }
                1 => {
                    let other = s.file(".local/share/claude/versions/2.1.1", FAKE);
                    fs::remove_file(&path).unwrap();
                    symlink(other, &path).unwrap();
                }
                _ => {
                    Profile {
                        command: wire(&target),
                        ..Profile::default()
                    }
                    .save(s.home.path(), "claude", &Profile::default())
                    .unwrap();
                }
            };
            assert!(
                s.run(Agent::Claude, &path, |_| {
                    change();
                    true
                })
                .is_err()
            );
            if what == 2 {
                assert!(
                    s.run(Agent::Claude, &path, |_| panic!("profile not allowed"))
                        .is_err()
                );
            }
            assert!(!s.path("receipt").exists());
        }
    }

    #[test]
    fn a_known_npm_package_uses_only_its_node_cli_and_global_prefix() {
        let s = Site::new();
        let (path, manager) = s.npm();
        let prefix = manager.parent().unwrap().parent().unwrap();
        assert!(
            s.run(Agent::Codex, &path, |prompt| {
                assert!(prompt.contains("Codex · npm") && prompt.contains("'--prefix'"));
                assert!(prompt.contains("'@openai/codex@latest'"));
                true
            })
            .unwrap()
        );
        let text = fs::read_to_string(s.path("receipt")).unwrap();
        assert_eq!(
            text.split_once('\n').unwrap().1,
            format!(
                "{}/lib/node_modules/npm/bin/npm-cli.js\ninstall\n--global\n--prefix\n{}\n@openai/codex@latest\n",
                prefix.display(),
                prefix.display()
            )
        );
    }

    #[test]
    fn npm_shims_mismatched_metadata_or_a_new_manager_cannot_switch_the_recipe() {
        let s = Site::new();
        let (path, manager) = s.npm();
        let m = &s.machine;
        let agent = Agent::Codex;
        let target = Path::new(&path).canonicalize().unwrap();
        assert!(m.inspect(agent, &path).is_some());
        let shim = s.link("shop/node_modules/.bin/codex", &target);
        assert!(m.inspect(agent, &shim).is_none());
        let changed = s.file("other", FAKE);
        assert!(
            s.run(agent, &path, |_| {
                fs::rename(changed, &manager).unwrap();
                true
            })
            .is_err()
        );
        let manifest = target
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("package.json");
        for bad in [
            r#"{"name":"wrong","bin":{"codex":"bin/codex.js"}}"#,
            r#"{"name":"@openai/codex","bin":{"codex":"something-else"}}"#,
            r#"{"name":"@openai/codex","bin":{"codex":"../codex/bin/codex.js"}}"#,
        ] {
            fs::write(&manifest, bad).unwrap();
            assert!(m.inspect(agent, &path).is_none());
        }
        assert!(!s.path("receipt").exists());
    }

    #[test]
    fn an_unknown_installer_or_injected_terminal_text_never_gets_a_prompt() {
        let s = Site::new();
        for name in [
            ".local/bin/other",
            "shop/bin/claude",
            "shop/bin/\u{1b}[Aclaude",
            "shop/bin/\u{202e}claude",
        ] {
            let path = s.file(name, FAKE);
            assert!(
                s.run(Agent::Claude, &wire(&path), |_| panic!("no command"))
                    .is_err()
            );
        }
        assert!(!s.path("receipt").exists());
    }

    #[test]
    fn old_codex_cannot_interpret_update_as_a_message() {
        let s = Site::new();
        let binary=s.file(".codex/packages/standalone/releases/0.1.0/bin/codex",
            "#!/bin/sh\n[ \"$1\" = --help ] && { printf 'Commands:\\n  login   help\\n\\nNotes:\\n  update   a project'; exit 0; }\n: > \"$HOME/receipt\"\n");
        let link = s.link(".local/bin/codex", &binary);
        assert!(s.run(Agent::Codex, &link, |_| true).is_err());
        assert!(!s.path("receipt").exists());
        s.file(".codex/packages/standalone/releases/0.1.0/bin/codex", "#!/bin/sh\n[ \"$1\" = --help ] && { printf 'Commands:\\n  update   ; ignored'; exit 0; }\nprintf '%s\\n' \"$@\" > \"$HOME/receipt\"\n");
        assert!(s.run(Agent::Codex, &link, |_| true).unwrap());
        assert_eq!(fs::read_to_string(s.path("receipt")).unwrap(), "update\n");
    }
}

#[test]
fn a_brew_upgrade_keeps_the_installed_cask_and_its_exact_channel() {
    use super::detect::cask;
    let claude = "/opt/homebrew/bin/claude";
    let codex = "/usr/local/bin/codex";
    let latest = "/opt/homebrew/Caskroom/claude-code@latest/2.1.1/claude";
    let stable = "/opt/homebrew/Caskroom/claude-code/2.1.0/claude";
    assert_eq!(
        cask(Agent::Claude, claude, latest),
        Some(("/opt/homebrew", "claude-code@latest"))
    );
    assert_eq!(
        cask(Agent::Claude, claude, stable),
        Some(("/opt/homebrew", "claude-code"))
    );
    assert_eq!(
        cask(
            Agent::Codex,
            codex,
            "/usr/local/Caskroom/codex/0.1.0/bin/codex"
        ),
        Some(("/usr/local", "codex"))
    );
    assert_eq!(cask(Agent::Claude, "/usr/local/bin/claude", latest), None);
    assert_eq!(
        cask(
            Agent::Claude,
            claude,
            "/opt/homebrew/Caskroom/claude-code/2.1.0/other"
        ),
        None
    );
    assert_eq!(cask(Agent::Codex, codex, stable), None);
}

#[cfg(windows)]
#[test]
fn a_windows_npm_install_uses_node_and_never_a_batch_file_or_a_project_executable() {
    use std::fs;
    let root = tempfile::tempdir().unwrap();
    let folder = wire(&root.path().canonicalize().unwrap());
    let site = Machine {
        windows: true,
        home: folder.clone(),
        programs: format!("{folder}/Program Files"),
        roaming: format!("{folder}/Roaming"),
        ..Machine::default()
    };
    let prefix = format!("{}/npm", site.roaming);
    let agent = format!("{prefix}/node_modules/@openai/codex");
    let path = format!(
        "{agent}/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/codex/codex.exe"
    );
    let node = format!("{}/nodejs/node.exe", site.programs);
    let cli = format!("{}/nodejs/node_modules/npm/bin/npm-cli.js", site.programs);
    let shim = format!("{prefix}/codex.cmd");
    for name in [&path, &node, &cli, &shim, &format!("{agent}/bin/codex.js")] {
        fs::create_dir_all(Path::new(name).parent().unwrap()).unwrap();
        fs::write(name, "test").unwrap();
    }
    fs::write(
        format!("{agent}/package.json"),
        r#"{"name":"@openai/codex","bin":"bin/codex.js"}"#,
    )
    .unwrap();
    let plan = site.inspect(Agent::Codex, &path).unwrap();
    assert_eq!(
        plan.argv,
        [
            node,
            cli,
            "install".into(),
            "--global".into(),
            "--prefix".into(),
            prefix,
            "@openai/codex@latest".into()
        ]
    );
    assert!(site.inspect(Agent::Codex, &shim).is_none());
    let project = format!("{folder}/shop/codex.exe");
    fs::create_dir_all(Path::new(&project).parent().unwrap()).unwrap();
    fs::copy(&path, &project).unwrap();
    assert!(site.inspect(Agent::Codex, &project).is_none());
}

#[cfg(windows)]
#[test]
fn the_windows_claude_installer_requires_the_same_file_identity() {
    use std::fs;
    let root = tempfile::tempdir().unwrap();
    let folder = wire(&root.path().canonicalize().unwrap());
    let site = Machine {
        windows: true,
        home: folder.clone(),
        ..Machine::default()
    };
    let link = format!("{folder}/.local/bin/claude.exe");
    let original = format!("{folder}/.local/share/claude/versions/2.1.1.exe");
    for name in [&link, &original] {
        fs::create_dir_all(Path::new(name).parent().unwrap()).unwrap();
        fs::write(name, "test").unwrap();
    }
    assert!(site.inspect(Agent::Claude, &link).is_none());
    fs::remove_file(&link).unwrap();
    fs::hard_link(&original, &link).unwrap();
    let plan = site.inspect(Agent::Claude, &link).unwrap();
    assert_eq!(plan.argv, [original, "update".into()]);
}
