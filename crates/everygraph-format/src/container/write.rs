// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Writing a container: appending sections and committing them
//! (`docs/spec/eg-container.md` § 8), and compaction (§ 9).

use std::collections::BTreeMap;
use std::sync::Arc;

use everygraph_core::{ByteSink, ByteSource, Memory, ReadError, WriteError};

use super::blocks::BlockValues;
use super::layout::{self, HEADER_BLOCK, Header, pad_end, section_end, small, values_start};
use super::read::{Container, HASH_CHUNK, check_section};
use super::{
    ALIGN, Codec, ContainerError, Entry, HEADER_BYTES, Kind, MIN_PADDING, Provenance,
    SEGMENT_PREFIX, check_name,
};

/// Enough zeros for the longest padding.
const ZEROS: [u8; HEADER_BLOCK + 16] = [0; HEADER_BLOCK + 16];
const _: () = assert!(MIN_PADDING == 16);
const PAST_THE_END: ContainerError = ContainerError::TooLarge("the file would exceed 2^64 bytes");

/// Writes a container: a new one ([`create`](Self::create)) or more sections into an
/// existing one ([`update`](Self::update)).
///
/// Sections are appended after the committed end of the file, so nothing a committed
/// table of contents refers to is ever written again; [`commit`](Self::commit) makes
/// them part of the file. Until then the file reads exactly as before, whatever happens
/// to the process or the machine. The writer can commit several times; each commit is
/// one generation. A failed write poisons the writer ([`ContainerError::Poisoned`]) and
/// gives the file its length of before: open the file again to go on.
///
/// One writer at a time: two writers updating the same file at once overwrite each
/// other's appended sections. The sink keeps them apart: `everygraph_io::FileSink`
/// holds a lock on its file that refuses a second writer.
#[derive(Debug)]
pub struct Writer<S: ByteSink> {
    sink: S,
    entries: BTreeMap<Arc<str>, Entry>,
    /// Generation of the last commit; 0 before the first.
    generation: u64,
    /// The header block that holds the last commit.
    newest_block: Option<u32>,
    required: u64,
    optional: u64,
    /// Where the next section goes: a block boundary at or after the committed end.
    position: u64,
    changed: bool,
    poisoned: bool,
    /// What holds the values of the blocks of a section while it is written.
    memory: Memory,
    /// The length of the file before what is not committed, which a failure gives back;
    /// `None` once a commit has begun its header block: that commit may be on the disk.
    length_before: Option<u64>,
}

impl<S: ByteSink> Writer<S> {
    /// Starts a new container in `sink`, which is emptied first. Nothing is a container
    /// until the first [`commit`](Self::commit) has returned: a file written to a
    /// temporary name and renamed after the commit is never seen half-written.
    ///
    /// # Errors
    ///
    /// [`ContainerError::Write`] when the sink cannot be emptied.
    pub fn create(mut sink: S) -> Result<Self, ContainerError> {
        sink.set_len(0)?;
        sink.set_len(HEADER_BYTES)?;
        Ok(Self {
            sink,
            entries: BTreeMap::new(),
            generation: 0,
            newest_block: None,
            required: 0,
            optional: 0,
            position: HEADER_BYTES,
            changed: true,
            poisoned: false,
            memory: Memory::unlimited(),
            length_before: Some(HEADER_BYTES),
        })
    }

    /// Opens the container in `sink` for adding and removing sections. Reads what
    /// [`Container::open`] reads; anything after the committed end (left by a writer
    /// that never committed) is overwritten and then cut off by the next commit.
    ///
    /// # Errors
    ///
    /// Whatever [`Container::open`] returns; [`ContainerError::Recovered`] when the file
    /// opened at an older commit than the newest it may hold
    /// ([`Container::recovered_from`], [`Container::unreadable_block`]), because the
    /// first commit would write over that newer commit's bytes.
    pub fn update(sink: S) -> Result<Self, ContainerError> {
        Self::open_for_update(sink, false)
    }

    /// [`update`](Self::update) of a file that opened at an older commit, on purpose:
    /// the newer commit that could not be read (damaged, or on a sector the source
    /// could not read) is given up, and the next commit writes over its bytes and its
    /// header block. Copy what can be saved first (`everygraph verify`, `compact`).
    ///
    /// # Errors
    ///
    /// As [`update`](Self::update), without [`ContainerError::Recovered`].
    pub fn update_recovered(sink: S) -> Result<Self, ContainerError> {
        Self::open_for_update(sink, true)
    }

