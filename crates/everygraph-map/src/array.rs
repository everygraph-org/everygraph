// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Arrays of one segment, which the layout and the builder take as slices.

use everygraph_core::{Memory, MemoryError, NodeArray};

/// `[f(0), …, f(len - 1)]` in one segment, made in parallel after its size is reserved. A
/// target whose segments are smaller refuses it.
pub(crate) fn array<T: Send>(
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
pub(crate) fn whole<T>(array: &NodeArray<T>) -> &[T] {
    array
        .as_slice()
        .expect("one segment, as `array` makes them")
}

/// The values of an array made by [`array`], to change.
pub(crate) fn whole_mut<T>(array: &mut NodeArray<T>) -> &mut [T] {
    (array.as_mut_slice()).expect("one segment, as `array` makes them")
}
