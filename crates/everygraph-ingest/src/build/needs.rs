// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a build holds, stage by stage, from a sample of its input, by the rules the build
//! itself applies: the holders the planner plans a build with
//! (`everygraph_engine::planner::build`, `docs/ux-contract.md` § 3.6, `holders`).

use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::num::NonZeroUsize;

use everygraph_core::{
    ByteSource, InsufficientBudget, Memory, MemoryKind, Rounding, math, page_tables, usize_of,
    widen,
};

use super::columns::{FromRow, Layouts, Tagged};
use super::fill::SPILL_BUFFER;
use super::layout::{
    Bounds, Costs, CutMemory, FILLING_ARRAYS, Holders, Lengths, Sizing, Uncut, index_bytes,
    index_room, values,
};
use super::lists::{batch_bytes, list_buffers, stats_bytes, tuned};
use super::rows::{Ends, ItemCounts, cache_bytes_per_row, kept_bytes};
use super::transpose::{InSizes, OutPass, Transposition, counting_in_lists};
use super::types::{Found, Sets};
use super::{
    BuildError, BuildOptions, Duplicates, Progress, Resources, SLACK_SHIFT, SelfLoops, TUNING,
    Tuning, copy_bytes,
};
use crate::ids::{
    Collected, DENSE_BITS_PER_KEY, Detector, IdColumnType, Key, KeyKind, KeyLengths, Keys,
    LONGEST_ADDRESS, MAX_KEY_BYTES, SAMPLE_SIZE, Sampled as SampledKeys, Set, SetBytes, Stored,
    Working, bitmap_limit, bitmap_tried, dense_enough, hashed_in, hashed_least, held_by,
    resident_least, sections_least, working_for,
};
use crate::table::{BlockSizes, Column, EdgeTable, Edges, SAMPLED_ROWS, Say};
use crate::text::{IdType, ReaderBytes, SAMPLED, SCRATCH_IN_MEMORY, sampled_blocks};

mod files;

pub use files::{Files, Room, files};

/// The input as sampled before the build.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Sample {
    /// Rows of the input (an estimate unless the sample was the whole input).
    pub rows: u64,
    /// Rows of its table of nodes, each an identifier.
    pub node_rows: u64,
    /// Blocks of the input.
    pub blocks: u64,
    /// Whether the rows sampled are the whole input.
    whole: bool,
    /// The least and the most rows of the input, as far as is known.
    pub between: [u64; 2],
    /// The types of the identifiers of the two ends where nothing else was read of the input, and
    /// its counts are a guess.
    guess: Option<[IdType; 2]>,
    /// What reading a block holds.
    pub block: BlockSizes,
    /// The bytes of the names of the weight and the time column that are read.
    pub(crate) names: (Option<usize>, Option<usize>),
    /// The rows from an identifier to itself, when the sample is the whole input; else 0.
    pub(crate) loops: u64,
    /// The rows read for [`distinct`](SampledIds::distinct) identifiers, of those that the build
    /// takes: the input has them, whatever the others are.
    seen: Seen,
    /// The rows of the identifiers most often seen in every part of the input sampled.
    pub(crate) hubs: Hubs,
    /// Of a compressed input that is not decompressed yet, about the bytes of its plain copy.
    pub(crate) copy: u64,
    /// The identifiers of each set of the dictionary: one without types of node.
    pub sets: Vec<SampledIds>,
    /// Whether the sets are those of types of node.
    pub(crate) has_types: bool,
    /// What the reader holds beside the build: the names of the input's header, and the
    /// plain copy of a compressed one where that is held in memory.
    pub(crate) reader: ReaderBytes,
    /// What was held before the build, which its budget holds too: what opened the input, or
    /// what writes the plain copy of a compressed one, or the sample's own buffers
    /// ([`within`](Self::within)) where these take more.
    pub(crate) before: BuildNeed,
}

/// Rows of the input that were read for a sample.
#[derive(Clone, Copy, Debug, Default)]
struct Seen {
    rows: u64,
    /// Of them, those from an identifier to itself.
    loops: u64,
}

/// The identifiers of a set of the dictionary, as sampled before the build.
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub struct SampledIds {
    /// The ends of the rows sampled that are in this set, and these rows: so the whole input has
    /// them, as far as is known.
    pub(crate) of_rows: (u64, u64),
    /// Distinct identifiers in the rows sampled: no more than the input's.
    pub distinct: u64,
    /// The fewest bytes that these take in the sections of the set ([`sections_least`]).
    sections: u64,
    /// The input's distinct identifiers: [`distinct`](Self::distinct) when the rows
    /// sampled are the whole input, else the upper end of an estimate from how often they
    /// are seen in them (Chao's estimate of the identifiers they are drawn from).
    pub nodes: u64,
    /// The largest identifier sampled, when every one is an integer that the build's
    /// bitmap of integer identifiers holds: from 0, below 2^32 and below 64 per
    /// identifier the input's text can hold.
    pub largest: Option<u64>,
    /// About how many distinct identifiers the input has, for what its plan says
    /// ([`Sample::likely`]).
    about: u64,
    /// About the largest of them, where it has [`largest`](Self::largest).
    reach: Option<u64>,
    /// Bytes the build's set of integer identifiers holds with the ones sampled that it
    /// can hold, which it reads until one it cannot hold ends it. None for text
    /// identifiers.
    pub(crate) bitmap: SetBytes,
    /// The lengths of the input's distinct identifiers, normalized (integers 8 bytes), as
    /// those of the rows sampled give them for [`nodes`](Self::nodes).
    pub(crate) lengths: KeyLengths,
}

impl Sample {
    /// A sample of `rows` rows in `blocks` blocks of `table`.
    #[must_use]
    pub fn new<E: EdgeTable>(table: &E, rows: u64, blocks: u64) -> Self {
        let columns = table.columns();
        let name = |column: Option<Column>| column.map(|column| column.name.len());
        let reader = table.holds();
        let (opening, bytes) = table.opening();
        Self {
            rows,
            node_rows: 0,
            blocks,
            whole: false,
            between: [0, u64::MAX],
            guess: Some(columns.ids),
            block: table.block_sizes(),
            names: (name(columns.weight), name(columns.time)),
            loops: 0,
            seen: Seen::default(),
            hubs: Hubs::default(),
            copy: 0,
            sets: match columns.node_types {
                Some(_) => vec![SampledIds::of_each_row(1); 2],
                None => vec![SampledIds::of_each_row(2)],
            },
            has_types: columns.node_types.is_some() || columns.types.is_some(),
            reader,
            before: BuildNeed::exact(opening, bytes.saturating_add(reader.header)),
        }
    }

    /// Distinct identifiers in the rows sampled: no more than the input's nodes.
    #[must_use]
    pub fn distinct(&self) -> u64 {
        self.sets.iter().map(|set| set.distinct).sum()
    }

    /// The input's nodes, as [`SampledIds::nodes`] of each set.
    #[must_use]
    pub fn nodes(&self) -> u64 {
        self.sets.iter().map(|set| set.nodes).sum()
    }

    /// The same sample, for a build whose scratch is on a file system held in memory: its
    /// plan counts what that holds (`docs/ux-contract.md` P-18). Before a compressed input
    /// has its plain copy, it counts the sample of any text: where the budget does not hold
    /// the copy, that is taken from the parts of the text it reads, held beside it.
    #[must_use]
    pub fn scratch_in_memory(mut self) -> Self {
        self.reader.in_memory = true;
        if self.guess.is_some() {
            let block = self.block;
            let parts = 2 * block.pages;
            // An identifier of 8 bytes for each two bytes of a block.
            let sample = block.memory + block.problems + 4 * block.pages;
            let copying = self.before.least.max(self.reader.header + sample);
            self.before = BuildNeed::exact(self.before.name, copying + parts);
        }
        self
    }

    /// The same sample, of a compressed input whose plain text has about `copy` bytes.
    #[must_use]
    pub fn compressed(self, copy: u64) -> Self {
        Self { copy, ..self }
    }

    /// The same input as it likely is, for what its plan says: nothing is admitted or refused with
    /// it. An input that was not read has an identifier for every four rows (13 graphs of
    /// `datasets/README.md` have 2 to 38 rows for each), integers from 0, or text of 16 bytes.
    #[must_use]
    pub fn likely(mut self) -> Self {
        let Some(ids) = self.guess.take() else {
            for set in &mut self.sets {
                set.nodes = set.about;
                set.lengths = set.lengths.scaled(set.nodes);
                set.largest = set.largest.and(set.reach);
            }
            return self;
        };
        self.reader.copy = self.reader.copy.max(self.copy);
        let nodes = self.rows.div_ceil(4).min(1 << 32);
        let of_each = nodes.div_ceil(widen(self.sets.len()));
        for (set, ids) in self.sets.iter_mut().zip(ids) {
            set.nodes = of_each;
            if ids.column() == IdColumnType::Utf8 {
                set.lengths = KeyLengths::uniform(of_each, 16);
            } else {
                set.lengths = KeyLengths::uniform(of_each, 8);
                set.largest = of_each.checked_sub(1);
                set.bitmap = SetBytes::of_all(of_each);
            }
        }
        self
    }

    /// The bytes of the digests that a job keeps beside the dictionary: one for each block.
    fn own_files(&self) -> u64 {
        self.blocks.saturating_mul(8)
    }

    /// What was read of the input, as an input of its own.
    fn seen(&self) -> Self {
        let Seen { rows, loops } = self.seen;
        let mut seen = Self {
            rows,
            loops,
            node_rows: 0,
            guess: None,
            ..self.clone()
        };
        for set in &mut seen.sets {
            set.nodes = set.distinct;
        }
        seen
    }

    /// The same input at `end` of what this sample shows of it. Integers that the sample shows
    /// dense stay in a bitmap at the most, which has as many bits for each as one may.
    fn at(&self, end: files::End) -> Self {
        let mut sample = self.clone();
        if end == files::End::Likely {
            return sample.likely();
        }
        sample.rows = self.between[1];
        for set in &mut sample.sets {
            let ends = in_rows(set.of_rows, sample.rows).saturating_add(self.node_rows);
            let nodes = ends.min(1 << 32);
            let dense = |&largest: &u64| dense_enough(set.nodes, u32::try_from(largest).ok());
            if set.largest.filter(dense).is_some() {
                let largest = nodes.saturating_mul(DENSE_BITS_PER_KEY).min(1 << 32);
                set.largest = largest.checked_sub(1);
            }
            set.nodes = nodes;
            set.lengths = set.lengths.scaled(nodes);
        }
        sample
    }

    /// About what the files of its dictionary take, made with `options` within `ledger` bytes, of
    /// which `blocks` are for those that are read.
    fn stored_likely(&self, options: &BuildOptions, ledger: u64, blocks: u64) -> Stored {
        // One for each block at the most.
        let workers = widen(options.threads.get()).min(self.blocks);
        let sets = self.sets.iter();
        sets.fold(Stored::default(), |all, set| {
            let read = in_rows(set.of_rows, self.rows).saturating_add(self.node_rows);
            let sampled = (set.distinct, set.of_rows.0);
            all.then(Stored::likely(
                &set.lengths(options),
                set.largest,
                (read, sampled),
                (workers, [ledger, blocks]),
            ))
        })
    }

