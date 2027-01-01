//! What a file looks like to selection, comments and navigation.
use super::*;

fn select(files: &mut Files, first: &'static str, last: &'static str) -> String {
    files.frame(300);
    let start = files.cx.debug_bounds(first).expect(first);
    let end = files.cx.debug_bounds(last).expect(last);
    let from = start.origin + gpui::point(px(36.), px(12.));
    let to = end.origin + gpui::point(end.size.width - px(25.), end.size.height - px(9.));
    drag(files, from, to)
}

fn drag(
    files: &mut Files,
    from: gpui::Point<gpui::Pixels>,
    to: gpui::Point<gpui::Pixels>,
) -> String {
    let left = gpui::MouseButton::Left;
    let none = Modifiers::default();
    files.cx.simulate_mouse_down(from, left, none);
    files
        .cx
        .simulate_mouse_move(from + gpui::point(px(65.), px(3.)), left, none);
    files.cx.simulate_mouse_move(to, left, none);
    files.frame(16);
    let held = files.cx.update(gpui_base::TextSelection::selected_text);
    assert!(!held.is_empty(), "{from:?} {to:?}");
    files.cx.simulate_mouse_up(to, left, none);
    files.cx.run_until_parked();
    files.cx.update(gpui_base::TextSelection::selected_text)
}

fn write_on(files: &mut Files, id: &'static str) {
    let point = files.cx.debug_bounds(id).unwrap().center();
    files
        .cx
        .simulate_mouse_move(point, None, Modifiers::default());
    files.frame(160);
    files.press(id);
    assert!(files.sees("note-field"), "{id}");
}

#[gpui::test]
fn metadata_and_six_levels_of_headings_keep_their_source_lines(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let text = "---\ntitle: Orders\nstock: 12\n---\n# Shop\n## Items\n### Sale\n#### London\n##### Market\n###### Tea\n\n- fruit\n  - apple\n  - pear\n- tea\n\n> Quote **bold**.\n\n***\n\nFinish.\n";
    files.write_out("sale.md", text);
    files.link("sale.md");
    for id in [
        "part-2", "part-5", "part-6", "part-7", "part-8", "part-9", "part-10", "part-12",
        "part-15", "part-17", "part-19", "part-21",
    ] {
        assert!(files.sees(id), "{id}");
    }
    let text = select(&mut files, "part-5", "part-17");
    let mut tail = text.as_str();
    for word in [
        "Shop", "Items", "Sale", "London", "Market", "Tea", "fruit", "apple", "pear", "tea",
        "Quote", "bold",
    ] {
        tail = tail
            .split_once(word)
            .unwrap_or_else(|| panic!("missing {word} in {text:?}"))
            .1;
    }
    write_on(&mut files, "plus-10");
    files.write("Which tea?");
    files.keys("enter");
    let notes = files.begun();
    assert_eq!(notes[0].from, 10);
    assert_eq!(notes[0].quote, "###### Tea");
}

#[gpui::test]
fn an_empty_page_can_be_written_and_an_open_fence_keeps_its_last_line(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.write_out("new.md", "");
    files.link("new.md");
    assert!(files.sees("empty-page") && !files.sees("part-1"));
    files.press("paper-text");
    files.press("paper-body");
    files.write("# Orders");
    files.press("paper-drawn");
    assert!(!files.sees("empty-page") && files.sees("part-1"));
    files.write_out("open.md", "# Notes\n\n~~~rust\nlet a = 1;\nlet b = 2;");
    files.link("open.md");
    write_on(&mut files, "plus-4");
    files.write("Two lines");
    files.keys("enter");
    let notes = files.begun();
    assert_eq!((notes[0].from, notes[0].to), (4, 5));
    assert!(notes[0].quote.contains("let b = 2;"));
}

#[gpui::test]
fn copied_prices_and_table_cells_are_the_rendered_words(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let text = concat!(
        "**$15** set, $2 off and \\$5 shipping. `$20`\n\n",
        "| Tea | Pack | Total |\n| :-- | :--: | --: |\n| `Tea|Black` | 3 | $15 |\n| Fruit \\| Apple | **4** | $9 |\n\n",
        "End\n",
    );
    files.write_out("cart.md", text);
    files.link("cart.md");
    let words = select(&mut files, "part-1", "part-8");
    let all = words.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(
        all,
        "$15 set, $2 off and $5 shipping. $20 Tea Pack Total Tea|Black 3 $15 Fruit | Apple 4 $9 End"
    );
}

