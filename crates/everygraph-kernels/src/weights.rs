// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A per-entry weight or cost column that a kernel can use: checked once ([`Weights`]), with
//! the power of two that keeps a weighted power iteration inside its state's range.

use std::num::NonZeroUsize;

use everygraph_core::par;

use crate::edge_map::Error;

const GRAIN: NonZeroUsize = NonZeroUsize::new(1 << 16).expect("non-zero");

/// What a column of values that are all finite and not negative reaches: what
/// [`Extent::of`] finds in one read of it, and nothing has to read it for again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extent {
    /// The smallest value; infinite without a value.
    pub min: f64,
    /// The smallest positive value; infinite if none is positive.
    pub least: f64,
    /// The largest value; 0 without a value.
    pub max: f64,
}

impl Extent {
    /// That of a column without a value.
    pub const EMPTY: Self = Self {
        min: f64::INFINITY,
        least: f64::INFINITY,
        max: 0.0,
    };

    /// That of `values`, or `None` if one of them is negative, NaN or infinite. Zero is
    /// allowed (`docs/spec/graph-semantics.md` § 4.4).
    #[must_use]
    pub fn of(values: &[f64]) -> Option<Self> {
        #[cfg(test)]
        tests::READ.set(tests::READ.get() + values.len());
        let mut sound = true;
        let extent = values.iter().fold(Self::EMPTY, |e, &w| {
            sound &= good(w);
            Self {
                min: smaller(w, e.min),
                least: smaller(if w > 0.0 { w } else { f64::INFINITY }, e.least),
                max: if w > e.max { w } else { e.max },
            }
        });
        sound.then_some(extent)
    }

    /// That of the values of both. The order in which parts are joined changes nothing.
    #[must_use]
    pub fn join(self, other: Self) -> Self {
        Self {
            min: smaller(self.min, other.min),
            least: smaller(self.least, other.least),
            max: if self.max > other.max {
                self.max
            } else {
                other.max
            },
        }
    }
}

fn smaller(a: f64, b: f64) -> f64 {
    if a < b { a } else { b }
}

/// Whether a pair may weigh or cost `w`.
fn good(w: f64) -> bool {
    w.is_finite() && w >= 0.0
}

/// One weight or cost per entry of a source, in its entry order, all finite and not
/// negative. A kernel takes them so: the column was read once to know it, however many
/// runs use it.
#[derive(Clone, Copy, Debug)]
pub struct Weights<'a> {
    values: &'a [f64],
    extent: Extent,
}

impl<'a> Weights<'a> {
    /// `values`, read once.
    ///
    /// # Errors
    ///
    /// [`Error::Weight`] with the first value that is negative, NaN or infinite.
    pub fn check(values: &'a [f64]) -> Result<Self, Error> {
        let parts = par::map_ranges(values.len(), GRAIN, |r| Extent::of(&values[r]));
        let joined = parts
            .into_iter()
            .try_fold(Extent::EMPTY, |all, part| part.map(|part| all.join(part)));
        if let Some(extent) = joined {
            return Ok(Self { values, extent });
        }
        let Some(entry) = values.iter().position(|&w| !good(w)) else {
            unreachable!("a part has no extent");
        };
        Err(Error::Weight {
            column: "weight",
            entry: entry as u64,
            value: values[entry],
        })
    }

    /// `values`, whose [`Extent`] is `extent`, as who wrote them found it: they are not
    /// read. With another extent the results are wrong.
    #[must_use]
    pub fn known(values: &'a [f64], extent: Extent) -> Self {
        Self { values, extent }
    }

    /// The values, one for each of the `entries` entries of a source.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] if there are more or fewer.
    pub(crate) fn of_entries(self, entries: u64) -> Result<&'a [f64], Error> {
        if self.values.len() as u64 == entries {
            Ok(self.values)
        } else {
            Err(Error::Invalid(
                "a per-entry column whose length is not the number of entries",
            ))
        }
    }

    /// The power of two `2^k` by which a power iteration multiplies the weights, so that
    /// every scaled weight is at least `2^-bound` and every sum of them (a strength, at
    /// most two of each entry's weight) is below `2^bound`. Then a contribution `x / s`
    /// (with `x ≤ 1`) and a strength stay finite and normal in a state whose exponents
    /// reach `bound` (`Real::EXPONENTS`). `k` is 0 when the column already fits, so
    /// ordinary weights keep their bits; scaling by a power of two is exact, and
    /// `PageRank` and the eigenvector do not change when every weight is scaled alike.
    ///
    /// # Errors
    ///
    /// [`Error::Spread`] if no single power of two can do both: the weights span more than
    /// the state's range.
    pub(crate) fn scale(self, bound: i32) -> Result<f64, Error> {
        if self.extent.max == 0.0 {
            return Ok(1.0);
        }
        let (lo, hi) = (exponent(self.extent.least), exponent(self.extent.max));
        // A sum of at most `2·entries` values below `2^(hi + k + 1)` is below this power.
        let sums = 2 * self.values.len() as u64;
        let terms = i32::try_from(64 - (sums - 1).leading_zeros()).expect("below 65");
        let (least, most) = (-bound - lo, bound - hi - 1 - terms);
        if least > most {
            return Err(Error::Spread);
        }
        Ok(pow2(0.clamp(least, most)))
    }
}

/// `⌊log₂ x⌋` of a positive finite `x`, from its bits (subnormals included).
fn exponent(x: f64) -> i32 {
    let bits = x.to_bits();
    let biased = i32::try_from((bits >> 52) & 0x7FF).expect("11 bits");
    if biased == 0 {
        // Subnormal: 2^-1074 times the fraction, whose top bit gives the exponent.
        let top = 63 - i32::try_from(bits.leading_zeros()).expect("below 64");
        -1074 + top
    } else {
        biased - 1023
    }
}

