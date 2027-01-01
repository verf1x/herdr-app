//! A table of a file: the sheets of a workbook, the tables of a database, a text
//! with commas, what is in an archive. Its cells are painted, not laid out: only
//! those on the screen cost anything, however many rows and columns there are.

use super::{foot, note};
use crate::changes::{empty, over};
use crate::words::digits;
use feed::button;
use feed::lang::book as tr;
use feed::look::{Look, mono, sans};
use gpui::prelude::*;
use gpui::{
    Bounds, ClickEvent, ClipboardItem, ContentMask, Context, Font, FontWeight, Hsla,
    MouseMoveEvent, Pixels, ScrollHandle, SharedString, TextAlign, TextRun, Window, canvas, div,
    fill, font, point, px, size,
};
use gpui_base::Scrollbar;
use papers::Table;
use papers::grid::{Column, Sort, columns, order, turn};
use std::rc::Rc;

pub const HEAD: f32 = 30.;
fn row_height() -> f32 {
    (feed::look::code_size() + 12.).max(28.)
}
/// What stands on each side of the words of a cell.
const PAD: f32 = 10.;
const NAME: f32 = 12.;

/// A table that was looked through away from the window.
pub struct Sheet {
    table: Table,
    columns: Vec<Column>,
}

pub fn sheets(tables: Vec<Table>) -> Vec<Sheet> {
    let sheet = |table: Table| {
        let columns = columns(&table);
        Sheet { table, columns }
    };
    tables.into_iter().map(sheet).collect()
}

pub struct Grid {
    sheets: Rc<Vec<Sheet>>,
    /// What is in an archive: names, and sizes in bytes.
    is_list: bool,
    /// The sheet that is seen.
    here: usize,
    sort: Option<Sort>,
    /// The rows in the order they are seen in.
    order: Rc<Vec<u32>>,
    /// Row and column of the cell that is open below.
    cell: Option<(usize, usize)>,
    /// The place of the row under the pointer.
    hover: Option<usize>,
    copied: bool,
    width: f32,
    scroll: ScrollHandle,
}

impl Grid {
    pub fn new(sheets: Vec<Sheet>, is_list: bool) -> Self {
        let mut grid = Self {
            sheets: Rc::new(sheets),
            is_list,
            here: 0,
            sort: None,
            order: Rc::default(),
            cell: None,
            hover: None,
            copied: false,
            width: 0.,
            scroll: ScrollHandle::new(),
        };
        grid.sort();
        grid
    }

    /// The file has changed: the person stays where they are in it.
    pub fn take(&mut self, sheets: Vec<Sheet>, cx: &mut Context<Self>) {
        let name = |s: &[Sheet], n: usize| s.get(n).map(|s| s.table.name.clone());
        let was = name(&self.sheets, self.here);
        let same = (0..sheets.len()).find(|n| name(&sheets, *n) == was);
        self.sheets = Rc::new(sheets);
        if same.is_none() {
            return self.show(0, cx);
        }
        self.here = same.unwrap_or(0);
        let (rows, columns) = {
            let sheet = self.sheet();
            (sheet.table.rows(), sheet.columns.len())
        };
        self.sort = self.sort.filter(|s| s.column < columns);
        self.cell = self.cell.filter(|c| c.0 < rows && c.1 < columns);
        self.sort();
        cx.notify();
    }

    /// The room it has.
    pub fn fit(&mut self, width: f32) {
        self.width = width;
    }

    fn sheet(&self) -> &Sheet {
        &self.sheets[self.here]
    }

    fn sort(&mut self) {
        self.order = Rc::new(order(&self.sheet().table, self.sort));
        self.hover = None;
    }

    fn show(&mut self, sheet: usize, cx: &mut Context<Self>) {
        (self.here, self.sort, self.cell) = (sheet, None, None);
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.sort();
        cx.notify();
    }

