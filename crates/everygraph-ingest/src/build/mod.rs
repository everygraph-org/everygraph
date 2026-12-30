// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The graph build: a table of edges ([`crate::table`]) to the sections of a `.eg` graph, in a
//! memory budget, with the same bytes at any thread count and any budget.
//!
//! # Passes
//!
//! 1. **Keys.** The identifier dictionary reads every block ([`crate::ids`]); invalid
//!    rows are counted and refused here.
//! 2. **Items.** Each row becomes its items: one per loop row kept, one per other row
//!    on a directed graph, one in each direction on an undirected one
//!    (`docs/spec/graph-semantics.md` § 2.3). This pass counts the items of each node.
//! 3. **Buckets.** Buckets are ranges of at most 2^16 source nodes, cut at exact
//!    boundaries from those counts (module `layout`). The longest prefix of buckets that
//!    fits the budget is filled in memory by `par::scatter`; the items of the other
//!    buckets go to spill files as 6-byte records (module `fill`). The rows are read again
//!    for this pass, twice when something is in memory (the scatter counts first).
//! 4. **Lists.** Bucket after bucket, in node order, each node's items are sorted; equal
//!    targets are one pair, with their number of items as its events; the list is
//!    encoded (module `finish`). Records go straight to the data section; the statistics
//!    (`docs/spec/eg-adjacency.md` § 3.3), the index and the `.events` section (ADR 0028)
//!    are written at the end, the statistics counted on the way.
//!
//! When everything fits, nothing is written but the output: no spill.
//!
//! A weight or a time column is carried by every item through these passes and stored
//! beside the lists, per event or per pair (module `columns`, `docs/spec/eg-columns.md`
//! § 6); the in-adjacency's items carry the out-adjacency's stored values.
//!
//! # Determinism
//!
//! Every boundary that depends on the budget (buckets, rounds, what spills) or on the
//! schedule (the order of spill chunks) is followed by a sort of each list, whose key is
//! total (an item with columns carries its input position); the scatter is stable; the dictionary's form depends on its keys alone. So
//! the sections are a function of the input and the options: a budget gives these
//! bytes or a refusal, never other bytes (ADR 0014).
//!
//! # The input
//!
//! Each block's identifiers are digested the first time it is read, by the
//! dictionary, and compared every later time: an input that changes or is cut short
//! between passes is refused ([`BuildError::InputChanged`]), never built from two
//! files.

mod check;
mod columns;
mod fill;
mod finish;
mod layout;
mod lists;
mod needs;
mod options;
mod progress;
mod report;
mod rows;
pub(crate) mod transpose;
pub(crate) mod tuning;
mod types;

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroUsize;

use everygraph_core::{ByteSink, ByteSource, Memory, MemoryError, MemoryKind, par, widen};
use everygraph_format::container::{Kind, Provenance, Writer, writing_bytes};
use everygraph_format::identity;

use crate::ids::{self, Buf, Dictionary, IdOrder, InvalidKeys, KeyKind, Scratch, Set, build_set};
use crate::table::EdgeTable;
use crate::text::{OnInvalid, Remarks};
use needs::cut::{Held, Pass, Stage};

pub(crate) use check::open_index;
use check::read_section;
pub use check::{Checked, check};
pub use columns::TYPE_COLUMNS;
use columns::{FromRow, Layouts, Out, Tagged};
use lists::{BeforeCut, Context, Names, Written, fill_lists, write_lists};
pub use needs::{
    BuildNeed, BuildNeeds, BuildStage, Cut, ITEMS, Identifiers, MappedRows, Sample, SampledIds,
    needs, resident_bytes,
};
pub use options::{
    BuildOptions, DirectedFrom, Duplicates, GraphOptions, SelfLoops, infer_direction, parameters,
};
pub use progress::{BuildPhase, Progress, Resources, Silent};
pub use report::{BuildError, Regime, Report};
use rows::{InFlight, Rows, TableKeys};
pub use transpose::{Transposition, add_in_adjacency};
pub(crate) use tuning::{TUNING, Tuning};
pub use types::MAX_TYPES;

