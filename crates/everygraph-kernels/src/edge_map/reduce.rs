// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The values the drivers add up, and the outputs they cut.

use everygraph_core::ExactSum;

use super::Error;

/// What a [`EdgeMap`] handed to kernel bodies: [`EdgeMap::work`].
///
/// [`EdgeMap`]: super::EdgeMap
/// [`EdgeMap::work`]: super::EdgeMap::work
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Traversed {
    /// Lists, one per row handed out.
    pub lists: u64,
    /// Their entries: the edges traversed.
    pub entries: u64,
}

impl Reduce for Traversed {
    const ZERO: Self = Self {
        lists: 0,
        entries: 0,
    };
    fn add(self, other: Self) -> Self {
        Self {
            lists: self.lists + other.lists,
            entries: self.entries + other.entries,
        }
    }
}

/// A value the drivers add up in a fixed order: by reduction blocks, then blocks in
/// order (module documentation, "Determinism").
///
/// Implement it only for values whose sum does not depend on the grouping: integers,
/// [`ExactSum`], tuples of these. Never for a type that holds an `f32` or `f64`, a
/// newtype included: a float sum would change its bits with the cut of the blocks,
/// which is a choice of this version (ADR 0014). `tools/lints.py --check`
/// refuses such an `impl` in a product crate.
pub trait Reduce: Send + Sized {
    /// The value of no nodes.
    const ZERO: Self;
    /// `self + other`.
    #[must_use]
    fn add(self, other: Self) -> Self;
}

impl Reduce for () {
    const ZERO: Self = ();
    fn add(self, (): Self) -> Self {}
}

macro_rules! reduce_by_add {
    ($($t:ty: $zero:expr),*) => {$(
        impl Reduce for $t {
            const ZERO: Self = $zero;
            #[inline]
            fn add(self, other: Self) -> Self {
                self + other
            }
        }
    )*};
}
reduce_by_add!(u32: 0, u64: 0);

impl Reduce for ExactSum {
    const ZERO: Self = Self::new();
    fn add(mut self, other: Self) -> Self {
        self.merge(&other);
        self
    }
}

impl<A: Reduce, B: Reduce> Reduce for (A, B) {
    const ZERO: Self = (A::ZERO, B::ZERO);
    #[inline]
    fn add(self, other: Self) -> Self {
        (self.0.add(other.0), self.1.add(other.1))
    }
}

/// Per-node outputs that can be cut between tasks: a slice of one value per node, a
/// tuple of such, or `()` for none.
pub trait Split: Send + Sized {
    /// The part of the first `mid` nodes, and the rest.
    fn split_at(self, mid: usize) -> (Self, Self);
}

impl Split for () {
    fn split_at(self, _: usize) -> (Self, Self) {
        ((), ())
    }
}

impl<T: Send> Split for &mut [T] {
    fn split_at(self, mid: usize) -> (Self, Self) {
        self.split_at_mut(mid)
    }
}

/// An output that a call may leave out.
impl<A: Split> Split for Option<A> {
    fn split_at(self, mid: usize) -> (Self, Self) {
        self.map(|out| out.split_at(mid)).unzip()
    }
}

impl<A: Split, B: Split> Split for (A, B) {
    fn split_at(self, mid: usize) -> (Self, Self) {
        let (a0, a1) = self.0.split_at(mid);
        let (b0, b1) = self.1.split_at(mid);
        ((a0, b0), (a1, b1))
    }
}

/// The values of `results` added in order, or the first error.
pub(super) fn add_all<T: Reduce>(
    results: impl IntoIterator<Item = Result<T, Error>>,
) -> Result<T, Error> {
    results
        .into_iter()
        .try_fold(T::ZERO, |sum, x| x.map(|x| sum.add(x)))
}
