// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How many rows of the input each pair of an adjacency has: what the graph identity and
//! `verify` read beside the lists (`docs/spec/eg-container.md` § 6).

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};

use everygraph_core::le::{array, u64_at};
use everygraph_core::{ByteSource, par, widen};

use super::{GROUP, HASH_BUFFER, Stop};
use crate::adjacency::AdjacencyEvents;
use crate::columns::{BATCH, ColumnError, ColumnType, HEADER, Header, SectionNames};
use crate::container::layout::small;
use crate::container::{Entry, Kind};

/// The most tasks that look for a pair with more than one row.
const TASKS: u64 = 256;

/// Whether the graph whose record has these `parameters` counts the rows of a pair in the
/// column `edges` instead of keeping them as events. Only this parameter says so: a
/// column of that name in any other graph is the user's.
pub(crate) fn is_summed(parameters: &BTreeMap<String, String>) -> bool {
    parameters.get("duplicates").map(String::as_str) == Some("sum")
}

/// The names of the column `edges` of the adjacency `base` of a summed graph.
fn edges(base: &str) -> SectionNames {
    SectionNames::new(&format!("{base}.pair"), "edges")
}

/// The section that says how many rows each pair of the adjacency `base` has: its column
/// `edges` in a summed graph, its `.events` section in any other.
pub(crate) fn counts_section(base: &str, summed: bool) -> String {
    if summed {
        edges(base).column
    } else {
        format!("{base}.events")
    }
}

/// The multiplicity of every entry of an adjacency.
pub(crate) enum Counts<'a, S> {
    /// 1 for every entry.
    One,
    /// The events of each entry.
    Events(&'a AdjacencyEvents<'a>),
    /// The column `edges` of a summed graph.
    Edges(EdgeCounts<'a, S>),
}

impl<'a, S: ByteSource + Sync> Counts<'a, S> {
    /// The counts of the adjacency `base` of a summed graph, which has `entries` entries;
    /// `get` finds the sections of `source`. The column is read until a pair with more
    /// than one row is found: when none is, the counts are [`One`](Self::One), as those of
    /// the same rows kept as events. The caller has compared the data part with the index,
    /// so that `entries` is at most its bytes: the batches of a crafted layout may all
    /// start at one place, and the column does not bound what is read.
    pub(crate) fn summed(
        source: &'a S,
        get: impl Fn(&str) -> Option<&'a Entry>,
        base: &str,
        entries: u64,
    ) -> Result<Self, ColumnError> {
        let edges = EdgeCounts::open(source, get, base, entries)?;
        Ok(if edges.are_all_one()? {
            Self::One
        } else {
            Self::Edges(edges)
        })
    }

    /// Whether some pair has another count than 1, so that the counts enter the identity.
    pub(crate) fn are_hashed(&self) -> bool {
        // A parsed `.events` section has more events than entries.
        !matches!(self, Self::One)
    }

    /// The multiplicities from entry `entry` on, one a call. An error names `node`, whose
    /// list starts there, or the node that the call is made for.
    pub(crate) fn from(
        &self,
        node: u32,
        entry: u64,
    ) -> Result<impl FnMut(u32) -> Result<u64, Stop> + '_, Stop> {
        let mut events = match self {
            Self::Events(events) => Some(
                events
                    .multiplicities_from(entry)
                    .map_err(|_| Stop::BadCounts(node, "its events do not read"))?,
            ),
            _ => None,
        };
        let mut edges = match self {
            Self::Edges(edges) => Some(edges.from(entry)),
            _ => None,
        };
        Ok(move |node| match (&mut events, &mut edges) {
            (Some(events), _) => events
                .next()
                .ok_or(Stop::BadCounts(node, "its events end early")),
            (None, Some(edges)) => edges.next().map_err(|e| match e {
                ColumnError::Read(e) => Stop::Read(e),
                ColumnError::Invalid(what) => Stop::BadCounts(node, what),
                _ => Stop::BadCounts(node, "the counts of its pairs do not read"),
            }),
            (None, None) => Ok(1),
        })
    }
}

/// The column `edges`, read in entry order through a buffer on the stack: it holds
/// nothing, so no plan and no reservation counts it. It reads the positions of the values
/// from the layout section as it needs them; `verify` checks the rest of the layout with
/// the other columns.
pub(crate) struct EdgeCounts<'a, S> {
    source: &'a S,
    column: &'a Entry,
    layout: &'a Entry,
    header: Header,
}

