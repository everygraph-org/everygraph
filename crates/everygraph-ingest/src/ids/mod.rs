// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The identifier dictionary: the keys of the input (addresses, user names, URLs,
//! integers) and the dense node ids `0..n` the engine works with, in both directions
//! (ADR 0008). A [`Dictionary`] has one [`Set`] of them, or one for each type of node, each with
//! its own keys (ADR 0038): what follows is of a set.
//!
//! # Use
//!
//! [`build_set`] reads a [`KeySource`] (any chunked, re-readable input) and
//! returns a [`Built`]: the [`Set`] and the keys that were invalid rows.
//! [`Set::lookup`] maps a key to its id, [`Set::key`] an id back to its
//! key, in the type of the input column ([`IdColumnType`], `docs/api-sketch.md` § 2.2). A
//! pipeline that reads its input itself drives a [`Collector`] directly: a [`Worker`]
//! per chunk, then [`Collector::finish`] and [`Distinct::build`].
//!
//! # Keys
//!
//! The kind of the keys is chosen from the first [`SAMPLE_SIZE`] keys of the input
//! ([`KeyKind::detect`]: one that fits each of them) or given
//! ([`BuildOptions::kind`]; `ids="string"` is [`KeyKind::Bytes`]). A key that does not
//! fit is an invalid row, left out and reported with its position
//! ([`InvalidKeys`], `docs/spec/graph-semantics.md` § 2.3); but where the kind of text was not
//! given, it makes every key be kept as it is written ([`KeyKind::Bytes`]), but in lowercase
//! where it has a form, hexadecimal or UUID, that every key of one column has. Integers are stored
//! as 8 bytes, hexadecimal text, UUIDs and base58 as their decoded bytes, fixed-size binary values
//! as they are, all at a fixed width with no offsets; anything else as bytes (at most
//! [`MAX_KEY_BYTES`]) with offsets. A fixed width is 1 to 64 bytes (1 to 128 hexadecimal digits): a
//! column type or a given kind outside that is refused before a key is read
//! ([`DictionaryError::Unsupported`]). Hexadecimal keys are matched in any case and given back in
//! lowercase, with `0x` when the input had a prefix (`0x` or `0X`); UUIDs in lowercase.
//!
//! # Graph order
//!
//! The ids are graph order (`docs/api-sketch.md` § 2.2, § 2.12): node `i` is the `i`-th
//! row of `g.nodes()`. [`IdOrder`] says how it is assigned — by first appearance in the
//! input, or by sorted key; [`IdOrder::Natural`] (the default) is sorted for integer
//! keys and first appearance otherwise. It is a function of the input and the options
//! only: the same at any thread count and memory budget, because every step that
//! depends on threads or budget (how keys are spread over workers, when tables spill,
//! how work is cut into tasks) is followed by one that orders by key, hash or position.
//! [`Set::renumber`] changes the internal ids later and records each node's
//! graph position ([`Set::graph_position`]), which never changes.
//!
//! An input with 2^32 or more distinct keys is refused ([`DictionaryError::TooManyNodes`],
//! ADR 0003) as soon as the count is exact: after each unit of phase B, or when the
//! bitmap of dense integers is counted. Ids beyond 32 bits are issue #114.
//!
//! # Dense integers
//!
//! Integer keys in sorted order are read into a set over `0..2^32` (from the column's
//! zero: 0 for unsigned columns and text, `i64` 0 for signed ones), which holds each
//! range of 2^16 keys in a table of 260 bytes while it has at most 96 of them and in a
//! bitmap of 8 KiB too above (`dense`), wherever the keys fall. They are
//! kept as a rank bitmap when the largest key `m` satisfies `m + 1 ≤ 64 · n` — the
//! bitmap then takes at most 8 bytes per key, less than the 12.3 bytes per key of the
//! hashed form of 8-byte keys — and otherwise go through the hash function like any
//! other kind (same ids). A key outside `0..2^32` sends the build to the hashed form
//! directly, and so does a key at or above 64 times an upper bound on the distinct keys
//! when the caller gives one ([`BuildOptions::max_keys`]): such a key cannot end in a
//! rank bitmap. A set the budget cannot hold while the keys are read is refused
//! ([`DictionaryError::Budget`]), once the keys are read again and counted, so that the
//! refusal names what the set takes ([`KeySource::collected`]): which form a dictionary
//! takes depends on its keys, never on the budget.
//!
//! # How a dictionary is built
//!
//! 1. **Distinct keys.** Each worker puts keys into its own hash table (key, smallest
//!    position seen). When the table cannot grow within the memory budget, it is
//!    written to the [`Scratch`] as a *run*, grouped by the top 10 bits of the key hash
//!    (1,024 fine partitions), and emptied. One key in 1,024 (by hash) is sampled.
//! 2. **Phase B, per unit** (a range of fine partitions): the unit's records are read
//!    from every run and deduplicated; the hash function's parts in the unit are
//!    solved; each key goes to the phase-C bucket of its order value (position, or key)
//!    with its slot.
//! 3. **Phase C, per bucket** (a range of the order value cut at quantiles of the
//!    sample): records are sorted and get consecutive ids; the arrays in id order are
//!    written; each key goes to phase D's range of its slot.
//! 4. **Phase D, per slot range:** the arrays in slot order are written.
//!
//! Every phase runs its tasks in parallel rounds whose memory is reserved through the
//! [`MemoryAccountant`](everygraph_core::MemoryAccountant) first; a budget that cannot
//! hold one task is refused with [`DictionaryError::Budget`]. The buffers of the build
//! and of [`Set::renumber`] that can reach 128 KiB come from the accountant's
//! [`Pages`](everygraph_core::MemoryAccountant::pages): with `everygraph_io::PAGES` a
//! freed buffer goes back to the system, so the process's anonymous memory follows the
//! ledger instead of the allocator's retention (ADR 0035). A refused map ends the build
//! with [`DictionaryError::AllocationFailed`]. What stays on the global allocator: the
//! sections read when a dictionary is opened, the hash function's parts and the rank
//! bitmap (each allocated once and kept), the prefix index, and the writers of
//! [`MemoryScratch`], which stand for the disk.
//!
//! # The stored form
//!
//! `docs/spec/eg-ids.md` says what the sections of a set and of a dictionary hold
//! ([`Set::sections`], [`Dictionary::sections`]). It does not say how to build the same bytes:
//! which solution the solver finds (pilot order, eviction cost, the number of recently placed
//! buckets protected, the eviction limit, the seeds tried, the order of remap entries), the part
//! count chosen from the sample, and the byte-identity of two builds are properties of this
//! implementation, documented in its code (`ids/mphf.rs`, `ids/build/`).
//!
//! Every id, slot and rank stored is below the number of keys, and two consecutive offsets are at
//! most [`MAX_KEY_BYTES`] apart; [`Set::open`], every look-up and [`Set::renumber`] check this, and
//! refuse a section that breaks it with [`DictionaryError::Corrupt`] before allocating anything for
//! it. The content of `ids.slot_to_id` is not otherwise verified when a set is opened: a wrong id
//! there makes [`Set::lookup`] find nothing (it compares keys), and [`Set::id_of_member`] (which
//! does not) return a wrong id below the number of keys.
//!
//! A forward look-up reads the hash function from memory and then `ids.slot_to_id` and
//! `ids.keys` (two reads, one when the key is known to be present: [`Set::id_of_member`]). A
//! reverse look-up is one read.

