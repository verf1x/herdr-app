//! Files that are no texts, and texts that have a look, on a real folder.

use super::files::Files;
use super::*;
use gpui::{Bounds, Pixels, point, px};
use std::fs;
use std::io::Write;
use std::time::Instant;

/// Of the table.
const ROW: f32 = 28.;

const GOODS: &str = "name;price;what\nTea 10;1 200,5;\"hot\nand sweet\"\nTea 9;90;\nJam;(15);red\n";

impl Files {
    fn put(&mut self, path: &str, bytes: impl AsRef<[u8]>) {
        fs::write(format!("{}/{path}", self.root), bytes).unwrap();
    }

    fn bounds(&mut self, what: &'static str) -> Bounds<Pixels> {
        self.cx
            .debug_bounds(what)
            .unwrap_or_else(|| panic!("no {what}"))
    }

    fn click(&mut self, x: Pixels, y: Pixels) {
        self.cx.simulate_click(point(x, y), Modifiers::default());
        self.cx.run_until_parked();
    }

    /// Presses the cell in this place under the head, and gives its words.
    fn cell(&mut self, x: f32, place: usize) -> Option<String> {
        let table = self.bounds("grid");
        let y = table.top() + px((place as f32 + 0.5) * ROW);
        self.click(table.left() + px(x), y);
        self.sees("cell").then(|| {
            self.press("cell-copy");
            let words = self.cx.read_from_clipboard().unwrap().text().unwrap();
            self.press("cell-close");
            assert!(!self.sees("cell"));
            words
        })
    }

    fn head(&mut self, x: f32) {
        let head = self.bounds("grid-head");
        self.click(head.left() + px(x), head.center().y);
    }

    /// What a thread of its own makes comes when it is ready.
    pub(super) fn wait(&mut self, what: &'static str) {
        let till = Instant::now() + Duration::from_secs(20);
        while !self.sees(what) {
            assert!(Instant::now() < till, "no {what}");
            std::thread::sleep(Duration::from_millis(5));
            self.cx.run_until_parked();
        }
    }
}

#[gpui::test]
fn a_table_is_sorted_and_its_cells_are_opened(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.write_out("goods.csv", GOODS);
    files.link("goods.csv");
    let names = |files: &mut Files| [0, 1, 2].map(|n| files.cell(20., n).unwrap());
    assert_eq!(names(&mut files), ["Tea 10", "Tea 9", "Jam"]);
    files.head(20.);
    assert_eq!(names(&mut files), ["Jam", "Tea 9", "Tea 10"]);
    files.head(20.);
    assert_eq!(names(&mut files), ["Tea 10", "Tea 9", "Jam"]);
    files.head(20.);
    // By the numbers of the second column.
    files.head(120.);
    assert_eq!(names(&mut files), ["Jam", "Tea 9", "Tea 10"]);
    // The last column takes the rest of the panel; all lines of a cell are there.
    let far = f32::from(files.bounds("grid").size.width) - 20.;
    assert_eq!(files.cell(far, 2).unwrap(), "hot\nand sweet");
    assert_eq!(files.cell(far, 1), None);
    // The table goes along with its file, and stays sorted.
    files.write_out("goods.csv", "name;price\nTea;5\nHam;1\n");
    let names = [0, 1].map(|n| files.cell(20., n).unwrap());
    assert_eq!(names, ["Ham", "Tea"]);
}

#[gpui::test]
fn a_table_that_is_edited_shows_the_edit(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.write_out("goods.csv", "name,price\nTea,5\n");
    files.link("goods.csv");
    assert!(files.sees("grid"));
    files.press("paper-text");
    assert!(!files.sees("grid"));
    let text = files.bounds("paper-body");
    files.click(text.left() + px(120.), text.bottom() - px(20.));
    files.cx.simulate_input("Jam,7\n");
    files.press("paper-drawn");
    assert_eq!(files.cell(20., 1).as_deref(), Some("Jam"));
    assert!(files.sees("paper-save"));
}