pub(crate) const ONE: NonZeroUsize = NonZeroUsize::MIN;

/// The out-adjacency's sections.
pub const OUT_DATA: &str = "adjacency.out.data";
/// The index of the out-adjacency.
pub const OUT_INDEX: &str = "adjacency.out.index";
/// The `.events` section of the out-adjacency, when some pair has more than one event.
pub const OUT_EVENTS: &str = "adjacency.out.events";
/// The statistics of the out-adjacency (`docs/spec/eg-adjacency.md` § 3.3).
pub const OUT_STATS: &str = "adjacency.out.stats";
/// The data of the in-adjacency of a directed graph: the transpose of the out-adjacency
/// (ADR 0006), derived from it.
pub const IN_DATA: &str = "adjacency.in.data";
/// The index of the in-adjacency.
pub const IN_INDEX: &str = "adjacency.in.index";
/// The `.events` section of the in-adjacency: present exactly when the out-adjacency
/// has one.
pub const IN_EVENTS: &str = "adjacency.in.events";
/// The statistics of the in-adjacency.
pub const IN_STATS: &str = "adjacency.in.stats";
/// The provenance record of the build.
pub const PROVENANCE: &str = "provenance/ingest";

const OUT: Names = Names {
    adjacency: "adjacency.out",
    data: OUT_DATA,
    index: OUT_INDEX,
    events: OUT_EVENTS,
    stats: OUT_STATS,
};

/// A build whose sections are written but not committed: the provenance record, which
/// holds the report, comes last ([`commit`](Self::commit)).
#[derive(Debug)]
pub struct Unfinished<K: ByteSink> {
    writer: Writer<K>,
    report: Report,
    parameters: BTreeMap<String, String>,
    directed: bool,
    /// The budget of the build and its threads, for the pass that computes the graph
    /// identity.
    held: Stage,
    threads: NonZeroUsize,
}

impl<K: ByteSink> Unfinished<K> {
    /// The threads the build ended on.
    #[must_use]
    pub fn threads(&self) -> NonZeroUsize {
        self.threads
    }

    /// What the build read and wrote.
    #[must_use]
    pub fn report(&self) -> &Report {
        &self.report
    }

    /// Adds `provenance` with the build's parameters and report (its `operation` is
    /// set to `ingest`) and the graph identity and column digests
    /// (`docs/spec/eg-container.md` § 6), which it computes from the sections written,
    /// points every section at it, and commits. Returns the sink, which then holds a
    /// graph.
    ///
    /// # Errors
    ///
    /// The container failed, or the digests could not be computed; the sink then holds
    /// no commit.
    pub fn commit(self, mut provenance: Provenance) -> Result<(K, Report), BuildError>
    where
        K: Send + Sync,
    {
        let Self {
            mut writer,
            report,
            parameters,
            directed,
            held,
            threads,
        } = self;
        held.enter(Pass::Sealing);
        let memory = held.at(Held::Identity);
        provenance.operation = "ingest".into();
        provenance.parameters.extend(parameters);
        for (key, value) in report.counts() {
            provenance.parameters.insert(key.into(), value.to_string());
        }
        par::with_threads(threads, || {
            identity::seal(&mut writer, PROVENANCE, provenance, directed, memory)
        })??;
        writer.commit()?;
        Ok((writer.into_sink(), report))
    }
}

/// Builds the graph of the rows of `table` into the container `out`,
/// within the budget of `memory`, with `scratch` for what does not fit: [`keys`], then
/// [`lists`]. The sections are written; [`Unfinished::commit`] adds the provenance and
/// commits. For tests: with no job, the identifiers are looked up in a scratch that maps
/// nothing (`crate::native::write` keeps them in files it maps).
///
/// # Errors
///
/// Those of [`keys`] and [`lists`].
#[cfg(any(test, feature = "test-hooks"))]
pub fn build<E, Sc, K>(
    table: &E,
    options: &BuildOptions,
    memory: &Memory,
    scratch: &Sc,
    out: K,
    progress: &dyn Progress,
) -> Result<Unfinished<K>, BuildError>
where
    E: EdgeTable,
    Sc: Scratch,
    K: ByteSink + Send + Sync,
{
    build_tuned(table, options, memory, scratch, out, progress, &TUNING)
}

