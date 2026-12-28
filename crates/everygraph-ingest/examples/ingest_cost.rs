// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Takes a graph made here in, for `tools/check_ingest_cost.py`, which counts the
//! instructions: `ingest_cost integers|text|parquet ROWS`.
//!
//! `integers` and `text` build the graph of an edge list whose identifiers are that, on one
//! thread and in memory; `parquet` reads the columns of a file compressed with Snappy. The rows
//! are sorted by source, 8 of each, as in the lists that are published. Everything else is
//! done before the line that it prints.

#![forbid(unsafe_code)]
#![allow(
    clippy::print_stdout,
    clippy::disallowed_macros,
    clippy::disallowed_methods, // The arguments of a program, not a library's environment.
)]

use std::fmt::Write as _;
use std::hint::black_box;
use std::num::NonZeroUsize;
use std::sync::Arc;

use everygraph_core::{Memory, MemorySource};
use everygraph_ingest::build::{BuildError, BuildOptions, GraphOptions, Silent, build};
use everygraph_ingest::ids::{Keys, MemoryScratch};
use everygraph_ingest::parquet::{ParquetOptions, ParquetTable};
use everygraph_ingest::table::{EdgeTable as _, Say};
use everygraph_ingest::text::{TextOptions, TextReader};
use parquet::basic::Compression;
use parquet::data_type::Int64Type;
use parquet::file::properties::WriterProperties;
use parquet::file::writer::SerializedFileWriter;
use parquet::schema::parser::parse_message_type;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, input, rows] = &args[..] else {
        panic!("ingest_cost integers|text|parquet ROWS");
    };
    let rows: i64 = rows.parse().expect("a number of rows");
    let nodes = rows / 8;
    // The targets of a node are far from each other, and each list has some of the same.
    let edges = (0..rows).map(|row| (row / 8, row * 7_919 % nodes));
    let memory = Memory::unlimited();
    if input == "parquet" {
        let schema = parse_message_type("message t { required int64 a; required int64 b; }");
        let properties = WriterProperties::builder()
            .set_compression(Compression::SNAPPY)
            .set_dictionary_enabled(false);
        let schema = Arc::new(schema.expect("a schema"));
        let mut writer =
            SerializedFileWriter::new(Vec::new(), schema, Arc::new(properties.build()))
                .expect("a file");
        let mut group = writer.next_row_group().expect("a row group");
        let (sources, targets): (Vec<i64>, Vec<i64>) = edges.unzip();
        for values in [sources, targets] {
            let mut column = group.next_column().expect("a column").expect("two columns");
            let written = column.typed::<Int64Type>().write_batch(&values, None, None);
            written.expect("its values");
            column.close().expect("its end");
        }
        group.close().expect("its end");
        let source = MemorySource::new(writer.into_inner().expect("its bytes"));
        let options = ParquetOptions::default();
        let table = ParquetTable::open(vec![source], &options, &memory).expect("a table");
        println!("{rows}");
        let mut buffers = table.buffers(&memory);
        let mut sum = 0;
        for block in 0..table.blocks().expect("its blocks") {
            let read = table.read_block(block, &mut buffers, Say::Nothing, |edges| {
                for keys in [edges.source, edges.target] {
                    let Keys::Int(keys) = keys else {
                        unreachable!("integers");
                    };
                    sum += keys.iter().sum::<i64>();
                }
                Ok::<_, BuildError>(())
            });
            read.expect("its rows");
        }
        black_box(sum);
        return;
    }
    let name = if input == "text" { "user_" } else { "" };
    let text = edges.fold(String::new(), |mut text, (a, b)| {
        writeln!(text, "{name}{a}\t{name}{b}").expect("a line");
        text
    });
    let reader = TextReader::open_within(MemorySource::new(text), &TextOptions::default(), &memory)
        .expect("a table");
    let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    println!("{rows}");
    let sink = MemorySource::new(Vec::new());
    let built = build(&reader, &options, &memory, &MemoryScratch, sink, &Silent);
    black_box(built.expect("a graph").report());
}