    fn turn(&mut self, column: usize, cx: &mut Context<Self>) {
        self.sort = turn(self.sort, column);
        self.scroll
            .set_offset(point(self.scroll.offset().x, px(0.)));
        self.sort();
        cx.notify();
    }

    /// Where each column begins, and where the last one ends.
    fn edges(&self) -> Rc<Vec<f32>> {
        let columns = &self.sheet().columns;
        let mut edges = vec![0.];
        let mut at = 0.;
        for column in columns {
            at += column.width;
            edges.push(at);
        }
        // Words of the last one may take what is left of the panel.
        if columns.last().is_some_and(|c| !c.is_number)
            && let Some(last) = edges.last_mut()
        {
            *last = last.max(self.width);
        }
        Rc::new(edges)
    }

    fn column_at(&self, x: Pixels) -> Option<usize> {
        let x = f32::from(x - self.scroll.bounds().left() - self.scroll.offset().x);
        let edges = self.edges();
        let at = edges.partition_point(|e| *e <= x);
        (at > 0 && at < edges.len()).then(|| at - 1)
    }

    fn place_at(&self, y: Pixels) -> Option<usize> {
        let y = f32::from(y - self.scroll.bounds().top() - self.scroll.offset().y);
        let at = (y / row_height()).floor();
        (at >= 0. && (at as usize) < self.order.len()).then_some(at as usize)
    }

    /// A press on a cell with something in it opens it, another one closes it.
    fn press(&mut self, event: &ClickEvent, cx: &mut Context<Self>) {
        let at = event.position();
        let (Some(place), Some(column)) = (self.place_at(at.y), self.column_at(at.x)) else {
            return;
        };
        let cell = (self.order[place] as usize, column);
        let has = !self.sheet().table.cell(cell.0, cell.1).is_empty();
        self.cell = Some(cell).filter(|c| has && self.cell != Some(*c));
        self.copied = false;
        cx.notify();
    }

    fn name(&self, column: usize) -> String {
        name(self.sheet(), self.is_list, column)
    }