/// Memory kept free of every plan, for what no reservation holds (the allocator's own
/// rounding, thread stacks): a sixteenth of what is available.
const SLACK_SHIFT: u32 = 4;

#[cfg(any(test, feature = "test-hooks"))]
pub(crate) fn build_tuned<E, Sc, K>(
    table: &E,
    options: &BuildOptions,
    memory: &Memory,
    scratch: &Sc,
    sink: K,
    progress: &dyn Progress,
    tuning: &Tuning,
) -> Result<Unfinished<K>, BuildError>
where
    E: EdgeTable,
    Sc: Scratch,
    K: ByteSink + Send + Sync,
{
    let keys = keys(table, options, memory, scratch, progress)?;
    lists_tuned(
        table, &keys, options, memory, scratch, sink, progress, tuning,
    )
}

/// What the phases `reading` and `identifiers` make, and all the later phases need of
/// them: the identifier dictionary, a digest of each block's identifiers, and the counts
/// of the first read. A job keeps it between runs (`crate::native::Job`).
pub struct Keys<'a, D> {
    dictionary: Dictionary<'a, D>,
    fingerprints: rows::Fingerprints,
    counts: KeyCounts,
    threads: NonZeroUsize,
    held: Stage,
}

impl<D> fmt::Debug for Keys<'_, D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keys")
            .field("dictionary", &self.dictionary)
            .field("blocks", &self.fingerprints.blocks())
            .field("counts", &self.counts)
            .finish()
    }
}

/// What the first read of the input counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyCounts {
    /// Valid rows.
    pub rows: u64,
    /// Invalid rows (left out under [`OnInvalid::Skip`]).
    pub invalid_rows: u64,
    /// Of these, those of a table of nodes.
    pub invalid_nodes: u64,
    /// Rows from an identifier to itself.
    pub loops: u64,
    /// What there is to say of the valid rows.
    pub remarks: Remarks,
}

impl<'a, D: ByteSource> Keys<'a, D> {
    /// The keys of another run: its dictionary, its digests as [`blocks`](Self::blocks)
    /// wrote them, held in `memory` with what the `reader` of the input holds
    /// ([`EdgeTable::holds`]), and its counts, for a build that goes on with `threads`
    /// threads.
    ///
    /// # Errors
    ///
    /// [`BuildError::InputChanged`] when `blocks` is not a whole number of digests;
    /// [`BuildError::Budget`] when the digests do not fit.
    #[cfg(feature = "native")]
    pub(crate) fn from_parts(
        dictionary: Dictionary<'a, D>,
        blocks: &impl ByteSource,
        counts: KeyCounts,
        scratch: Option<u64>,
        threads: NonZeroUsize,
        memory: &Memory,
    ) -> Result<Self, BuildError> {
        let held = Stage::open(memory.clone());
        let fingerprints = rows::Fingerprints::read(&held, blocks, scratch)?;
        Ok(Self {
            dictionary,
            fingerprints,
            counts,
            threads,
            held,
        })
    }

    /// The first checkpoint of a build that goes on from the keys of another run: they go to
    /// [`Progress::identifiers`], as those that a build collects do, and the build goes on
    /// with the threads that it answers.
    ///
    /// # Errors
    ///
    /// [`BuildError::Budget`] when the build's plan does not fit its budget, before any work
    /// or with these keys.
    #[cfg(feature = "native")]
    pub(crate) fn decide(
        &mut self,
        memory: &Memory,
        progress: &dyn Progress,
    ) -> Result<(), BuildError> {
        progress.admit()?;
        let sets: Vec<_> = (self.dictionary.sets().iter())
            .map(|named| needs::Known::kept(named.set()))
            .collect();
        let read = Identifiers {
            sets: &sets,
            set: sets.len().saturating_sub(1),
            blocks: widen(self.fingerprints.blocks()),
            rows: self.counts.rows,
            loops: self.counts.loops,
            rounding: memory.pages().rounding(),
            available: memory.available(),
            threads: self.threads,
        };
        self.threads = progress.identifiers(&read)?;
        Ok(())
    }

