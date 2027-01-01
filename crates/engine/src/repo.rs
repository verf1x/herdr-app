//! What changed in a checkout, asked of the person's own `git`. Nothing here
//! writes, and nothing runs on the thread of the engine: git may take long.

use std::collections::{BTreeMap, HashMap};
mod count;
mod merge;
pub use merge::merge;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
#[cfg(test)]
use std::time::SystemTime;
use std::time::{Duration, Instant};
use talk::{About, Changed, Changes, Commit, Diff, How, Scope, Tree, Trouble, Wanted};

type Told<T> = Result<T, Trouble>;

/// A lock of another program or a disk that sleeps must not hold a view for ever.
const WAIT: Duration = Duration::from_secs(30);
/// A new file that is larger is not read.
const BIG: u64 = 2 << 20;
/// New files that are told of.
const NEW: usize = 3_000;
/// Commits to choose from.
const COMMITS: &str = "40";
/// Diffs that are made at once, and told together.
const TOGETHER: usize = 12;
/// The tree of a commit with nothing in it.
const EMPTY: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// What a branch made by the app began from, in the settings of the repository:
/// it goes with the branch. herdr-kit writes the same.
const BASE: &str = "kit-base";

/// A slow lookup of the base branch consumes the same deadline as
/// the diff. Even optional probes must not restart a thirty-second wait.
#[derive(Clone, Copy)]
struct Query<'a> {
    root: &'a Path,
    due: Instant,
}

impl<'a> Query<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            due: Instant::now() + WAIT,
        }
    }

    fn git(self, args: &[&str]) -> Told<String> {
        self.read(args, &[0])
    }

    fn read(self, args: &[&str], fine: &[i32]) -> Told<String> {
        let left = self.due.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(slow(args, WAIT));
        }
        run(self.root, args, fine, left).map_err(|why| match why {
            Trouble::Slow(..) => slow(args, WAIT),
            _ => why,
        })
    }
}

fn slow(args: &[&str], wait: Duration) -> Trouble {
    let what = args.iter().find(|a| !a.starts_with('-')).unwrap_or(&"");
    Trouble::Slow((*what).into(), wait.as_secs())
}

pub(crate) fn run(root: &Path, args: &[&str], fine: &[i32], wait: Duration) -> Told<String> {
    limited(root, args, fine, wait, u64::MAX)
}

