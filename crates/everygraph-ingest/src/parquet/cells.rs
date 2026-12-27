// SPDX-License-Identifier: Apache-2.0 OR MIT

//! From a decoded cell to an id, a weight or a time.

use super::decode::Cell;
use super::meta::Unit;
use super::{ProblemKind, Time};
use crate::text::{Ids, is_rounded};

/// An id of a row.
pub(super) enum Id<'a> {
    Unsigned(u64),
    Signed(i64),
    Bytes(&'a [u8]),
}

pub(super) fn id(cell: Option<Cell<'_>>) -> Result<Id<'_>, ProblemKind> {
    match cell.ok_or(ProblemKind::Null)? {
        Cell::Int(v) => Ok(Id::Signed(v)),
        Cell::Unsigned(v) => Ok(Id::Unsigned(v)),
        Cell::Bytes(b) => Ok(Id::Bytes(b)),
        Cell::Float(_) | Cell::Int96(_) => unreachable!("refused at open"),
    }
}

pub(super) fn push_id(ids: &mut Ids, id: Id<'_>) {
    match (ids, id) {
        (Ids::Integer(v), Id::Unsigned(x)) => v.push(x),
        (Ids::Signed(v), Id::Signed(x)) => v.push(x),
        (Ids::String(s), Id::Bytes(b)) => s.push_bytes(b),
        _ => unreachable!("both id columns have the same type"),
    }
}

/// The weight, and whether it is an integer that a float does not hold.
#[expect(
    clippy::cast_precision_loss,
    reason = "a weight is a 64-bit float, as in a text file"
)]
pub(super) fn weight(cell: Option<Cell<'_>>) -> Result<(f64, bool), ProblemKind> {
    Ok(match cell.ok_or(ProblemKind::Null)? {
        Cell::Int(v) => (v as f64, is_rounded(v.unsigned_abs().into())),
        Cell::Unsigned(v) => (v as f64, is_rounded(v.into())),
        Cell::Float(v) => (v, false),
        Cell::Int96(_) | Cell::Bytes(_) => unreachable!("refused at open"),
    })
}

/// Microseconds in a day.
const DAY: i64 = 86_400_000_000;

/// The Julian day of 1970-01-01, the epoch of `INT96` timestamps' days.
const JULIAN_EPOCH: i64 = 2_440_588;

/// A time, in the unit that `Times` says. Digits beyond a microsecond are dropped, toward
/// zero, as the text reader drops them.
pub(super) fn time(cell: Option<Cell<'_>>, time: Time) -> Result<i64, ProblemKind> {
    let cell = cell.ok_or(ProblemKind::Null)?;
    if time == Time::Numbers {
        return match cell {
            Cell::Int(v) => Ok(v),
            Cell::Unsigned(v) => i64::try_from(v).map_err(|_| ProblemKind::OutsideI64),
            Cell::Float(_) | Cell::Int96(_) | Cell::Bytes(_) => unreachable!("refused at open"),
        };
    }
    let value = match (time, cell) {
        (Time::Timestamp(Unit::Millis), Cell::Int(v)) => v.checked_mul(1000),
        (Time::Timestamp(Unit::Micros | Unit::Nanos), Cell::Int(v)) => Some(v),
        (Time::Date, Cell::Int(days)) => days.checked_mul(DAY),
        (Time::Int96, Cell::Int96(x)) => {
            let &[low, high, day] = x.data() else {
                unreachable!("an INT96 is three words")
            };
            let nanos = u64::from(low) | u64::from(high) << 32;
            let of_day = i64::try_from(nanos / 1000).ok();
            (i64::from(day) - JULIAN_EPOCH)
                .checked_mul(DAY)
                .zip(of_day)
                .and_then(|(d, t)| d.checked_add(t))
        }
        (Time::Since1970(unit), cell) => {
            let (scale, _) = unit.scale();
            match cell {
                Cell::Int(v) => v.checked_mul(scale),
                Cell::Unsigned(v) => i64::try_from(v).ok().and_then(|v| v.checked_mul(scale)),
                Cell::Float(v) => truncated(v * f64::from(i32::try_from(scale).expect("small"))),
                Cell::Int96(_) | Cell::Bytes(_) => unreachable!("refused at open"),
            }
        }
        _ => unreachable!("refused at open"),
    };
    value.ok_or(ProblemKind::TimeOutOfRange)
}

/// `v` truncated toward zero, if it fits in an `i64`.
#[expect(clippy::cast_possible_truncation, reason = "checked to fit")]
fn truncated(v: f64) -> Option<i64> {
    // 2^63 as a float; every float below it in magnitude truncates to an `i64`.
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    let t = v.trunc();
    (t > -LIMIT - 1.0 && t < LIMIT).then_some(t as i64)
}
