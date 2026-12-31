// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The finished set of the identifiers of a graph, or of one type of its nodes: its sections,
//! look-ups in both directions, opening it again from its sections, and renumbering.

use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, OnceLock, PoisonError};

use everygraph_core::le::{array, u32_at, u64_at};
use everygraph_core::{ByteSource, MemoryAccountant, NodeId, ReadError, Rounding, widen};

use super::build::{
    HASH_FUNCTION, READ_PIECE, Sampled, Working, bitmap_least, for_each_record_chunk, hashed_least,
    hashed_resident, lock,
};
use super::dense::{CONTAINER_BITS, DenseBits, RankBitmap, SetBytes};
use super::hash::{KeyHash, index};
use super::kind::{
    IdColumnType, Key, KeyKind, LONGEST_ADDRESS, Lowercase, MAX_FIXED_WIDTH, MAX_KEY_BYTES,
    dense_base, dense_index, int_code,
};
use super::lengths::KeyLengths;
use super::mphf::{Mphf, Part, PartRow, part_shape};
use super::prefix::PrefixIndex;
use super::scratch::{Reservation, Scatter, Scratch, Spill, WRITE_BUFFER, buf, filled, read_range};
use super::{DictionaryError, IdOrder};

/// How the keys are found: through the hash function, or (dense integers in sorted
/// order) through the rank bitmap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Repr {
    Hashed,
    Dense,
}

/// The `ids.header` section (64 bytes, little-endian).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Header {
    pub(crate) kind: KeyKind,
    pub(crate) column: IdColumnType,
    pub(crate) order: IdOrder,
    pub(crate) repr: Repr,
    pub(crate) renumbered: bool,
    pub(crate) n: u64,
    pub(crate) hash_seed: u64,
    pub(crate) part_bits: u32,
    pub(crate) parts: u32,
    /// The forms in lowercase in a set of [`KeyKind::Bytes`].
    pub(crate) lowercase: Lowercase,
}

/// What the keys of a set are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyForm {
    /// Their kind.
    pub kind: KeyKind,
    /// The type of the column that they were read from.
    pub column: IdColumnType,
    /// The bytes of an average key, rounded up; 0 where they are not stored one by one.
    pub average: u64,
}

const MAGIC: &[u8; 8] = b"EGIDDICT";
const VERSION: u32 = 1;
const HEADER_BYTES: usize = 64;
/// Bytes of the keys' offsets read at once when a build plans again at its cut
/// ([`Set::lengths`]): a write buffer, of which building the dictionary held at
/// least one beside its resident part, so that the build has it free there.
const LENGTHS_PIECE: usize = WRITE_BUFFER;
const RENUMBERING: &str = "id dictionary renumbering";
/// What the key buffers of [`Set::verify`] are held as.
pub(crate) const CHECK: &str = "id dictionary check";
// The header codes of the order, the layout and the representation (`docs/spec/eg-ids.md`).
// Decoding searches the values for the code, so each code
// is written once. The order of a built dictionary is never `Natural`.
const fn order_code(order: IdOrder) -> u8 {
    match order {
        IdOrder::Natural | IdOrder::FirstAppearance => 1,
        IdOrder::SortedKey => 2,
    }
}

const LAYOUT: u8 = 1;

const fn repr_code(repr: Repr) -> u8 {
    match repr {
        Repr::Hashed => 1,
        Repr::Dense => 2,
    }
}

fn decoded<T: Copy>(values: &[T], code_of: fn(T) -> u8, code: u8) -> Option<T> {
    values.iter().copied().find(|&v| code_of(v) == code)
}

impl Header {
    fn encode(&self) -> [u8; HEADER_BYTES] {
        let mut h = [0_u8; HEADER_BYTES];
        h[0..8].copy_from_slice(MAGIC);
        h[8..12].copy_from_slice(&VERSION.to_le_bytes());
        h[12..16].copy_from_slice(&self.kind.encode());
        h[16..18].copy_from_slice(&self.column.encode());
        h[18] = order_code(self.order);
        h[19] = LAYOUT;
        h[20] = repr_code(self.repr);
        h[21] = u8::from(self.renumbered);
        h[24..32].copy_from_slice(&self.n.to_le_bytes());
        h[32..40].copy_from_slice(&self.hash_seed.to_le_bytes());
        h[40..44].copy_from_slice(&self.part_bits.to_le_bytes());
        h[44..48].copy_from_slice(&self.parts.to_le_bytes());
        h[48..].copy_from_slice(&self.lowercase.encode());
        h
    }

    /// That of the dictionary of these sections; `None` where it has none that is valid.
    fn of<S: ByteSource>(
        section: impl Fn(&str) -> Result<Option<S>, ReadError>,
    ) -> Result<Option<Self>, ReadError> {
        let source = section(SECTION_NAMES[Sec::Header as usize])?;
        let mut header = [0; HEADER_BYTES];
        let Some(source) = source.filter(|s| s.len() == widen(HEADER_BYTES)) else {
            return Ok(None);
        };
        source.read_at(0, &mut header)?;
        Ok(Self::decode(&header).ok())
    }

    fn decode(h: &[u8]) -> Result<Self, DictionaryError> {
        let bad = DictionaryError::Corrupt;
        if h.len() != HEADER_BYTES || &h[0..8] != MAGIC {
            return Err(bad("not an identifier dictionary header"));
        }
        if u32_at(h, 8) != VERSION {
            return Err(bad("unknown identifier dictionary version"));
        }
        if h[19] != LAYOUT {
            return Err(bad("unknown layout"));
        }
        if h[22..24] != [0; 2] || h[21] > 1 {
            return Err(bad("reserved header bytes are not zero"));
        }
        let header = Self {
            kind: KeyKind::decode(array(h, 12)).ok_or(bad("unknown key kind"))?,
            column: IdColumnType::decode([h[16], h[17]]).ok_or(bad("unknown column type"))?,
            order: decoded(
                &[IdOrder::FirstAppearance, IdOrder::SortedKey],
                order_code,
                h[18],
            )
            .ok_or(bad("unknown id order"))?,
            repr: decoded(&[Repr::Hashed, Repr::Dense], repr_code, h[20])
                .ok_or(bad("unknown representation"))?,
            renumbered: h[21] == 1,
            n: u64_at(h, 24),
            hash_seed: u64_at(h, 32),
            part_bits: u32_at(h, 40),
            parts: u32_at(h, 44),
            lowercase: Lowercase::decode(&h[48..]).ok_or(bad("unknown form in lowercase"))?,
        };
        if !header.kind.fits_column(header.column) {
            return Err(bad("a kind of keys that the column cannot have"));
        }
        if header.repr == Repr::Dense
            && (header.kind, header.order) != (KeyKind::Integers, IdOrder::SortedKey)
        {
            return Err(bad("a dense form of keys that are no integers in order"));
        }
        if !header.lowercase.is_empty()
            && (header.kind, header.column) != (KeyKind::Bytes, IdColumnType::Utf8)
        {
            return Err(bad("a form in lowercase of keys that are no text"));
        }
        super::check_node_count(header.n)?;
        let parts_ok = match header.repr {
            Repr::Hashed => {
                header.part_bits <= 16 && u64::from(header.parts) == 1 << header.part_bits
            }
            Repr::Dense => header.part_bits == 0 && header.parts == 0,
        };
        if !parts_ok {
            return Err(bad("part count does not match part bits"));
        }
        Ok(header)
    }
}

