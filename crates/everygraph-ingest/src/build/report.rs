// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a build tells: how it ran ([`Report`]) and why it failed ([`BuildError`]).

use std::error::Error;
use std::{fmt, io};

use everygraph_core::par::ThreadsError;
use everygraph_core::{InsufficientBudget, MemoryError, ReadError};
use everygraph_format::adjacency::{EncodeError, FormatError};
use everygraph_format::columns::ColumnError;
use everygraph_format::container::ContainerError;
use everygraph_format::identity::DigestError;

use super::MAX_TYPES;
#[cfg(doc)]
use super::{Progress, check};
use crate::ids::{DictionaryError, InvalidKeys};
use crate::parquet::ParquetError;
#[cfg(doc)]
use crate::text::TextReader;
use crate::text::{Remarks, TextError};

/// How a build ran (`docs/ux-contract.md` § 3.2, `regime.name`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Regime {
    /// Every item was held in memory: nothing was written but the output.
    InMemory,
    /// The items of some buckets went to spill files.
    OnDisk,
}

/// What a build read and wrote: the ingest report of `docs/spec/graph-semantics.md`
/// § 2.8, and how the build ran.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Report {
    /// Rows of edges read.
    pub rows: u64,
    /// Rows that could not be read, or whose identifier does not fit the column's kind: those of
    /// a table of nodes too.
    pub rejected: u64,
    /// Loop rows dropped.
    pub dropped_self_loops: u64,
    /// Repeated rows dropped (`duplicates="collapse"`).
    pub dropped_duplicates: u64,
    /// Repeated rows merged into their pair (`duplicates="sum"`).
    pub merged: u64,
    /// Events stored.
    pub edges: u64,
    /// Loop rows stored.
    pub self_loops: u64,
    /// Rows stored as events that repeat a pair (`duplicates="events"`).
    pub repeated: u64,
    /// Pairs, kept loops included.
    pub pairs: u64,
    /// Nodes.
    pub nodes: u64,
    /// Those of each type, by its name; empty for a graph without types of node.
    pub types: Vec<(String, u64)>,
    /// Nodes with no stored edge.
    pub isolates: u64,
    /// Entries of the out-adjacency.
    pub entries: u64,
    /// Stored events of the out-adjacency (its `.events` section's count).
    pub events: u64,
    /// Bytes of the `.events` section; 0 when there is none.
    pub events_bytes: u64,
    /// The largest multiplicity of a pair (`docs/spec/graph-semantics.md` § 2.7); 0
    /// without a pair.
    pub multiplicity_max: u64,
    /// Whether the in-adjacency was written.
    pub in_adjacency: bool,
    /// In memory, or with spills.
    pub regime: Regime,
    /// Buckets the items were cut into.
    pub buckets: usize,
    /// What there is to say of the rows read.
    pub remarks: Remarks,
}

impl Report {
    /// The counts under the keys of `docs/spec/graph-semantics.md` § 2.8, as stored in
    /// the provenance; that of the words for no value only where there are some, and that of the
    /// cells without one for each value that the caller gave for none.
    #[must_use]
    pub fn counts(&self) -> Vec<(String, u64)> {
        let counts = [
            ("counts.rows", self.rows),
            ("dropped.rejected", self.rejected),
            ("dropped.self_loops", self.dropped_self_loops),
            ("dropped.duplicates", self.dropped_duplicates),
            ("counts.merged", self.merged),
            ("counts.edges", self.edges),
            ("counts.self_loops", self.self_loops),
            ("counts.repeated", self.repeated),
            ("counts.pairs", self.pairs),
            ("counts.nodes", self.nodes),
            ("counts.isolates", self.isolates),
            ("counts.comments", self.remarks.comments),
            ("counts.leading_zeros", self.remarks.leading_zeros),
            ("counts.not_utf8", self.remarks.not_utf8),
            ("counts.rounded_weights", self.remarks.rounded_weights),
            ("counts.truncated_times", self.remarks.truncated_times),
        ];
        let nodes = self.remarks.missing_as_nodes;
        let nodes = (nodes > 0).then_some(("counts.missing_as_nodes", nodes));
        let cells = (self.remarks.missing_cells.iter())
            .map(|(value, cells)| (format!("counts.missing_cells.{value}"), *cells));
        let rules = Some(("counts.rules", self.remarks.rules)).filter(|&(_, lines)| lines > 0);
        (counts.into_iter().chain(rules).chain(nodes))
            .map(|(key, count)| (key.to_owned(), count))
            .chain(cells)
            .collect()
    }
}

