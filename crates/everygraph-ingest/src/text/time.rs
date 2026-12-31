// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Times: a number as it is written, a number since 1970, or ISO 8601.

use std::fmt::Display;

use super::parse::decimal;
use super::{ProblemKind, TimeUnit, Times};

/// What a time field holds, by its form alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Written {
    /// A whole number.
    Whole,
    /// A number with a point.
    Fraction,
    /// An ISO 8601 date or time.
    Date,
}

/// The form of a time field; `None` when it has none of them.
pub(super) fn written(b: &[u8]) -> Option<Written> {
    match number(b) {
        Some(Number { fraction: None, .. }) => Some(Written::Whole),
        Some(_) => Some(Written::Fraction),
        None => iso(b).map(|_| Written::Date),
    }
}

/// Parses a time field of a column read as `times`.
pub(super) fn parse(b: &[u8], times: Times) -> Result<i64, ProblemKind> {
    if b.is_empty() {
        return Err(ProblemKind::Empty);
    }
    if let Times::As(format) = times {
        return format.read(b).ok_or(ProblemKind::NotATime);
    }
    match (number(b), times) {
        (Some(number), Times::Numbers) => {
            if number.fraction.is_some() {
                return Err(ProblemKind::FractionOfTime);
            }
            let magnitude = decimal(number.whole).map_err(|_| ProblemKind::TimeOutsideI64)?;
            let value = if number.negative {
                0_i64.checked_sub_unsigned(magnitude)
            } else {
                i64::try_from(magnitude).ok()
            };
            value.ok_or(ProblemKind::TimeOutsideI64)
        }
        (Some(number), Times::Since1970(unit)) => since_1970(number, unit),
        (Some(_), Times::Dates) => Err(ProblemKind::NumberAmongDates),
        (None, Times::Dates) => iso(b).ok_or(ProblemKind::NotATime),
        (Some(_), Times::As(_)) => Err(ProblemKind::NotATime),
        (None, _) => Err(match iso(b) {
            Some(_) => ProblemKind::DateAmongNumbers,
            None => ProblemKind::NotATime,
        }),
    }
}

/// The digits after a point that are kept of a time read as `times`: up to a microsecond, or
/// a nanosecond of these; none of a number in a unit of its own, which has none.
const fn places(times: Times) -> usize {
    match times {
        Times::Numbers => 0,
        Times::Dates | Times::As(_) => 6,
        Times::Since1970(unit) => unit.scale().1,
    }
}

/// Whether `b`, a valid time of a column read as `times`, has a digit beyond those kept.
pub(super) fn is_truncated(b: &[u8], times: Times) -> bool {
    if let Times::As(format) = times {
        return format.is_truncated(b);
    }
    let point = b.iter().position(|b| matches!(b, b'.' | b','));
    point.is_some_and(|point| {
        let digits = b[point + 1..].iter().take_while(|b| b.is_ascii_digit());
        digits.skip(places(times)).any(|&b| b != b'0')
    })
}

/// A floating-point time of `unit`, and whether a digit of it is dropped: a whole number is
/// itself, and one with a fraction is the shortest decimal number that reads as `value`, in 32
/// or in 64 bits as it is, which is what a text has for it. `None` when it is too far from
/// 1970, or no number.
pub(crate) fn of_float(
    value: impl Display + Into<f64> + Copy,
    unit: TimeUnit,
) -> Option<(i64, bool)> {
    let exact: f64 = value.into();
    let text = if exact.fract() == 0.0 {
        format!("{exact:.0}")
    } else {
        value.to_string()
    };
    let time = since_1970(number(text.as_bytes())?, unit).ok()?;
    Some((time, is_truncated(text.as_bytes(), Times::Since1970(unit))))
}

/// A decimal number as it is written.
struct Number<'a> {
    negative: bool,
    /// Its digits before a point, one at the least.
    whole: &'a [u8],
    /// Those after a point, when it has one.
    fraction: Option<&'a [u8]>,
}

fn number(b: &[u8]) -> Option<Number<'_>> {
    let digits = b.strip_prefix(b"-");
    let (negative, digits) = (digits.is_some(), digits.unwrap_or(b));
    let (whole, fraction) = match digits.iter().position(|&c| !c.is_ascii_digit()) {
        Some(k) if digits[k] == b'.' => (&digits[..k], Some(&digits[k + 1..])),
        Some(_) => return None,
        None => (digits, None),
    };
    let digits_only = fraction.is_none_or(|f| f.iter().all(u8::is_ascii_digit));
    (!whole.is_empty() && digits_only).then_some(Number {
        negative,
        whole,
        fraction,
    })
}