/// The sections of a set, by name. Which are present depends on the
/// representation and whether the dictionary was renumbered (`docs/spec/eg-ids.md`).
pub const SECTION_NAMES: [&str; 11] = [
    "ids.header",
    "ids.parts",
    "ids.pilots",
    "ids.remap",
    "ids.dense",
    "ids.slot_to_id",
    "ids.keys",
    "ids.key_offsets",
    "ids.order",
    "ids.rank_to_id",
    "ids.id_to_rank",
];

#[derive(Clone, Copy)]
enum Sec {
    Header,
    Parts,
    Pilots,
    Remap,
    Dense,
    SlotToId,
    Keys,
    KeyOffsets,
    Order,
    RankToId,
    IdToRank,
}

impl Sec {
    /// Every section, in the order of [`SECTION_NAMES`].
    const ALL: [Self; 11] = [
        Self::Header,
        Self::Parts,
        Self::Pilots,
        Self::Remap,
        Self::Dense,
        Self::SlotToId,
        Self::Keys,
        Self::KeyOffsets,
        Self::Order,
        Self::RankToId,
        Self::IdToRank,
    ];
}

/// What a header requires of one section.
#[derive(Clone, Copy)]
enum Want {
    Absent,
    Present,
    Len(u64),
}

/// The table of `docs/spec/eg-ids.md`: what `h` requires of `sec`.
fn wanted(h: &Header, sec: Sec) -> Want {
    let n = h.n;
    let hashed = h.repr == Repr::Hashed;
    let width = h.kind.width().map(widen);
    let (wanted, want) = match sec {
        Sec::Header => (true, Want::Present),
        Sec::Parts | Sec::Pilots | Sec::Remap => (hashed, Want::Present),
        Sec::Dense => (!hashed, Want::Present),
        Sec::SlotToId => (hashed, Want::Len(4 * n)),
        Sec::Keys => (hashed, width.map_or(Want::Present, |w| Want::Len(w * n))),
        Sec::KeyOffsets => (hashed && width.is_none(), Want::Len(8 * (n + 1))),
        Sec::Order => (hashed && h.renumbered, Want::Len(4 * n)),
        Sec::RankToId | Sec::IdToRank => (!hashed && h.renumbered, Want::Len(4 * n)),
    };
    if wanted { want } else { Want::Absent }
}

/// Writers of the sections a build produces.
pub(crate) struct SectionWriters<'a, W: std::io::Write> {
    pub(crate) keys: Option<Spill<W>>,
    pub(crate) key_offsets: Option<Spill<W>>,
    /// What phase D fills.
    pub(crate) slot_to_id: Option<Spill<W>>,
    /// The write buffers of the writers above.
    _buffers: Option<Reservation<'a>>,
}

impl<'a, W: std::io::Write + Send> SectionWriters<'a, W> {
    pub(crate) fn new<Sc: Scratch<Writer = W>>(
        scratch: &Sc,
        accountant: &'a dyn MemoryAccountant,
        width: Option<usize>,
    ) -> Result<Self, DictionaryError> {
        let writers = 2 + usize::from(width.is_none());
        let buffers = Reservation::new(
            accountant,
            "id dictionary write buffers",
            widen(writers * WRITE_BUFFER),
        )?;
        let spill = || Spill::new(scratch, "id dictionary section");
        let mut w = Self {
            keys: Some(spill()?),
            key_offsets: None,
            slot_to_id: Some(spill()?),
            _buffers: Some(buffers),
        };
        if width.is_none() {
            let mut offsets = spill()?;
            offsets.write(&0_u64.to_le_bytes())?;
            w.key_offsets = Some(offsets);
        }
        Ok(w)
    }

    pub(crate) fn new_dense() -> Self {
        Self {
            keys: None,
            key_offsets: None,
            slot_to_id: None,
            _buffers: None,
        }
    }

    /// Writes the remaining sections and opens the dictionary.
    pub(crate) fn finish<Sc: Scratch<Writer = W>>(
        self,
        scratch: &Sc,
        header: Header,
        mphf: Option<Mphf>,
        dense: Option<RankBitmap>,
        accountant: &'a dyn MemoryAccountant,
        resident: Reservation<'a>,
    ) -> Result<Set<'a, Sc::Source>, DictionaryError> {
        // One more write buffer at a time below (each section is sealed before the
        // next is made).
        let _buffer = Reservation::new(
            accountant,
            "id dictionary write buffers",
            widen(WRITE_BUFFER),
        )?;
        let mut sections: [Option<Sc::Source>; 11] = Default::default();
        let mut put = |sec: Sec, spill: Option<Spill<W>>| -> Result<(), DictionaryError> {
            if let Some(s) = spill {
                sections[sec as usize] = Some(s.seal(scratch)?);
            }
            Ok(())
        };
        let bytes_section = |bytes: &[u8]| -> Result<Spill<W>, DictionaryError> {
            let mut s = Spill::new(scratch, "id dictionary section")?;
            s.write(bytes)?;
            Ok(s)
        };
        put(Sec::Header, Some(bytes_section(&header.encode())?))?;
        if let Some(m) = &mphf {
            let mut rows = Spill::new(scratch, "id dictionary section")?;
            let mut row = Vec::with_capacity(PartRow::BYTES);
            for r in m.rows() {
                row.clear();
                r.encode(&mut row);
                rows.write(&row)?;
            }
            put(Sec::Parts, Some(rows))?;
            let mut pilots = Spill::new(scratch, "id dictionary section")?;
            for p in &m.parts {
                pilots.write(&p.pilots)?;
            }
            put(Sec::Pilots, Some(pilots))?;
            let mut remap = Spill::new(scratch, "id dictionary section")?;
            for p in &m.parts {
                remap.write_le(&p.remap, u32::to_le_bytes)?;
            }
            put(Sec::Remap, Some(remap))?;
        }
        if let Some(d) = &dense {
            let mut words = Spill::new(scratch, "id dictionary section")?;
            words.write_le(d.words(), u64::to_le_bytes)?;
            put(Sec::Dense, Some(words))?;
        }
        put(Sec::SlotToId, self.slot_to_id)?;
        put(Sec::Keys, self.keys)?;
        put(Sec::KeyOffsets, self.key_offsets)?;
        Set::assemble(
            header,
            mphf.unwrap_or_default(),
            dense,
            sections,
            accountant,
            resident,
        )
    }
}

/// The identifiers of the nodes of a graph, or of one type of them, and their dense ids from 0,
/// in both directions.
///
/// `S` is where the large arrays are read from (the sections of an `.eg` file, or a
/// [`Scratch`]); the hash function, or the rank bitmap, is held in memory and reserved
/// against the accountant for as long as the set lives.
pub struct Set<'a, S> {
    header: Header,
    pub(super) mphf: Mphf,
    dense: Option<RankBitmap>,
    sections: [Option<S>; 11],
    accountant: &'a dyn MemoryAccountant,
    resident: Reservation<'a>,
    /// Of `resident`, the page tables of what it maps.
    mapped: u64,
    prefix: OnceLock<PrefixIndex<'a>>,
}