/// Why a build failed. Nothing it wrote is a graph: the sink holds no commit.
#[derive(Debug)]
#[non_exhaustive]
pub enum BuildError {
    /// The input could not be read, or has invalid rows.
    Text(TextError),
    /// The Parquet input could not be read, or has invalid rows.
    Parquet(ParquetError),
    /// Identifiers that do not fit the kind of their column, which makes their rows
    /// invalid (`docs/spec/graph-semantics.md` § 2.3).
    InvalidKeys(InvalidKeys),
    /// The identifier dictionary failed.
    Dictionary(DictionaryError),
    /// The budget cannot hold a step: refused before it allocates.
    Budget(InsufficientBudget),
    /// Memory that fits the budget could not be allocated, or cannot be addressed.
    Memory(MemoryError),
    /// A compressed input: read it through [`TextReader::decompress_into`] first.
    Compressed,
    /// The input changed while it was read.
    InputChanged,
    /// The graph exceeds a limit of the format.
    TooLarge(&'static str),
    /// A node has `items` items of its lists or more, and is held with at most `most`.
    LongList {
        /// Its items: one for each row of edges that it is an end of.
        items: u64,
        /// The most that one node may have.
        most: u64,
    },
    /// The scratch storage could not be made or written.
    Scratch(io::Error),
    /// The scratch storage could not be read back, or does not hold what was written.
    ScratchRead(io::Error),
    /// The output container failed.
    Container(ContainerError),
    /// The encoder refused its input (an internal error).
    Encode(EncodeError),
    /// A section read back is not valid ([`check`]).
    Format(FormatError),
    /// The graph is undirected: it has no in-adjacency.
    Undirected,
    /// A property column could not be written.
    Column(ColumnError),
    /// The graph identity or a column digest could not be computed from the sections
    /// written (`docs/spec/eg-container.md` § 6).
    Digest(DigestError),
    /// Two stored columns would have this name: a weight column named `edges`, `first`
    /// or `last` under `duplicates="sum"`, or one column read as the weight and the time
    /// (`docs/spec/eg-columns.md` § 6). Refused before any work.
    ColumnClash(String),
    /// These two columns give more than [`MAX_TYPES`] types of node.
    TooManyTypes([String; 2]),
    /// A column of the input has the name that a table gives to the types of a column of nodes
    /// ([`TYPE_COLUMNS`](super::TYPE_COLUMNS)), and the graph has types of node. Refused before
    /// any work.
    TypeColumn(String),
    /// The system refused the build's threads.
    Threads(ThreadsError),
    /// The caller asked to stop ([`Progress::stopped`]).
    Stopped,
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(e) => e.fmt(f),
            Self::Parquet(e) => e.fmt(f),
            Self::InvalidKeys(keys) => write!(
                f,
                "{} identifiers do not fit the kind of their column",
                keys.count
            ),
            Self::Dictionary(e) => e.fmt(f),
            Self::Budget(e) => e.fmt(f),
            Self::Memory(e) => e.fmt(f),
            Self::Compressed => f.write_str("a compressed input must be decompressed first"),
            Self::InputChanged => f.write_str("the input changed while it was read"),
            Self::TooLarge(what) => write!(f, "the graph is too large: {what}"),
            Self::LongList { items, most } => {
                write!(
                    f,
                    "a node has at least {items} rows of edges, of at most {most}"
                )
            }
            Self::Scratch(e) => write!(f, "temporary storage failed: {e}"),
            Self::ScratchRead(e) => write!(f, "temporary storage could not be read: {e}"),
            Self::Container(e) => e.fmt(f),
            Self::Encode(e) => e.fmt(f),
            Self::Format(e) => e.fmt(f),
            Self::Undirected => f.write_str("an undirected graph has no in-adjacency"),
            Self::Column(e) => e.fmt(f),
            Self::TooManyTypes([source, target]) => write!(
                f,
                "{source} and {target} give more than {MAX_TYPES} types of node, as identifiers do"
            ),
            Self::ColumnClash(name) => write!(f, "two stored columns would be named {name}"),
            Self::TypeColumn(name) => {
                write!(
                    f,
                    "{name} is the name of the column of the types of the nodes"
                )
            }
            Self::Threads(e) => e.fmt(f),
            Self::Stopped => f.write_str("stopped at the caller's request"),
            Self::Digest(e) => write!(f, "the graph identity cannot be computed: {e}"),
        }
    }
}

impl Error for BuildError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Text(e) => Some(e),
            Self::Parquet(e) => Some(e),
            Self::Dictionary(e) => Some(e),
            Self::Budget(e) => Some(e),
            Self::Memory(e) => Some(e),
            Self::Scratch(e) | Self::ScratchRead(e) => Some(e),
            Self::Container(e) => Some(e),
            Self::Encode(e) => Some(e),
            Self::Format(e) => Some(e),
            Self::Column(e) => Some(e),
            Self::Digest(e) => Some(e),
            Self::Threads(e) => Some(e),
            _ => None,
        }
    }
}

impl From<TextError> for BuildError {
    fn from(e: TextError) -> Self {
        match e {
            TextError::Budget(b) => Self::Budget(b),
            other => Self::Text(other),
        }
    }
}

impl From<ParquetError> for BuildError {
    fn from(e: ParquetError) -> Self {
        match e {
            ParquetError::Budget(b) => Self::Budget(b),
            other => Self::Parquet(other),
        }
    }
}