/// `2^k`, exactly, for `|k| ≤ 2,046`.
fn pow2(k: i32) -> f64 {
    let one = |j: i32| f64::from_bits(u64::try_from(j + 1023).expect("in range") << 52);
    let half = k / 2;
    one(half) * one(k - half)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use everygraph_core::{Memory, NodeArray};

    use super::*;
    use crate::edge_map::{EdgeMap, Raw, Settings};
    use crate::operation::{KernelInput, Value};
    use crate::sssp::{Sssp, sssp};

    #[test]
    fn exponents_and_powers_of_two_are_exact() {
        for x in [
            1.0,
            1.5,
            2.0,
            1e308,
            f64::MAX,
            1e-310,
            5e-324,
            f64::MIN_POSITIVE,
        ] {
            let e = exponent(x);
            assert!(pow2(e) <= x && x < 2.0 * pow2(e), "{x}");
        }
        assert_eq!(pow2(0), 1.0);
        assert_eq!(pow2(-1074), 5e-324);
        assert_eq!(pow2(1023).to_bits(), 0x7FE0_0000_0000_0000);
    }

    #[test]
    fn a_column_that_fits_keeps_its_scale() {
        let scale = |values: &[f64], bound| Weights::check(values).unwrap().scale(bound);
        assert_eq!(scale(&[0.0, 1.0, 3.0, 1e-9], 120).unwrap(), 1.0);
        assert_eq!(scale(&[0.0; 4], 120).unwrap(), 1.0);
        assert_eq!(scale(&[], 120).unwrap(), 1.0);
        assert!(scale(&[1e-300, 1e300], 120).is_err());
        assert!(scale(&[1e-300, 1e300], 1000).is_ok());
    }

    #[test]
    fn an_extent_is_that_of_its_parts() {
        let values = [3.0, 0.0, 0.5, 7.0, 0.25];
        let all = Extent::of(&values).unwrap();
        assert_eq!([all.min, all.least, all.max], [0.0, 0.25, 7.0]);
        for cut in 0..=values.len() {
            let [a, b] = [&values[..cut], &values[cut..]].map(|v| Extent::of(v).unwrap());
            assert_eq!([a.join(b), b.join(a)], [all; 2]);
        }
        for bad in [-1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(Extent::of(&[1.0, bad, 1.0]), None);
        }
    }

    /// The refusal names the first bad value, also when a later part finds one too.
    #[test]
    fn a_refusal_names_the_first_bad_value() {
        let mut values: Vec<f64> = (0..3 * GRAIN.get()).map(|_| 1.0).collect();
        values[GRAIN.get() + 5] = -2.0;
        values[2 * GRAIN.get()] = f64::NAN;
        let refused = Weights::check(&values).unwrap_err();
        let first = GRAIN.get() as u64 + 5;
        assert!(
            matches!(refused, Error::Weight { entry, value, .. } if entry == first && value == -2.0),
            "{refused}"
        );
    }

    thread_local! {
        /// Values that this thread read to know their extent.
        pub(super) static READ: Cell<usize> = const { Cell::new(0) };
    }

    /// The check reads each value once; three searches, and the operation that weighs by a
    /// column of a known extent, read none to check it. A search that looked at the costs by
    /// itself would refuse the NaN between two nodes that it does not reach.
    #[test]
    fn a_run_does_not_read_a_checked_column_to_check_it() {
        // The path 0 - 1 - 2.
        let (offsets, targets) = ([0, 1, 3, 4], [1, 0, 2, 1]);
        let csr = Raw::new(&offsets, &targets).unwrap();
        let memory = Memory::unlimited();
        let column = [2.0, 2.0, 0.5, 0.5];
        par::with_threads(NonZeroUsize::MIN, || {
            EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
                READ.set(0);
                let costs = Weights::check(&column).unwrap();
                assert_eq!(READ.get(), column.len());
                for (source, far) in [(0, 2.5), (1, 0.5), (2, 0.0)] {
                    let d = sssp(&plan, costs, source, &Sssp::default(), &memory).unwrap();
                    assert_eq!(d.get(2), Some(far));
                }
                let held = NodeArray::try_from_fn(&memory, "weights", 4, |e| column[e]).unwrap();
                let entry = crate::operations()
                    .into_iter()
                    .find(|e| e.name == "pagerank");
                let weight = Value::Text("w".into());
                let call = entry.unwrap().call([("weight", weight)]).unwrap();
                let lanes = || KernelInput::out(&plan, false).weighted([Some(&held), None]);
                let known = lanes().with_extents([Some(costs.extent), None]);
                call.run(&known, &memory).unwrap();
                assert_eq!(READ.get(), column.len());
                // Without its extent, once for both the strengths and the ranks.
                call.run(&lanes(), &memory).unwrap();
                assert_eq!(READ.get(), 2 * column.len());
            });
        })
        .unwrap();
        // The path, and the pair 3 - 4.
        let (offsets, targets) = ([0, 1, 3, 4, 5, 6], [1, 0, 2, 1, 4, 3]);
        let csr = Raw::new(&offsets, &targets).unwrap();
        let column = [2.0, 2.0, 0.5, 0.5, f64::NAN, f64::NAN];
        let costs = Weights::known(&column, Extent::of(&column[..4]).unwrap());
        EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
            let d = sssp(&plan, costs, 0, &Sssp { delta: Some(1.0) }, &memory).unwrap();
            assert_eq!([2, 3].map(|v| d.get(v)), [Some(2.5), None]);
        });
    }
}