    fn open_for_update(sink: S, recovered_allowed: bool) -> Result<Self, ContainerError> {
        let (header, entries, committed) = {
            let file = Container::open(&sink)?;
            let recovered = file.recovered_from().is_some() || file.unreadable_block().is_some();
            if recovered && !recovered_allowed {
                return Err(ContainerError::Recovered);
            }
            let header: Header = *file.header();
            let entries = file
                .entries()
                .iter()
                .map(|e| (Arc::clone(&e.name), e.clone()))
                .collect();
            (header, entries, file.committed_len())
        };
        Ok(Self {
            length_before: Some(sink.len()),
            sink,
            entries,
            generation: header.generation,
            newest_block: Some(header.block),
            required: header.required,
            optional: header.optional,
            position: committed,
            changed: false,
            poisoned: false,
            memory: Memory::unlimited(),
        })
    }

    /// The same writer, which holds in `memory` the values of the blocks of the section that it
    /// writes, until the section is finished ([`writing_bytes`](super::writing_bytes)). A
    /// section that it copies takes none.
    #[must_use]
    pub fn within(mut self, memory: &Memory) -> Self {
        self.memory = memory.clone();
        self
    }

    /// The sections the next commit will hold, in increasing byte order of name.
    pub fn entries(&self) -> impl ExactSizeIterator<Item = &Entry> {
        self.entries.values()
    }