    /// Whether the build's scratch is [held in memory](Self::scratch_in_memory).
    #[must_use]
    pub fn holds_scratch(&self) -> bool {
        self.reader.in_memory
    }

    /// What a build of `table`, whose headers declare `rows` rows of edges, is planned on without
    /// a read of any: the identifiers `named` in the part of the table that names the most, for
    /// each end their number and their bytes, are taken for all of them, and those of all the types
    /// that its rows give for those of one. It may have more: then the build finds at its first
    /// checkpoint what it needs (`docs/ux-contract.md` P-22).
    #[must_use]
    pub(crate) fn declared<E: EdgeTable>(table: &E, rows: u64, named: [(u64, u64); 2]) -> Self {
        let blocks = table.blocks().map_or(0, widen);
        let node_rows = table.node_rows();
        let [source, target] = named;
        let of_all = [(source.0 + target.0, source.1 + target.1)];
        let mut sample = Self::new(table, rows, blocks);
        let named = if sample.sets.len() == 2 {
            &named[..]
        } else {
            &of_all
        };
        for (set, &(ids, bytes)) in sample.sets.iter_mut().zip(named) {
            // A graph has no more.
            set.nodes = ids.max(node_rows).min(1 << 32);
            set.about = set.nodes;
            set.lengths = KeyLengths::uniform(set.nodes, bytes.div_ceil(ids.max(1)));
        }
        Self {
            node_rows,
            between: [rows; 2],
            guess: None,
            ..sample
        }
    }

    /// The most bytes that [`within`](Self::within) takes of `memory`, with what `table` holds
    /// there, when its first block of edges has `rows` rows.
    pub(crate) fn bytes_within<E: EdgeTable>(table: &E, rows: u64, memory: &Memory) -> u64 {
        sampled_block(&table.block_sizes(), memory)
            .saturating_add(16 * rows.min(widen(SAMPLED_ROWS)))
            .saturating_add(table.holds().header)
    }

    /// The sample of `table`: its first block of edges, as the build reads it, and as many rows
    /// in each part of it; and of its middle block, how often the identifiers most often seen in
    /// the first come back (`Hubs`). Of a table of nodes, its rows count: each names a node.
    /// `None` for a compressed text, which has no blocks until it is decompressed. The blocks
    /// are read into buffers of their own and the identifiers of the first kept, of at most
    /// `SAMPLED_ROWS`, 8 bytes each, both reserved in `memory`. A read of a block ends once it
    /// went over as many rows, valid or not, or over `SAMPLED_TEXT` bytes of their text: a few
    /// bytes of a file may have any number of both. `progress` is asked at each batch whether to
    /// stop.
    ///
    /// # Errors
    ///
    /// A block could not be read, `memory` does not hold the sample ([`BuildError::Budget`]), or
    /// `progress` asked to stop.
    pub fn within<E: EdgeTable>(
        table: &E,
        memory: &Memory,
        progress: &dyn Progress,
    ) -> Result<Option<Self>, BuildError> {
        let blocks = match table.blocks() {
            Ok(blocks) => blocks,
            Err(BuildError::Compressed) => return Ok(None),
            Err(e) => return Err(e),
        };
        let first = table.node_blocks();
        let mut input = Self {
            node_rows: table.node_rows(),
            between: [0; 2],
            guess: None,
            ..Self::new(table, 0, widen(blocks))
        };
        (input.sets[0].nodes, input.sets[0].about) = (input.node_rows, input.node_rows);
        if blocks == first {
            return Ok(Some(input));
        }
        let block = sampled_block(&input.block, memory);
        let mut held = memory.reserve(SAMPLED, MemoryKind::Anonymous, block)?;
        let mut buffers = table.buffers(memory);
        // Calls `f` with the edges of each batch of a block, as far as a sample goes, and returns
        // their number, with that of the rows gone over and whether these are all of the block.
        let mut read = |block, f: &mut dyn FnMut(&Edges<'_>) -> Result<(), BuildError>| {
            let (mut left, mut passed, mut text) = (SAMPLED_ROWS, 0, 0);
            let ended = table.read_block(block, &mut buffers, Say::Nothing, |edges| {
                super::go_on(progress)?;
                text += widen(edges.passed.text);
                let most = edges.len().min(left);
                let past = (0..most).find(|&row| {
                    text += text_of(edges.source, row) + text_of(edges.target, row);
                    text > SAMPLED_TEXT
                });
                let rows = past.unwrap_or(most);
                f(&edges.of(0..rows))?;
                left -= rows;
                let of_batch = widen(edges.passed.rows);
                passed += match rows == edges.len() {
                    true => of_batch,
                    false => (of_batch * widen(rows)).div_ceil(widen(edges.len())),
                };
                match left > 0 && passed < widen(SAMPLED_ROWS) && text <= SAMPLED_TEXT {
                    true => Ok(()),
                    false => Err(Sampled::Enough),
                }
            });
            let all = match ended {
                Ok(_) => true,
                Err(Sampled::Enough) => false,
                Err(Sampled::Failed(e)) => return Err(e),
            };
            Ok((widen(SAMPLED_ROWS - left), passed, all))
        };
        let columns = table.columns();
        let mut found = Found::default();
        let (seen, passed, all) = read(first, &mut |edges| found.add(edges, &columns))?;
        let whole = blocks == 1 && all && seen > 0;
        let sampled = block + 16 * seen;
        held.try_resize(sampled)?;
        // The sets that the ends of these rows are in, and how many of each.
        let (types, ends) = found.sorted();
        let sets = Sets::of(&columns, types);
        let ends = match sets {
            Sets::One => vec![2 * seen],
            Sets::Ends(_) => vec![seen; 2],
            Sets::Rows(_) => ends,
        };
        let mut sampled_of: Vec<_> = (ends.iter().enumerate())
            .map(|(set, &ends)| {
                let ids = columns.ids[sets.end(set).unwrap_or(0)];
                let keys = Vec::with_capacity(usize::try_from(ends).unwrap_or(0));
                (keys, Detector::new(ids.column()))
            })
            .collect();
        let mut of_first = Seen::default();
        read(first, &mut |edges| {
            let mut of_rows = sets.of_rows(edges);
            for row in 0..edges.len().min(SAMPLE_SIZE) {
                for (set, keys) in of_rows.of(row)?.into_iter().zip(edges.ends()) {
                    sampled_of[set].1.add(keys.key(row));
                }
            }
            each_row(edges, |row, source, target| {
                let [of_source, of_target] = of_rows.of(row)?;
                sampled_of[of_source].0.push(source);
                sampled_of[of_target].0.push(target);
                of_first.rows += 1;
                of_first.loops += u64::from((of_source, source) == (of_target, target));
                Ok(())
            })
        })?;
        for (keys, _) in &mut sampled_of {
            keys.sort_unstable();
        }
        // The rows of the table, when each part of it has as many as the `passed` of `block`.
        let in_all = |rows: u64, (block, passed): (usize, u64)| {
            let (part, all) = table.share(block, passed);
            let rows = (u128::from(rows) * u128::from(all)).div_ceil(part.max(1).into());
            u64::try_from(rows).unwrap_or(u64::MAX)
        };
        let (frequent, rest): (Vec<_>, Vec<_>) =
            sampled_of.iter().map(|(keys, _)| often(keys)).unzip();
        let rest = rest.into_iter().max().unwrap_or(0);
        // The hubs of a set are after those of the sets before.
        let mut after = vec![0];
        after.extend(frequent.iter().scan(0, |all, hubs| {
            *all += hubs.len();
            Some(*all)
        }));
        let mut hubs = vec![Hub::MOST; after[frequent.len()]];
        // Of each set in the last part read: its largest, and of some of its ends, how many the
        // first part has too.
        let mut others = vec![(0, 0, 0); sampled_of.len()];
        let mut of_blocks = [in_all(seen, (first, passed)); 2];
        for block in sampled_blocks(blocks - first) {
            let block = first + block;
            let mut of_block = vec![Hub::default(); hubs.len()];
            others.fill((0, 0, 0));
            let (seen, passed, _) = read(block, &mut |edges| {
                let mut of_rows = sets.of_rows(edges);
                each_row(edges, |row, source, target| {
                    let Ok([of_source, of_target]) = of_rows.of(row) else {
                        // Of a type that the first block has not.
                        return Ok(());
                    };
                    for (set, key) in [(of_source, source), (of_target, target)] {
                        let (largest, ends, again) = &mut others[set];
                        *largest = key.max(*largest);
                        if row % 8 == 0 {
                            *ends += 1;
                            *again += u64::from(sampled_of[set].0.binary_search(&key).is_ok());
                        }
                    }
                    if (of_source, source) != (of_target, target) {
                        if let Ok(h) = frequent[of_source].binary_search(&source) {
                            of_block[after[of_source] + h].sources += 1;
                        }
                        if let Ok(h) = frequent[of_target].binary_search(&target) {
                            of_block[after[of_target] + h].targets += 1;
                        }
                    }
                    Ok(())
                })
            })?;
            let rows = in_all(seen, (block, passed));
            of_blocks = [of_blocks[0].min(rows), of_blocks[1].max(rows)];
            for (hub, seen) in hubs.iter_mut().zip(of_block) {
                *hub = hub.least(seen.in_all(whole, |seen| in_all(seen, (block, passed))));
            }
        }
        // The whole input bounds the lists of the identifiers not followed too.
        let lists = Hubs::of(&hubs, if whole { rest } else { SHORT });
        drop(buffers);
        let limit = bitmap_limit(Some(table.ids_at_most())).min(1 << 32);
        let rows = in_all(seen, (first, passed));
        let between = match (whole, table.rows()) {
            (true, _) => [rows; 2],
            (_, Some(all)) if of_blocks == [all; 2] => of_blocks,
            (_, all) => [
                of_blocks[0] / 10 * 7,
                all.unwrap_or(of_blocks[1].div_ceil(10).saturating_mul(13)),
            ],
        };
        let sampled_of = sampled_of.into_iter().zip(ends).enumerate();
        let sets = sampled_of.map(|(set, ((mut keys, detector), ends))| {
            let end = sets.end(set).unwrap_or(0);
            let kind = columns.kinds[end].unwrap_or_else(|| detector.kind());
            // The integers of the last part reach as far beyond those of the middle one, by their
            // places, as these do beyond those of the first.
            let (largest, others, again) = others[set];
            let further = largest.saturating_sub(keys.last().copied().unwrap_or(0));
            let parts = widen(blocks - first);
            let further = further.saturating_mul(parts - 1) / (parts / 2).max(1);
            let (ids, seen_as) = SampledIds::of(&mut keys, columns.ids[end], kind, limit);
            let surely = hubs[after[set]..after[set + 1]]
                .iter()
                .map(|hub| hub.surely);
            let of_rows = (ends, seen);
            let nodes = estimate(ends, in_rows(of_rows, rows), surely.sum(), seen_as);
            let reach = ids.largest.map(|largest| largest.saturating_add(further));
            let about = grown(seen_as, ends, (again, others), in_rows(of_rows, rows)).max(nodes);
            let about = about.min(reach.map_or(1 << 32, |largest| largest.saturating_add(1)));
            let nodes = nodes.max(input.node_rows);
            SampledIds {
                of_rows,
                nodes,
                about: about.max(ids.distinct).max(input.node_rows),
                reach,
                lengths: ids.lengths.scaled(nodes),
                ..ids
            }
        });
        let sets = sets.collect();
        let taken = BuildNeed::exact(SAMPLED, sampled + input.reader.header);
        Ok(Some(Self {
            rows,
            whole,
            between,
            sets,
            loops: if whole { of_first.loops } else { 0 },
            seen: of_first,
            hubs: lists,
            before: if input.before.least > taken.least {
                input.before
            } else {
                taken
            },
            ..input
        }))
    }
}