#[gpui::test]
fn a_wide_table_goes_aside_with_its_head(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let row = |of: &str| (0..40).map(|n| format!("{of}{n}")).collect::<Vec<_>>();
    let rows: Vec<_> = (0..300).map(|n| row(&format!("r{n}c")).join(",")).collect();
    files.write_out(
        "wide.csv",
        &format!("{}\n{}\n", row("c").join(","), rows.join("\n")),
    );
    files.link("wide.csv");
    assert_eq!(files.cell(20., 0).as_deref(), Some("r0c0"));
    let table = files.bounds("grid");
    files.cx.simulate_event(gpui::ScrollEvent {
        position: table.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(-1_000.), px(0.))),
        ..Default::default()
    });
    files.cx.simulate_event(gpui::ScrollEvent {
        position: table.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-10. * ROW))),
        ..Default::default()
    });
    files.cx.run_until_parked();
    let there = files.cell(20., 0).unwrap();
    assert!(there.starts_with("r10c") && there != "r10c0", "{there}");
    // The press falls on the column that is seen there. Numbers in words go by size.
    files.head(20.);
    files.head(20.);
    let down = files.cell(20., 0).unwrap();
    assert_eq!(down, there.replace("r10c", "r299c"));
}

#[gpui::test]
fn a_database_has_its_tables_beside_each_other(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let base = rusqlite::Connection::open(format!("{}/shop.db", files.root)).unwrap();
    base.execute_batch(
        "create table goods (name text); insert into goods values ('tea');
         create table people (name text); insert into people values ('anna');",
    )
    .unwrap();
    files.moved();
    files.link("shop.db");
    assert_eq!(files.cell(20., 0).as_deref(), Some("tea"));
    files.press("sheet-1");
    assert_eq!(files.cell(20., 0).as_deref(), Some("anna"));
    // It is no text, and there is nothing to switch to.
    assert!(!files.sees("paper-text"));
}

/// Minimal Office Open XML packages with a real content type and relationship
/// for every part. The first entry is the package's main document.
fn office(parts: &[(&str, &str, &str)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    let mut add = |name: &str, body: &str| {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    };
    let mut types = String::from(
        "<Types xmlns='http://schemas.openxmlformats.org/package/2006/content-types'>\
         <Default Extension='rels' ContentType='application/vnd.openxmlformats-package.relationships+xml'/>",
    );
    let rels = "<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'>";
    let base = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let main = parts[0].0;
    add(
        "_rels/.rels",
        &format!(
            "{rels}<Relationship Id='rId1' Type='{base}/officeDocument' Target='{main}'/></Relationships>"
        ),
    );
    let mut sheets = rels.to_owned();
    for (n, &(name, kind, body)) in parts.iter().enumerate() {
        add(name, body);
        types.push_str(&format!(
            "<Override PartName='/{name}' ContentType='application/vnd.openxmlformats-officedocument.{kind}+xml'/>"
        ));
        if n > 0 {
            let target = name.strip_prefix("xl/").unwrap();
            sheets.push_str(&format!(
                "<Relationship Id='rId{n}' Type='{base}/worksheet' Target='{target}'/>"
            ));
        }
    }
    if parts.len() > 1 {
        sheets.push_str("</Relationships>");
        add("xl/_rels/workbook.xml.rels", &sheets);
    }
    types.push_str("</Types>");
    add("[Content_Types].xml", &types);
    zip.finish().unwrap().into_inner()
}

fn document(words: &str) -> Vec<u8> {
    let body = format!(
        "<w:document xmlns:w='http://schemas.openxmlformats.org/wordprocessingml/2006/main'>\
         <w:body><w:p><w:r><w:t>{words}</w:t></w:r></w:p>\
         <w:p><w:r><w:t>Last.</w:t></w:r></w:p></w:body></w:document>"
    );
    office(&[("word/document.xml", "wordprocessingml.document.main", &body)])
}

#[gpui::test]
fn an_xlsx_opens_both_sheets_and_copies_their_values(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let book = format!(
        "<workbook xmlns='{ns}' xmlns:r='http://schemas.openxmlformats.org/officeDocument/2006/relationships'>\
         <sheets><sheet name='Prices' sheetId='1' r:id='rId1'/>\
         <sheet name='Stock' sheetId='2' r:id='rId2'/></sheets></workbook>"
    );
    let sheet = |value: &str| {
        format!(
            "<worksheet xmlns='{ns}'><sheetData>\
             <row r='1'><c r='A1' t='inlineStr'><is><t>Чай</t></is></c></row>\
             <row r='2'><c r='A2'><v>{value}</v></c></row>\
             </sheetData></worksheet>"
        )
    };
    let kind = "spreadsheetml.worksheet";
    let bytes = office(&[
        ("xl/workbook.xml", "spreadsheetml.sheet.main", &book),
        (
            "xl/worksheets/sheet1.xml",
            kind,
            &sheet("0.30000000000000004"),
        ),
        ("xl/worksheets/sheet2.xml", kind, &sheet("18")),
    ]);
    files.put("shop.xlsx", &bytes);
    files.moved();
    files.link("shop.xlsx");
    assert_eq!(files.cell(20., 0).as_deref(), Some("0.3"));
    files.press("sheet-1");
    assert_eq!(files.cell(20., 0).as_deref(), Some("18"));
    assert!(!files.sees("paper-text"));
    assert_eq!(fs::read(format!("{}/shop.xlsx", files.root)).unwrap(), bytes);
}

#[gpui::test]
fn dragging_below_a_document_never_copies_the_chat_beside_it(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let chat = (0..35)
        .map(|id| format!("Order number {id}.\n\n"))
        .collect::<String>();
    files.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![super::back::text("orders", &chat)],
        head: Box::default(),
    })]);
    files.put("plan.docx", document("First part"));
    files.moved();
    files.link("plan.docx");
    files.frame(150);
    let first = files.bounds("part-1");
    let last = files.bounds("part-3");
    // Start on a letter, then in the left margin two pixels before it.
    for offset in [39., 34.] {
        let from = first.origin + point(px(offset), px(15.));
        let end = last.origin + point(px(176.), px(152.));
        let left = gpui::MouseButton::Left;
        let none = Modifiers::default();
        files.cx.simulate_mouse_down(from, left, none);
        files
            .cx
            .simulate_mouse_move(from + point(px(68.), px(1.)), left, none);
        files.cx.simulate_mouse_move(end, left, none);
        files.cx.simulate_mouse_up(end, left, none);
        files.frame(16);
        let selected = files.cx.update(gpui_base::TextSelection::selected_text);
        assert!(
            selected.contains("part") && selected.contains("Last.") && !selected.contains("Order"),
            "{first:?} {last:?} {selected:?}"
        );
        files.keys("cmd-c");
        let copied = files
            .cx
            .update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
        assert_eq!(copied.as_deref(), Some("First part\n\nLast."));
    }
}

