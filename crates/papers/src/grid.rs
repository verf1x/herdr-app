//! What stands in which column of a table, how wide it is and in what order the
//! rows go. After herdr-kit, `herdr/mods/kit/sheet.js` at a473c25 (MIT).

use crate::Table;
use std::cmp::Ordering;

/// So many rows tell how wide a column is and whether it is numbers.
const LOOK: usize = 300;
/// Of a letter of code, and what stands around the words of a cell.
const LETTER: f32 = 7.3;
const PAD: f32 = 26.;
const NARROW: f32 = 56.;
const WIDE: f32 = 340.;

/// What a table of a bank, of Excel or of a person calls a number.
pub fn number(text: &str) -> Option<f64> {
    // Most cells are words: they are known by their first letters.
    if text.is_empty() || text.len() > 64 {
        return None;
    }
    let mut out = String::with_capacity(text.len() + 1);
    let bare = text.trim();
    let bare = bare.strip_prefix(['$', '€']).unwrap_or(bare);
    let bare = bare.strip_suffix(['%', '₽', '$', '€']).unwrap_or(bare);
    let inner = bare
        .trim()
        .strip_prefix('(')
        .and_then(|b| b.strip_suffix(')'));
    if inner.is_some() {
        out.push('-');
    }
    let (mut digits, mut points, mut exponent) = (0, 0, false);
    for letter in inner.unwrap_or(bare).chars() {
        match letter {
            c if c.is_whitespace() => {}
            '0'..='9' => {
                digits += 1;
                out.push(letter);
            }
            '-' | '−' | '+' if out.is_empty() || out.ends_with('e') => {
                out.push(if letter == '+' { '+' } else { '-' })
            }
            '.' | ',' if points == 0 && !exponent => {
                points += 1;
                out.push('.');
            }
            'e' | 'E' if digits > 0 && !exponent => {
                exponent = true;
                out.push('e');
            }
            _ => return None,
        }
    }
    // “5.” is the end of a sentence.
    if digits == 0 || out.ends_with('.') {
        return None;
    }
    out.parse().ok()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub width: f32,
    pub is_number: bool,
}

/// Of every column. The first row names them.
pub fn columns(table: &Table) -> Vec<Column> {
    let rows = table.rows().min(LOOK);
    let count = (0..rows).map(|r| table.width(r)).max().unwrap_or(0);
    let column = |c: usize| {
        let cells = (1..rows)
            .map(|r| table.cell(r, c))
            .filter(|s| !s.is_empty());
        let (mut some, mut numbers) = (false, true);
        let mut long = table.cell(0, c).chars().count() + 2;
        for cell in cells {
            some = true;
            numbers = numbers && number(cell).is_some();
            long = long.max(cell.chars().take(60).count());
        }
        Column {
            width: (long as f32 * LETTER + PAD).clamp(NARROW, WIDE).round(),
            is_number: some && numbers,
        }
    };
    (0..count).map(column).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub column: usize,
    pub down: bool,
}

/// What a press on the name of a column does: up, down, as it was.
pub fn turn(sort: Option<Sort>, column: usize) -> Option<Sort> {
    match sort {
        Some(sort) if sort.column == column => (!sort.down).then_some(Sort { column, down: true }),
        _ => Some(Sort {
            column,
            down: false,
        }),
    }
}

enum Key {
    Number(f64),
    Words(String),
    Nothing,
}

/// The rows under the head in this order; the empty cells are always last.
pub fn order(table: &Table, sort: Option<Sort>) -> Vec<u32> {
    let mut rows: Vec<u32> = (1..table.rows() as u32).collect();
    let Some(sort) = sort else {
        return rows;
    };
    let cell = |row: u32| table.cell(row as usize, sort.column);
    let numbers: Vec<_> = rows.iter().map(|r| number(cell(*r))).collect();
    let is_number = |n: usize| numbers[n].is_some() || cell(rows[n]).is_empty();
    let all = (0..rows.len()).all(is_number);
    let key = |n: usize| match cell(rows[n]) {
        "" => Key::Nothing,
        _ if all => Key::Number(numbers[n].unwrap_or(0.)),
        words => Key::Words(words.to_lowercase().replace('ё', "е")),
    };
    let keys: Vec<Key> = (0..rows.len()).map(key).collect();
    let way = |o: Ordering| if sort.down { o.reverse() } else { o };
    // It is stable: equal ones stay as they were.
    rows.sort_by(
        |a, b| match (&keys[*a as usize - 1], &keys[*b as usize - 1]) {
            (Key::Nothing, Key::Nothing) => Ordering::Equal,
            (Key::Nothing, _) => Ordering::Greater,
            (_, Key::Nothing) => Ordering::Less,
            (Key::Number(a), Key::Number(b)) => way(a.total_cmp(b)),
            (Key::Words(a), Key::Words(b)) => way(words(a, b)),
            _ => Ordering::Equal,
        },
    );
    rows
}

