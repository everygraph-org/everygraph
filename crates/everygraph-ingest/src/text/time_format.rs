// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A time in the form that a caller describes, `%d/%m/%Y %H:%M`, by the codes of `strptime`.

use std::fmt;

use super::time::{days_from_civil, days_in_month, offset};

/// The form of the times of a column.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TimeFormat {
    parts: [Part; Self::MOST],
    len: usize,
}

/// One code of a format, or a byte of text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Text(u8),
    /// Blanks, as many as there are.
    Blanks,
    Code(u8),
}

/// The names of the months in English, of which the first three letters are the short form.
const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// The codes that a format may have.
const CODES: &[u8] = b"dmYyBbHIMSfpz";

/// The forms that dates and times of day have in the tables of several countries, for what a
/// refusal proposes.
const DATES: [&str; 14] = [
    "%d/%m/%Y",
    "%m/%d/%Y",
    "%d.%m.%Y",
    "%d-%m-%Y",
    "%m-%d-%Y",
    "%Y/%m/%d",
    "%Y.%m.%d",
    "%d/%m/%y",
    "%m/%d/%y",
    "%d.%m.%y",
    "%d-%b-%Y",
    "%d %b %Y",
    "%b %d, %Y",
    "%d-%b-%y",
];
const HOURS: [&str; 6] = [
    "",
    " %H:%M",
    " %H:%M:%S",
    ", %H:%M",
    " %I:%M %p",
    " %I:%M:%S %p",
];

impl TimeFormat {
    const MOST: usize = 32;

    /// The format that a caller writes as `text`; `None` when a code is not known or comes
    /// twice, or when a day, a month or a year is missing.
    #[must_use]
    pub fn new(text: &str) -> Option<Self> {
        let mut format = Self {
            parts: [Part::Blanks; Self::MOST],
            len: 0,
        };
        let mut bytes = text.bytes();
        while let Some(b) = bytes.next() {
            let part = match b {
                b'%' => match bytes.next()? {
                    b'%' => Part::Text(b'%'),
                    // The names of the months are read in both forms.
                    b'B' => Part::Code(b'b'),
                    code if CODES.contains(&code) => Part::Code(code),
                    _ => return None,
                },
                b' ' | b'\t' => Part::Blanks,
                b => Part::Text(b),
            };
            if matches!(part, Part::Code(_)) && format.parts().contains(&part) {
                return None;
            }
            *format.parts.get_mut(format.len)? = part;
            format.len += 1;
        }
        let has = |code| format.parts().contains(&Part::Code(code));
        let hour = has(b'H') || has(b'I') && has(b'p');
        let is_date = has(b'd')
            && has(b'm') != has(b'b')
            && has(b'Y') != has(b'y')
            && has(b'I') == has(b'p')
            && !(has(b'H') && has(b'I'))
            && (hour || !has(b'M') && !has(b'z'))
            && (has(b'M') || !has(b'S'))
            && (has(b'S') || !has(b'f'));
        is_date.then_some(format)
    }

    fn parts(&self) -> &[Part] {
        &self.parts[..self.len]
    }

    /// The formats, of those that tables have most, that read every one of `values`.
    #[must_use]
    pub fn that_read(values: &[&[u8]]) -> Vec<Self> {
        // Each has the day and the year in digits.
        let may_be = |value: &&[u8]| value.iter().filter(|b| b.is_ascii_digit()).count() > 2;
        if !values.iter().all(may_be) {
            return Vec::new();
        }
        let formats = DATES
            .iter()
            .flat_map(|date| HOURS.iter().map(move |hour| format!("{date}{hour}")))
            .filter_map(|text| Self::new(&text));
        formats
            .filter(|format| values.iter().all(|value| format.read(value).is_some()))
            .collect()
    }

