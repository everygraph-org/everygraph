// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The names in the tiles: that of a node (§ 3.3), and the short form that a label has (§ 3.4).

/// The most bytes of the name of a node.
const BYTES: usize = 120;
/// The most characters of a name on the map.
const CHARS: usize = 24;

/// Cuts the name of a node to [`BYTES`].
pub(crate) fn cut(name: &mut String) {
    cut_to(name, BYTES);
}

/// Cuts `name` where it has more than `most` bytes: after its last whole character that leaves
/// room for the `…` after it.
pub(crate) fn cut_to(name: &mut String, most: usize) {
    if name.len() > most {
        name.truncate(name.floor_char_boundary(most - '…'.len_utf8()));
        name.push('…');
    }
}

/// The short form of `name`: its first 23 characters without the spaces that end them, and
/// `…`; of a name without a space the first 6, `…` and the last 4.
pub(crate) fn short(name: &str) -> String {
    let count = name.chars().count();
    if count <= CHARS {
        return name.to_owned();
    }
    let part = |from, len| name.chars().skip(from).take(len).collect::<String>();
    if name.contains(' ') {
        let first = part(0, CHARS - 1);
        format!("{}…", first.trim_end_matches(' '))
    } else {
        format!("{}…{}", part(0, 6), part(count - 4, 4))
    }
}

/// Whether `name` is one that a node may have in a tile.
pub(super) fn is_cut(name: &str) -> bool {
    name.len() <= BYTES
}

/// Whether `name` is one that a region may have there.
pub(super) fn is_short(name: &str) -> bool {
    name.chars().count() <= CHARS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_cut_at_a_character_and_a_short_one_keeps_what_tells_it_apart() {
        let cut_of = |name: &str| {
            let mut name = name.to_owned();
            cut(&mut name);
            name
        };
        assert_eq!(cut_of(&"a".repeat(120)), "a".repeat(120));
        assert_eq!(cut_of(&"a".repeat(121)), "a".repeat(117) + "…");
        // Characters of two bytes: 117 is inside one.
        assert_eq!(cut_of(&"ß".repeat(61)), "ß".repeat(58) + "…");

        assert_eq!(
            short("abcdefghijklmnopqrstuvwx"),
            "abcdefghijklmnopqrstuvwx"
        );
        assert_eq!(short("abcdefghijklmnopqrstuvwxy"), "abcdef…vwxy");
        assert_eq!(short("0x9E3779B97F4A7C15F39C"), "0x9E3779B97F4A7C15F39C");
        assert_eq!(
            short("Lista de episódios da série"),
            "Lista de episódios da s…"
        );
        assert_eq!(
            short("Lista de episódios das  n 7"),
            "Lista de episódios das…"
        );
    }
}
