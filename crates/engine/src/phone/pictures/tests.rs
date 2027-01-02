use super::*;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use talk::{Act, Reached, Said, Step};
use tempfile::{TempDir, tempdir};

fn root() -> (TempDir, Row) {
    let dir = tempdir().unwrap();
    let folder = dir.path().join("shop");
    fs::create_dir(&folder).unwrap();
    (
        dir,
        Row {
            chat: "a".into(),
            folder: client::place::wire(&folder),
            ..Default::default()
        },
    )
}

fn image(row: &Row, name: &str) -> PathBuf {
    let path = Path::new(&row.folder).join(name);
    image::RgbImage::new(72, 10).save(&path).unwrap();
    path
}

fn item(id: &str, body: Body) -> Item {
    Item {
        id: id.to_owned(),
        at: 1,
        end: None,
        over: false,
        body,
    }
}
fn text(body: &str) -> Item {
    item("reply", Body::Text { text: body.into() })
}
fn user(files: Vec<String>) -> Item {
    item(
        "message",
        Body::User(Said {
            transition: None,
            text: "![one](front.png)".into(),
            files,
            mid: false,
            reached: Reached::Taken,
            turn: None,
        }),
    )
}
fn get(g: &Gallery, request: &Value) -> Value {
    let (asked, data) = g.part(1, request, 0).unwrap().read();
    asked.reply(g, data).1
}

#[test]
fn phone_picture_handles_are_per_connection_and_survive_paging() {
    let (_dir, row) = root();
    let path = image(&row, "front page.png").to_str().unwrap().to_owned();
    let mut step = Step::new(Act::Tasks);
    step.pictures.push(path.clone());
    let items = [
        user(vec![path.clone()]),
        item("step", Body::Step(step)),
        text("![one](<front page.png>) and [two](front%20page.png)"),
    ];
    let mut g = Gallery::default();
    let list = g.snapshot(items.iter(), &row);
    let key = &list[0]["mobilePictures"][0]["key"];
    assert_eq!(key.as_str().unwrap().len(), 32);
    for message in &list {
        assert_eq!(message["mobilePictures"].as_array().unwrap().len(), 1);
        assert_eq!(message["mobilePictures"][0]["name"], "front page.png");
        assert_eq!(message["mobilePictures"][0]["key"], *key);
        assert!(!message.to_string().contains(&row.folder));
    }
    assert_eq!(list[2]["mobilePictures"][0]["link"], "front page.png");
    let input = json!({"item":"reply","key":key,"offset":0});
    assert_eq!(get(&g, &input)["data"]["type"], "image/png");
    let mut other = Gallery::default();
    let second = other.snapshot(items.iter(), &row);
    assert_ne!(second[0]["mobilePictures"][0]["key"], *key);
    assert!(other.part(9, &input, 0).is_none());
    let again = g.snapshot(items.iter(), &row);
    assert_eq!(again[2]["mobilePictures"][0]["key"], *key);
    for (field, bad) in [
        ("item", json!("missing")),
        ("key", json!(path)),
        ("offset", json!(-1)),
        ("offset", json!(1)),
        ("offset", json!(MAX)),
    ] {
        let mut bad_input = input.clone();
        bad_input[field] = bad;
        assert!(g.part(9, &bad_input, 0).is_none());
    }
    assert!(g.part(9, &input, 3).is_none());
    let (asked, data) = g.part(10, &input, 0).unwrap().read();
    assert!(data.is_some());
    g.item(&text("changed"), &row);
    let reply = asked.reply(&g, data).1;
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["id"], 10);
    assert!(reply["data"].is_null());
    assert!(g.part(1, &input, 0).is_none());
    assert!(
        g.part(1, &json!({"item":"step","key":key,"offset":0}), 0)
            .is_some()
    );
}

