//! Putting a playlist's songs in a new order, as Edit order saves it.
//!
//! The user drags songs about on the page, which changes nothing until
//! Save. Save then sends YouTube Music only the moves it needs: each song
//! that has to move goes just before the song that follows it in the new
//! order, or to the end. Songs are named by their place in the playlist
//! (`setVideoId`), so a song in it twice moves as the copy dragged.

/// One move: the song (its place, `setVideoId`) and the song it goes
/// before, None for the end of the playlist.
pub type Move = (String, Option<String>);

/// The fewest moves that turn `before` into `after`, in the order to send
/// them. Both hold the same places; any in only one of them is left out.
///
/// The songs that keep their order among themselves (the longest run of
/// them still in order) stay where they are. The rest are placed from the
/// end of the new order back, each before the song after it, which is
/// already where it belongs by then.
pub fn moves(before: &[String], after: &[String]) -> Vec<Move> {
    let after: Vec<&String> = after.iter().filter(|s| before.contains(s)).collect();
    let was: Vec<usize> = after.iter().filter_map(|s| before.iter().position(|b| b == *s)).collect();
    let keep = longest_rising(&was);
    let mut out = Vec::new();
    for i in (0..after.len()).rev() {
        if keep[i] {
            continue;
        }
        out.push((after[i].clone(), after.get(i + 1).map(|s| (*s).clone())));
    }
    out
}

/// Which items make up the longest rising run of `xs`.
fn longest_rising(xs: &[usize]) -> Vec<bool> {
    let n = xs.len();
    // For each item, the longest run ending at it and the item before it.
    let mut len = vec![1usize; n];
    let mut prev = vec![usize::MAX; n];
    for i in 0..n {
        for j in 0..i {
            if xs[j] < xs[i] && len[j] + 1 > len[i] {
                len[i] = len[j] + 1;
                prev[i] = j;
            }
        }
    }
    let mut keep = vec![false; n];
    let Some(mut at) = (0..n).max_by_key(|&i| (len[i], std::cmp::Reverse(i))) else {
        return keep;
    };
    loop {
        keep[at] = true;
        if prev[at] == usize::MAX {
            break;
        }
        at = prev[at];
    }
    keep
}

/// Edit order as it stands after the drags so far, each a song dragged
/// from one place to another (from 0), oldest first. Undo drops the last.
#[derive(Debug, Clone, PartialEq)]
pub struct Drags {
    /// The song now at each place, by its place when editing began.
    pub order: Vec<usize>,
    /// For each place: the song's place when editing began, when it is a
    /// song the user dragged and it isn't back there. The row shows "was N".
    pub was: Vec<Option<usize>>,
    /// How many songs show "was N": "3 songs moved".
    pub moved: usize,
}

/// `count` songs after `drags`. A drag from or to a place past the end is
/// skipped.
pub fn after_drags(count: usize, drags: &[(usize, usize)]) -> Drags {
    let mut order: Vec<usize> = (0..count).collect();
    let mut dragged = vec![false; count];
    for &(from, to) in drags {
        if from >= count || to >= count || from == to {
            continue;
        }
        let song = order.remove(from);
        order.insert(to, song);
        dragged[song] = true;
    }
    let was: Vec<Option<usize>> = order
        .iter()
        .enumerate()
        .map(|(at, &song)| (dragged[song] && song != at).then_some(song))
        .collect();
    let moved = was.iter().flatten().count();
    Drags { order, was, moved }
}

/// `list` with the moves made, as YouTube Music makes them, for checking.
pub fn apply(list: &[String], moves: &[Move]) -> Vec<String> {
    let mut list = list.to_vec();
    for (song, before) in moves {
        let Some(at) = list.iter().position(|s| s == song) else { continue };
        let song = list.remove(at);
        match before.as_ref().and_then(|b| list.iter().position(|s| s == b)) {
            Some(to) => list.insert(to, song),
            None => list.push(song),
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(s: &str) -> Vec<String> {
        s.chars().map(|c| c.to_string()).collect()
    }

    fn check(from: &str, to: &str, count: usize) {
        let (a, b) = (ids(from), ids(to));
        let m = moves(&a, &b);
        assert_eq!(apply(&a, &m), b, "{from} -> {to}: {m:?}");
        assert_eq!(m.len(), count, "{from} -> {to}: {m:?}");
    }

    #[test]
    fn nothing_moved_sends_nothing() {
        check("abcde", "abcde", 0);
        check("", "", 0);
    }

    #[test]
    fn one_song_dragged_is_one_move() {
        check("abcde", "acdbe", 1);
        check("abcde", "eabcd", 1);
        check("abcde", "bcdea", 1);
        check("abcde", "abdce", 1);
    }

    #[test]
    fn several_moves_land_in_order() {
        check("abcdef", "fedcba", 5);
        check("abcdef", "badcfe", 3);
        check("abcdefgh", "cabdhefg", 2);
    }

    #[test]
    fn every_order_of_five_comes_out_right() {
        let base = ids("abcde");
        let mut perm = base.clone();
        // Heap's algorithm, over all 120 orders.
        fn go(k: usize, p: &mut Vec<String>, base: &[String]) {
            if k == 1 {
                let m = moves(base, p);
                assert_eq!(apply(base, &m), *p);
                return;
            }
            for i in 0..k {
                go(k - 1, p, base);
                if k % 2 == 0 { p.swap(i, k - 1) } else { p.swap(0, k - 1) }
            }
        }
        go(5, &mut perm, &base);
    }

    #[test]
    fn only_dragged_songs_show_where_they_were() {
        // Song 3 (from 0) dragged up to place 1: the two it passed shift
        // down but weren't dragged, so only it says "was".
        let d = after_drags(5, &[(3, 1)]);
        assert_eq!(d.order, vec![0, 3, 1, 2, 4]);
        assert_eq!(d.was, vec![None, Some(3), None, None, None]);
        assert_eq!(d.moved, 1);
        // Dragged back where it was: nothing moved.
        let d = after_drags(5, &[(3, 1), (1, 3)]);
        assert_eq!(d.order, vec![0, 1, 2, 3, 4]);
        assert_eq!(d.moved, 0);
        // Out of range is skipped.
        assert_eq!(after_drags(2, &[(5, 0)]).moved, 0);
    }

    #[test]
    fn places_in_only_one_list_are_left_out() {
        let m = moves(&ids("abcd"), &ids("dxabc"));
        assert_eq!(m, vec![("d".to_string(), Some("a".to_string()))]);
    }
}