impl<S> std::fmt::Debug for Set<'_, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Set")
            .field("len", &self.header.n)
            .field("kind", &self.header.kind)
            .field("order", &self.header.order)
            .finish_non_exhaustive()
    }
}

/// The least a dictionary holds in memory while it lives ([`Set::resident_bytes`]),
/// when it has at least `keys` keys, the largest of them `largest` if they are integers
/// from 0, and no other keys if `all`: the hash function of `keys` keys
/// ([`hashed_resident`]), or a rank bitmap, which spans the largest key and is chosen by
/// the dense rule only if the keys are integers.
pub(crate) fn resident_least(keys: u64, largest: Option<u64>, all: bool) -> u64 {
    let hashed = hashed_resident(keys, None);
    let Some(max) = largest.and_then(|m| u32::try_from(m).ok()) else {
        return hashed;
    };
    // The rank bitmap is reserved as a copy of the containers of the bits (`build_dense`).
    let dense = RankBitmap::bytes(DenseBits::words_through(max));
    match (all, super::build::dense_enough(keys, Some(max))) {
        (true, true) => dense,
        (true, false) => hashed,
        (false, _) => dense.min(hashed),
    }
}

/// Bytes the set of integer keys holds with the keys `sorted`, each below 2^32, in
/// increasing order ([`DenseBits::bytes_holding`]).
pub(crate) fn bitmap_tried(sorted: &[u64]) -> SetBytes {
    let containers = sorted.chunk_by(|a, b| a >> 16 == b >> 16);
    DenseBits::bytes_holding(containers.map(|keys| {
        let distinct = 1 + keys.windows(2).filter(|w| w[0] != w[1]).count();
        (index(keys[0] >> 16), distinct)
    }))
}

/// What building a dictionary of `keys` keys needs at the least ([`bitmap_least`]), whose hashed
/// form needs `hashed` ([`hashed_least`]): the largest key is `largest` if they are integers the
/// bitmap holds, and there are no other keys if `all`. Integer keys are collected in
/// a set first, which holds `tried` with the keys counted: the dense form, where the
/// dense rule keeps it; else the hashed form, built while the set is still held. When a
/// key the set cannot hold ends it, it is given back before the hashed form is
/// collected.
pub(crate) fn working_for(
    keys: u64,
    hashed: Working,
    (largest, tried): (Option<u64>, SetBytes),
    all: bool,
) -> Working {
    let Some(max) = largest.and_then(|m| u32::try_from(m).ok()) else {
        return Working {
            collecting: hashed.collecting + tried.filled,
            ..hashed
        };
    };
    let dense = bitmap_least(tried, max);
    let rehashed = hashed.after(dense.collecting, tried);
    match (all, super::build::dense_enough(keys, Some(max))) {
        (true, true) => dense,
        (true, false) => rehashed,
        (false, _) => Working {
            collecting: dense.collecting.max(hashed.collecting),
            building: dense.building.max(rehashed.building),
        },
    }
}

impl<'a, S: ByteSource> Set<'a, S> {
    fn assemble(
        header: Header,
        mphf: Mphf,
        dense: Option<RankBitmap>,
        sections: [Option<S>; 11],
        accountant: &'a dyn MemoryAccountant,
        resident: Reservation<'a>,
    ) -> Result<Self, DictionaryError> {
        let d = Self {
            header,
            mphf,
            dense,
            sections,
            accountant,
            resident,
            mapped: 0,
            prefix: OnceLock::new(),
        };
        d.validate()?;
        Ok(d)
    }

    /// Opens a set from its sections, as listed by [`Set::sections`].
    /// `section` gives the source of a section by name, or `None` if it is absent.
    /// The hash function (or the rank bitmap) is read into memory and reserved against
    /// `accountant`; the other sections are read on demand.
    ///
    /// # Errors
    ///
    /// [`DictionaryError::Corrupt`] if a section is missing, has the wrong size or an
    /// inconsistent content; budget and read errors.
    pub fn open(
        accountant: &'a dyn MemoryAccountant,
        mut section: impl FnMut(&str) -> Result<Option<S>, ReadError>,
    ) -> Result<Self, DictionaryError> {
        Self::open_sections(accountant, &mut section)
    }

    /// The number of keys of the set of these sections and what they are, from its header and the
    /// sizes of its sections alone; `None` where it has no valid header.
    ///
    /// # Errors
    ///
    /// Those of the read of the header.
    pub(crate) fn form_of(
        section: impl Fn(&str) -> Result<Option<S>, ReadError>,
    ) -> Result<Option<(u32, KeyForm)>, ReadError> {
        let Some(header) = Header::of(&section)? else {
            return Ok(None);
        };
        let keys = section(SECTION_NAMES[Sec::Keys as usize])?;
        let form = KeyForm {
            kind: header.kind,
            column: header.column,
            average: keys.map_or(0, |keys| keys.len().div_ceil(header.n.max(1))),
        };
        Ok(Some((u32::try_from(header.n).unwrap_or(u32::MAX), form)))
    }

    /// The most bytes that opening the dictionary of these sections takes, and what it then
    /// holds, from its header and the sizes of its sections alone; `None` where it has none
    /// that opens.
    pub fn opening(section: impl Fn(&str) -> Result<Option<S>, ReadError>) -> Option<(u64, u64)> {
        let of = |sec: Sec| section(SECTION_NAMES[sec as usize]).ok().flatten();
        let len_of = |sec: Sec| of(sec).map_or(0, |s| s.len());
        let header = Header::of(&section).ok()??;
        Some(match header.repr {
            Repr::Hashed => {
                let held = u64::from(header.parts) * (widen(size_of::<Part>()) + 4);
                let held = held + len_of(Sec::Pilots) + len_of(Sec::Remap);
                (held + len_of(Sec::Parts), held)
            }
            Repr::Dense => {
                let source = of(Sec::Dense)?;
                let held = RankBitmap::bytes(index((source.len() / 8).min(1 << 26)));
                // Of no bytes, so that a source in memory reads none to say that it is.
                let read = match source.slice(0..0) {
                    Some(_) => 0,
                    None => widen(READ_PIECE),
                };
                (held + read, held)
            }
        })
    }

