//! The files of a folder: one is found by a part of its name, a line by its words.

use ignore::{WalkBuilder, WalkState};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use talk::wire::Hit;

/// How long a list is taken for what is on the disk.
const FRESH: Duration = Duration::from_secs(8);
/// An unused one takes megabytes in a large folder.
const KEPT: Duration = Duration::from_secs(60);
const MOST: usize = 200_000;

/// A list, and when it was read.
type Listed = (Instant, Arc<Vec<String>>);

type Walk = Arc<OnceLock<Listed>>;

fn keep(slot: &Walk) -> bool {
    slot.get().is_none_or(|(at, _)| at.elapsed() < KEPT)
}

#[derive(Clone, Default)]
pub struct Files(Arc<Mutex<HashMap<PathBuf, Walk>>>);

impl Files {
    /// Paths inside the folder that have these letters, the likeliest first.
    /// May take long: not for the thread of the engine.
    pub fn find(&self, folder: &Path, words: &str, most: usize) -> Vec<String> {
        best(&self.all(folder), words, most)
    }

    fn all(&self, folder: &Path) -> Arc<Vec<String>> {
        self.cached(folder, || list(folder, MOST))
    }

    fn cached(&self, folder: &Path, read: impl FnOnce() -> Vec<String>) -> Arc<Vec<String>> {
        // Reserve just this walk. Other projects can be searched while it runs.
        let slot = {
            let mut known = self.0.lock().expect("no panic with it held");
            let fresh = |slot: &&Walk| slot.get().is_none_or(|(at, _)| at.elapsed() < FRESH);
            if let Some(slot) = known.get(folder).filter(fresh) {
                slot.clone()
            } else {
                known.retain(|_, slot| keep(slot));
                let slot = Walk::default();
                known.insert(folder.to_owned(), slot.clone());
                slot
            }
        };
        let (_, paths) = slot.get_or_init(|| {
            let paths = Arc::new(read());
            (Instant::now(), paths)
        });
        paths.clone()
    }

    /// Lets go of what nobody asked for lately. When to come again, if there is more.
    pub fn rest(&self) -> Option<Instant> {
        let mut known = self.0.try_lock().ok()?;
        known.retain(|_, slot| keep(slot));
        known
            .values()
            .filter_map(|slot| slot.get().map(|(at, _)| *at + KEPT))
            .min()
    }
}

/// What git would not ignore, hidden files too.
fn walk(folder: &Path) -> WalkBuilder {
    let mut walk = WalkBuilder::new(folder);
    walk.hidden(false)
        .require_git(false)
        .filter_entry(|e| e.file_name() != ".git" && e.file_name() != ".DS_Store")
        .threads(4);
    walk
}

fn list(folder: &Path, most: usize) -> Vec<String> {
    let found = Mutex::new(vec![]);
    walk(folder).build_parallel().run(|| {
        Box::new(|entry| {
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if entry.file_type().is_some_and(|t| t.is_file())
                && let Ok(path) = entry.path().strip_prefix(folder)
            {
                let mut found = found.lock().expect("no panic with it held");
                // Other workers may have reached the limit since we entered.
                if found.len() < most {
                    found.push(client::place::wire(path));
                }
                if found.len() >= most {
                    return WalkState::Quit;
                }
            }
            WalkState::Continue
        })
    });
    let mut all = found.into_inner().expect("no panic with it held");
    all.sort_unstable();
    all
}

/// Longer files are no text a person reads.
const LONG: u64 = 2 << 20;
/// So many lines of one file, so many letters of a line, so many lines at all.
const OF_ONE: usize = 30;
const LETTERS: usize = 240;
const LINES: usize = 200;

