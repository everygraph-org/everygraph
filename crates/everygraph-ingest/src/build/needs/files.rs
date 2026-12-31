// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the files of a build take, its scratch and its graph file, before they are written
//! (`docs/ux-contract.md` P-5).

use everygraph_core::{Rounding, Sure, widen};
use everygraph_format::adjacency::{
    AdjacencyStats, events_section_bytes, index_bytes_bound, list_bytes_bound,
};

use super::super::BuildOptions;
use super::super::columns::{COLUMN_BUFFER, Layouts};
use super::super::layout::{Lengths, values};
use super::{Cut, Dictionary, MappedRows, Sample, Uncounted, cut_ahead};
use crate::ids::{KeyKind, Stored};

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
    /// No fewer: what was counted of them.
    pub least: Sure<Files>,
    /// About so many.
    pub likely: Files,
    /// No more. `None` where nothing bounds them: the input was not read.
    pub most: Option<Files>,
}

/// What is estimated of the files of a build before they are written: about their bytes, or the
/// most.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    Likely,
    Most,
}

/// What a graph file has beside its sections: its head and its tail, and the record of its input,
/// of 64 KiB at the most. The manifest of a job takes no more.
const RECORDS: u64 = 128 << 10;

/// The files of an adjacency.
#[derive(Debug)]
struct Lists {
    /// In scratch: its items, until the last of its lists is written.
    spilled: u64,
    /// In scratch: how often each entry is there, until its section is.
    counted: u64,
    /// In the graph: its lists, their index and how often each entry is there.
    lists: u64,
    /// The values of each of its columns in scratch, until they are copied to the graph, and the
    /// column there.
    columns: Vec<[u64; 2]>,
}

impl Lists {
    /// Of `items` items of `nodes` nodes, of which `spilled` bytes go to scratch, with every event
    /// where `events`, and with `columns` beside them. Every item is taken for an entry of its own.
    fn of(
        end: End,
        (nodes, items): (u64, u64),
        events: bool,
        columns: &Layouts,
        spilled: u64,
    ) -> Self {
        let index = index_bytes_bound(nodes, items);
        let lists = match end {
            End::Likely => index + likely_bytes(nodes, items),
            End::Most => {
                let events = events.then(|| events_section_bytes(items, items));
                let events = events.map_or(0, |bytes| bytes.unwrap_or(u64::MAX));
                (index + list_bytes_bound(items)).saturating_add(events)
            }
        };
        Self {
            spilled,
            // An entry of many events takes a byte for each at the most.
            counted: if events { items } else { 0 },
            lists,
            columns: (columns.values(items, items))
                // What frames each batch is less than a 1024th of it.
                .map(|(values, layout)| [values, values + values / 1024 + layout])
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
        let waiting: u64 = of.columns.iter().map(|&[values, _]| values).sum();
        let mut scratch = kept + waiting;
        written += of.lists;
        // The last list, then each column as it is copied.
        let first = scratch
            .saturating_add(of.counted)
            .saturating_add(of.spilled);
        files = files.at(first, written);
        for &[values, column] in &of.columns {
            written += column;
            files = files.at(scratch, written);
            scratch -= values;
        }
    }
    files.at(kept, written + rest)
}

impl Cut<'_> {
    /// How many adjacencies the build writes.
    fn written(&self) -> usize {
        if self.in_adjacency() { 2 } else { 1 }
    }

    /// The files of each adjacency that the build writes, at `end` of what is estimated.
    fn adjacencies(&self, end: End, spilled: [u64; 2]) -> Vec<Lists> {
        let counts = (self.nodes.into(), self.lengths.items());
        (spilled.into_iter().take(self.written()))
            .map(|spilled| Lists::of(end, counts, self.events, &self.columns, spilled))
            .collect()
    }

    /// The bytes that the items of each adjacency spill, at `end` of what is estimated, in a ledger
    /// of `ledger` bytes on `threads` threads, with `mapped` bytes of rows kept.
    fn spilled(&self, end: End, threads: usize, ledger: u64, mapped: u64) -> [u64; 2] {
        let next = self.in_adjacency().then(|| {
            let next = self.in_pass(threads, end == End::Most);
            next.holders(threads, ledger).1.spilled
        });
        let out = self.holders(threads, ledger, mapped).spilled;
        [out, next.unwrap_or(0)]
    }

    /// The fewest bytes that the files of the build have at once: those of `before`, then with
    /// `kept` bytes of its scratch to its end, and with the items of each adjacency `spilled`. The
    /// values of its items, its entries and its dictionary are there whatever the rows. What a
    /// buffer may hold, and what indexes and frames the rest, is not counted.
    fn surely(&self, before: Files, kept: u64, spilled: [u64; 2]) -> Files {
        let entries = self.least_entries();
        let lists = |spilled| Lists {
            spilled,
            counted: 0,
            // A byte each.
            lists: entries,
            columns: (self.columns.values(self.lengths.items(), entries))
                .map(|(values, _)| [values.saturating_sub(widen(COLUMN_BUFFER)), values])
                .collect(),
        };
        let adjacencies: Vec<_> = (spilled.into_iter().take(self.written()))
            .map(lists)
            .collect();
        at_once(before, kept, &adjacencies, self.held.sections)
    }