    fn open_sections(
        accountant: &'a dyn MemoryAccountant,
        section: &mut dyn FnMut(&str) -> Result<Option<S>, ReadError>,
    ) -> Result<Self, DictionaryError> {
        let mut sections: [Option<S>; 11] = Default::default();
        for (slot, name) in sections.iter_mut().zip(SECTION_NAMES) {
            *slot = section(name)?;
        }
        let header_source = sections[Sec::Header as usize]
            .as_ref()
            .ok_or(DictionaryError::Corrupt("no ids.header section"))?;
        if header_source.len() != widen(HEADER_BYTES) {
            return Err(DictionaryError::Corrupt("ids.header is not 64 bytes"));
        }
        let header = Header::decode(&read_range(header_source, 0, widen(HEADER_BYTES))?)?;
        let len_of = |sec: Sec| sections[sec as usize].as_ref().map_or(0, ByteSource::len);
        let (mphf, dense, resident) = match header.repr {
            Repr::Hashed => {
                // The part table first (at most 2^16 rows): it says how long every
                // other array of the hash function must be, before any is read.
                let parts = sections[Sec::Parts as usize]
                    .as_ref()
                    .ok_or(DictionaryError::Corrupt("no ids.parts section"))?;
                let rows_len = widen(index(u64::from(header.parts)) * PartRow::BYTES);
                if parts.len() != rows_len {
                    return Err(DictionaryError::Corrupt("ids.parts has the wrong size"));
                }
                let _table = Reservation::new(accountant, "id dictionary part table", rows_len)?;
                let table = read_range(parts, 0, rows_len)?;
                let rows = || table.chunks_exact(PartRow::BYTES).map(PartRow::decode);
                let (mut slot_base, mut buckets, mut remap) = (0_u64, 0_u64, 0_u64);
                let mut bytes = 0;
                for r in rows() {
                    let (slots, nb) = part_shape(r.n);
                    let ok = u64::from(r.slot_base) == slot_base
                        && r.slots == slots
                        && r.buckets == nb
                        && u64::from(r.bucket_base) == buckets
                        && u64::from(r.remap_base) == remap;
                    if !ok {
                        return Err(DictionaryError::Corrupt("ids.parts is inconsistent"));
                    }
                    slot_base += u64::from(r.n);
                    buckets += u64::from(r.buckets);
                    remap += u64::from(r.slots - r.n);
                    bytes += Part::bytes_for(r.n) + 4;
                }
                if slot_base != header.n
                    || len_of(Sec::Pilots) != buckets
                    || len_of(Sec::Remap) != 4 * remap
                {
                    return Err(DictionaryError::Corrupt(
                        "the hash function does not cover n keys",
                    ));
                }
                let resident = Reservation::new(accountant, HASH_FUNCTION, bytes)?;
                let pilots = sections[Sec::Pilots as usize]
                    .as_ref()
                    .ok_or(DictionaryError::Corrupt("no ids.pilots section"))?;
                let remaps = sections[Sec::Remap as usize]
                    .as_ref()
                    .ok_or(DictionaryError::Corrupt("no ids.remap section"))?;
                let mut mphf = Mphf::with_parts(header.part_bits, index(u64::from(header.parts)));
                for r in rows() {
                    let remap_len = u64::from(r.slots - r.n);
                    let remap = read_range(remaps, 4 * u64::from(r.remap_base), 4 * remap_len)?
                        .chunks_exact(4)
                        .map(|c| u32_at(c, 0))
                        .collect();
                    mphf.push(Part {
                        n: r.n,
                        slots: r.slots,
                        buckets: r.buckets,
                        seed: r.seed,
                        pilots: read_range(pilots, u64::from(r.bucket_base), u64::from(r.buckets))?,
                        remap,
                    });
                }
                (mphf, None, resident)
            }
            Repr::Dense => {
                let source = sections[Sec::Dense as usize]
                    .as_ref()
                    .ok_or(DictionaryError::Corrupt("no ids.dense section"))?;
                let len = source.len();
                // At most 2^32 bits.
                if len % 8 != 0 || len > 1 << 29 {
                    return Err(DictionaryError::Corrupt("ids.dense has the wrong size"));
                }
                let words_len = index(len / 8);
                let resident = Reservation::new(
                    accountant,
                    "id dictionary dense bitmap",
                    RankBitmap::bytes(words_len),
                )?;
                let mut words = Vec::with_capacity(words_len);
                for_each_record_chunk(source, 8, READ_PIECE, accountant, |_, bytes| {
                    words.extend(bytes.chunks_exact(8).map(|c| u64_at(c, 0)));
                    Ok(())
                })?;
                (Mphf::default(), Some(RankBitmap::new(words)?), resident)
            }
        };
        Self::assemble(header, mphf, dense, sections, accountant, resident)
    }

    fn sec(&self, sec: Sec) -> Option<&S> {
        self.sections[sec as usize].as_ref()
    }

    fn need(&self, sec: Sec) -> Result<&S, DictionaryError> {
        self.sec(sec).ok_or(DictionaryError::Corrupt(
            "a section the header requires is missing",
        ))
    }

    /// Checks that every section is present with the size the header implies, and
    /// that the hash function's tables are consistent.
    fn validate(&self) -> Result<(), DictionaryError> {
        let h = &self.header;
        let n = h.n;
        match h.repr {
            Repr::Dense => {
                let d = self
                    .dense
                    .as_ref()
                    .ok_or(DictionaryError::Corrupt("no dense bitmap"))?;
                if u64::from(d.len()) != n {
                    return Err(DictionaryError::Corrupt("ids.dense does not hold n keys"));
                }
            }
            Repr::Hashed => {
                let m = &self.mphf;
                if m.parts.len() != index(u64::from(h.parts)) {
                    return Err(DictionaryError::Corrupt("ids.parts has the wrong size"));
                }
                let mut slot_base = 0_u64;
                for (p, &base) in m.parts.iter().zip(&m.slot_base) {
                    let (slots, nb) = part_shape(p.n);
                    let ok = u64::from(base) == slot_base
                        && p.slots == slots
                        && p.buckets == nb
                        && p.pilots.len() == index(u64::from(nb))
                        && p.remap.len() == index(u64::from(slots - p.n));
                    if !ok {
                        return Err(DictionaryError::Corrupt("ids.parts is inconsistent"));
                    }
                    // Every remapped slot is a slot of the part.
                    if p.remap.iter().any(|&x| x >= p.n.max(1)) {
                        return Err(DictionaryError::Corrupt(
                            "ids.remap points outside its part",
                        ));
                    }
                    slot_base += u64::from(p.n);
                }
                if slot_base != n {
                    return Err(DictionaryError::Corrupt(
                        "the hash function does not cover n keys",
                    ));
                }
            }
        }
        for sec in Sec::ALL {
            let problem = match (wanted(h, sec), self.sec(sec)) {
                (Want::Absent, Some(_)) => {
                    "a section that does not belong to this representation is present"
                }
                (Want::Present | Want::Len(_), None) => "a section the header requires is missing",
                (Want::Len(len), Some(s)) if s.len() != len => "a section has the wrong size",
                _ => continue,
            };
            return Err(DictionaryError::Corrupt(problem));
        }
        if h.repr == Repr::Hashed && h.kind.width().is_none() {
            self.key_offsets_cover()?;
        }
        Ok(())
    }

    /// Checks that the `n + 1` offsets of the keys start at 0 and end at the length of
    /// the keys (each look-up then checks its own pair).
    fn key_offsets_cover(&self) -> Result<(), DictionaryError> {
        let offsets = self.need(Sec::KeyOffsets)?;
        let first = read_u64(offsets, 0)?;
        let last = read_u64(offsets, self.header.n)?;
        if first != 0 || last != self.need(Sec::Keys)?.len() {
            return Err(DictionaryError::Corrupt(
                "offsets do not cover their section",
            ));
        }
        Ok(())
    }