/// Of an input of `rows` rows, the ends in a set that has `ends` of `sampled` rows.
fn in_rows((ends, sampled): (u64, u64), rows: u64) -> u64 {
    let ends = (u128::from(ends) * u128::from(rows)).div_ceil(sampled.max(1).into());
    u64::try_from(ends).unwrap_or(u64::MAX)
}

impl SampledIds {
    /// None yet, of a set that `ends` of the ends of each row are in.
    fn of_each_row(ends: u64) -> Self {
        Self {
            of_rows: (ends, 1),
            ..Self::default()
        }
    }

    /// Those of `keys`, sorted, as [`each_row`] gives them, of the type `ids` and the kind
    /// `kind`, where a bitmap holds integers below `limit`; and how often they are seen. Text is
    /// counted by its hash, and a collision only lowers the counts.
    fn of(keys: &mut [u64], ids: IdType, kind: KeyKind, limit: u64) -> (Self, Frequencies) {
        let mut lengths = KeyLengths::default();
        let is_text = ids == IdType::String;
        let seen = frequencies(keys, |k| {
            if is_text {
                lengths.add(k & LENGTH);
            }
        });
        let width = kind.width().map(widen);
        if let Some(width) = width {
            lengths = KeyLengths::uniform(seen.distinct, width);
        }
        let (largest, bitmap) = match ids {
            IdType::String => (None, SetBytes::default()),
            IdType::Signed => {
                let value = |k: u64| i64::from_ne_bytes((k ^ (1 << 63)).to_ne_bytes());
                // The keys from 0 below the limit, as they are: the sign bit flipped back.
                let from = keys.partition_point(|&k| value(k) < 0);
                let below =
                    keys.partition_point(|&k| value(k) < i64::try_from(limit).unwrap_or(i64::MAX));
                let largest = keys.last().and_then(|&k| u64::try_from(value(k)).ok());
                let largest = largest.filter(|&m| from == 0 && m < limit);
                let held = &mut keys[from..below];
                held.iter_mut().for_each(|k| *k ^= 1 << 63);
                (largest, bitmap_tried(held))
            }
            _ => {
                let held = &keys[..keys.partition_point(|&k| k < limit)];
                let largest = keys.last().copied().filter(|&m| m < limit);
                (largest, bitmap_tried(held))
            }
        };
        let ids = Self {
            of_rows: (0, 0),
            distinct: seen.distinct,
            sections: sections_least(&lengths, width, largest),
            nodes: seen.distinct,
            largest,
            about: seen.distinct,
            reach: None,
            bitmap,
            lengths,
        };
        (ids, seen)
    }
}

/// What a block of `sizes` is read in for a sample, in whole pages of `memory`.
fn sampled_block(sizes: &BlockSizes, memory: &Memory) -> u64 {
    (sizes.memory).saturating_add(memory.pages().rounding().most(2))
}

/// The most bytes of text that a sample goes over in a block: those made to read it, and those of
/// its identifiers. They take a part of a second, and `SAMPLED_ROWS` rows with identifiers of 128
/// bytes have no more.
const SAMPLED_TEXT: u64 = 1 << 28;

/// The bytes of the key of row `row`, where it is text.
fn text_of(keys: Keys<'_>, row: usize) -> u64 {
    match keys.key(row) {
        Key::Bytes(text) => widen(text.len()),
        Key::Int(_) | Key::UInt(_) => 0,
    }
}

/// The length of a text identifier in the low bits of its hash ([`each_row`]).
const LENGTH: u64 = (1 << 17) - 1;

/// Calls `f` with each row of `edges` that the build takes, its source and its target, as a `u64`
/// each in the order of its own kind: signed integers with their sign bit flipped, text as a hash
/// with its length in its low bits. An address names the same in capitals
/// ([`KeyKind::is_address`]).
fn each_row(
    edges: &Edges<'_>,
    mut f: impl FnMut(usize, u64, u64) -> Result<(), BuildError>,
) -> Result<(), BuildError> {
    let hasher = BuildHasherDefault::<DefaultHasher>::default();
    let hash = |k: &[u8]| hasher.hash_one(k) & !LENGTH | widen(k.len());
    let text = |k: &[u8]| {
        let mut lower = [0; LONGEST_ADDRESS];
        let is_long = k.len() >= 16 || matches!(k, [b'0', b'x' | b'X', ..]);
        let has_digits = |k: &[u8]| {
            k.iter()
                .all(|c| c.is_ascii_hexdigit() || b"xX-".contains(c))
        };
        match lower.get_mut(..k.len()) {
            Some(lower) if is_long && has_digits(k) => {
                lower.copy_from_slice(k);
                lower.make_ascii_lowercase();
                hash(lower)
            }
            _ => hash(k),
        }
    };
    let signed = |k: i64| u64::from_ne_bytes(k.to_ne_bytes()) ^ (1 << 63);
    let key = |keys: &Keys<'_>, row| match keys.key(row) {
        Key::UInt(k) => Some(k),
        Key::Int(k) => Some(signed(k)),
        // A longer one names no node.
        Key::Bytes(k) => (k.len() <= MAX_KEY_BYTES).then(|| text(k)),
    };
    for row in 0..edges.len() {
        if let [Some(source), Some(target)] = [&edges.source, &edges.target].map(|k| key(k, row)) {
            f(row, source, target)?;
        }
    }
    Ok(())
}

/// Why a read of a block for a sample ended before the block.
enum Sampled {
    /// It went as far as a sample does.
    Enough,
    Failed(BuildError),
}

impl From<BuildError> for Sampled {
    fn from(e: BuildError) -> Self {
        Self::Failed(e)
    }
}

/// The rows of an identifier that are not loops: as their source, as their target, and
/// both.
#[derive(Clone, Copy, Debug, Default)]
struct Hub {
    sources: u64,
    targets: u64,
    either: u64,
    /// The least of both.
    surely: u64,
}

impl Hub {
    const MOST: Self = Self {
        sources: u64::MAX,
        targets: u64::MAX,
        either: u64::MAX,
        surely: u64::MAX,
    };

    fn least(self, other: Self) -> Self {
        Self {
            sources: self.sources.min(other.sources),
            targets: self.targets.min(other.targets),
            either: self.either.min(other.either),
            surely: self.surely.min(other.surely),
        }
    }

    /// The rows of the input, from those of a block: as they are when it is `whole`, else
    /// `scaled` from four standard deviations above, or below.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "an estimate"
    )]
    fn in_all(self, whole: bool, scaled: impl Fn(u64) -> u64) -> Self {
        let apart = |seen: u64| (4.0 * (seen as f64).sqrt()) as u64;
        let all = |seen: u64| {
            if whole {
                seen
            } else {
                scaled(seen + apart(seen))
            }
        };
        let either = self.sources + self.targets;
        Self {
            sources: all(self.sources),
            targets: all(self.targets),
            either: all(either),
            surely: scaled(either.saturating_sub(apart(either))),
        }
    }
}

/// A list of the most items, and the most that each of the others has: of the rows from a
/// node, of those to it, and of both.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hubs {
    sources: [u64; 2],
    targets: [u64; 2],
    either: [u64; 2],
}

impl Default for Hubs {
    /// Of an input not read whole, nor sampled.
    fn default() -> Self {
        Self::of(&[], SHORT)
    }
}

impl Hubs {
    /// The lists of `hubs`, and others of at most `rest` items.
    fn of(hubs: &[Hub], rest: u64) -> Self {
        let two = |rows: fn(&Hub) -> u64| {
            hubs.iter()
                .map(rows)
                .fold([rest; 2], |[first, next], rows| {
                    [first.max(rows), next.max(first.min(rows))]
                })
        };
        Self {
            sources: two(|h| h.sources),
            targets: two(|h| h.targets),
            either: two(|h| h.either),
        }
    }
}

/// The longest list that a plan counts on for each node of an input it has not read whole,
/// where its sample shows no longer one: only the cut knows them.
const SHORT: u64 = 1 << 12;

/// The identifiers most often seen in `sorted`, at most 64: each three times or more, and
/// at least once in 1,024, in increasing order; and how often the others are, at the most.
fn often(sorted: &[u64]) -> (Vec<u64>, u64) {
    let (mut runs, mut rest) = (Vec::new(), 0);
    for run in sorted.chunk_by(|a, b| a == b) {
        if run.len() > (sorted.len() / 1024).max(2) {
            runs.push((run.len(), run[0]));
        } else {
            rest = rest.max(run.len());
        }
    }
    runs.sort_unstable_by(|a, b| b.cmp(a));
    rest = runs.get(64).map_or(rest, |&(seen, _)| seen);
    runs.truncate(64);
    let mut often: Vec<u64> = runs.into_iter().map(|(_, key)| key).collect();
    often.sort_unstable();
    (often, widen(rest))
}

/// How often the values of `sorted` are seen; `each` is called with every distinct value.
fn frequencies(sorted: &[u64], mut each: impl FnMut(u64)) -> Frequencies {
    let mut seen = Frequencies::default();
    for run in sorted.chunk_by(|a, b| a == b) {
        seen.distinct += 1;
        each(run[0]);
        match run.len() {
            1 => seen.once += 1,
            2 => seen.twice += 1,
            _ => {}
        }
    }
    seen
}

/// How often the values of a sample are seen ([`frequencies`]): the distinct values, those
/// seen once and those seen twice.
#[derive(Clone, Copy, Debug, Default)]
struct Frequencies {
    distinct: u64,
    once: u64,
    twice: u64,
}

