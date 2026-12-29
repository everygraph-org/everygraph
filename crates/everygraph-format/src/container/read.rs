// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Opening a container and reading its sections (`docs/spec/eg-container.md` § 7).

use std::ops::Range;
use std::sync::{Arc, OnceLock};

use everygraph_core::{
    AccessHint, ByteSource, Memory, MemoryError, MemoryKind, ReadError, Reservation,
};

use super::blocks::{BLOCK, Blocks, Checks, WholeCheck, checks_bytes, held_bytes};
use super::layout::{self, Block, HEADER_BLOCK, Header, KNOWN_REQUIRED, padded, small};
use super::{
    Codec, ContainerError, DAMAGED, Entry, FORMAT, GRAPH_INDEX, GraphIdentity, HEADER_BYTES, Kind,
    MAX_PROVENANCE_BYTES, Provenance, SEGMENT_PREFIX,
};
use crate::adjacency::DataPart;

/// The most bytes read at a time when a section is hashed from a source that is not in
/// memory: the buffer that [`Container::verify`] holds.
pub const HASH_CHUNK: usize = 1 << 20;

/// What the values that check the blocks of a file are held as ([`Container::within`]).
pub const CHECKS: &str = "the values of the blocks";

/// An opened `.eg` container: the committed table of contents of a [`ByteSource`].
///
/// Opening reads the two header blocks (one read of their first 4,224 bytes) and the table
/// of contents they point to (one read), and nothing else; sections are read when asked
/// for, and each block of them is checked at its first read ([`section`](Self::section)).
/// The source must not change while the container is open (the `ByteSource` contract): a
/// writer commits to the file by appending, so a container opened before a commit keeps
/// reading the state it opened.
#[derive(Debug)]
pub struct Container<S> {
    source: S,
    header: Header,
    entries: Vec<Entry>,
    /// The blocks of each section, in the order of `entries`, once it was asked for.
    blocks: Vec<OnceLock<Blocks>>,
    /// What holds the blocks in the caller's memory.
    held: Option<Reservation>,
    recovered_from: Option<u64>,
    unreadable_block: Option<u32>,
    /// The graph identity, read from the graph's provenance record on first use.
    pub(super) identity: OnceLock<GraphIdentity>,
}

/// What the header read found.
struct Heads {
    blocks: [Block; 2],
    /// A block the source failed to read (the other one could be read).
    unreadable: Option<u32>,
    /// The error, kept for when no block turns out valid.
    error: Option<ReadError>,
}

