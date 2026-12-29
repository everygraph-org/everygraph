// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What says that the newest commit of a file is lost, or may be (`docs/spec/eg-container.md`
//! § 7): the header blocks, and a table of contents after the end of the commit that the file
//! reads as. A clean file costs two short reads.

use everygraph_core::le::{u32_at, u64_at};
use everygraph_core::{ByteSource, ReadError};

use crate::container::layout::{
    self, Block, ENTRY, HEADER_BLOCK, HEADER_USED, TOC_HEADER, TOC_MAGIC, small,
};
use crate::container::{Container, Entry, FORMAT, MAX_TOC_BYTES};

/// The newest commit of a file that is lost, or may be. What the file reads as can be whole
/// beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Lost {
    /// The generation of the commit, where the file still holds its table of contents or a
    /// header block that points to it.
    pub generation: Option<u64>,
    /// What says so: each one sentence, without a full stop.
    pub notes: Vec<String>,
}

/// Whether `file` has lost its newest commit, or may have: a header block or a table of contents
/// that is damaged, or the trace of a commit that was cut short, which no reader can tell apart.
/// The next commit and a compaction both remove what is left of it.
///
/// # Errors
///
/// [`ReadError::Backend`] when the source fails to deliver bytes.
pub fn lost_commit<S: ByteSource>(file: &Container<S>) -> Result<Option<Lost>, ReadError> {
    let mut lost = Lost {
        generation: file.recovered_from(),
        notes: Vec::new(),
    };
    if let Some(generation) = lost.generation {
        lost.notes.push(format!(
            "the table of contents of generation {generation} cannot be read: it is damaged, or \
             the file was cut short"
        ));
    }
    for index in 0..2u32 {
        if file.unreadable_block() == Some(index) {
            lost.notes.push(format!(
                "header block {index}, which cannot be read, may have held a newer commit"
            ));
            continue;
        }
        let head = header_block(file.source(), index, HEADER_USED)?;
        match layout::decode_header(&head, index, FORMAT) {
            Block::Valid(_) => {}
            // The first commit leaves the other block empty, and each later one has two.
            Block::Absent if file.generation() == 1 && head.iter().all(|&b| b == 0) => {}
            // Not the block the file reads from (that one is valid): a commit cut short
            // leaves any bytes here, and the next commit writes the block whole (§ 8).
            _ => lost.notes.push(format!(
                "header block {index} holds no valid header: it is damaged, or a commit was cut \
                 short"
            )),
        }
    }
    if lost.generation.is_none() && holds_newer_table(file)? {
        lost.generation = file.generation().checked_add(1);
        if let (Some(generation), true) = (lost.generation, lost.notes.is_empty()) {
            lost.notes.push(format!(
                "the file holds the table of contents of generation {generation}, and no header \
                 block points to it: that block was lost, or the commit was cut short"
            ));
        }
    }
    Ok((!lost.notes.is_empty()).then_some(lost))
}

/// The first `len` bytes of header block `index`, or those that the file has.
pub(super) fn header_block<S: ByteSource>(
    source: &S,
    index: u32,
    len: usize,
) -> Result<Vec<u8>, ReadError> {
    let start = u64::from(index) * HEADER_BLOCK as u64;
    let end = (start + len as u64).min(source.len());
    let mut block = vec![0u8; small(end.saturating_sub(start))];
    source.read_at(start, &mut block)?;
    Ok(block)
}

/// Whether the whole table of contents of a later commit lies after the end of the commit that
/// `file` reads as, where only a later commit writes (spec § 8). A commit sets the length of the
/// file to the padded end of its table, so the table is looked for from the end of the file, as
/// far back as one can be long. All that is read has one bound, that of one table, so that no
/// file can ask for more.
fn holds_newer_table<S: ByteSource>(file: &Container<S>) -> Result<bool, ReadError> {
    let source = file.source();
    let block = HEADER_BLOCK as u64;
    let first = (file.committed_len()).max(source.len().saturating_sub(MAX_TOC_BYTES + block));
    let mut room = MAX_TOC_BYTES;
    // The last block can be cut inside the padding of a table that is whole.
    let blocks = first.div_ceil(block)..source.len().div_ceil(block);
    for at in blocks.rev().map(|b| b * block) {
        let left = source.len() - at;
        let mut head = [0u8; TOC_HEADER];
        if left < TOC_HEADER as u64 {
            continue;
        }
        source.read_at(at, &mut head)?;
        if head[..8] != TOC_MAGIC {
            continue;
        }
        let entries = u64::from(u32_at(&head, 8)) * ENTRY as u64;
        let len = (entries + TOC_HEADER as u64).saturating_add(u64_at(&head, 16));
        if len > room.min(left) {
            continue;
        }
        room -= len;
        let mut table = vec![0u8; small(len)];
        source.read_at(at, &mut table)?;
        if layout::decode_toc(&table, at).is_ok_and(|entries| follows(file, &entries)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether `entries` are those of a commit made after the one that `file` reads as: what they
/// have before its end, it has too. A table that an older write left after that end, where the
/// system refused to cut the file (spec § 11), has a section where this commit wrote another.
fn follows<S: ByteSource>(file: &Container<S>, entries: &[Entry]) -> bool {
    let place = |e: &Entry| (e.offset, e.len, e.hash);
    let mut before = (entries.iter()).filter(|e| e.offset < file.committed_len());
    before.all(|e| file.get(&e.name).is_some_and(|own| place(own) == place(e)))
}
