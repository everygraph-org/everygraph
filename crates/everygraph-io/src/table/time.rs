// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Times as text: ISO 8601, in UTC.

use std::fmt;

pub use arrow_schema::TimeUnit;

const DAY: i64 = 86_400;

/// How a column of times is written: as the counts of its unit since 1970-01-01T00:00:00 UTC in
/// Parquet and Arrow, and as text elsewhere, alike in every row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeForm {
    unit: TimeUnit,
    to: Step,
}

/// What the text of a time ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Day,
    Second,
    /// So many digits after the second.
    Digits(u32),
}

impl TimeForm {
    /// That of a column whose times are `values`, in `unit`: the shortest text that says each of
    /// them whole, a date where every one is the first instant of a day.
    #[must_use]
    pub fn of(unit: TimeUnit, values: impl IntoIterator<Item = i64>) -> Self {
        let step = |value: i64| {
            let (second, left) = split(unit, value);
            if left != 0 {
                let digits = [3, 6].into_iter().find(|&d| left % (NS / ten(d)) == 0);
                Step::Digits(digits.unwrap_or(9))
            } else if second.rem_euclid(DAY) != 0 {
                Step::Second
            } else {
                Step::Day
            }
        };
        let to = values.into_iter().map(step).max().unwrap_or(Step::Day);
        Self { unit, to }
    }

    /// Its unit.
    #[must_use]
    pub const fn unit(self) -> TimeUnit {
        self.unit
    }

    /// The most characters of a text of it, for the years of four digits.
    pub(super) const fn characters(self) -> u64 {
        match self.to {
            Step::Day => 10,
            Step::Second => 20,
            Step::Digits(digits) => 21 + digits as u64,
        }
    }

    /// The time `value`: `2024-03-01`, `2024-03-01T09:30:00Z`, `2024-03-01T09:30:00.250Z`.
    #[must_use]
    pub const fn text(self, value: i64) -> impl fmt::Display {
        Text(self, value)
    }
}

const NS: i64 = 1_000_000_000;

const fn ten(digits: u32) -> i64 {
    10_i64.pow(digits)
}

/// The second of `value` in `unit`, and the nanoseconds after it.
fn split(unit: TimeUnit, value: i64) -> (i64, i64) {
    let of_second = match unit {
        TimeUnit::Second => 1,
        TimeUnit::Millisecond => ten(3),
        TimeUnit::Microsecond => ten(6),
        TimeUnit::Nanosecond => NS,
    };
    let left = value.rem_euclid(of_second);
    (value.div_euclid(of_second), left * (NS / of_second))
}

struct Text(TimeForm, i64);

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let &Self(TimeForm { unit, to }, value) = self;
        let (second, left) = split(unit, value);
        let (days, second) = (second.div_euclid(DAY), second.rem_euclid(DAY));
        // Howard Hinnant's `civil_from_days`.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        write!(f, "{year:04}-{month:02}-{day:02}")?;
        if to == Step::Day {
            return Ok(());
        }
        let (hour, minute, second) = (second / 3600, second / 60 % 60, second % 60);
        write!(f, "T{hour:02}:{minute:02}:{second:02}")?;
        if let Step::Digits(digits) = to {
            let width = digits as usize;
            write!(f, ".{:0width$}", left / ten(9 - digits))?;
        }
        f.write_str("Z")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(unit: TimeUnit, values: &[i64]) -> Vec<String> {
        let form = TimeForm::of(unit, values.iter().copied());
        values.iter().map(|&v| form.text(v).to_string()).collect()
    }

    /// Every row of a column has the text of the one that needs the most: a reader that takes the
    /// form of the first row reads them all.
    #[test]
    fn a_column_of_times_has_one_form() {
        let day = 1_709_251_200;
        assert_eq!(
            texts(TimeUnit::Second, &[0, day]),
            ["1970-01-01", "2024-03-01"]
        );
        assert_eq!(
            texts(TimeUnit::Millisecond, &[day * 1000, -1000]),
            ["2024-03-01T00:00:00Z", "1969-12-31T23:59:59Z"]
        );
        assert_eq!(
            texts(TimeUnit::Microsecond, &[day * 1_000_000 + 250_000, 0]),
            ["2024-03-01T00:00:00.250Z", "1970-01-01T00:00:00.000Z"]
        );
        assert_eq!(
            texts(TimeUnit::Nanosecond, &[1, -1]),
            [
                "1970-01-01T00:00:00.000000001Z",
                "1969-12-31T23:59:59.999999999Z"
            ]
        );
        assert_eq!(
            texts(TimeUnit::Nanosecond, &[1_000]),
            ["1970-01-01T00:00:00.000001Z"]
        );
        // The ends of the range do not overflow.
        assert_eq!(
            texts(TimeUnit::Nanosecond, &[i64::MIN, i64::MAX]),
            [
                "1677-09-21T00:12:43.145224192Z",
                "2262-04-11T23:47:16.854775807Z"
            ]
        );
        for unit in [TimeUnit::Second, TimeUnit::Millisecond] {
            assert_eq!(texts(unit, &[i64::MIN, i64::MAX]).len(), 2);
        }
    }

    /// The leap days, over the rule of the centuries.
    #[test]
    fn dates_are_those_of_the_calendar() {
        let of = |days: i64| texts(TimeUnit::Second, &[days * DAY]).remove(0);
        assert_eq!(of(11_016), "2000-02-29");
        assert_eq!(of(19_782), "2024-02-29");
        assert_eq!(of(47_540), "2100-02-28");
        assert_eq!(of(47_541), "2100-03-01");
        assert_eq!(of(-25_509), "1900-02-28");
        assert_eq!(of(-25_508), "1900-03-01");
    }
}