    /// The identifier dictionary.
    #[must_use]
    pub fn dictionary(&self) -> &Dictionary<'a, D> {
        &self.dictionary
    }

    /// The digest of each block, 8 bytes each, little-endian.
    #[must_use]
    pub fn blocks(&self) -> &impl ByteSource {
        &self.fingerprints
    }

    /// What the first read counted.
    #[must_use]
    pub fn counts(&self) -> KeyCounts {
        self.counts
    }

    /// The threads the build goes on with: those of its options, or the fewer that its
    /// checkpoint left it ([`Progress::identifiers`]).
    #[must_use]
    pub fn threads(&self) -> NonZeroUsize {
        self.threads
    }
}

/// The phases `reading` and `identifiers` of a build: reads every block of `table` and
/// builds its identifier dictionary in `scratch`, within the budget of `memory`: a set for each
/// type of node, one after the other.
///
/// # Errors
///
/// [`BuildError::Compressed`] for a compressed input; [`BuildError::ColumnClash`],
/// [`BuildError::TypeColumn`], and [`BuildError::Dictionary`] for a kind of identifiers the
/// dictionary cannot store ([`ids::BuildOptions::kind`]), before any work; [`BuildError::Text`]
/// when the input cannot be read or has invalid rows under [`OnInvalid::Refuse`];
/// [`BuildError::InvalidKeys`] likewise for identifiers; [`BuildError::Budget`] when the dictionary
/// cannot fit the budget, before it allocates; [`BuildError::Stopped`] when `progress` asked to
/// stop; the other variants for failures of the scratch or the input.
pub fn keys<'a, E, Sc>(
    table: &E,
    options: &BuildOptions,
    memory: &'a Memory,
    scratch: &'a Sc,
    progress: &dyn Progress,
) -> Result<Keys<'a, Sc::Source>, BuildError>
where
    E: EdgeTable,
    Sc: Scratch,
{
    let blocks = table.blocks()?;
    let read = table.columns();
    let columns = columns::outputs(&read, options.graph.duplicates);
    if let Some(name) = columns::clash(&columns) {
        return Err(BuildError::ColumnClash(name.to_owned()));
    }
    if (read.node_types.is_some() || read.types.is_some())
        && let Some(name) = columns::of_types(&columns)
    {
        return Err(BuildError::TypeColumn(name.to_owned()));
    }
    for ids in read.ids {
        ids::check_stored(ids.column(), options.ids.kind)?;
    }
    progress.admit()?;
    progress.begin(BuildPhase::Reading, Some(widen(blocks)));
    let held = Stage::open(memory.clone());
    held.enter(Pass::Reading);
    let of_sets = held.lend(memory, Held::Dictionary);
    table.hold_in(held.at(Held::Reader))?;
    let fingerprints = rows::Fingerprints::new(&held, blocks, table.holds().scratch)?;
    // Made at the start of each read of the dictionary, which takes what the budget
    // has left, and given back at its end.
    let in_flight = InFlight::new(
        table,
        held.at(Held::Blocks),
        options.threads.get(),
        blocks,
        0,
    );
    let tallies = held.at(Held::Tallies);
    let keys = TableKeys::new(
        &in_flight,
        &fingerprints,
        options.threads,
        progress,
        (&held, tallies),
    )?;
    let mut of_set = options.ids;
    // Integer keys far above the keys the table can hold can only take the hashed form,
    // at any budget; the plan's sample counts the bitmap up to there.
    let most = table.ids_at_most();
    of_set.max_keys = Some(of_set.max_keys.map_or(most, |keys| keys.min(most)));
    let of_table = keys.sets()?;
    let given: Vec<_> = (0..of_table.count())
        .map(|set| of_set.kind.or(read.kinds[of_table.end(set).unwrap_or(0)]))
        .collect();
    let mut build = |kinds: &[Option<KeyKind>]| {
        let (mut sets, mut known) = (Vec::new(), Vec::new());
        let (mut invalid, mut lowered) = (InvalidKeys::default(), false);
        for (set, &kind) in kinds.iter().enumerate() {
            of_set.kind = kind;
            let source = keys.of((&of_table, set), &known);
            held.enter(Pass::Reading);
            let built = build_set(&source, &of_set, of_sets, scratch)?;
            invalid.merge(&source.in_the_table(built.invalid));
            lowered |= built.lowered;
            known.push(needs::Known::kept(&built.set));
            sets.push(built.set);
        }
        Ok::<_, BuildError>((sets, invalid, lowered))
    };
    let mut built = build(&given)?;
    if built.1.count > 0 && read.on_invalid == OnInvalid::Skip {
        // A row that is left out for one of its identifiers has no other.
        let kinds: Vec<_> = built.0.iter().map(Set::kind).collect();
        // Text is looked at again without those rows.
        let again = kinds.iter().zip(&given).map(|(&kind, &given)| match kind {
            KeyKind::Bytes => given,
            kind => Some(kind),
        });
        let again: Vec<_> = again.collect();
        keys.only(kinds);
        drop(built);
        built = build(&again)?;
    }
    let (sets, invalid, lowered) = built;
    if blocks == 0 {
        progress.end(BuildPhase::Reading, 0);
        progress.begin(BuildPhase::Identifiers, None);
    }
    let (threads, loops) = (keys.threads(), keys.loops());
    let summary = keys.summarize()?;
    if invalid.count > 0 {
        return Err(BuildError::InvalidKeys(invalid));
    }
    let dictionary = Dictionary::of_sets(of_table.names(), sets, of_sets, scratch)?;
    finish(
        progress,
        BuildPhase::Identifiers,
        u64::from(dictionary.len()),
    )?;
    Ok(Keys {
        dictionary,
        fingerprints,
        counts: KeyCounts {
            rows: summary.rows,
            invalid_rows: summary.invalid_rows,
            invalid_nodes: summary.invalid_nodes,
            loops,
            remarks: Remarks {
                lowered,
                ..summary.remarks
            },
        },
        threads,
        held,
    })
}

