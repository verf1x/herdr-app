//! Files that are tables: texts, workbooks, databases and what is in an archive.

use crate::disk::decode;
use crate::{Why, tools};
use calamine::{Data, Reader as _};
use encoding_rs::WINDOWS_1251;
use rusqlite::Connection;
use rusqlite::types::ValueRef;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

/// Rows that go to the window with the one that names the columns, letters in a
/// cell and columns.
const ROWS: usize = 5_000;
const CELL: usize = 2_000;
const COLUMNS: usize = 200;
/// Letters of a whole table; the rows after them are only counted.
const LETTERS: usize = 64 << 20;
/// Sheets of a book, tables of a database, and rows of each of those.
const TABLES: u32 = 40;
const BASE_ROWS: usize = 500;
/// By so much of a file it is told what stands between its cells.
const START: usize = 64 << 10;
/// A question to a database that takes longer is given up.
const PATIENCE: Duration = Duration::from_secs(10);

/// All cells one after another in one text: a table of a million letters is
/// three pieces of memory, not a hundred thousand.
#[derive(Debug, Default)]
pub struct Table {
    pub name: String,
    /// The rows of the file, the names of the columns included. None: too many to count.
    pub total: Option<usize>,
    text: String,
    /// Where each cell ends in the text.
    ends: Vec<u32>,
    /// Where the cells of each row end among them.
    rows: Vec<u32>,
}

impl Table {
    pub fn rows(&self) -> usize {
        self.rows.len()
    }

    fn cells(&self, row: usize) -> std::ops::Range<usize> {
        let from = row.checked_sub(1).map_or(0, |r| self.rows[r]);
        from as usize..self.rows[row] as usize
    }

    /// How many cells a row has.
    pub fn width(&self, row: usize) -> usize {
        self.cells(row).len()
    }

    /// Nothing where the row is shorter.
    pub fn cell(&self, row: usize, column: usize) -> &str {
        let at = self.cells(row).nth(column);
        at.map_or("", |at| {
            let from = at.checked_sub(1).map_or(0, |a| self.ends[a]);
            &self.text[from as usize..self.ends[at] as usize]
        })
    }

    fn is_full(&self, most: usize) -> bool {
        self.rows() >= most || self.text.len() > LETTERS
    }

    pub fn push<S: AsRef<str>>(&mut self, cells: impl IntoIterator<Item = S>) {
        for cell in cells.into_iter().take(COLUMNS) {
            let cell = cell.as_ref();
            match cell.char_indices().nth(CELL) {
                Some((end, _)) => {
                    self.text += &cell[..end];
                    self.text.push('…');
                }
                None => self.text += cell,
            }
            self.ends.push(self.text.len() as u32);
        }
        self.rows.push(self.ends.len() as u32);
    }
}

// Texts

mod tabs;

fn letters(cell: &[u8]) -> std::borrow::Cow<'_, str> {
    match std::str::from_utf8(cell) {
        Ok(cell) => cell.into(),
        // Old Windows programs write so.
        Err(_) => WINDOWS_1251.decode_without_bom_handling(cell).0,
    }
}

/// The sign that cuts the first lines into the same number of parts, the more
/// the better.
fn between(start: &str) -> u8 {
    let count = |sign: u8| {
        let mut read = csv::ReaderBuilder::new();
        let read = read.delimiter(sign).has_headers(false).flexible(true);
        let mut read = read.from_reader(start.as_bytes());
        let widths: Vec<_> = read.records().take(20).flatten().map(|r| r.len()).collect();
        let first = widths.first().copied().unwrap_or(1);
        let same = widths.iter().filter(|w| **w == first).count();
        if first < 2 { 0 } else { first * same }
    };
    let signs = b",;\t|".iter().copied();
    signs
        .max_by_key(|sign| (count(*sign), *sign == b','))
        .unwrap_or(b',')
}

fn cut(input: impl BufRead, start: &str, tabs: bool) -> Table {
    let sign = if tabs { b'\t' } else { between(start) };
    if sign == b'\t' {
        return tabs::read(input);
    }
    let mut read = csv::ReaderBuilder::new();
    let read = read.delimiter(sign).has_headers(false).flexible(true);
    let mut read = read.from_reader(input);
    let (mut table, mut total) = (Table::default(), 0);
    let mut row = csv::ByteRecord::new();
    while let Ok(true) = read.read_byte_record(&mut row) {
        total += 1;
        if table.is_full(ROWS) {
            continue;
        }
        table.push(row.iter().map(letters));
    }
    table.total = Some(total);
    table
}

