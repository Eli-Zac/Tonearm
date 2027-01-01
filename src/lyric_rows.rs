//! The lyrics' rows changed in place. A row keeps its movement, blur and light
//! for as long as it is the same row, so lyrics laid out again (another width,
//! a translation) go on as they were rather than starting over.

use super::*;

/// Where a row goes among the rest: its line, its part of it, and which row of
/// that part it is. A wait's dots come after the line before it.
type Place = (i32, i32, usize);

fn places(rows: impl Iterator<Item = LyricRow>) -> Vec<Place> {
    let mut places: Vec<Place> = Vec::new();
    for row in rows {
        let part = match row.kind {
            1 => 0,
            0 => 1,
            3 => 2,
            4 => 3,
            _ => 4,
        };
        let nth = places.last().filter(|p| (p.0, p.1) == (row.line, part)).map_or(0, |p| p.2 + 1);
        places.push((row.line, part, nth));
    }
    places
}

/// The same but for its blurred pictures.
fn same(a: &LyricRow, b: &LyricRow) -> bool {
    a.text == b.text
        && (a.start, a.end, a.align, a.first, a.cut) == (b.start, b.end, b.align, b.first, b.cut)
        && a.syllables.row_count() == b.syllables.row_count()
        && a.syllables.iter().zip(b.syllables.iter()).all(|(a, b)| a == b)
}

/// Makes `shown` what `rows` are, leaving alone every row that is the same.
/// `redraw`: their size changed, so none keeps its blurred pictures. False
/// when all of them were the same.
pub(crate) fn update(shown: &VecModel<LyricRow>, rows: Vec<LyricRow>, redraw: bool) -> bool {
    let mut before = places(shown.iter());
    let mut at = 0;
    let mut changed = false;
    for (place, row) in places(rows.iter().cloned()).into_iter().zip(rows) {
        while before.get(at).is_some_and(|b| *b < place) {
            before.remove(at);
            shown.remove(at);
            changed = true;
        }
        if before.get(at) != Some(&place) {
            before.insert(at, place);
            shown.insert(at, row);
            changed = true;
        } else if redraw || shown.row_data(at).is_none_or(|was| !same(&was, &row)) {
            shown.set_row_data(at, row);
            changed = true;
        }
        at += 1;
    }
    while shown.row_count() > at {
        shown.remove(at);
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(line: i32, kind: i32, text: &str, first: bool) -> LyricRow {
        LyricRow { line, kind, text: text.into(), first, ..LyricRow::default() }
    }

    fn texts(rows: &VecModel<LyricRow>) -> Vec<String> {
        rows.iter().map(|r| format!("{}/{} {}", r.line, r.kind, r.text)).collect()
    }

    #[test]
    fn rows_that_stay_the_same_are_left_alone() {
        let wide = || vec![row(0, 0, "one two", true), row(0, 2, "", true), row(1, 1, "", false), row(1, 0, "three", true)];
        let narrow = || {
            vec![
                row(0, 0, "one", true),
                row(0, 0, "two", false),
                row(0, 4, "eins zwei", false),
                row(0, 2, "", true),
                row(1, 1, "", false),
                row(1, 0, "three", true),
            ]
        };
        let shown = VecModel::from(wide());
        // The blurred picture stands in for all a row kept is keeping.
        let mut drawn = shown.row_data(3).unwrap();
        drawn.soft_height = 9.0;
        shown.set_row_data(3, drawn);
        for (rows, last) in [(narrow(), 5), (wide(), 3), (narrow(), 5)] {
            let wanted = texts(&VecModel::from(rows.clone()));
            assert!(update(&shown, rows.clone(), false));
            assert!(!update(&shown, rows, false));
            assert_eq!(texts(&shown), wanted);
            assert_eq!(shown.row_data(last).unwrap().soft_height, 9.0);
        }
        update(&shown, narrow(), true);
        assert_eq!(shown.row_data(5).unwrap().soft_height, 0.0);
    }
}