/// The phase `building`: the lists of `table`, whose identifiers are `keys`, written
/// into a new container in `out` with the dictionary, on the threads of `keys` or fewer,
/// within the budget of `memory` and with `scratch` for what does not fit. The sections are written;
/// [`Unfinished::commit`] adds the provenance and commits.
///
/// # Errors
///
/// [`BuildError::InputChanged`] when the input is not the one `keys` were made of;
/// [`BuildError::Budget`] when a step cannot fit the budget, before it allocates;
/// [`BuildError::Stopped`] when `progress` asked to stop; the other variants for
/// failures of the scratch, the output or the input.
pub fn lists<E, D, Sc, K>(
    table: &E,
    keys: &Keys<'_, D>,
    options: &BuildOptions,
    memory: &Memory,
    scratch: &Sc,
    out: K,
    progress: &dyn Progress,
) -> Result<Unfinished<K>, BuildError>
where
    E: EdgeTable,
    D: ByteSource + Sync,
    Sc: Scratch,
    K: ByteSink + Send + Sync,
{
    progress.admit()?;
    lists_tuned(
        table, keys, options, memory, scratch, out, progress, &TUNING,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "the inputs of `lists` and the sizes tests shrink"
)]
fn lists_tuned<E, D, Sc, K>(
    table: &E,
    keys: &Keys<'_, D>,
    options: &BuildOptions,
    memory: &Memory,
    scratch: &Sc,
    sink: K,
    progress: &dyn Progress,
    tuning: &Tuning,
) -> Result<Unfinished<K>, BuildError>
where
    E: EdgeTable,
    D: ByteSource + Sync,
    Sc: Scratch,
    K: ByteSink + Send + Sync,
{
    let blocks = table.blocks()?;
    if blocks != keys.fingerprints.blocks() {
        return Err(BuildError::InputChanged);
    }
    let graph = options.graph;
    let read = table.columns();
    let columns = columns::outputs(&read, graph.duplicates);
    let dictionary = &keys.dictionary;
    let nodes = dictionary.len();

    progress.begin(BuildPhase::Building, None);
    go_on(progress)?;
    let cx = Context {
        graph,
        memory,
        held: &keys.held,
        scratch,
        tuning,
        resources: Resources {
            threads: keys.threads,
            // What is free, what the table holds, the digests, and the dictionary's resident part.
            ledger: memory.available()
                + table.holds().header
                + keys.fingerprints.reserved_bytes()
                + dictionary.reserved_bytes(),
        },
        progress,
        copy: copy_bytes(
            dictionary
                .sections()
                .map(|(_, s)| s.len())
                .max()
                .unwrap_or(0),
        ),
    };
    let input = Input {
        table,
        dictionary,
        fingerprints: &keys.fingerprints,
        rows: keys.counts.rows,
    };
    let in_adjacency = graph.directed && options.in_adjacency;
    let out = (&columns[..], in_adjacency);
    let (mut writer, out) = if read.weight.is_none() && read.time.is_none() {
        out_lists::<u32, _, _, _, _>(&input, out, &cx, sink)?
    } else {
        out_lists::<Tagged, _, _, _, _>(&input, out, &cx, sink)?
    };
    let OutLists {
        pass,
        isolates,
        written: Written {
            pairs,
            events_bytes,
            stats,
        },
        mut regime,
        buckets,
        mut spilled_bytes,
        resources,
    } = out;
    let next;
    let cx = if in_adjacency {
        next = Stage::undeclared(memory.clone());
        let held = &next;
        Context {
            resources,
            held,
            ..cx
        }
    } else {
        Context { resources, ..cx }
    };
    let mut threads = resources.threads;
    let mut made = buckets;
    let in_lists = if in_adjacency {
        let (transposed, in_lists) = transpose::transpose_into(&mut writer, &columns, &cx)?;
        threads = transposed.threads;
        spilled_bytes += transposed.spilled_bytes;
        made += transposed.buckets;
        if !transposed.in_memory {
            regime = Regime::OnDisk;
        }
        in_lists
    } else if graph.directed {
        transpose::count_in_lists(&writer, &cx)?
    } else {
        // The lists of an undirected graph are their own transpose.
        stats.size
    };
    stats.write(&mut writer, in_lists)?;
    cx.held.enter(Pass::Copying);
    copy_dictionary(dictionary, &mut writer, cx.held.at(Held::Copied))?;
    finish(progress, BuildPhase::Building, widen(made))?;

    let events = graph.duplicates == Duplicates::Events;
    let invalid_rows = keys.counts.invalid_rows;
    let rejected = invalid_rows + pass.rejected;
    let (dropped_duplicates, merged, repeated) = match graph.duplicates {
        Duplicates::Events => (0, 0, pairs.repeats),
        Duplicates::Collapse => (pairs.repeats, 0, 0),
        Duplicates::Sum => (0, pairs.repeats, 0),
    };
    let report = Report {
        rows: pass.rows + (invalid_rows - keys.counts.invalid_nodes),
        rejected,
        dropped_self_loops: pass.dropped_loops,
        dropped_duplicates,
        merged,
        edges: pairs.pairs + repeated,
        self_loops: if events {
            pairs.loop_rows
        } else {
            pairs.loop_pairs
        },
        repeated,
        pairs: pairs.pairs,
        nodes: u64::from(nodes),
        types: (dictionary.sets().iter())
            .filter_map(|named| Some((named.name()?.to_owned(), named.set().len().into())))
            .collect(),
        isolates,
        entries: pairs.entries,
        events: pairs.events,
        events_bytes,
        multiplicity_max: match graph.duplicates {
            Duplicates::Collapse => pairs.most.min(1),
            _ => pairs.most,
        },
        in_adjacency,
        regime,
        buckets,
        spilled_bytes,
        remarks: keys.counts.remarks,
    };
    let mut parameters = parameters(&graph, read);
    let mut put = |key: &str, value: String| parameters.insert(key.to_owned(), value);
    let mut orders: Vec<_> = (dictionary.sets().iter())
        .map(|named| match named.set().order() {
            IdOrder::SortedKey => "sorted-key",
            _ => "first-appearance",
        })
        .collect();
    orders.dedup();
    put("order", orders.join(","));
    put("isolated_kept", report.isolates.to_string());
    put("multiplicity.max", report.multiplicity_max.to_string());
    put("isolated_dropped", "0".into());
    if keys.counts.remarks.lowered {
        put("ids_lowered", "true".into());
    }
    Ok(Unfinished {
        writer,
        report,
        parameters,
        directed: graph.directed,
        held: cx.held.clone(),
        threads,
    })
}

