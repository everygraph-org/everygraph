// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the files of a build take, its scratch and its graph file, before they are written
//! (`docs/ux-contract.md` P-5).

use everygraph_core::{Rounding, widen};
use everygraph_format::adjacency::{
    AdjacencyStats, events_section_bytes, index_bytes_bound, list_bytes_bound,
};

use super::super::BuildOptions;
use super::super::columns::Layouts;
use super::{Cut, Dictionary, MappedRows, Sample, cut_ahead};

/// The most bytes that the files of a build have at once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Files {
    /// Its scratch.
    pub scratch: u64,
    /// Its graph file.
    pub output: u64,
    /// The two together: the scratch is given back while the graph grows, so this is less than
    /// their sum.
    pub both: u64,
}

impl Files {
    /// Of these many bytes, all there at once.
    #[must_use]
    pub fn of(scratch: u64, output: u64) -> Self {
        Self::default().at(scratch, output)
    }

    /// What these still take where `left` are there, which they take the place of.
    #[must_use]
    pub fn beside(self, left: Self) -> Self {
        Self {
            scratch: self.scratch.saturating_sub(left.scratch),
            output: self.output.saturating_sub(left.output),
            both: self.both.saturating_sub(left.both),
        }
    }

    /// The most of these and of `scratch` and `output` bytes, there at another moment.
    #[must_use]
    pub fn at(self, scratch: u64, output: u64) -> Self {
        Self {
            scratch: self.scratch.max(scratch),
            output: self.output.max(output),
            both: self.both.max(scratch.saturating_add(output)),
        }
    }
}

/// What the files of a build take, as far as it is known before they are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Room {
    /// No fewer.
    pub least: Files,
    /// About so many.
    pub likely: Files,
    /// No more. `None` where nothing bounds them: the input was not read.
    pub most: Option<Files>,
}

/// An end of what is known of a build before its files are written, or what is likely.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    Least,
    Likely,
    Most,
}

/// What a graph file has beside its sections: its head and its tail, and the record of its input,
/// of 64 KiB at the most. The manifest of a job takes no more.
const RECORDS: u64 = 128 << 10;

/// The files of an adjacency.
struct Lists {
    /// In scratch: its items, until the last of its lists is written.
    spilled: u64,
    /// In scratch: the values of its columns, and how often each entry is there, until they are
    /// copied to the graph.
    stored: u64,
    /// In the graph: its lists, their index and how often each entry is there.
    lists: u64,
    /// In the graph: each of its columns.
    columns: Vec<u64>,
}

impl Lists {
    /// Of `items` items of `nodes` nodes, of which `spilled` bytes go to scratch, that make
    /// `pairs` entries, `events` of them kept each, with `columns` beside them.
    fn of(
        end: End,
        (nodes, items, pairs): (u64, u64, u64),
        events: bool,
        columns: &Layouts,
        spilled: u64,
    ) -> Self {
        // Every item is an entry of its own, but at the least.
        let index = index_bytes_bound(nodes, pairs);
        let lists = match end {
            End::Least => pairs,
            End::Likely => index + likely_bytes(nodes, pairs),
            End::Most => {
                let events = events.then(|| events_section_bytes(items, items));
                let events = events.map_or(0, |bytes| bytes.unwrap_or(u64::MAX));
                (index + list_bytes_bound(pairs)).saturating_add(events)
            }
        };
        let values: Vec<_> = columns.values(items, pairs).collect();
        let counted = if events && end != End::Least {
            items
        } else {
            0
        };
        Self {
            spilled,
            stored: values.iter().map(|&(values, _)| values).sum::<u64>() + counted,
            lists,
            columns: (values.iter())
                .map(|&(values, layout)| match end {
                    End::Least => values,
                    // What frames each batch is less than a 1024th of it.
                    End::Likely | End::Most => values + values / 1024 + layout,
                })
                .collect(),
        }
    }
}

/// About the bytes of the lists of `entries` entries of `nodes` nodes, were each entry as likely
/// as another: the gap between two of a list is then as long as an exponential law says.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "an estimate"
)]
fn likely_bytes(nodes: u64, entries: u64) -> u64 {
    let (nodes, entries) = (nodes as f64, entries as f64);
    let gap = (nodes * nodes / entries.max(1.0)).max(1.0);
    let longer = |bits: u32| everygraph_core::math::exp(-f64::from(1_u32 << bits) / gap);
    // The control bytes, a byte, and one more for each limit that a gap passes.
    let entry = 5.0 / 17.0 + 1.0 + longer(8) + longer(16) + longer(24);
    (entries * entry) as u64
}

/// The most that the files of a build have at once, whose scratch has `kept` bytes from the first
/// of its `adjacencies` to its end, and which writes `rest` bytes to its graph after them.
fn at_once(before: Files, kept: u64, adjacencies: &[Lists], rest: u64) -> Files {
    let (mut files, mut written) = (before, 0);
    for of in adjacencies {
        let largest = of.columns.iter().copied().max().unwrap_or(0);
        let [stored, column] = [of.stored, of.stored.min(largest)].map(|bytes| kept + bytes);
        let lists = written + of.lists;
        written = lists + of.columns.iter().sum::<u64>();
        // The last list, then the first column that is copied, and the last.
        files = (files.at(stored.saturating_add(of.spilled), lists))
            .at(stored, lists + largest)
            .at(column, written);
    }
    files.at(kept, written + rest)
}