/// A number of `unit` in microseconds, or in nanoseconds when it is of those. Digits beyond
/// that are dropped.
fn since_1970(number: Number<'_>, unit: TimeUnit) -> Result<i64, ProblemKind> {
    let (scale, places) = unit.scale();
    let whole = decimal(number.whole).map_err(|_| ProblemKind::TimeOutOfRange)?;
    let fraction = number.fraction.unwrap_or_default();
    let mut part = 0_i64;
    for k in 0..places {
        let digit = fraction.get(k).map_or(0, |&c| c - b'0');
        part = part * 10 + i64::from(digit);
    }
    let value = i64::try_from(whole)
        .ok()
        .and_then(|w| w.checked_mul(scale))
        .and_then(|w| w.checked_add(part))
        .ok_or(ProblemKind::TimeOutOfRange)?;
    Ok(if number.negative { -value } else { value })
}

/// `n` ASCII digits at the start of `b`.
fn digits(b: &[u8], n: usize) -> Option<i64> {
    let field = b.get(..n)?;
    field.iter().try_fold(0_i64, |acc, &c| {
        c.is_ascii_digit().then(|| acc * 10 + i64::from(c - b'0'))
    })
}

/// The microseconds since 1970-01-01T00:00:00Z of `YYYY-MM-DD`, optionally followed by `T`
/// (or a space) and `hh:mm[:ss[.f…]]`, and then optionally by `Z` or an offset
/// `±hh[[:]mm]`. Without an offset the time is UTC. Digits beyond a microsecond are dropped.
fn iso(b: &[u8]) -> Option<i64> {
    let year = digits(b, 4)?;
    let month = digits(b.get(5..)?, 2)?;
    let day = digits(b.get(8..)?, 2)?;
    if b[4] != b'-' || b[7] != b'-' || !(1..=12).contains(&month) {
        return None;
    }
    if day < 1 || day > days_in_month(year, month) {
        return None;
    }
    let mut seconds = days_from_civil(year, month, day) * 86_400;
    let mut micros = 0;
    let mut rest = &b[10..];
    if let Some((&sep, time)) = rest.split_first() {
        if !matches!(sep, b'T' | b't' | b' ') {
            return None;
        }
        let hour = digits(time, 2)?;
        let minute = digits(time.get(3..)?, 2)?;
        if time[2] != b':' || hour > 23 || minute > 59 {
            return None;
        }
        rest = &time[5..];
        let mut second = 0;
        if rest.first() == Some(&b':') {
            second = digits(rest.get(1..)?, 2)?;
            if second > 60 {
                return None;
            }
            rest = &rest[3..];
            if let Some(fraction) = rest.strip_prefix(b".").or_else(|| rest.strip_prefix(b",")) {
                let n = fraction.iter().take_while(|c| c.is_ascii_digit()).count();
                if n == 0 {
                    return None;
                }
                for k in 0..6 {
                    micros = micros * 10
                        + fraction
                            .get(k)
                            .filter(|_| k < n)
                            .map_or(0, |&c| i64::from(c - b'0'));
                }
                rest = &fraction[n..];
            }
        }
        seconds += hour * 3600 + minute * 60 + second;
        seconds -= offset(rest)?;
    }
    Some(seconds * 1_000_000 + micros)
}

/// The nanoseconds since 1970-01-01T00:00:00Z of a date or time in ISO 8601 ([`iso`]); `None` where
/// it has a digit beyond them.
pub(crate) fn moment(b: &[u8]) -> Option<i128> {
    let micros = iso(b)?;
    let point = b.iter().position(|b| matches!(b, b'.' | b','));
    let fraction = point.map_or(&[][..], |point| &b[point + 1..]);
    let digits = fraction.iter().take_while(|b| b.is_ascii_digit());
    let mut beyond = digits.skip(6).map(|b| i128::from(b - b'0'));
    let nanos = (0..3).fold(0, |nanos, _| nanos * 10 + beyond.next().unwrap_or(0));
    beyond
        .all(|digit| digit == 0)
        .then(|| i128::from(micros) * 1000 + nanos)
}