#[gpui::test]
fn a_text_key_stays_editable_and_a_layered_picture_uses_the_system_preview(
    cx: &mut TestAppContext,
) {
    let mut files = Files::open(cx);
    files.write_out("palette.key", "tea = yellow");
    files.link("palette.key");
    assert!(files.sees("paper-body") && !files.sees("paper-picture"));

    // A flat RGB PSD. No resources, layers or compression.
    let mut psd = b"8BPS".to_vec();
    psd.extend(1u16.to_be_bytes());
    psd.extend([0; 6]);
    psd.extend(3u16.to_be_bytes());
    psd.extend(54u32.to_be_bytes());
    psd.extend(104u32.to_be_bytes());
    psd.extend(8u16.to_be_bytes());
    psd.extend(3u16.to_be_bytes());
    psd.extend([0; 14]);
    for value in [242, 178, 11] {
        psd.extend([value; 104 * 54]);
    }
    files.put("shop.psd", psd);
    files.moved();
    files.link("shop.psd");
    if cfg!(target_os = "macos") {
        assert!(files.sees("paper-picture"));
        files.press("picture-plus");
        assert!(files.sees("picture: 125%"));
    } else {
        assert!(files.sees("why") && files.sees("paper-open"));
    }
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn an_old_document_on_another_system_still_has_the_open_button(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    for name in [
        "report.doc",
        "report.rtf",
        "report.odt",
        "shop.key",
        "shop.pages",
        "shop.numbers",
        "shop.psd",
        "shop.ppt",
    ] {
        files.put(name, b"Shop\0file");
        files.moved();
        files.link(name);
        let at = files.bounds("paper-open").center();
        files.cx.simulate_mouse_move(at, None, Modifiers::default());
        files.frame(16);
        assert!(files.sees("why") && files.sees("paper-open"));
    }
}

#[gpui::test]
fn a_document_offers_two_hundred_more_blocks_and_then_its_tail(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let text = (1..=417)
        .map(|i| format!("Order {i}.\n\n"))
        .collect::<String>();
    let book = serde_json::json!({"cells":[{"cell_type":"markdown","source":text}]});
    files.write_out("plan.ipynb", &book.to_string());
    files.link("plan.ipynb");
    assert!(files.sees("part-1") && !files.sees("part-399"));
    for (last, next) in [("part-399", "part-401"), ("part-799", "part-801")] {
        files.wheel_over("paper-body", -100_000.);
        assert!(
            files.sees(last) && !files.sees(next) && files.sees("page-more"),
            "{last}"
        );
        files.press("page-more");
        files.frame(16);
        assert!(files.sees(last), "the paragraph just read stays put");
    }
    files.wheel_over("paper-body", -100_000.);
    assert!(files.sees("part-833") && !files.sees("page-more"));
}

#[gpui::test]
fn a_document_is_a_page_that_is_only_read(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.put("plan.docx", document("The plan"));
    files.moved();
    files.link("plan.docx");
    assert!(files.sees("part-1") && files.sees("part-3"));
    assert!(!files.sees("paper-text") && !files.sees("paper-comment"));
    let line = files.bounds("part-1");
    files
        .cx
        .simulate_mouse_move(line.center(), None, Modifiers::default());
    files.cx.run_until_parked();
    assert!(!files.sees("plus-1"));
    // A broken one says why, and the next good one takes its place.
    files.put("plan.docx", "no document");
    files.moved();
    assert!(files.sees("why") && files.sees("paper-open") && !files.sees("part-1"));
    files.put("plan.docx", document(""));
    files.moved();
    assert!(files.sees("part-1") && !files.sees("why"));
}

#[gpui::test]
fn a_pdf_is_drawn_page_by_page_near_the_screen(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let mut files = Files::open(cx);
    files.put("a.pdf", paper(60));
    files.moved();
    files.link("a.pdf");
    files.wait("page-0");
    files.wait("page-1");
    // Taller than wide, with room on both sides.
    let page = files.bounds("page-0");
    let ratio = page.size.height / page.size.width;
    assert!((ratio - 1.5).abs() < 0.02, "{ratio}");
    assert!(!files.sees("page-30-waits"));
    let pages = files.bounds("leaves");
    files.cx.simulate_event(gpui::ScrollEvent {
        position: pages.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), -(page.size.height + px(12.)) * 30.)),
        ..Default::default()
    });
    files.wait("page-30");
    assert!(!files.sees("page-0"));
    // Another version of the file: its pages take the place of the old ones.
    files.put("a.pdf", paper(31));
    files.moved();
    files.wait("page-30");
    files.put("a.pdf", "no");
    files.moved();
    files.wait("why");
}