/// The distinct values among `total` values, from a sample of `n` of them seen as
/// `seen` says: Chao's estimate of the values they are drawn from,
/// `S = d + f1 (f1 − 1) / (2 (f2 + 1))`, four of its standard deviations above (Chao 1987:
/// with `g = f1 / f2`, a variance of `f2 (g^4 / 4 + g^3 + g^2 / 2)`), and the values
/// expected among the draws from `S`, `S (1 − e^(−draws / S))`; between those of the sample
/// and the draws. Of `total`, the `of_hubs` of identifiers already seen bring no other.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "an estimate, held between two counts"
)]
fn estimate(n: u64, total: u64, of_hubs: u64, seen: Frequencies) -> u64 {
    let Frequencies {
        distinct,
        once,
        twice,
    } = seen;
    if n == 0 || n >= total {
        return distinct;
    }
    let draws = total.saturating_sub(of_hubs).max(distinct);
    let (d, f1, f2) = (distinct as f64, once as f64, twice as f64);
    let from = d + f1 * (f1 - 1.0).max(0.0) / (2.0 * (f2 + 1.0));
    let g = f1 / (f2 + 1.0);
    let variance = (f2 + 1.0) * g * g * (g * g / 4.0 + g + 0.5);
    let from = from + 4.0 * variance.sqrt();
    let among = from * (1.0 - math::exp(-(draws as f64) / from));
    (among as u64).clamp(distinct, draws)
}

/// About the distinct values among `total`, whose first `n` are seen as `seen` says, where of some
/// `others` in the middle the first have `again`.
///
/// Rows are often together by one of their ends, and then how often a part of them sees a value
/// says little of the others. In rows with no order the middle has a value of the first part as
/// often as that has one of its own once more, `1 - f1 / n` (Good 1953). Of a middle that has it
/// `again` times as often, two parts have `2 - again` times the values of one, and so has each part
/// that is twice as long: `d (total / n)^log2(2 - again)`.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "an estimate"
)]
fn grown(seen: Frequencies, n: u64, (again, others): (u64, u64), total: u64) -> u64 {
    let of = |part: u64, all: u64| part as f64 / all.max(1) as f64;
    let once_more = 1.0 - of(seen.once, n);
    let again = (of(again, others) / once_more.max(f64::MIN_POSITIVE)).min(1.0);
    let times = math::exp(math::log2(2.0 - again) * math::ln(of(total, n).max(1.0)));
    (seen.distinct as f64 * times) as u64
}

/// A holder of a build's memory, as the build reserves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BuildNeed {
    /// What it holds.
    pub name: &'static str,
    /// The bytes it needs at the least.
    pub least: u64,
    /// The bytes it can reach; `None` when they rest on counts that only the input's
    /// read gives (its distinct identifiers).
    pub most: Option<u64>,
    /// Whether it works in less than `most`: it spills to scratch, or takes what the
    /// budget leaves.
    pub elastic: bool,
    /// The bytes it holds of the input that the sample shows, in the ledger of the plan: for what
    /// the plan says ([`BuildNeeds::sampled`]).
    pub(super) sampled: u64,
}

impl BuildNeed {
    pub(super) fn exact(name: &'static str, bytes: u64) -> Self {
        Self {
            name,
            least: bytes,
            most: Some(bytes),
            elastic: false,
            sampled: bytes,
        }
    }

    /// A holder that grows with the input's distinct identifiers: before the input is
    /// read it has no bound, and at least `bytes`.
    fn per_node(name: &'static str, bytes: u64) -> Self {
        Self {
            name,
            least: bytes,
            most: None,
            elastic: false,
            sampled: bytes,
        }
    }
}

/// A stage of a build: a moment of it whose holders are held together.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BuildStage {
    /// Its name: the phase it is.
    pub name: &'static str,
    /// Its holders.
    pub needs: Vec<BuildNeed>,
    /// The arrays its holders make, at most, that a page backend rounds up to its pages
    /// beyond what they reserve.
    pub arrays: u64,
}

impl BuildStage {
    /// What it holds, each holder at its least and its arrays rounded as `rounding` says.
    pub(super) fn held(&self, rounding: Rounding) -> u64 {
        let rounded = rounding.most(self.arrays);
        (self.needs.iter()).fold(rounded, |sum, need| sum.saturating_add(need.least))
    }

    /// What it holds of the input that the sample shows.
    fn sampled(&self, rounding: Rounding) -> u64 {
        let rounded = rounding.most(self.arrays);
        (self.needs.iter()).fold(rounded, |sum, need| sum.saturating_add(need.sampled))
    }
}

/// What a build of a sampled input holds.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BuildNeeds {
    /// The stages in the order the build goes through them.
    pub stages: Vec<BuildStage>,
    /// The items the build sorts, 6 bytes each, or 30 with edge columns: the most of
    /// [`ITEMS`].
    pub working_bytes: u64,
}

impl BuildNeeds {
    /// The most a stage holds ([`BuildStage::held`]).
    pub(super) fn most_held(&self, rounding: Rounding) -> u64 {
        let held = self.stages.iter().map(|stage| stage.held(rounding));
        held.max().unwrap_or(0)
    }

    /// The most a stage holds of the input that the sample shows, were the ledger to hold it. It
    /// bounds nothing: the input may have more than the sample shows.
    #[must_use]
    pub fn sampled(&self, rounding: Rounding) -> u64 {
        let held = self.stages.iter().map(|stage| stage.sampled(rounding));
        held.max().unwrap_or(0)
    }
}

/// The holder of the items the build sorts.
pub const ITEMS: &str = "edge items";
/// The identifier dictionary's resident part.
const RESIDENT: &str = "identifier dictionary";
const DIGESTS: &str = "block digests";
/// The tallies of the first pass (`rows::TableKeys`).
pub(super) const TALLIES: &str = "block tallies";
const MAPPED: &str = "mapped rows";
const SPILLS: &str = "spill buffers";
const LISTS: &str = "list buffers";
/// The items and the values of the lists in scratch that is held in memory.
const SPILLED: &str = "spill files held in memory";
const COUNTS: &str = "item counts";
const INDEX: &str = "index";
/// The steps after the reads, with a sixteenth of the memory kept free of them.
pub(super) const FINISHING: &str = "lists being finished";
/// Where each bucket of the items starts (`layout::Layout`).
pub(super) const DIRECTORY: &str = "bucket directory";

/// What the first pass holds for the tallies of `blocks` blocks (`rows::TableKeys`)
/// of `block`'s sizes: the counts of each, and the problems of each of the `sets` blocks
/// read at once, and three times the problems of the input that are kept: twice while those of a
/// block are added to them, or while they are given back to their blocks, and their summary.
pub(super) fn tallies_bytes(blocks: u64, sets: u64, block: &BlockSizes) -> u64 {
    if blocks == 0 {
        return 0;
    }
    blocks
        .saturating_mul(block.tally)
        .saturating_add(sets.saturating_mul(block.problems))
        .saturating_add(block.kept.saturating_mul(3))
}

/// The sizes a build's holders take, for its kind of item.
#[derive(Clone, Copy, Debug)]
pub(super) struct Sizes {
    pub(super) costs: Costs,
    /// A mapped row.
    pub(super) row: u64,
    /// A thread's batch of spilled items.
    pub(super) batch: u64,
    /// The stored columns.
    pub(super) columns: usize,
}

impl Sizes {
    fn of<T: FromRow>(events: bool, columns: usize) -> Self {
        Self {
            costs: Costs::of::<T>(events, columns),
            row: cache_bytes_per_row::<T>(),
            batch: batch_bytes::<T>(1, &TUNING),
            columns,
        }
    }
}

/// The input as the build reads it in blocks.
#[derive(Clone, Copy, Debug)]
pub(super) struct Shape {
    pub(super) blocks: u64,
    /// What reading a block holds.
    pub(super) block: BlockSizes,
    pub(super) rows: u64,
    /// Rows of the table of nodes: each names one that may have no edge.
    pub(super) node_rows: u64,
    /// How the budget's pages round a buffer the build reserves whole pages for.
    pub(super) rounding: Rounding,
    /// Whether the build may keep the mapped rows (`Tuning::cache_rows`).
    pub(super) cache_rows: bool,
}

impl Shape {
    /// The blocks read at once on `threads` threads.
    fn sets(&self, threads: usize) -> u64 {
        widen(threads).min(self.blocks)
    }

    /// The buffers of one block, with `pieces` bytes for the rows a piece maps to
    /// (`rows::InFlight`).
    fn set(&self, pieces: u64) -> u64 {
        self.block.memory + self.block.looked_up() + pieces + self.rounding.most(2)
    }

    /// The blocks the counting pass reads at once on `threads` threads, with the rows
    /// their pieces map to.
    fn reading(&self, threads: usize, sizes: Sizes) -> u64 {
        self.sets(threads)
            .saturating_mul(self.set(self.block.batch_rows * sizes.row))
    }

    /// The mapped rows of `sizes` that the counting pass keeps, when `left` bytes of the
    /// ledger are free beside its other holders (`rows::kept_bytes`).
    fn mapped(&self, sizes: Sizes, left: u64) -> u64 {
        if !self.cache_rows {
            return 0;
        }
        let cache = self.rows.saturating_mul(sizes.row);
        kept_bytes(cache, self.pieces(), self.blocks, self.rounding, left).unwrap_or(0)
    }

    /// The items of the rows when `loops` of them are loops, dropped or not as
    /// `self_loops` says (`rows::Rows::items`).
    fn items(&self, directed: bool, loops: u64, self_loops: SelfLoops) -> u64 {
        let loops = loops.min(self.rows);
        let of_loops = match self_loops {
            SelfLoops::Drop => 0,
            SelfLoops::Keep => loops,
        };
        let rows = self.rows - loops;
        rows.saturating_mul(if directed { 1 } else { 2 }) + of_loops
    }

    /// The most items of the rows: one a row, or two on an undirected graph.
    pub(super) fn most_items(&self, directed: bool) -> u64 {
        self.rows.saturating_mul(if directed { 1 } else { 2 })
    }

    /// The most batches the blocks are read in.
    pub(super) fn pieces(&self) -> u64 {
        self.block.most_batches(self.rows, self.blocks)
    }
}

/// What a build of `sample` with `options` holds within a ledger of `ledger` bytes,
/// stage by stage (`docs/ux-contract.md` § 3.6), before its input is read:
/// - `identifiers`: the blocks the dictionary reads and its working set, as its passes
///   take it at the least (`ids::working_least`), given back once it is built; or what was
///   held before the build, the sample or what writes the plain copy of a compressed input,
///   where that is more;
/// - `counting`: the items of each node counted;
/// - `filling`: the counts given back for the index, the items sent to their buckets, in
///   memory or to spill files;
/// - `writing`: the blocks and the mapped rows given back, the lists finished.
///
/// The build holds the first two until its cut ([`Cut`]), where the rest is decided.
/// The built dictionary's resident part lives from the counts to the end, the index from
/// the cut.
/// The rows are kept mapped through the second pass when the ledger has room for them.
/// The holders that grow with the nodes have no bound before the input is read: they
/// take the identifiers the sample gives ([`SampledIds::nodes`]). The items are elastic: what
/// the budget does not hold goes to spill files. What the lists take to finish is planned
/// as the cut plans it, from the items of the rows and the longest list the sample shows:
/// only the cut knows a longer one. Where the in-adjacency of a directed graph follows and
/// its transposition holds more than one of the last two stages, that stage is the
/// transposition's (`Transposition::ahead`). The blocks of its buffers are those of pages that
/// round them as `rounding` says.
#[must_use]
pub fn needs(
    sample: &Sample,
    options: &BuildOptions,
    ledger: u64,
    rounding: Rounding,
) -> BuildNeeds {
    let ahead = Dictionary::of(sample, options, (ledger, rounding), &[]);
    let lists = Uncounted::AsSampled;
    staged(sample, options, (ledger, rounding), &ahead, lists)
}