/// The lines that have these very words; a capital letter in them makes capitals
/// matter. Whether there are more. `ends`: nobody waits for it any more.
pub fn grep(folder: &Path, words: &str, ends: &AtomicBool) -> (Vec<Hit>, bool) {
    let exact = words.chars().any(char::is_uppercase);
    let words = regex::bytes::RegexBuilder::new(&regex::escape(words))
        .case_insensitive(!exact)
        .build();
    let Ok(words) = words else {
        return (vec![], false);
    };
    let (found, count) = (Mutex::new(vec![]), AtomicUsize::new(0));
    let walk = walk(folder).max_filesize(Some(LONG)).build_parallel();
    walk.run(|| {
        Box::new(|entry| {
            // Some more than are told, so that those are not the first at hand.
            if ends.load(Ordering::Relaxed) || count.load(Ordering::Relaxed) > LINES * 3 {
                return WalkState::Quit;
            }
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                return WalkState::Continue;
            }
            let Ok(text) = std::fs::read(entry.path()) else {
                return WalkState::Continue;
            };
            if memchr::memchr(0, &text[..text.len().min(4096)]).is_some() {
                return WalkState::Continue;
            }
            let path = entry.path().strip_prefix(folder).unwrap_or(entry.path());
            let hits = hits(&text, &words, &client::place::wire(path));
            if !hits.is_empty() {
                count.fetch_add(hits.len(), Ordering::Relaxed);
                found.lock().expect("no panic with it held").extend(hits);
            }
            WalkState::Continue
        })
    });
    let mut all = found.into_inner().expect("no panic with it held");
    all.sort_unstable();
    let more = all.len() > LINES;
    all.truncate(LINES);
    (all, more)
}

fn hits(text: &[u8], words: &regex::bytes::Regex, path: &str) -> Vec<Hit> {
    let (mut all, mut line, mut counted, mut at) = (vec![], 1, 0, 0);
    while all.len() < OF_ONE
        && let Some(found) = words.find_at(text, at)
    {
        let start = memchr::memrchr(b'\n', &text[..found.start()]).map_or(0, |n| n + 1);
        let end = memchr::memchr(b'\n', &text[found.start()..]);
        let end = end.map_or(text.len(), |n| found.start() + n);
        line += memchr::memchr_iter(b'\n', &text[counted..start]).count() as u32;
        counted = start;
        let told = String::from_utf8_lossy(&text[start..end]);
        all.push(Hit {
            path: path.to_owned(),
            line,
            text: told.trim().chars().take(LETTERS).collect(),
        });
        at = end + 1;
        if at > text.len() {
            break;
        }
    }
    all
}

fn best(all: &[String], words: &str, most: usize) -> Vec<String> {
    let pattern = Pattern::parse(words, CaseMatching::Smart, Normalization::Smart);
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let mut letters = vec![];
    let mut hits: Vec<(u32, &String)> = vec![];
    for path in all {
        let score = pattern.score(Utf32Str::new(path, &mut letters), &mut matcher);
        hits.extend(score.map(|score| (score, path)));
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.len().cmp(&b.1.len())));
    hits.truncate(most);
    hits.into_iter().map(|(_, path)| path.clone()).collect()
}

