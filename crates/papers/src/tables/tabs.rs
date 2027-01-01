//! Bare quotes in TSV files are ordinary letters. A quoted cell starts at
//! a field boundary and ends with a closing quote at another boundary.
use super::{COLUMNS, ROWS, START, Table, letters};
use std::io::BufRead;

/// Read ahead for quoted tabs, doubled quotes and embedded newlines. If the
/// quote is unmatched the caller can still read the original physical rows.
fn quoted_end(data: &mut Vec<u8>, start: usize, input: &mut impl BufRead) -> Option<usize> {
    if data.get(start) != Some(&b'"') {
        return None;
    }
    let mut at = start + 1;
    loop {
        if let Some(i) = data[at..].iter().position(|&b| b == b'"') {
            at += i + 1;
            match data.get(at) {
                Some(b'"') => at += 1,
                Some(b'\t' | b'\r' | b'\n') | None => return Some(at),
                _ => return None,
            }
        } else {
            at = data.len();
            // A stray opening quote must not buffer the rest of a large file.
            if at - start >= START || input.read_until(b'\n', data).ok()? == 0 {
                return None;
            }
        }
    }
}

pub(super) fn read(mut input: impl BufRead) -> Table {
    let (mut table, mut total) = (Table::default(), 0);
    let mut data = Vec::new();
    let mut cells = Vec::with_capacity(COLUMNS);
    let mut at = 0;
    loop {
        if at == data.len() {
            data.clear();
            at = 0;
            if input.read_until(b'\n', &mut data).unwrap_or_default() == 0 {
                break;
            }
        }
        // Consecutive stray quotes can leave one or more buffered lines
        // after every record. Discard old ones in batches.
        if at >= START && at >= data.len() / 2 {
            data.drain(..at);
            at = 0;
        }
        // Blank physical lines between records are skipped just as in CSV.
        if matches!(data[at], b'\r' | b'\n') {
            at += 1;
            continue;
        }
        let keep = !table.is_full(ROWS);
        cells.clear();
        loop {
            let quoted = quoted_end(&mut data, at, &mut input);
            let end = quoted.unwrap_or_else(|| {
                let stop = |b: &u8| matches!(b, b'\t' | b'\r' | b'\n');
                data[at..]
                    .iter()
                    .position(stop)
                    .map_or(data.len(), |i| at + i)
            });
            if keep && cells.len() < COLUMNS {
                cells.push((at..end, quoted.is_some()));
            }
            at = end;
            if data.get(at) != Some(&b'\t') {
                break;
            }
            at += 1;
        }
        total += 1;
        if keep {
            table.push(cells.iter().map(|(range, quoted)| {
                let bytes = &data[range.clone()];
                if *quoted {
                    let plain = letters(&bytes[1..bytes.len() - 1]);
                    if plain.contains("\"\"") {
                        plain.replace("\"\"", "\"").into()
                    } else {
                        plain
                    }
                } else {
                    letters(bytes)
                }
            }));
        }
    }
    table.total = Some(total);
    table
}