mod build;
mod dense;
mod dict;
pub(crate) mod hash;
mod kind;
mod lengths;
mod mphf;
mod prefix;
mod scratch;
mod set;
mod table;

use std::error::Error;
use std::fmt;

use everygraph_core::par::ThreadsError;
use everygraph_core::{InsufficientBudget, NodeId, ReadError};

pub use build::{
    Added, Batches, BuildOptions, Built, Collected, Collector, Distinct, InvalidKey, InvalidKeys,
    KeySource, Worker, build_set,
};
pub(crate) use build::{
    DENSE_BITS_PER_KEY, PASSES, Sampled, Stored, Working, bitmap_limit, dense_enough, hashed_in,
    hashed_least, sections_least,
};
pub(crate) use dense::SetBytes;
pub(crate) use dict::held_by;
pub use dict::{
    Dictionary, Found, MAX_NAME, MAX_SETS, Named, NodeType, NodeTypes, SETS, are_types,
    is_type_name,
};
pub(crate) use kind::{Detector, LONGEST_ADDRESS, UUID_TEXT, check_stored, write_uuid};
pub use kind::{
    IdColumnType, Key, KeyKind, Keys, MAX_KEY_BYTES, OwnedKey, SAMPLE_SIZE, as_text, shown,
};
pub(crate) use lengths::KeyLengths;
pub(crate) use scratch::{Buf, buf};
pub use scratch::{MemoryScratch, Scratch};
pub(crate) use set::{CHECK, bitmap_tried, resident_least, working_for};
pub use set::{KeyForm, SECTION_NAMES, Set};

/// How dense ids — and so graph order — are assigned when a dictionary is built.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum IdOrder {
    /// Sorted for integer keys, first appearance for every other kind.
    #[default]
    Natural,
    /// In the order the keys first appear in the input (smallest position first).
    FirstAppearance,
    /// In the order of the normalized keys: numeric for integers, the lowercase text
    /// for hexadecimal and UUIDs, bytewise otherwise.
    SortedKey,
}

impl IdOrder {
    /// What [`IdOrder::Natural`] means for `kind`; other orders are kept.
    #[must_use]
    pub fn resolve(self, kind: KeyKind) -> Self {
        match (self, kind) {
            (Self::Natural, KeyKind::Integers) => Self::SortedKey,
            (Self::Natural, _) => Self::FirstAppearance,
            (order, _) => order,
        }
    }
}