/// So many pages of 200 by 300 points.
fn paper(pages: usize) -> Vec<u8> {
    let kids: String = (0..pages).map(|n| format!("{} 0 R ", n + 3)).collect();
    let page = "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 300]>>".to_owned();
    let mut parts = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
        format!("<</Type/Pages/Count {pages}/Kids[{kids}]>>"),
    ];
    parts.extend(vec![page; pages]);
    let (mut out, mut at) = (String::from("%PDF-1.4\n"), String::new());
    for (n, part) in parts.iter().enumerate() {
        at += &format!("{:010} 00000 n \n", out.len());
        out += &format!("{} 0 obj{part}endobj\n", n + 1);
    }
    let (from, count) = (out.len(), parts.len() + 1);
    out += &format!(
        "xref\n0 {count}\n0000000000 65535 f \n{at}trailer<</Size {count}/Root 1 0 R>>\n\
         startxref\n{from}\n%%EOF"
    );
    out.into_bytes()
}

#[gpui::test]
fn a_font_shows_itself_and_a_broken_sound_says_so(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    let font = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/fonts/GeistMono-Variable.ttf"
    );
    files.put("a.ttf", fs::read(font).unwrap());
    files.put("a.wav", "no sound");
    files.moved();
    files.link("a.ttf");
    assert!(files.sees("paper-picture"));
    files.press("paper-back");
    files.link("a.wav");
    files.adapter(true);
    assert_eq!(files.control("Play")["aria"]["role"], "Button");
    files.press("play");
    // It says so when its player has given up, or at once when there is none.
    let till = Instant::now() + Duration::from_secs(20);
    while !files.sees("play-fails") {
        assert!(Instant::now() < till);
        std::thread::sleep(Duration::from_millis(20));
        files
            .cx
            .executor()
            .advance_clock(Duration::from_millis(500));
        files.cx.run_until_parked();
    }
    assert!(files.sees("play"));
    files.write_out("a.wav", "a different recording");
    files.pass(500);
    assert!(files.sees("play") && !files.sees("play-fails"));
}

