//! Only fixed, read-only Git operations go through Core's exec channel.
//! The cwd, file and search terms are separate arguments on that machine.
use super::{Core, Watch, connections, machine, valid_address};
use desk::remote::{Content, Entry, Kind, Problem, Query, Reply, Target};
use std::sync::{Arc, Mutex};

const LIMIT: usize = 2 * 1024 * 1024;
const MAX_ROWS: usize = 20_000;

type Run = fn(&str, &str, &[String], Option<String>) -> Result<(i32, Vec<u8>, Vec<u8>), String>;
type Git<'a> = dyn Fn(&[&str]) -> Result<Vec<u8>, Problem> + 'a;

/// A subscription belongs to a single panel. No polling and no new Core
/// process on each keystroke. A refresh starts from a new listing.
pub(in crate::native::terminals) fn reader() -> Arc<desk::remote::Read> {
    reader_with(crate::mods::run_remote)
}

fn reader_with(run: Run) -> Arc<desk::remote::Read> {
    let active = Mutex::new(None);
    Arc::new(move |target, expected, query| {
        let mut line = active.lock().map_err(|_| Problem::Unavailable)?;
        let result = observe(&mut line, target, expected, query, run);
        if matches!(result, Err(Problem::Unavailable)) {
            *line = None;
        }
        result
    })
}

#[cfg(all(test, unix))]
mod live;

fn observe(
    line: &mut Option<Watch>,
    target: &Target,
    expected: Option<&str>,
    query: &Query,
    run: Run,
) -> Result<Reply, Problem> {
    if expected.is_none() {
        if matches!(query, Query::Read(_)) {
            return Err(Problem::Unavailable);
        }
        let core = Core::connect().map_err(|_| Problem::Unavailable)?;
        *line = Some(Watch::start(&core).map_err(|_| Problem::Unavailable)?);
    }
    let line = line.as_ref().ok_or(Problem::Unavailable)?;
    if !line.continuous() {
        return Err(Problem::Unavailable);
    }
    let result = read_with(&line.core, target, expected, query, run);
    if !line.continuous() {
        return Err(Problem::Unavailable);
    }
    result
}

fn read_with(
    core: &Core,
    target: &Target,
    expected: Option<&str>,
    query: &Query,
    run: Run,
) -> Result<Reply, Problem> {
    let on = target.machine.as_str();
    if !valid_address(&target.terminal)
        || machine(&target.terminal) != Some(on)
        || on.starts_with('-')
        || on.trim() != on
        || !feed::places::absolute(&target.folder)
        || target.folder.chars().any(char::is_control)
    {
        return Err(Problem::Unavailable);
    }
    let current = || connections(core).remove(on).ok_or(Problem::Unavailable);
    let connection = current()?;
    if expected.is_some_and(|id| id != connection) {
        return Err(Problem::Unavailable);
    }
    let git = |args: &[&str]| {
        let options = [
            "--no-pager",
            "--no-optional-locks",
            "--literal-pathspecs",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "color.ui=false",
        ];
        let argv = options
            .iter()
            .chain(args)
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        let (code, out, _) =
            run(on, "git", &argv, Some(target.folder.clone())).map_err(|_| Problem::Unavailable)?;
        if current()? != connection || !(code == 0 || (code == 1 && args[0] == "grep")) {
            return Err(Problem::Unavailable);
        }
        if out.len() > LIMIT {
            return Err(Problem::TooLarge);
        }
        Ok(out)
    };
    let content = match query {
        Query::Files => Content::Entries(files(&git)?),
        Query::Changes => Content::Entries(changes(&git)?),
        Query::Search(words) => Content::Entries(search(&git, words)?),
        Query::Read(entry) => Content::Text(preview(&git, entry)?),
    };
    Ok(Reply {
        connection,
        content,
    })
}

/// A name from the listing can only select a leaf inside its directory.
/// Keep it in Git's slash syntax even when the viewer runs on Windows.
fn leaf(name: &str) -> bool {
    name.len() <= 4096
        && !name.contains(['\\', ':'])
        && !name.chars().any(char::is_control)
        && name.split('/').all(|component| {
            !matches!(component, "" | "." | "..") && !component.eq_ignore_ascii_case(".git")
        })
}