/// Reads the two header blocks: in one read, and if the source fails, one read per
/// block, so that one unreadable sector does not hide the other block.
fn read_headers<S: ByteSource>(source: &S) -> Result<Heads, ContainerError> {
    let used = layout::HEADER_USED;
    let mut head = [0u8; HEADER_BLOCK + layout::HEADER_USED];
    let head_len = small(source.len()).min(head.len());
    let error = match source.read_at(0, &mut head[..head_len]) {
        Ok(()) => {
            return Ok(Heads {
                blocks: [
                    layout::decode_header(&head[..head_len.min(used)], 0, FORMAT),
                    layout::decode_header(
                        head.get(HEADER_BLOCK..head_len).unwrap_or(&[]),
                        1,
                        FORMAT,
                    ),
                ],
                unreadable: None,
                error: None,
            });
        }
        Err(e @ ReadError::Backend(_)) => e,
        Err(e) => return Err(e.into()),
    };
    let mut blocks = [Block::Absent, Block::Absent];
    let mut unreadable = Vec::with_capacity(2);
    for ((index, start), block) in [(0u32, 0usize), (1, HEADER_BLOCK)]
        .into_iter()
        .zip(blocks.iter_mut())
    {
        let end = (start + used).min(head_len);
        if start >= end {
            continue;
        }
        let mut b = [0u8; layout::HEADER_USED];
        match source.read_at(start as u64, &mut b[..end - start]) {
            Ok(()) => *block = layout::decode_header(&b[..end - start], index, FORMAT),
            Err(ReadError::Backend(_)) => unreadable.push(index),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(Heads {
        blocks,
        // Both unreadable: `open` finds no valid block and returns the error.
        unreadable: (unreadable.len() == 1).then(|| unreadable[0]),
        error: (!unreadable.is_empty()).then_some(error),
    })
}

impl<S: ByteSource> Container<S> {
    /// Opens the container held by `source`.
    ///
    /// The newest valid header block is used (block 0 on a tie). If the table of
    /// contents it points to cannot be used — its hash does not match, it breaks a rule
    /// of the specification, it lies outside the source, or the source fails to read it
    /// — and the other block is valid, that older commit is opened instead, and
    /// [`recovered_from`](Self::recovered_from) says so: the protocol of
    /// [`Writer::commit`](super::Writer::commit) never leaves such a file, but a disk
    /// that acknowledged a sync it had not done, a bad sector or a failing network can.
    /// If the source fails to read one header block but not the other, the other is
    /// used and [`unreadable_block`](Self::unreadable_block) says so. A caller that
    /// would rather retry than read an older commit checks both.
    ///
    /// # Errors
    ///
    /// [`ContainerError::NotAContainer`] or [`ContainerError::NotCommitted`] when no header
    /// block is valid; [`ContainerError::UnsupportedByteOrder`],
    /// [`ContainerError::UnsupportedVersion`] or [`ContainerError::UnsupportedFeatures`]
    /// for a file this reader does not understand (a foreign header block refuses the
    /// file even when the other block is valid); [`ContainerError::Corrupt`] when the
    /// table of contents breaks the specification; [`ContainerError::Read`] when the
    /// source fails.
    pub fn open(source: S) -> Result<Self, ContainerError> {
        let heads = read_headers(&source)?;
        let mut valid: Vec<Header> = Vec::with_capacity(2);
        let mut foreign = None;
        let mut any_magic = false;
        for block in heads.blocks {
            match block {
                Block::Valid(h) => valid.push(h),
                Block::Foreign(e) => foreign = Some(e),
                Block::Torn => any_magic = true,
                Block::Absent => {}
            }
        }
        // Newest first; on a tie, block 0.
        valid.sort_by_key(|h| (std::cmp::Reverse(h.generation), h.block));
        // A foreign block (another number of the format, another byte order) refuses the file
        // even beside a valid one: it may hold the newest commit, and no tear can make
        // one (spec § 2, § 7).
        if let Some(e) = foreign {
            return Err(e);
        }
        let Some(newest) = valid.first().copied() else {
            return Err(match heads.error {
                Some(e) => ContainerError::Read(e),
                None if any_magic => ContainerError::NotCommitted,
                None => ContainerError::NotAContainer,
            });
        };
        let mut first_error = None;
        for (position, header) in valid.iter().enumerate() {
            // A commit that needs a feature this reader lacks is refused, not skipped.
            let unknown = header.required & !KNOWN_REQUIRED;
            if unknown != 0 {
                return Err(ContainerError::UnsupportedFeatures { required: unknown });
            }
            // Any failure of a table — damage, a rule broken, the source failing — opens
            // the older commit instead, and says so (spec § 7).
            match read_toc(&source, header) {
                Ok(entries) => {
                    return Ok(Self {
                        source,
                        header: *header,
                        blocks: entries.iter().map(|_| OnceLock::new()).collect(),
                        held: None,
                        entries,
                        // Whenever the block used is not the first in order, a tie
                        // included: an update then needs consent.
                        recovered_from: (position > 0).then_some(newest.generation),
                        unreadable_block: heads.unreadable,
                        identity: OnceLock::new(),
                    });
                }
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        Err(first_error.unwrap_or(ContainerError::NotCommitted))
    }

    /// The same container, with what checks the blocks of its sections held in `memory`: at
    /// once that of all, so that no section that is read later asks for more. It is 1/32,768 of
    /// the file.
    ///
    /// # Errors
    ///
    /// [`ContainerError::Memory`] when they do not fit.
    pub fn within(mut self, memory: &Memory) -> Result<Self, ContainerError> {
        let held = memory.reserve(CHECKS, MemoryKind::Anonymous, self.checks_bytes());
        self.held = Some(held.map_err(MemoryError::Budget)?);
        Ok(self)
    }

    /// Bytes that [`within`](Self::within) takes, as [`CHECKS`].
    #[must_use]
    pub fn checks_bytes(&self) -> u64 {
        let len = self.source.len();
        let sections = self.entries.iter();
        sections.map(|e| held_bytes(e.len.min(len))).sum()
    }

    /// Bytes that its memory holds for it ([`within`](Self::within)).
    #[must_use]
    pub fn held_bytes(&self) -> u64 {
        self.held.as_ref().map_or(0, Reservation::bytes)
    }

    /// The number of commits that led to this state (1 for a file written once).
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.header.generation
    }

    /// The optional feature bits of the file (none are defined).
    #[must_use]
    pub fn optional_features(&self) -> u64 {
        self.header.optional
    }

    /// The generation of a newer commit that could not be read, when the file was
    /// opened from a block other than the first in order (see [`open`](Self::open));
    /// `None` normally. On a tie whose block 0 is unusable it is the generation of
    /// both blocks.
    #[must_use]
    pub fn recovered_from(&self) -> Option<u64> {
        self.recovered_from
    }

    /// The header block the source failed to read, when the file was opened from the
    /// other one; `None` normally. That block may have held a newer commit.
    #[must_use]
    pub fn unreadable_block(&self) -> Option<u32> {
        self.unreadable_block
    }

    /// Every section, in increasing byte order of name, unknown kinds included.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Bytes of its table of contents.
    #[must_use]
    pub fn table_bytes(&self) -> u64 {
        self.header.toc_len
    }

    /// The section named `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.position(name).map(|i| &self.entries[i])
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.entries.binary_search_by(|e| (*e.name).cmp(name)).ok()
    }

    fn entry(&self, name: &str) -> Result<&Entry, ContainerError> {
        self.get(name)
            .ok_or_else(|| ContainerError::NoSuchSection(name.to_owned()))
    }

    /// The content of section `name`, as a byte source of its own, which checks each block of
    /// it at its first read (spec § 7). The values of its blocks are read when the section is
    /// asked for the first time.
    ///
    /// # Errors
    ///
    /// [`ContainerError::NoSuchSection`], or [`ContainerError::UnsupportedCodec`] when
    /// its codec is not [`Codec::NONE`]; [`ReadError::Damaged`] when the values of its
    /// blocks are not those that were written; [`ContainerError::Read`].
    pub fn section(&self, name: &str) -> Result<Section<'_, S>, ContainerError> {
        let (at, entry) = self.readable(name)?;
        Ok(self.checked(at, entry)?)
    }

    fn checked<'a>(&'a self, at: usize, entry: &Entry) -> Result<Section<'a, S>, ReadError> {
        let cell = &self.blocks[at];
        let blocks = match cell.get() {
            Some(blocks) => blocks,
            None => {
                let loaded = Blocks::load(&self.source, entry)?;
                cell.get_or_init(|| loaded)
            }
        };
        Ok(Section {
            blocks: Some(blocks),
            ..Section::unchecked(&self.source, entry)
        })
    }

    /// The section named `name` and its place in the table of contents, when this reader knows
    /// its codec.
    pub(crate) fn readable(&self, name: &str) -> Result<(usize, &Entry), ContainerError> {
        let at = self.position(name);
        let at = at.ok_or_else(|| ContainerError::NoSuchSection(name.to_owned()))?;
        let entry = &self.entries[at];
        match entry.codec {
            Codec::NONE => Ok((at, entry)),
            codec => Err(ContainerError::UnsupportedCodec {
                name: entry.name.to_string(),
                codec,
            }),
        }
    }

    /// The content of section `name`, as [`section`](Self::section); `None` when the file has
    /// none that this reader can read.
    ///
    /// # Errors
    ///
    /// [`ReadError::Damaged`]; the errors of the source.
    pub fn find(&self, name: &str) -> Result<Option<Section<'_, S>>, ReadError> {
        match self.readable(name) {
            Ok((at, entry)) => self.checked(at, entry).map(Some),
            Err(_) => Ok(None),
        }
    }

    /// [`section`](Self::section) with no check of its blocks: for a reader that has read the
    /// whole of it before, as `verify` does.
    pub(crate) fn unchecked(&self, name: &str) -> Result<Section<'_, S>, ContainerError> {
        let (_, entry) = self.readable(name)?;
        Ok(Section::unchecked(&self.source, entry))
    }

    /// Reads the whole of section `name`: whether its bytes match their hash, the values of its
    /// blocks are theirs, and the padding is zero.
    ///
    /// # Errors
    ///
    /// [`ReadError::Damaged`] when one does not; [`ContainerError::NoSuchSection`]; the other
    /// [`ContainerError::Read`] when the source fails or is too short.
    pub fn verify(&self, name: &str) -> Result<(), ContainerError> {
        let entry = self.entry(name)?;
        match check_section(&self.source, entry, HASH_CHUNK, |_, _| {
            Ok::<_, ReadError>(())
        })? {
            None => Ok(()),
            Some(_) => Err(ReadError::Damaged {
                section: Arc::clone(&entry.name),
            }
            .into()),
        }
    }

    /// [`verify`](Self::verify) for every section, in offset order; then that the
    /// table of contents' padding is zero and the file reaches the committed end
    /// (opening checks neither).
    ///
    /// # Errors
    ///
    /// The first section that fails; [`ContainerError::Corrupt`] for the table's
    /// padding or a file that ends inside it.
    pub fn verify_all(&self) -> Result<(), ContainerError> {
        let mut by_offset: Vec<&Entry> = self.entries.iter().collect();
        by_offset.sort_by_key(|e| e.offset);
        by_offset.iter().try_for_each(|e| self.verify(&e.name))?;
        let toc_end = self.header.toc_offset + self.header.toc_len;
        let mut pad = vec![0u8; small(self.committed_len() - toc_end)];
        match self.source.read_at(toc_end, &mut pad) {
            Ok(()) if pad.iter().all(|&b| b == 0) => Ok(()),
            Err(e @ ReadError::Backend(_)) => Err(e.into()),
            _ => Err(ContainerError::Corrupt(
                "the table of contents' padding is not zero, or the file ends inside it",
            )),
        }
    }

    /// The provenance record of section `name`, if it has one.
    ///
    /// # Errors
    ///
    /// [`ContainerError::NoSuchSection`]; [`ContainerError::InvalidProvenance`] or
    /// [`ContainerError::TooLarge`] for a record that cannot be decoded;
    /// [`ContainerError::Read`].
    pub fn provenance(&self, name: &str) -> Result<Option<Provenance>, ContainerError> {
        match &self.entry(name)?.provenance {
            None => Ok(None),
            Some(record) => self.read_provenance(record).map(Some),
        }
    }

    /// Decodes the provenance record stored in section `name`.
    ///
    /// # Errors
    ///
    /// As [`provenance`](Self::provenance), and [`ContainerError::NotProvenance`] when the
    /// section is not a provenance record.
    pub fn read_provenance(&self, name: &str) -> Result<Provenance, ContainerError> {
        read_record(&self.source, self.entry(name)?)
    }

    /// The record of the graph: the one that `adjacency.out.index` refers to. The identity,
    /// the options and the names of the columns are read from it and from no other (spec § 6).
    ///
    /// # Errors
    ///
    /// [`ContainerError::NoSuchSection`] when the file holds no graph;
    /// [`ContainerError::NoIdentity`] when its index refers to no record; the errors of
    /// [`read_provenance`](Self::read_provenance).
    pub fn graph_record(&self) -> Result<Provenance, ContainerError> {
        self.provenance(GRAPH_INDEX)?
            .ok_or(ContainerError::NoIdentity)
    }

    /// The end of the committed part of the file: the end of the TOC's padding. A
    /// writer appends from here; anything after it is left over from a write that was
    /// never committed.
    #[must_use]
    pub fn committed_len(&self) -> u64 {
        padded(self.header.toc_offset, self.header.toc_len)
    }

    /// The same commit, read from `source` from now on: nothing is read again, so a
    /// commit by another writer since this container was opened cannot make the two
    /// disagree. For a map of [`stable_range`](Self::stable_range) (spec § 11):
    ///
    /// ```text
    /// let probe = Container::open(FileSource::from_file(file.try_clone()?)?)?;
    /// let graph = probe.with_source(MmapSource::from_file_range(&file, probe.stable_range())?)?;
    /// ```
    ///
    /// # Errors
    ///
    /// [`ContainerError::Read`] when `source` is shorter than the committed part of
    /// the file.
    pub fn with_source<T: ByteSource>(self, source: T) -> Result<Container<T>, ContainerError> {
        let committed = self.committed_len();
        if source.len() < committed {
            return Err(ReadError::OutOfBounds {
                offset: 0,
                len: committed,
                source_len: source.len(),
            }
            .into());
        }
        Ok(Container {
            source,
            header: self.header,
            entries: self.entries,
            blocks: self.blocks,
            held: self.held,
            recovered_from: self.recovered_from,
            unreadable_block: self.unreadable_block,
            identity: self.identity,
        })
    }

    /// The bytes that no commit changes while this one is the file's state or an
    /// earlier one, by this writer or any other that follows the protocol: from the
    /// end of the header blocks to the committed end (spec § 11). What a reader maps
    /// (`everygraph_io::MmapSource::from_file_range`); the header blocks are read with
    /// positional reads.
    #[must_use]
    pub fn stable_range(&self) -> Range<u64> {
        HEADER_BYTES..self.committed_len()
    }

    /// Bytes of the file that the committed state uses: the header, each section and
    /// the TOC with their padding.
    #[must_use]
    pub fn live_bytes(&self) -> u64 {
        let sections: u64 = self
            .entries
            .iter()
            .filter_map(|e| Some(layout::section_end(e.offset, e.len)? - e.offset))
            .sum();
        HEADER_BYTES + sections + (self.committed_len() - self.header.toc_offset)
    }

    /// Bytes that [`compact`](super::compact) would reclaim: replaced and removed
    /// sections, older tables of contents, and anything after the committed end.
    #[must_use]
    pub fn reclaimable_bytes(&self) -> u64 {
        self.source.len().saturating_sub(self.live_bytes())
    }

    /// The source.
    #[must_use]
    pub fn source(&self) -> &S {
        &self.source
    }

    pub(crate) fn header(&self) -> &Header {
        &self.header
    }
}

