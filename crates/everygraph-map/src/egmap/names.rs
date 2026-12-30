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
fn cut_to(name: &mut String, most: usize) {
    if name.len() > most {
        name.truncate(name.floor_char_boundary(most - '…'.len_utf8()));
        name.push('…');
    }
}

/// The name of at most `most` bytes that `text` gives, cut as [`cut_to`] says; `None` where it is
/// not UTF-8. Of a longer text only as much is read, however long it is.
pub(crate) fn cut_from(text: &[u8], most: usize) -> Option<String> {
    // A whole character more than the name may have, for the cut.
    let start = &text[..text.len().min(most + 4)];
    let whole = match std::str::from_utf8(start) {
        Err(e) if e.error_len().is_none() && start.len() < text.len() => e.valid_up_to(),
        _ => start.len(),
    };
    let mut name = std::str::from_utf8(&start[..whole]).ok()?.to_owned();
    cut_to(&mut name, most);
    Some(name)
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

    /// A name has the same cost whatever the length of the text: a byte that is not UTF-8 is met
    /// where the name would have it, and never past that.
    #[test]
    fn a_name_reads_no_more_of_a_text_than_it_has() {
        for character in ["a", "ß", "€", "😀"] {
            for most in 120..124 {
                for count in 0..200 {
                    let text = character.repeat(count);
                    let mut name = text.clone();
                    cut_to(&mut name, most);
                    assert_eq!(cut_from(text.as_bytes(), most), Some(name));
                }
                let mut text = character.repeat(200).into_bytes();
                let name = cut_from(&text, most);
                let read = (0..text.len()).filter(|&at| {
                    let own = std::mem::replace(&mut text[at], 0xFF);
                    let made = cut_from(&text, most);
                    text[at] = own;
                    assert!(made.is_none() || made == name);
                    made.is_none()
                });
                let read = read.count();
                assert!((most - 3..=most + 4).contains(&read), "{read} of {most}");
                // A text that ends inside a character is none.
                if character.len() > 1 {
                    text.truncate(60 / character.len() * character.len() + 1);
                    assert_eq!(cut_from(&text, most), None);
                }
            }
        }
    }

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
