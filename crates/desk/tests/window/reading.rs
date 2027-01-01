//! Reading and composing choices belong to this window profile.
use super::*;

pub(super) fn option(scene: &mut Scene, query: &str, id: &'static str) {
    scene.press("preferences");
    scene.press("search-settings");
    scene.write(query);
    scene.press(id);
    scene.keys("escape");
}

fn position(scene: &Scene) -> (usize, gpui::Pixels, bool) {
    let feed = scene.model(|m| m.here().unwrap().feed.clone());
    feed.read_with(&scene.cx, |f, _| {
        let top = f.list().logical_scroll_top();
        (
            top.item_ix,
            top.offset_in_item,
            f.list().is_following_tail(),
        )
    })
}

fn reply(n: usize) -> Item {
    Item {
        id: format!("r{n}"),
        at: n as u64,
        end: Some(100),
        over: true,
        body: Body::Text {
            text: format!("Shop {n}.\n\n").repeat(130),
        },
    }
}

fn tell(scene: &mut Scene, chat: &str, items: Vec<Item>) {
    scene.hear(vec![Word::News(News::Chat {
        chat: chat.into(),
        start: 0,
        items,
        head: Box::default(),
    })]);
    scene.frame(80);
}

#[gpui::test]
fn the_reading_choice_applies_to_open_and_new_chats_and_preserves_a_manual_position(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("window.json");
    let rows = || vec![row("a", 1, Status::Idle), row("b", 2, Status::Idle)];
    let mut scene = Scene::new(cx, Some(file.clone()), rows());
    scene.go(Page::Chat("a".into()));
    tell(&mut scene, "a", vec![reply(1)]);
    assert!(position(&scene).2);
    option(&mut scene, "прокрутка", "settings-long-answers");
    assert!(scene.desk(|d| d.kept.hold_long_answers));
    assert!(position(&scene).2);
    tell(&mut scene, "a", vec![reply(1), reply(2)]);
    let first = position(&scene);
    assert!(!first.2 && scene.sees("to-end"));
    scene.keys("pagedown");
    let reading = position(&scene);
    assert!(reading.0 > first.0, "{first:?} -> {reading:?}");
    scene.go(Page::Chat("b".into()));
    tell(&mut scene, "b", vec![]);
    tell(&mut scene, "b", vec![reply(3)]);
    assert_eq!(position(&scene), (0, gpui::px(0.), false));
    scene.press("row-a");
    // A second client completed another reply while this page was hidden.
    tell(&mut scene, "a", vec![reply(1), reply(2), reply(4)]);
    assert_eq!(position(&scene), reading);
    option(&mut scene, "long replies", "settings-long-answers");
    assert_eq!(position(&scene), reading);
    scene.press("to-end");
    tell(
        &mut scene,
        "a",
        vec![reply(1), reply(2), reply(4), reply(5)],
    );
    assert!(position(&scene).2);
    option(&mut scene, "scroll", "settings-long-answers");
    scene.pass(600);
    drop(scene);
    let restored = Scene::new(cx, Some(file), rows());
    assert!(restored.desk(|d| d.kept.hold_long_answers));
}

#[gpui::test]
fn markdown_keeps_an_inline_file_and_the_exact_words_through_undo_and_send(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::three(cx);
    scene.write("**Смотри** ");
    option(&mut scene, "подсветка", "settings-markdown-drafts");
    assert!(scene.desk(|d| d.kept.markdown_drafts));
    scene.keys("cmd-l");
    scene.write("@ca");
    scene.hear(vec![Word::News(News::Found {
        folder: "/w/shop".into(),
        words: "ca".into(),
        files: vec!["src/cart.rs".into()],
    })]);
    scene.press("hint-0");
    scene.frame(120);
    let linked = scene.field();
    assert!(linked.starts_with("**Смотри** @src/cart.rs"));
    assert!(scene.sees("inline: cart.rs"));
    scene.keys("backspace");
    assert!(!scene.sees("inline: cart.rs"));
    scene.keys("cmd-z");
    scene.frame(100);
    assert_eq!(scene.field(), linked);
    assert!(scene.sees("inline: cart.rs"));
    scene.write(" and `shop`");
    scene.go(Page::Chat("b".into()));
    scene.tell("b", Head::default());
    scene.write("plain");
    scene.frame(80);
    assert_eq!(scene.field(), "plain");
    scene.go(Page::Chat("a".into()));
    scene.frame(170);
    let words = format!("{linked} and `shop`");
    assert_eq!(scene.field(), words);
    assert!(scene.sees("inline: cart.rs"));
    scene.keys("enter");
    assert_eq!(scene.sent(), [(words, false)]);
}

#[gpui::test]
fn math_switch_reflows_open_chats_and_markdown_without_changing_the_source(
    cx: &mut TestAppContext,
) {
    let mut files = super::files::Files::open(cx);
    files.wide();
    let mut message = reply(1);
    message.body = Body::Text {
        text: r"Area $\pi r^2$".into(),
    };
    tell(&mut files.scene, "a", vec![message]);
    assert!(!files.sees("inline-math"));
    option(&mut files.scene, "latex", "settings-math");
    assert!(files.sees("inline-math"));
    let page = r"Area \[\frac{a}{b}\]";
    files.write_out("area.md", page);
    files.link("area.md");
    assert!(files.sees("display-math"));
    option(&mut files.scene, "math", "settings-math");
    assert!(!files.sees("display-math") && !files.sees("inline-math"));
    assert_eq!(
        std::fs::read_to_string(PathBuf::from(&files.root).join("area.md")).unwrap(),
        page
    );
}
