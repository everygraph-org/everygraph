// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `.events` section of an adjacency (`docs/spec/eg-adjacency.md` § 3.1): where the
//! events of each entry start, for a graph that keeps repeated pairs as events.

use std::cell::Cell;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use everygraph_core::le::{u32_at, u64_at};
use everygraph_core::{index as to_usize, widen};

use super::ef::{EliasFano, InPlace, Places};
use super::{AdjacencyIndex, EncodeError, FormatError};

const MAGIC: [u8; 8] = *b"EGADJEVT";
const VERSION: u32 = 1;
/// Bytes of the header.
const HEADER: usize = 32;

/// The event offsets of an adjacency, read from its `.events` section.
///
/// [`parse`](Self::parse) checks the header and the length; the rest of the section is
/// checked at its first use, before any value read from it is returned
/// (`docs/spec/eg-adjacency.md` § 5), so that a kernel that never asks pays nothing.
#[derive(Debug)]
pub struct AdjacencyEvents<'a> {
    bytes: &'a [u8],
    entries: u64,
    events: u64,
    sequence: OnceLock<Result<EliasFano, FormatError>>,
    places: Option<Arc<EventPlaces>>,
}

impl<'a> AdjacencyEvents<'a> {
    /// Reads the header of `bytes`, the `.events` section of the adjacency of `index`.
    ///
    /// # Errors
    ///
    /// [`FormatError::Invalid`] when the index does not announce the section (flag bit
    /// 1), when the entries differ from the index's, or when the section has no more
    /// events than entries; [`FormatError::Truncated`], [`FormatError::BadMagic`],
    /// [`FormatError::UnsupportedVersion`], [`FormatError::UnsupportedFlags`] and
    /// [`FormatError::Length`] as for an index.
    pub fn parse(bytes: &'a [u8], index: &AdjacencyIndex) -> Result<Self, FormatError> {
        let header = bytes.get(..HEADER).ok_or(FormatError::Truncated)?;
        if header[..8] != MAGIC {
            return Err(FormatError::BadMagic);
        }
        let word = |at| u32_at(header, at);
        let long = |at| u64_at(header, at);
        if word(8) != VERSION {
            return Err(FormatError::UnsupportedVersion(word(8)));
        }
        if word(12) != 0 {
            return Err(FormatError::UnsupportedFlags(word(12)));
        }
        let (entries, events) = (long(16), long(24));
        if !index.has_events() {
            return Err(FormatError::Invalid(
                "a .events section for an index without flag bit 1",
            ));
        }
        if entries != index.entries() {
            return Err(FormatError::Invalid(
                ".events entries differ from the index",
            ));
        }
        if events <= entries {
            return Err(FormatError::Invalid(
                "a .events section with no repeated pair",
            ));
        }
        let expected = events_section_bytes(entries, events)
            .ok_or(FormatError::Invalid(".events section too large"))?;
        let actual = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if expected != actual {
            return Err(FormatError::Length { expected, actual });
        }
        Ok(Self {
            bytes,
            entries,
            events,
            sequence: OnceLock::new(),
            places: None,
        })
    }

    /// Entries of the adjacency.
    #[must_use]
    pub fn entries(&self) -> u64 {
        self.entries
    }

    /// Stored events of the adjacency: the rows of a per-event column.
    #[must_use]
    pub fn events(&self) -> u64 {
        self.events
    }

    /// Checks the whole section: the structure of the sequence, and that it starts at
    /// 0, ends at [`events`](Self::events) and strictly increases (every entry has an
    /// event). Done once; every accessor calls it first.
    ///
    /// # Errors
    ///
    /// [`FormatError::Invalid`] naming the first problem.
    pub fn check(&self) -> Result<(), FormatError> {
        self.sequence().map(|_| ())
    }