/// `source`, whose reads fail once `progress` asks to stop: what reads a whole file (a
/// check, a hash) stops within one read (`docs/ux-contract.md` C-4).
pub(crate) struct Stoppable<'a, S> {
    pub(crate) source: S,
    pub(crate) progress: &'a dyn Progress,
}

impl<S: ByteSource> ByteSource for Stoppable<'_, S> {
    fn len(&self) -> u64 {
        self.source.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), everygraph_core::ReadError> {
        if self.progress.stopped() {
            return Err(everygraph_core::ReadError::Backend(Box::new(
                BuildError::Stopped,
            )));
        }
        self.source.read_at(offset, buf)
    }
}

/// An empty buffer with room for `len` elements, from the pages of `memory`: a large one
/// goes back to the system when it is dropped, so that no thread's heap keeps it. The
/// caller has reserved it as `purpose`.
pub(crate) fn buffer<T>(
    memory: &Memory,
    len: usize,
    purpose: &'static str,
) -> Result<Buf<T>, BuildError> {
    ids::buf(memory.pages(), len).map_err(|e| {
        MemoryError::AllocationFailed {
            purpose,
            bytes: e.bytes,
        }
        .into()
    })
}

/// [`BuildError::Stopped`] if `progress` asked to stop: checked at the start of each
/// phase, once per block of input and per batch of it, and once per round of lists
/// (`docs/ux-contract.md` C-4).
pub(crate) fn go_on(progress: &dyn Progress) -> Result<(), BuildError> {
    if progress.stopped() {
        Err(BuildError::Stopped)
    } else {
        Ok(())
    }
}