    /// The section named `name` in the next commit.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.entries.get(name)
    }

    /// The generation of the last commit (0 before the first commit of a new file).
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn check_new(&self, name: &str, provenance: Option<&str>) -> Result<(), ContainerError> {
        if self.poisoned {
            return Err(ContainerError::Poisoned);
        }
        check_name(name)?;
        if self.entries.contains_key(name) {
            return Err(ContainerError::NameTaken(name.to_owned()));
        }
        if let Some(record) = provenance {
            match self.entries.get(record) {
                None => return Err(ContainerError::NoSuchSection(record.to_owned())),
                Some(e) if e.kind != Kind::PROVENANCE => {
                    return Err(ContainerError::NotProvenance(record.to_owned()));
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    /// The entry of a section that is appended next, with no byte yet.
    fn next_entry(
        &self,
        name: &str,
        kind: Kind,
        codec: Codec,
        provenance: Option<&str>,
    ) -> Result<Entry, ContainerError> {
        self.check_new(name, provenance)?;
        // Segments are reserved (spec § 13): this version writes neither their names
        // nor their manifest.
        if name.starts_with(SEGMENT_PREFIX) || kind == Kind::SEGMENTS {
            return Err(ContainerError::Reserved(name.to_owned()));
        }
        // A reference shares the record's name.
        let provenance = provenance
            .and_then(|record| self.entries.get(record))
            .map(|record| Arc::clone(&record.name));
        Ok(Entry {
            name: name.into(),
            kind,
            codec,
            offset: self.position,
            len: 0,
            hash: [0; 32],
            values: 0,
            provenance,
        })
    }

    fn start(
        &mut self,
        name: &str,
        kind: Kind,
        provenance: Option<&str>,
    ) -> Result<SectionWriter<'_, S>, ContainerError> {
        Ok(SectionWriter {
            entry: self.next_entry(name, kind, Codec::NONE, provenance)?,
            hasher: blake3::Hasher::new(),
            blocks: BlockValues::new(&self.memory),
            writer: self,
        })
    }

    /// Starts appending section `name`, made as `provenance` (the name of a
    /// provenance record already added) says. Write its bytes with
    /// [`SectionWriter::write`], then [`SectionWriter::finish`] it; a section dropped
    /// before it is finished is not added.
    ///
    /// # Errors
    ///
    /// [`ContainerError::InvalidName`], [`ContainerError::NameTaken`] (remove the old
    /// section first to replace it), [`ContainerError::NoSuchSection`] or
    /// [`ContainerError::NotProvenance`] for the provenance reference,
    /// [`ContainerError::NotProvenance`] when `kind` is [`Kind::PROVENANCE`] (use
    /// [`add_provenance`](Self::add_provenance)), [`ContainerError::Poisoned`].
    pub fn begin_section(
        &mut self,
        name: &str,
        kind: Kind,
        provenance: Option<&str>,
    ) -> Result<SectionWriter<'_, S>, ContainerError> {
        if kind == Kind::PROVENANCE {
            return Err(ContainerError::NotProvenance(name.to_owned()));
        }
        self.start(name, kind, provenance)
    }

    /// Appends section `name` holding `bytes`.
    ///
    /// # Errors
    ///
    /// As [`begin_section`](Self::begin_section) and [`SectionWriter::write`].
    pub fn add_section(
        &mut self,
        name: &str,
        kind: Kind,
        bytes: &[u8],
        provenance: Option<&str>,
    ) -> Result<Entry, ContainerError> {
        let mut section = self.begin_section(name, kind, provenance)?;
        section.write(bytes)?;
        section.finish()
    }

    /// Appends a provenance record as section `name`, for sections added after it to
    /// refer to.
    ///
    /// # Errors
    ///
    /// As [`add_section`](Self::add_section), and [`ContainerError::InvalidProvenance`]
    /// or [`ContainerError::TooLarge`] for a record that cannot be encoded.
    pub fn add_provenance(
        &mut self,
        name: &str,
        record: &Provenance,
    ) -> Result<Entry, ContainerError> {
        let bytes = record.encode()?;
        let mut section = self.start(name, Kind::PROVENANCE, None)?;
        section.write(&bytes)?;
        section.finish()
    }

    /// Appends a copy of section `name` of `from` under the same name, kind, codec,
    /// hash and provenance reference (which must already be here), with the values of its
    /// blocks. The bytes are checked as they are copied, so a damaged section is never
    /// copied as if it were whole.
    ///
    /// # Errors
    ///
    /// [`ReadError::Damaged`] when the bytes read are not those that were written;
    /// [`ContainerError::Read`]; otherwise as [`begin_section`](Self::begin_section).
    pub fn copy_section<R: ByteSource>(
        &mut self,
        from: &Container<R>,
        name: &str,
    ) -> Result<Entry, ContainerError> {
        let source = from
            .get(name)
            .ok_or_else(|| ContainerError::NoSuchSection(name.to_owned()))?;
        let provenance = source.provenance.as_deref();
        let entry = Entry {
            len: source.len,
            hash: source.hash,
            values: source.values,
            ..self.next_entry(name, source.kind, source.codec, provenance)?
        };
        let end = section_end(entry.offset, entry.len).ok_or(PAST_THE_END)?;
        let wrong = check_section(from.source(), source, HASH_CHUNK, |at, bytes| {
            self.put(entry.offset + at, bytes)
        })?;
        if wrong.is_some() {
            return Err(ReadError::Damaged {
                section: Arc::clone(&source.name),
            }
            .into());
        }
        Ok(self.add(entry, end))
    }

    /// Writes `bytes` at byte `at` of the file; a failure poisons the writer.
    fn put(&mut self, at: u64, bytes: &[u8]) -> Result<(), ContainerError> {
        self.sink.write_at(at, bytes).map_err(|e| {
            self.poison();
            e.into()
        })
    }

    /// Adds the section `entry`, which takes the file up to `end`, to the next commit.
    fn add(&mut self, entry: Entry, end: u64) -> Entry {
        self.entries.insert(Arc::clone(&entry.name), entry.clone());
        self.position = end;
        self.changed = true;
        entry
    }

    /// Makes section `name` refer to the provenance record `record`, or to none, from
    /// the next commit on; its bytes are not touched. A build whose record holds counts
    /// known only once its sections are written adds the record last and points the
    /// sections at it.
    ///
    /// # Errors
    ///
    /// [`ContainerError::NoSuchSection`] when either is missing;
    /// [`ContainerError::NotProvenance`] when `record` is not a provenance record or
    /// `name` is one (records do not refer to records); [`ContainerError::Poisoned`].
    pub fn set_provenance(
        &mut self,
        name: &str,
        record: Option<&str>,
    ) -> Result<(), ContainerError> {
        if self.poisoned {
            return Err(ContainerError::Poisoned);
        }
        let reference = match record {
            None => None,
            Some(record) => match self.entries.get(record) {
                None => return Err(ContainerError::NoSuchSection(record.to_owned())),
                Some(e) if e.kind != Kind::PROVENANCE => {
                    return Err(ContainerError::NotProvenance(record.to_owned()));
                }
                Some(e) => Some(Arc::clone(&e.name)),
            },
        };
        let entry = self
            .entries
            .get_mut(name)
            .ok_or_else(|| ContainerError::NoSuchSection(name.to_owned()))?;
        if entry.kind == Kind::PROVENANCE {
            return Err(ContainerError::NotProvenance(name.to_owned()));
        }
        entry.provenance = reference;
        self.changed = true;
        Ok(())
    }

    /// Takes section `name` out of the next commit. Its bytes stay in the file, and in
    /// every earlier commit, until the file is [`compact`]ed.
    ///
    /// # Errors
    ///
    /// [`ContainerError::NoSuchSection`]; [`ContainerError::StillReferenced`] for a
    /// provenance record another section refers to; [`ContainerError::Poisoned`].
    pub fn remove(&mut self, name: &str) -> Result<Entry, ContainerError> {
        if self.poisoned {
            return Err(ContainerError::Poisoned);
        }
        if let Some(by) = self
            .entries
            .values()
            .find(|e| e.provenance.as_deref() == Some(name))
        {
            return Err(ContainerError::StillReferenced {
                name: name.to_owned(),
                by: by.name.to_string(),
            });
        }
        let removed = self
            .entries
            .remove(name)
            .ok_or_else(|| ContainerError::NoSuchSection(name.to_owned()))?;
        self.changed = true;
        Ok(removed)
    }

    /// Makes the sections added and removed since the last commit the file's state,
    /// durably, and returns the new generation. Nothing is written when nothing
    /// changed.
    ///
    /// The steps, in order: write the table of contents after the last section, set the
    /// file's length to its padded end, sync; write the header block that does not
    /// hold the last commit, sync. A crash before the second sync leaves the file
    /// reading as the last commit or, once the header block is on the disk, as this
    /// one; never as anything else.
    ///
    /// # Errors
    ///
    /// [`ContainerError::TooLarge`] when the table of contents would exceed 16 MiB;
    /// [`ContainerError::GenerationExhausted`] after 2^64 − 1 commits (nothing is
    /// written); [`ContainerError::Write`] when the sink fails (the writer is then
    /// poisoned); [`ContainerError::Poisoned`].
    pub fn commit(&mut self) -> Result<u64, ContainerError> {
        if self.poisoned {
            return Err(ContainerError::Poisoned);
        }
        if !self.changed {
            return Ok(self.generation);
        }
        // Checked before anything is written: a wrapped generation would be a commit
        // that returns `Ok` and never becomes the file's state.
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(ContainerError::GenerationExhausted)?;
        let mut toc = layout::encode_toc(self.entries.values())?;
        let toc_offset = self.position;
        let toc_len = toc.len() as u64;
        let end = pad_end(toc_offset, toc_len).ok_or(PAST_THE_END)?;
        let header = Header {
            block: self.newest_block.map_or(0, |b| 1 - b),
            generation,
            required: self.required,
            optional: self.optional,
            toc_offset,
            toc_len,
            toc_hash: *blake3::hash(&toc).as_bytes(),
        };
        toc.resize(small(end - toc_offset), 0);
        let mut steps = || -> Result<(), WriteError> {
            let sink = &mut self.sink;
            sink.write_at(toc_offset, &toc)?;
            sink.set_len(end)?;
            sink.sync()?;
            self.length_before = None;
            sink.write_at(
                u64::from(header.block) * ALIGN,
                &layout::encode_header(&header),
            )?;
            sink.sync()
        };
        if let Err(e) = steps() {
            self.poison();
            return Err(e.into());
        }
        self.generation = header.generation;
        self.newest_block = Some(header.block);
        self.position = end;
        self.length_before = Some(end);
        self.changed = false;
        Ok(self.generation)
    }

    /// Makes the writer refuse every further change and commit, as a failed write
    /// does ([`ContainerError::Poisoned`]), so the file keeps reading as its last commit,
    /// and gives the file its length of before what was not committed. For a caller whose
    /// work of many sections failed half-way, such as a result whose parts are not all
    /// written.
    pub fn poison(&mut self) {
        self.poisoned = true;
        if let Some(len) = self.length_before.take() {
            // A cut that fails leaves bytes that no reader reads (spec § 7) and that the
            // next commit writes over: the failure that led here is the one to report.
            let _ = self.sink.set_len(len);
        }
    }

    /// The sink.
    #[must_use]
    pub fn sink(&self) -> &S {
        &self.sink
    }

    /// Gives the sink back. What was not committed is not part of the container.
    #[must_use]
    pub fn into_sink(self) -> S {
        self.sink
    }
}

/// A section being appended: see [`Writer::begin_section`].
#[derive(Debug)]
pub struct SectionWriter<'w, S: ByteSink> {
    writer: &'w mut Writer<S>,
    entry: Entry,
    hasher: blake3::Hasher,
    blocks: BlockValues,
}