/// Seconds east of UTC of `Z`, `±hh`, `±hhmm` or `±hh:mm`; nothing means UTC.
pub(super) fn offset(b: &[u8]) -> Option<i64> {
    let (sign, rest) = match b.split_first() {
        None => return Some(0),
        Some((b'Z' | b'z', [])) => return Some(0),
        Some((b'+', rest)) => (1, rest),
        Some((b'-', rest)) => (-1, rest),
        Some(_) => return None,
    };
    let hours = digits(rest, 2)?;
    let minutes = match &rest[2..] {
        [] => 0,
        [b':', m @ ..] | m if m.len() == 2 => digits(m, 2)?,
        _ => return None,
    };
    (hours <= 23 && minutes <= 59).then_some(sign * (hours * 3600 + minutes * 60))
}

const fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

pub(super) const fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1970-01-01 to a date of the proleptic Gregorian calendar (H. Hinnant,
/// "chrono-compatible low-level date algorithms").
pub(super) const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use Times::{Dates, Numbers, Since1970};

    const SEC: Times = Since1970(TimeUnit::Seconds);
    const MS: Times = Since1970(TimeUnit::Milliseconds);
    const US: Times = Since1970(TimeUnit::Microseconds);
    const NS: Times = Since1970(TimeUnit::Nanoseconds);

    const S: i64 = 1_000_000;

    /// Fields with a known reading: numbers as they are written, and in each unit, with
    /// digits beyond a microsecond dropped, the ends of the range, and ISO forms the
    /// property below does not write (a leap second, a comma, seven digits, an offset of
    /// hours only), and the last days of short months.
    #[test]
    fn a_field_reads_as_its_time_or_its_problem() {
        let iso = 1_709_377_475 * S;
        let far = Err(ProblemKind::TimeOutOfRange);
        for (text, times, expected) in [
            ("19000000", Numbers, Ok(19_000_000)),
            ("-5", Numbers, Ok(-5)),
            ("-9223372036854775808", Numbers, Ok(i64::MIN)),
            (
                "9223372036854775808",
                Numbers,
                Err(ProblemKind::TimeOutsideI64),
            ),
            (
                "99999999999999999999",
                Numbers,
                Err(ProblemKind::TimeOutsideI64),
            ),
            ("1.0", Numbers, Err(ProblemKind::FractionOfTime)),
            ("2024-03-02", Numbers, Err(ProblemKind::DateAmongNumbers)),
            ("2024-03", Numbers, Err(ProblemKind::NotATime)),
            ("", Numbers, Err(ProblemKind::Empty)),
            ("0", SEC, Ok(0)),
            ("1700000000", SEC, Ok(1_700_000_000 * S)),
            ("1289241911.72836", SEC, Ok(1_289_241_911_728_360)),
            ("-1.5", SEC, Ok(-1_500_000)),
            ("1.0000019", SEC, Ok(1_000_001)),
            ("1.", SEC, Ok(S)),
            ("1700000000123", MS, Ok(1_700_000_000_123_000)),
            ("12.5", MS, Ok(12_500)),
            ("7", US, Ok(7)),
            ("9223372036854775807", US, Ok(i64::MAX)),
            ("1764547200123456789", NS, Ok(1_764_547_200_123_456_789)),
            ("7.9", NS, Ok(7)),
            // 2^63 µs is about 292,000 years.
            ("9300000000000", SEC, far),
            ("99999999999999999999", SEC, far),
            ("", SEC, Err(ProblemKind::Empty)),
            (".5", SEC, Err(ProblemKind::NotATime)),
            ("1.2.3", SEC, Err(ProblemKind::NotATime)),
            ("-", SEC, Err(ProblemKind::NotATime)),
            ("2024-03-02", MS, Err(ProblemKind::DateAmongNumbers)),
            ("1700000000", Dates, Err(ProblemKind::NumberAmongDates)),
            ("1.5", Dates, Err(ProblemKind::NumberAmongDates)),
            ("2024-03-02T11:04:35,1234567", Dates, Ok(iso + 123_456)),
            ("2024-03-02T13:04:35+02", Dates, Ok(iso)),
            ("2024-03-02t11:04:35z", Dates, Ok(iso)),
            ("2016-12-31T23:59:60Z", Dates, Ok(1_483_228_800 * S)),
            ("0000-03-01", Dates, Ok(-62_162_035_200 * S)),
            ("2000-02-29", Dates, Ok(951_782_400 * S)),
            ("2024-02-29", Dates, Ok(1_709_164_800 * S)),
            ("2024-04-30", Dates, Ok(1_714_435_200 * S)),
        ] {
            assert_eq!(parse(text.as_bytes(), times), expected, "{text}");
        }
    }

    #[test]
    fn malformed_iso_is_not_a_time() {
        for bad in [
            "2024-13-01",
            "2024-00-01",
            "2024-02-30",
            "2024-04-31",
            "2024-03x02",
            "2024-03-02T11:04:61",
            "2024-03-02T11:04:35+01:60",
            "2024-03-02T11:04:35+24",
            "2024-03-02T11:04:35+01:00:",
            "1900-02-29",
            "2001-02-29",
            "2024-3-02",
            "2024/03/02",
            "2024-03-02T",
            "2024-03-02T24:00",
            "2024-03-02T11:60",
            "2024-03-02T11-04",
            "2024-03-02T11:04:35.",
            "2024-03-02T11:04:35Q",
            "2024-03-02T11:04:35+1",
            "2024-03-02T11:04:35+01:0",
            "2024-03-02Z",
            "n/a",
        ] {
            assert_eq!(
                parse(bad.as_bytes(), Dates),
                Err(ProblemKind::NotATime),
                "{bad}"
            );
        }
    }

    fn leap(year: i64) -> bool {
        year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
    }

    /// The days of each month of `year`: a source of truth apart from
    /// [`days_in_month`].
    fn month_days(year: i64) -> [i64; 12] {
        let february = if leap(year) { 29 } else { 28 };
        [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    }

    /// Days from 1970-01-01, counted a year and a month at a time: a source of truth
    /// apart from [`days_from_civil`].
    fn days_counted(year: i64, month: i64, day: i64) -> i64 {
        let year_days = |y: i64| if leap(y) { 366 } else { 365 };
        let years: i64 = if year >= 1970 {
            (1970..year).map(year_days).sum()
        } else {
            -(year..1970).map(year_days).sum::<i64>()
        };
        let months: i64 = month_days(year)[..usize::try_from(month - 1).unwrap()]
            .iter()
            .sum();
        years + months + day - 1
    }

    proptest! {
        #![proptest_config(everygraph_oracle::strategies::config(256))]

        /// An ISO time of any day of years 0 to 9999, in each form the reader takes,
        /// is the microseconds since the epoch that a count of the days gives.
        #[test]
        fn an_iso_time_is_the_microseconds_a_count_of_the_days_gives(
            // Century years and the ends of months half the time: the leap rules.
            year in prop_oneof![0_i64..=9999, (0_i64..100).prop_map(|c| c * 100)],
            month in prop_oneof![1_i64..=12, Just(2)],
            day in prop_oneof![1_i64..=31, 28_i64..=31],
            time in (0_i64..24, 0_i64..60, 0_i64..60, 0_i64..S),
            offset in (any::<bool>(), 0_i64..=23, 0_i64..60),
            form in 0_u8..6,
        ) {
            let day = day.min(month_days(year)[usize::try_from(month - 1).unwrap()]);
            let (hour, minute, second, micros) = time;
            let (west, hours, minutes) = offset;
            let (sign, east) = if west { ('-', -1) } else { ('+', 1) };
            let east = east * (hours * 3600 + minutes * 60);
            let date = format!("{year:04}-{month:02}-{day:02}");
            let (text, seconds, micros) = match form {
                0 => (date, 0, 0),
                1 => (format!("{date}T{hour:02}:{minute:02}"), hour * 3600 + minute * 60, 0),
                2 => (
                    format!("{date} {hour:02}:{minute:02}:{second:02}Z"),
                    hour * 3600 + minute * 60 + second,
                    0,
                ),
                3 => (
                    format!("{date}T{hour:02}:{minute:02}:{second:02}.{micros:06}"),
                    hour * 3600 + minute * 60 + second,
                    micros,
                ),
                4 => (
                    format!("{date}T{hour:02}:{minute:02}:{second:02}{sign}{hours:02}:{minutes:02}"),
                    hour * 3600 + minute * 60 + second - east,
                    0,
                ),
                _ => (
                    format!("{date}T{hour:02}:{minute:02}:{second:02}.{micros:06}{sign}{hours:02}{minutes:02}"),
                    hour * 3600 + minute * 60 + second - east,
                    micros,
                ),
            };
            let expected = (days_counted(year, month, day) * 86_400 + seconds) * S + micros;
            prop_assert_eq!(parse(text.as_bytes(), Dates), Ok(expected), "{}", text);
        }
    }
}