pub fn words(text: &str, tabs: bool) -> Table {
    let text = text.trim_start_matches('\u{feff}');
    let start = &text[..text.floor_char_boundary(START)];
    cut(text.as_bytes(), start, tabs)
}

/// Read through once: a file of a gigabyte takes no more memory than its first rows.
pub fn text(path: &Path, tabs: bool) -> Result<Table, Why> {
    let mut file = File::open(path)?;
    let mut start = vec![];
    file.by_ref().take(START as u64).read_to_end(&mut start)?;
    let mark = start.starts_with(b"\xef\xbb\xbf") as usize * 3;
    if start.starts_with(b"\xff\xfe") || start.starts_with(b"\xfe\xff") {
        file.read_to_end(&mut start)?;
        let (all, _) = decode(&start).ok_or(Why::NotSuch)?;
        return Ok(words(&all, tabs));
    }
    // A letter may be cut in two at its end.
    let whole = start.iter().rposition(|b| *b == b'\n');
    let whole = whole.map_or(start.len(), |end| end + 1).max(mark);
    let (words, _) = decode(&start[mark..whole]).ok_or(Why::NotSuch)?;
    file.seek(SeekFrom::Start(mark as u64))?;
    Ok(cut(BufReader::with_capacity(256 << 10, file), &words, tabs))
}

// Workbooks

pub fn book(path: &Path) -> Result<Vec<Table>, Why> {
    File::open(path)?;
    let mut book = calamine::open_workbook_auto(path).map_err(|_| Why::Locked)?;
    let mut tables = vec![];
    for name in book.sheet_names().into_iter().take(TABLES as usize) {
        let Ok(range) = book.worksheet_range(&name) else {
            continue;
        };
        let mut table = Table {
            name,
            total: Some(range.height()),
            ..Table::default()
        };
        for row in range.rows() {
            if table.is_full(ROWS) {
                break;
            }
            table.push(row.iter().map(told));
        }
        tables.push(table);
    }
    match tables.is_empty() {
        true => Err(Why::Empty),
        false => Ok(tables),
    }
}

fn told(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::DateTime(date) if date.is_datetime() => {
            let (year, month, day, hour, minute, ..) = date.to_ymd_hms_milli();
            let day = format!("{year}-{month:02}-{day:02}");
            match hour + minute {
                0 => day,
                _ => format!("{day} {hour:02}:{minute:02}"),
            }
        }
        // 0.1 + 0.2 is not what anyone wants to read.
        Data::Float(number) => {
            let long = format!("{number:.10}");
            long.trim_end_matches('0').trim_end_matches('.').to_owned()
        }
        cell => cell.to_string(),
    }
}

// Archives

/// The names of the columns are the window's: they are said in its language.
fn list() -> Table {
    let mut table = Table::default();
    table.push(["name", "size"]);
    table
}

pub fn zip(path: &Path) -> Result<Table, Why> {
    let mut zip = zip::ZipArchive::new(File::open(path)?).map_err(|_| Why::Damaged)?;
    let mut table = list();
    // The column header is supplied here, outside the archive's limit.
    for n in 0..zip.len().min(ROWS) {
        let Ok(file) = zip.by_index_raw(n) else {
            continue;
        };
        let size = match file.is_dir() {
            true => String::new(),
            false => file.size().to_string(),
        };
        let name = String::from_utf8_lossy(file.name_raw()).into_owned();
        table.push([name, size]);
    }
    table.total = Some(zip.len() + 1);
    Ok(table)
}

/// By the program of the system: it knows how each of them is packed.
pub fn tar(path: &Path) -> Result<Table, Why> {
    File::open(path)?;
    let mut table = list();
    let mut total = 1;
    let told = tools::lines("tar", &["-tf".as_ref(), path.as_ref()], |name| {
        total += 1;
        if !table.is_full(ROWS + 1) {
            table.push([name, ""]);
        }
    });
    // The tar of Linux takes a short file that is none for an empty archive.
    if told.is_err() || total == 1 {
        if let Some((name, size)) = alone(path) {
            (table, total) = (list(), 2);
            table.push([name, size]);
        } else {
            told?;
        }
    }
    table.total = Some(total);
    Ok(table)
}