    /// The microseconds since 1970-01-01T00:00:00Z of the time `b`, in UTC when it has no zone.
    /// Digits beyond a microsecond are dropped.
    #[must_use]
    pub fn read(&self, mut b: &[u8]) -> Option<i64> {
        let (mut year, mut month, mut day) = (0, 0, 0);
        let (mut hour, mut minute, mut second, mut micros) = (0, 0, 0, 0);
        let (mut half, mut east) = (None, 0);
        for &part in self.parts() {
            let code = match part {
                Part::Text(text) => {
                    b = b.strip_prefix(&[text])?;
                    continue;
                }
                Part::Blanks => {
                    let rest = b.trim_ascii_start();
                    if rest.len() == b.len() {
                        return None;
                    }
                    b = rest;
                    continue;
                }
                Part::Code(code) => code,
            };
            match code {
                b'd' => day = number(&mut b, 1, 2)?,
                b'm' => month = number(&mut b, 1, 2)?,
                b'b' => month = month_name(&mut b)?,
                b'Y' => year = number(&mut b, 4, 4)?,
                b'y' => {
                    // As `strptime` has it: 69 to 99 are of the last century.
                    let short = number(&mut b, 2, 2)?;
                    year = short + if short < 69 { 2000 } else { 1900 };
                }
                b'H' => hour = number(&mut b, 1, 2)?,
                b'I' => hour = number(&mut b, 1, 2).filter(|hour| (1..=12).contains(hour))?,
                b'M' => minute = number(&mut b, 2, 2)?,
                b'S' => second = number(&mut b, 2, 2)?,
                b'f' => {
                    let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
                    let (fraction, rest) = b.split_at(digits);
                    fraction.first()?;
                    for k in 0..6 {
                        micros = micros * 10 + fraction.get(k).map_or(0, |c| i64::from(c - b'0'));
                    }
                    b = rest;
                }
                b'p' => {
                    let (word, rest) = b.split_at_checked(2)?;
                    let is = |name: &[u8]| word.eq_ignore_ascii_case(name);
                    half = Some(if is(b"PM") {
                        12
                    } else {
                        is(b"AM").then_some(0)?
                    });
                    b = rest;
                }
                _ => {
                    let end = b.iter().position(|c| *c == b' ').unwrap_or(b.len());
                    let (zone, rest) = b.split_at(end);
                    zone.first()?;
                    east = offset(zone)?;
                    b = rest;
                }
            }
        }
        if let Some(half) = half {
            hour = hour % 12 + half;
        }
        let is_time = b.is_empty()
            && (1..=12).contains(&month)
            && (1..=days_in_month(year, month)).contains(&day)
            && (hour <= 23 && minute <= 59 && second <= 60);
        let days = is_time.then(|| days_from_civil(year, month, day))?;
        let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - east;
        Some(seconds * 1_000_000 + micros)
    }

    /// Whether `b`, a time of this format, has a digit other than 0 beyond a microsecond.
    pub(super) fn is_truncated(&self, b: &[u8]) -> bool {
        let digits = |b: &&[u8]| b.iter().take_while(|c| c.is_ascii_digit()).count() > 6;
        self.parts().contains(&Part::Code(b'f'))
            && (b.split(|c| !c.is_ascii_digit()).filter(digits))
                .any(|fraction| fraction[6..].iter().any(|&c| c != b'0'))
    }
}

/// The number at the start of `b`, of `least` to `most` digits, which are taken from it.
fn number(b: &mut &[u8], least: usize, most: usize) -> Option<i64> {
    let digits = b
        .iter()
        .take(most)
        .take_while(|c| c.is_ascii_digit())
        .count();
    let (number, rest) = b.split_at(digits);
    *b = rest;
    (digits >= least).then(|| number.iter().fold(0, |n, c| n * 10 + i64::from(c - b'0')))
}

/// The month whose name is at the start of `b`, whole or its first three letters.
fn month_name(b: &mut &[u8]) -> Option<i64> {
    let letters = b.iter().take_while(|c| c.is_ascii_alphabetic()).count();
    let (word, rest) = b.split_at(letters);
    *b = rest;
    (1..).zip(MONTHS).find_map(|(month, name)| {
        let name = name.as_bytes();
        let same = word.eq_ignore_ascii_case(name) || word.eq_ignore_ascii_case(&name[..3]);
        same.then_some(month)
    })
}

impl fmt::Display for TimeFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut text = Vec::with_capacity(2 * self.len);
        for part in self.parts() {
            match part {
                Part::Text(b'%') => text.extend(b"%%"),
                Part::Text(b) => text.push(*b),
                Part::Blanks => text.push(b' '),
                Part::Code(code) => text.extend([b'%', *code]),
            }
        }
        f.write_str(&String::from_utf8_lossy(&text))
    }
}

impl fmt::Debug for TimeFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TimeFormat({self})")
    }
}

#[cfg(test)]
mod tests {
    use super::super::Times;
    use super::super::time::parse;
    use super::*;

