// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Real edge weights as fixed-point integers (`docs/spec/graph-semantics.md` § 5.5).
//!
//! Every weight `w` becomes the integer `round(w·2^s)`. The scale `s` is chosen once,
//! from the exact total `T` of the weight columns (`everygraph_core::ExactSum`): the
//! largest `s` with `T·2^s < 2^60`. So the total of `A` (a loop twice, and the rounding
//! of every entry) stays below 2^62, as `level::strengths` requires. Every sum of
//! weights (strengths, community volumes, quotient weights, `L(c)`, `S(c)`) is then an
//! integer, exact in any order: the result does not depend on threads, chunking, the
//! budget or the source.
//!
//! The cost is quantization: each weight is a multiple of `2^-s`, and its error is at
//! most `2^-(s+1)`, below `2^-60·T`. A weight below `2^-(s+1)` counts as 0, like a
//! zero weight; that happens only when `T` over the smallest non-zero weight exceeds
//! 2^60. Integer weights with `T < 2^60` get `s ≥ 0` and are exact. Multiplying every
//! weight by a power of two changes no comparison of a gain and no modularity (every
//! product scales exactly), so weights that are all 1.0 give the bits of an unweighted
//! run.

use std::num::NonZeroUsize;
use std::ops::RangeInclusive;

use everygraph_core::{ExactSum, par};
use everygraph_kernels::edge_map::{Error, Source};

use crate::array::GRAIN;
use crate::level::Weights;

/// The weights of a graph's entries, in the order of its lists.
#[derive(Clone, Copy, Debug, Default)]
pub enum EdgeWeights<'a> {
    /// Every pair weighs 1.
    #[default]
    Unit,
    /// One weight per entry of an undirected graph: its pair's weight (a per-pair
    /// column, `docs/spec/eg-columns.md` § 6), the same in both lists of the pair. A
    /// kept loop's entry holds `w`; it counts `2w` in its node's strength.
    Pairs(&'a [f64]),
    /// The undirected projection of a directed graph: for the entry of `v` in the list
    /// of `u`, `out` holds the weight of `(u, v)` and `inn` that of `(v, u)`, 0 for an
    /// arc that does not exist; so `out` at the entry of `v` in `u`'s list equals `inn`
    /// at the entry of `u` in `v`'s. A kept loop's entry holds its weight in both. Its
    /// pair weighs `out + inn` (`docs/spec/graph-semantics.md` § 3), and `use_direction`
    /// reads the two apart.
    Directed {
        /// The weight of each entry's arc from the list's node.
        out: &'a [f64],
        /// The weight of each entry's arc to the list's node.
        inn: &'a [f64],
    },
}

/// The scales: past them `2^s` or `2^-s` is not a normal float.
pub(crate) const SCALES: RangeInclusive<i32> = -1022..=1022;

/// `2^s`, for a scale in range.
pub(crate) fn power_of_two(s: i32) -> f64 {
    debug_assert!(SCALES.contains(&s));
    let biased = u64::try_from(s + 1023).expect("a scale in range");
    f64::from_bits(biased << 52)
}

/// `round(w·unit)`, ties away from zero, for `0 ≤ w·unit < 2^62`.
#[inline]
pub(crate) fn quantize(w: f64, unit: f64) -> u64 {
    let x = w * unit;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "x is in [0, 2^62)"
    )]
    let t = x as u64;
    // Exact: `t` is the integer part of a float, so it is one.
    t + u64::from(x - t as f64 >= 0.5)
}

/// The scale of weights whose exact total is `total`: the largest `s` with
/// `total·2^s < 2^60`.
///
/// # Errors
///
/// [`Error::Invalid`] for a total that is infinite or below 2^-963.
pub(crate) fn scale_of(total: f64) -> Result<i32, Error> {
    if !total.is_finite() {
        return Err(Error::Invalid("weights: a total above the largest float"));
    }
    if total == 0.0 {
        return Ok(0);
    }
    // The exponent field: floor(log2 T) for a normal T, so 2^e ≤ T < 2^(e + 1).
    let e = i32::try_from((total.to_bits() >> 52) & 0x7ff).expect("11 bits") - 1023;
    let s = 59 - e;
    if SCALES.contains(&s) {
        Ok(s)
    } else {
        Err(Error::Invalid("weights: a total below 2^-963"))
    }
}