/// Single compressed files carry no member list. Only gzip gives us the
/// original size in a fixed position, so leave the other size cells blank.
fn alone(path: &Path) -> Option<(String, String)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let stem = Path::new(path.file_stem()?);
    if stem
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("tar"))
    {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let mut mark = [0; 10];
    file.read_exact(&mut mark).ok()?;
    let size = match ext.as_str() {
        "gz" if mark.starts_with(&[0x1f, 0x8b]) => {
            let mut size = [0; 4];
            file.seek(SeekFrom::End(-4)).ok()?;
            file.read_exact(&mut size).ok()?;
            u32::from_le_bytes(size).to_string()
        }
        "bz2" if matches!(&mark[..4], [b'B', b'Z', b'h', b'1'..=b'9']) => {
            // A data block or the end marker of an empty stream.
            if &mark[4..] != b"1AY&SY" && &mark[4..] != b"\x17rE8P\x90" {
                return None;
            }
            String::new()
        }
        "xz" if mark.starts_with(b"\xfd7zXZ\0") => {
            // XZ permits any number of zero-filled four-byte padding blocks.
            let mut end = file.seek(SeekFrom::End(0)).ok()?;
            if end % 4 != 0 {
                return None;
            }
            let mut buf = [0; 4096];
            loop {
                if end < 32 {
                    return None;
                }
                let n = end.min(buf.len() as u64) as usize;
                end -= n as u64;
                file.seek(SeekFrom::Start(end)).ok()?;
                file.read_exact(&mut buf[..n]).ok()?;
                if let Some(last) = buf[..n].rchunks_exact(4).find(|b| *b != [0; 4]) {
                    if !last.ends_with(b"YZ") {
                        return None;
                    }
                    break;
                }
            }
            String::new()
        }
        _ => return None,
    };
    Some((stem.to_string_lossy().into_owned(), size))
}

// Databases

mod database;
pub use database::base;

fn tables(base: &Connection) -> rusqlite::Result<Vec<Table>> {
    let mut names = base.prepare(
        "select name from sqlite_master where type in ('table', 'view') \
         and name not like 'sqlite\\_%' escape '\\' order by name limit ?",
    )?;
    let names = names.query_map([TABLES], |row| row.get::<_, String>(0))?;
    let names: Vec<_> = names.collect::<Result<_, _>>()?;
    let mut out = vec![];
    for name in names {
        let id = name.replace('"', "\"\"");
        let mut table = Table {
            name,
            ..Table::default()
        };
        // A view of what is not there any more has no rows to show.
        if let Ok(mut all) = base.prepare(&format!("select * from \"{id}\" limit {BASE_ROWS}")) {
            table.push(all.column_names());
            let columns = all.column_count().min(COLUMNS);
            let mut rows = all.query([])?;
            while let Ok(Some(row)) = rows.next() {
                table.push((0..columns).map(|c| row.get_ref(c).map(value).unwrap_or_default()));
            }
        }
        let count = format!("select count(*) from \"{id}\"");
        let count = base.query_row(&count, [], |row| row.get::<_, i64>(0));
        table.total = count.ok().map(|n| n as usize + 1);
        out.push(table);
    }
    Ok(out)
}