    /// The fewest entries that the items make: one at the least in the list of each node that has
    /// an item.
    fn least_entries(&self) -> u64 {
        match self.lengths {
            _ if self.directed => self.least_pairs().0,
            Lengths::Counted(counts) => widen(values(counts).filter(|&items| items > 0).count()),
            Lengths::Known(bounds) => u64::from(self.nodes).saturating_sub(bounds.empty),
            Lengths::Least(_) => 0,
        }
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
            let adjacencies = self.adjacencies(end, spilled);
            at_once(Files::default(), kept, &adjacencies, rest)
        };
        // The cut of the items is made, but for the head of each chunk; of those of the next
        // adjacency it is known only what the ledger does not hold.
        let out = self.holders(threads, ledger, mapped);
        let next = match self.in_lengths {
            Some(lengths) => lengths.items(),
            None => self.least_entries(),
        };
        let next = next.saturating_mul(self.in_costs().item);
        let spilled = [out.spilled - out.chunks, next.saturating_sub(ledger)];
        Room {
            least: Sure::counted(self.surely(Files::default(), 0, spilled)),
            likely: files(End::Likely),
            most: Some(files(End::Most)),
        }
    }
}

/// What a graph file has after its lists, with a dictionary of `dictionary` bytes.
fn rest(end: End, nodes: u64, dictionary: u64) -> u64 {
    let nodes = u32::try_from(nodes).unwrap_or(u32::MAX);
    let stats = widen(AdjacencyStats::section_bytes(nodes));
    let records = if end == End::Most { RECORDS } else { 0 };
    dictionary + stats + records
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
        let cut = cut_ahead(
            sample,
            options,
            (ledger, rounding),
            (&dictionary, Uncounted::AsSampled),
        );
        let stored = match end {
            End::Likely => {
                let blocks = cut.shape.sets(threads).saturating_mul(cut.shape.set(0));
                sample.stored_likely(options, ledger, blocks)
            }
            End::Most => dictionary.stored,
        };
        let spilled = match end {
            End::Likely => {
                // What the memory of the items holds of them, it does not spill.
                let items = cut.lengths.items();
                [cut.sizes.costs, cut.in_costs()]
                    .map(|costs| items.saturating_mul(costs.item).saturating_sub(resident))
            }
            End::Most => {
                let mapped = cut.mapped(threads, ledger, MappedRows::Keep);
                cut.spilled(end, threads, ledger, mapped)
            }
        };
        let records = if end == End::Most { RECORDS } else { 0 };
        let copy = sample.reader.copy + sample.own_files() + records;
        let before = Files::of(copy + stored.building, 0);
        let rest = rest(end, cut.nodes.into(), stored.built);
        let adjacencies = cut.adjacencies(end, spilled);
        at_once(before, copy + stored.built, &adjacencies, rest)
    };
    Room {
        least: Sure::counted(surely(sample, options, (ledger, rounding))),
        likely: files(End::Likely),
        most: sample.guess.is_none().then(|| files(End::Most)),
    }
}

/// The fewest bytes that the files of the same build have: those of what was read of its input, and
/// its plain copy once that is written.
fn surely(sample: &Sample, options: &BuildOptions, ledger: (u64, Rounding)) -> Files {
    let copy = sample.reader.copy;
    // Which rows leave out a kind of identifiers that is given, the sample does not know.
    if options.ids.kind.is_some_and(|kind| kind != KeyKind::Bytes) {
        return Files::of(copy, 0);
    }
    let seen = &sample.seen();
    let built = seen.sets.iter().map(|set| set.sections).sum();
    let stored = Stored {
        // They are there twice while they are copied.
        building: 2 * built,
        built,
    };
    let dictionary = Dictionary {
        nodes: seen.nodes(),
        stored,
        ..Dictionary::default()
    };
    let cut = cut_ahead(seen, options, ledger, (&dictionary, Uncounted::AsSampled));
    cut.surely(Files::of(copy + stored.building, 0), copy + built, [0; 2])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::Duplicates;

    /// The most that the lists of repeated pairs take holds what the format writes for them,
    /// however many events each entry has: their index, the longest lists of so many entries, and
    /// the section of their events, of 1 to all of the items. The source of truth is the size that
    /// the format gives of each. It fails without the bytes of the events. No graph that a test
    /// builds shows it: below 2^24 nodes an entry takes 3 bytes of the 4 that are counted for it,
    /// and what is left holds the events.
    #[test]
    fn the_most_of_repeated_pairs_holds_the_section_of_their_events() {
        let nodes = 1 << 25;
        let items = 1_u64 << 26;
        let none = Layouts::of_names((None, None), Duplicates::Events, items);
        let of = |events| Lists::of(End::Most, (nodes, items), events, &none, 0).lists;
        for entries in [1, items / 2, items - items / 1024, items - 1] {
            let section = events_section_bytes(entries, items).unwrap();
            let written = index_bytes_bound(nodes, entries) + list_bytes_bound(entries) + section;
            assert!(written <= of(true), "{entries}: {written} of {}", of(true));
        }
        let all = index_bytes_bound(nodes, items) + list_bytes_bound(items);
        assert_eq!(of(false), all, "no pair is written with its events");
    }
}
