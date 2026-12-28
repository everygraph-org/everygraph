// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the crate's tests share, each helper once.

#![allow(dead_code, reason = "each test crate uses a part of it")]

use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use everygraph_core::{ByteSource, ReadError};

pub mod arrays;
pub mod build;
// Positioned reads through `FileExt`; its tests (heap_peak, retention) are Unix-only.
#[cfg(unix)]
pub mod dictionary;
pub mod parquet;
pub mod stores;

/// The names in directory `dir`, sorted.
pub fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// `bytes` as one gzip member.
pub fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

/// The rows of `g` as a tab-separated edge list; a header when it has none.
pub fn text_of(g: &everygraph_oracle::graph::Graph) -> Vec<u8> {
    if g.src.is_empty() {
        return b"from\tto\n".to_vec();
    }
    let mut text = Vec::new();
    for (u, v) in g.src.iter().zip(&g.dst) {
        text.extend_from_slice(format!("{u}\t{v}\n").as_bytes());
    }
    text
}

/// A source that gives other bytes once `switched` is set: a file overwritten in
/// place, or cut short (reads past its new end fail as a truncated file's do).
pub struct Changing {
    before: Vec<u8>,
    after: Vec<u8>,
    pub switched: Arc<AtomicBool>,
}

impl Changing {
    pub fn new(before: Vec<u8>, after: Vec<u8>) -> Self {
        Self {
            before,
            after,
            switched: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl ByteSource for Changing {
    fn len(&self) -> u64 {
        u64::try_from(self.before.len()).unwrap()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        let bytes = if self.switched.load(Ordering::Relaxed) {
            &self.after
        } else {
            &self.before
        };
        let start = usize::try_from(offset).unwrap();
        match bytes.get(start..start + buf.len()) {
            Some(src) => {
                buf.copy_from_slice(src);
                Ok(())
            }
            None => Err(ReadError::Backend(Box::new(std::io::Error::from(
                std::io::ErrorKind::UnexpectedEof,
            )))),
        }
    }
}