#[test]
fn phone_pictures_exclude_code_web_links_and_paths_outside_the_thread() {
    let (dir, row) = root();
    let folder = Path::new(&row.folder);
    image(&row, "front.png");
    let outside = image(&row, "../outside.png").canonicalize().unwrap();
    #[cfg(unix)]
    {
        symlink("../outside.png", folder.join("link.png")).unwrap();
        symlink(dir.path(), folder.join("shortcut")).unwrap();
    }
    #[cfg(windows)]
    {
        let made = client::background(&mut std::process::Command::new("cmd.exe"))
            .current_dir(dir.path())
            .args(["/d", "/c", "mklink", "/J", r"shop\shortcut", "."])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
    let mut g = Gallery::default();
    let message = text(&format!(
        "![a](../outside.png) [b](%2e%2e/outside.png) [c]({})\n\n[bad](link.png) [bad](shortcut/outside.png) [site](https://shop.example/shop.png) [local](//site/one.png) ![d](missing.png)\n\n`![a](front.png)`\n\n~~~md\n![b](front.png)\n~~~",
        outside.display()
    ));
    for i in [
        message,
        user(vec![]),
        item(
            "think",
            Body::Thought {
                text: "[x](front.png)".into(),
            },
        ),
    ] {
        assert!(g.item(&i, &row).get("mobilePictures").is_none());
    }
    // A user may deliberately attach a file from a different folder.
    let attached = user(vec![outside.to_str().unwrap().into()]);
    assert_eq!(
        g.item(&attached, &row)["mobilePictures"][0]["name"],
        "outside.png"
    );
    let url = url::Url::from_file_path(folder.join("front.png")).unwrap();
    let absolute = text(&format!("[page]({url})"));
    assert_eq!(
        g.item(&absolute, &row)["mobilePictures"][0]["name"],
        "front.png"
    );
    let bad = folder.join("bad.png");
    fs::write(&bad, b"an ordinary file").unwrap();
    assert!(
        g.item(&text("[bad](bad.png)"), &row)
            .get("mobilePictures")
            .is_none()
    );
    let large = image(&row, "large.png");
    File::options()
        .write(true)
        .open(large)
        .unwrap()
        .set_len(MAX as u64 + 1)
        .unwrap();
    assert!(
        g.item(&text("[big](large.png)"), &row)
            .get("mobilePictures")
            .is_none()
    );
}

#[test]
fn phone_pictures_do_not_mix_versions_or_reopen_a_replaced_link() {
    let (_dir, row) = root();
    let path = image(&row, "page.png");
    let mut g = Gallery::default();
    let msg = text("[page](page.png)");
    let shown = g.item(&msg, &row);
    let key = &shown["mobilePictures"][0]["key"];
    let input = json!({"item":"reply","key":key,"offset":0});
    let another = image(&row, "second.png");
    fs::rename(&another, &path).unwrap();
    assert_eq!(get(&g, &input)["ok"], false);
    let updated = g.item(&msg, &row);
    let new = &updated["mobilePictures"][0]["key"];
    assert_ne!(*new, *key);
    assert!(g.part(7, &input, 0).is_none());
    let mut input = input;
    input["key"] = new.clone();
    assert_eq!(get(&g, &input)["ok"], true);
    image(&row, "../other.png");
    fs::remove_file(&path).unwrap();
    #[cfg(unix)]
    symlink("../other.png", path).unwrap();
    #[cfg(windows)]
    fs::hard_link(Path::new(&row.folder).join("../other.png"), path).unwrap();
    assert_eq!(get(&g, &input)["ok"], false);
}

#[test]
fn phone_picture_preview_is_bounded_and_original_arrives_in_order() {
    let (_dir, row) = root();
    let path = Path::new(&row.folder).join("wide.png");
    let canvas = image::RgbImage::from_fn(1600, 800, |x, y| {
        image::Rgb([x as u8, y as u8, (x + y) as u8])
    });
    canvas.save(&path).unwrap();
    let mut source = fs::read(&path).unwrap();
    if source.len() <= PART {
        source.resize(PART + 1234, 17);
    }
    assert!(image::load_from_memory(&source).is_ok());
    fs::write(&path, &source).unwrap();
    let mut g = Gallery::default();
    let m = g.item(&text("![wide](wide.png)"), &row);
    let key = &m["mobilePictures"][0]["key"];
    let mut input = json!({"item":"reply","key":key,"offset":0,"preview":true});
    let part = get(&g, &input);
    assert_eq!(part["data"]["type"], "image/jpeg");
    let bytes = BASE64_STANDARD
        .decode(part["data"]["data"].as_str().unwrap())
        .unwrap();
    assert_eq!(bytes.len(), part["data"]["size"].as_u64().unwrap() as usize);
    assert!(bytes.len() <= PART);
    let preview = image::load_from_memory(&bytes).unwrap();
    assert_eq!((preview.width(), preview.height()), (720, 360));
    input["preview"] = json!(false);
    let mut original = Vec::new();
    for offset in (0..source.len()).step_by(PART) {
        input["offset"] = json!(offset);
        let chunk = get(&g, &input);
        assert_eq!(chunk["data"]["type"], "image/png");
        assert_eq!(chunk["data"]["size"], source.len());
        original.extend_from_slice(
            &BASE64_STANDARD
                .decode(chunk["data"]["data"].as_str().unwrap())
                .unwrap(),
        );
    }
    assert_eq!(original, source);
    input["offset"] = json!(source.len().div_ceil(PART) * PART);
    assert_eq!(get(&g, &input)["ok"], false);
}