/// Reads and decodes the table of contents `header` points to.
fn read_toc<S: ByteSource>(source: &S, header: &Header) -> Result<Vec<Entry>, ContainerError> {
    layout::check_toc_pointer(header)?;
    let mut toc = vec![0u8; small(header.toc_len)];
    source.read_at(header.toc_offset, &mut toc)?;
    if *blake3::hash(&toc).as_bytes() != header.toc_hash {
        return Err(ContainerError::Corrupt(
            "the table of contents does not match its hash",
        ));
    }
    let entries = layout::decode_toc(&toc, header.toc_offset)?;
    // The segment manifest and `seg/` names go with required bit 0 (spec § 4, § 10); a
    // file with the bit never gets here, so one here is a file without it.
    if entries
        .iter()
        .any(|e| e.kind == Kind::SEGMENTS || e.name.starts_with(SEGMENT_PREFIX))
    {
        return Err(ContainerError::Corrupt(
            "a segment manifest or segment section without the segments feature",
        ));
    }
    Ok(entries)
}

/// Decodes the provenance record `entry` of `source`, checked ([`Entry::check`]).
pub(super) fn read_record<S: ByteSource>(
    source: &S,
    entry: &Entry,
) -> Result<Provenance, ContainerError> {
    if entry.kind != Kind::PROVENANCE {
        return Err(ContainerError::NotProvenance(entry.name.to_string()));
    }
    if entry.codec != Codec::NONE {
        return Err(ContainerError::UnsupportedCodec {
            name: entry.name.to_string(),
            codec: entry.codec,
        });
    }
    if entry.len > MAX_PROVENANCE_BYTES {
        return Err(ContainerError::TooLarge(
            "a provenance record exceeds 16 MiB",
        ));
    }
    let mut bytes = vec![0u8; small(entry.len)];
    source.read_at(entry.offset, &mut bytes)?;
    entry.check(&bytes)?;
    Provenance::decode(&bytes)
}