/// The lengths of the lists that a plan takes before a cut counted them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Uncounted {
    /// Those that the sample shows, or short ones: the longest may be longer.
    AsSampled,
    /// The longest that the items make, or that the sample shows where it is the whole input.
    Any,
}

/// The distinct identifiers of a set at a checkpoint of the build that makes it.
#[derive(Clone, Copy, Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "one is made at each checkpoint of a build"
)]
pub(super) enum Known {
    /// What its read collected of them, before it is built.
    Collected(Collected),
    /// It is built, by this run of the build or by another that kept it: its `nodes`
    /// identifiers, its `resident` part, with the page tables of its sections, and the bytes of
    /// its `sections`.
    Kept {
        nodes: u64,
        resident: u64,
        sections: u64,
    },
}

impl Known {
    /// That of a set that is built.
    pub(super) fn kept<S: ByteSource>(set: &Set<'_, S>) -> Self {
        let sections = set.sections().map(|(_, section)| section.len()).sum();
        Self::Kept {
            nodes: set.len().into(),
            resident: set.resident_bytes() + page_tables(sections),
            sections,
        }
    }
}

/// What a build found when it read its input, its first checkpoint
/// (`docs/ux-contract.md` P-22): its rows, and its distinct identifiers. From these its
/// holders up to its cut are bounded, by the rules the build applies for any budget
/// ([`needs`](Self::needs)). A build of two types of node comes here for each set.
#[derive(Clone, Copy, Debug)]
pub struct Identifiers<'a> {
    /// The sets built before, and the one that is made now; what is not here is as its sample
    /// says.
    pub(super) sets: &'a [Known],
    /// How many sets the dictionary has, with those that are still to be made.
    pub(super) count: usize,
    pub(super) blocks: u64,
    pub(super) rows: u64,
    /// The rows from an identifier to itself.
    pub(super) loops: u64,
    /// How the pages of the build's ledger round an array.
    pub(super) rounding: Rounding,
    pub(super) available: u64,
    pub(super) threads: NonZeroUsize,
}

impl Identifiers<'_> {
    /// The distinct identifiers of the sets read: exact, a likelihood bound four standard
    /// deviations above, or every identifier read ([`Collected::keys`]).
    #[must_use]
    pub fn nodes(&self) -> u64 {
        let nodes = self.sets.iter().map(|set| match set {
            Known::Collected(keys) => keys.keys(),
            Known::Kept { nodes, .. } => *nodes,
        });
        nodes.sum()
    }

    /// Which set of the dictionary is made now, from 0.
    #[must_use]
    pub fn set(&self) -> usize {
        self.sets.len().saturating_sub(1)
    }

    /// Bytes free in the build's ledger now.
    #[must_use]
    pub fn available(&self) -> u64 {
        self.available
    }

    /// The threads the input was read on.
    #[must_use]
    pub fn threads(&self) -> NonZeroUsize {
        self.threads
    }

    /// What the build of this input, sampled as `sample`, holds until its cut with `options`
    /// within a ledger of `ledger` bytes, stage by stage, as [`needs`](crate::build::needs()) but
    /// from what its read found: its blocks, its rows, and its distinct identifiers and their
    /// lengths, which size the dictionary's passes from here and its resident part, and the
    /// item counts. A sample that was the whole input gives them exactly.
    /// The blocks the dictionary read are given back; its working set is no less than
    /// what reading them takes on the threads of `options`, with what is collected
    /// beside them (the bitmap of integer identifiers, which a budget may not have
    /// held). A dictionary that was kept is there: nothing more is counted for it.
    /// The stages after the cut are not here: the lengths of the lists decide them, and only the
    /// cut counts these.
    #[must_use]
    pub fn needs(&self, sample: &Sample, options: &BuildOptions, ledger: u64) -> BuildNeeds {
        let mut needs = self.staged(sample, options, ledger, Uncounted::AsSampled);
        needs.stages.truncate(FILLING);
        needs
    }

    /// What is enough for the build to its end, whatever the lengths of its lists: every stage of
    /// [`needs`](crate::build::needs()) in the least ledger that holds them, with one list as long
    /// as the items that the read found make it, and with repeated edges made one, every row
    /// another edge. `None` while a set of the dictionary is still to be read, for nothing bounds
    /// that. It rests on the identifiers' hashes as [`needs`](Self::needs) does.
    #[must_use]
    pub fn enough(&self, sample: &Sample, options: &BuildOptions) -> Option<BuildNeeds> {
        (self.sets.len() == self.count).then(|| self.staged(sample, options, 0, Uncounted::Any))
    }

    /// The plan of every stage, with the lengths of the `lists` that it says.
    fn staged(
        &self,
        sample: &Sample,
        options: &BuildOptions,
        ledger: u64,
        lists: Uncounted,
    ) -> BuildNeeds {
        let read = Sample {
            blocks: self.blocks,
            rows: self.rows,
            loops: self.loops,
            // An estimate, unless the sample is the input.
            hubs: if sample.whole {
                sample.hubs
            } else {
                Hubs::default()
            },
            ..sample.clone()
        };
        let within = (ledger, self.rounding);
        let dictionary = Dictionary::of(&read, options, within, self.sets);
        staged(&read, options, within, &dictionary, lists)
    }
}

impl SampledIds {
    /// The lengths of the identifiers, normalized: those of the kind that `options` give, where
    /// it has one length.
    fn lengths(&self, options: &BuildOptions) -> KeyLengths {
        match options.ids.kind.and_then(KeyKind::width) {
            Some(width) => KeyLengths::uniform(self.lengths.keys(), widen(width)),
            None => self.lengths,
        }
    }
}

/// What the dictionary of an input holds once built, the page tables of its mapped sections
/// with it, and what building it needs at the least. It follows no budget.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Dictionary {
    /// Whether the input was read, for its first set at the least; else it is as the sample shows.
    known: bool,
    nodes: u64,
    resident: u64,
    working: Working,
    /// What building it takes in the ledger of the plan, of the keys that the sample shows.
    sampled: Working,
    stored: Stored,
}

impl Dictionary {
    /// Of the input of `sample`, whose first sets are `known`, and the others as it says. They
    /// are made one after the other, each beside those before it, in a ledger of `ledger` bytes.
    fn of(
        sample: &Sample,
        options: &BuildOptions,
        (ledger, rounding): (u64, Rounding),
        known: &[Known],
    ) -> Self {
        let threads = widen(options.threads.get());
        // The rows may have types that the sample has not.
        let count = sample.sets.len().max(known.len());
        let mut all = Self {
            known: !known.is_empty(),
            resident: if sample.has_types { held_by(count) } else { 0 },
            ..Self::default()
        };
        for at in 0..count {
            let set = sample.sets.get(at).copied().unwrap_or_default();
            let (nodes, resident, [working, sampled], stored) = match known.get(at) {
                Some(Known::Collected(keys)) => {
                    let keys = if sample.whole {
                        keys.with(set.nodes, set.lengths(options))
                    } else {
                        *keys
                    };
                    let (resident, working) = keys.needs(rounding);
                    let stored = keys.stored_again(threads);
                    let resident = resident + page_tables(stored.built);
                    (keys.keys(), resident, [working; 2], stored)
                }
                Some(&Known::Kept {
                    nodes,
                    resident,
                    sections,
                }) => {
                    let working = Working {
                        collecting: 0,
                        building: resident,
                    };
                    let stored = Stored {
                        // With the digests that are kept beside them.
                        building: sections + 8 * sample.blocks,
                        built: sections,
                    };
                    (nodes, resident, [working; 2], stored)
                }
                None => {
                    let lengths = set.lengths(options);
                    let of_rows = in_rows(set.of_rows, sample.rows);
                    let keys = of_rows.saturating_add(sample.node_rows);
                    let stored = Stored::ahead(&lengths, set.largest, (keys, threads));
                    let resident = resident_least(set.nodes, set.largest, sample.whole);
                    let resident = resident + page_tables(stored.built);
                    let hashed = hashed_least(&lengths, SampledKeys::Unknown, false, rounding);
                    let read = (keys, threads.min(sample.blocks));
                    let left = ledger.saturating_sub(all.resident);
                    let taken = hashed_in(left, &lengths, read, rounding);
                    let tried = (set.largest, set.bitmap);
                    let working = [(hashed, sample.whole), (taken, true)]
                        .map(|(hashed, all)| working_for(lengths.keys(), hashed, tried, all));
                    (set.nodes, resident, working, stored)
                }
            };
            all = Self {
                known: all.known,
                nodes: all.nodes.saturating_add(nodes),
                working: all.working.or(working.beside(all.resident)),
                sampled: all.sampled.or(sampled.beside(all.resident)),
                resident: all.resident.saturating_add(resident),
                stored: all.stored.then(stored),
            };
        }
        all
    }
}

/// [`needs`], with what the `dictionary` of the input takes. In the least ledger that
/// holds the build, and in one that does not, it is what the build holds in that least one, the
/// mapped rows given back; in a larger one it is no less, so that what the plan holds never falls
/// below what admits it. The items take what the other holders leave of that least.
fn staged(
    sample: &Sample,
    options: &BuildOptions,
    (ledger, rounding): (u64, Rounding),
    dictionary: &Dictionary,
    lists: Uncounted,
) -> BuildNeeds {
    let within = |ledger, keep| {
        let ahead = (dictionary, lists);
        staged_in(sample, options, (ledger, rounding), keep, ahead)
    };
    let given_back = |ledger| within(ledger, false);
    let fits = |needs: &BuildNeeds, ledger| needs.most_held(rounding) <= ledger;
    let (mut below, mut least) = (0, 1);
    while !fits(&given_back(least), least) {
        (below, least) = (least, least.saturating_mul(2));
    }
    while least - below > 1 {
        let ledger = below.midpoint(least);
        if fits(&given_back(ledger), ledger) {
            least = ledger;
        } else {
            below = ledger;
        }
    }
    let mut needs = Some(within(ledger, true))
        .filter(|kept| ledger > least && fits(kept, ledger))
        .unwrap_or_else(|| given_back(least));
    let filling = &mut needs.stages[FILLING];
    let left = least.saturating_sub(filling.held(rounding));
    for items in filling.needs.iter_mut().filter(|n| n.name == ITEMS) {
        items.least = left;
        items.most = items.most.map(|most| most.max(left));
    }
    needs
}

/// Where the stage that sends the items to their buckets is in [`BuildNeeds::stages`].
const FILLING: usize = 2;