    fn sequence(&self) -> Result<&EliasFano, FormatError> {
        self.sequence
            .get_or_init(|| {
                let len = self.entries + 1;
                let body = &self.bytes[HEADER..];
                let ef = EliasFano::read(body, len, self.events).map_err(FormatError::Invalid)?;
                let mut previous = None;
                for x in ef.iter_from(0) {
                    if previous.is_some_and(|p| x <= p) || (previous.is_none() && x != 0) {
                        return Err(FormatError::Invalid(
                            "event offsets do not start at 0 and strictly increase",
                        ));
                    }
                    previous = Some(x);
                }
                if previous != Some(self.events) {
                    return Err(FormatError::Invalid("event offsets do not end at events"));
                }
                Ok(ef)
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    /// The event offsets of entry `entry`: where its events are in a per-event column.
    ///
    /// # Errors
    ///
    /// As [`check`](Self::check).
    ///
    /// # Panics
    ///
    /// If `entry` is not below [`entries`](Self::entries).
    pub fn event_range(&self, entry: u64) -> Result<Range<u64>, FormatError> {
        assert!(entry < self.entries, "entry {entry} of {}", self.entries);
        let at = to_usize(entry);
        let (start, end) = self.sequence()?.get_pair(at);
        Ok(start..end)
    }

    /// The number of stored events of every entry, in entry order.
    ///
    /// # Errors
    ///
    /// As [`check`](Self::check).
    pub fn multiplicities(&self) -> Result<impl Iterator<Item = u64> + '_, FormatError> {
        self.multiplicities_from(0)
    }

    /// The number of stored events of every entry from `entry` on, in entry order.
    ///
    /// # Errors
    ///
    /// As [`check`](Self::check).
    ///
    /// # Panics
    ///
    /// If `entry` is above [`entries`](Self::entries).
    pub fn multiplicities_from(
        &self,
        entry: u64,
    ) -> Result<impl Iterator<Item = u64> + '_, FormatError> {
        assert!(entry <= self.entries, "entry {entry} of {}", self.entries);
        let at = to_usize(entry);
        let mut offsets = self.sequence()?.iter_from(at);
        let mut previous = offsets.next().unwrap_or(0);
        Ok(offsets.map(move |x| {
            let m = x - previous;
            previous = x;
            m
        }))
    }
}

/// Where the events of each entry are, for a reader of a few of them, which decodes no more
/// than those: a place for each few thousand entries, found by one pass over the section and
/// kept for as long as the graph is open.
#[derive(Debug)]
pub struct EventPlaces(Places);

impl EventPlaces {
    /// Bytes of those of an adjacency of `entries` entries.
    #[must_use]
    pub const fn bytes(entries: u64) -> u64 {
        InPlace::places_bytes(entries.saturating_add(1))
    }

    /// Those of `events`.
    ///
    /// # Errors
    ///
    /// [`FormatError::Invalid`] for a section without a place for each entry.
    pub fn of(events: &AdjacencyEvents<'_>) -> Result<Self, FormatError> {
        let places = events.in_place().and_then(|sequence| sequence.places());
        places
            .map(Self)
            .ok_or(FormatError::Invalid("event offsets that cannot be read"))
    }
}

impl AdjacencyEvents<'_> {
    /// The same, for a reader of a few entries: [`offsets`](Self::offsets) reads them where
    /// they lie by `places`, which are those of this section, and nothing else is read.
    #[must_use]
    pub fn with_places(self, places: Arc<EventPlaces>) -> Self {
        Self {
            places: Some(places),
            ..self
        }
    }

    /// Whether it reads a few entries where they lie.
    #[must_use]
    pub const fn has_places(&self) -> bool {
        self.places.is_some()
    }