/// As in a dictionary, with the numbers in them by their size.
fn words(mut a: &str, mut b: &str) -> Ordering {
    while let (Some(x), Some(y)) = (a.chars().next(), b.chars().next()) {
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
            let ((n, rest_a), (m, rest_b)) = (a.split_at(digits(a)), b.split_at(digits(b)));
            let (n_bare, m_bare) = (n.trim_start_matches('0'), m.trim_start_matches('0'));
            let size = n_bare.len().cmp(&m_bare.len()).then(n_bare.cmp(m_bare));
            let order = size.then(n.len().cmp(&m.len()));
            if order.is_ne() {
                return order;
            }
            (a, b) = (rest_a, rest_b);
        } else if x == y {
            (a, b) = (&a[x.len_utf8()..], &b[y.len_utf8()..]);
        } else {
            return x.cmp(&y);
        }
    }
    a.len().cmp(&b.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: &[&[&str]]) -> Table {
        let mut table = Table::default();
        for row in rows {
            table.push(row.iter());
        }
        table
    }

    fn goods() -> Table {
        table(&[
            &["Товар", "Цена", "Скидка"],
            &["Чай 10", "1 200,50 ₽", ""],
            &["Чай 9", "90", "5 %"],
            &["", "(15)", "10%"],
        ])
    }

    #[test]
    fn numbers_are_read_the_way_people_write_them() {
        let of = |s: &str| number(s);
        assert_eq!(of("1\u{a0}200,50 ₽"), Some(1200.5));
        assert_eq!(of("(15)"), Some(-15.));
        assert_eq!(of("10%"), Some(10.));
        assert_eq!(of("−3"), Some(-3.));
        assert_eq!(of("1e3"), Some(1000.));
        assert_eq!(of("$7.5"), Some(7.5));
        assert_eq!(of(".5"), Some(0.5));
        for word in [
            "",
            "12 шт",
            "2026-01-02",
            "1.2.3",
            "-",
            "5.",
            "e5",
            "1e",
            "()",
        ] {
            assert_eq!(of(word), None, "{word}");
        }
    }

    #[test]
    fn a_column_knows_whether_it_is_numbers_and_how_wide_it_is() {
        let mut goods = goods();
        goods.push([&*"x".repeat(200), "1", ""].iter());
        let all = columns(&goods);
        let numbers: Vec<_> = all.iter().map(|c| c.is_number).collect();
        assert_eq!(numbers, [false, true, true]);
        assert_eq!(all[0].width, 340.);
        assert!(all[1].width > 90.);
        // The names may be fewer than the columns.
        assert_eq!(columns(&table(&[&["a"], &["1", "2"]])).len(), 2);
        assert!(!columns(&table(&[&["a"]]))[0].is_number);
    }

    #[test]
    fn rows_are_sorted_by_numbers_or_by_words_the_empty_ones_last() {
        let goods = goods();
        let by = |column, down| order(&goods, Some(Sort { column, down }));
        assert_eq!(order(&goods, None), [1, 2, 3]);
        assert_eq!(by(1, false), [3, 2, 1]);
        assert_eq!(by(0, false), [2, 1, 3]);
        assert_eq!(by(0, true), [1, 2, 3]);
        assert_eq!(by(2, true), [3, 2, 1]);
    }

    #[test]
    fn words_go_as_in_a_dictionary_numbers_in_them_by_size() {
        let names = [
            "имя",
            "файл 10",
            "Ель",
            "файл 9",
            "ёж",
            "ежи",
            "яма",
            "Арбуз",
            "файл",
        ];
        let mut list = Table::default();
        for name in names {
            list.push([name].iter());
        }
        let sort = Sort {
            column: 0,
            down: false,
        };
        let sorted = order(&list, Some(sort)).into_iter();
        let sorted: Vec<_> = sorted.map(|r| names[r as usize]).collect();
        assert_eq!(
            sorted,
            [
                "Арбуз",
                "ёж",
                "ежи",
                "Ель",
                "файл",
                "файл 9",
                "файл 10",
                "яма"
            ]
        );
    }

    #[test]
    fn a_press_on_a_column_sorts_it_up_down_and_not_at_all() {
        let up = turn(None, 1);
        let down = turn(up, 1);
        let sort = |column, down| Some(Sort { column, down });
        assert_eq!((up, down), (sort(1, false), sort(1, true)));
        assert_eq!((turn(down, 1), turn(down, 2)), (None, sort(2, false)));
    }
}