fn row(name: &str, kind: Kind, detail: &str) -> Entry {
    Entry {
        name: name.into(),
        detail: detail.into(),
        kind,
        line: None,
    }
}

fn limited(rows: impl Iterator<Item = Entry>) -> Result<Vec<Entry>, Problem> {
    let rows = rows.take(MAX_ROWS + 1).collect::<Vec<_>>();
    if rows.len() > MAX_ROWS {
        Err(Problem::TooLarge)
    } else {
        Ok(rows)
    }
}

fn files(git: &Git<'_>) -> Result<Vec<Entry>, Problem> {
    let bytes = git(&[
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
        "--",
        ".",
    ])?;
    let names = bytes
        .split(|b| *b == 0)
        .filter_map(|s| std::str::from_utf8(s).ok())
        .filter(|s| leaf(s));
    let mut files = limited(names.map(|name| row(name, Kind::File, "")))?;
    files.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    files.dedup();
    Ok(files)
}

fn changes(git: &Git<'_>) -> Result<Vec<Entry>, Problem> {
    // Porcelain names are repository-relative even in a subdirectory.
    let prefix = git(&["rev-parse", "--show-prefix"])?;
    let prefix = std::str::from_utf8(&prefix)
        .map_err(|_| Problem::Unsupported)?
        .trim_end_matches(['\n', '\r']);
    let bytes = git(&[
        "status",
        "--porcelain=v1",
        "--no-renames",
        "-z",
        "--ignore-submodules=all",
        "--untracked-files=all",
        "--",
        ".",
    ])?;
    limited(bytes.split(|b| *b == 0).filter_map(|s| {
        let text = std::str::from_utf8(s).ok()?;
        let name = text.get(3..)?.strip_prefix(prefix).filter(|s| leaf(s))?;
        let code = text.get(..2)?.trim();
        let kind = if code == "??" || code.starts_with('A') {
            Kind::Added
        } else {
            Kind::Change
        };
        Some(row(name, kind, code))
    }))
}

fn search(git: &Git<'_>, words: &str) -> Result<Vec<Entry>, Problem> {
    if words.is_empty() || words.len() > 512 || words.chars().any(char::is_control) {
        return Err(Problem::Unsupported);
    }
    let bytes = git(&[
        "grep",
        "-z",
        "-n",
        "-I",
        "-i",
        "--no-textconv",
        "--no-color",
        "--no-index",
        "--exclude-standard",
        "--threads=1",
        "-F",
        "-e",
        words,
        "--",
        ".",
    ])?;
    limited(bytes.split(|b| *b == b'\n').filter_map(|line| {
        let mut fields = line.splitn(3, |b| *b == 0);
        let name = std::str::from_utf8(fields.next()?).ok()?;
        if !leaf(name) {
            return None;
        }
        let line = std::str::from_utf8(fields.next()?)
            .ok()?
            .parse::<usize>()
            .ok()?;
        let mut entry = row(name, Kind::File, "");
        entry.line = Some(line);
        entry.detail = String::from_utf8_lossy(fields.next()?)
            .trim()
            .chars()
            .take(240)
            .collect();
        Some(entry)
    }))
}