impl Cut<'_> {
    /// The items that the build sorts, for each of its adjacencies: at `end` of what is known.
    fn adjacencies(&self, end: End, spilled: [u64; 2]) -> Vec<Lists> {
        let items = self.lengths.items();
        let pairs = match end {
            End::Least => self.least_pairs().0,
            End::Likely | End::Most => items,
        };
        let nodes = u64::from(self.nodes);
        let written = if self.in_adjacency() { 2 } else { 1 };
        let counts = (nodes, items, pairs);
        (spilled.iter().take(written))
            .map(|&spilled| Lists::of(end, counts, self.events, &self.columns, spilled))
            .collect()
    }

    /// The bytes that the items of each adjacency spill, at `end` of what is known, in a ledger of
    /// `ledger` bytes on `threads` threads, with `mapped` bytes of rows kept.
    fn spilled(&self, end: End, threads: usize, ledger: u64, mapped: u64) -> [u64; 2] {
        let of = |holders: super::Holders| match end {
            End::Least => holders.spilled - holders.chunks,
            End::Likely | End::Most => holders.spilled,
        };
        let out = of(self.holders(threads, ledger, mapped));
        let next = self.in_adjacency().then(|| {
            let next = self.in_pass(threads, end == End::Most);
            of(next.holders(threads, ledger).1)
        });
        [out, next.unwrap_or(0)]
    }

    /// What the files of the build take from here on, beside what its scratch has: its dictionary
    /// and the plain copy of a compressed input. On `threads` threads within a ledger of `ledger`
    /// bytes, with what it does with the mapped rows (`rows`).
    #[must_use]
    pub fn files(&self, threads: usize, ledger: u64, rows: MappedRows) -> Room {
        let mapped = self.mapped(threads, ledger, rows);
        let files = |end| {
            let spilled = self.spilled(end, threads, ledger, mapped);
            let rest = rest(end, self.nodes.into(), self.held.sections);
            // The manifest of the job is written again.
            let kept = if end == End::Most { RECORDS } else { 0 };
            at_once(
                Files::default(),
                kept,
                &self.adjacencies(end, spilled),
                rest,
            )
        };
        Room {
            least: files(End::Least),
            likely: files(End::Likely),
            most: Some(files(End::Most)),
        }
    }
}

/// What a graph file has after its lists, with a dictionary of `dictionary` bytes.
fn rest(end: End, nodes: u64, dictionary: u64) -> u64 {
    let nodes = u32::try_from(nodes).unwrap_or(u32::MAX);
    let stats = widen(AdjacencyStats::section_bytes(nodes));
    dictionary
        + match end {
            End::Least => 0,
            End::Likely => stats,
            End::Most => stats + RECORDS,
        }
}

/// What the files of a build of `sample` with `options` take, before its input is read: in a
/// ledger of `ledger` bytes, of which `resident` are for its items.
#[must_use]
pub fn files(
    sample: &Sample,
    options: &BuildOptions,
    (ledger, rounding): (u64, Rounding),
    resident: u64,
) -> Room {
    let threads = options.threads.get();
    let files = |end| {
        let sample = &sample.at(end);
        let dictionary = Dictionary::of(sample, options, (ledger, rounding), &[]);
        let stored = match end {
            End::Least => sample.stored_least(),
            End::Likely => sample.stored_likely(options, ledger),
            End::Most => dictionary.stored,
        };
        let cut = cut_ahead(sample, options, (ledger, rounding), &dictionary);
        // What a memory of so many bytes holds of the items, it does not spill.
        let beyond = |memory: u64| {
            let items = cut.lengths.items();
            let mut costs = [cut.sizes.costs, cut.in_costs()].map(|costs| costs.item);
            costs
                .each_mut()
                .map(|cost| items.saturating_mul(*cost).saturating_sub(memory))
        };
        let spilled = match end {
            End::Least => beyond(ledger),
            End::Likely => beyond(resident),
            End::Most => {
                let mapped = cut.mapped(threads, ledger, MappedRows::Keep);
                cut.spilled(end, threads, ledger, mapped)
            }
        };
        let own = match end {
            End::Least => 0,
            End::Likely => sample.own_files(),
            End::Most => sample.own_files() + RECORDS,
        };
        let copy = sample.reader.copy + own;
        let before = Files::of(copy + stored.building, 0);
        let rest = rest(end, cut.nodes.into(), stored.built);
        at_once(
            before,
            copy + stored.built,
            &cut.adjacencies(end, spilled),
            rest,
        )
    };
    Room {
        least: files(End::Least),
        likely: files(End::Likely),
        most: sample.guess.is_none().then(|| files(End::Most)),
    }
}