/// Ends `phase`, which made `made`, unless `progress` asked to stop at one of the events
/// before ([`Progress::settle`]): a phase whose end was sent is kept, a phase stopped
/// before its end is not.
pub(crate) fn finish(
    progress: &dyn Progress,
    phase: BuildPhase,
    made: u64,
) -> Result<(), BuildError> {
    progress.settle();
    go_on(progress)?;
    progress.end(phase, made);
    Ok(())
}

/// The input of the passes, after the dictionary.
struct Input<'a, 'd, E, D> {
    table: &'a E,
    dictionary: &'a Dictionary<'d, D>,
    fingerprints: &'a rows::Fingerprints,
    /// Rows of the input.
    rows: u64,
}

/// What [`out_lists`] found and wrote.
struct OutLists {
    pass: rows::BlockCounts,
    isolates: u64,
    written: Written,
    regime: Regime,
    buckets: usize,
    spilled_bytes: u64,
    /// What the build goes on with.
    resources: Resources,
}

/// The out-adjacency of `input`, with items `T` and its `columns`, written into a new
/// container in `sink`.
fn out_lists<T, E, D, Sc, K>(
    input: &Input<'_, '_, E, D>,
    (columns, in_adjacency): (&[Out], bool),
    cx: &Context<'_, Sc>,
    sink: K,
) -> Result<(Writer<K>, OutLists), BuildError>
where
    T: FromRow,
    E: EdgeTable,
    D: ByteSource + Sync,
    Sc: Scratch,
    K: ByteSink + Send + Sync,
{
    let memory = cx.memory;
    let sizes = input.table.block_sizes();
    let row = rows::cache_bytes_per_row::<T>();
    let threads = cx.resources.threads.get();
    let (digests, dictionary) = (
        input.fingerprints.reserved_bytes() + input.table.holds().header,
        input.dictionary.reserved_bytes(),
    );
    let before = BeforeCut {
        shape: needs::Shape {
            blocks: widen(input.fingerprints.blocks()),
            block: sizes,
            rows: input.rows,
            node_rows: input.table.node_rows(),
            rounding: needs::of_plan(memory.pages().rounding()),
            cache_rows: cx.tuning.cache_rows,
        },
        row,
        digests,
        reader: input.table.holds().header,
        scratch: input.fingerprints.scratch(),
        dictionary,
        tallies: needs::tallies_bytes(
            widen(input.fingerprints.blocks()),
            widen(threads.min(input.fingerprints.blocks())),
            &sizes,
        ),
        in_adjacency,
        working: input.dictionary.working(memory.pages().rounding())?,
    };
    let nodes = input.dictionary.len();
    cx.held.enter(Pass::Counting);
    let directed = cx.graph.directed;
    let events = cx.graph.duplicates == Duplicates::Events;
    let ends = rows::Ends::of(directed, in_adjacency, events);
    // The mapped rows are kept for the next passes when they take at most an eighth of
    // what is left: they are freed before the lists are finished, but the buckets
    // filled in memory live beside them.
    let cache = rows::Cache {
        rows: input.rows,
        counts: rows::ItemCounts::bytes_for(u64::from(nodes), ends),
    };
    let mut rows: Rows<'_, '_, E, D, T> = Rows::new(
        input,
        cx.graph,
        cx.progress,
        threads,
        cx.held,
        cx.tuning.cache_rows.then_some(cache),
    )?;
    let layouts = Layouts::of_outputs(columns, needs::most_rows(input.rows));
    let filled = fill_lists(&mut rows, nodes, ends, layouts, &before, cx)?;
    drop(rows);
    let (pass, isolates, spilled_bytes) = (filled.pass, filled.isolates, filled.spilled_bytes);
    let (regime, buckets) = (filled.layout().regime(), filled.layout().buckets());
    let resources = filled.resources;
    if !everygraph_core::stage::fault(24) {
        cx.held.enter(Pass::Finishing);
    }
    let mut writer = Writer::create(sink)?.within(cx.held.at(Held::Written));
    let written = par::with_threads(resources.threads, || {
        write_lists(filled, &mut writer, OUT, columns, cx)
    })??;
    Ok((
        writer,
        OutLists {
            pass,
            isolates,
            written,
            regime,
            buckets,
            spilled_bytes,
            resources,
        },
    ))
}