    /// Each code, read as the ISO form of the same time is.
    #[test]
    fn a_time_of_a_format_is_the_iso_time_that_it_says() {
        for (format, value, iso) in [
            ("%d/%m/%Y", "03/04/2026", "2026-04-03"),
            ("%m/%d/%Y", "3/4/2026", "2026-03-04"),
            ("%d.%m.%y %H:%M", "29.02.24 23:59", "2024-02-29T23:59"),
            ("%y%m%d", "690101", "1969-01-01"),
            ("%Y%m%d", "20260301", "2026-03-01"),
            ("%d %B %Y", "1 march 2026", "2026-03-01"),
            (
                "%b %d, %Y %I:%M %p",
                "Mar 1, 2026  12:05 AM",
                "2026-03-01T00:05",
            ),
            (
                "%m/%d/%Y %I:%M:%S %p",
                "3/1/2026 1:05:09 pm",
                "2026-03-01T13:05:09",
            ),
            ("%d/%m/%Y %I:%M %p", "1/3/2026 12:00 PM", "2026-03-01T12:00"),
            (
                "%d/%m/%Y %H:%M:%S.%f",
                "1/3/2026 1:02:03.5",
                "2026-03-01T01:02:03.5",
            ),
            (
                "%d/%m/%Y %H:%M %z",
                "1/3/2026 1:02 +0530",
                "2026-03-01T01:02+05:30",
            ),
            ("%d%% %m%Y", "1% 032026", "2026-03-01"),
        ] {
            let read = TimeFormat::new(format).unwrap_or_else(|| panic!("{format}"));
            let expected = parse(iso.as_bytes(), Times::Dates).unwrap();
            assert_eq!(
                read.read(value.as_bytes()),
                Some(expected),
                "{value} as {format}"
            );
            assert_eq!(TimeFormat::new(&read.to_string()), Some(read), "{format}");
        }
    }

    #[test]
    fn a_time_that_is_not_of_its_format_is_none() {
        for (format, value) in [
            ("%d/%m/%Y", "13/13/2026"),
            ("%d/%m/%Y", "29/02/2026"),
            ("%d/%m/%Y", "00/01/2026"),
            ("%d/%m/%Y", "1/2/26"),
            ("%d/%m/%Y", "1/2/2026 "),
            ("%d/%m/%Y", "1/2/2026 10:00"),
            ("%d/%m/%Y", "1-2-2026"),
            ("%d %b %Y", "1 mar"),
            ("%d %b %Y", "1 marc 2026"),
            ("%d/%m/%Y %H:%M", "1/2/2026 24:00"),
            ("%d/%m/%Y %H:%M", "1/2/2026 1:60"),
            ("%d/%m/%Y %H:%M", "1/2/202610:00"),
            ("%d/%m/%Y %I:%M %p", "1/2/2026 13:00 PM"),
            ("%d/%m/%Y %I:%M %p", "1/2/2026 1:00 XM"),
            ("%d/%m/%Y %H:%M %z", "1/2/2026 1:00 "),
            ("%d/%m/%Y %H:%M:%S.%f", "1/2/2026 1:00:00."),
            ("%d/%m/%Y", ""),
        ] {
            let read = TimeFormat::new(format).unwrap();
            assert_eq!(read.read(value.as_bytes()), None, "{value} as {format}");
        }
        for format in [
            "",
            "%d/%m",
            "%d/%m/%Q",
            "%d/%m/%Y %",
            "%d/%d/%m/%Y",
            "%d/%m/%b/%Y",
            "%d/%m/%Y/%y",
            "%d/%m/%Y %I:%M",
            "%d/%m/%Y %M",
            "%d/%m/%Y %H %S",
            "%d/%m/%Y %H:%M.%f",
            "%d/%m/%Y %z",
            "%d/%m/%Y -------------------------------",
        ] {
            assert!(TimeFormat::new(format).is_none(), "{format}");
        }
    }

    /// Of a date that two countries read as two days, both; of one that says it, one.
    #[test]
    fn the_formats_that_read_every_value_are_proposed() {
        for (values, formats) in [
            (
                &["03/04/2026", "05/06/2026"][..],
                &["%d/%m/%Y", "%m/%d/%Y"][..],
            ),
            (&["03/04/2026", "25/06/2026"], &["%d/%m/%Y"]),
            (&["1.2.2026 10:00"], &["%d.%m.%Y %H:%M"]),
            (&["1/2/26"], &["%d/%m/%y", "%m/%d/%y"]),
            (&["1-Mar-2026"], &["%d-%b-%Y"]),
            (
                &["1/2/2026 1:00:05 PM"],
                &["%d/%m/%Y %I:%M:%S %p", "%m/%d/%Y %I:%M:%S %p"],
            ),
            (&["soon"], &[]),
        ] {
            let bytes: Vec<&[u8]> = values.iter().map(|v| v.as_bytes()).collect();
            let found = TimeFormat::that_read(&bytes);
            let found: Vec<String> = found.iter().map(ToString::to_string).collect();
            assert_eq!(found, formats, "{values:?}");
        }
    }
}
