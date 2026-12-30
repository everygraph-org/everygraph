// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What tests shrink or look at: the sizes of the text reader, of the Parquet reader and
//! of the build, so that small inputs cross every block, piece, bucket, spill and segment
//! boundary. Built only with the feature `test-hooks`, which only dev-dependencies
//! enable: no shipped build has it.

use std::num::NonZeroUsize;

use everygraph_core::{ByteSink, ByteSource, Memory, MemoryAccountant};
use everygraph_format::adjacency::AdjacencyIndex;

use crate::build::{self, BuildError, BuildOptions, Progress, Unfinished};
use crate::ids::{Dictionary, DictionaryError, Distinct, Scratch, Set};
use crate::parquet::{Files, ParquetError, ParquetOptions, ParquetTable};
use crate::table::EdgeTable;
use crate::text::{BlockBuffers, Failed, Reading, TextError, TextOptions, TextReader};

pub use crate::build::tuning::Tuning as BuildTuning;
pub use crate::parquet::Tuning as ParquetTuning;
pub use crate::text::tuning::Tuning as TextTuning;

/// The sizes of a product build.
pub const BUILD_TUNING: BuildTuning = build::tuning::TUNING;

/// The sizes of the product's text reader.
pub const TEXT_TUNING: TextTuning = crate::text::tuning::TUNING;

/// [`TextReader::open_within`] with other sizes, in no budget.
///
/// # Errors
///
/// As [`TextReader::open_within`].
pub fn open_tuned<S: ByteSource + Sync>(
    source: S,
    options: &TextOptions,
    tuning: TextTuning,
) -> Result<TextReader<S>, TextError> {
    TextReader::open_tuned(source, options, tuning, &Memory::unlimited())
}

/// [`TextReader::open_within`] with blocks of `chunk` bytes, lines of at most `chunk` bytes
/// (256 at least) and pieces of three rows, in no budget.
///
/// # Errors
///
/// As [`TextReader::open_within`].
pub fn open_with_chunk<S: ByteSource + Sync>(
    source: S,
    options: &TextOptions,
    chunk: usize,
) -> Result<TextReader<S>, TextError> {
    TextReader::open_with_chunk(source, options, chunk)
}

/// `reader`, with every row left to the general parser: what the rows read 8 bytes at a time
/// are compared with.
#[must_use]
pub fn without_fast_rows<S: ByteSource + Sync>(reader: TextReader<S>) -> TextReader<S> {
    reader.without_fast_rows()
}

/// Opens the text `source` by the call of each table that it may be, where a refusal or a note has
/// one: that table is read, and the text leaves nothing open. How many there are.
///
/// # Errors
///
/// The first call that does not give its table, and what it gives.
pub fn each_reading_is_read<S: ByteSource + Sync + Clone>(
    source: &S,
    options: &TextOptions,
    memory: &Memory,
) -> Result<usize, String> {
    let open = |options: &TextOptions| TextReader::open_within(source.clone(), options, memory);
    let others = |failed: Failed| {
        let tables = TextReader::others(source, options, memory, failed);
        tables.unwrap_or_default().readings
    };
    let readings: Vec<Reading> = match open(options) {
        Ok(reader) => {
            let other = reader.layout().other.as_deref().cloned();
            let later = [Failed::Rows, Failed::EveryRow, Failed::LateValue];
            other
                .into_iter()
                .chain(later.into_iter().flat_map(others))
                .collect()
        }
        Err(TextError::Open(open)) => {
            let twice = |at: usize| {
                let mut before = open.readings[..at].iter();
                before.any(|other| other.call == open.readings[at].call)
            };
            if let Some(at) = (0..open.readings.len()).find(|&at| twice(at)) {
                return Err(format!(
                    "the call of {:?} is there twice",
                    open.readings[at]
                ));
            }
            open.readings
        }
        Err(TextError::InBrackets { readings, .. }) => readings,
        Err(_) => others(Failed::First),
    };
    for reading in &readings {
        match open(&reading.call.on(options)) {
            Ok(then) => {
                let layout = then.layout();
                let ends = [layout.source, layout.target];
                if ends != reading.ends || layout.other.is_some() {
                    let other = &layout.other;
                    return Err(format!(
                        "{reading:?} gives the ends {ends:?}, and {other:?}"
                    ));
                }
            }
            // The form of its values is another question.
            Err(
                TextError::Budget(_)
                | TextError::FractionOfTime { .. }
                | TextError::OtherDates { .. }
                | TextError::UnitOfDates { .. }
                | TextError::UnclearNumbers { .. },
            ) => {}
            Err(e) => return Err(format!("{reading:?} is refused: {e}")),
        }
    }
    Ok(readings.len())
}

