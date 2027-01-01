//! The rows of a table.

use std::ops::Range;

use crate::node::Align;
use crate::source::Content;

/// A cell in a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cell {
    /// Its bytes, from the bar before it to the bar after it. The last cell also has its second bar.
    pub place: Range<usize>,
    /// The bytes of its words, without the white space around them.
    pub words: Range<usize>,
}

/// The cells of a row.
pub(crate) fn cells(row: &str) -> Vec<Cell> {
    let bytes = row.as_bytes();
    let is_blank = |c: &u8| matches!(c, b' ' | b'\t');
    let end = bytes.len() - bytes.iter().rev().take_while(|c| is_blank(c)).count();
    let start = bytes.iter().take_while(|c| is_blank(c)).count().min(end);
    let mut cells = Vec::new();
    // `start` is the bar before the cell, if there is one, and `from` is its first byte.
    let mut start = start;
    let mut from = start + usize::from(bytes.get(start) == Some(&b'|'));
    let mut add = |start: usize, from: usize, to: usize| {
        let cell = &bytes[from..to];
        let before = cell.iter().take_while(|c| is_blank(c)).count();
        let after = cell[before..]
            .iter()
            .rev()
            .take_while(|c| is_blank(c))
            .count();
        cells.push(Cell {
            place: start..to,
            words: from + before..to - after,
        });
    };
    let mut at = from;
    while at < end {
        match bytes[at] {
            b'\\' => at += 1,
            b'|' => {
                add(start, from, at);
                (start, from) = (at, at + 1);
            }
            _ => {}
        }
        at += 1;
    }
    if from < end {
        add(start, from, end);
    } else if let Some(last) = cells.last_mut() {
        last.place.end = end;
    }
    cells
}

/// The alignment of each column, if `row` is the row below a header.
pub(crate) fn delimiters(row: &str) -> Option<Vec<Align>> {
    let valid = row
        .bytes()
        .all(|c| matches!(c, b'|' | b':' | b'-' | b' ' | b'\t'));
    if !valid || !row.contains(['|', ':']) {
        return None;
    }
    let columns: Option<Vec<Align>> = cells(row)
        .into_iter()
        .map(|cell| {
            let cell = &row[cell.words];
            let after_left = cell.strip_prefix(':');
            let dashes = after_left.unwrap_or(cell);
            let before_right = dashes.strip_suffix(':');
            let dashes = before_right.unwrap_or(dashes);
            if dashes.is_empty() || !dashes.bytes().all(|c| c == b'-') {
                return None;
            }
            Some(match (after_left, before_right) {
                (None, None) => Align::None,
                (Some(_), None) => Align::Left,
                (None, Some(_)) => Align::Right,
                (Some(_), Some(_)) => Align::Center,
            })
        })
        .collect();
    columns.filter(|columns| !columns.is_empty())
}

/// The words of a cell. A `\|` in it is a `|`, also in code.
pub(crate) fn words(cell: &str, at: usize) -> Content {
    let mut content = Content::default();
    let mut from = 0;
    for (bar, _) in cell.match_indices("\\|") {
        content.push(&cell[from..bar], at + from);
        from = bar + 1;
    }
    content.push(&cell[from..], at + from);
    content
}