impl<'a, S: ByteSource + Sync> EdgeCounts<'a, S> {
    fn open(
        source: &'a S,
        get: impl Fn(&str) -> Option<&'a Entry>,
        base: &str,
        entries: u64,
    ) -> Result<Self, ColumnError> {
        let names = edges(base);
        let section = |name: &str, kind| get(name).filter(|e| e.kind == kind);
        let (Some(column), Some(layout)) = (
            section(&names.column, Kind::COLUMN),
            section(&names.layout, Kind::COLUMN_LAYOUT),
        ) else {
            return Err(ColumnError::Invalid(
                "the graph sums its duplicates, and the column edges of its pairs is missing",
            ));
        };
        let mut head = [0; HEADER];
        let head = &mut head[..HEADER.min(small(layout.len))];
        source.read_at(layout.offset, head)?;
        let header = Header::parse(head, layout.len)?;
        if header.ty != ColumnType::UInt64 || header.nullable || header.rows != entries {
            return Err(ColumnError::Invalid(
                "the column edges of a graph that sums its duplicates is not one uint64 \
                 for each pair, without nulls",
            ));
        }
        let edges = Self {
            source,
            column,
            layout,
            header,
        };
        (0..edges.header.batches).try_for_each(|b| edges.values(b).map(|_| ()))?;
        Ok(edges)
    }

    /// Where the values of batch `batch` start in the source; they end in the column.
    fn values(&self, batch: u64) -> Result<u64, ColumnError> {
        let mut record = [0; BATCH];
        let at = widen(self.header.batches_at) + batch * widen(BATCH);
        self.source.read_at(self.layout.offset + at, &mut record)?;
        let start = u64_at(&record, 24);
        let rows = (self.header.rows - batch * self.header.batch_rows).min(self.header.batch_rows);
        match start.checked_add(8 * rows) {
            Some(end) if end <= self.column.len => Ok(self.column.offset + start),
            _ => Err(ColumnError::Invalid(
                "the values of a batch pass the column",
            )),
        }
    }

    /// The counts from entry `entry` on.
    fn from(&self, entry: u64) -> EdgeCursor<'_, S> {
        EdgeCursor {
            edges: self,
            row: entry,
            buf: [0; HASH_BUFFER],
            at: 0,
            end: 0,
        }
    }

    /// Whether every pair has one row, read in parallel up to one that has not.
    fn are_all_one(&self) -> Result<bool, ColumnError> {
        let repeated = AtomicBool::new(false);
        let runs = self.header.rows.div_ceil(GROUP.into());
        // As many tasks for a graph of any size, so that their outcomes take no memory that
        // grows with it.
        let grain = NonZeroUsize::new(small(runs.div_ceil(TASKS))).unwrap_or(NonZeroUsize::MIN);
        let read = par::map_ranges(small(runs), grain, |runs| {
            for run in runs {
                if repeated.load(Ordering::Relaxed) {
                    break;
                }
                let first = widen(run) * u64::from(GROUP);
                let mut counts = self.from(first);
                for _ in first..self.header.rows.min(first + u64::from(GROUP)) {
                    if counts.next()? > 1 {
                        repeated.store(true, Ordering::Relaxed);
                    }
                }
            }
            Ok(())
        });
        // A run that does not read is met again by the scan, unless every run was read.
        if repeated.into_inner() {
            return Ok(false);
        }
        read.into_iter().collect::<Result<(), ColumnError>>()?;
        Ok(true)
    }
}

/// The counts of [`EdgeCounts`] in entry order.
struct EdgeCursor<'a, S> {
    edges: &'a EdgeCounts<'a, S>,
    /// The next entry to read into the buffer.
    row: u64,
    buf: [u8; HASH_BUFFER],
    at: usize,
    end: usize,
}

impl<S: ByteSource + Sync> EdgeCursor<'_, S> {
    fn next(&mut self) -> Result<u64, ColumnError> {
        if self.at == self.end {
            self.fill()?;
        }
        let count = u64::from_le_bytes(array(&self.buf, self.at));
        self.at += 8;
        if count == 0 {
            return Err(ColumnError::Invalid("a pair of 0 edges"));
        }
        Ok(count)
    }

    #[cold]
    fn fill(&mut self) -> Result<(), ColumnError> {
        let header = &self.edges.header;
        if self.row >= header.rows {
            return Err(ColumnError::Invalid("the column edges ends early"));
        }
        let (batch, first) = (self.row / header.batch_rows, self.row % header.batch_rows);
        let rows = (header.rows - self.row)
            .min(header.batch_rows - first)
            .min(widen(HASH_BUFFER / 8));
        let bytes = &mut self.buf[..small(8 * rows)];
        let at = self.edges.values(batch)? + 8 * first;
        self.edges.source.read_at(at, bytes)?;
        (self.row, self.at, self.end) = (self.row + rows, 0, bytes.len());
        Ok(())
    }
}
