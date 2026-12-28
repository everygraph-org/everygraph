// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`Stored`]: one adjacency in every storage the sources read.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use everygraph_core::{ByteSource, Memory, ReadMode, ReadModes};
use everygraph_format::adjacency::{Adjacency, AdjacencyIndex, Encoded, ListWriter, encode};
use everygraph_io::{FileRange, MmapSource};

/// `lists` encoded, one for each node, with the flag of an adjacency that has a `.events` section
/// when `events`: [`encode`] gives it none.
///
/// # Panics
///
/// If a list does not strictly increase.
#[must_use]
pub fn encoded<L>(lists: impl IntoIterator<Item = L>, events: bool) -> Encoded
where
    L: IntoIterator<Item = u32, IntoIter: ExactSizeIterator>,
{
    let mut writer = ListWriter::new(&Memory::unlimited(), 0).unwrap();
    let mut data = Vec::new();
    for list in lists {
        writer.push(list, &mut data).unwrap();
    }
    let index = writer.finish(events, &mut data).unwrap();
    Encoded { index, data }
}

/// One adjacency in every storage the sources read: the codec's bytes in the heap and in a
/// file, mapped and streamed in each read mode. The file is removed on drop.
#[derive(Debug)]
pub struct Stored {
    index: AdjacencyIndex,
    data: Vec<u8>,
    map: MmapSource,
    part: FileRange,
    path: PathBuf,
}

impl Drop for Stored {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Stored {
    /// Encodes the lists `offsets`, `targets` and writes the data part to a new file
    /// under `dir` (an integration test passes `env!("CARGO_TARGET_TMPDIR")`).
    ///
    /// # Panics
    ///
    /// If the lists do not encode or the file cannot be written or opened.
    #[must_use]
    pub fn new(offsets: &[u64], targets: &[u32], dir: &Path) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        std::fs::create_dir_all(dir).unwrap();
        let k = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("stored-{}-{k}.data", std::process::id()));
        let encoded = encode(offsets, targets).unwrap();
        std::fs::write(&path, &encoded.data).unwrap();
        let len = encoded.data.len() as u64;
        Self {
            index: encoded.index,
            data: encoded.data,
            map: MmapSource::open(&path).unwrap(),
            part: FileRange::new(&std::fs::File::open(&path).unwrap(), 0..len).unwrap(),
            path,
        }
    }

    /// The index.
    #[must_use]
    pub fn index(&self) -> &AdjacencyIndex {
        &self.index
    }

    /// The data part in the heap.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// The adjacency over the data part in the heap.
    ///
    /// # Panics
    ///
    /// Never: the index and the data are the encoder's.
    #[must_use]
    pub fn adjacency(&self) -> Adjacency<'_> {
        Adjacency::new(&self.index, &self.data).unwrap()
    }

    /// The data part mapped.
    #[must_use]
    pub fn map(&self) -> &MmapSource {
        &self.map
    }

    /// The data part read by position, through the page cache.
    #[must_use]
    pub fn file(&self) -> &(dyn ByteSource + Sync) {
        self.part.stream(ReadMode::Buffered).0
    }

    /// The data part streamed in `mode`, and the read mode it reads in: a file that
    /// cannot read direct reads buffered.
    #[must_use]
    pub fn stream(&self, mode: ReadMode) -> (&(dyn ByteSource + Sync), ReadMode) {
        self.part.stream(mode)
    }

    /// The file of the data part.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}
