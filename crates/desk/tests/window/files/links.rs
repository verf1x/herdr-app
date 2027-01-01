//! A secondary press stays on the page. A primary press still follows the link.
use super::*;

pub(crate) fn right_on_link(scene: &mut Scene, row: &'static str) -> gpui::Point<gpui::Pixels> {
    let words = scene.cx.debug_bounds(row).unwrap();
    let (right, none) = (gpui::MouseButton::Right, Modifiers::default());
    for x in (4..300).step_by(12) {
        let at = words.origin + gpui::point(gpui::px(x as f32), gpui::px(15.));
        scene.cx.simulate_mouse_down(at, right, none);
        scene.cx.simulate_mouse_up(at, right, none);
        scene.cx.run_until_parked();
        if scene.model(|m| m.menu.as_ref().is_some_and(|menu| menu.of == "link")) {
            return at;
        }
        if scene.model(|m| m.menu.is_some()) {
            scene.keys("escape");
        }
    }
    panic!("no link menu in {row}");
}

fn read(scene: &Scene) -> String {
    scene
        .cx
        .read_from_clipboard()
        .and_then(|i| i.text())
        .unwrap()
}

pub(crate) fn words(scene: &mut Files, text: &str) {
    let file = format!("{}/shop.htm", scene.root);
    let said = Said {
        text: "Review this".into(),
        files: vec![file],
        transition: None,
        mid: false,
        reached: Reached::Taken,
        turn: None,
    };
    let item = |id: &str, body| Item {
        id: id.into(),
        at: 1,
        end: None,
        over: true,
        body,
    };
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![
            item("u", Body::User(said)),
            item("a", Body::Text { text: text.into() }),
        ],
        head: Box::default(),
    })]);
}

#[gpui::test]
fn the_link_takes_the_right_click_before_the_whole_answer(cx: &mut TestAppContext) {
    let mut files = Files::on(cx, shop(), None);
    words(&mut files, "[Preview the shop](localhost:3123/shop)");
    right_on_link(&mut files, "message-menu-1");
    assert_eq!(files.cx.opened_url(), None);
    assert!(files.sees("asset-choose-browser") && !files.sees("asset-file"));
    files.press("asset-linked");
    assert_eq!(read(&files), "http://localhost:3123/shop");
    right_on_link(&mut files, "message-menu-1");
    files.press("asset-browser");
    assert_eq!(
        files.cx.opened_url().as_deref(),
        Some("http://localhost:3123/shop")
    );
    words(&mut files, "[Write to the shop](mailto:shop@example.org)");
    right_on_link(&mut files, "message-menu-1");
    assert!(!files.sees("asset-choose-browser") && files.sees("asset-outside"));
    files.press("asset-linked");
    assert_eq!(read(&files), "mailto:shop@example.org");
    assert_eq!(
        files.cx.opened_url().as_deref(),
        Some("http://localhost:3123/shop")
    );
}

#[gpui::test]
fn html_in_the_answer_and_in_an_attachment_can_leave_the_app(cx: &mut TestAppContext) {
    let dir = shop();
    fs::write(dir.path().join("shop.htm"), "Shop").unwrap();
    let mut files = Files::on(cx, dir, None);
    words(&mut files, "[See the shop](shop.htm:5)");
    let path = format!("{}/shop.htm", files.root);
    files.press_right("message-file-0");
    assert!(files.sees("asset-browser") && !files.sees("paper-name"));
    files.press("asset-path");
    assert_eq!(read(&files), path);
    let at = right_on_link(&mut files, "message-menu-1");
    assert_eq!(files.cx.opened_url(), None);
    files.press("asset-browser");
    assert_eq!(
        files.cx.opened_url(),
        Some(feed::places::file_url(&path, ""))
    );
    assert!(!files.sees("paper-name"));
    files.cx.simulate_click(at, Modifiers::default());
    files.cx.run_until_parked();
    assert!(files.sees("paper-name"));
}

#[gpui::test]
fn the_tree_the_viewer_and_the_changes_share_the_browser_action(cx: &mut TestAppContext) {
    let dir = shop();
    fs::write(dir.path().join("shop.Xhtm"), "Shop").unwrap();
    fs::create_dir(dir.path().join("photos.html")).unwrap();
    let mut files = Files::on(cx, dir, None);
    // Keep the first frame pending. Opening in the external browser must
    // also work while the embedded preview is still starting.
    let (_send, receive) = async_channel::bounded(1);
    files.cx.update(|_, cx| {
        cx.set_global(desk::Browser(std::rc::Rc::new(move |_, _| {
            Some(Box::new(web::frames::Frames::new(receive.clone(), |_| {})))
        })))
    });
    let path = format!("{}/shop.Xhtm", files.root);
    files.keys("cmd-shift-e");
    files.press_right("leaf-0");
    assert!(!files.sees("asset-browser"));
    files.keys("escape");
    files.press_right("leaf-3");
    assert!(files.sees("asset-browser"));
    files.press("asset-browser");
    assert_eq!(
        files.cx.opened_url(),
        Some(feed::places::file_url(&path, ""))
    );
    files.press("leaf-3");
    files.frame(350);
    assert!(files.sees("paper-opens"));
    files.press("paper-out");
    assert_eq!(
        files.cx.opened_url(),
        Some(feed::places::file_url(&path, ""))
    );
    files.press_right("paper-name");
    files.press("asset-reveal");
    assert_eq!(files.cx.opened_url(), Some(format!("reveal {path}")));
    files.keys("cmd-shift-g");
    files.work(&[("shop.Xhtm", How::Changed), ("gone.html", How::Deleted)]);
    files.press_right("file-0");
    files.press("asset-browser");
    assert_eq!(
        files.cx.opened_url(),
        Some(feed::places::file_url(&path, ""))
    );
    files.press_right("file-1");
    assert!(!files.sees("asset-browser"));
    files.press("asset-path");
    assert_eq!(read(&files), format!("{}/gone.html", files.root));
}