#[gpui::test]
fn a_diagram_is_drawn_and_its_text_is_a_switch_away(cx: &mut TestAppContext) {
    let mut files = Files::open(cx);
    files.write_out("way.mmd", "flowchart LR\n A[Tea] --> B{Hot?}\n");
    files.link("way.mmd");
    files.wait("diagram");
    assert!(!files.sees("paper-save") && files.sees("paper-drawn"));
    files.press("paper-text");
    assert!(!files.sees("diagram"));
    files.press("paper-drawn");
    assert!(files.sees("diagram"));
    // What is not one stands there as it is written.
    files.write_out("way.mmd", "no diagram\n");
    files.cx.run_until_parked();
    assert!(!files.sees("diagram") && files.sees("paper-body"));
    // Beside other words it is drawn in its place.
    let page = "# Way\n\n```mermaid\nflowchart LR\n A --> B\n```\n\nThe end.\n";
    files.write_out("way.md", page);
    files.link("way.md");
    files.wait("diagram");
}

#[gpui::test]
fn an_enlarged_page_returns_to_the_same_place_in_the_pdf(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let mut files = Files::open(cx);
    files.put("order.pdf", paper(12));
    files.link("order.pdf");
    files.wait("page-0");
    files.frame(250);
    let stride = files.bounds("page-0").size.height + px(12.);
    let at = files.bounds("leaves").center();
    files.cx.simulate_event(gpui::ScrollEvent {
        position: at,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), -(stride * 4.))),
        ..Default::default()
    });
    files.wait("page-4");
    let before = files.bounds("page-4");
    files.press("page-4");
    files.wait("pdf-page");
    let fit = files.bounds("pdf-page");
    assert!(files.sees("single-4") && !files.sees("leaves"));
    files.press("picture-actual");
    let actual = files.bounds("pdf-page");
    assert!(actual.size.width >= px(1000.) && fit.size.width < actual.size.width);
    let b = gpui::MouseButton::Left;
    let start = actual.center();
    let diff = point(px(-40.), px(10.));
    files.cx.simulate_mouse_down(start, b, Modifiers::default());
    files
        .cx
        .simulate_mouse_move(start + diff, b, Modifiers::default());
    files
        .cx
        .simulate_mouse_up(start + diff, b, Modifiers::default());
    files.cx.run_until_parked();
    assert_eq!(files.bounds("pdf-page").origin, actual.origin + diff);
    files.press("picture-fit");
    assert_eq!(files.bounds("pdf-page"), fit);
    files.press("page-prev");
    files.wait("pdf-page");
    assert!(files.sees("single-3"));
    files.keys("right");
    files.wait("pdf-page");
    assert!(files.sees("single-4"));
    files.press("page-next");
    files.wait("pdf-page");
    assert!(files.sees("single-5"));
    files.keys("left");
    assert!(files.sees("single-4"));
    files.press("page-all");
    files.wait("page-4");
    assert_eq!(files.bounds("page-4"), before);
    files.press("page-4");
    files.press("paper-back");
    assert!(files.sees("leaves") && files.sees("paper-body"));
    files.wait("page-4");
    files.press("page-4");
    files.keys("escape");
    assert!(files.sees("leaves"));
    files.wait("page-4");
    files.press("page-4");
    files.keys("cmd-w");
    assert!(files.sees("leaves"));
    // A repeat should not close the document under the page.
    files.keys("cmd-w");
    assert!(files.sees("leaves"));
    files.frame(300);
    files.keys("cmd-w");
    assert!(files.sees("leaf-0"));
}