pub(crate) fn limited(
    root: &Path,
    args: &[&str],
    fine: &[i32],
    wait: Duration,
    bytes: u64,
) -> Told<String> {
    let due = Instant::now() + wait;
    if !root.is_dir() {
        return Err(Trouble::Gone);
    }
    let mut git = Command::new("git");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A helper can outlive Git while holding one of our pipes.
        git.process_group(0);
    }
    // `diff` writes the index anew when a file was touched and not changed,
    // whatever `--no-optional-locks` says: an agent that commits at that moment
    // would fail on the lock.
    for setting in [
        "core.quotepath=off",
        "credential.interactive=false",
        "core.fsmonitor=false",
        "diff.autoRefreshIndex=false",
        "diff.mnemonicPrefix=false",
        "color.ui=false",
        "color.diff=false",
        "diff.submodule=short",
    ] {
        git.args(["-c", setting]);
    }
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        git.env_remove(name);
    }
    git.args(args)
        .current_dir(root)
        // Even a read can otherwise try to fetch a missing partial-clone blob.
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let says = |e: std::io::Error| Trouble::Says(e.to_string());
    let mut child = crate::kin::spawn(&mut git).map_err(says)?;
    let (done, ends) = mpsc::channel();
    let (mut out, mut err) = (child.stdout.take(), child.stderr.take());
    thread::spawn(move || {
        let read = move |from: &mut dyn Read| {
            let mut all = vec![];
            let _ = from.take(bytes.saturating_add(1)).read_to_end(&mut all);
            all
        };
        let words = thread::spawn(move || err.as_mut().map(|e| read(e)).unwrap_or_default());
        let out = out.as_mut().map(|o| read(o)).unwrap_or_default();
        let _ = done.send((out, words.join().unwrap_or_default()));
    });
    let left = || due.saturating_duration_since(Instant::now());
    let output = ends.recv_timeout(left()).ok();
    // Closing stdout and stderr is not proof that the process exited.
    let mut status = None;
    while output.is_some() {
        status = child.try_wait().map_err(says)?;
        if status.is_some() || left().is_zero() {
            break;
        }
        thread::sleep(left().min(Duration::from_millis(1)));
    }
    let (Some((out, words)), Some(status)) = (output, status) else {
        #[cfg(unix)]
        {
            // SAFETY: this new group has our own unreaped child as its leader.
            let pid = child.id() as i32;
            if pid > 1 {
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        return Err(slow(args, wait));
    };
    if out.len() as u64 > bytes || words.len() as u64 > bytes {
        return Err(Trouble::Says("too much output from Git".into()));
    }
    if !fine.contains(&status.code().unwrap_or(-1)) {
        let words = String::from_utf8_lossy(&words);
        if words.to_lowercase().contains("not a git repository") {
            return Err(Trouble::NoRepository);
        }
        // After the reason git may explain all of its options.
        let why = words.split("\nusage:").next().unwrap_or("").trim();
        return Err(Trouble::Says(why.into()));
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn word(repo: Query<'_>, args: &[&str]) -> Option<String> {
    let word = repo.git(args).ok()?.trim().to_owned();
    (!word.is_empty()).then_some(word)
}

fn head(repo: Query<'_>) -> String {
    word(repo, &["rev-parse", "--verify", "-q", "HEAD"]).unwrap_or(EMPTY.into())
}

fn current_branch(repo: Query<'_>) -> Option<String> {
    let name = word(repo, &["symbolic-ref", "-q", "HEAD"])?;
    name.strip_prefix("refs/heads/").map(str::to_owned)
}

/// Where the commits of this branch start, and what it began from. On the
/// default branch those are the ones not pushed. None: there are none.
fn base(repo: Query<'_>) -> Option<(String, String)> {
    let head = word(repo, &["rev-parse", "HEAD"])?;
    let own = current_branch(repo);
    let own = own.and_then(|b| {
        let name = format!("branch.{b}.{BASE}");
        word(repo, &["config", "--get", &name])
    });
    // Short revision names resolve tags before branches. A stale tag must
    // never bring shared commits back into the branch diff.
    let configured = own.into_iter().flat_map(|name| {
        if name.starts_with("refs/heads/") || name.starts_with("refs/remotes/") {
            vec![name]
        } else {
            vec![format!("refs/heads/{name}"), format!("refs/remotes/{name}")]
        }
    });
    let usual = [
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
        "refs/remotes/origin/master",
        "refs/heads/main",
        "refs/heads/master",
    ];
    for from in configured.chain(usual.map(String::from)) {
        if let Some(at) = word(repo, &["merge-base", "HEAD", &from]) {
            let name = word(repo, &["symbolic-ref", "-q", &from]).unwrap_or(from);
            let name = name
                .strip_prefix("refs/heads/")
                .or_else(|| name.strip_prefix("refs/remotes/"))
                .unwrap_or(&name);
            return (at != head).then(|| (at, name.into()));
        }
    }
    None
}

/// The two sides of a scope; without a second one: the files on the disk.
fn sides(repo: Query<'_>, scope: &Scope) -> Told<(String, Option<String>)> {
    Ok(match scope {
        Scope::Work => (head(repo), None),
        Scope::Branch => {
            let from = base(repo).map_or_else(|| head(repo), |b| b.0);
            (from, Some("HEAD".into()))
        }
        Scope::Commit(id) if !id.is_empty() && id.bytes().all(|c| c.is_ascii_hexdigit()) => {
            let before = format!("{id}^1");
            let before = word(repo, &["rev-parse", "--verify", "-q", &before]);
            (before.unwrap_or(EMPTY.into()), Some(id.clone()))
        }
        Scope::Commit(id) => return Err(Trouble::Says(format!("no commit {id:?}"))),
        Scope::Turn { .. } => return Err(Trouble::Says("not a Git revision".into())),
    })
}

/// Recent local branches for the new conversation menu. A checked out
/// branch stays available even if it is older than the last 300.
pub(crate) fn branches(root: &Path) -> Told<(Vec<Tree>, Vec<String>)> {
    let repo = Query::new(root);
    let list = repo.git(&["worktree", "list", "--porcelain", "-z"])?;
    let names = repo.git(&[
        "for-each-ref",
        "--sort=-committerdate",
        "--count=300",
        "--format=%(refname:strip=2)",
        "refs/heads",
    ])?;
    let reserved: std::collections::HashSet<_> =
        client::place::worktree::archived_branches(&list).collect();
    Ok((
        trees(&list),
        names
            .lines()
            .filter(|n| !reserved.contains(n))
            .map(String::from)
            .collect(),
    ))
}

fn trees(list: &str) -> Vec<Tree> {
    let of = |tree: &str| {
        if client::place::worktree::archived(tree) {
            return None;
        }
        let get = |name: &str| tree.split('\0').find_map(|l| l.strip_prefix(name));
        let path = get("worktree ")?;
        (get("bare").is_none() && Path::new(path).is_dir()).then(|| Tree {
            path: path.into(),
            branch: get("branch refs/heads/").map(str::to_owned),
        })
    };
    list.split("\0\0").filter_map(of).collect()
}

/// Of `--numstat -z`: lines that came and went, by the path.
fn numbers(list: &str) -> HashMap<&str, (u32, u32)> {
    let of = |line| {
        let mut parts = str::trim_start_matches(line, '\n').splitn(3, '\t');
        let mut number = || Some(parts.next()?.parse().unwrap_or(0));
        let numbers = (number()?, number()?);
        Some((parts.next()?, numbers))
    };
    list.split('\0').filter_map(of).collect()
}

fn how(mark: &str) -> How {
    match mark {
        "A" => How::Added,
        "D" => How::Deleted,
        "U" => How::Conflict,
        "T" => How::TypeChanged,
        _ => How::Changed,
    }
}

/// Files that differ between two sides.
fn changed(repo: Query<'_>, from: &str, to: Option<&str>) -> Told<Vec<Changed>> {
    let differ = |kind: &'static str| {
        let mut args = vec![
            "--no-optional-locks",
            "diff",
            kind,
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            from,
        ];
        args.extend(to);
        args.push("--");
        repo.git(&args)
    };
    let (raw, numstat, new) = thread::scope(|s| {
        let raw = s.spawn(|| differ("--raw"));
        let numstat = s.spawn(|| differ("--numstat"));
        // A comparison with HEAD alone reports an unresolved file as M
        // or omits it if the conflict was edited back to our version.
        // Ask for index stages in the same read as the untracked files.
        let new = match to {
            None => repo.git(&[
                "ls-files",
                "-t",
                "--others",
                "--exclude-standard",
                "--unmerged",
                "-z",
            ]),
            Some(_) => Ok(String::new()),
        };
        let ended = "a thread that asks git does not panic";
        (raw.join().expect(ended), numstat.join().expect(ended), new)
    });
    let (raw, numstat, new) = (raw?, numstat?, new?);
    let numbers = numbers(&numstat);
    let mut out = BTreeMap::new();
    let mut put = |path: &str, how: How, sides: &str, (mut added, removed): (u32, u32)| {
        let version = match to {
            // The two versions themselves.
            Some(_) => sides.to_owned(),
            None => {
                let full = repo.root.join(path);
                let metadata = full.symlink_metadata().ok();
                let at = metadata.as_ref().map(count::version).unwrap_or_default();
                if how == How::New
                    && let Some(m) = metadata
                {
                    added = count::lines(&full, &m, &at);
                }
                format!("{from}-{at}-{added}-{removed}")
            }
        };
        let file = Changed {
            path: path.to_owned(),
            how,
            added,
            removed,
            version,
        };
        out.insert(path.to_owned(), file);
    };
    let mut parts = raw.split('\0');
    // :100644 100755 <blob> <blob> M
    while let (Some(line), Some(path)) = (parts.next(), parts.next()) {
        let (sides, mark) = line.rsplit_once(' ').unwrap_or(("", line));
        // Touched and not changed: git names it and counts nothing in it.
        let count = numbers.get(path).copied();
        if let Some(count) = count.or_else(|| (mark != "M").then_some((0, 0))) {
            put(path, how(mark), sides, count);
        }
    }
    let mut stages = BTreeMap::<&str, String>::new();
    let mut seen = 0;
    for entry in new.split('\0') {
        if let Some(path) = entry.strip_prefix("? ") {
            if seen < NEW && !path.is_empty() && !path.ends_with('/') {
                put(path, How::New, "", (0, 0));
                seen += 1;
            }
        } else if let Some(stage) = entry.strip_prefix("M ")
            && let Some((identity, path)) = stage.split_once('\t')
        {
            let version = stages.entry(path).or_default();
            if version.is_empty() {
                put(
                    path,
                    How::Conflict,
                    "",
                    numbers.get(path).copied().unwrap_or_default(),
                );
            }
            // Index changes can leave every byte of the working file intact.
            version.push('|');
            version.push_str(identity);
        }
    }
    for (path, stages) in stages {
        if let Some(file) = out.get_mut(path) {
            file.version.push_str(&stages);
        }
    }
    Ok(out.into_values().collect())
}

/// The state of a checkout.
pub fn changes(root: &Path) -> Told<Changes> {
    let repo = Query::new(root);
    let (base, head) = thread::scope(|s| {
        let base = s.spawn(|| base(repo));
        let head = head(repo);
        (base.join().unwrap_or_default(), head)
    });
    let range = base
        .as_ref()
        .map_or("HEAD".into(), |b| format!("{}..HEAD", b.0));
    let log = [
        "log",
        "-n",
        COMMITS,
        "-z",
        "--format=%H%x1f%ct%x1f%s",
        &range,
        "--",
    ];
    thread::scope(|s| {
        let work = s.spawn(|| changed(repo, &head, None));
        let done = s.spawn(|| match &base {
            Some(b) => changed(repo, &b.0, Some("HEAD")),
            None => Ok(vec![]),
        });
        let list = s.spawn(|| repo.git(&["worktree", "list", "--porcelain", "-z"]));
        let log = s.spawn(|| repo.git(&log).unwrap_or_default());
        let branch = current_branch(repo);
        let ended = "a thread that asks git does not panic";
        let commit = |line: &str| {
            let mut parts = line.splitn(3, '\x1f');
            Some(Commit {
                id: parts.next().filter(|s| !s.is_empty())?.to_owned(),
                at: parts.next()?.parse::<u64>().ok()? * 1_000,
                title: parts.next()?.to_owned(),
            })
        };
        let log = log.join().expect(ended);
        Ok(Changes {
            branch,
            base: base.as_ref().map(|b| b.1.clone()),
            trees: trees(&list.join().expect(ended).unwrap_or_default()),
            work: work.join().expect(ended)?,
            done: done.join().expect(ended)?,
            commits: log.split('\0').filter_map(commit).collect(),
        })
    })
}

pub fn commit(root: &Path, id: &str) -> Told<Vec<Changed>> {
    let repo = Query::new(root);
    let (from, to) = sides(repo, &Scope::Commit(id.into()))?;
    changed(repo, &from, to.as_deref())
}

/// Tells some of the diffs whenever they are ready. One that fails is told of
/// with its reason and hurts no other.
pub fn diffs(
    root: &Path,
    scope: &Scope,
    files: Vec<Wanted>,
    mut tell: impl FnMut(Vec<(String, String, Diff)>),
) {
    let repo = Query::new(root);
    let sides = sides(repo, scope);
    for some in files.chunks(TOGETHER) {
        let made = thread::scope(|s| {
            let made: Vec<_> = some
                .iter()
                .map(|file| {
                    let sides = &sides;
                    s.spawn(move || match sides {
                        Ok((from, to)) => diff(repo, from, to.as_deref(), file),
                        Err(e) => Err(e.clone()),
                    })
                })
                .collect();
            let made = made.into_iter().map(|m| m.join());
            made.collect::<Vec<_>>()
        });
        let told = some.iter().zip(made).map(|(file, diff)| {
            let diff = diff.unwrap_or(Err(Trouble::Says("it broke".into())));
            let diff = diff.unwrap_or_else(|e| Diff::only(About::Failed(e)));
            (file.path.clone(), file.version.clone(), diff)
        });
        tell(told.collect());
    }
}

fn diff(repo: Query<'_>, from: &str, to: Option<&str>, file: &Wanted) -> Told<Diff> {
    if !file.new {
        let mut args = vec![
            "--no-optional-locks",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            from,
        ];
        // Brackets and stars in a name are letters.
        let path = format!(":(literal){}", file.path);
        args.extend(to);
        args.extend(["--", &path]);
        return Ok(Diff::from_patch(&repo.git(&args)?));
    }
    let file_info = std::fs::symlink_metadata(repo.root.join(&file.path))
        .map_err(|e| Trouble::Says(e.to_string()))?;
    if !file_info.is_file() && !file_info.is_symlink() {
        return Err(Trouble::Gone);
    }
    if file_info.len() > BIG {
        return Ok(Diff::only(About::Big(file_info.len())));
    }
    let args = [
        "diff",
        "--no-index",
        "--no-ext-diff",
        "--",
        "/dev/null",
        &file.path,
    ];
    let mut diff = Diff::from_patch(&repo.read(&args, &[0, 1])?);
    // A new one that runs was no other before.
    diff.about.retain(|a| !matches!(a, About::Runs(_)));
    Ok(diff)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use talk::Mark;

    fn git(root: &Path, args: &[&str]) -> Told<String> {
        Query::new(root).git(args)
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("hn-repo-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            let folder = Self(root.canonicalize().unwrap());
            folder.init("shop");
            folder
        }

        fn init(&self, name: &str) {
            let at = self.0.join(name);
            std::fs::create_dir_all(&at).unwrap();
            git(&at, &["init", "-q", "-b", "main"]).unwrap();
            for (name, value) in [
                ("user.email", "a@b.c"),
                ("user.name", "a"),
                ("commit.gpgsign", "false"),
                ("core.autocrlf", "false"),
                ("core.hooksPath", "/dev/null"),
            ] {
                git(&at, &["config", name, value]).unwrap();
            }
        }

        fn shop(&self) -> PathBuf {
            self.0.join("shop")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn put(root: &Path, file: &str, text: &str) {
        let file = root.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn save(root: &Path, title: &str) {
        git(root, &["add", "-A"]).unwrap();
        git(root, &["commit", "-qm", title]).unwrap();
    }

    fn one(root: &Path, scope: Scope, path: &str, new: bool) -> Diff {
        let file = Wanted {
            path: path.into(),
            new,
            version: "v".into(),
        };
        let mut told = vec![];
        diffs(root, &scope, vec![file], |some| told.extend(some));
        assert_eq!((told[0].0.as_str(), told[0].1.as_str()), (path, "v"));
        told.remove(0).2
    }

    fn lines(diff: &Diff) -> Vec<(Mark, &str)> {
        diff.lines
            .iter()
            .map(|l| (l.mark, l.text.as_str()))
            .collect()
    }

    fn names(files: &[Changed]) -> Vec<(&str, How, u32, u32)> {
        let of = |f: &'_ Changed| (f.how, f.added, f.removed);
        let all = files.iter().map(|f| (f.path.as_str(), of(f)));
        all.map(|(p, (h, a, r))| (p, h, a, r)).collect()
    }

    #[test]
    fn work_is_what_no_commit_has_whatever_the_name() {
        let folder = Folder::new("work");
        let root = &folder.shop();
        let file = if cfg!(windows) {
            "папка/a [1].txt"
        } else {
            "папка/a [1]*.txt"
        };
        put(root, file, "one\ntwo\n");
        let work = || changes(root).unwrap().work;
        assert_eq!(names(&work()), [(file, How::New, 2, 0)]);
        let new = one(root, Scope::Work, file, true);
        assert_eq!(lines(&new), [(Mark::Added, "one"), (Mark::Added, "two")]);
        // Staged before the first commit is not committed either.
        git(root, &["add", "-A"]).unwrap();
        assert_eq!(names(&work()), [(file, How::Added, 2, 0)]);
        save(root, "first");
        assert_eq!(work(), []);
        put(root, file, "one\ntwo words\n");
        put(root, "b", "x\n");
        git(root, &["add", "b"]).unwrap();
        let all = [("b", How::Added, 1, 0), (file, How::Changed, 1, 1)];
        assert_eq!(names(&work()), all);
        let diff = one(root, Scope::Work, file, false);
        assert_eq!(lines(&diff)[2], (Mark::Added, "two words"));
        // A name is no pattern: only its own file is told.
        assert_eq!(diff.lines.len(), 3);
        std::fs::remove_file(root.join(file)).unwrap();
        assert_eq!(names(&work())[1], (file, How::Deleted, 0, 2));
    }

    #[test]
    fn conflicts_follow_the_index_even_when_the_file_matches_head() {
        let home = Folder::new("unmerged");
        let root = &home.shop();
        let path = "orders [1].rs";
        put(root, path, "before\n");
        save(root, "first");
        git(root, &["checkout", "-qb", "site"]).unwrap();
        put(root, path, "theirs\n");
        save(root, "site");
        git(root, &["checkout", "-q", "main"]).unwrap();
        put(root, path, "ours\n");
        save(root, "main");
        run(root, &["merge", "--no-edit", "site"], &[1], WAIT).unwrap();
        put(root, "another", "one\n");
        let read = || changed(Query::new(root), "HEAD", None).unwrap();
        let work = read();
        assert_eq!(work.len(), 2);
        assert_eq!(work[0].how, How::New);
        assert_eq!(work[1].how, How::Conflict);
        assert!(work[1].added > 0);
        let index = || std::fs::read(root.join(".git/index")).unwrap();
        let original = index();
        let sides = merge(root, path).unwrap();
        assert!(work[1].version.ends_with(&sides.stages));
        assert_eq!(sides.marker_size, 7);
        assert_eq!(sides.base.as_deref(), Some("before\n"));
        assert_eq!(sides.ours.as_deref(), Some("ours\n"));
        assert_eq!(sides.theirs.as_deref(), Some("theirs\n"));
        assert!(merge(root, "../shop/orders [1].rs").is_none());
        assert!(merge(root, "orders *.rs").is_none());
        assert!(merge(root, "another").is_none());
        put(root, ".gitattributes", "*.rs conflict-marker-size=11\n");
        assert_eq!(merge(root, path).unwrap().marker_size, 11);
        std::fs::remove_file(root.join(".gitattributes")).unwrap();
        assert_eq!(index(), original);
        put(root, path, "ours\n");
        let index = || std::fs::read(root.join(".git/index")).unwrap();
        let before = index();
        assert_eq!(names(&read())[1], (path, How::Conflict, 0, 0));
        assert_eq!(index(), before);
        let done = changed(Query::new(root), "HEAD~1", Some("HEAD")).unwrap();
        assert_eq!(names(&done), [(path, How::Changed, 1, 1)]);
        git(root, &["add", "--", path]).unwrap();
        assert_eq!(names(&read()), [("another", How::New, 1, 0)]);
    }

    #[cfg(unix)]
    #[test]
    fn replacing_a_file_with_a_link_preserves_the_git_type_change() {
        let home = Folder::new("symlink");
        let root = &home.shop();
        let path = "cart\t[1]";
        put(root, path, "before\n");
        save(root, "first");
        std::fs::remove_file(root.join(path)).unwrap();
        std::os::unix::fs::symlink("orders", root.join(path)).unwrap();
        let read = || changed(Query::new(root), "HEAD", None).unwrap();
        assert_eq!(names(&read()), [(path, How::TypeChanged, 1, 1)]);
        save(root, "now a link");
        let done = changed(Query::new(root), "HEAD~1", Some("HEAD")).unwrap();
        assert_eq!(names(&done), [(path, How::TypeChanged, 1, 1)]);
        assert!(read().is_empty());
    }

    #[test]
    fn recent_local_branches_are_capped_and_unusual_checkout_paths_are_literal() {
        let folder = Folder::new("many-branches");
        let root = &folder.shop();
        put(root, "cart", "one");
        save(root, "first");
        let old = git(root, &["rev-parse", "HEAD"]).unwrap();
        // Windows file names exclude control characters.
        let tree = folder.0.join(if cfg!(windows) {
            "a shop and a корзина"
        } else {
            "a shop\nand a cart"
        });
        let path = client::place::wire(&tree);
        git(root, &["worktree", "add", "-b", "fix", &path]).unwrap();
        for i in 0..305 {
            std::fs::write(root.join(".git/refs/heads").join(format!("shop-{i}")), &old).unwrap();
        }
        git(root, &["update-ref", "refs/remotes/site/external", "HEAD"]).unwrap();
        let latest = Command::new("git")
            .current_dir(root)
            .env("GIT_COMMITTER_DATE", "2099-01-01T10:00:00Z")
            .args(["commit", "--allow-empty", "-m", "recent"])
            .output()
            .unwrap();
        assert!(latest.status.success(), "{latest:?}");
        let (listed, names) = branches(root).unwrap();
        assert_eq!(names.len(), 300);
        assert_eq!(names[0], "main");
        assert!(!names.iter().any(|name| name.contains("external")));
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].path, client::place::wire(root));
        assert_eq!(listed[1].path, path);
        std::fs::remove_dir_all(&tree).unwrap();
        assert_eq!(branches(root).unwrap().0.len(), 1);
    }

    #[test]
    fn branch_diff_uses_the_common_ancestor_even_when_a_tag_shadows_main() {
        let folder = Folder::new("shadow");
        let root = &folder.shop();
        put(root, "a", "initial\n");
        save(root, "initial");
        put(root, "a", "shared\n");
        save(root, "shared");
        git(root, &["branch", "topic"]).unwrap();
        put(root, "a", "upstream\n");
        save(root, "upstream");
        git(root, &["checkout", "-q", "topic"]).unwrap();
        git(root, &["tag", "main", "HEAD~1"]).unwrap();
        put(root, "a", "topic\n");
        save(root, "topic");
        let told = changes(root).unwrap();
        assert_eq!(told.commits.len(), 1);
        assert_eq!(told.base.as_deref(), Some("main"));
        assert_eq!(
            lines(&one(root, Scope::Branch, "a", false)),
            [(Mark::Removed, "shared"), (Mark::Added, "topic")]
        );
    }

    #[test]
    fn a_branch_has_its_commits_and_the_repository_all_its_checkouts() {
        let folder = Folder::new("branch");
        let root = &folder.shop();
        put(root, "a", "1\n");
        save(root, "a");
        let told = changes(root).unwrap();
        // Without commits of its own: the latest ones.
        assert_eq!((told.base, told.commits[0].title.as_str()), (None, "a"));
        let first = told.commits[0].id.clone();
        assert_eq!(
            names(&commit(root, &first).unwrap()),
            [("a", How::Added, 1, 0)]
        );
        let tree = &folder.0.join("other");
        let path = client::place::wire(tree);
        git(root, &["worktree", "add", "-q", "-b", "fix", &path]).unwrap();
        put(tree, "b", "1\n");
        save(tree, "b");
        put(tree, "c", "1\n");
        let told = changes(tree).unwrap();
        assert_eq!(names(&told.work), [("c", How::New, 1, 0)]);
        assert_eq!(names(&told.done), [("b", How::Added, 1, 0)]);
        assert_eq!(
            (told.base.as_deref(), told.branch.as_deref()),
            (Some("main"), Some("fix"))
        );
        assert_eq!(
            (told.trees.len(), told.trees[1].branch.as_deref()),
            (2, Some("fix"))
        );
        assert_eq!(told.commits.len(), 1);
        // The side of the branch is its last commit, not the file on the disk.
        put(tree, "b", "2\n");
        assert_eq!(
            lines(&one(tree, Scope::Branch, "b", false)),
            [(Mark::Added, "1")]
        );
        // A commit is a commit, and no option of git.
        let none = one(tree, Scope::Commit("--output=x".into()), "b", false);
        assert!(matches!(none.about[..], [About::Failed(Trouble::Says(_))]));
        // It began from another branch, and it was written down.
        git(tree, &["checkout", "-qb", "more"]).unwrap();
        git(tree, &["config", "branch.more.kit-base", "fix"]).unwrap();
        put(tree, "d", "1\n");
        save(tree, "d");
        let told = changes(tree).unwrap();
        assert_eq!((told.base.as_deref(), told.commits.len()), (Some("fix"), 1));
        git(tree, &["config", "branch.more.kit-base", "refs/heads/fix"]).unwrap();
        assert_eq!(changes(tree).unwrap().base.as_deref(), Some("fix"));
        git(tree, &["config", "branch.more.kit-base", "fix"]).unwrap();
        git(tree, &["tag", "more", "HEAD~1"]).unwrap();
        let shadowed = changes(tree).unwrap();
        assert_eq!(shadowed.branch.as_deref(), Some("more"));
        assert_eq!(shadowed.base.as_deref(), Some("fix"));
        // The same line once more: as many came and went, and still another version.
        let was = told.done[0].version.clone();
        put(tree, "d", "2\n");
        save(tree, "d again");
        let now = &changes(tree).unwrap().done;
        let now = now.iter().find(|f| f.path == "d").unwrap();
        assert_eq!((now.added, now.version == was), (1, false));
    }

    #[test]
    fn a_new_name_is_a_file_gone_and_one_come_and_a_submodule_is_one_line() {
        let folder = Folder::new("names");
        let root = &folder.shop();
        put(root, "a", "1\n2\n");
        save(root, "a");
        std::fs::rename(root.join("a"), root.join("b")).unwrap();
        git(root, &["add", "-A"]).unwrap();
        let all = [("a", How::Deleted, 0, 2), ("b", How::Added, 2, 0)];
        assert_eq!(names(&changes(root).unwrap().work), all);
        save(root, "b");
        // Another repository inside, as git keeps one: by its commit.
        folder.init("shop/lib");
        let lib = &root.join("lib");
        put(lib, "c", "1\n");
        save(lib, "c");
        git(root, &["add", "lib"]).unwrap();
        let work = changes(root).unwrap().work;
        assert_eq!(names(&work), [("lib", How::Added, 1, 0)]);
        assert_eq!(one(root, Scope::Work, "lib", false).lines.len(), 1);
    }

    #[test]
    fn a_look_writes_nothing_and_knows_a_touch_from_a_change() {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;
        let folder = Folder::new("touch");
        let root = &folder.shop();
        put(root, "a", "1\n");
        put(root, "b", "1\n");
        save(root, "a");
        let index = || {
            std::fs::metadata(root.join(".git/index"))
                .unwrap()
                .modified()
                .unwrap()
        };
        let was = index();
        let later = SystemTime::now() + Duration::from_secs(5);
        let touched = std::fs::File::options().write(true).open(root.join("a"));
        touched.unwrap().set_modified(later).unwrap();
        assert_eq!(changes(root).unwrap().work, []);
        assert_eq!(index(), was);
        // Only the right to run it: nothing in the text, and still a change.
        #[cfg(unix)]
        {
            let runs = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(root.join("b"), runs).unwrap();
            assert_eq!(
                names(&changes(root).unwrap().work),
                [("b", How::Changed, 0, 0)]
            );
            let diff = one(root, Scope::Work, "b", false);
            assert_eq!((diff.about, diff.lines), (vec![About::Runs(true)], vec![]));
        }
    }

    #[test]
    fn diffs_arrive_in_order_twelve_at_a_time_even_if_one_file_disappears() {
        let folder = Folder::new("batch");
        let root = &folder.shop();
        let wanted = (0..27)
            .map(|n| {
                let path = format!("a{n:02}.rs");
                put(root, &path, "total\n");
                Wanted {
                    path,
                    new: true,
                    version: format!("v{n}"),
                }
            })
            .collect::<Vec<_>>();
        let mut batches = vec![];
        let mut received = vec![];
        diffs(root, &Scope::Work, wanted, |diffs| {
            batches.push(diffs.len());
            if batches.len() == 1 {
                std::fs::remove_file(root.join("a12.rs")).unwrap();
            }
            received.extend(diffs);
        });
        assert_eq!(batches, [12, 12, 3]);
        for (n, (path, version, diff)) in received.into_iter().enumerate() {
            assert_eq!(path, format!("a{n:02}.rs"));
            assert_eq!(version, format!("v{n}"));
            if n == 12 {
                assert!(matches!(diff.about.as_slice(), [About::Failed(_)]));
            } else {
                assert_eq!(lines(&diff), [(Mark::Added, "total")]);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_new_file_can_be_replaced_without_changing_its_length_or_modified_time() {
        let folder = Folder::new("line-count");
        let root = &folder.shop();
        let path = root.join("shop");
        let file = || changes(root).unwrap().work.remove(0);
        put(root, "shop", "abc\n");
        let at = path.metadata().unwrap().modified().unwrap();
        let first = file();
        assert_eq!(first.added, 1);
        let replace = |text: &str| {
            let new = folder.0.join("next");
            std::fs::write(&new, text).unwrap();
            std::fs::File::options()
                .write(true)
                .open(&new)
                .unwrap()
                .set_modified(at)
                .unwrap();
            std::fs::rename(new, &path).unwrap();
            file()
        };
        let second = replace("xyz\n");
        assert_ne!(first.version, second.version);
        let third = replace("x\ny\n");
        assert_eq!(third.added, 2);
        assert_ne!(third.version, second.version);
        std::os::unix::fs::symlink(&path, root.join("link")).unwrap();
        let link = changes(root)
            .unwrap()
            .work
            .into_iter()
            .find(|f| f.path == "link")
            .unwrap();
        assert_eq!(link.added, 1);
        assert_eq!(one(root, Scope::Work, "link", true).lines.len(), 1);
    }
    #[test]
    fn one_deadline_covers_optional_probes_and_all_the_diffs() {
        let folder = Folder::new("deadline");
        let root = &folder.shop();
        let due = Instant::now();
        let repo = Query { root, due };
        assert_eq!(head(repo), EMPTY);
        assert!(base(repo).is_none());
        let late = Trouble::Slow("diff".into(), 30);
        assert_eq!(changed(repo, EMPTY, None), Err(late.clone()));
        let wanted = Wanted {
            path: "item".into(),
            version: "1".into(),
            new: false,
        };
        assert_eq!(diff(repo, EMPTY, None, &wanted), Err(late));
        assert_eq!(
            repo.git(&["worktree", "list"]),
            Err(Trouble::Slow("worktree".into(), 30))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_git_helper_cannot_leave_a_prompt_or_keep_running_after_timeout() {
        let folder = Folder::new("process-group");
        let root = &folder.shop();
        git(
            root,
            &[
                "config",
                "alias.prompts",
                r#"!printf '%s' "$GIT_TERMINAL_PROMPT:$GIT_ASKPASS:$SSH_ASKPASS_REQUIRE""#,
            ],
        )
        .unwrap();
        assert_eq!(git(root, &["prompts"]).unwrap(), "0::never");
        git(
            root,
            &["config", "alias.late", "!sleep 0.6 && echo late > later"],
        )
        .unwrap();
        let slow = run(root, &["late"], &[0], Duration::from_millis(250));
        assert_eq!(slow, Err(Trouble::Slow("late".into(), 0)));
        thread::sleep(Duration::from_millis(620));
        assert!(!root.join("later").exists());
    }

    #[test]
    fn what_cannot_be_read_says_why() {
        let folder = Folder::new("why");
        let root = &folder.shop();
        put(root, "log", &"x".repeat(BIG as usize + 1));
        put(root, "bin", "a\0b");
        let of = |file| one(root, Scope::Work, file, true).about;
        assert_eq!(of("log"), [About::Big(BIG + 1)]);
        assert_eq!(of("bin"), [About::NoText]);
        assert_eq!(changes(&folder.0), Err(Trouble::NoRepository));
        assert_eq!(changes(&folder.0.join("no")), Err(Trouble::Gone));
        // Something that holds git.
        git(root, &["config", "alias.hang", "!sleep 5"]).unwrap();
        let slow = run(root, &["hang"], &[0], Duration::from_millis(200));
        assert_eq!(slow, Err(Trouble::Slow("hang".into(), 0)));
    }
}