#[gpui::test]
fn a_link_in_a_preview_uses_the_project_root_and_checks_again_at_the_press(
    cx: &mut TestAppContext,
) {
    let dir = shop();
    fs::write(dir.path().join("shop.xhtml"), "Shop").unwrap();
    fs::write(
        dir.path().join("src/notes.md"),
        "[Open the shop](/shop.xhtml#L9)",
    )
    .unwrap();
    let mut files = Files::on(cx, dir, None);
    let path = format!("{}/shop.xhtml", files.root);
    let source = format!("{}/src/notes.md", files.root);
    files.link(&source);
    right_on_link(&mut files, "part-1");
    files.press("asset-path");
    assert_eq!(read(&files), path);
    assert!(files.sees("part-1"));
    right_on_link(&mut files, "part-1");
    fs::remove_file(&path).unwrap();
    files.press("asset-browser");
    assert_eq!(files.cx.opened_url(), None);
    right_on_link(&mut files, "part-1");
    assert!(!files.sees("asset-browser"));
    files.press("asset-path");
    assert_eq!(read(&files), path);
    assert!(files.sees("part-1"));
}

#[gpui::test]
fn editor_and_file_links_in_a_document_keep_their_whole_path(cx: &mut TestAppContext) {
    let dir = shop();
    fs::write(dir.path().join("shop.html"), "Shop").unwrap();
    let source = "[On the disk](file:///shop.html)\n\n[In an editor](cursor://file/shop.html:7)\n\n[In a folder](shop.html)";
    fs::write(dir.path().join("src/notes.md"), source).unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    let mut files = Files::on(cx, dir, None);
    let source = format!("{}/src/notes.md", files.root);
    files.link(&source);
    for row in ["part-1", "part-3"] {
        right_on_link(&mut files, row);
        files.press("asset-path");
        assert_eq!(read(&files), "/shop.html");
    }
    right_on_link(&mut files, "part-5");
    files.press("asset-path");
    assert_eq!(read(&files), format!("{}/src/shop.html", files.root));
}

#[gpui::test]
fn an_outside_link_in_a_page_waits_for_a_primary_click(cx: &mut TestAppContext) {
    let dir = shop();
    fs::write(dir.path().join("notes.md"), "[Visit the shop](https://shop.example.org)\n\n[Write to us](mailto:shop@example.org)\n\n[Source](cursor://file/w/shop/site.rs:7)").unwrap();
    let mut files = Files::on(cx, dir, None);
    let source = format!("{}/notes.md", files.root);
    files.link(&source);
    for (row, url) in [
        ("part-1", "https://shop.example.org"),
        ("part-3", "mailto:shop@example.org"),
    ] {
        let before = files.cx.opened_url();
        let at = right_on_link(&mut files, row);
        assert_eq!(files.cx.opened_url(), before);
        files.press("asset-linked");
        assert_eq!(read(&files), url);
        files.cx.simulate_click(at, Modifiers::default());
        files.cx.run_until_parked();
        assert_eq!(files.cx.opened_url().as_deref(), Some(url));
    }
    let at = right_on_link(&mut files, "part-5");
    files.keys("escape");
    files.cx.simulate_click(at, Modifiers::default());
    files.cx.run_until_parked();
    assert!(!files.sees("part-1") && files.sees("why"));
    assert_eq!(
        files.cx.opened_url().as_deref(),
        Some("mailto:shop@example.org")
    );
}

#[gpui::test]
fn a_browser_gets_the_query_fragment_and_an_escaped_path(cx: &mut TestAppContext) {
    let dir = shop();
    fs::write(dir.path().join("show #1.html"), "Shop").unwrap();
    let mut files = Files::on(cx, dir, None);
    words(
        &mut files,
        "[Preview the shop](show%20%231.html?mode=reader#checkout)",
    );
    right_on_link(&mut files, "message-menu-1");
    files.press("asset-link");
    let path = format!("{}/show #1.html", files.root);
    let url = feed::places::file_url(&path, "?mode=reader#checkout");
    assert_eq!(read(&files), url);
    right_on_link(&mut files, "message-menu-1");
    files.press("asset-choose-browser");
    files.press("asset-launch");
    assert_eq!(files.cx.opened_url(), Some(url));
}