#[gpui::test]
fn a_pdf_page_goes_to_the_clipboard_or_a_numbered_png(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let mut files = Files::open(cx);
    let folder = std::path::PathBuf::from(&files.root).join("Downloads");
    fs::create_dir(&folder).unwrap();
    let mut doc = paper(3);
    // Keep xref offsets unchanged, but make the last page landscape.
    let at = doc.windows(7).rposition(|w| w == b"200 300").unwrap();
    doc[at..at + 7].copy_from_slice(b"300 200");
    files.put("order.v2.pdf", doc);
    files.link("order.v2.pdf");
    files.wait("page-0");
    files.frame(250);
    files.press("page-0");
    assert!(files.sees("page-next") && !files.sees("page-prev"));
    files.keys("left");
    assert!(files.sees("single-0"));
    files.press("page-next");
    files.wait("pdf-page");
    files.keys("cmd-c");
    let image = files
        .cx
        .read_from_clipboard()
        .expect("page on the clipboard");
    let [gpui::ClipboardEntry::Image(img)] = image.entries() else {
        panic!("expected a picture")
    };
    let png = image::load_from_memory(&img.bytes).unwrap();
    assert!(png.width() >= 1000, "{} by {}", png.width(), png.height());
    assert_eq!(png.height(), png.width() * 3 / 2);
    files.press_right("pdf-page");
    assert!(files.sees("asset-image") && !files.sees("asset-file") && !files.sees("asset-path"));
    files.press("asset-download");
    let target = folder.join("order.v2-2.png");
    assert_eq!(fs::read(&target).unwrap(), img.bytes);
    files.press_right("pdf-page");
    files.press("asset-download");
    assert_eq!(
        fs::read(folder.join("order.v2-2 (1).png")).unwrap(),
        img.bytes
    );
    files.press_right("pdf-page");
    files.press("asset-save");
    assert!(files.cx.did_prompt_for_new_path());
    files.press("page-next");
    files.wait("pdf-page");
    assert!(!files.sees("page-next") && files.sees("single-2"));
    files.keys("right");
    assert!(files.sees("single-2"));
    files.keys("cmd-c");
    let other = files.cx.read_from_clipboard().unwrap();
    let [gpui::ClipboardEntry::Image(last)] = other.entries() else {
        panic!("expected the last page")
    };
    let last = image::load_from_memory(&last.bytes).unwrap();
    assert!(last.width() > last.height());
    let chosen = folder.join("shop.png");
    files
        .cx
        .simulate_new_path_selection(|_| Some(chosen.clone()));
    files.cx.run_until_parked();
    assert_eq!(fs::read(chosen).unwrap(), img.bytes);
    files.put("order.v2.pdf", paper(1));
    files.moved();
    files.wait("page-0");
    assert!(files.sees("leaves") && !files.sees("single-2"));
}

#[gpui::test]
fn a_pdf_thumbnail_can_be_saved_without_leaving_the_list(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let mut files = Files::open(cx);
    files.put("shop.pdf", paper(2));
    files.link("shop.pdf");
    files.wait("page-0");
    files.frame(200);
    let at = files.bounds("page-0").center();
    files.cx.simulate_mouse_move(at, None, Modifiers::default());
    files.cx.run_until_parked();
    files.press("page-copy-0");
    assert!(files.sees("leaves") && !files.sees("single-0"));
    let board = files.cx.read_from_clipboard().unwrap();
    assert!(matches!(board.entries(), [gpui::ClipboardEntry::Image(_)]));
    files.press_right("page-0");
    files.press("asset-save");
    let target = std::path::Path::new(&files.root).join("sheet.png");
    files
        .cx
        .simulate_new_path_selection(|_| Some(target.clone()));
    files.cx.run_until_parked();
    assert!(files.sees("leaves") && image::open(target).is_ok());
}

#[gpui::test]
fn pages_are_bounded_and_an_empty_or_damaged_pdf_can_be_replaced(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let mut files = Files::open(cx);
    files.put("shop.pdf", paper(0));
    files.link("shop.pdf");
    files.wait("why");
    assert!(files.sees("paper-open") && !files.sees("leaves"));
    files.put("shop.pdf", paper(3001));
    files.moved();
    files.wait("page-0");
    assert!(files.sees("pdf-count: 3000") && !files.sees("pdf-count: 3001"));
    files.press("page-0");
    assert!(files.sees("single-0"));
    files.put("shop.pdf", "broken");
    files.moved();
    files.wait("why");
    assert!(!files.sees("single-0"));
    files.press("paper-back");
    assert!(files.sees("leaf-0"));
}