/// What is wrong with the bytes of the section `entry` of `source`, and with what follows them,
/// if anything. It reads them all once, in order, `piece` bytes at a time, and gives each piece
/// to `each`, with its place from the start of the section.
pub(crate) fn check_section<S: ByteSource + ?Sized, E: From<ReadError>>(
    source: &S,
    entry: &Entry,
    piece: usize,
    mut each: impl FnMut(u64, &[u8]) -> Result<(), E>,
) -> Result<Option<&'static str>, E> {
    let len = entry.len;
    let start = layout::values_start(entry.offset, len) - entry.offset;
    let checks = start..start + checks_bytes(len);
    let end = layout::section_end(entry.offset, len).map_or(checks.end, |end| end - entry.offset);
    let (mut hash, mut check, mut zeros) = (blake3::Hasher::new(), WholeCheck::default(), true);
    let mut buf = Vec::new();
    let mut at = 0;
    while at < end {
        let next = end.min(at + piece as u64);
        let range = entry.offset + at..entry.offset + next;
        let bytes = match source.slice(range.clone()) {
            Some(bytes) => bytes,
            None => {
                buf.resize(small(next - at), 0);
                source.read_at(range.start, &mut buf)?;
                &buf
            }
        };
        let part = |of: Range<u64>| {
            let [from, to] = [of.start, of.end].map(|i| small(i.clamp(at, next) - at));
            &bytes[from..to]
        };
        hash.update(part(0..len));
        check.section(part(0..len));
        check.checks(len, at.saturating_sub(checks.start), part(checks.clone()));
        let padding = [part(len..checks.start), part(checks.end..end)];
        zeros &= padding.into_iter().flatten().all(|&b| b == 0);
        each(at, bytes)?;
        at = next;
    }
    Ok(
        if *hash.finalize().as_bytes() != entry.hash || !check.end_section(entry) {
            Some(DAMAGED)
        } else if !check.end(entry) {
            Some("the values of its blocks are not those that were written")
        } else {
            (!zeros).then_some("its padding is not zero")
        },
    )
}