#[gpui::test]
fn detecting_links_keeps_a_selection_and_comment_on_the_original_line(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let text = concat!(
        "Account\n\n",
        "`src/cart.rs:2` and `https://shop.example/orders`\n\n",
        "`--help` `git status` `2.1.0` `..`\n",
    );
    files.write_out("docs.md", text);
    files.link("docs.md");
    let words = select(&mut files, "part-3", "part-3");
    assert_eq!(
        words.trim(),
        "src/cart.rs:2 and https://shop.example/orders"
    );
    assert!(files.sees("paper-offer"));
    files.press("paper-offer");
    assert!(files.sees("note-field"));
    files.write("Check the range");
    files.keys("enter");
    let notes = files.begun();
    assert_eq!((notes[0].from, notes[0].to), (3, 3));
    assert!(!notes[0].quote.contains("file://"));
    let file = files.on_disk("docs.md");
    let quote = &notes[0].quote;
    assert!(
        quote.contains("src/cart.rs:2") && quote.contains("https://shop.example/orders"),
        "{quote:?}"
    );
    assert!(
        file.contains(quote) && !notes[0].locate(&file).lost,
        "{quote:?} in {file:?}"
    );
    files.frame(330);
    assert!(files.sees("note-0"));
    assert!(
        files
            .cx
            .update(gpui_base::TextSelection::selected_text)
            .is_empty()
    );
    let at = links::right_on_link(&mut files, "part-3");
    files.press("asset-path");
    assert_eq!(
        files.cx.read_from_clipboard().and_then(|i| i.text()),
        Some(format!("{}/src/cart.rs", files.root))
    );
    files.cx.simulate_click(at, Modifiers::default());
    files.cx.run_until_parked();
    assert!(!files.sees("part-3") && files.sees("paper-body"));
}

#[gpui::test]
fn the_quote_stops_in_the_second_cell_and_keeps_the_escaped_pipe(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let row = r"| Fruit \| Apple | **Pack** | Total |";
    let text = format!("| Order | Unit | Amount |\n| --- | --- | --- |\n{row}\n");
    files.write_out("sale.md", &text);
    files.link("sale.md");
    files.frame(330);
    let mut rect = |name| files.cx.debug_bounds(name).expect(name);
    let a = rect("content-page-0-1-0");
    let b = rect("content-page-0-1-1");
    let from = gpui::point(a.left() + px(1.), a.center().y);
    let to = gpui::point(b.right() - px(1.), b.center().y);
    let words = drag(&mut files, from, to);
    assert_eq!(
        words.split_whitespace().collect::<Vec<_>>(),
        ["Fruit", "|", "Apple", "Pack"]
    );
    files.press("paper-offer");
    files.write("Which unit?");
    files.keys("enter");
    let notes = files.begun();
    let note = &notes[0];
    assert_eq!((note.from, note.to), (3, 3));
    assert!(
        note.quote.starts_with(r"Fruit \| Apple") && note.quote.contains("Pack"),
        "{note:?}"
    );
    assert!(
        !note.quote.contains("Total") && !note.locate(&text).lost,
        "{note:?}"
    );
    files.frame(300);
    write_on(&mut files, "plus-3");
    files.write("The whole row");
    files.keys("enter");
    assert!(files.begun().iter().any(|n| n.quote == row));
}

#[gpui::test]
fn a_quote_over_two_paragraphs_keeps_the_complete_source_lines(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let text = "# Orders\n\n## London\n### Market\n\n*All* items\n\nTotal\n";
    files.write_out("orders.md", text);
    files.link("orders.md");
    let words = select(&mut files, "part-3", "part-6");
    assert!(words.contains("London") && words.contains("items"));
    files.press("paper-offer");
    files.write("Which items?");
    files.keys("enter");
    let notes = files.begun();
    assert_eq!((notes[0].from, notes[0].to), (3, 6));
    assert_eq!(notes[0].quote, "## London\n### Market\n\n*All* items");
    assert!(!notes[0].locate(text).lost);
}
