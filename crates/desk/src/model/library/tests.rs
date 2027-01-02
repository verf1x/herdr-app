use super::disk::{export, install, read, saved};
use super::portable::{BYTES, Transcript};
use flate2::{Compression, write::GzEncoder};
use std::io::Write;
use talk::{Body, Item, Reached, Said};

fn line(text: &str) -> Item {
    Item {
        id: "private-message".into(),
        at: 42,
        end: None,
        over: true,
        body: Body::Text {
            text: text.to_owned(),
        },
    }
}

#[test]
fn a_long_unicode_message_remains_plain_even_with_embedded_markup() {
    let text = "![plot](https://shop.invalid/plot.png)\n\n```mermaid\nflowchart LR\n```\n"
        .repeat(90)
        + &"Корзина 🥫".repeat(500);
    let doc = copy(&text);
    let rows = feed::Rows::archive(doc.items());
    let words = rows.words(0).unwrap();
    assert!(words.pieces().len() > 2);
    let mut rebuilt = String::new();
    for &piece in words.pieces() {
        assert!(piece.code.is_none() && piece.of.is_none());
        assert!(words.text(piece).len() <= 4096);
        rebuilt.push_str(words.text(piece));
    }
    assert_eq!(rebuilt, text);
}
fn copy(text: &str) -> Transcript {
    let mut copy = Transcript::new("Shop");
    copy.add(&[line(text)]).unwrap();
    copy
}
fn gzip(raw: &[u8]) -> Vec<u8> {
    let mut writer = GzEncoder::new(Vec::new(), Compression::fast());
    writer.write_all(raw).unwrap();
    writer.finish().unwrap()
}

#[test]
fn the_only_portable_fields_are_text_author_time_and_a_safe_label() {
    let source=Item{
        body:Body::User(Said{
            text:"<thread kind=\"task\" id=\"hidden\" agent=\"codex\" title=\"secret\" project=\"shop\">\nBring stock\n<note>hidden advice</note>\n</thread>".into(),
            files:vec!["/private/a.png".into()],transition:Some(Box::new(("old".into(),"new".into()))),
            reached:Reached::Taken,turn:Some("private-turn".into()),mid:true,
        }),..line("")
    };
    let thought = Item {
        body: Body::Thought {
            text: "private planning".into(),
        },
        ..line("")
    };
    let mut out = Transcript::new("Shop");
    out.add(&[
        source,
        thought,
        line("Склад 🥫\n![image](https://shop.invalid/cart.png)"),
    ])
    .unwrap();
    let raw = out.encode().unwrap();
    let saved = Transcript::decode(&raw).unwrap();
    assert_eq!(saved.id(), out.id());
    assert_eq!(
        saved.items(),
        [
            Item {
                id: "archive-0".into(),
                at: 42,
                end: None,
                over: false,
                body: Body::User(Said {
                    text: "Bring stock".into(),
                    files: vec![],
                    mid: false,
                    reached: Reached::Taken,
                    transition: None,
                    turn: None,
                })
            },
            Item {
                id: "archive-1".into(),
                ..line("Склад 🥫\n![image](https://shop.invalid/cart.png)")
            },
        ]
    );
}