/// Bytes `buffers` hold, with the room reserved.
#[must_use]
pub fn block_buffer_bytes(buffers: &BlockBuffers) -> u64 {
    buffers.held()
}

/// [`build::build`] with other sizes.
///
/// # Errors
///
/// As [`build::build`].
pub fn build_tuned<E, Sc, K>(
    table: &E,
    options: &BuildOptions,
    memory: &Memory,
    scratch: &Sc,
    sink: K,
    progress: &dyn Progress,
    tuning: &BuildTuning,
) -> Result<Unfinished<K>, BuildError>
where
    E: EdgeTable,
    Sc: Scratch,
    K: ByteSink + Send + Sync,
{
    build::build_tuned(table, options, memory, scratch, sink, progress, tuning)
}

/// [`build::add_in_adjacency`] with other sizes.
///
/// # Errors
///
/// As [`build::add_in_adjacency`].
pub fn add_tuned<K, Sc>(
    sink: K,
    memory: &Memory,
    scratch: &Sc,
    threads: NonZeroUsize,
    progress: &dyn Progress,
    tuning: &BuildTuning,
) -> Result<(K, bool), BuildError>
where
    K: ByteSink + Send + Sync,
    Sc: Scratch,
{
    build::transpose::add_tuned(sink, memory, scratch, threads, progress, tuning)
}

/// The blocks of out-lists the transposition reads at once, at least `block_entries`
/// entries each: the first node of each, and the end.
#[must_use]
pub fn transpose_blocks(index: &AdjacencyIndex, block_entries: u64) -> Vec<u32> {
    build::transpose::block_starts(index, block_entries)
}

/// [`ParquetTable::open`] with other sizes.
///
/// # Errors
///
/// As [`ParquetTable::open`].
pub fn open_parquet_tuned<F: Files>(
    files: F,
    options: &ParquetOptions,
    tuning: ParquetTuning,
    memory: &Memory,
) -> Result<ParquetTable<F>, ParquetError> {
    ParquetTable::open_tuned(files, options, tuning, memory)
}

/// The dictionary of a graph whose types of node are `names`, each with its set of `sets`: a build
/// makes one of two types at most.
///
/// # Errors
///
/// The budget does not hold it, `scratch` cannot be written, or there are too many nodes.
pub fn dictionary_of<'a, Sc: Scratch>(
    names: &[String],
    sets: Vec<Set<'a, Sc::Source>>,
    accountant: &'a dyn MemoryAccountant,
    scratch: &Sc,
) -> Result<Dictionary<'a, Sc::Source>, DictionaryError> {
    Dictionary::of_sets(names, sets, accountant, scratch)
}

/// The runs that the workers of the distinct-key pass spilled before `distinct`: one each
/// time a table reached its share of the budget, and one for what each held at the end.
///
/// # Errors
///
/// A run's index could not be read back.
pub fn spilled_runs<Sc: Scratch>(distinct: &Distinct<'_, Sc>) -> Result<u64, DictionaryError> {
    distinct.spilled_runs()
}

/// The halves of the hash a dictionary gives a normalized key with seed `seed`:
/// `(hi, lo)`. Tests choose keys against it.
#[must_use]
pub fn key_hash(key: &[u8], seed: u64) -> (u64, u64) {
    let h = crate::ids::hash::KeyHash::of(key, seed);
    (h.hi, h.lo)
}

/// What both readers reserve for a zstd decoder of a frame of at most `compressed` bytes
/// whose window keeps `history` bytes.
#[must_use]
pub fn zstd_decoder(history: u64, compressed: u64) -> u64 {
    crate::zstd::decoder_bytes(history, compressed)
}