#[gpui::test]
fn a_link_to_another_file_opens_its_heading_on_the_first_visit_and_on_return(
    cx: &mut TestAppContext,
) {
    let mut files = Files::open(cx);
    let mut orders = (1..=640)
        .map(|i| format!("Order {i}\n\n"))
        .collect::<String>();
    orders.push_str("# Total amount\n");
    files.write_out("orders.md", &orders);
    files.write_out(
        "index.md",
        "[See the total amount](orders.md#total-amount)\n",
    );
    files.link("index.md");
    for _ in 0..2 {
        let start = files.cx.debug_bounds("part-1").unwrap();
        files.cx.simulate_click(
            start.origin + gpui::point(px(82.), px(14.)),
            Modifiers::default(),
        );
        files.cx.run_until_parked();
        assert!(files.sees("part-1281") && !files.sees("part-1"));
        files.wheel_over("paper-body", 100_000.);
        assert!(files.sees("part-1"));
        files.press("paper-back");
        assert!(files.sees("part-1") && !files.sees("part-3"));
    }
}

fn thumbnail(files: &mut Files) {
    image::RgbaImage::from_pixel(140, 80, image::Rgba([36, 98, 152, 255]))
        .save(format!("{}/src/tea.png", files.root))
        .unwrap();
}

#[gpui::test]
fn the_picture_and_its_link_in_a_page_keep_their_own_addresses(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    thumbnail(&mut files);
    files.write_out(
        "src/menu.md",
        r#"[<iMG src="tea.png" width="70">](cart.rs:2-3)"#,
    );
    files.link("src/menu.md");
    let bounds = files
        .cx
        .debug_bounds("shot-0")
        .expect("the relative picture");
    assert_eq!(bounds.size.width, px(70.));
    assert_eq!(bounds.size.height, px(40.));
    files.press_right("shot-0");
    assert!(files.sees("asset-image") && files.sees("asset-follow"));
    files.press("asset-path");
    assert_eq!(read(&files), format!("{}/src/tea.png", files.root));
    files.press_right("shot-0");
    files.press("asset-linked");
    let link = feed::places::file_url(&format!("{}/src/cart.rs", files.root), "#L2-L3");
    assert_eq!(read(&files), link);
    for direct in [true, false] {
        if direct {
            files.press("shot-0");
        } else {
            files.press_right("shot-0");
            files.press("asset-follow");
        }
        assert!(!files.sees("large-picture") && !files.sees("part-1"));
        files.keys("cmd-shift-m");
        files.write("Check cart");
        files.keys("enter");
        let notes = files.begun();
        let note = notes.last().unwrap();
        assert_eq!(
            (note.path.as_str(), note.from, note.to),
            ("src/cart.rs", 2, 3)
        );
        assert_eq!(note.quote.trim(), "one();\n    two();");
        files.press("paper-back");
        assert!(files.sees("shot-0"));
    }
}

#[gpui::test]
fn a_linked_thumbnail_in_chat_opens_the_link_only_on_a_primary_press(cx: &mut TestAppContext) {
    let mut files = Files::on(cx, shop(), None);
    thumbnail(&mut files);
    let url = "https://shop.example/tea(black)";
    words(&mut files, &format!("[![Tea](src/tea.png)]({url})"));
    files.press_right("shot-0");
    assert!(files.sees("asset-follow") && files.sees("asset-link-browser"));
    files.press("asset-linked");
    assert_eq!(read(&files), url);
    assert_eq!(files.cx.opened_url(), None);
    files.press("shot-0");
    assert_eq!(files.cx.opened_url().as_deref(), Some(url));
    assert!(!files.sees("large-picture"));
    words(&mut files, "[![Tea](src/tea.png)](javascript:show(3))");
    files.press_right("shot-0");
    assert!(!files.sees("asset-follow"));
    files.keys("escape");
    files.press("shot-0");
    assert!(files.sees("large-picture"));
}

#[gpui::test]
fn a_notebook_page_opens_a_picture_and_follows_a_link_beyond_its_portion(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    thumbnail(&mut files);
    let mut source = String::from("![Shop](tea.png)\n\n[Go to the totals](#totals)\n\n");
    source.push_str(&"A row.\n\n".repeat(215));
    source.push_str("## Totals\n\n[Open the cart](cart.rs)");
    let book = serde_json::json!({"cells":[{"cell_type":"markdown","source":source}]});
    files.write_out("src/sales.ipynb", &book.to_string());
    files.link("src/sales.ipynb");
    files.press("shot-0");
    assert!(files.sees("large-picture"));
    files.keys("escape");
    let follow = |files: &mut Files, part| {
        let start = files.cx.debug_bounds(part).expect(part);
        files.cx.simulate_click(
            start.origin + gpui::point(px(82.), px(14.)),
            Modifiers::default(),
        );
        files.cx.run_until_parked();
    };
    follow(&mut files, "part-3");
    assert!(files.sees("part-435") && !files.sees("page-more"));
    follow(&mut files, "part-437");
    assert!(!files.sees("part-435") && files.sees("paper-comment"));
}