impl<'w, S: ByteSink> SectionWriter<'w, S> {
    /// Appends `bytes` to the section.
    ///
    /// # Errors
    ///
    /// [`ContainerError::Write`] when the sink fails (the writer is then poisoned);
    /// [`ContainerError::TooLarge`] past 2^64 bytes; [`ContainerError::Memory`] when the
    /// values of its blocks do not fit; [`ContainerError::Poisoned`].
    pub fn write(&mut self, bytes: &[u8]) -> Result<(), ContainerError> {
        if self.writer.poisoned {
            return Err(ContainerError::Poisoned);
        }
        let len = self
            .entry
            .len
            .checked_add(bytes.len() as u64)
            .filter(|&len| section_end(self.entry.offset, len).is_some())
            .ok_or(PAST_THE_END)?;
        (self.writer).put(self.entry.offset + self.entry.len, bytes)?;
        self.hasher.update(bytes);
        if let Err(e) = self.blocks.update(bytes) {
            self.writer.poison();
            return Err(e.into());
        }
        self.entry.len = len;
        Ok(())
    }

    /// Bytes written so far.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.entry.len
    }

    /// Whether nothing has been written yet.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entry.len == 0
    }

    /// Writes the values of its blocks and the padding, and adds the section to the next commit.
    ///
    /// # Errors
    ///
    /// [`ContainerError::Write`] when the sink fails (the writer is then poisoned);
    /// [`ContainerError::Memory`]; [`ContainerError::Poisoned`].
    pub fn finish(self) -> Result<Entry, ContainerError> {
        self.finish_into_writer().map(|(entry, _)| entry)
    }

    /// As [`finish`](Self::finish), and gives the writer back, so that the caller can
    /// append more sections through the same borrow.
    ///
    /// # Errors
    ///
    /// As [`finish`](Self::finish).
    pub(crate) fn finish_into_writer(
        mut self,
    ) -> Result<(Entry, &'w mut Writer<S>), ContainerError> {
        if self.writer.poisoned {
            return Err(ContainerError::Poisoned);
        }
        let Entry { offset, len, .. } = self.entry;
        let end = section_end(offset, len).ok_or(PAST_THE_END)?;
        let writer = self.writer;
        let mut at = values_start(offset, len);
        writer.put(offset + len, &ZEROS[..small(at - (offset + len))])?;
        self.entry.values = self.blocks.finish(|values| {
            writer.put(at, values)?;
            at += values.len() as u64;
            Ok::<_, ContainerError>(())
        })?;
        writer.put(at, &ZEROS[..small(end - at)])?;
        self.entry.hash = *self.hasher.finalize().as_bytes();
        Ok((writer.add(self.entry, end), writer))
    }
}

/// Writes a new container into `to` that holds the live sections of `from` that `keep`
/// says and nothing else, and commits it; returns the sink. Every section is checked
/// against its hash while it is copied. The original is not touched: the caller replaces
/// it with the new file (written under a temporary name, then renamed over it).
///
/// # Errors
///
/// [`ReadError::Damaged`] for a section whose bytes do not match its hash (the
/// new container is then not committed); otherwise as [`Writer::copy_section`], also for a
/// section kept without its provenance record, and [`Writer::commit`].
pub fn compact<R: ByteSource, S: ByteSink>(
    from: &Container<R>,
    to: S,
    keep: impl Fn(&Entry) -> bool,
) -> Result<S, ContainerError> {
    let mut writer = Writer::create(to)?;
    writer.optional = from.optional_features();
    // Records first, so that references to them can be checked; then in file order.
    let mut order: Vec<&Entry> = from.entries().iter().filter(|e| keep(e)).collect();
    order.sort_by_key(|e| (e.kind != Kind::PROVENANCE, e.offset));
    for entry in order {
        writer.copy_section(from, &entry.name)?;
    }
    writer.commit()?;
    Ok(writer.into_sink())
}