/// The content of one section: a [`ByteSource`] of its own, positioned at the
/// section's first byte. Zero-copy when the container's source is in memory or mapped.
///
/// It gives only bytes of blocks that were checked, now or before ([`BLOCK`](super::BLOCK)). A
/// slice of it checks all its blocks at once; a reader of a large part here and there takes
/// [`data_part`](Self::data_part).
#[derive(Debug)]
pub struct Section<'a, S> {
    source: &'a S,
    offset: u64,
    len: u64,
    /// `None` for one that its writer reads again before it is committed.
    blocks: Option<&'a Blocks>,
}

impl<'a, S: ByteSource> Section<'a, S> {
    /// The bytes of `entry` in `source`, unchecked: of what a writer has just written.
    pub(crate) fn unchecked(source: &'a S, entry: &Entry) -> Self {
        Self {
            source,
            offset: entry.offset,
            len: entry.len,
            blocks: None,
        }
    }

    /// Where the section starts in the file.
    #[must_use]
    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// The bytes of the section in the source, when it holds them in memory, unchecked.
    fn raw(&self, range: Range<u64>) -> Option<&'a [u8]> {
        self.source
            .slice(self.offset + range.start..self.offset + range.end)
    }

    /// The bytes of the section, checked, when the source holds them in memory.
    ///
    /// # Errors
    ///
    /// [`ReadError::Damaged`].
    pub fn in_memory(&self) -> Result<Option<&'a [u8]>, ReadError> {
        self.lent(0..self.len)
    }

    fn lent(&self, range: Range<u64>) -> Result<Option<&'a [u8]>, ReadError> {
        if let Some(blocks) = self.blocks {
            let start = range.start / BLOCK * BLOCK;
            let end = range.end.next_multiple_of(BLOCK).min(self.len);
            let Some(whole) = self.raw(start..end) else {
                return Ok(None);
            };
            blocks.check(self.source, start, whole, &range)?;
        }
        Ok(self.raw(range))
    }

    /// The section as the data part of an adjacency, whose reader checks the blocks of the
    /// lists that it reads.
    #[must_use]
    pub fn data_part(&'a self) -> DataPart<'a>
    where
        S: Sync,
    {
        DataPart::new(
            self,
            self.raw(0..self.len),
            self.blocks.map(|blocks| Checks {
                blocks,
                file: self.source,
            }),
        )
    }
}

impl<S: ByteSource> ByteSource for Section<'_, S> {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        let len = buf.len() as u64;
        if offset.checked_add(len).is_none_or(|end| end > self.len) {
            return Err(ReadError::OutOfBounds {
                offset,
                len,
                source_len: self.len,
            });
        }
        match self.blocks {
            Some(blocks) => blocks.read(self.source, self.offset, offset, buf),
            None => self.source.read_at(self.offset + offset, buf),
        }
    }

    fn as_slice(&self) -> Option<&[u8]> {
        self.slice(0..self.len)
    }

    fn slice(&self, range: Range<u64>) -> Option<&[u8]> {
        let inside = range.start <= range.end && range.end <= self.len;
        inside.then(|| self.lent(range).ok())??
    }

    fn advise(&self, range: Range<u64>, hint: AccessHint) {
        let start = range.start.min(self.len);
        let end = range.end.min(self.len);
        self.source
            .advise(self.offset + start..self.offset + end, hint);
    }
}