fn value(value: ValueRef) -> String {
    match value {
        ValueRef::Null => String::new(),
        ValueRef::Integer(n) => n.to_string(),
        ValueRef::Real(n) => n.to_string(),
        ValueRef::Text(text) => String::from_utf8_lossy(text).into_owned(),
        // The beginning of it says what it is.
        ValueRef::Blob(bytes) => {
            let some = bytes.iter().take(16).map(|b| format!("{b:02x}"));
            let more = if bytes.len() > 16 { "…" } else { "" };
            format!("x'{}{more}' ({})", some.collect::<String>(), bytes.len())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;
    use std::path::PathBuf;
    use tempfile::{TempDir, tempdir};
    use zip::write::SimpleFileOptions;

    fn put(root: &TempDir, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = root.path().join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    fn rows(table: &Table) -> Vec<Vec<&str>> {
        let row = |r| (0..table.width(r)).map(|c| table.cell(r, c)).collect();
        (0..table.rows()).map(row).collect()
    }

    #[test]
    fn tables_are_cut_by_the_sign_they_are_written_with() {
        let root = tempdir().unwrap();
        let is = |name: &str, bytes: &[u8], expected: &[&[&str]]| {
            let path = put(&root, name, bytes);
            let table = text(&path, name.ends_with(".tsv")).unwrap();
            assert_eq!(rows(&table), expected, "{name}");
            assert_eq!(table.total, Some(expected.len()));
        };
        is(
            "a.csv",
            "имя,цена\n\"Чай, чёрный\",\"1,5\"\n".as_bytes(),
            &[&["имя", "цена"], &["Чай, чёрный", "1,5"]],
        );
        is(
            "b.csv",
            "\u{feff}имя;цена\nЧай;1,5\nСок;2,5\n".as_bytes(),
            &[&["имя", "цена"], &["Чай", "1,5"], &["Сок", "2,5"]],
        );
        is(
            "c.tsv",
            "a\tb\n5\" гвоздь\t2\n".as_bytes(),
            &[&["a", "b"], &["5\" гвоздь", "2"]],
        );
        let old = WINDOWS_1251.encode("имя;цена\nЧай;2\n").0.into_owned();
        is("d.csv", &old, &[&["имя", "цена"], &["Чай", "2"]]);
        is(
            "e.csv",
            b"\xff\xfea\0,\0b\0\n\x001\0,\x002\0",
            &[&["a", "b"], &["1", "2"]],
        );
        is("f.csv", b"", &[]);
        // A row may be shorter than the others.
        is("g.csv", b"a,b\n1\n", &[&["a", "b"], &["1"]]);
        let table = words("a,b\n1\n", false);
        assert_eq!(table.cell(1, 1), "");
        assert_eq!(
            text(&put(&root, "h.csv", b"\0\x01\x02"), false).err(),
            Some(Why::NotSuch)
        );
        assert_eq!(
            text(&root.path().join("no.csv"), false).err(),
            Some(Why::Gone)
        );
    }

    #[test]
    fn unmatched_quotes_cannot_swallow_the_next_rows_of_a_tsv() {
        let home = tempdir().unwrap();
        let data = "name\tnote\r\nshop\t\"одна\r\nsite\t5\" есть\r\n";
        let path = put(&home, "shop.tsv", WINDOWS_1251.encode(data).0.as_ref());
        assert_eq!(
            rows(&text(&path, true).unwrap()),
            [["name", "note"], ["shop", "\"одна"], ["site", "5\" есть"],]
        );
        let data = "name\tnote\n\"a\tb\"\t\"two\nlines\"\nshop\t\"unpaired\nsite\t\"also \"\"quoted\"\"\"\n";
        assert_eq!(
            rows(&words(data, true)),
            [
                ["name", "note"],
                ["a\tb", "two\nlines"],
                ["shop", "\"unpaired"],
                ["site", "also \"quoted\""],
            ]
        );
        let data = format!(
            "a\tb\n{}\"hello\tand\nworld\"\tabc\n",
            "1\t2\n".repeat(START / 4)
        );
        assert_eq!(words(&data, true).total, Some(START / 4 + 2));
    }

    #[test]
    fn tabs_keep_empty_columns_line_breaks_and_whole_letters() {
        let data = format!(
            "\n\t\"hi\"\t\r\n\t\t\r\n\"hello\r\nмир\"\t\"a\"\"b\"\t{}",
            "я".repeat(CELL + 1)
        );
        let table = words(&data, true);
        assert_eq!(table.total, Some(3));
        assert_eq!(rows(&table)[0], ["", "hi", ""]);
        assert_eq!(rows(&table)[1], ["", "", ""]);
        assert_eq!(
            rows(&table)[2],
            ["hello\r\nмир", "a\"b", &format!("{}…", "я".repeat(CELL))]
        );
        let table = words(&"one\t".repeat(COLUMNS + 80), true);
        assert_eq!(rows(&table)[0].len(), COLUMNS);
    }

    #[test]
    fn a_closed_wal_database_needs_no_files_beside_it() {
        let home = tempdir().unwrap();
        let path = home.path().join("shop #%?.db");
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("pragma journal_mode = wal; create table orders(id int); insert into orders values(42);").unwrap();
        drop(writer);
        let before = std::fs::read(&path).unwrap();
        assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 1);
        assert_eq!(base(&path).unwrap()[0].cell(1, 0), "42");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 1);
    }

    #[test]
    fn the_copied_journal_with_the_latest_rows_needs_no_shared_index() {
        let home = tempdir().unwrap();
        let writer = Connection::open(home.path().join("old.db")).unwrap();
        writer.execute_batch("pragma journal_mode = wal; create table carts(id int); insert into carts values(51);").unwrap();
        let path = home.path().join("shop.db");
        let wal = home.path().join("shop.db-wal");
        fs::copy(home.path().join("old.db"), &path).unwrap();
        fs::copy(home.path().join("old.db-wal"), &wal).unwrap();
        drop(writer);
        let before = fs::read(&wal).unwrap();
        assert_eq!(base(&path).unwrap()[0].cell(1, 0), "51");
        assert_eq!(fs::read(&wal).unwrap(), before);
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 3);
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(65 << 20)
            .unwrap();
        assert_eq!(base(&path).err(), Some(Why::TooLarge));
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 3);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_non_utf8_database_name_is_never_replaced_by_another() {
        use std::os::unix::ffi::OsStrExt;
        let home = tempdir().unwrap();
        let path = home
            .path()
            .join(std::ffi::OsStr::from_bytes(b"shop\xff.db"));
        for (path, number) in [(&path, 1), (&home.path().join("shop�.db"), 2)] {
            Connection::open(path)
                .unwrap()
                .execute_batch(&format!(
                    "create table carts(id int); insert into carts values({number});"
                ))
                .unwrap();
        }
        assert_eq!(base(&path).unwrap()[0].cell(1, 0), "1");
    }

    #[test]
    fn an_archive_keeps_five_thousand_names_in_addition_to_its_header() {
        let home = tempdir().unwrap();
        let path = home.path().join("shop.zip");
        let mut zipfile = zip::ZipWriter::new(File::create(&path).unwrap());
        for i in 1..=ROWS + 2 {
            zipfile
                .add_directory(format!("file{i}/"), SimpleFileOptions::default())
                .unwrap();
        }
        zipfile.finish().unwrap();
        let table = zip(&path).unwrap();
        assert_eq!((table.total, table.rows()), (Some(ROWS + 3), ROWS + 1));
        assert_eq!(table.cell(ROWS, 0), "file5000/");
    }

    #[test]
    fn archive_rows_for_tar_also_exclude_the_heading() {
        let home = tempdir().unwrap();
        let path = home.path().join("shop.tar");
        put(&home, "x", "tea");
        let archive = std::process::Command::new("tar")
            .arg("-cf")
            .arg(&path)
            .arg("-C")
            .arg(home.path())
            .args(std::iter::repeat_n("x", ROWS + 2))
            .status()
            .unwrap();
        assert!(archive.success());
        let table = tar(&path).unwrap();
        assert_eq!((table.total, table.rows()), (Some(ROWS + 3), ROWS + 1));
        assert_eq!(table.cell(ROWS, 0), "x");
    }

    #[test]
    fn sqlite_tables_and_views_stop_at_the_fortieth_tab() {
        let home = tempdir().unwrap();
        let path = home.path().join("shop.sqlite");
        let database = Connection::open(&path).unwrap();
        let ddl = (1..=42)
            .map(|id| format!("create view v{id:02} as select {id} n;"))
            .collect::<String>();
        database.execute_batch(&ddl).unwrap();
        let sheets = base(&path).unwrap();
        assert_eq!(sheets.len(), 40);
        assert_eq!(sheets[39].name, "v40");
        assert_eq!(sheets[39].cell(1, 0), "40");
    }

    #[test]
    fn a_long_table_is_shown_by_its_beginning_and_counted_to_its_end() {
        let root = tempdir().unwrap();
        // Longer than what is read of it at first, with a letter on that edge.
        let path = put(&root, "a.csv", "я,b\n".repeat(ROWS + 20_000));
        let table = text(&path, false).unwrap();
        assert_eq!((table.rows(), table.total), (ROWS, Some(ROWS + 20_000)));
        assert_eq!(table.cell(ROWS - 1, 0), "я");
        let table = words(&"я".repeat(CELL + 1), false);
        assert_eq!(table.cell(0, 0), format!("{}…", "я".repeat(CELL)));
    }

    #[test]
    fn a_workbook_has_its_sheets_dates_and_plain_numbers() {
        let root = tempdir().unwrap();
        let path = root.path().join("a.xlsx");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        let main = "xmlns='http://schemas.openxmlformats.org/spreadsheetml/2006/main'";
        let links = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let packs = "http://schemas.openxmlformats.org/package/2006/relationships";
        let sheet =
            |rows: &str| format!("<worksheet {main}><sheetData>{rows}</sheetData></worksheet>");
        let mut more = String::new();
        let mut rels = String::new();
        for n in 3..=42 {
            more += &format!("<sheet name='Shop {n}' sheetId='{n}' r:id='w{n}'/>");
            rels += &format!(
                "<Relationship Id='w{n}' Type='{links}/worksheet' Target='worksheets/{n}.xml'/>"
            );
            zip.start_file(
                format!("xl/worksheets/{n}.xml"),
                SimpleFileOptions::default(),
            )
            .unwrap();
            let text = sheet(&format!(
                "<row r='1'><c r='A1'><v>{n}</v></c><c r='GS1'><v>1</v></c></row>"
            ));
            zip.write_all(text.as_bytes()).unwrap();
        }
        let files = [
            (
                "[Content_Types].xml",
                "<Types xmlns='http://schemas.openxmlformats.org/package/2006/content-types'/>"
                    .to_owned(),
            ),
            (
                "_rels/.rels",
                format!(
                    "<Relationships xmlns='{packs}'><Relationship Id='w' \
                     Type='{links}/officeDocument' Target='xl/workbook.xml'/></Relationships>"
                ),
            ),
            (
                "xl/workbook.xml",
                format!(
                    "<workbook {main} xmlns:r='{links}'><sheets>\
                     <sheet name='Цены' sheetId='1' r:id='a'/>\
                     <sheet name='Два' sheetId='2' r:id='b'/>{more}</sheets></workbook>"
                ),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                format!(
                    "<Relationships xmlns='{packs}'>\
                     <Relationship Id='a' Type='{links}/worksheet' Target='worksheets/a.xml'/>\
                     <Relationship Id='b' Type='{links}/worksheet' Target='worksheets/b.xml'/>\
                     <Relationship Id='s' Type='{links}/styles' Target='styles.xml'/>{rels}\
                     </Relationships>"
                ),
            ),
            (
                "xl/styles.xml",
                format!(
                    "<styleSheet {main}><cellXfs><xf numFmtId='0'/><xf numFmtId='14'/><xf numFmtId='22'/></cellXfs></styleSheet>"
                ),
            ),
            (
                "xl/worksheets/a.xml",
                sheet(
                    "<row r='1'><c r='A1' t='inlineStr'><is><t>имя</t></is></c>\
                     <c r='B1' t='inlineStr'><is><t>когда</t></is></c></row>\
                     <row r='2'><c r='A2'><v>0.30000000000000004</v></c>\
                     <c r='B2' s='1'><v>46023</v></c><c r='C2' s='2'><v>46023.5</v></c></row>",
                ),
            ),
            (
                "xl/worksheets/b.xml",
                sheet("<row r='1'><c r='A1'><v>7</v></c></row>"),
            ),
        ];
        for (name, text) in files {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let tables = book(&path).unwrap();
        let names: Vec<_> = tables.iter().map(|t| &*t.name).collect();
        assert_eq!(&names[..2], ["Цены", "Два"]);
        assert_eq!(names.len(), 40);
        assert_eq!(names[39], "Shop 40");
        assert_eq!(tables[39].width(0), 200);
        assert_eq!(tables[39].cell(0, 0), "40");
        assert_eq!(
            rows(&tables[0]),
            [
                ["имя", "когда", ""],
                ["0.3", "2026-01-01", "2026-01-01 12:00"]
            ]
        );
        assert_eq!(rows(&tables[1]), [["7"]]);
        let broken = put(&root, "b.xlsx", "no");
        assert_eq!(book(&broken).err(), Some(Why::Locked));
    }

    #[test]
    fn an_archive_lists_what_is_in_it() {
        let root = tempdir().unwrap();
        let path = root.path().join("a.zip");
        let mut all = zip::ZipWriter::new(File::create(&path).unwrap());
        all.add_directory("in/", SimpleFileOptions::default())
            .unwrap();
        all.start_file("in/a.txt", SimpleFileOptions::default())
            .unwrap();
        all.write_all(b"hello").unwrap();
        all.finish().unwrap();
        let table = zip(&path).unwrap();
        assert_eq!(
            rows(&table),
            [["name", "size"], ["in/", ""], ["in/a.txt", "5"]]
        );
        assert_eq!(table.total, Some(3));

        fs::create_dir(root.path().join("in")).unwrap();
        put(&root, "in/a.txt", "hello");
        let path = root.path().join("a.tar.gz");
        let mut pack = std::process::Command::new("tar");
        pack.arg("-czf").arg(&path).arg("-C").arg(root.path());
        assert!(pack.arg("in").status().unwrap().success());
        let table = tar(&path).unwrap();
        assert_eq!(rows(&table)[1..], [["in/", ""], ["in/a.txt", ""]]);
        assert_eq!(table.total, Some(3));
        let no = put(&root, "b.tar", "no archive at all");
        assert_eq!(tar(&no).err(), Some(Why::Damaged));
    }

    #[test]
    fn one_packed_file_is_told_by_its_name_and_size() {
        let root = tempdir().unwrap();
        let path = put(&root, "shop.log", "hello");
        let pack = std::process::Command::new("gzip").arg(&path).status();
        assert!(pack.unwrap().success());
        let table = tar(&root.path().join("shop.log.gz")).unwrap();
        assert_eq!(rows(&table), [["name", "size"], ["shop.log", "5"]]);
        let no = put(&root, "a.gz", "no archive at all");
        assert_eq!(tar(&no).err(), Some(Why::Damaged));
    }

    #[test]
    fn standalone_bzip2_and_xz_files_list_the_original_name() {
        use base64::prelude::{BASE64_STANDARD, Engine as _};

        let root = tempdir().unwrap();
        // The text "hello" compressed directly, without a tar container.
        let bz2 = "QlpoOTFBWSZTWRkxZT0AAACBAAJEoAAhmmgzTQczi7kinChIDJiynoA=";
        let xz = "/Td6WFoAAATm1rRGAgAhARYAAAB0L+WjAQAEaGVsbG8AAAAAsTe52+XaHpsAAR0FuC2Arx+2830BAAAAAARZWg==";
        let mut padded = BASE64_STANDARD.decode(xz).unwrap();
        padded.extend([0; 4096]);
        let path = put(&root, "padded.xz", &padded);
        assert_eq!(alone(&path), Some(("padded".into(), String::new())));
        padded.push(0);
        let path = put(&root, "invalid.xz", &padded);
        assert!(alone(&path).is_none());
        for (name, data) in [("report.log.bz2", bz2), ("report.log.xz", xz)] {
            let path = put(&root, name, BASE64_STANDARD.decode(data).unwrap());
            let table = tar(&path).unwrap();
            assert_eq!(rows(&table), [["name", "size"], ["report.log", ""]]);
            assert_eq!(table.total, Some(2));
            let broken = put(&root, name, "not compressed");
            assert_eq!(tar(&broken).err(), Some(Why::Damaged));
        }
    }

    #[test]
    fn a_database_opens_as_its_tables_and_is_left_as_it_was() {
        let root = tempdir().unwrap();
        let path = root.path().join("100% shop?.db");
        let base_ = Connection::open(&path).unwrap();
        base_
            .execute_batch(
                "pragma journal_mode = wal;
                 create table \"a \"\"b\" (id integer, what text, raw blob, price real);
                 insert into \"a \"\"b\" values (1, 'tea', x'0102', 1.5), (2, null, null, null);
                 create view all_of as select what from \"a \"\"b\";
                 create view broken as select x from nowhere;
                 create table many (n integer);
                 with recursive c(n) as (select 1 union all select n + 1 from c where n < 700)
                 insert into many select n from c;",
            )
            .unwrap();
        let tables = base(&path).unwrap();
        let told: Vec<_> = tables.iter().map(|t| (&*t.name, t.total)).collect();
        assert_eq!(
            told,
            [
                ("a \"b", Some(3)),
                ("all_of", Some(3)),
                ("broken", None),
                ("many", Some(701)),
            ]
        );
        assert_eq!(
            rows(&tables[0]),
            [
                ["id", "what", "raw", "price"],
                ["1", "tea", "x'0102' (2)", "1.5"],
                ["2", "", "", ""]
            ]
        );
        assert_eq!(tables[3].rows(), BASE_ROWS + 1);
        drop(base_);
        let no = put(&root, "b.db", "no database at all, but some letters");
        assert_eq!(base(&no).err(), Some(Why::Damaged));
        assert!(!root.path().join("b.db-journal").exists());
        let empty = put(&root, "c.db", "");
        assert_eq!(base(&empty).err(), Some(Why::Empty));
    }
}