#[test]
fn invalid_headers_records_controls_and_trailing_members_are_refused() {
    let header = r#"{"format":"herdr-thread-v1","messages":1,"title":"Shop"}"#;
    let message = r#"{"author":"person","text":"Hello","at":7}"#;
    let good = format!("{header}\n{message}\n");
    let bytes = gzip(good.as_bytes());
    assert!(Transcript::decode(&bytes).is_ok());
    assert!(Transcript::decode(&[bytes.as_slice(), bytes.as_slice()].concat()).is_err());
    assert!(Transcript::decode(&[bytes.as_slice(), b"extra"].concat()).is_err());
    assert!(Transcript::decode(&bytes[..bytes.len() - 1]).is_err());
    for bad in [
        good.replace("thread-v1", "thread-v2"),
        good.replace("Shop", "../../shop"),
        good.replace("Shop", r"C:\\shop"),
        good.replace("Shop", "Shop\u{202e}gnp"),
        good.replace("Hello", r"Hello\u0000"),
        good.replace("Hello", "Hello\u{200b}"),
        good.replace("person", "system"),
        good.replace("Hello", "    "),
        good.replace(r#""at":7"#, r#""at":7,"files":["/shop"]"#),
        good.replace(r#""at":7"#, r#""at":7,"at":7"#),
        good.replace(r#""messages":1"#, r#""messages":20001"#),
        good.replace(r#""messages":1"#, r#""messages":0"#),
        good.replace(r#""messages":1"#, r#""messages":1,"chat":"live""#),
        good.replace("Hello", &"x".repeat(128 * 1024 + 1)),
        good.replace(message, ""),
        format!("{good}{message}\n"),
    ] {
        assert!(Transcript::decode(&gzip(bad.as_bytes())).is_err());
    }
    let huge = gzip(&vec![b'a'; BYTES + 1]);
    assert!(huge.len() < BYTES / 100 && Transcript::decode(&huge).is_err());
}

#[test]
fn import_is_private_idempotent_and_never_replaces_a_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let selected = root.join("Shop.jsonl.gz");
    let document = copy("Cart");
    export(&selected, &document).unwrap();
    assert!(export(&selected, &copy("wrong")).is_err());
    assert_eq!(read(&selected).unwrap().id(), document.id());
    let stored = install(root, &document).unwrap();
    let folder = root.join("thread-views");
    let payload = folder.join(format!("{}.jsonl.gz", document.id()));
    let stamp = payload.metadata().unwrap().modified().unwrap();
    let mut changed_title = Transcript::new("A different title");
    changed_title.add(&[line("Cart")]).unwrap();
    assert_eq!(install(root, &changed_title).unwrap(), stored);
    assert_eq!(payload.metadata().unwrap().modified().unwrap(), stamp);
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    assert_eq!(
        saved(root, &document.id(), &stored).unwrap().id(),
        document.id()
    );
    assert!(saved(root, "../Shop", &stored).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for path in [&payload, &selected, &folder] {
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
        }
    }
    std::fs::write(&payload, copy("wrong").encode().unwrap()).unwrap();
    assert!(saved(root, &document.id(), &stored).is_err());
    assert!(install(root, &document).is_err());
    assert_eq!(read(&payload).unwrap().id(), copy("wrong").id());
}

#[cfg(unix)]
#[test]
fn symlink_fifo_directory_and_hard_link_are_not_import_storage() {
    use std::{
        ffi::CString,
        os::unix::{ffi::OsStrExt, fs::symlink},
    };
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let doc = copy("Shop");
    let source = root.join("shop.jsonl.gz");
    export(&source, &doc).unwrap();
    let link = root.join("alias.jsonl.gz");
    symlink(&source, &link).unwrap();
    assert!(read(&link).is_err());
    assert!(export(&link, &doc).is_err());
    let fifo = root.join("pipe.jsonl.gz");
    let name = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: name is a NUL-terminated path in this test's temporary folder.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    assert!(read(&fifo).is_err());
    let folder = root.join("thread-views");
    symlink(root, &folder).unwrap();
    assert!(install(root, &doc).is_err());
    std::fs::remove_file(&folder).unwrap();
    let entry = install(root, &doc).unwrap();
    let body = folder.join(format!("{}.jsonl.gz", doc.id()));
    std::fs::hard_link(&body, root.join("other")).unwrap();
    assert!(saved(root, &doc.id(), &entry).is_err());
}

#[test]
fn only_removing_an_exact_copy_releases_an_import_slot() {
    use super::{disk::Removal, portable::FILES};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let original = root.join("Shop.jsonl.gz");
    let doc = copy("Cart");
    export(&original, &doc).unwrap();
    let stored = install(root, &doc).unwrap();
    for index in 1..FILES {
        install(root, &copy(&format!("Cart {index}"))).unwrap();
    }
    let next = copy("Stock");
    assert!(install(root, &next).is_err());
    let mut renamed = Transcript::new("Renamed");
    renamed.add(&[line("Cart")]).unwrap();
    assert_eq!(renamed.id(), doc.id());
    assert!(Removal::prepare(root, "../Shop", &stored).is_err());
    assert!(Removal::prepare(root, &doc.id(), &renamed.stored()).is_err());
    assert!(Removal::prepare(root, &next.id(), &stored).is_err());
    let request = Removal::prepare(root, &doc.id(), &stored).unwrap();
    request.finish().unwrap();
    assert!(saved(root, &doc.id(), &stored).is_err());
    assert!(Removal::prepare(root, &doc.id(), &stored).is_err());
    assert_eq!(read(&original).unwrap().id(), doc.id());
    install(root, &next).unwrap();
    assert!(install(root, &doc).is_err());
}

#[cfg(unix)]
#[test]
fn deleting_a_copy_rechecks_file_directory_and_links_after_confirmation() {
    use super::disk::Removal;
    use std::{fs, os::unix::fs::symlink};
    for cause in ["body", "replacement", "link", "alias", "directory"] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let doc = copy("Cart");
        let stored = install(root, &doc).unwrap();
        let dir = root.join("thread-views");
        let body = dir.join(format!("{}.jsonl.gz", doc.id()));
        let other = root.join("Shop.jsonl.gz");
        let request = Removal::prepare(root, &doc.id(), &stored).unwrap();
        match cause {
            "body" => fs::write(&body, copy("Stock").encode().unwrap()).unwrap(),
            "replacement" => {
                fs::rename(&body, &other).unwrap();
                install(root, &doc).unwrap();
            }
            "link" => {
                fs::rename(&body, &other).unwrap();
                symlink(&other, &body).unwrap();
            }
            "alias" => fs::hard_link(&body, &other).unwrap(),
            "directory" => {
                fs::rename(&dir, root.join("before")).unwrap();
                install(root, &doc).unwrap();
            }
            _ => unreachable!(),
        }
        let bytes = fs::read(&body).unwrap();
        assert!(request.finish().is_err(), "{cause}");
        assert_eq!(fs::read(&body).unwrap(), bytes, "{cause}");
        if matches!(cause, "link" | "alias" | "body") {
            assert!(
                Removal::prepare(root, &doc.id(), &stored).is_err(),
                "{cause}"
            );
        }
    }
}