    fn tabs(&self, look: Look, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let all = self.sheets.iter().enumerate().map(|(n, sheet)| {
            let on = n == self.here;
            let words = match sheet.table.name.as_str() {
                "" => format!("{} {}", tr::SHEET.get(), n + 1),
                name => name.to_owned(),
            };
            div()
                .id(("sheet", n))
                .debug_selector(|| format!("sheet-{n}"))
                .flex()
                .items_center()
                .h(px(24.))
                .max_w(px(220.))
                .px(px(9.))
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(NAME))
                .text_color(if on { look.text } else { look.muted })
                .when(on, |d| d.bg(look.selected))
                .hover(|s| s.bg(look.hover))
                .on_click(cx.listener(move |grid, _, _, cx| grid.show(n, cx)))
                .child(div().min_w_0().truncate().child(words))
        });
        (self.sheets.len() > 1).then(|| {
            div()
                .id("sheets")
                .flex()
                .flex_none()
                .flex_wrap()
                .gap(px(4.))
                .px(px(PAD))
                .pb(px(6.))
                .max_h(px(120.))
                .overflow_y_scroll()
                .children(all)
        })
    }

    fn head(&self, look: Look, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (sheets, here, is_list) = (self.sheets.clone(), self.here, self.is_list);
        let (edges, sort, scroll) = (self.edges(), self.sort, self.scroll.clone());
        let paint =
            move |bounds: Bounds<Pixels>, _: (), window: &mut Window, cx: &mut gpui::App| {
                let sheet = &sheets[here];
                let left = bounds.left() + scroll.offset().x;
                let mut pen = Pen::new(sans(), FontWeight::SEMIBOLD, NAME, window);
                for n in seen(&edges, bounds.left() - left, bounds.right() - left) {
                    let mark = sort.filter(|s| s.column == n);
                    let room = if mark.is_some() { 14. } else { 0. };
                    let place = Bounds::new(
                        point(left + px(edges[n]), bounds.top()),
                        size(px(edges[n + 1] - edges[n] - room), bounds.size.height),
                    );
                    let end = sheet.columns[n].is_number;
                    let words = name(sheet, is_list, n);
                    let used = pen.write(&words, place, end, look.text, window, cx);
                    if let Some(sort) = mark {
                        let x = if end {
                            place.right() - px(6.)
                        } else {
                            used + px(5.)
                        };
                        let sign = if sort.down { "↓" } else { "↑" };
                        let place = Bounds::new(point(x - px(PAD), place.top()), place.size);
                        pen.write(sign, place, false, look.dim, window, cx);
                    }
                }
            };
        div()
            .id("grid-head")
            .debug_selector(|| "grid-head".into())
            .flex_none()
            .h(px(HEAD))
            .w_full()
            .overflow_hidden()
            .border_t_1()
            .border_b_1()
            .border_color(look.border)
            .bg(look.raised)
            .cursor_pointer()
            .on_click(cx.listener(|grid, event: &ClickEvent, _, cx| {
                if let Some(column) = grid.column_at(event.position().x) {
                    grid.turn(column, cx);
                }
            }))
            .child(canvas(|_, _, _| (), paint).size_full())
    }

    fn cells(&self, look: Look, cx: &mut Context<Self>) -> gpui::Div {
        let (sheets, here, is_list) = (self.sheets.clone(), self.here, self.is_list);
        let (edges, order) = (self.edges(), self.order.clone());
        let (hover, open) = (self.hover, self.cell);
        let wide = edges.last().copied().unwrap_or(0.).max(self.width);
        let high = order.len() as f32 * row_height();
        let paint =
            move |bounds: Bounds<Pixels>, _: (), window: &mut Window, cx: &mut gpui::App| {
                let sheet = &sheets[here];
                let mask = window.content_mask().bounds;
                let mut pen = Pen::new(mono(), FontWeight::NORMAL, feed::look::code_size(), window);
                let columns = seen(
                    &edges,
                    mask.left() - bounds.left(),
                    mask.right() - bounds.left(),
                );
                let row = |y: Pixels| (f32::from(y - bounds.top()).max(0.) / row_height()) as usize;
                for place in row(mask.top())..(row(mask.bottom()) + 1).min(order.len()) {
                    let row = order[place] as usize;
                    let top = bounds.top() + px(place as f32 * row_height());
                    let line = Bounds::new(
                        point(bounds.left(), top),
                        size(bounds.size.width, px(row_height())),
                    );
                    if hover == Some(place) {
                        window.paint_quad(fill(line, look.hover));
                    }
                    let under = Bounds::new(
                        point(bounds.left(), top + px(row_height() - 1.)),
                        size(bounds.size.width, px(1.)),
                    );
                    window.paint_quad(fill(under, look.border));
                    for n in columns.clone() {
                        let cell = Bounds::new(
                            point(bounds.left() + px(edges[n]), top),
                            size(px(edges[n + 1] - edges[n]), px(row_height())),
                        );
                        if open == Some((row, n)) {
                            window.paint_quad(fill(cell, look.selected));
                        }
                        let words = sheet.table.cell(row, n);
                        let end = sheet.columns[n].is_number;
                        match is_list && n == 1 {
                            true => pen.write(&weight(words), cell, end, look.muted, window, cx),
                            false => pen.write(words, cell, end, look.text, window, cx),
                        };
                    }
                }
            };
        let body = div()
            .id("grid")
            .debug_selector(|| "grid".into())
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .on_mouse_move(cx.listener(|grid, event: &MouseMoveEvent, _, cx| {
                let over = grid.place_at(event.position.y);
                if over != grid.hover {
                    grid.hover = over;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|grid, over: &bool, _, cx| {
                if !over && grid.hover.take().is_some() {
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(|grid, _, _, cx| {
                // The head goes along with its columns.
                grid.hover = None;
                cx.notify();
            }))
            .on_click(cx.listener(|grid, event: &ClickEvent, _, cx| grid.press(event, cx)))
            .child(
                canvas(|_, _, _| (), paint)
                    .flex_none()
                    .w(px(wide))
                    .h(px(high)),
            );
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(body)
            .child(over(Scrollbar::new(&self.scroll)))
    }

    /// The whole text of a cell, below the table.
    fn open(&self, look: Look, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (row, column) = self.cell?;
        let words = self.sheet().table.cell(row, column).to_owned();
        let name = match self.name(column) {
            name if name.is_empty() => format!("{} {}", tr::COLUMN.get(), column + 1),
            name => name,
        };
        let copy = match self.copied {
            true => button("cell-copy".into(), "check", tr::COPIED.get(), look),
            false => button("cell-copy".into(), "copy", tr::COPY.get(), look),
        };
        let copied = words.clone();
        Some(
            div()
                .debug_selector(|| "cell".into())
                .flex()
                .flex_none()
                .items_start()
                .gap(px(8.))
                .py(px(8.))
                .pl(px(14.))
                .pr(px(8.))
                .border_t_1()
                .border_color(look.border)
                .child(
                    div()
                        .id("cell-words")
                        .flex_1()
                        .min_w_0()
                        .max_h(px(160.))
                        .overflow_y_scroll()
                        .child(note(name, look))
                        .child(
                            div()
                                .w_full()
                                .text_size(px(12.5))
                                .line_height(px(19.))
                                .child(words),
                        ),
                )
                .child(
                    copy.debug_selector(|| "cell-copy".into())
                        .on_click(cx.listener(move |grid, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            grid.copied = true;
                            cx.notify();
                        })),
                )
                .child(
                    button("cell-close".into(), "x", tr::CLOSE.get(), look)
                        .debug_selector(|| "cell-close".into())
                        .on_click(cx.listener(|grid, _, _, cx| {
                            grid.cell = None;
                            cx.notify();
                        })),
                ),
        )
    }

    fn count(&self) -> String {
        let table = &self.sheet().table;
        let shown = table.rows().saturating_sub(1);
        let first = |n: usize| {
            let n = digits(n as u64);
            tr::FIRST_SHOWN.with(&n.to_string())
        };
        let Some(total) = table.total.map(|n| n.saturating_sub(1)) else {
            return first(shown);
        };
        let words = tr::ROWS_COUNT.show(total as u64);
        let words = words.replace(&total.to_string(), &digits(total as u64));
        match total > shown {
            true => format!("{words}, {}", first(shown)),
            false => words,
        }
    }
}

impl Render for Grid {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let view = div().size_full().flex().flex_col();
        let view = view.children(self.tabs(look, cx));
        if self.sheet().table.rows() == 0 {
            let words = tr::TABLE_IS_EMPTY.get();
            return view.child(empty(words.into(), look));
        }
        view.child(self.head(look, cx))
            .child(self.cells(look, cx))
            .children(self.open(look, cx))
            .child(foot(look).child(self.count()))
    }
}

fn name(sheet: &Sheet, is_list: bool, column: usize) -> String {
    match (is_list, column) {
        (true, 0) => tr::FILE.get().into(),
        (true, 1) => tr::SIZE.get().into(),
        _ => sheet.table.cell(0, column).to_owned(),
    }
}

/// Of a file in an archive, told in bytes.
fn weight(bytes: &str) -> String {
    let Ok(bytes) = bytes.parse::<u64>() else {
        return String::new();
    };
    let part = |of: u64| {
        format!("{:.1}", bytes as f64 / of as f64).replace('.', tr::DECIMAL_SEPARATOR.get())
    };
    match bytes {
        0..1024 => format!("{bytes} {}", tr::BYTES_ABBR.get()),
        1024..1_048_576 => format!("{} {}", part(1024), tr::KB.get()),
        _ => format!("{} {}", part(1_048_576), tr::MB.get()),
    }
}

/// The columns between these places.
fn seen(edges: &[f32], from: Pixels, to: Pixels) -> std::ops::Range<usize> {
    let (from, to) = (f32::from(from), f32::from(to));
    let first = edges.partition_point(|e| *e <= from).saturating_sub(1);
    let last = edges.partition_point(|e| *e < to).min(edges.len() - 1);
    first..last.max(first)
}

/// Writes the words of cells one after another.
struct Pen {
    font: Font,
    size: Pixels,
    /// Of a letter, near enough to know how many of them fit.
    letter: f32,
    /// The text of a cell is put together here.
    words: String,
}

impl Pen {
    fn new(family: gpui::SharedString, weight: FontWeight, size: f32, window: &Window) -> Self {
        let font = Font {
            weight,
            ..font(family)
        };
        let text = window.text_system();
        let letter = text.ch_advance(text.resolve_font(&font), px(size));
        Self {
            letter: letter.map_or(size * 0.6, f32::from).max(1.),
            font,
            size: px(size),
            words: String::new(),
        }
    }

    /// Gives where the words end.
    fn write(
        &mut self,
        words: &str,
        cell: Bounds<Pixels>,
        end: bool,
        color: Hsla,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> Pixels {
        let left = cell.left() + px(PAD);
        if words.is_empty() {
            return left;
        }
        let room = f32::from(cell.size.width) - PAD * 2.;
        line(words, (room / self.letter) as usize, &mut self.words);
        let run = TextRun {
            len: self.words.len(),
            font: self.font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text = SharedString::from(self.words.as_str());
        let line = window
            .text_system()
            .shape_line(text, self.size, &[run], None);
        let left = match end {
            true => (cell.right() - px(PAD) - line.width()).max(left),
            false => left,
        };
        let high = cell.size.height;
        let mask = Bounds::new(cell.origin, size(cell.size.width - px(PAD / 2.), high));
        window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
            let _ = line.paint(
                point(left, cell.top()),
                high,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        });
        left + line.width()
    }
}

/// The words of a cell in one line of so many letters.
fn line(words: &str, fits: usize, out: &mut String) {
    out.clear();
    let mut count = 0;
    let mut breaks = false;
    for letter in words.trim().chars() {
        if letter == '\n' || letter == '\r' {
            breaks = true;
            continue;
        }
        if breaks {
            if letter.is_whitespace() {
                continue;
            }
            breaks = false;
            out.push_str(" ↵ ");
            count += 3;
        }
        out.push(if letter == '\t' { ' ' } else { letter });
        count += 1;
        if count > fits {
            // This letter and one more give way to the sign.
            let cut = out.char_indices().rev().nth(1).map_or(0, |(at, _)| at);
            out.truncate(cut);
            out.push('…');
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_is_told_in_one_line_that_fits() {
        let of = |words: &str, fits| {
            let mut out = String::from("before");
            line(words, fits, &mut out);
            out
        };
        assert_eq!(of("чай", 3), "чай");
        assert_eq!(of("чайник", 4), "чай…");
        assert_eq!(of("one \r\n  two\n", 40), "one  ↵ two");
        assert_eq!(of("", 4), "");
        assert_eq!(of("ab", 0), "…");
    }

    #[test]
    fn only_columns_on_the_screen_are_drawn() {
        let edges = [0., 100., 200., 300.];
        assert_eq!(seen(&edges, px(0.), px(300.)), 0..3);
        assert_eq!(seen(&edges, px(100.), px(150.)), 1..2);
        assert_eq!(seen(&edges, px(150.), px(900.)), 1..3);
        assert_eq!(seen(&[0.], px(0.), px(300.)), 0..0);
    }

    #[test]
    fn a_size_is_told_as_people_say_it() {
        assert_eq!(weight("512"), "512 B");
        assert_eq!(weight("1536"), "1.5 KB");
        assert_eq!(weight("5242880"), "5.0 MB");
        assert_eq!(weight(""), "");
    }
}