impl From<DictionaryError> for BuildError {
    fn from(e: DictionaryError) -> Self {
        match e {
            DictionaryError::Budget(b) => Self::Budget(b),
            // A build keeps its dictionary's sections in the scratch.
            DictionaryError::Read(e) | DictionaryError::ScratchRead(e) => Self::scratch_read(e),
            DictionaryError::Scratch(e) => e.into(),
            DictionaryError::Threads(e) => e.into(),
            DictionaryError::AllocationFailed { bytes } => {
                Self::Memory(MemoryError::AllocationFailed {
                    purpose: "the identifiers",
                    bytes,
                })
            }
            DictionaryError::Input(inner) => match inner.downcast::<Self>() {
                Ok(build) => *build,
                Err(other) => Self::Dictionary(DictionaryError::Input(other)),
            },
            other => Self::Dictionary(other),
        }
    }
}

impl From<BuildError> for DictionaryError {
    /// What ends a read of the input by the dictionary, which gives it back as it is.
    fn from(e: BuildError) -> Self {
        match e {
            BuildError::Budget(refused) => Self::Budget(refused),
            BuildError::Dictionary(e) => e,
            e => Self::Input(Box::new(e)),
        }
    }
}

impl From<MemoryError> for BuildError {
    fn from(e: MemoryError) -> Self {
        match e {
            MemoryError::Budget(b) => Self::Budget(b),
            other => Self::Memory(other),
        }
    }
}

impl From<InsufficientBudget> for BuildError {
    fn from(e: InsufficientBudget) -> Self {
        Self::Budget(e)
    }
}

impl From<ThreadsError> for BuildError {
    fn from(e: ThreadsError) -> Self {
        Self::Threads(e)
    }
}

impl From<io::Error> for BuildError {
    /// A failure of the scratch, which may be the budget's: scratch held in memory is
    /// reserved there as it is written.
    fn from(e: io::Error) -> Self {
        match e.downcast::<InsufficientBudget>() {
            Ok(refused) => Self::Budget(refused),
            Err(e) => Self::Scratch(e),
        }
    }
}

impl From<ContainerError> for BuildError {
    fn from(e: ContainerError) -> Self {
        match e {
            ContainerError::Memory(e) => e.into(),
            e => Self::Container(e),
        }
    }
}

impl From<EncodeError> for BuildError {
    fn from(e: EncodeError) -> Self {
        match e {
            EncodeError::OutOfMemory { bytes } => Self::Memory(MemoryError::AllocationFailed {
                purpose: "adjacency encoder",
                bytes,
            }),
            EncodeError::Budget(refused) => Self::Budget(refused),
            other => Self::Encode(other),
        }
    }
}

impl From<FormatError> for BuildError {
    fn from(e: FormatError) -> Self {
        Self::Format(e)
    }
}

impl From<ColumnError> for BuildError {
    fn from(e: ColumnError) -> Self {
        match e {
            ColumnError::Container(e) => e.into(),
            other => Self::Column(other),
        }
    }
}

impl BuildError {
    /// This error of the read of a block: [`InputChanged`](Self::InputChanged) where the source
    /// is another than when it was opened.
    pub(crate) fn of_block(self) -> Self {
        if let Self::Parquet(ParquetError::Changed) = self {
            return Self::InputChanged;
        }
        let (Self::Text(TextError::Read(read)) | Self::Parquet(ParquetError::Read(read))) = &self
        else {
            return self;
        };
        let shorter = match read {
            ReadError::OutOfBounds { .. } => true,
            ReadError::Backend(cause) => cause
                .downcast_ref::<io::Error>()
                .is_some_and(|io| io.kind() == io::ErrorKind::UnexpectedEof),
            _ => false,
        };
        if shorter { Self::InputChanged } else { self }
    }

    /// A read of the scratch that failed: spill files, and the dictionary's runs and
    /// sections. The kind of a system error is kept, so that callers can tell, say, a
    /// missing file.
    pub(crate) fn scratch_read(e: ReadError) -> Self {
        let kind = match &e {
            ReadError::Backend(cause) => cause
                .downcast_ref::<io::Error>()
                .map_or(io::ErrorKind::Other, io::Error::kind),
            ReadError::OutOfBounds { .. } => io::ErrorKind::UnexpectedEof,
            _ => io::ErrorKind::Other,
        };
        Self::ScratchRead(io::Error::new(kind, e))
    }

    /// Scratch bytes read back that are not what was written.
    pub(crate) fn scratch_damaged(what: &'static str) -> Self {
        Self::ScratchRead(io::Error::new(io::ErrorKind::InvalidData, what))
    }
}

impl From<DigestError> for BuildError {
    fn from(e: DigestError) -> Self {
        match e {
            DigestError::Container(e) => e.into(),
            DigestError::Budget(refused) => Self::Budget(refused),
            DigestError::TooLarge(bytes) => Self::Memory(MemoryError::AllocationFailed {
                purpose: "graph digest",
                bytes,
            }),
            other => Self::Digest(other),
        }
    }
}