/// Why building, opening or using a dictionary failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum DictionaryError {
    /// The memory budget cannot hold even the smallest piece of the work.
    Budget(InsufficientBudget),
    /// The budget had room for a buffer of `bytes` bytes, but the system refused it.
    AllocationFailed {
        /// Bytes of the buffer.
        bytes: u64,
    },
    /// A section of the dictionary could not be read.
    Read(ReadError),
    /// The scratch storage could not be made or written.
    Scratch(std::io::Error),
    /// A run or another file of a build could not be read back from the scratch.
    ScratchRead(ReadError),
    /// While integer keys were collected in a bitmap, one was outside `0..2^32`:
    /// start again with [`BuildOptions::dense`] off ([`build_set`] does).
    NotDense,
    /// The input has `count` or more distinct keys, and node ids are 32 bits.
    TooManyNodes {
        /// Distinct keys counted when the limit was reached.
        count: u64,
    },
    /// Two different keys have the same 128-bit hash; [`build_set`] retries with
    /// another seed.
    HashCollision,
    /// A part of the hash function could not be solved; [`build_set`] retries
    /// with another seed.
    Unsolvable,
    /// The keys' hashes put far more of them in one unit of phase B than its share,
    /// which the budget is planned for; [`build_set`] retries with another seed.
    Uneven,
    /// Every hash seed tried met a collision, an unsolvable part or an uneven unit
    /// (never seen; possible only with crafted input).
    NoHashFunction {
        /// Seeds tried.
        seeds: u64,
    },
    /// An id that is not below the number of keys.
    UnknownId(NodeId),
    /// The argument of [`Set::renumber`] is not a permutation of `0..len`.
    InvalidPermutation,
    /// The operation does not apply to this dictionary.
    Unsupported(&'static str),
    /// The sections do not form a valid dictionary.
    Corrupt(&'static str),
    /// The input failed, with its own error.
    Input(Box<dyn Error + Send + Sync>),
    /// The system refused the threads of the build ([`KeySource::threads`]).
    Threads(ThreadsError),
}

impl fmt::Display for DictionaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Budget(e) => write!(f, "identifier dictionary: {e}"),
            Self::AllocationFailed { bytes } => write!(
                f,
                "identifier dictionary: the system could not allocate {bytes} bytes, within the memory budget"
            ),
            Self::Read(e) => write!(f, "identifier dictionary: {e}"),
            Self::Scratch(e) => write!(f, "identifier dictionary: temporary storage failed: {e}"),
            Self::ScratchRead(e) => write!(
                f,
                "identifier dictionary: temporary storage could not be read: {e}"
            ),
            Self::NotDense => write!(f, "an integer key is outside 0..2^32"),
            Self::TooManyNodes { count } => write!(
                f,
                "the input has at least {count} distinct node identifiers; this version of Everygraph \
                 numbers nodes with 32 bits and supports at most 4294967295 (2^32 - 1) nodes per graph. \
                 Graphs with more nodes are planned in issue #114 (beyond 2^32 nodes)"
            ),
            Self::HashCollision => {
                write!(f, "two different identifiers have the same 128-bit hash")
            }
            Self::Unsolvable => write!(f, "a part of the hash function could not be solved"),
            Self::Uneven => write!(
                f,
                "the identifiers' hashes fall unevenly across the hash function"
            ),
            Self::NoHashFunction { seeds } => write!(
                f,
                "no hash function found for these identifiers after {seeds} seeds (crafted input?)"
            ),
            Self::UnknownId(id) => write!(f, "node id {id} is not in the dictionary"),
            Self::InvalidPermutation => {
                write!(f, "the renumbering is not a permutation of the node ids")
            }
            Self::Unsupported(what) => write!(f, "not supported: {what}"),
            Self::Corrupt(what) => write!(f, "invalid identifier dictionary: {what}"),
            Self::Input(e) => write!(f, "reading the identifiers failed: {e}"),
            Self::Threads(e) => e.fmt(f),
        }
    }
}

impl Error for DictionaryError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Budget(e) => Some(e),
            Self::Read(e) | Self::ScratchRead(e) => Some(e),
            Self::Scratch(e) => Some(e),
            Self::Input(e) => Some(e.as_ref()),
            Self::Threads(e) => Some(e),
            _ => None,
        }
    }
}

impl From<ThreadsError> for DictionaryError {
    fn from(e: ThreadsError) -> Self {
        Self::Threads(e)
    }
}

impl From<InsufficientBudget> for DictionaryError {
    fn from(e: InsufficientBudget) -> Self {
        Self::Budget(e)
    }
}

/// A read of a section of the dictionary. A read of the scratch says so where it is made
/// ([`DictionaryError::ScratchRead`]).
impl From<ReadError> for DictionaryError {
    fn from(e: ReadError) -> Self {
        Self::Read(e)
    }
}

impl From<std::io::Error> for DictionaryError {
    fn from(e: std::io::Error) -> Self {
        Self::Scratch(e)
    }
}

/// The most distinct keys a dictionary takes: node ids are `u32`, and 2^32 itself is
/// refused (ADR 0003).
const MAX_NODES: u64 = (1 << 32) - 1;

fn too_many_nodes(count: u64) -> DictionaryError {
    DictionaryError::TooManyNodes { count }
}

/// Refuses a count of distinct keys that reaches 2^32.
fn check_node_count(count: u64) -> Result<(), DictionaryError> {
    if count > MAX_NODES {
        Err(too_many_nodes(count))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
