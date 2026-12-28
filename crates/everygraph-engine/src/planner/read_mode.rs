// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Where a run finds its graph's data part, and how it reads it: the page cache beside the
//! run (M of ADR 0031, step 2), the read mode, and what the run reads again.

use everygraph_core::{
    FileBytes, NoDirect, PROCESS_RESERVE, ReadMode, SystemMemory, reserve, widen,
};
use everygraph_kernels::operation::Times;

use super::{GraphFacts, Machine, Plan, Regime, Stored};

/// Where an in-memory plan finds its graph's data part in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Resident {
    /// In the budget beside the holders, or in memory already: the raw copy, a graph that
    /// was never written. Also where the system reports no memory figure, for which the
    /// budget stands for that memory, and the value of the other regimes.
    Budget,
    /// The page cache holds it, and can keep it beside the run.
    Cached,
    /// The page cache can keep it: it could use this many bytes beside the run (M).
    Kept(u64),
}

/// Why a plan reads its edges in its read mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadWhy {
    /// Not a stream of a graph file: through its memory map.
    Map,
    /// Not a stream of a graph file: from memory.
    Memory,
    /// The caller forced it.
    Forced,
    /// The page cache holds this many bytes of the edges, and can keep the rest only with
    /// them.
    Cached(u64),
    /// The page cache can keep the edges: it could use this many bytes beside the run.
    Fits(u64),
    /// It cannot: it could use this many bytes beside the run, what it holds of the
    /// edges included.
    TooSmall(u64),
    /// The memory free does not ask for a direct read, and the budget does: it lacks
    /// this many bytes of a stream that reads through the page cache.
    Budget(u64),
    /// The memory free is not known.
    Unknown,
    /// Direct reads were chosen, and cannot be.
    NoDirect(NoDirect),
}

/// What a run on the map reads again, because the page cache cannot keep the edges beside
/// it ([`Plan::read_again`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadAgain {
    /// The bytes that the run holds: until its next count, when one is ahead.
    pub holds: u64,
    /// The bytes of the edges in the graph file that it reads: a run on a directed graph may
    /// read its in-lists alone.
    pub edges: u64,
    /// The bytes that the page cache could use for them beside the run (M).
    pub free: u64,
    /// The bytes of memory that must be free besides, so that it reads them once.
    pub missing: u64,
    /// The passes that the run makes over them; `None` when the structure of the graph sets
    /// their number.
    pub passes: Option<Passes>,
}

/// The passes of a run over the edges in its graph file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Passes {
    /// The fewest.
    pub low: u64,
    /// The most.
    pub high: u64,
    /// The bytes that the most of them read.
    pub bytes: u64,
}

impl Plan {
    /// What the run reads again of its graph file, when it reads it through the map more
    /// than once and the page cache cannot keep the edges beside it. It follows the memory
    /// free and never the budget: the pages of the file are not in the budget (ADR 0035,
    /// decision 9). A stream reads the edges at each pass by its plan. `None` too when the
    /// system reports no memory figure, and when so little is missing that a second reading of
    /// the memory free could find it: once the bytes that a plan named are free, the next plan
    /// has nothing to say.
    #[must_use]
    pub fn read_again(&self) -> Option<ReadAgain> {
        let file = self.cost.file();
        let edges = file.lists[0].saturating_add(file.lists[1]);
        let passes = match (file.passes, file.most) {
            (Times::Between(low, high), Some(bytes)) => Some(Passes { low, high, bytes }),
            _ => None,
        };
        let once = passes.is_some_and(|p| p.bytes <= edges);
        if self.regime != Regime::Mapped || self.graph.in_memory || self.graph.kept || once {
            return None;
        }
        let holds = self.counting_bytes();
        let elsewhere = self.request.elsewhere;
        let free = page_cache(self.machine.memory, elsewhere, holds)?;
        let needs = elsewhere.saturating_add(holds).saturating_add(edges);
        let missing = needs.saturating_sub(self.machine.memory?.available());
        (missing > readings_apart(&self.machine, &self.graph)).then_some(ReadAgain {
            holds,
            edges,
            free,
            missing,
            passes,
        })
    }
}

/// The most that two readings of the memory free on `machine` differ by when no more is held,
/// for a plan over the file of `graph`. A control group's is its limit less its usage, the file
/// pages left out, and Linux counts both by processor:
///
/// - It adds to the usage a batch of 64 pages at a time (`MEMCG_CHARGE_BATCH`), which a
///   processor then takes its pages from.
/// - A file page is in the usage at once, and in the count of the file pages later: a processor
///   keeps up to a batch of them to itself, and a reader leaves out what the others told until
///   that is a batch for each processor.
/// - The page cache's index of the file is in the usage and is no file page (the last term of
///   [`reserve`]).
fn readings_apart(machine: &Machine, graph: &GraphFacts) -> u64 {
    const BATCHES: u64 = 3;
    const PAGES: u64 = 64;
    let of_processors = widen(machine.hardware_threads.get())
        .saturating_mul(BATCHES * PAGES)
        .saturating_mul(machine.pages.page);
    let cached = FileBytes {
        mapped: 0,
        cached: graph.bytes,
    };
    of_processors.saturating_add(reserve(0, cached, 0) - PROCESS_RESERVE)
}

