//! Which of a song's lines go on a picture of its lyrics to share.

use std::ops::Range;

/// The most lines on one picture.
pub const MOST: usize = 5;

/// What is picked after a tap on `line`. The lines picked are always side by
/// side: a tap past them takes in the lines between, or starts again there
/// when that is too many, and a tap on either end leaves it out.
pub fn pick(picked: Range<usize>, line: usize) -> Range<usize> {
    let only = line..line + 1;
    if picked.contains(&line) {
        return match picked.len() {
            1 => picked,
            _ if line == picked.start => line + 1..picked.end,
            _ if line + 1 == picked.end => picked.start..line,
            _ => only,
        };
    }
    let reach = picked.start.min(line)..picked.end.max(line + 1);
    if reach.len() <= MOST { reach } else { only }
}

#[cfg(test)]
mod tests {
    use super::pick;

    #[test]
    fn lines_picked_stay_side_by_side() {
        assert_eq!(pick(4..5, 6), 4..7);
        assert_eq!(pick(4..7, 2), 2..7);
        assert_eq!(pick(2..7, 7), 7..8);
        assert_eq!(pick(2..7, 2), 3..7);
        assert_eq!(pick(2..7, 6), 2..6);
        assert_eq!(pick(2..7, 4), 4..5);
        assert_eq!(pick(4..5, 4), 4..5);
    }
}