/// The cut of a build of `sample` before its input is read, in a ledger of `ledger` bytes beside
/// the `dictionary`: its lists as the sample bounds them, or as `lists` says.
fn cut_ahead(
    sample: &Sample,
    options: &BuildOptions,
    (ledger, rounding): (u64, Rounding),
    (dictionary, lists): (&Dictionary, Uncounted),
) -> Cut<'static> {
    let graph = options.graph;
    let events = graph.duplicates == Duplicates::Events;
    let columns = Layouts::of_names(sample.names, graph.duplicates, most_rows(sample.rows));
    let (sizes, tuning) = if sample.names == (None, None) {
        let sizes = Sizes::of::<u32>(events, columns.columns());
        (sizes, tuned::<u32>(&TUNING))
    } else {
        let sizes = Sizes::of::<Tagged>(events, columns.columns());
        (sizes, tuned::<Tagged>(&TUNING))
    };
    let shape = Shape {
        blocks: sample.blocks,
        block: sample.block,
        rows: sample.rows,
        node_rows: sample.node_rows,
        rounding,
        cache_rows: TUNING.cache_rows,
    };
    let (nodes, ends) = (
        dictionary.nodes,
        Ends::of(graph.directed, options.in_adjacency, events),
    );
    // Before the read, an input that was only guessed at has no items to count on.
    let items = if dictionary.known || sample.guess.is_none() {
        shape.items(graph.directed, sample.loops, graph.self_loops)
    } else {
        0
    };
    // On an undirected graph only a node whose rows are all loops, or one of the table of nodes,
    // may have no item.
    let empty = match (graph.directed, graph.self_loops) {
        (true, _) => nodes,
        (false, SelfLoops::Drop) => sample.loops.saturating_add(sample.node_rows).min(nodes),
        (false, SelfLoops::Keep) => sample.node_rows.min(nodes),
    };
    let bounds = |longest: [u64; 2]| {
        let mean = items.div_ceil(nodes.max(1));
        let most = items.min(1 << tuning.segment_bits);
        let [longest, next] = if lists == Uncounted::Any && !sample.whole {
            // Not both at once, but each may be.
            [most; 2]
        } else {
            let [longest, next] = longest.map(|rows| rows.max(mean).min(most));
            [longest, next.min(items - longest)]
        };
        Lengths::Known(Bounds {
            items,
            longest,
            next,
            empty,
        })
    };
    // What the reader holds lives as long as the digests (`rows::Fingerprints`), and so do
    // the dictionary's sections and the digests that the job keeps beside the plain copy,
    // where they are held in memory.
    let own = sample.own_files();
    let scratch = (sample.reader.scratch()).map(|copy| copy + dictionary.stored.built + own);
    Cut {
        lengths: bounds(if graph.directed {
            sample.hubs.sources
        } else {
            sample.hubs.either
        }),
        in_lengths: (ends == Ends::Counted).then(|| bounds(sample.hubs.targets)),
        nodes: u32::try_from(nodes).unwrap_or(u32::MAX),
        shape,
        sizes,
        columns,
        events,
        directed: graph.directed,
        in_adjacency: options.in_adjacency,
        tuning,
        held: Held {
            digests: own
                .saturating_add(sample.reader.header)
                .saturating_add(scratch.unwrap_or(0)),
            scratch,
            tallies: 0,
            dictionary: dictionary.resident,
            sections: dictionary.stored.built,
            copy: copy_bytes(dictionary.stored.built),
            counts: ItemCounts::bytes_for(nodes, ends),
            available: 0,
        },
        resources: Resources {
            threads: options.threads,
            ledger,
        },
        working: Working {
            collecting: 0,
            building: 0,
        },
    }
}

/// [`staged`] in a ledger of `ledger` bytes, whether or not it holds the build, with the
/// mapped rows kept where the build keeps them, if `keep`.
fn staged_in(
    sample: &Sample,
    options: &BuildOptions,
    (ledger, rounding): (u64, Rounding),
    keep: bool,
    (dictionary, lists): (&Dictionary, Uncounted),
) -> BuildNeeds {
    let cut = cut_ahead(sample, options, (ledger, rounding), (dictionary, lists));
    let (threads, graph) = (options.threads.get(), options.graph);
    let (shape, sizes, held) = (&cut.shape, cut.sizes, cut.held);
    let &Dictionary {
        known,
        resident,
        working,
        sampled,
        stored,
        ..
    } = dictionary;
    // Before the read, the holders that grow with the nodes have no bound.
    let per_node = if known {
        BuildNeed::exact
    } else {
        BuildNeed::per_node
    };
    let copy = sample.reader.scratch().unwrap_or(0);
    let building_files =
        (held.scratch).map_or(0, |_| copy + stored.in_memory() + sample.own_files());
    let mapped = match keep {
        true => cut.mapped(threads, ledger, MappedRows::Keep),
        false => 0,
    };
    let read = shape.sets(threads).saturating_mul(shape.set(0));
    // Beside the blocks read, which are given back for the passes.
    let taken = |of: Working| of.collecting.max(of.building.saturating_sub(read));
    let sampled = taken(sampled);
    let (read, working) = if known {
        // The blocks read are given back. The dictionary's working set is no less than
        // what the read takes on these threads, the blocks and what is collected beside
        // them: a budget named from here reads the input again.
        let reading = read.saturating_add(working.collecting);
        (0, reading.max(working.building))
    } else {
        (read, taken(working))
    };
    let working = BuildNeed {
        name: RESIDENT,
        least: working,
        most: None,
        elastic: true,
        sampled: sampled.max(working),
    };
    let [mut identifiers, mut counting, mut filling, mut writing] = before(
        shape,
        sizes,
        threads,
        Through {
            digests: held.digests - held.scratch.unwrap_or(0),
            scratch: [building_files, held.scratch.unwrap_or(0)],
            read,
            working,
            dictionary: per_node(RESIDENT, resident),
            mapped: [mapped; 2],
        },
    );
    // The budget that admits the build held the sample or the plain copy first.
    let before = sample.before.least.saturating_add(copy);
    if !known && before > identifiers.held(rounding) {
        let opening = BuildNeed {
            // Less the copy, which is a holder of its own.
            sampled: (sample.before.least).max(identifiers.sampled(rounding).saturating_sub(copy)),
            ..sample.before
        };
        identifiers.needs = [opening].into_iter().chain(in_memory(copy)).collect();
        identifiers.arrays = 0;
    }
    counting.needs.push(per_node(COUNTS, held.counts));
    counting.arrays += 2;
    let items = shape.most_items(graph.directed);
    let working_bytes = items.saturating_mul(sizes.costs.item);
    // Only the cut knows the rounds of the items, and their longest list.
    let spilled = widen(threads) * sizes.batch + SPILL_BUFFER;
    let planned = |need: BuildNeed| match need.name {
        SPILLS => BuildNeed::exact(SPILLS, need.least.max(spilled)),
        ITEMS => BuildNeed {
            name: ITEMS,
            least: 0,
            most: Some(working_bytes),
            elastic: true,
            sampled: working_bytes,
        },
        LISTS => need,
        name if name == shape.block.name => need,
        name => BuildNeed {
            sampled: need.sampled,
            ..per_node(name, need.least)
        },
    };
    let [of_filling, of_writing] = cut.beyond_cut(threads, ledger, mapped);
    filling.needs.extend(of_filling.into_iter().map(planned));
    writing.needs.extend(of_writing.into_iter().map(planned));
    filling.arrays += FILLING_ARRAYS;
    let mut next = cut.after_the_lists(threads, ledger, lists == Uncounted::Any);
    for stage in &mut next {
        stage.needs = stage.needs.iter().copied().map(planned).collect();
    }
    let stages = with_next([identifiers, counting, filling, writing], next, rounding);
    BuildNeeds {
        stages: stages.into(),
        working_bytes,
    }
}

/// `stages`, and those that follow the out-adjacency, `next`, each in the place of the one of its
/// moment where it holds more: the items of a transposition are sent to their buckets as those of
/// the out-adjacency are, and the other stages come once those are written.
fn with_next(
    mut stages: [BuildStage; 4],
    next: Vec<BuildStage>,
    rounding: Rounding,
) -> [BuildStage; 4] {
    let [.., filling, writing] = &mut stages;
    for stage in next {
        let place = if stage.name == filling.name {
            &mut *filling
        } else {
            &mut *writing
        };
        if stage.held(rounding) > place.held(rounding) {
            *place = BuildStage {
                name: place.name,
                ..stage
            };
        }
    }
    stages
}

/// The most rows of a column stored beside lists of `rows` rows of the input: one for each
/// item, and an item for each end of a row.
pub(super) fn most_rows(rows: u64) -> u64 {
    rows.saturating_mul(2)
}

/// The holder of `bytes` bytes of scratch held in memory, if there are any.
fn in_memory(bytes: u64) -> Option<BuildNeed> {
    (bytes > 0).then(|| BuildNeed::exact(SCRATCH_IN_MEMORY, bytes))
}

/// The holders of what `cut` writes to scratch where that is held `in_memory`: while the
/// items are sent to their buckets, and while the lists are written.
pub(super) fn spilled(in_memory: bool, cut: Holders) -> [Option<BuildNeed>; 2] {
    [cut.spilled, cut.spilled.saturating_add(cut.stored)]
        .map(|bytes| (in_memory && bytes > 0).then(|| BuildNeed::exact(SPILLED, bytes)))
}

/// What a build holds through its first stages: the digests with the names of the header,
/// its scratch where that is held in memory (while the dictionary is built, and from there),
/// the blocks the dictionary reads, its working set while it is built and its resident part
/// once it is, and the mapped rows while the items are counted and while they are sent to
/// their buckets.
struct Through {
    digests: u64,
    scratch: [u64; 2],
    read: u64,
    working: BuildNeed,
    dictionary: BuildNeed,
    mapped: [u64; 2],
}

/// The stages of a build of `shape` on `threads` threads with what it holds `through`
/// them; each of the last three to be completed with the holders of the items. The arrays
/// that no holder rounds to pages are the digests and those of the dictionary.
fn before(shape: &Shape, sizes: Sizes, threads: usize, through: Through) -> [BuildStage; 4] {
    let Through {
        digests,
        scratch,
        read,
        working,
        dictionary,
        mapped,
    } = through;
    let sets = shape.sets(threads);
    let digests = BuildNeed::exact(DIGESTS, digests);
    let reading = BuildNeed::exact(shape.block.name, shape.reading(threads, sizes));
    let [building, built] = scratch;
    let stage = |name, scratch, mut needs: Vec<BuildNeed>, arrays| {
        needs.extend(in_memory(scratch));
        BuildStage {
            name,
            needs,
            arrays,
        }
    };
    let [counted, filled] = mapped;
    [
        stage(
            "identifiers",
            building,
            vec![
                BuildNeed::exact(shape.block.name, read),
                digests,
                BuildNeed::exact(TALLIES, tallies_bytes(shape.blocks, sets, &shape.block)),
                working,
            ],
            1,
        ),
        stage(
            "counting",
            built,
            vec![
                reading,
                digests,
                dictionary,
                BuildNeed::exact(MAPPED, counted),
            ],
            3,
        ),
        stage(
            "filling",
            built,
            vec![
                reading,
                digests,
                dictionary,
                BuildNeed::exact(MAPPED, filled),
            ],
            1,
        ),
        stage("writing", built, vec![digests, dictionary], 1),
    ]
}