/// The last bytes of a file as words; none when it can't be read.
pub fn end_of(file: &Path, most: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let read = || {
        let mut file = std::fs::File::open(file)?;
        let from = file.metadata()?.len().saturating_sub(most);
        file.seek(SeekFrom::Start(from))?;
        let mut bytes = vec![];
        file.take(most).read_to_end(&mut bytes)?;
        std::io::Result::Ok((from, bytes))
    };
    let (from, bytes) = read().unwrap_or_default();
    // Not from the middle of a letter.
    let cut = bytes.iter().take_while(|b| from > 0 && **b & 0xc0 == 0x80);
    let cut = cut.count();
    String::from_utf8_lossy(&bytes[cut..]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_a_live_log_starts_on_a_whole_letter() {
        let path = std::env::temp_dir().join(format!("hn-log-{}", std::process::id()));
        std::fs::write(&path, "x🌐ok").unwrap();
        assert_eq!(end_of(&path, 5), "ok");
        assert_eq!(end_of(&path, 6), "🌐ok");
        std::fs::write(&path, "more").unwrap();
        assert_eq!(end_of(&path, 24_000), "more");
        std::fs::remove_file(&path).unwrap();
        assert!(end_of(&path, 24_000).is_empty());
    }

    #[test]
    fn a_file_is_found_by_a_part_of_its_name() {
        let all = [
            "src/app.rs",
            "src/map/paper.rs",
            "README.md",
            "docs/app/index.md",
        ];
        let all = all.map(str::to_owned);
        assert_eq!(best(&all, "app.rs", 9)[0], "src/app.rs");
        assert_eq!(best(&all, "src/ap", 1), ["src/app.rs"]);
        assert_eq!(best(&all, "readme", 9), ["README.md"]);
        assert_eq!(best(&all, "zzz", 9), [""; 0]);
        assert_eq!(best(&all, "", 2).len(), 2);
    }

    #[test]
    fn a_capital_letter_narrows_names_and_the_shortest_tied_name_comes_first() {
        let names = ["src/Shop-details.rs", "src/Shop.rs", "src/shop.rs"].map(str::to_owned);
        assert_eq!(best(&names, "shp", 8).len(), 3);
        assert_eq!(
            best(&names, "Shp", 8),
            ["src/Shop.rs", "src/Shop-details.rs"]
        );
        assert_eq!(best(&names, "Shp", 1), ["src/Shop.rs"]);
    }

    #[test]
    fn file_search_respects_nested_ignores_and_text_size_and_binary_boundaries() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let put = |name: &str, bytes: &[u8]| {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        put(".git/config", b"match");
        put("shop/.gitignore", b"private\n");
        put("shop/private/data.txt", b"match");
        put("shop/.env", format!("match{}", "ы".repeat(300)).as_bytes());
        let mut bytes = b"match\n".to_vec();
        bytes.resize(4096, b'x');
        bytes[4095] = 0;
        put("shop/binary", &bytes);
        bytes[4095] = b'x';
        bytes.push(0);
        bytes.resize(2 << 20, b'x');
        put("shop/full", &bytes);
        bytes.push(b'x');
        put("shop/large", &bytes);
        assert_eq!(
            list(root, 100),
            [
                "shop/.env",
                "shop/.gitignore",
                "shop/binary",
                "shop/full",
                "shop/large"
            ]
        );
        let (hits, more) = grep(root, "match", &AtomicBool::new(false));
        assert!(!more);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].path, "shop/.env");
        assert_eq!(hits[0].text, format!("match{}", "ы".repeat(235)));
        assert_eq!(hits[1].path, "shop/full");
    }

    #[test]
    fn a_line_is_found_by_its_words() {
        let root = std::env::temp_dir().join(format!("hn-grep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let put = |file: &str, text: &[u8]| {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        put(".gitignore", b"out\n");
        put("out", b"needle");
        put("bin", b"\0needle");
        put(".hidden", b"needle");
        put(
            "src/a.rs",
            "x\n\n  let Needle = 1; needle\nИгла (".as_bytes(),
        );
        put("many", "needle\n".repeat(40).as_bytes());
        let on = AtomicBool::new(false);
        let find = |words: &str| {
            let (all, more) = grep(&root, words, &on);
            assert!(!more);
            let all = all.into_iter().filter(|h| h.path != "many");
            all.map(|h| (h.path, h.line, h.text)).collect::<Vec<_>>()
        };
        let hit = |path: &str, line, text: &str| (path.to_owned(), line, text.to_owned());
        let rust = hit("src/a.rs", 3, "let Needle = 1; needle");
        assert_eq!(find("needle"), [hit(".hidden", 1, "needle"), rust.clone()]);
        assert_eq!(find("Needle"), [rust]);
        assert_eq!(find("игла ("), [hit("src/a.rs", 4, "Игла (")]);
        let many = grep(&root, "needle", &on).0;
        assert_eq!(many.iter().filter(|h| h.path == "many").count(), OF_ONE);
        for n in 0..10 {
            put(&format!("more/{n}"), "needle\n".repeat(40).as_bytes());
        }
        let (all, more) = grep(&root, "needle", &on);
        assert_eq!((all.len(), more), (LINES, true));
        on.store(true, Ordering::Relaxed);
        assert_eq!(grep(&root, "needle", &on).0, []);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_slow_checkout_only_holds_up_its_own_searches() {
        use std::{sync::mpsc::channel, thread};
        let files = Files::default();
        let shop = Path::new("shop");
        let (enter, entered) = channel();
        let (go, wait) = channel();
        let (tell, answer) = channel();
        thread::scope(|s| {
            let index = &files;
            let first = s.spawn(move || {
                index.cached(shop, || {
                    enter.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(8)).unwrap();
                    vec!["order.rs".into()]
                })
            });
            entered.recv_timeout(Duration::from_secs(3)).unwrap();
            let another =
                s.spawn(|| files.cached(shop, || panic!("a second walk of the same tree")));
            s.spawn(|| {
                let site = files.cached(Path::new("site"), || vec!["index.html".into()]);
                tell.send(site).unwrap();
            });
            let site = answer.recv_timeout(Duration::from_secs(2));
            go.send(()).unwrap();
            assert!(Arc::ptr_eq(
                &first.join().unwrap(),
                &another.join().unwrap()
            ));
            assert_eq!(*site.expect("site had to wait for shop"), ["index.html"]);
        });
    }

    #[test]
    fn eight_seconds_from_the_end_of_the_walk_and_a_minute_until_eviction() {
        assert_eq!(FRESH, Duration::from_secs(8));
        let files = Files::default();
        let shop = Path::new("shop");
        let archive = |age| {
            let then = Instant::now() - age;
            let walk = OnceLock::from((then, Arc::new(vec!["old.rs".into()])));
            files.0.lock().unwrap().insert(shop.into(), Arc::new(walk));
            then
        };
        let most_recent = archive(Duration::from_secs(6));
        assert_eq!(files.find(shop, "old", 9), ["old.rs"]);
        assert_eq!(files.rest(), Some(most_recent + Duration::from_secs(60)));
        archive(FRESH);
        assert_eq!(*files.cached(shop, || vec!["new.rs".into()]), ["new.rs"]);
        archive(KEPT);
        assert_eq!(files.rest(), None);
        assert!(files.0.lock().unwrap().is_empty());
    }

    #[test]
    fn parallel_walkers_share_one_exact_limit() {
        assert_eq!(MOST, 200_000);
        let root = tempfile::tempdir().unwrap();
        for n in 0..16 {
            let folder = root.path().join(n.to_string());
            std::fs::create_dir(&folder).unwrap();
            for i in 0..8 {
                std::fs::write(folder.join(i.to_string()), "").unwrap();
            }
        }
        for limit in [0, 1, 7, 63, 128, MOST] {
            let paths = list(root.path(), limit);
            assert_eq!(paths.len(), limit.min(128));
            assert!(paths.is_sorted());
        }
    }

    #[test]
    fn what_git_ignores_is_not_listed() {
        let root = std::env::temp_dir().join(format!("hn-files-{}", std::process::id()));
        for file in ["src/a.rs", "target/b.rs", ".git/c", ".env", ".gitignore"] {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "target\n").unwrap();
        }
        let files = Files::default();
        assert_eq!(*files.all(&root), [".env", ".gitignore", "src/a.rs"]);
        // Typing on does not read the folder again.
        std::fs::write(root.join("new.rs"), "").unwrap();
        assert_eq!(files.find(&root, "new", 9), [""; 0]);
        assert!(files.rest().is_some());
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(files.find(Path::new("/nowhere/at/all"), "", 9), [""; 0]);
    }
}