    /// An id read from a section, checked to be below `n`.
    fn checked_id(&self, raw: u32) -> Result<u32, DictionaryError> {
        if u64::from(raw) < self.header.n {
            Ok(raw)
        } else {
            Err(DictionaryError::Corrupt(
                "an id in a section is not below n",
            ))
        }
    }

    /// The sections to store, by name, in the order of [`SECTION_NAMES`].
    pub fn sections(&self) -> impl Iterator<Item = (&'static str, &S)> {
        SECTION_NAMES
            .iter()
            .zip(&self.sections)
            .filter_map(|(name, s)| s.as_ref().map(|s| (*name, s)))
    }

    /// Number of keys (and of nodes).
    #[must_use]
    pub fn len(&self) -> u32 {
        // Checked below 2^32 when the header was decoded or built.
        u32::try_from(self.header.n).unwrap_or(u32::MAX)
    }

    /// Whether the dictionary has no keys.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.header.n == 0
    }

    /// The kind its keys were recognized as.
    #[must_use]
    pub fn kind(&self) -> KeyKind {
        self.header.kind
    }

    /// The type of the input column; reverse look-ups give keys back in it.
    #[must_use]
    pub fn column(&self) -> IdColumnType {
        self.header.column
    }

    /// How ids were assigned: [`IdOrder::FirstAppearance`] or [`IdOrder::SortedKey`].
    #[must_use]
    pub fn order(&self) -> IdOrder {
        self.header.order
    }

    /// Reserves the page tables of its mapped sections as a part of what it holds: a build looks
    /// its identifiers up all over them. A graph file's are its map's (`everygraph_core::reserve`).
    ///
    /// # Errors
    ///
    /// [`DictionaryError::Budget`] when the accountant does not have them.
    #[cfg(feature = "native")]
    pub(crate) fn map(&mut self) -> Result<(), DictionaryError> {
        let mapped = self.sections().filter(|(_, s)| s.as_slice().is_some());
        let bytes = mapped.map(|(_, s)| s.len()).sum();
        let tables = everygraph_core::page_tables(bytes);
        self.resident.grow(tables)?;
        self.mapped += tables;
        Ok(())
    }

    /// Bytes reserved for what it holds: in memory, and in the page tables of what it maps
    /// ([`map`](Self::map)).
    pub(crate) fn reserved_bytes(&self) -> u64 {
        self.resident.bytes()
    }

    /// Bytes held in memory, as they are reserved: the hash function, or the rank bitmap, whose
    /// words may be fewer than what was reserved for them (`build_dense`).
    #[must_use]
    pub fn resident_bytes(&self) -> u64 {
        self.resident.bytes() - self.mapped
    }

    fn normalize<'k>(&self, key: Key<'k>, buf: &'k mut [u8; MAX_FIXED_WIDTH]) -> Option<&'k [u8]> {
        self.header.kind.normalize(self.header.column, key, buf)
    }

    /// The id of `key`, or `None` if it is not in the dictionary. Hexadecimal and UUID
    /// keys are matched in any case, among other text where a whole column of the input had
    /// their form. An integer may be given as one or as decimal text, whatever the column has.
    ///
    /// # Errors
    ///
    /// A section could not be read, or holds a value it cannot hold
    /// ([`DictionaryError::Corrupt`]).
    pub fn lookup(&self, key: Key<'_>) -> Result<Option<NodeId>, DictionaryError> {
        let is_integer = matches!(
            self.header.column,
            IdColumnType::Int { .. } | IdColumnType::UInt { .. }
        );
        match key {
            Key::UInt(id) if !is_integer => self.id_of(Key::Bytes(id.to_string().as_bytes()), true),
            Key::Int(id) if !is_integer => self.id_of(Key::Bytes(id.to_string().as_bytes()), true),
            key => self.id_of(key, true),
        }
    }

    /// The id of `key`, which must be one of the dictionary's keys: the key read back
    /// is not compared, which saves one read. For any other key the
    /// result is some id, or `None` if the key is not of the dictionary's kind. This is
    /// the mapping of the build's second pass, whose keys are those of the first.
    ///
    /// # Errors
    ///
    /// A section could not be read, or holds a value it cannot hold
    /// ([`DictionaryError::Corrupt`]).
    pub fn id_of_member(&self, key: Key<'_>) -> Result<Option<NodeId>, DictionaryError> {
        self.id_of(key, false)
    }

    /// The id of `key`, whose bytes are compared with the key read back when `verify`. The
    /// keys of a bitmap are integers, looked up without their bytes.
    #[inline]
    fn id_of(&self, key: Key<'_>, verify: bool) -> Result<Option<NodeId>, DictionaryError> {
        if let Some(bitmap) = &self.dense {
            return self.id_in(bitmap, int_code(self.header.column, key));
        }
        if !self.header.lowercase.is_empty() {
            let mut buf = [0; LONGEST_ADDRESS];
            return self.id_as_stored(self.header.lowercase.key(key, &mut buf), verify);
        }
        self.id_as_stored(key, verify)
    }

    /// The id of `key` in the case in which it is stored.
    #[inline]
    fn id_as_stored(&self, key: Key<'_>, verify: bool) -> Result<Option<NodeId>, DictionaryError> {
        let mut buf = [0_u8; MAX_FIXED_WIDTH];
        match self.normalize(key, &mut buf) {
            Some(norm) => self.id_of_normalized(norm, verify),
            None => Ok(None),
        }
    }

    /// The id in `bitmap` of the integer key of `code`.
    #[inline]
    fn id_in(
        &self,
        bitmap: &RankBitmap,
        code: Option<u64>,
    ) -> Result<Option<NodeId>, DictionaryError> {
        let bit = code.and_then(|code| dense_index(self.header.column, code));
        match bit.and_then(|bit| bitmap.rank(bit)) {
            Some(rank) => self.rank_to_id(rank).map(Some),
            None => Ok(None),
        }
    }

    fn id_of_normalized(
        &self,
        norm: &[u8],
        verify: bool,
    ) -> Result<Option<NodeId>, DictionaryError> {
        if self.header.n == 0 {
            return Ok(None);
        }
        if let Some(bitmap) = &self.dense {
            return self.id_in(bitmap, norm.try_into().ok().map(u64::from_be_bytes));
        }
        let slot = u64::from(self.mphf.eval(KeyHash::of(norm, self.header.hash_seed)));
        let id = self.checked_id(read_u32(self.sec(Sec::SlotToId).expect("validated"), slot)?)?;
        if verify {
            let (keys, at, len) = self.key_place(id)?;
            if len != norm.len() || !equal_at(keys, at, norm)? {
                return Ok(None);
            }
        }
        Ok(Some(NodeId::new(id)))
    }

    fn rank_to_id(&self, rank: u32) -> Result<NodeId, DictionaryError> {
        if self.header.renumbered {
            let raw = read_u32(self.sec(Sec::RankToId).expect("validated"), u64::from(rank))?;
            Ok(NodeId::new(self.checked_id(raw)?))
        } else {
            Ok(NodeId::new(rank))
        }
    }

    /// Where the normalized key of `id` is stored, in a hashed dictionary: the section,
    /// the offset and the length.
    pub(crate) fn key_place(&self, id: u32) -> Result<(&S, u64, usize), DictionaryError> {
        let id = u64::from(id);
        let width = self.header.kind.width();
        let keys = self.need(Sec::Keys)?;
        Ok(match width {
            Some(w) => (keys, id * widen(w), w),
            None => {
                let (a, b) = read_offsets(self.need(Sec::KeyOffsets)?, id, keys.len())?;
                (keys, a, index(b - a))
            }
        })
    }

    /// What building this dictionary needed at the least, by the rule that plans it before its
    /// keys are read ([`working_for`]), with the keys that it has. The blocks of the passes are
    /// rounded as `rounding` says.
    ///
    /// # Errors
    ///
    /// The keys, or their lengths, could not be read ([`Set::lengths`]).
    pub(crate) fn working(&self, rounding: Rounding) -> Result<Working, DictionaryError> {
        if let Some(d) = &self.dense {
            return Ok(bitmap_least(
                DenseBits::bytes_holding(DenseBits::containers_of(d.words())),
                d.select(d.len().saturating_sub(1)).unwrap_or(0),
            ));
        }
        let (n, parts) = (self.header.n, Sampled::Parts(self.header.part_bits));
        let hashed = hashed_least(&self.lengths()?, parts, false, rounding);
        let sorted =
            self.header.kind == KeyKind::Integers && self.header.order == IdOrder::SortedKey;
        if !sorted || n == 0 {
            return Ok(hashed);
        }
        Ok(working_for(n, hashed, self.tried()?, true))
    }

    /// Of the integer keys of a hashed set, in their order: the largest, where the bitmap that
    /// they were collected in first holds them all; and what it holds with those that it can. It
    /// looks for the end of each container, and reads no key between.
    fn tried(&self) -> Result<(Option<u64>, SetBytes), DictionaryError> {
        let (keys, n) = (self.need(Sec::Keys)?, self.header.n);
        let key = |id: u64| {
            let mut key = [0; 8];
            keys.read_at(id * 8, &mut key)?;
            Ok::<_, DictionaryError>(u64::from_be_bytes(key))
        };
        // The first from `start` to `end` whose key is `least` or more.
        let first = |mut start: u64, mut end: u64, least: u64| {
            while start < end {
                let middle = start.midpoint(end);
                if key(middle)? < least {
                    start = middle + 1;
                } else {
                    end = middle;
                }
            }
            Ok::<_, DictionaryError>(start)
        };
        let base = dense_base(self.header.column);
        let from = first(0, n, base)?;
        let mut at = from;
        let mut largest = None;
        let mut container = || {
            if at == n {
                return Ok(None);
            }
            let Some(bit) = dense_index(self.header.column, key(at)?) else {
                largest = None;
                return Ok(None);
            };
            let number = bit >> CONTAINER_BITS;
            let next = base + ((u64::from(number) + 1) << CONTAINER_BITS);
            let end = first(at + 1, n.min(at + (1 << CONTAINER_BITS)), next)?;
            let of_it = (index(u64::from(number)), index(end - at));
            at = end;
            largest = Some(key(end - 1)? - base);
            Ok::<_, DictionaryError>(Some(of_it))
        };
        let mut read = Ok(());
        let containers = std::iter::from_fn(|| {
            container().unwrap_or_else(|e| {
                read = Err(e);
                None
            })
        });
        let held = DenseBits::bytes_holding(containers);
        read?;
        Ok((largest.filter(|_| from == 0), held))
    }

    /// The lengths of the normalized keys. Keys of variable length are read from their
    /// offsets, through a buffer of at most [`LENGTHS_PIECE`] reserved while it reads.
    ///
    /// # Errors
    ///
    /// Read errors; [`DictionaryError::Corrupt`] when the offsets decrease.
    fn lengths(&self) -> Result<KeyLengths, DictionaryError> {
        let n = self.header.n;
        if let Some(w) = self.header.kind.width() {
            return Ok(KeyLengths::uniform(n, widen(w)));
        }
        let offsets = self.need(Sec::KeyOffsets)?;
        let mut lengths = KeyLengths::default();
        let mut start = None;
        for_each_record_chunk(offsets, 8, LENGTHS_PIECE, self.accountant, |_, bytes| {
            for c in bytes.chunks_exact(8) {
                let end = u64_at(c, 0);
                if let Some(start) = start {
                    let len = end
                        .checked_sub(start)
                        .ok_or(DictionaryError::Corrupt("an offset is out of its section"))?;
                    lengths.add(len);
                }
                start = Some(end);
            }
            Ok(())
        })?;
        Ok(lengths)
    }

    /// The bytes of every normalized key together, as the sections give them.
    pub(crate) fn key_bytes(&self) -> u64 {
        let n = self.header.n;
        match self.header.kind.width() {
            Some(w) => n * widen(w),
            None => self.sec(Sec::Keys).map_or(0, ByteSource::len),
        }
    }

    /// Key of `id`, normalized.
    fn read_key(&self, id: u32, out: &mut Vec<u8>) -> Result<(), DictionaryError> {
        let (keys, at, len) = self.key_place(id)?;
        out.resize(len, 0);
        Ok(keys.read_at(at, out)?)
    }

    /// The normalized bytes of the key of `id` (8 big-endian bytes for integers, the
    /// decoded bytes for hexadecimal, UUID and base58 keys).
    ///
    /// # Errors
    ///
    /// [`DictionaryError::UnknownId`] if `id` is not below [`Set::len`]; read
    /// errors.
    pub fn normalized_key(&self, id: NodeId, out: &mut Vec<u8>) -> Result<(), DictionaryError> {
        if u64::from(id.get()) >= self.header.n {
            return Err(DictionaryError::UnknownId(id));
        }
        out.clear();
        if let Some(d) = &self.dense {
            let rank = if self.header.renumbered {
                self.checked_id(read_u32(self.need(Sec::IdToRank)?, u64::from(id.get()))?)?
            } else {
                id.get()
            };
            let bit = d
                .select(rank)
                .ok_or(DictionaryError::Corrupt("rank out of the bitmap"))?;
            let code = dense_base(self.header.column) + u64::from(bit);
            out.extend_from_slice(&code.to_be_bytes());
            return Ok(());
        }
        let (source, at, len) = self.key_place(id.get())?;
        out.resize(len, 0);
        Ok(source.read_at(at, out)?)
    }

    /// The key of `id`, in the type of the input column: hexadecimal and UUIDs as
    /// lowercase text with the prefix the input used.
    ///
    /// # Errors
    ///
    /// [`DictionaryError::UnknownId`] if `id` is not below [`Set::len`]; read
    /// errors.
    pub fn key(&self, id: NodeId) -> Result<super::OwnedKey, DictionaryError> {
        let mut buf = Vec::new();
        self.normalized_key(id, &mut buf)?;
        Ok(self.header.kind.render(self.header.column, &buf))
    }

    /// Checks that ids and keys are a bijection: the key of every id is looked up and
    /// must give that id back, which also proves no two ids share a key
    /// (`everygraph verify --deep`). Reads every key once, in parallel, each range of ids
    /// through a buffer of the longest key, one for each thread, reserved before any key
    /// is read.
    ///
    /// # Errors
    ///
    /// [`DictionaryError::Budget`] when the budget does not hold the buffers;
    /// [`DictionaryError::Corrupt`] for the first id, in id order, whose key does not
    /// look up to it; read errors.
    pub fn verify(&self) -> Result<(), DictionaryError>
    where
        S: Sync,
    {
        const GRAIN: std::num::NonZeroUsize = std::num::NonZeroUsize::new(1 << 14).expect("> 0");
        let longest = longest(self.header.kind);
        // The ranges that run at once: one a thread of the pool that runs them. A buffer
        // grown as keys come would double past what is reserved for it.
        let ranges = index(self.header.n).div_ceil(GRAIN.get());
        let threads = everygraph_core::par::sum_over_threads(|| Some(1)).unwrap_or(1);
        let _held = Reservation::new(
            self.accountant,
            CHECK,
            widen(longest) * threads.min(widen(ranges)),
        )?;
        // The first id of the first range that failed, and its error: a range past it
        // stops at once.
        let failed = AtomicUsize::new(usize::MAX);
        let error = Mutex::new(None);
        everygraph_core::par::for_each_range(index(self.header.n), GRAIN, |ids| {
            let start = ids.start;
            let mut key = Vec::with_capacity(longest);
            let checked = ids
                .take_while(|_| failed.load(Relaxed) > start)
                .try_for_each(|id| {
                    // `n` is below 2^32 (checked when the header was decoded).
                    let id = NodeId::new(u32::try_from(id).unwrap_or(u32::MAX));
                    self.normalized_key(id, &mut key)?;
                    let found = match self.header.kind {
                        // As the look-up of a text, which may put it in lowercase.
                        KeyKind::Bytes => self.id_of(Key::Bytes(&key), true)?,
                        // The half byte before an odd number of digits is in no text.
                        KeyKind::Hex { digits, .. } if digits % 2 == 1 && key[0] >> 4 != 0 => None,
                        _ => self.id_of_normalized(&key, true)?,
                    };
                    if found == Some(id) {
                        Ok(())
                    } else {
                        Err(DictionaryError::Corrupt(
                            "the key of an id does not look up to that id",
                        ))
                    }
                });
            if let Err(e) = checked {
                let mut error = lock(&error);
                if start < failed.load(Relaxed) {
                    failed.store(start, Relaxed);
                    *error = Some(e);
                }
            }
        });
        error
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner)
            .map_or(Ok(()), Err)
    }

    /// The position of `id` in graph order: equal to the id until the dictionary is
    /// renumbered, and unchanged by renumbering.
    ///
    /// # Errors
    ///
    /// [`DictionaryError::UnknownId`] if `id` is not below [`Set::len`]; read
    /// errors.
    pub fn graph_position(&self, id: NodeId) -> Result<u32, DictionaryError> {
        if u64::from(id.get()) >= self.header.n {
            return Err(DictionaryError::UnknownId(id));
        }
        if !self.header.renumbered {
            return Ok(id.get());
        }
        let sec = match self.header.repr {
            Repr::Dense => Sec::IdToRank,
            Repr::Hashed => Sec::Order,
        };
        self.checked_id(read_u32(self.need(sec)?, u64::from(id.get()))?)
    }

    /// Ids of the keys that start with `prefix`, in key order, at most `limit` of
    /// them. The sorted index this needs is built on the first call (from the key
    /// store, reserved against the accountant) and kept.
    ///
    /// # Errors
    ///
    /// [`DictionaryError::Unsupported`] for kinds whose text is not stored as it is
    /// (integers, hexadecimal, UUIDs, base58); budget and read errors.
    pub fn prefix_search(
        &self,
        prefix: &[u8],
        limit: usize,
    ) -> Result<Vec<NodeId>, DictionaryError> {
        Ok(self.prefix_index()?.prefix(prefix, limit))
    }

    fn prefix_index(&self) -> Result<&PrefixIndex<'a>, DictionaryError> {
        if let Some(p) = self.prefix.get() {
            return Ok(p);
        }
        if !matches!(self.header.kind, KeyKind::Bytes | KeyKind::Fixed { .. }) {
            return Err(DictionaryError::Unsupported(
                "prefix search is for keys stored as they are (text and bytes)",
            ));
        }
        let built = PrefixIndex::build(self, self.accountant)?;
        Ok(self.prefix.get_or_init(|| built))
    }

    /// A dictionary with new ids: the key of old id `i` gets id `permutation[i]`. The
    /// hash function and the keys are kept; graph order is not changed
    /// ([`Set::graph_position`]). For a locality renumbering (#179).
    ///
    /// # Errors
    ///
    /// [`DictionaryError::InvalidPermutation`] if `permutation` is not a permutation of
    /// `0..len`; budget, read and scratch errors.
    pub fn renumber<'b, Sc: Scratch>(
        &self,
        permutation: &[u32],
        scratch: &'b Sc,
        accountant: &'b dyn MemoryAccountant,
    ) -> Result<Set<'b, Sc::Source>, DictionaryError> {
        self.renumber_into(permutation, scratch, accountant)
    }

    fn renumber_into<'b, Sc: Scratch>(
        &self,
        permutation: &[u32],
        scratch: &'b Sc,
        accountant: &'b dyn MemoryAccountant,
    ) -> Result<Set<'b, Sc::Source>, DictionaryError> {
        let n = self.header.n;
        if widen(permutation.len()) != n {
            return Err(DictionaryError::InvalidPermutation);
        }
        // A buffer of `bytes` bytes, as its pages hold it.
        let held = |bytes: usize| {
            let bytes = accountant.pages().rounding().block(widen(bytes));
            Reservation::new(accountant, RENUMBERING, bytes)
        };
        {
            let _seen_memory = held(8 * index(n.div_ceil(64)))?;
            let mut seen = filled(accountant.pages(), index(n.div_ceil(64)), 0_u64)?;
            for &p in permutation {
                let p = index(u64::from(p));
                if widen(p) >= n || seen[p / 64] & (1 << (p % 64)) != 0 {
                    return Err(DictionaryError::InvalidPermutation);
                }
                seen[p / 64] |= 1 << (p % 64);
            }
        }
        // The write buffers of the two sections written at once at most. Each buffer of
        // a chunk, a key or a record is reserved where it is made, the read buffer
        // reserves itself, and each scatter its write buffers.
        let _sections = Reservation::new(accountant, RENUMBERING, widen(2 * WRITE_BUFFER))?;
        let longest = longest(self.header.kind);
        let task_bytes = (accountant.available() / 8).clamp(1 << 20, 1 << 30);
        let mut sections: [Option<Sc::Source>; 11] = Default::default();
        let copy = |src: &S| -> Result<Sc::Source, DictionaryError> {
            let mut s = Spill::new(scratch, "id dictionary section")?;
            for_each_record_chunk(src, 1, READ_PIECE, accountant, |_, b| Ok(s.write(b)?))?;
            Ok(s.seal(scratch)?)
        };
        // Old id -> u32 value, scattered to new ids: graph positions, ranks, slots.
        let scatter_u32 = |value_of: &dyn Fn(u64, &[u8]) -> u32,
                           source: Option<&S>|
         -> Result<Sc::Source, DictionaryError> {
            let mut scatter = Scatter::new(scratch, accountant, n, Some(4), 8, task_bytes / 3)?;
            let mut emit = |old: u64, raw: &[u8]| -> Result<(), DictionaryError> {
                Ok(scatter.put(permutation[index(old)], &value_of(old, raw).to_le_bytes())?)
            };
            match source {
                Some(src) => {
                    for_each_record_chunk(src, 4, READ_PIECE, accountant, |first, bytes| {
                        for (i, raw) in bytes.chunks_exact(4).enumerate() {
                            emit(first + widen(i), raw)?;
                        }
                        Ok(())
                    })?;
                }
                None => {
                    for old in 0..n {
                        emit(old, &[])?;
                    }
                }
            }
            let mut out = Spill::new(scratch, "id dictionary section")?;
            scatter.finish(scratch, accountant, &mut out, None)?;
            Ok(out.seal(scratch)?)
        };
        let identity = |old: u64, _: &[u8]| u32::try_from(old).expect("ids below 2^32");
        let stored = |_: u64, raw: &[u8]| u32_at(raw, 0);
        // old id -> new id, applied to a stream of ids.
        let map_ids = |src: &S| -> Result<Sc::Source, DictionaryError> {
            let mut s = Spill::new(scratch, "id dictionary section")?;
            for_each_record_chunk(src, 4, READ_PIECE, accountant, |_, bytes| {
                let _mapped = held(bytes.len())?;
                let mut mapped = buf(accountant.pages(), bytes.len())?;
                for c in bytes.chunks_exact(4) {
                    let old = self.checked_id(u32_at(c, 0))?;
                    mapped.extend_from_slice(&permutation[index(u64::from(old))].to_le_bytes());
                }
                Ok(s.write(&mapped)?)
            })?;
            Ok(s.seal(scratch)?)
        };
        let put = |sections: &mut [Option<Sc::Source>; 11], sec: Sec, s: Sc::Source| {
            sections[sec as usize] = Some(s);
        };
        let mut header = self.header;
        header.renumbered = true;
        let resident = match self.header.repr {
            Repr::Dense => {
                put(&mut sections, Sec::Dense, copy(self.need(Sec::Dense)?)?);
                // rank -> new id, and new id -> rank.
                let rank_to_id = match self.sec(Sec::RankToId) {
                    Some(src) => map_ids(src)?,
                    None => {
                        let mut s = Spill::new(scratch, "id dictionary section")?;
                        s.write_le(permutation, u32::to_le_bytes)?;
                        s.seal(scratch)?
                    }
                };
                put(&mut sections, Sec::RankToId, rank_to_id);
                let id_to_rank = match self.sec(Sec::IdToRank) {
                    Some(src) => scatter_u32(&stored, Some(src))?,
                    None => scatter_u32(&identity, None)?,
                };
                put(&mut sections, Sec::IdToRank, id_to_rank);
                Reservation::new(
                    accountant,
                    "id dictionary dense bitmap",
                    self.resident_bytes(),
                )?
            }
            Repr::Hashed => {
                for sec in [Sec::Parts, Sec::Pilots, Sec::Remap] {
                    put(&mut sections, sec, copy(self.need(sec)?)?);
                }
                let order = match self.sec(Sec::Order) {
                    Some(src) => scatter_u32(&stored, Some(src))?,
                    None => scatter_u32(&identity, None)?,
                };
                put(&mut sections, Sec::Order, order);
                let width = self.header.kind.width();
                put(
                    &mut sections,
                    Sec::SlotToId,
                    map_ids(self.need(Sec::SlotToId)?)?,
                );
                // Keys to their new ids.
                let record = width.map_or(8 + 16, |w| 4 + w);
                let mut scatter =
                    Scatter::new(scratch, accountant, n, width, widen(record), task_bytes / 3)?;
                let _key = held(longest)?;
                let mut key = Vec::with_capacity(longest);
                for old in 0..n {
                    let id = u32::try_from(old).expect("below 2^32");
                    self.read_key(id, &mut key)?;
                    scatter.put(permutation[index(old)], &key)?;
                }
                let mut keys = Spill::new(scratch, "id dictionary section")?;
                let mut offsets = Spill::new(scratch, "id dictionary section")?;
                scatter.finish(
                    scratch,
                    accountant,
                    &mut keys,
                    width.is_none().then_some(&mut offsets),
                )?;
                put(&mut sections, Sec::Keys, keys.seal(scratch)?);
                if width.is_none() {
                    put(&mut sections, Sec::KeyOffsets, offsets.seal(scratch)?);
                }
                Reservation::new(accountant, HASH_FUNCTION, self.resident_bytes())?
            }
        };
        let mut hs = Spill::new(scratch, "id dictionary section")?;
        hs.write(&header.encode())?;
        put(&mut sections, Sec::Header, hs.seal(scratch)?);
        Set::assemble(
            header,
            self.mphf.clone(),
            self.dense.clone(),
            sections,
            accountant,
            resident,
        )
    }
}

