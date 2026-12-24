// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The sizes and hashes of kept files.

use std::io;
use std::path::Path;

use everygraph_core::{ByteSource, widen};
use everygraph_format::container::Container;
use xxhash_rust::xxh3::Xxh3;

use super::Store;
use crate::build::{Progress, Stoppable};

/// Size and hash of the file at `path` (XXH3-128 of its bytes), read through `store`
/// until `progress` asks to stop.
pub(super) fn file_hash<F: Store>(
    store: &F,
    path: &Path,
    progress: &dyn Progress,
) -> io::Result<(u64, String)> {
    let source = Stoppable {
        source: store.open(path)?,
        progress,
    };
    let mut hasher = Xxh3::new();
    let mut buf = vec![0_u8; 1 << 20];
    let mut at = 0;
    while at < source.len() {
        let n = usize::try_from((source.len() - at).min(widen(buf.len()))).unwrap_or(0);
        source
            .read_at(at, &mut buf[..n])
            .map_err(io::Error::other)?;
        hasher.update(&buf[..n]);
        at += widen(n);
    }
    Ok((source.len(), format!("{:032x}", hasher.digest128())))
}

/// Size and hash of the graph file at `path`: its length and XXH3-128 of its table of
/// contents (names, kinds, lengths and BLAKE3 hashes of its sections). With `verify`,
/// every section is first read against its hash, until `verify` asks to stop.
pub(super) fn graph_hash<F: Store>(
    store: &F,
    path: &Path,
    verify: Option<&dyn Progress>,
) -> io::Result<(u64, String)> {
    let source = store.open(path)?;
    let len = source.len();
    let file = Container::open(source).map_err(io::Error::other)?;
    if let Some(progress) = verify {
        let source = Stoppable {
            source: file.source(),
            progress,
        };
        Container::open(source)
            .and_then(|f| f.verify_all())
            .map_err(io::Error::other)?;
    }
    let mut hasher = Xxh3::new();
    for e in file.entries() {
        hasher.update(e.name.as_bytes());
        hasher.update(&[0]);
        hasher.update(&e.kind.code().to_le_bytes());
        hasher.update(&e.len.to_le_bytes());
        hasher.update(&e.hash);
    }
    Ok((len, format!("{:032x}", hasher.digest128())))
}