    fn in_place(&self) -> Option<InPlace<'_>> {
        InPlace::new(&self.bytes[HEADER..], self.entries + 1, self.events)
    }

    /// Writes to `out` where the events of the entries from `entry` on start, and at its end
    /// where those of the last of them end: one more offset than entries. With
    /// [`places`](Self::with_places) it reads and checks those alone.
    ///
    /// # Errors
    ///
    /// [`FormatError::Invalid`] for offsets that do not rise from 0 to
    /// [`events`](Self::events); as [`check`](Self::check) without places.
    ///
    /// # Panics
    ///
    /// If `out` is empty or reaches past the entries.
    pub fn offsets(&self, entry: u64, out: &mut [u64]) -> Result<(), FormatError> {
        let last = entry + widen(out.len()) - 1;
        assert!(last <= self.entries, "entry {last} of {}", self.entries);
        let Some(places) = &self.places else {
            let offsets = self.sequence()?.iter_from(to_usize(entry));
            for (out, offset) in out.iter_mut().zip(offsets) {
                *out = offset;
            }
            return Ok(());
        };
        let read = self
            .in_place()
            .and_then(|sequence| sequence.read(&places.0, entry, out));
        let rises = out.windows(2).all(|w| w[0] < w[1]);
        let end = out[out.len() - 1];
        let ends = (entry > 0 || out[0] == 0)
            && end <= self.events
            && (last < self.entries || end == self.events);
        if read.is_some() && rises && ends {
            Ok(())
        } else {
            Err(FormatError::Invalid(
                "event offsets do not rise from 0 to the number of events",
            ))
        }
    }
}

/// Bytes of the `.events` section of an adjacency with `entries` entries and `events`
/// stored events, or `None` if they cannot be counted in a `u64`. A size: a target too
/// small for the section gets it too, and [`encode_events`] refuses there.
#[must_use]
pub fn events_section_bytes(entries: u64, events: u64) -> Option<u64> {
    EliasFano::stored_bytes(entries.checked_add(1)?, events)?.checked_add(widen(HEADER))
}

/// The `.events` section (`docs/spec/eg-adjacency.md` § 3.1) of an adjacency with
/// `entries` entries, from the number of stored events of each entry, in entry order;
/// they add up to `events`. Write it only when some entry has more than one event: a
/// section in which every entry has one is refused here, as readers refuse it.
///
/// The section is built in memory; [`events_section_bytes`] gives its size, twice of
/// which is held at the end.
///
/// # Errors
///
/// [`EncodeError::Offsets`] when `events` is not above `entries`, or `multiplicities` does
/// not yield `entries` values of at least 1 that add up to `events`;
/// [`EncodeError::OutOfMemory`] when the section cannot be allocated.
pub fn encode_events(
    entries: u64,
    events: u64,
    multiplicities: impl IntoIterator<Item = u64>,
) -> Result<Vec<u8>, EncodeError> {
    if events <= entries {
        return Err(EncodeError::Offsets(
            "a .events section needs more events than entries",
        ));
    }
    let bytes = events_section_bytes(entries, events)
        .ok_or(EncodeError::OutOfMemory { bytes: u64::MAX })?;
    let oom = EncodeError::OutOfMemory { bytes };
    let len = usize::try_from(entries)
        .ok()
        .and_then(|e| e.checked_add(1))
        .ok_or(oom.clone())?;
    let (count, sum, valid) = (Cell::new(0_u64), Cell::new(0_u64), Cell::new(true));
    let mut multiplicities = multiplicities.into_iter();
    let offsets = multiplicities.by_ref().map(|m| {
        count.set(count.get() + 1);
        let next = sum.get().checked_add(m).filter(|&s| m >= 1 && s <= events);
        valid.set(valid.get() && next.is_some());
        sum.set(next.unwrap_or(events));
        sum.get()
    });
    // Padded with `events`, so that a short iterator still makes a whole sequence
    // (and is refused below).
    let values = std::iter::once(0)
        .chain(offsets)
        .chain(std::iter::repeat(events));
    let sequence = EliasFano::from_values(len, events, values).ok_or(oom.clone())?;
    let more = multiplicities.next().is_some();
    if more || !valid.get() || count.get() != entries || sum.get() != events {
        return Err(EncodeError::Offsets(
            "the multiplicities are not `entries` values of at least 1 adding up to `events`",
        ));
    }
    let mut out = Vec::new();
    // `from_values` built the sequence, so the bits of each part count in a `usize`: on a
    // 32-bit target each part has fewer than 2^26 words, and the section at most
    // 2^30 + 16 bytes.
    out.try_reserve_exact(to_usize(bytes)).map_err(|_| oom)?;
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&entries.to_le_bytes());
    out.extend_from_slice(&events.to_le_bytes());
    sequence.write(&mut out);
    Ok(out)
}
