// SPDX-License-Identifier: Apache-2.0 OR MIT

//! From a decoded cell to an id, a weight or a time.

use super::decode::Cell;
use super::meta::Unit;
use super::{ProblemKind, Time};
use crate::text::{Ids, is_rounded, of_float};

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
        Cell::Bytes([]) => Err(ProblemKind::Empty),
        Cell::Bytes(b) => Ok(Id::Bytes(b)),
        Cell::Float(_) | Cell::Double(_) | Cell::Int96(_) => unreachable!("refused at open"),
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
        Cell::Float(v) => (v.into(), false),
        Cell::Double(v) => (v, false),
        Cell::Int96(_) | Cell::Bytes(_) => unreachable!("refused at open"),
    })
}

/// Microseconds in a day.
const DAY: i64 = 86_400_000_000;

/// The Julian day of 1970-01-01, the epoch of `INT96` timestamps' days.
const JULIAN_EPOCH: i64 = 2_440_588;

/// A time, in the unit that `Times` says, and whether a digit of it was dropped, as the text
/// reader drops it: one beyond a microsecond, or beyond a nanosecond of these.
pub(super) fn time(cell: Option<Cell<'_>>, time: Time) -> Result<(i64, bool), ProblemKind> {
    let cell = cell.ok_or(ProblemKind::Null)?;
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
        (Time::Int96, Cell::Int96(x)) => {
            let &[low, high, day] = x.data() else {
                unreachable!("an INT96 is three words")
            };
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