fn preview(git: &Git<'_>, entry: &Entry) -> Result<String, Problem> {
    let path = &entry.name;
    if !leaf(path) {
        return Err(Problem::Unsupported);
    }
    let bytes = if entry.kind == Kind::Change {
        git(&[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--no-color",
            "--ignore-submodules=all",
            "--relative",
            "HEAD",
            "--",
            path,
        ])?
    } else {
        // Work-tree grep visits regular files and skips links, including
        // a replaced leading directory. It cannot run a textconv command.
        git(&[
            "grep",
            "-a",
            "-h",
            "--no-color",
            "--no-textconv",
            "--no-index",
            "--threads=1",
            "--max-depth=0",
            "-e",
            "^",
            "--",
            path,
        ])?
    };
    let text = String::from_utf8(bytes).map_err(|_| Problem::Unsupported)?;
    if text.contains('\0') {
        return Err(Problem::Unsupported);
    }
    if text.lines().take(MAX_ROWS + 1).count() > MAX_ROWS
        || text.lines().any(|line| line.len() > 16_384)
    {
        return Err(Problem::TooLarge);
    }
    if entry.kind == Kind::Added {
        Ok(text.lines().map(|s| format!("+{s}\n")).collect())
    } else {
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hc::with_test_rpc;
    use serde_json::json;

    fn target(name: &str) -> Target {
        Target {
            machine: name.into(),
            folder: "/work/shop".into(),
            terminal: format!("{name}/t1"),
        }
    }

    fn core(mut instance: impl FnMut() -> u64 + Send + 'static) -> Arc<Core> {
        with_test_rpc(move |request| {
            assert_eq!(request["method"], "machine.list");
            let id = format!("a-{}", instance());
            Some(Ok(json!({"machines":[
                {"state":"connected","name":"shop","id":id,"target":"shop"},
                {"state":"connected","name":"site","id":"b","target":"site","since_ms":null}
            ]})))
        })
    }

    #[test]
    fn identical_remote_paths_use_the_machine_for_each_read_search_and_diff() {
        let core = core(|| 1);
        for name in ["shop", "site"] {
            let target = target(name);
            let read = |stamp, q| {
                read_with(&core, &target, stamp, &q, |on, program, args, folder| {
                    assert_eq!(program, "git");
                    assert_eq!(folder.as_deref(), Some("/work/shop"));
                    assert!(args.contains(&"--literal-pathspecs".into()));
                    let has = |s: &str| args.iter().any(|a| a == s);
                    let result = if has("ls-files") {
                        "stock file\0".into()
                    } else if has("rev-parse") {
                        "orders/\n".into()
                    } else if has("status") {
                        " M orders/stock file\0 M other/stock file\0".into()
                    } else if has("diff") {
                        assert!(args.ends_with(&["--".into(), "stock file".into()]));
                        format!("+{on}\n")
                    } else if has("-F") {
                        assert!(args.ends_with(&[
                            "-e".into(),
                            "-order".into(),
                            "--".into(),
                            ".".into()
                        ]));
                        format!("stock file\0{}\0{on}\n", 2)
                    } else {
                        assert!(has("grep") && args.ends_with(&["--".into(), "stock file".into()]));
                        format!("{on}\n")
                    };
                    Ok((0, result.into_bytes(), vec![]))
                })
                .unwrap()
            };
            let list = read(None, Query::Files);
            let stamp = Some(list.connection.as_str());
            let Content::Entries(files) = list.content else {
                panic!()
            };
            let Content::Text(text) = read(stamp, Query::Read(files[0].clone())).content else {
                panic!()
            };
            assert_eq!(text, format!("{name}\n"));
            let Content::Entries(hits) = read(stamp, Query::Search("-order".into())).content else {
                panic!()
            };
            assert_eq!(hits[0].line, Some(2));
            assert_eq!(hits[0].detail, name);
            let Content::Entries(changes) = read(stamp, Query::Changes).content else {
                panic!()
            };
            assert_eq!(changes.len(), 1);
            let Content::Text(diff) = read(stamp, Query::Read(changes[0].clone())).content else {
                panic!()
            };
            assert_eq!(diff, format!("+{name}\n"));
        }
    }

    #[test]
    fn a_remote_disconnect_or_replacement_invalidates_the_result_and_the_file_handle() {
        let mut at = 0;
        let changes = core(move || {
            at += 1;
            at
        });
        let shop = target("shop");
        let old = read_with(&changes, &shop, None, &Query::Files, |_, _, _, _| {
            Ok((0, b"wrong\0".to_vec(), vec![]))
        });
        assert!(matches!(old, Err(Problem::Unavailable)));
        let stable = core(|| 1);
        let list = read_with(&stable, &shop, None, &Query::Files, |_, _, _, _| {
            Ok((0, vec![], vec![]))
        })
        .unwrap();
        let file = Query::Read(row("stock", Kind::File, ""));
        for stale in [target("shop"), target("other"), target("site")] {
            assert!(
                read_with(
                    &changes,
                    &stale,
                    Some(&list.connection),
                    &file,
                    |_, _, _, _| { panic!("unexpected command after reconnect") }
                )
                .is_err()
            );
        }
        assert!(
            read_with(&stable, &shop, None, &Query::Files, |_, _, _, _| Err(
                "offline".into()
            ))
            .is_err()
        );
    }

    #[test]
    fn a_remote_filename_cannot_select_a_parent_device_or_local_path() {
        for name in [
            "",
            "/tmp/file",
            "../file",
            "a/.git/file",
            "a/../b",
            "C:\\file",
            "a\0b",
            "a\nb",
        ] {
            assert_eq!(
                preview(&|_| panic!("unexpected query"), &row(name, Kind::File, "")),
                Err(Problem::Unsupported)
            );
        }
        let file = row("stock", Kind::File, "");
        assert_eq!(
            preview(&|_| Ok(b"a\0b".to_vec()), &file),
            Err(Problem::Unsupported)
        );
        assert_eq!(
            preview(&|_| Ok(vec![b'\n'; MAX_ROWS + 1]), &file),
            Err(Problem::TooLarge)
        );
    }

    #[cfg(unix)]
    #[test]
    fn remote_git_operations_read_an_isolated_worktree_below_the_repo_root() {
        use std::{
            fs,
            os::unix::fs::symlink,
            path::{Path, PathBuf},
            process::Command,
        };

        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        fn git(cwd: &Path) -> Command {
            let mut git = Command::new("git");
            git.current_dir(cwd)
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap())
                .env("HOME", cwd)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_TERMINAL_PROMPT", "0");
            git
        }
        let dir = std::env::temp_dir().join(format!("hn-remote-git-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = Scratch(dir);
        let project = root.0.join("shop");
        let nested = project.join("stock list");
        fs::create_dir_all(&nested).unwrap();
        let file = nested.join("-items.csv");
        fs::write(&file, "old\n").unwrap();
        for args in [
            &["init", "-q"][..],
            &["add", "."],
            &[
                "-c",
                "user.name=Shop",
                "-c",
                "user.email=shop@example.test",
                "commit",
                "-qm",
                "stock",
            ],
        ] {
            assert!(git(&project).args(args).status().unwrap().success());
        }
        let index = project.join(".git/index");
        let original = fs::read(&index).unwrap();
        fs::write(&file, "first\norder\n").unwrap();
        fs::write(nested.join("added file"), "new\n").unwrap();
        fs::write(root.0.join("outside"), "unrelated\n").unwrap();
        symlink(root.0.join("outside"), nested.join("link")).unwrap();
        symlink(&root.0, nested.join("alias")).unwrap();

        let core = core(|| 1);
        let mut shop = target("shop");
        shop.folder = nested.to_str().unwrap().to_owned();
        let read = |q| {
            read_with(&core, &shop, None, &q, |on, program, args, folder| {
                assert_eq!(on, "shop");
                assert_eq!(program, "git");
                let output = git(Path::new(&folder.unwrap()))
                    .args(args)
                    .output()
                    .unwrap();
                Ok((output.status.code().unwrap(), output.stdout, output.stderr))
            })
            .unwrap()
            .content
        };
        let Content::Entries(names) = read(Query::Files) else {
            panic!()
        };
        assert_eq!(names[0].name, "-items.csv");
        let Content::Entries(matches) = read(Query::Search("ORDER".into())) else {
            panic!()
        };
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].line, Some(2));
        let Content::Text(text) = read(Query::Read(matches[0].clone())) else {
            panic!()
        };
        assert_eq!(text, "first\norder\n");
        let Content::Entries(changes) = read(Query::Changes) else {
            panic!()
        };
        assert_eq!(changes[0].name, "-items.csv");
        let Content::Text(diff) = read(Query::Read(changes[0].clone())) else {
            panic!()
        };
        assert!(diff.contains("-old\n+first\n+order\n"));
        let added = changes.iter().find(|f| f.name == "added file").unwrap();
        let Content::Text(diff) = read(Query::Read(added.clone())) else {
            panic!()
        };
        assert_eq!(diff, "+new\n");
        for name in ["link", "alias/outside"] {
            let Content::Text(text) = read(Query::Read(row(name, Kind::File, ""))) else {
                panic!()
            };
            assert!(text.is_empty());
        }
        assert_eq!(fs::read(index).unwrap(), original);
    }
}
