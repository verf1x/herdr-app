//! Reference texts from Git's unmerged index. This module has no write path.
//! Edits use the working file's own markers and the regular Files editor.
use super::{Duration, Instant, Path, limited};
use std::path::Component;
use talk::wire::MergeSides;

const SIDE: u64 = 512 << 10;
const META: u64 = 8192;

pub fn merge(root: &Path, path: &str) -> Option<MergeSides> {
    if !root.is_absolute()
        || path.is_empty()
        || path.len() > 4096
        || path.contains(['\0', '\u{fffd}'])
        || Path::new(path)
            .components()
            .any(|c| !matches!(c, Component::Normal(name) if !name.eq_ignore_ascii_case(".git")))
    {
        return None;
    }
    let due = Instant::now() + Duration::from_secs(5);
    let read = |command: &[&str], cap| {
        let options = [
            "--no-optional-locks",
            "--no-replace-objects",
            "--literal-pathspecs",
        ];
        let args = [&options[..], command].concat();
        limited(
            root,
            &args,
            &[0],
            due.saturating_duration_since(Instant::now()),
            cap,
        )
        .ok()
    };
    let entries = || read(&["ls-files", "--unmerged", "-z", "--", path], META);
    let before = entries()?;
    let (stages, ids) = parse(&before, path)?;
    let attr = read(
        &["check-attr", "-z", "conflict-marker-size", "--", path],
        META,
    )?;
    let marker_size: usize = match attr.split_terminator('\0').nth(2)? {
        "unspecified" | "unset" | "set" => 7,
        size => size.parse().ok()?,
    };
    if !(1..=128).contains(&marker_size) {
        return None;
    }
    let mut texts = [None, None, None];
    for (text, id) in texts.iter_mut().zip(ids) {
        let Some(id) = id else { continue };
        let size = read(&["cat-file", "-s", id], 32)?
            .trim()
            .parse::<u64>()
            .ok()?;
        if size > SIDE {
            return None;
        }
        let blob = read(&["cat-file", "blob", id], size)?;
        // The general Git reader makes a lossy string for diagnostics. Never
        // present a lossy conversion as the original version of a file.
        if blob.len() as u64 != size || blob.contains(['\0', '\u{fffd}']) {
            return None;
        }
        *text = Some(blob);
    }
    if before != entries()? {
        return None;
    }
    let [base, ours, theirs] = texts;
    Some(MergeSides {
        stages,
        marker_size,
        base,
        ours,
        theirs,
    })
}

fn parse<'a>(list: &'a str, path: &str) -> Option<(String, [Option<&'a str>; 3])> {
    let mut stages = String::new();
    let mut ids = [None; 3];
    for row in list.split_terminator('\0') {
        let (identity, name) = row.split_once('\t')?;
        let mut words = identity.split_ascii_whitespace();
        let (mode, id, n) = (words.next()?, words.next()?, words.next()?);
        if name != path
            || !matches!(mode, "100644" | "100755")
            || words.next().is_some()
            || !matches!(id.len(), 40 | 64)
            || !id.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return None;
        }
        let slot = match n {
            "1" => 0,
            "2" => 1,
            "3" => 2,
            _ => return None,
        };
        if ids[slot].replace(id).is_some() {
            return None;
        }
        stages.push('|');
        stages.push_str(identity);
    }
    (!stages.is_empty()).then_some((stages, ids))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_single_regular_unmerged_path_contributes_stages() {
        let file = "site/[a]\tfile";
        let hash = "1".repeat(40);
        let entry = |mode: &str, n: u8| format!("{mode} {hash} {n}\t{file}\0");
        let ours = entry("100755", 2);
        let both = ours.clone() + &entry("100644", 3);
        assert_eq!(
            parse(&both, file).unwrap().1,
            [None, Some(hash.as_str()), Some(hash.as_str())]
        );
        assert!(parse(&(ours.clone() + &ours), file).is_none());
        assert!(parse(&ours, "site").is_none());
        for text in [
            String::new(),
            entry("100644", 0),
            entry("120000", 3),
            entry("160000", 2),
        ] {
            assert!(parse(&text, file).is_none());
        }
    }
}
