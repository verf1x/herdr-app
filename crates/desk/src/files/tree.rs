//! The files of a checkout as a tree: which folders are open, what stands in
//! them, and what of it changed. No pixels here.

use papers::Entry;
use std::collections::{BTreeSet, HashMap, HashSet};
use talk::How;

#[derive(Default)]
pub struct Tree {
    /// By their paths in the checkout; the checkout itself is "".
    open: BTreeSet<String>,
    held: HashMap<String, Vec<Entry>>,
    requested: HashMap<String, u64>,
    pub error: Option<std::io::Error>,
}

/// Folders in order of last use. A read completing in the background does
/// not count as another visit or bring back a folder already evicted.
#[derive(Default)]
pub(super) struct Trees {
    recent: Vec<(String, Tree)>,
    serial: u64,
}

pub(super) type Entries = (String, std::io::Result<Vec<Entry>>);

impl Trees {
    pub fn visit(&mut self, root: &str) -> &mut Tree {
        let at = self.recent.iter().position(|t| t.0 == root);
        let tree = match at {
            Some(at) => self.recent.remove(at),
            None => (root.to_owned(), Tree::default()),
        };
        self.recent.push(tree);
        if self.recent.len() > 24 {
            self.recent.remove(0);
        }
        &mut self.recent.last_mut().unwrap().1
    }

    pub fn get(&self, root: &str) -> Option<&Tree> {
        self.recent.iter().find(|t| t.0 == root).map(|t| &t.1)
    }

    pub fn begin(&mut self, root: &str, folders: &[String]) -> u64 {
        self.serial += 1;
        let serial = self.serial;
        let tree = self.visit(root);
        for folder in folders {
            tree.requested.insert(folder.clone(), serial);
        }
        serial
    }