/// What a build counted at its cut, its checkpoint (`docs/ux-contract.md` P-22): the
/// input's distinct identifiers, its rows and the items of each node, and what its
/// ledger held then. From these its holders are known exactly, as its own rules give
/// them for any budget ([`needs`](Self::needs)).
pub struct Cut<'a> {
    pub(super) lengths: Lengths<'a>,
    /// The items that end at each node, when they are counted: those of the in pass.
    pub(super) in_lengths: Option<Lengths<'a>>,
    pub(super) nodes: u32,
    pub(super) shape: Shape,
    pub(super) sizes: Sizes,
    pub(super) columns: Layouts,
    pub(super) events: bool,
    pub(super) directed: bool,
    pub(super) in_adjacency: bool,
    pub(super) tuning: Tuning,
    /// What the ledger held at the cut for the digests, the dictionary's resident part
    /// and the item counts, and what was free.
    pub(super) held: Held,
    pub(super) resources: Resources,
    /// What building the dictionary needed at the least.
    pub(super) working: Working,
}

/// What a build does at its cut with the rows its counting pass mapped and kept
/// ([`Progress::checkpoint`](super::Progress::checkpoint)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MappedRows {
    /// It keeps them, if it kept them, for the pass that sends the items to their
    /// buckets.
    Keep,
    /// It gives them back: that pass reads the text again, and the room goes to the
    /// items.
    GiveBack,
}

/// What a build's ledger holds at its cut that does not depend on its budget or its
/// threads, and what was free.
#[derive(Clone, Copy, Debug)]
pub(super) struct Held {
    /// The digests, and what the reader holds.
    pub(super) digests: u64,
    /// Of `digests`, the scratch where that is held in memory.
    pub(super) scratch: Option<u64>,
    /// What the first pass held for the tallies, given back by the cut.
    pub(super) tallies: u64,
    pub(super) dictionary: u64,
    /// The sections of the dictionary, which are in scratch until they are copied to the graph.
    pub(super) sections: u64,
    pub(super) copy: u64,
    pub(super) counts: u64,
    pub(super) available: u64,
}

impl std::fmt::Debug for Cut<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cut")
            .field("nodes", &self.nodes)
            .field("rows", &self.shape.rows)
            .field("held", &self.held)
            .finish_non_exhaustive()
    }
}

impl Cut<'_> {
    /// The input's distinct identifiers.
    #[must_use]
    pub fn nodes(&self) -> u32 {
        self.nodes
    }

    /// Whether the in-adjacency follows: a transposition whose own cut (its items, one per
    /// pair of the out-adjacency) is made once the out-adjacency is written.
    #[must_use]
    pub fn in_adjacency(&self) -> bool {
        self.directed && self.in_adjacency
    }

    /// Whether all that the build holds from here is counted: no in-adjacency follows, or
    /// its items are those that ended at each node when the rows were counted. Else its pairs
    /// are fewer than its rows, and only the out-adjacency tells how many.
    #[must_use]
    pub fn counts_all(&self) -> bool {
        !self.in_adjacency() || self.in_lengths.is_some()
    }

    /// What the build ran on until here.
    #[must_use]
    pub fn resources(&self) -> Resources {
        self.resources
    }

    /// Bytes free in the build's ledger at the cut.
    #[must_use]
    pub fn available(&self) -> u64 {
        self.held.available
    }

    /// What the build of this input holds on `threads` threads within a ledger of
    /// `ledger` bytes, stage by stage, as [`needs`](crate::build::needs()) but from what
    /// was counted: every holder is exact, and the cut of the items is the one the build
    /// makes in that ledger, with the spill buffers it reserves, once it has done with
    /// the mapped rows what `rows` says. Of the transposition that follows, what its lists
    /// hold is counted only when they are. The dictionary's working set is the least its
    /// passes need with the blocks it reads on `threads` threads, at most the room it was
    /// built in, the ledger less the digests and the tallies, where it is known to work.
    #[must_use]
    pub fn needs(&self, threads: usize, ledger: u64, rows: MappedRows) -> BuildNeeds {
        let (shape, sizes, held) = (&self.shape, self.sizes, self.held);
        let counted = self.mapped(threads, ledger, MappedRows::Keep);
        let mapped = self.mapped(threads, ledger, rows);
        // The dictionary was built in the ledger less the digests and the tallies: it
        // works there, and in the least its passes need with the blocks it reads on
        // these threads.
        let read = shape.sets(threads).saturating_mul(shape.set(0));
        let least = (read + self.working.collecting).max(self.working.building);
        let working =
            least.min((self.resources.ledger).saturating_sub(held.digests + held.tallies));
        let [identifiers, mut counting, mut filling, mut writing] = before(
            shape,
            sizes,
            threads,
            Through {
                digests: held.digests - held.scratch.unwrap_or(0),
                scratch: [held.scratch.unwrap_or(0); 2],
                read: 0,
                working: BuildNeed::exact(RESIDENT, working),
                dictionary: BuildNeed::exact(RESIDENT, held.dictionary),
                mapped: [counted, mapped],
            },
        );
        counting.needs.push(BuildNeed::exact(COUNTS, held.counts));
        let [of_filling, of_writing] = self.beyond_cut(threads, ledger, mapped);
        filling.needs.extend(of_filling);
        writing.needs.extend(of_writing);
        // The dictionary's room is a part of the ledger, and what the ledger held at the
        // cut, the blocks in flight and the mapped rows have their pages already: the
        // arrays left are the resident items.
        let mut stages = [identifiers, counting, filling, writing];
        for (stage, arrays) in stages.iter_mut().zip([0, 0, FILLING_ARRAYS, 0]) {
            stage.arrays = arrays;
        }
        let stages = with_next(
            stages,
            self.after_the_lists(threads, ledger, false),
            shape.rounding,
        );
        let items = self.lengths.items();
        BuildNeeds {
            stages: stages.into(),
            working_bytes: items.saturating_mul(sizes.costs.item),
        }
    }

    /// What the cut the build makes on `threads` threads within a ledger of `ledger` bytes,
    /// with `mapped` bytes of rows kept, holds beside what the build held before it: while
    /// the items are sent to their buckets, and while the lists are written.
    fn beyond_cut(&self, threads: usize, ledger: u64, mapped: u64) -> [Vec<BuildNeed>; 2] {
        let cut = self.holders(threads, ledger, mapped);
        let shape = &self.shape;
        let most = shape.most_items(self.directed);
        let index = |bytes| BuildNeed::exact(INDEX, bytes);
        let directory = BuildNeed::exact(DIRECTORY, cut.directory);
        // The heap of the blocks' rows, which the cut does not count as given back.
        let heap = shape.block.memory + shape.block.looked_up() - shape.block.pages;
        let mut needs = [
            vec![
                index(index_room(self.nodes, most)),
                directory,
                BuildNeed::exact(SPILLS, cut.spill),
                BuildNeed::exact(ITEMS, cut.items),
            ],
            vec![
                index(index_bytes(self.nodes.into(), most)),
                directory,
                BuildNeed::exact(shape.block.name, shape.sets(threads) * heap),
                BuildNeed::exact(LISTS, cut.lists),
                cut.to_finish(),
            ],
        ];
        for (needs, files) in needs
            .iter_mut()
            .zip(spilled(self.held.scratch.is_some(), cut))
        {
            needs.extend(files);
        }
        needs
    }

    /// What follows the out-adjacency of a directed graph on `threads` threads, stage by stage: the
    /// transposition that writes the in-adjacency ([`Transposition::ahead`]), or without one the
    /// count of the in-lists. When the pairs are collapsed, the items of the transposition are not
    /// known: it is counted for the least there are, or, on one thread, for the `most`.
    pub(super) fn after_the_lists(
        &self,
        threads: usize,
        ledger: u64,
        most: bool,
    ) -> Vec<BuildStage> {
        if !self.directed {
            return Vec::new();
        }
        if self.in_adjacency {
            return self.in_pass(threads, most).needs(threads, ledger).stages;
        }
        let longest = self.lengths.longest(self.nodes, 1);
        vec![counting_in_lists(
            self.held_from_the_lists(),
            (self.nodes, self.lengths.items()),
            longest.first().copied().unwrap_or(0),
            self.shape.rounding,
        )]
    }

    /// What the build holds once the out-adjacency is written, beside what follows it.
    fn held_from_the_lists(&self) -> u64 {
        self.held.digests + self.held.dictionary + stats_bytes(self.nodes)
    }

    /// The pass that writes the in-adjacency, on `threads` threads. When the pairs are collapsed,
    /// its items are not known: it is of the least there are, or, on one thread, of the `most`.
    fn in_pass(&self, threads: usize, most: bool) -> Transposition<'_> {
        let (items, longest, in_lengths, columns) = if let Some(lengths) = self.in_lengths {
            let longest = self.lengths.longest(self.nodes, threads);
            (self.lengths.items(), longest, lengths, self.columns)
        } else {
            let all = self.lengths.items();
            let long = all.min(1 << self.tuning.segment_bits);
            let (pairs, longest) = if most {
                (all, long)
            } else {
                self.least_pairs()
            };
            let lengths = if most {
                Lengths::Known(Bounds {
                    items: all,
                    longest: long,
                    next: long.min(all - long),
                    empty: self.nodes.into(),
                })
            } else {
                Lengths::Least(pairs)
            };
            // The identity reads as many lists at once as the build has threads.
            let mut lists = vec![0; threads.min(usize_of(self.nodes))];
            lists.iter_mut().take(1).for_each(|first| *first = longest);
            (pairs, lists, lengths, self.columns.of_rows(pairs))
        };
        Transposition::ahead(OutPass {
            nodes: self.nodes,
            events: self.in_lengths.is_some(),
            most: most || self.in_lengths.is_some(),
            items,
            longest,
            in_lengths,
            columns,
            tuning: self.tuning,
            rounding: self.shape.rounding,
            held: self.held_from_the_lists(),
            copy: self.held.copy,
            scratch_in_memory: self.held.scratch.is_some(),
        })
    }

    /// The sizes of an item of the in-adjacency.
    fn in_costs(&self) -> Costs {
        InSizes::with(self.columns.columns(), self.events, &self.tuning).costs
    }

    /// The least pairs of a directed graph that its items make, and the least that the
    /// longest list of them has: every node is an end of one, but those whose rows are all
    /// loops, dropped, or of the table of nodes, and a node with an item is the source of one.
    pub(super) fn least_pairs(&self) -> (u64, u64) {
        let items = self.lengths.items();
        let loops = self.shape.rows.saturating_sub(items);
        let ends = u64::from(self.nodes).saturating_sub(loops + self.shape.node_rows);
        let sources = match self.lengths {
            Lengths::Counted(counts) => widen(values(counts).filter(|&d| d > 0).count()),
            Lengths::Known(_) | Lengths::Least(_) => ends.div_ceil(2),
        };
        let pairs = sources.max(ends.saturating_sub(sources)).min(items);
        (pairs, pairs.div_ceil(sources.max(1)))
    }

    /// Checks what follows the out-adjacency, on `threads` threads within a ledger of `ledger`
    /// bytes, before that is written.
    ///
    /// # Errors
    ///
    /// [`BuildError::Budget`] for the first of its stages that `ledger` does not hold.
    pub(super) fn check_what_follows(&self, threads: usize, ledger: u64) -> Result<(), BuildError> {
        let rounding = self.shape.rounding;
        let stages = self.after_the_lists(threads, ledger, false);
        match stages.iter().find(|stage| stage.held(rounding) > ledger) {
            Some(stage) => Err(BuildError::Budget(InsufficientBudget::new(
                if self.in_adjacency {
                    "the in-adjacency"
                } else {
                    "the sizes of the in-lists"
                },
                stage.held(rounding),
                ledger,
            ))),
            None => Ok(()),
        }
    }

    /// The mapped rows the build holds on `threads` threads within a ledger of `ledger`
    /// bytes from its cut on, once it has done with them what `rows` says.
    pub(super) fn mapped(&self, threads: usize, ledger: u64, rows: MappedRows) -> u64 {
        let (shape, held) = (&self.shape, self.held);
        let ends = Ends::of(self.directed, self.in_adjacency, self.events);
        let counts = ItemCounts::bytes_for(u64::from(self.nodes), ends);
        let beside = held.digests + held.dictionary + shape.reading(threads, self.sizes) + counts;
        match rows {
            MappedRows::Keep => shape.mapped(self.sizes, ledger.saturating_sub(beside)),
            MappedRows::GiveBack => 0,
        }
    }

    /// What the cut of the items holds that the build makes on `threads` threads within
    /// a ledger of `ledger` bytes, with `mapped` bytes of rows kept: the cut in what the
    /// ledger has left once the item counts are given back. The build made its own cut of
    /// these counts before it gave them, and a cut fails only on counts, never on a
    /// budget.
    pub(super) fn holders(&self, threads: usize, ledger: u64, mapped: u64) -> Holders {
        let (shape, sizes, held) = (&self.shape, self.sizes, self.held);
        let sets = shape.sets(threads);
        let pieces = shape.block.batch_rows * sizes.row;
        let most = shape.most_items(self.directed);
        let room = ledger.saturating_sub(
            held.digests + held.dictionary + mapped + shape.reading(threads, sizes),
        );
        let pages = shape.block.pages + pieces + shape.rounding.most(2);
        let work = CutMemory {
            reading: room.saturating_sub(index_room(self.nodes, most)),
            after: room.saturating_sub(index_bytes(self.nodes.into(), most))
                + sets * pages
                + mapped,
            batches: widen(threads) * sizes.batch,
            lists: list_buffers(self.nodes, most, self.events, sizes.columns),
            identity: Some(self.columns.digest()),
            copy: held.copy,
            rounding: shape.rounding,
        };
        let uncut = Uncut {
            nodes: self.nodes,
            most,
            blocks: usize::try_from(shape.blocks).unwrap_or(usize::MAX),
            events: self.events,
            costs: sizes.costs,
        };
        Sizing::of(self.lengths, uncut, work, &self.tuning, threads)
            .expect("the build made a cut of these counts")
            .holders()
    }
}