/// The integer weights of a graph.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Scaled<'a> {
    pub(crate) w: Weights<'a>,
    /// `s`; `None` for [`EdgeWeights::Unit`].
    pub(crate) scale: Option<i32>,
    /// The entries whose weight is above 0 and rounds to 0.
    pub(crate) rounded_to_zero: u64,
}

/// The most parts that a column is summed in: an exact sum has about half a KiB, and those of the
/// parts are held together, outside every budget.
const PARTS: usize = 64;

/// The integer weights of `weights` on `source`.
///
/// # Errors
///
/// [`Error::Weight`] for the first negative, NaN or infinite weight;
/// [`Error::Invalid`] for a column whose length is not the entry count, or a total that
/// is infinite or below 2^-963.
pub(crate) fn scaled<'a, S: Source>(
    source: &S,
    weights: EdgeWeights<'a>,
) -> Result<Scaled<'a>, Error> {
    let columns: &[(&'static str, &[f64])] = match weights {
        EdgeWeights::Unit => {
            return Ok(Scaled {
                w: Weights::Unit,
                scale: None,
                rounded_to_zero: 0,
            });
        }
        EdgeWeights::Pairs(w) => &[("weight", w)],
        EdgeWeights::Directed { out, inn } => &[("out", out), ("inn", inn)],
    };
    let mut total = ExactSum::new();
    for &(name, column) in columns {
        if column.len() as u64 != source.entries() {
            return Err(Error::Invalid("weights: not one per entry"));
        }
        let grain = NonZeroUsize::new(column.len().div_ceil(PARTS)).map_or(GRAIN, |g| g.max(GRAIN));
        let parts = par::map_ranges(column.len(), grain, |r| {
            let mut sum = ExactSum::new();
            for e in r {
                let w = column[e];
                if !(w >= 0.0 && w.is_finite()) {
                    return Err(e);
                }
                sum.add(w);
            }
            Ok(sum)
        });
        for part in parts {
            let sum = part.map_err(|e| Error::Weight {
                column: name,
                entry: e as u64,
                value: column[e],
            })?;
            total.merge(&sum);
        }
    }
    let s = scale_of(total.value())?;
    let unit = power_of_two(s);
    let rounded_to_zero = columns
        .iter()
        .flat_map(|&(_, column)| {
            par::map_ranges(column.len(), GRAIN, |r| {
                let zero = |w: f64| w > 0.0 && quantize(w, unit) == 0;
                column[r].iter().filter(|&&w| zero(w)).count() as u64
            })
        })
        .sum();
    let w = match *columns {
        [(_, w)] => Weights::Scaled { w, unit },
        [(_, out), (_, inn)] => Weights::Directed { out, inn, unit },
        _ => unreachable!("one or two columns"),
    };
    Ok(Scaled {
        w,
        scale: Some(s),
        rounded_to_zero,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantize_rounds_to_nearest() {
        assert_eq!(quantize(1.0, 1.0), 1);
        assert_eq!(quantize(0.49, 1.0), 0);
        assert_eq!(quantize(0.5, 1.0), 1);
        assert_eq!(quantize(2.5, 1.0), 3);
        assert_eq!(quantize(0.3, 1024.0), 307);
        assert_eq!(quantize(3.0, power_of_two(40)), 3 << 40);
        let odd = (1_u64 << 52) + 1;
        assert_eq!(quantize(odd as f64, 1.0), odd);
        assert_eq!(power_of_two(-1022), f64::MIN_POSITIVE);
        assert_eq!(power_of_two(0), 1.0);
    }
}
