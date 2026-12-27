// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The encoder of lists held in memory: a CSR, or what [`merge`](super::merge) makes of two
//! adjacencies.

use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_core::{Memory, MemoryKind, Reservation, index as to_usize, par, widen};

use super::index::AdjacencyIndex;
use super::short::LINE;
use super::writer::{Count, ListWriter, Output, Place};
use crate::adjacency::EncodeError;

/// Nodes per task: whole lines.
const GRAIN: NonZeroUsize = NonZeroUsize::new(96 * LINE).expect("non-zero");
/// What the data part is reserved as.
const PURPOSE: &str = "encoded adjacency";
/// Bytes filled between two looks at the stop of the call (`par::worked`).
const FILL: usize = 1 << 20;

/// The two parts of a compressed adjacency, as [`encode`] makes them. They are stored
/// as two sections of a `.eg` file, or anywhere else.
#[derive(Debug, PartialEq, Eq)]
pub struct Encoded {
    /// The index: its bytes are [`AdjacencyIndex::as_bytes`].
    pub index: AdjacencyIndex,
    /// The lists.
    pub data: Vec<u8>,
}

/// `len` zeros, or an error instead of an abort when the memory is not there.
fn zeroed(len: usize) -> Result<Vec<u8>, EncodeError> {
    let mut v = Vec::new();
    let oom = |_| EncodeError::OutOfMemory { bytes: widen(len) };
    v.try_reserve_exact(len).map_err(oom)?;
    while v.len() < len {
        let more = (len - v.len()).min(FILL);
        v.resize(v.len() + more, 0);
        par::worked(widen(more));
    }
    Ok(v)
}

/// Encodes a CSR: `offsets` has `n + 1` entries, from 0 to `targets.len()`, and the
/// list of node `v` is `targets[offsets[v]..offsets[v + 1]]`, strictly increasing.
///
/// Targets are any `u32`; the codec does not require them to be below `n`. Two passes
/// over the input in parallel (the index, then the data written in place).
///
/// The data part is one allocation outside every budget: a build that does not hold the graph
/// writes the same bytes list by list with [`ListWriter`].
///
/// # Errors
///
/// [`EncodeError::Offsets`] when `offsets` is not a valid CSR offset array for `targets`
/// with at most `2^32 − 1` nodes, [`EncodeError::NotIncreasing`] at the first list
/// that is not strictly increasing, and [`EncodeError::OutOfMemory`] when the index or the data
/// part cannot be allocated.
pub fn encode(offsets: &[u64], targets: &[u32]) -> Result<Encoded, EncodeError> {
    let Some((&last, starts)) = offsets.split_last() else {
        return Err(EncodeError::Offsets(
            "no offsets: a graph with n nodes has n + 1",
        ));
    };
    if u32::try_from(starts.len()).is_err() {
        return Err(EncodeError::Offsets("more than 2^32 - 1 nodes"));
    }
    if offsets[0] != 0 || usize::try_from(last).ok() != Some(targets.len()) {
        return Err(EncodeError::Offsets(
            "offsets must run from 0 to targets.len()",
        ));
    }
    if par::watched(offsets.windows(2)).any(|w| w[0] > w[1] || w[1] - w[0] > u64::from(u32::MAX)) {
        return Err(EncodeError::Offsets(
            "offsets decrease, or a list has 2^32 entries or more",
        ));
    }
    let (encoded, _) = encode_lists(starts.len(), &Memory::unlimited(), &|mut nodes, push| {
        nodes.try_for_each(|v| push(&targets[to_usize(offsets[v])..to_usize(offsets[v + 1])]))
    })?;
    Ok(encoded)
}

/// Takes one list of the next node.
pub(super) type Push<'a> = &'a mut dyn FnMut(&[u32]) -> Result<(), EncodeError>;
/// Pushes the lists of a range of nodes, in order: the same each time it is called.
pub(super) type Lists<'a> = &'a (dyn Fn(Range<usize>, Push<'_>) -> Result<(), EncodeError> + Sync);

/// Encodes the lists of `nodes` nodes in two passes, in parallel: the first counts, and makes the
/// index; the second writes each part of the data in its place. The data is reserved in `memory`,
/// with the reservation that holds it; the index holds its own.
pub(super) fn encode_lists(
    nodes: usize,
    memory: &Memory,
    lists: Lists<'_>,
) -> Result<(Encoded, Reservation), EncodeError> {
    let counted = par::map_ranges(nodes, GRAIN, |range| {
        write_part(range, memory, lists, &mut Count::default())
    });
    let mut all = ListWriter::new(memory, 0)?;
    all.reserve(u32::try_from(nodes).expect("the nodes of an index"), 0)?;
    let mut starts = Vec::with_capacity(counted.len() + 1);
    for part in counted {
        starts.push(all.data_bytes());
        all.join(part?)?;
    }
    let index = all.finish(false, &mut Count::default())?;
    let data_bytes = index.data_bytes();
    starts.push(data_bytes);

    let too_long = EncodeError::OutOfMemory { bytes: data_bytes };
    let data_len = usize::try_from(data_bytes).map_err(|_| too_long)?;
    let held = memory
        .reserve(PURPOSE, MemoryKind::Anonymous, data_bytes)
        .map_err(EncodeError::Budget)?;
    let mut data = zeroed(data_len)?;
    let mut rest = data.as_mut_slice();
    let mut parts: Vec<_> = starts
        .windows(2)
        .map(|w| {
            let part = rest.split_off_mut(..to_usize(w[1] - w[0]));
            (part.expect("the data in parts"), Ok(()))
        })
        .collect();
    par::for_each_chunk_mut(&mut parts, NonZeroUsize::MIN, |k, part| {
        let (bytes, result) = &mut part[0];
        let range = k * GRAIN.get()..((k + 1) * GRAIN.get()).min(nodes);
        let mut place = Place { bytes, len: 0 };
        // The last part gives the short lists of a line that is not whole too.
        *result = write_part(range, memory, lists, &mut place)
            .and_then(|mut writer| writer.end(&mut place));
    });
    parts.into_iter().try_for_each(|(_, result)| result)?;
    Ok((Encoded { index, data }, held))
}

/// Writes the lists of `range`, which starts a line, to `out`.
fn write_part(
    range: Range<usize>,
    memory: &Memory,
    lists: Lists<'_>,
    out: &mut impl Output,
) -> Result<ListWriter, EncodeError> {
    let node = |v| u32::try_from(v).expect("a node");
    let mut writer = ListWriter::new(memory, node(range.start))?;
    writer.reserve(node(range.len()), 0)?;
    lists(range, &mut |list| {
        par::worked(widen(list.len()));
        writer.push(list.iter().copied(), out).map(drop)
    })?;
    Ok(writer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_input_is_refused() {
        assert!(matches!(encode(&[], &[]), Err(EncodeError::Offsets(_))));
        assert!(matches!(encode(&[1], &[0]), Err(EncodeError::Offsets(_))));
        assert!(matches!(
            encode(&[0, 2, 1], &[0, 1]),
            Err(EncodeError::Offsets(_))
        ));
        assert!(matches!(
            encode(&[0, 1], &[0, 1]),
            Err(EncodeError::Offsets(_))
        ));
        assert_eq!(
            encode(&[0, 1, 3], &[5, 2, 2]),
            Err(EncodeError::NotIncreasing { node: 1 })
        );
    }
}
