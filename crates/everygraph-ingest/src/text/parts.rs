// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Parts of a text too long to keep, to sample it from
//! ([`TextReader::sampled_copy`](super::TextReader)).

use everygraph_core::{ByteSource, ReadError, Reservation, widen};

use super::tuning::Tuning;
use super::{TextError, find};

/// The length of a text and the bytes of some parts of it: a source that reads those parts
/// alone.
#[derive(Debug)]
pub struct Parts {
    pub(super) len: u64,
    pub(super) parts: Vec<Part>,
}

impl ByteSource for Parts {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        let read = self.parts.iter().find_map(|part| {
            let from = usize::try_from(offset.checked_sub(part.start)?).ok()?;
            part.bytes.get(from..from.checked_add(buf.len())?)
        });
        let bytes = read.ok_or_else(|| ReadError::Backend("a part that was not kept".into()))?;
        buf.copy_from_slice(bytes);
        Ok(())
    }
}

/// A chunk of a text and the rest of its last line.
#[derive(Debug)]
pub(super) struct Part {
    start: u64,
    /// Where it ends, as far as it is known: a step further while its last line goes on.
    end: u64,
    /// The end of the chunk.
    chunk: u64,
    bytes: Vec<u8>,
}

impl Part {
    /// The chunk `start..chunk`, not read yet, held in `held`.
    pub(super) fn new(start: u64, chunk: u64, held: &mut Reservation) -> Result<Self, TextError> {
        held.try_grow(chunk - start).map_err(TextError::Budget)?;
        Ok(Self {
            start,
            end: chunk,
            chunk,
            bytes: Vec::with_capacity(usize::try_from(chunk - start).unwrap_or(0)),
        })
    }

    /// Takes its bytes of `piece`, the text from `at` on, of a text of `len` bytes; whether
    /// it is whole.
    pub(super) fn take(
        &mut self,
        at: u64,
        piece: &[u8],
        len: u64,
        tuning: &Tuning,
        held: &mut Reservation,
    ) -> Result<bool, TextError> {
        let index = |offset: u64| {
            let from = offset.saturating_sub(at).min(widen(piece.len()));
            usize::try_from(from).unwrap_or(piece.len())
        };
        loop {
            let next = self.start + widen(self.bytes.len());
            self.bytes
                .extend_from_slice(&piece[index(next)..index(self.end)]);
            if self.start + widen(self.bytes.len()) < self.end {
                return Ok(false);
            }
            // As `TextReader::chunk_records` reads: in steps, up to the end of the line.
            let step = widen(self.bytes.len()).min(widen(tuning.step));
            let last = &self.bytes[self.bytes.len() - usize::try_from(step).unwrap_or(0)..];
            let ended = if self.end == self.chunk {
                last.last() == Some(&b'\n')
            } else {
                find(b'\n', last).is_some()
            };
            if ended || self.end == len || self.end - self.chunk > widen(tuning.max_line) {
                return Ok(true);
            }
            let more = (len - self.end).min(widen(tuning.step));
            held.try_grow(more).map_err(TextError::Budget)?;
            self.bytes.reserve_exact(usize::try_from(more).unwrap_or(0));
            self.end += more;
        }
    }
}

/// Why the source is decompressed no further.
pub(super) enum Ended {
    /// The parts are whole.
    Whole,
    Stopped,
    Text(TextError),
}

impl From<TextError> for Ended {
    fn from(e: TextError) -> Self {
        Self::Text(e)
    }
}
