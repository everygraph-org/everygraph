// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The texts of a map (§ 3.3, § 3.4): the name of a node in a tile, the short form that a
//! label has, and the width of a line in the viewer.

mod table;

use table::{INTER, MONO};

/// The most bytes of a name in a tile, and the most characters of a line.
pub(super) const NAME: usize = 128;
const LINE: usize = 24;
/// The size of a label's text in pixels.
const PX: u32 = 12;
/// The parts of a pixel that a width counts.
pub(super) const PARTS: u32 = 16;

/// Cuts `name` to [`NAME`] bytes: after its last whole character within 125, and `…`.
pub(super) fn cut(name: &mut String) {
    if name.len() > NAME {
        name.truncate(name.floor_char_boundary(NAME - '…'.len_utf8()));
        name.push('…');
    }
}

/// The short form of `name`: its first 23 characters without the spaces that end them, and
/// `…`; of a name without a space the first 6, `…` and the last 4.
pub(super) fn short(name: &str) -> String {
    let count = name.chars().count();
    if count <= LINE {
        return name.to_owned();
    }
    let part = |from, len| name.chars().skip(from).take(len).collect::<String>();
    if name.contains(' ') {
        let first = part(0, LINE - 1);
        format!("{}…", first.trim_end_matches(' '))
    } else {
        format!("{}…{}", part(0, 6), part(count - 4, 4))
    }
}

/// The count of a region: digits, with a comma before each group of three.
pub(super) fn count(nodes: u64) -> String {
    let digits = nodes.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// The width of the line `text`, of at most [`LINE`] characters, in sixteenths of a pixel,
/// rounded up: in the font of names, and in that of numbers and identifiers when it may be one,
/// with a digit and without a space. It is at least a pixel for each byte.
#[allow(clippy::cast_possible_truncation)] // A line has at most 96 bytes.
pub(super) fn width(text: &str) -> u16 {
    let inter: u32 = text.chars().map(advance).sum();
    let number = text.contains(|c: char| c.is_ascii_digit()) && !text.contains(' ');
    let mono = if number {
        MONO * text.chars().count() as u32
    } else {
        0
    };
    let drawn = (inter.max(mono) * PX * PARTS).div_ceil(1000);
    u16::try_from(drawn.max(text.len() as u32 * PARTS)).unwrap_or(u16::MAX)
}

/// The width of `c` in the font of names, in thousandths of its size. A character that the
/// font has not is drawn in a font of the system: the size stands for its width.
fn advance(c: char) -> u32 {
    let c = u32::from(c);
    let run = INTER.partition_point(|&(first, _)| first <= c);
    let known = run.checked_sub(1).and_then(|run| {
        let (first, widths) = INTER[run];
        widths.get((c - first) as usize)
    });
    known.map_or(1000, |&w| w.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_cut_at_a_character_and_a_line_keeps_what_tells_it_apart() {
        let cut_of = |name: &str| {
            let mut name = name.to_owned();
            cut(&mut name);
            name
        };
        assert_eq!(cut_of(&"a".repeat(128)), "a".repeat(128));
        assert_eq!(cut_of(&"a".repeat(129)), "a".repeat(125) + "…");
        // Characters of two bytes: 125 is inside one.
        assert_eq!(cut_of(&"ß".repeat(65)), "ß".repeat(62) + "…");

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

    #[test]
    fn a_count_has_a_comma_before_each_group_of_three() {
        let texts = [0, 7, 999, 1000, 123_456, 1_234_567].map(count);
        assert_eq!(texts, ["0", "7", "999", "1,000", "123,456", "1,234,567"]);
    }

    /// Widths measured in the viewer's font by a browser are in the tests of the builder; here,
    /// which rule gives the width.
    #[test]
    fn a_width_is_of_the_wider_font_and_at_least_the_bytes() {
        let px = |text| f64::from(width(text)) / f64::from(PARTS);
        // 600 thousandths a character for a number: 12 · 0.6 · 7 = 50.4, rounded up.
        assert_eq!(px("1234567"), 50.4375);
        // With a space, it is a text.
        assert!(px("123 567") < 50.0);
        assert!(px("WWWWWWW") > 80.0);
        assert!(px("iiiiiii") < 25.0);
        // A character that the font has not, and one of four bytes.
        assert_eq!(px("字"), 12.0);
        assert_eq!(px("\u{10_FFFF}\u{10_FFFF}"), 24.0);
        assert_eq!(width(""), 0);
        // Two characters that the font has without a width have a pixel for each of 6 bytes.
        assert_eq!(px("\u{200B}\u{200B}"), 6.0);
    }

    /// The viewer draws no line wider than it was counted here. Its own count is held to this list
    /// too (`viewer/tests/unit/room.test.ts`): each text, and its width in sixteenths of a pixel.
    #[test]
    fn the_list_that_the_viewer_counts_by_has_the_widths_of_the_builder() {
        let list = include_str!("../../../../viewer/tests/shared/widths.json");
        let list: Vec<(String, u16)> = serde_json::from_str(list).unwrap();
        let counted: Vec<(String, u16)> = list.iter().map(|(t, _)| (t.clone(), width(t))).collect();
        assert!(list.len() > 20);
        assert_eq!(
            list,
            counted,
            "{}",
            serde_json::to_string(&counted).unwrap()
        );
    }
}