/// The bytes of the longest key of `kind`: what checking a set takes on one thread
/// ([`Set::verify`]).
pub(crate) fn longest(kind: KeyKind) -> usize {
    kind.width().unwrap_or(MAX_KEY_BYTES)
}

pub(crate) fn read_u32(source: &dyn ByteSource, i: u64) -> Result<u32, ReadError> {
    let mut b = [0_u8; 4];
    source.read_at(i * 4, &mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64(source: &dyn ByteSource, i: u64) -> Result<u64, ReadError> {
    let mut b = [0_u8; 8];
    source.read_at(i * 8, &mut b)?;
    Ok(u64::from_le_bytes(b))
}

/// Bytes of a stored key compared per read, on the stack.
const COMPARE_CHUNK: usize = 512;

/// Whether the bytes at `at` of `source` are `key`, read [`COMPARE_CHUNK`] bytes at a time.
fn equal_at(source: &dyn ByteSource, mut at: u64, key: &[u8]) -> Result<bool, DictionaryError> {
    let mut chunk = [0_u8; COMPARE_CHUNK];
    for part in key.chunks(COMPARE_CHUNK) {
        let got = &mut chunk[..part.len()];
        source.read_at(at, got)?;
        if got != part {
            return Ok(false);
        }
        at += widen(part.len());
    }
    Ok(true)
}

/// Offsets `i` and `i + 1` of an offsets section, checked before anything is
/// allocated: increasing, within `data_len`, and at most a key apart.
fn read_offsets(
    source: &dyn ByteSource,
    i: u64,
    data_len: u64,
) -> Result<(u64, u64), DictionaryError> {
    let mut b = [0_u8; 16];
    source.read_at(i * 8, &mut b)?;
    let (a, c) = (u64_at(&b, 0), u64_at(&b, 8));
    if c < a || c > data_len || c - a > widen(MAX_KEY_BYTES) {
        return Err(DictionaryError::Corrupt("an offset is out of its section"));
    }
    Ok((a, c))
}
