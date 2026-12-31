// SPDX-License-Identifier: Apache-2.0 OR MIT

//! From a decoded cell to a weight or a time, or to one of the values that stand for none.

use std::fmt::Display;
use std::str::FromStr;

use super::column::Cell;
use super::meta::{Leaf, Logical, Physical, Unit};
use super::{ProblemKind, Time};
use crate::text::{is_rounded_integer, moment, of_float};

/// How a column has a value that the caller gave for none: as a value of its own type.
#[derive(Clone, Copy, Debug)]
pub(super) enum Absent {
    /// A number of an integer column, or a time in the unit of its column.
    Int(i64),
    Unsigned(u64),
    Float(f32),
    Double(f64),
    /// The nanoseconds since 1970 of an `INT96`.
    Moment(i128),
    /// The text itself, or as the text of a UUID, whose letters may be capitals.
    Text,
    Uuid,
}

impl Absent {
    /// How the column `leaf` has `value`; `None` where none of its cells can be it.
    pub(super) fn of(value: &str, leaf: Leaf) -> Option<Self> {
        let text = value.as_bytes();
        let time = |nanos: i64| {
            let (moment, nanos) = (moment(text)?, i128::from(nanos));
            let whole = moment % nanos == 0;
            (i64::try_from(moment / nanos).ok().filter(|_| whole)).map(Self::Int)
        };
        match (leaf.physical, leaf.logical) {
            (Physical::Int64, Logical::Timestamp(Unit::Millis)) => time(1_000_000),
            (Physical::Int64, Logical::Timestamp(Unit::Micros)) => time(1000),
            (Physical::Int64, Logical::Timestamp(Unit::Nanos)) => time(1),
            (Physical::Int32, Logical::Date) => time(DAY * 1000),
            (Physical::Int96, _) => moment(text).map(Self::Moment),
            (Physical::Int32 | Physical::Int64, Logical::Unsigned) => {
                integer(value).map(Self::Unsigned)
            }
            (Physical::Int32 | Physical::Int64, _) => integer(value).map(Self::Int),
            (Physical::Float, _) => value.parse().ok().map(Self::Float),
            (Physical::Double, _) => value.parse().ok().map(Self::Double),
            _ if leaf.is_uuid() => Some(Self::Uuid),
            _ => Some(Self::Text),
        }
    }

    /// Whether `cell` is `value`, which its column has so.
    #[expect(clippy::float_cmp, reason = "a value for none is one value")]
    pub(super) fn is(self, value: &str, cell: Cell<'_>) -> bool {
        match (self, cell) {
            (Self::Int(a), Cell::Int(b)) => a == b,
            (Self::Unsigned(a), Cell::Unsigned(b)) => a == b,
            (Self::Float(a), Cell::Float(b)) => a == b || a.is_nan() && b.is_nan(),
            (Self::Double(a), Cell::Double(b)) => a == b || a.is_nan() && b.is_nan(),
            (Self::Moment(a), Cell::Int96([low, high, day])) => {
                let nanos = i128::from(u64::from(low) | u64::from(high) << 32);
                a == (i128::from(day) - i128::from(JULIAN_EPOCH)) * i128::from(DAY) * 1000 + nanos
            }
            (Self::Text, Cell::Bytes(text)) => text == value.as_bytes(),
            (Self::Uuid, Cell::Bytes(text)) => text.eq_ignore_ascii_case(value.as_bytes()),
            _ => false,
        }
    }
}

/// The integer that `value` is, as a text has it: `007` is an identifier of its own.
fn integer<T: FromStr + Display>(value: &str) -> Option<T> {
    let number: T = value.parse().ok()?;
    (number.to_string() == value).then_some(number)
}

/// The weight that a cell holds.
#[expect(
    clippy::cast_precision_loss,
    reason = "a weight is a 64-bit float, as in a text file"
)]
pub(super) fn weight(cell: Cell<'_>) -> f64 {
    match cell {
        Cell::Int(v) => v as f64,
        Cell::Unsigned(v) => v as f64,
        Cell::Float(v) => v.into(),
        Cell::Double(v) => v,
        Cell::Int96(_) | Cell::Bytes(_) => unreachable!("refused at open"),
    }
}

/// Whether a cell has more digits than its weight keeps.
pub(super) fn is_rounded(cell: Cell<'_>) -> bool {
    match cell {
        Cell::Int(v) => is_rounded_integer(v.unsigned_abs()),
        Cell::Unsigned(v) => is_rounded_integer(v),
        _ => false,
    }
}

/// Microseconds in a day.
const DAY: i64 = 86_400_000_000;

/// The Julian day of 1970-01-01, the epoch of `INT96` timestamps' days.
const JULIAN_EPOCH: i64 = 2_440_588;

/// A time, in the unit that `Times` says, and whether a digit of it was dropped, as the text
/// reader drops it: one beyond a microsecond, or beyond a nanosecond of these.
pub(super) fn time(cell: Cell<'_>, time: Time) -> Result<(i64, bool), ProblemKind> {
    if time == Time::Numbers {
        return match cell {
            Cell::Int(v) => Ok((v, false)),
            Cell::Unsigned(v) => match i64::try_from(v) {
                Ok(v) => Ok((v, false)),
                Err(_) => Err(ProblemKind::OutsideI64),
            },
            Cell::Float(_) | Cell::Double(_) | Cell::Int96(_) | Cell::Bytes(_) => {
                unreachable!("refused at open")
            }
        };
    }
    let mut truncated = false;
    let value = match (time, cell) {
        (Time::Timestamp(Unit::Millis), Cell::Int(v)) => v.checked_mul(1000),
        (Time::Timestamp(Unit::Micros | Unit::Nanos), Cell::Int(v)) => Some(v),
        (Time::Date, Cell::Int(days)) => days.checked_mul(DAY),
        (Time::Int96, Cell::Int96([low, high, day])) => {
            let nanos = u64::from(low) | u64::from(high) << 32;
            truncated = nanos % 1000 != 0;
            let of_day = i64::try_from(nanos / 1000).ok();
            (i64::from(day) - JULIAN_EPOCH)
                .checked_mul(DAY)
                .zip(of_day)
                .and_then(|(d, t)| d.checked_add(t))
        }
        (Time::Since1970(unit), cell) => {
            let (scale, _) = unit.scale();
            let mut kept = |(time, cut)| {
                truncated = cut;
                time
            };
            match cell {
                Cell::Int(v) => v.checked_mul(scale),
                Cell::Unsigned(v) => i64::try_from(v).ok().and_then(|v| v.checked_mul(scale)),
                Cell::Float(v) => of_float(v, unit).map(&mut kept),
                Cell::Double(v) => of_float(v, unit).map(&mut kept),
                Cell::Int96(_) | Cell::Bytes(_) => unreachable!("refused at open"),
            }
        }
        _ => unreachable!("refused at open"),
    };
    match value {
        Some(value) => Ok((value, truncated)),
        None => Err(ProblemKind::TimeOutOfRange),
    }
}
