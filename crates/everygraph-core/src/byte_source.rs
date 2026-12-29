// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`ByteSource`]: how every layer above reads bytes without knowing where they are.

use std::error::Error;
use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use crate::widen;

/// Positional, re-readable access to a fixed sequence of bytes.
///
/// A file, a memory map, an HTTP resource read by range requests and a `File` dropped on
/// a browser page are all byte sources. Parsers and readers are written against this
/// trait and never against any of those, which is what lets them run everywhere
/// (ADR 0002). The contract:
///
/// - **Positional.** There is no cursor. Every read names its offset and takes `&self`,
///   so several workers can read different parts of one source.
/// - **Chunked.** Callers read bounded pieces into buffers they own; nothing in the
///   trait requires the whole source to be in memory or even to fit in the address
///   space. That is why lengths and offsets are `u64` on every target.
/// - **Re-readable.** [`len`](Self::len) is constant, and reading the same range twice
///   yields the same bytes. Two-pass builders (count, then fill) depend on it. Something
///   that can be consumed only once, such as a pipe, must be spooled by its backend
///   before it is offered as a `ByteSource`. One backend states an exception: a memory
///   map of one range of a file (`everygraph_io::MmapSource::from_file_range`) is
///   re-readable inside that range only.
///
/// The trait does not require `Send` or `Sync`, because a browser `File` handle is
/// neither. Code that reads from several threads asks for `ByteSource + Sync`.
///
/// Two optional hooks have defaults that every backend may keep: [`as_slice`] for
/// backends whose bytes are already addressable (memory, a memory map), and [`advise`]
/// for backends that can act on a read-ahead or access-pattern hint. The native
/// backends live in `everygraph-io`; a later backend (HTTP ranges, `io_uring`, a browser
/// `File`) implements the same three methods and needs nothing else from this trait.
///
/// [`as_slice`]: Self::as_slice
/// [`advise`]: Self::advise
pub trait ByteSource {
    /// Total length in bytes.
    fn len(&self) -> u64;

    /// Whether the source has no bytes.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Fills `buf` with the bytes at `offset..offset + buf.len()`.
    ///
    /// The read is exact: on `Ok` the whole buffer has been filled. A backend whose
    /// underlying call may return fewer bytes loops until it is done. An empty `buf`
    /// succeeds for any `offset <= len()`.
    ///
    /// # Errors
    ///
    /// [`ReadError::OutOfBounds`] if the range is not entirely inside the source,
    /// [`ReadError::Backend`] if the backend failed, and [`ReadError::Damaged`] if the
    /// source knows that the bytes are not those that were written. In each case the
    /// contents of `buf` are unspecified.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError>;

    /// The whole source as one slice, when the backend already holds it in addressable
    /// memory (an in-memory buffer, a memory map); `None` otherwise, which is the
    /// default. When it is `Some`, its length is [`len`](Self::len) and its bytes are
    /// the ones [`read_at`](Self::read_at) returns, so a reader may use either. A source
    /// that finds them damaged gives `None` too, and `read_at` says why.
    fn as_slice(&self) -> Option<&[u8]> {
        None
    }

    /// The bytes of `range` as one slice, when the backend holds them in addressable
    /// memory; `None` otherwise, and for a range that is not inside the source. The
    /// default takes them from [`as_slice`](Self::as_slice). A backend that holds only
    /// part of its bytes in memory (a memory map of one range of a file) overrides it.
    fn slice(&self, range: Range<u64>) -> Option<&[u8]> {
        let start = usize::try_from(range.start).ok()?;
        let end = usize::try_from(range.end).ok()?;
        self.as_slice()?.get(start..end)
    }

    /// Tells the backend how `range` is about to be read. Advice only: it never fails,
    /// never changes what is read, and a backend may ignore it, which is the default.
    /// The part of `range` outside the source is ignored.
    ///
    /// On a cold memory-mapped graph, a whole BFS frontier asked for with
    /// [`AccessHint::WillNeed`] before it is touched is read many times faster
    /// (`docs/FINDINGS.md`, "Reading and writing files").
    fn advise(&self, range: Range<u64>, hint: AccessHint) {
        let _ = (range, hint);
    }
}

impl<S: ByteSource + ?Sized> ByteSource for &S {
    fn len(&self) -> u64 {
        (**self).len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        (**self).read_at(offset, buf)
    }

    fn as_slice(&self) -> Option<&[u8]> {
        (**self).as_slice()
    }

    fn slice(&self, range: Range<u64>) -> Option<&[u8]> {
        (**self).slice(range)
    }

    fn advise(&self, range: Range<u64>, hint: AccessHint) {
        (**self).advise(range, hint);
    }
}

/// How a range of a [`ByteSource`] is about to be read; see [`ByteSource::advise`].
/// The native backends pass it on to `madvise` or `posix_fadvise`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AccessHint {
    /// No particular pattern: undo an earlier hint.
    Normal,
    /// Front to back, once: read ahead aggressively.
    Sequential,
    /// Scattered small reads: do not read ahead.
    Random,
    /// The range will be read soon: start fetching it now.
    WillNeed,
}

/// Why a [`ByteSource::read_at`] failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum ReadError {
    /// The requested range is not entirely inside the source.
    OutOfBounds {
        /// Offset of the first byte requested.
        offset: u64,
        /// Number of bytes requested.
        len: u64,
        /// Length of the source.
        source_len: u64,
    },
    /// The backend could not deliver the bytes (I/O error, network failure, …).
    Backend(Box<dyn Error + Send + Sync>),
    /// The bytes are not those that were written: a source that knows their hash says so
    /// in place of giving them.
    Damaged {
        /// The part of the file that they are in.
        section: Arc<str>,
    },
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds {
                offset,
                len,
                source_len,
            } => write!(
                f,
                "read of {len} bytes at offset {offset} is outside a source of {source_len} bytes"
            ),
            Self::Backend(cause) => cause.fmt(f),
            Self::Damaged { section } => {
                write!(
                    f,
                    "the bytes of its section {section} are not those that were written"
                )
            }
        }
    }
}

impl Error for ReadError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::OutOfBounds { .. } | Self::Damaged { .. } => None,
            Self::Backend(cause) => Some(cause.as_ref()),
        }
    }
}

/// A [`ByteSource`] over bytes already in memory: a `Vec<u8>`, a `&[u8]`, an
/// `Arc<[u8]>`, or anything else that derefs to a byte slice.
#[derive(Clone, Debug, Default)]
pub struct MemorySource<B = Vec<u8>> {
    pub(crate) bytes: B,
}

impl<B: AsRef<[u8]>> MemorySource<B> {
    /// Wraps `bytes`. The bytes are not copied.
    pub const fn new(bytes: B) -> Self {
        Self { bytes }
    }
}

impl<B: AsRef<[u8]>> ByteSource for MemorySource<B> {
    fn len(&self) -> u64 {
        widen(self.bytes.as_ref().len())
    }

    fn as_slice(&self) -> Option<&[u8]> {
        Some(self.bytes.as_ref())
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        let bytes = self.bytes.as_ref();
        let wanted = buf.len();
        let out_of_bounds = || ReadError::OutOfBounds {
            offset,
            len: widen(wanted),
            source_len: widen(bytes.len()),
        };
        // An offset that does not fit in `usize` is past the end of anything in memory.
        let start = usize::try_from(offset).map_err(|_| out_of_bounds())?;
        let end = start.checked_add(wanted).ok_or_else(out_of_bounds)?;
        let range = bytes.get(start..end).ok_or_else(out_of_bounds)?;
        buf.copy_from_slice(range);
        Ok(())
    }
}
