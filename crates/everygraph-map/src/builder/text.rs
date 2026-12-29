// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a label says beside a name, in the words of the viewer, and the width of a line there
//! (§ 3.4).

mod table;

use table::{INTER, MONO};

/// The size of a label's text in pixels.
const PX: u32 = 12;
/// The parts of a pixel that a width counts.
pub(super) const PARTS: u32 = 16;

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

/// How many nodes a region has, in words.
pub(super) fn nodes(count: u64) -> String {
    counted(count, "node")
}

/// How many small regions an aggregate stands for: in short, and as the viewer says it where it
/// has room for that.
pub(super) fn groups(merged: u32) -> [String; 2] {
    ["group", "small group"].map(|what| counted(merged.into(), what))
}

fn counted(n: u64, what: &str) -> String {
    let many = if n == 1 { "" } else { "s" };
    format!("{} {what}{many}", count(n))
}

/// The width of the line `text`, of at most 24 characters of a name, in sixteenths of a pixel,
/// rounded up: in the font of names, and in that of numbers and identifiers when it may be one,
/// with a digit and without a space. It is at least a pixel for each byte.
#[allow(clippy::cast_possible_truncation)] // A name has at most 96 bytes.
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

/// The width of the count `text` in the font of numbers, in the same parts.
#[allow(clippy::cast_possible_truncation)] // A count has at most 26 characters.
pub(super) fn count_width(text: &str) -> u16 {
    let drawn = (MONO * text.len() as u32 * PX * PARTS).div_ceil(1000);
    u16::try_from(drawn).unwrap_or(u16::MAX)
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
        // The viewer has the same count (`viewer/tests/unit/room.test.ts`).
        assert_eq!(count_width("54,831 nodes"), 1383);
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
