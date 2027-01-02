// HERDR L9. File managers supply URIs in addition to the display names.
// Treat a mixed or non-local list as ordinary text. No address is fetched.
use gpui::{ClipboardEntry, ClipboardItem, ExternalPaths};
use url::Url;

pub(super) fn files(bytes: &[u8]) -> Option<ClipboardItem> {
    let source = std::str::from_utf8(bytes).ok()?;
    let mut paths = ExternalPaths::default();
    for line in source.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let url = Url::parse(line).ok()?;
        if url.scheme() != "file"
            || url.host_str().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return None;
        }
        let p = url.to_file_path().ok()?;
        if !p.is_absolute() || p.as_os_str().as_encoded_bytes().contains(&0) {
            return None;
        }
        paths.0.push(p);
    }
    if paths.0.is_empty() {
        return None;
    }
    let names = paths
        .0
        .iter()
        .map(|p| p.to_string_lossy())
        .collect::<Vec<_>>()
        .join("\n");
    let mut item = ClipboardItem::new_string(names);
    item.entries.insert(0, ClipboardEntry::ExternalPaths(paths));
    Some(item)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_local_clipboard_list_gives_files() {
        let item =
            files(b"# paths\r\nfile:///shop/tea%20cup.png\r\nfile://localhost/shop/%23one\r\n")
                .unwrap();
        assert_eq!(
            item.text().as_deref(),
            Some("/shop/tea cup.png\n/shop/#one")
        );
        let ClipboardEntry::ExternalPaths(paths) = &item.entries[0] else {
            panic!()
        };
        assert_eq!(paths.0.len(), 2);
        for bad in [
            "",
            "# comment",
            "https://shop.invalid/cart",
            "file://site/tea",
            "file:///shop/%00",
            "file:///shop/tea\nhttps://site.invalid/cart",
        ] {
            assert!(files(bad.as_bytes()).is_none(), "{bad}");
        }
    }
}