/// The keys of [`parameters`].
pub(crate) const PARAMETERS: [&str; 19] = [
    "directed",
    "self_loops",
    "duplicates",
    "ids",
    "source",
    "target",
    "weight",
    "time",
    "header",
    "positions",
    "time_unit",
    "comments",
    "skip_invalid",
    "leading_zeros_dropped",
    "node_id",
    "form",
    "node_types",
    "source_type",
    "target_type",
];

/// What [`copy_dictionary`] reserves: a piece of a section.
const DICTIONARY_COPY: usize = 64 << 10;

/// What [`copy_dictionary`] holds, of sections of at most `len` bytes.
fn copy_bytes(len: u64) -> u64 {
    widen(DICTIONARY_COPY) + writing_bytes(len)
}

/// Copies the sections of the dictionary into the container, a reserved piece at a time.
fn copy_dictionary<D: ByteSource, K: ByteSink>(
    dictionary: &Dictionary<'_, D>,
    writer: &mut Writer<K>,
    memory: &Memory,
) -> Result<(), BuildError> {
    const PIECE: usize = DICTIONARY_COPY;
    let _reservation = memory.reserve("dictionary copy", MemoryKind::Anonymous, widen(PIECE))?;
    let mut buf = vec![0_u8; PIECE];
    for (name, source) in dictionary.sections() {
        let mut section = writer.begin_section(&name, Kind::ID_DICTIONARY, None)?;
        let mut at = 0;
        while at < source.len() {
            let n = usize::try_from((source.len() - at).min(widen(PIECE))).expect("below PIECE");
            source
                .read_at(at, &mut buf[..n])
                .map_err(BuildError::scratch_read)?;
            section.write(&buf[..n])?;
            at += widen(n);
        }
        section.finish()?;
    }
    Ok(())
}