/// The items a build holds in memory when `room` bytes of its ledger are left beside
/// the other holders of `filling`, as `Sizing::of` cuts them: a sixteenth is kept free
/// of every plan, a quarter of the rest finishes a round, and the rest holds items.
#[must_use]
pub fn resident_bytes(room: u64) -> u64 {
    let work = room - (room >> SLACK_SHIFT);
    work - work / 4
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;

    use everygraph_core::MemorySource;
    use everygraph_format::{adjacency::list_bytes_bound, identity};

    use super::*;
    use crate::build::GraphOptions;
    #[cfg(feature = "native")]
    use crate::ids;
    use crate::text::{TextOptions, TextReader};

    /// The plan of a compressed input once it is read rests on nothing of its guess: at
    /// com-friendster's counts, guessed as 2.5 billion rows in too few blocks or as 4 rows
    /// in one block, it holds the pass that computes the identity of the graph's lists,
    /// most of what the build needs, beside the digests of the blocks read.
    #[test]
    fn a_guess_of_the_input_counts_nothing_once_it_is_read() {
        let text = MemorySource::new(&b"101\t102\n101\t104\n"[..]);
        let reader =
            TextReader::open_within(text, &TextOptions::default(), &Memory::unlimited()).unwrap();
        let (blocks, rows, nodes) = (7_454, 1_806_067_135, 65_608_366);
        let (items, records) = (2 * rows, list_bytes_bound(2 * rows));
        let graph = GraphOptions::default();
        for threads in [1, 16] {
            let longest = vec![0; threads];
            let identity =
                identity::pass_bytes(nodes, items, records, Some(items), &longest, Rounding::NONE);
            let options = BuildOptions::new(graph, NonZeroUsize::new(threads).unwrap());
            let read = Identifiers {
                sets: &[Known::Collected(Collected::of_read(KeyLengths::uniform(
                    nodes, 8,
                )))],
                count: 1,
                blocks,
                rows,
                loops: 0,
                rounding: Rounding::NONE,
                available: 0,
                threads: options.threads,
            };
            let plans = [(2_499_019_314, 5_000), (4, 1)].map(|(rows, blocks)| {
                let guess = Sample::new(&reader, rows, blocks);
                read.enough(&guess, &options).unwrap()
            });
            assert_eq!(plans[0], plans[1]);
            let writing = plans[0].stages.last().unwrap();
            let held = writing.held(Rounding::NONE);
            assert!(held >= identity + 8 * blocks, "{held} of {identity}");
        }
    }

    /// Identifiers are planned alike wherever they are read: with scratch held in memory, a
    /// build of a table of nodes and a few rows has the room for the runs of its identifiers
    /// that it has when rows alone name as many.
    #[test]
    fn identifiers_of_a_table_of_nodes_are_planned_as_those_of_rows() {
        let text = MemorySource::new(&b"a\tb\n"[..]);
        let reader =
            TextReader::open_within(text, &TextOptions::default(), &Memory::unlimited()).unwrap();
        let nodes = 100_000;
        let planned = |threads, rows, node_rows| {
            let mut sample = Sample::new(&reader, rows, 4);
            sample.reader.in_memory = true;
            sample.node_rows = node_rows;
            sample.sets[0].nodes = nodes;
            sample.sets[0].lengths = KeyLengths::uniform(nodes, 12);
            let mut options = BuildOptions::new(GraphOptions::default(), threads);
            options.ids.kind = Some(KeyKind::Bytes);
            let found = Dictionary::of(&sample, &options, (1 << 40, Rounding::NONE), &[]);
            let found = (&found, Uncounted::AsSampled);
            let plan = staged_in(&sample, &options, (1 << 40, Rounding::NONE), false, found);
            let mut needs = plan.stages[0].needs.iter();
            let scratch = needs.find(|need| need.name == SCRATCH_IN_MEMORY);
            scratch.unwrap().least
        };
        for threads in [1, 8, 64] {
            let threads = NonZeroUsize::new(threads).unwrap();
            let of_rows = planned(threads, 10 + nodes / 2, 0);
            let of_nodes = planned(threads, 10, nodes);
            assert_eq!(of_nodes, of_rows, "on {threads} threads");
        }
    }

    /// This many text keys of 12 bytes, read in turn this many times together, 1000 to a chunk.
    #[cfg(feature = "native")]
    struct Texts {
        keys: u64,
        reads: u64,
    }

    #[cfg(feature = "native")]
    impl ids::KeySource for Texts {
        fn column(&self) -> ids::IdColumnType {
            ids::IdColumnType::Utf8
        }

        fn chunks(&self) -> usize {
            usize_of(u32::try_from(self.reads.div_ceil(1000)).unwrap())
        }

        fn read_chunk(
            &self,
            chunk: usize,
            f: &mut ids::Batches<'_>,
        ) -> Result<(), ids::DictionaryError> {
            let from = 1000 * widen(chunk);
            let (mut bytes, mut ends) = (Vec::new(), Vec::new());
            for read in from..self.reads.min(from + 1000) {
                bytes.extend_from_slice(format!("{:012}", read % self.keys).as_bytes());
                ends.push(bytes.len());
            }
            let (bytes, ends) = (&bytes[..], &ends[..]);
            f(
                from,
                &[Keys::Bytes {
                    bytes,
                    first: 0,
                    ends,
                }],
            )
        }
    }

    /// The identifiers of a second type build in what is planned for them, with scratch held in
    /// memory, beside those of the first, of which it is known what they hold; read once, and
    /// read several times, which fills more runs. Once built, both types hold no more than what
    /// the next stage counts.
    #[cfg(feature = "native")]
    #[test]
    fn the_identifiers_of_a_second_type_build_beside_those_of_the_first() {
        use crate::ids::MemoryScratch;
        use crate::native::metered::Metered;
        use everygraph_core::{Budget, MemoryAccountant, MemoryKind, par};
        use std::sync::Arc;

        let types = TextOptions {
            node_types: Some(["user", "film"].map(str::to_owned)),
            ..TextOptions::default()
        };
        let text = MemorySource::new(&b"a\tb\n"[..]);
        let reader = TextReader::open_within(text, &types, &Memory::unlimited()).unwrap();
        let (keys, thread) = (400_000, NonZeroUsize::MIN);
        // The files of the first are of a size at which those of the second are what the plan
        // counts, not the copy of both.
        for (reads, sections) in [(keys, 8 << 20), (6 * keys, 24 << 20)] {
            let resident = 8 << 20;
            let first = Known::Kept {
                nodes: 1_000_000,
                resident,
                sections,
            };
            let mut sample = Sample::new(&reader, reads, 4);
            sample.reader.in_memory = true;
            sample.sets[1].nodes = keys;
            sample.sets[1].lengths = KeyLengths::uniform(keys, 12);
            let mut options = BuildOptions::new(GraphOptions::default(), thread);
            options.ids.kind = Some(KeyKind::Bytes);
            let plan = Dictionary::of(&sample, &options, (1 << 40, Rounding::NONE), &[first]);
            let working = plan.working.collecting.max(plan.working.building);
            let ledger = Arc::new(Budget::new(working + plan.stored.in_memory()));
            let memory = Memory::from(Arc::clone(&ledger));
            ledger
                .try_reserve("the first", MemoryKind::Anonymous, resident + sections)
                .unwrap();
            let scratch = Metered::new(&MemoryScratch, Some(&memory));
            let source = Texts { keys, reads };
            let built = par::with_threads(thread, || {
                ids::build_set(&source, &options.ids, &*ledger, &scratch).map(|b| b.set)
            });
            let built = built.unwrap().unwrap();
            let (used, next) = (ledger.used(), plan.resident + plan.stored.built);
            assert!(used <= next, "{used} of {next}");
            drop(built);
        }
    }
}
