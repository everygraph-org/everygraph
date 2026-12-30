// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `everygraph` command (`docs/api-sketch.md` § 5, `docs/ux-contract.md`).
//!
//! What it owns: reading the command line (with `clap`, the operations derived from the
//! registry), choosing the rendering of each stream (ux-contract § 2.2), and printing
//! plans, progress, results, errors and exit statuses (§ 6.4). The work is done by the
//! library crates.

#![forbid(unsafe_code)]

mod args;
mod compact;
mod export;
mod facts;
mod failure;
mod graph;
mod info;
mod ingest;
mod machine;
mod map;
mod node_set;
mod open;
mod operations;
mod output;
mod plan;
mod progress;
mod render;
mod run;
mod stop;
mod table;
mod verify;

use std::ffi::OsString;
use std::process::ExitCode;

use args::Command;

/// The allocator of the command line and of the Python module: large blocks go back to
/// the system when they are freed, and what it holds beyond the ledger is a fact of each
/// run (ADR 0031).
#[global_allocator]
static HEAP: everygraph_io::Heap = everygraph_io::Heap;

/// The help of `everygraph`: `docs/api-sketch.md` § 5.3, with the commands of this
/// version.
const HELP: &str = concat!(
    "Everygraph ",
    env!("CARGO_PKG_VERSION"),
    " — ingest, analyze, query and map a graph on one machine.

Usage
  everygraph COMMAND [OPTIONS]

Commands
  ingest FILE           read a file of edges and build a graph (.eg) beside it
  run NAME GRAPH        analyze the whole graph: pagerank, components, …
  explain NAME GRAPH    how run NAME GRAPH would run, without running it
  query NAME GRAPH NODE...
                        ask about nodes: neighbors, khop, has-edge, …
  map GRAPH             build the map of a graph
  open GRAPH            show its map in your browser
  info GRAPH            what a graph file holds and what was computed so far
  export GRAPH          write the graph's edges in another format
  verify FILE           check that a graph file is intact
  compact FILE          reclaim the bytes of replaced results

Options
  --memory SIZE         the memory budget, for example 8GB
  --threads N           the most threads to use
  --json                print the result as JSON, with nothing around it
  --out FILE            write the result to a file, for example pr.parquet
  --overwrite           replace a file that is in the way
  -h, --help            this text; after a command, the help for that command
  --version             print the version
  --json-usage          every operation and its options, as JSON

Short forms: -o for --out, -m for --memory, -t for --threads.

Start here
  everygraph ingest FILE
"
);

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let json = args.iter().any(|a| a == "--json");
    let status = match args::parse(&args) {
        Err(failure) => failure.report(json),
        Ok(Err(status)) => status,
        Ok(Ok(command)) => match command {
            Command::Ingest(a) => ingest::main(&a),
            Command::Run(a) => run::main(&a.0),
            Command::Explain(a) => run::main(&a.0),
            Command::Query(a) => run::main(&a.0),
            Command::Map(a) => map::main(&a),
            Command::Open(a) => open::main(&a),
            Command::Info(a) => info::main(&a),
            Command::Export(a) => export::main(&a),
            Command::Verify(a) => verify::main(&a),
            Command::Compact(a) => compact::main(&a),
        },
    };
    ExitCode::from(status)
}