/// How a plan that does not stream a graph file reads its edges: in place, through the
/// file's map, or from memory when the graph was never written.
pub(super) fn in_place(graph: &GraphFacts) -> (ReadMode, ReadWhy) {
    if graph.in_memory {
        (ReadMode::Mapped, ReadWhy::Memory)
    } else {
        (ReadMode::Mapped, ReadWhy::Map)
    }
}

/// The read mode of a stream of the data part of a graph file, `data` bytes, which
/// offers `stored`, and why (module documentation). `free` is what the page cache could
/// use beside the stream that reads through it ([`page_cache`]), and `lacks` what the
/// budget lacks of that stream where no plan fits on the fewest threads, else 0. Data the
/// page cache holds, or can keep beside what it holds, is read direct only when `lacks`
/// is more than 0: the reserve of a direct stream counts no index of the data part
/// ([`files`]), so the smallest budget of a stream does not follow the memory free (ADR
/// 0035, decision 7). A few pages the page cache holds (the read-ahead of opening the
/// file's index) do not decide.
pub(super) fn read_mode(
    stored: Stored,
    data: u64,
    forced: Option<ReadMode>,
    free: Option<u64>,
    lacks: u64,
) -> (ReadMode, ReadWhy) {
    let cached = stored.cached.unwrap_or(0).min(data);
    let chosen = match (forced, free) {
        (Some(mode), _) => (mode, ReadWhy::Forced),
        (None, Some(free)) if cached < data && free < data => {
            (ReadMode::Direct, ReadWhy::TooSmall(free))
        }
        _ if lacks > 0 => (ReadMode::Direct, ReadWhy::Budget(lacks)),
        _ if cached >= data => (ReadMode::Buffered, ReadWhy::Cached(cached)),
        (None, None) => (ReadMode::Buffered, ReadWhy::Unknown),
        (None, Some(free)) if cached > 0 && free - cached < data => {
            (ReadMode::Buffered, ReadWhy::Cached(cached))
        }
        (None, Some(free)) => (ReadMode::Buffered, ReadWhy::Fits(free)),
    };
    match (chosen, stored.direct) {
        ((ReadMode::Direct, _), Err(no)) => (ReadMode::Buffered, ReadWhy::NoDirect(no)),
        _ => chosen,
    }
}

/// The bytes of `graph`'s file that a plan holds through the system when it reads the
/// data part in `mode`, as the reserve counts them (P-21). A plan reads the file through
/// its map: every plan but a stream of a graph file, and a stream forced to the map. A
/// stream does not read the data part through the map, so it holds page tables for the
/// rest of the file alone. Its positional reads go through the page cache, which then
/// keeps an index of the whole file, or direct, and then of the rest alone.
///
/// A plan that serves a kept result reads no edges: it holds the rest of the file, and
/// the index of the `result` bytes it reads, which a file read again for the results
/// committed since it was opened serves through the page cache. A graph that was never
/// written is memory of the process, not a file: it has page tables and no index.
pub(super) fn files(graph: &GraphFacts, mode: ReadMode, result: u64) -> FileBytes {
    let rest = graph.bytes.saturating_sub(graph.data_bytes);
    if graph.in_memory {
        return FileBytes {
            mapped: graph.bytes,
            cached: 0,
        };
    }
    if graph.kept {
        return FileBytes {
            mapped: rest,
            cached: rest.saturating_add(result),
        };
    }
    match mode {
        ReadMode::Mapped => FileBytes::mapped(graph.bytes),
        ReadMode::Buffered => FileBytes {
            mapped: rest,
            cached: graph.bytes,
        },
        ReadMode::Direct => FileBytes::mapped(rest),
    }
}

/// M of ADR 0031, step 2: the memory the operating system could give the page cache
/// beside a run whose plan's peak is `peak`, while the process's ledger holds `elsewhere`
/// for other calls; `None` when the system reports no memory figure. It is the memory
/// available now ([`SystemMemory::available`]): the smaller of the machine's (Linux
/// `MemAvailable`, Windows' available physical memory) and what a limit leaves. Each
/// counts the page cache that the system can reclaim, the bytes of the data part it holds
/// among them, exactly once: `MemAvailable` counts it, a control group's figure leaves its
/// file pages out of the usage (`everygraph_io::SystemMemoryProbe`), and a job object's
/// commit charge holds none. Pages charged to another control group are not counted,
/// which can only choose a stream where the map would have fitted. Under a limit equal to
/// the budget, M is what the budget leaves beside the plan.
pub(super) fn page_cache(memory: Option<SystemMemory>, elsewhere: u64, peak: u64) -> Option<u64> {
    Some(
        memory?
            .available()
            .saturating_sub(elsewhere.saturating_add(peak)),
    )
}
