// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The layout of a map tree (ADR 0017, `docs/spec/eg-layout.md`): a disc for every region
//! and every node, nested.
//!
//! - **Frames.** The children of a region are placed in the unit disc of that region,
//!   and the nodes of a leaf in the leaf's. So a place depends only on the region that
//!   holds it, its precision does not fall with the depth, and every region is laid out
//!   alone, in parallel. The tile builder derives the map's frame from the top down.
//! - **Places.** Siblings whose pairs are many are near each other (module `place`). A
//!   region's disc is as large as its share of its siblings' nodes; the nodes of a leaf
//!   are equal.
//! - **What is read.** The places of regions come from the map tree's sibling graph alone,
//!   those of nodes from the pairs inside their leaf. The leaves are taken in batches that
//!   fit the budget, and each batch is one pass over the graph's lists in node order.
//! - **Memory.** [`Plan`] counts it before anything is held, and says the least it needs.
//!   The result does not depend on the budget, the threads or the source.
//!
//! [`build`] makes a [`Layout`], [`store`] keeps it in the graph file, and [`StoredLayout`]
//! reads it back. [`check`] is the check of `everygraph verify --deep`.

mod build;
mod check;
mod place;
mod plan;
mod store;

pub use build::{Layout, build};
pub use check::check;
pub use plan::{Plan, Stage};
pub use store::{OPERATION, StoredLayout, VERSION, key, store};

use everygraph_community::hierarchy::HierarchyError;
use everygraph_core::{Memory, MemoryError, NodeArray};

/// A disc in the unit disc of its parent: its centre and its radius.
pub type Disc = [f32; 3];

fn invalid(what: &str) -> HierarchyError {
    HierarchyError::Invalid(format!("layout: {what}"))
}

/// `[f(0), …, f(len - 1)]` in one segment, made in parallel after its size is reserved. A
/// target whose segments are smaller refuses it.
fn array<T: Send>(
    memory: &Memory,
    purpose: &'static str,
    len: usize,
    f: impl Fn(usize) -> T + Send + Sync,
) -> Result<NodeArray<T>, MemoryError> {
    let out = NodeArray::try_from_fn(memory, purpose, len, f)?;
    match out.as_slice() {
        Some(_) => Ok(out),
        None => Err(MemoryError::AllocationFailed {
            purpose,
            bytes: out.reserved_bytes(),
        }),
    }
}

/// The values of an array made by [`array`].
fn whole<T>(array: &NodeArray<T>) -> &[T] {
    array
        .as_slice()
        .expect("one segment, as `array` makes them")
}

/// The values of an array made by [`array`], to change.
fn whole_mut<T>(array: &mut NodeArray<T>) -> &mut [T] {
    (array.as_mut_slice()).expect("one segment, as `array` makes them")
}