    /// The same directory can be in several batches. Only its newest read
    /// counts, even when an older batch also includes a different directory.
    pub fn finish(&mut self, root: &str, serial: u64, read: Vec<Entries>) -> Option<bool> {
        let (_, tree) = self.recent.iter_mut().find(|t| t.0 == root)?;
        let mut applied = false;
        let mut read_root = false;
        for (folder, entries) in read {
            if tree.requested.get(&folder) != Some(&serial) {
                continue;
            }
            tree.requested.remove(&folder);
            let top = folder.is_empty();
            let entries = match entries {
                Ok(list) => {
                    if top {
                        tree.error = None;
                    }
                    Some(list)
                }
                Err(error) => {
                    if top {
                        tree.error = Some(error);
                    }
                    None
                }
            };
            tree.came(folder, entries);
            applied = true;
            read_root |= top;
        }
        applied.then_some(read_root)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leaf {
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub is_folder: bool,
    pub open: bool,
    pub ignored: bool,
    /// Something in this folder, however deep, is changed.
    pub dot: bool,
    pub mark: Option<How>,
}

pub fn parent(path: &str) -> &str {
    path.rfind('/').map_or("", |at| &path[..at])
}

/// A folder and those it is in, itself first, without the checkout.
fn up(path: &str) -> impl Iterator<Item = &str> {
    let up = std::iter::successors(Some(path), |p| Some(parent(p)));
    up.take_while(|p| !p.is_empty())
}

impl Tree {
    /// The folders whose entries are shown, to be read again.
    pub fn folders(&self) -> Vec<String> {
        let open = self.open.iter().cloned();
        std::iter::once(String::new()).chain(open).collect()
    }

    pub fn is_read(&self) -> bool {
        self.held.contains_key("")
    }

    /// None: there is no such folder any more.
    pub fn came(&mut self, folder: String, entries: Option<Vec<Entry>>) {
        match entries {
            Some(entries) => _ = self.held.insert(folder, entries),
            None => {
                self.open.remove(&folder);
                self.held.remove(&folder);
            }
        }
    }

    /// True: it is open now and has to be read.
    pub fn turn(&mut self, folder: &str) -> bool {
        let opened = !self.open.remove(folder);
        if opened {
            self.open.insert(folder.to_owned());
        }
        opened
    }

    /// Opens a folder with all it is in. Gives those that were closed.
    pub fn unfold(&mut self, folder: &str) -> Vec<String> {
        let closed = up(folder).filter(|f| !self.open.contains(*f));
        let closed: Vec<String> = closed.map(str::to_owned).collect();
        self.open.extend(closed.iter().cloned());
        closed
    }

    pub fn leaves(&self, changed: &HashMap<&str, How>) -> Vec<Leaf> {
        let dots: HashSet<&str> = changed.keys().flat_map(|p| up(parent(p))).collect();
        let mut out = vec![];
        self.walk("", 0, changed, &dots, &mut out);
        out
    }

    fn walk(
        &self,
        folder: &str,
        depth: usize,
        changed: &HashMap<&str, How>,
        dots: &HashSet<&str>,
        out: &mut Vec<Leaf>,
    ) {
        for entry in self.held.get(folder).into_iter().flatten() {
            let path = match folder {
                "" => entry.name.clone(),
                _ => format!("{folder}/{}", entry.name),
            };
            let open = entry.is_folder && self.open.contains(&path);
            out.push(Leaf {
                name: entry.name.clone(),
                depth,
                is_folder: entry.is_folder,
                open,
                ignored: entry.ignored,
                dot: entry.is_folder && dots.contains(path.as_str()),
                mark: changed.get(path.as_str()).copied(),
                path: path.clone(),
            });
            if open {
                self.walk(&path, depth + 1, changed, dots, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, is_folder: bool) -> Entry {
        Entry {
            name: name.into(),
            is_folder,
            ignored: name == "target",
        }
    }

    #[test]
    fn a_late_folder_does_not_replace_another_view_or_a_newer_read() {
        let mut trees = Trees::default();
        let root = [String::new()];
        let a = trees.begin("shop", &root);
        let b = trees.begin("site", &root);
        let missing = || (String::new(), Err(std::io::ErrorKind::NotFound.into()));
        let folder = || (String::new(), Ok(vec![entry("src", true)]));
        assert_eq!(trees.finish("site", b, vec![folder()]), Some(true));
        assert_eq!(trees.finish("shop", a, vec![missing()]), Some(true));
        assert!(trees.get("shop").unwrap().error.is_some());
        assert!(trees.get("site").unwrap().error.is_none());
        let again = trees.begin("shop", &root);
        trees.finish("shop", again, vec![folder()]);
        assert!(trees.get("shop").unwrap().error.is_none());
        let old = trees.begin("site", &[String::new(), "src".into()]);
        let next = trees.begin("site", &root);
        trees.finish("site", next, vec![folder()]);
        let sub = ("src".into(), Ok(vec![entry("cart.rs", false)]));
        assert_eq!(trees.finish("site", old, vec![missing(), sub]), Some(false));
        let tree = trees.visit("site");
        assert!(tree.error.is_none());
        tree.turn("src");
        assert_eq!(tree.leaves(&HashMap::new())[1].path, "src/cart.rs");
    }

    #[test]
    fn only_the_last_twenty_four_trees_stay_ready() {
        let mut trees = Trees::default();
        let root = [String::new()];
        let a = trees.begin("shop", &root);
        trees.finish(
            "shop",
            a,
            vec![(String::new(), Ok(vec![entry("src", true)]))],
        );
        let old = trees.begin("site", &root);
        for i in 0..22 {
            trees.visit(&i.to_string());
        }
        assert!(trees.visit("shop").is_read());
        trees.visit("notes");
        assert_eq!(trees.recent.len(), 24);
        assert!(trees.get("site").is_none());
        assert!(trees.get("shop").unwrap().is_read());
        let new = trees.begin("site", &root);
        assert_eq!(
            trees.finish("site", old, vec![(String::new(), Ok(vec![]))]),
            None
        );
        assert!(!trees.get("site").unwrap().is_read());
        assert_eq!(
            trees.finish("site", new, vec![(String::new(), Ok(vec![]))]),
            Some(true)
        );
    }

    #[test]
    fn a_folder_opens_with_those_it_is_in() {
        let mut tree = Tree::default();
        assert!(!tree.is_read());
        let root = vec![
            entry("src", true),
            entry("target", true),
            entry("a.md", false),
        ];
        tree.came("".into(), Some(root));
        tree.came("src".into(), Some(vec![entry("cart", true)]));
        tree.came("src/cart".into(), Some(vec![entry("total.rs", false)]));
        let told = |tree: &Tree, changed: &[(&str, How)]| {
            let changed = changed.iter().copied().collect();
            let all = tree.leaves(&changed).into_iter();
            all.map(|l| {
                let sign = match (l.is_folder, l.open) {
                    (true, true) => "-",
                    (true, false) => "+",
                    _ => " ",
                };
                let dot = if l.dot { "*" } else { "" };
                let mark = l.mark.map_or("".into(), |m| format!("{m:?}"));
                format!("{}{sign}{}{dot}{mark}", " ".repeat(l.depth), l.name)
            })
            .collect::<Vec<_>>()
        };
        let changed = [("src/cart/total.rs", How::Changed), ("a.md", How::New)];
        // What changed inside is told without opening.
        assert_eq!(told(&tree, &changed), ["+src*", "+target", " a.mdNew"]);
        assert_eq!(tree.unfold("src/cart"), ["src/cart", "src"]);
        assert_eq!(tree.folders(), ["", "src", "src/cart"]);
        assert_eq!(
            told(&tree, &changed),
            [
                "-src*",
                " -cart*",
                "   total.rsChanged",
                "+target",
                " a.mdNew"
            ]
        );
        assert!(!tree.turn("src"));
        assert_eq!(told(&tree, &[]), ["+src", "+target", " a.md"]);
        assert!(tree.turn("src"));
        assert_eq!(tree.unfold("src/cart"), [""; 0]);
        // One that is gone closes itself.
        tree.came("src/cart".into(), None);
        assert_eq!(tree.folders(), ["", "src"]);
        assert!(tree.leaves(&HashMap::new())[2].ignored);
    }
}
