// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How near a name is to one that a user gave: what an error offers in place of a name
//! that does not exist.

/// The fewest edits that turn `a` into `b`: a character added, dropped or replaced, or two
/// neighbours exchanged (the optimal string alignment distance).
#[must_use]
pub fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    // From the first `i` characters of `a` to each start of `b`, and the two rows before.
    let mut row: Vec<usize> = (0..=b.len()).collect();
    let mut before = row.clone();
    for i in 1..=a.len() {
        let mut next: Vec<usize> = (i..=i + b.len()).collect();
        for j in 1..=b.len() {
            let replaced = row[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            next[j] = replaced.min(row[j] + 1).min(next[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                next[j] = next[j].min(before[j - 2] + 1);
            }
        }
        before = std::mem::replace(&mut row, next);
    }
    row[b.len()]
}

/// The one of `names` that `asked` was meant to be, the first of the nearest: `None` when
/// each is further than one edit for each three characters of `asked`, so that a name of one
/// or two is meant to be none.
pub fn nearest<'n>(asked: &str, names: impl IntoIterator<Item = &'n str>) -> Option<&'n str> {
    let most = asked.chars().count() / 3;
    let near = names.into_iter().map(|name| (distance(asked, name), name));
    let (edits, name) = near.min_by_key(|&(edits, _)| edits)?;
    (edits <= most).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::{distance, nearest};

    #[test]
    fn the_distance_counts_an_exchange_of_neighbours_as_one_edit() {
        for (a, b, edits) in [
            ("", "", 0),
            ("", "top", 3),
            ("top", "top", 0),
            ("tpo", "top", 1),
            ("pagernk", "pagerank", 1),
            ("page_rank", "pagerank", 1),
            ("poids", "weight", 5),
            ("größe", "grösse", 2),
            ("ca", "abc", 3),
        ] {
            assert_eq!((distance(a, b), distance(b, a)), (edits, edits), "{a} {b}");
        }
    }

    #[test]
    fn a_name_that_is_far_from_each_is_offered_none() {
        let names = ["pagerank", "components", "top"];
        assert_eq!(nearest("pagernk", names), Some("pagerank"));
        assert_eq!(nearest("tpo", names), Some("top"));
        assert_eq!(nearest("frobnicate", names), None);
        for short in ["", "x", "to"] {
            assert_eq!(nearest(short, ["y", "xy", "top"]), None, "{short}");
        }
        assert_eq!(nearest("top", []), None);
    }
}
