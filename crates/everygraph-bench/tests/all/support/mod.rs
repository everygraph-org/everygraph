// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Helpers shared by the integration tests.

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use everygraph_core::{Budget, Memory, MemorySource};
use everygraph_format::container::Provenance;
use everygraph_ingest::build::{BuildOptions, GraphOptions, Silent};
use everygraph_ingest::hooks::{BUILD_TUNING, build_tuned};
use everygraph_ingest::ids::MemoryScratch;
use everygraph_ingest::text::{TextOptions, TextReader};

/// A graph file of `edges`, built as `everygraph ingest` builds one.
pub fn graph_file(dir: &Path, name: &str, edges: &[(u32, u32)], graph: GraphOptions) -> PathBuf {
    let text: String = edges.iter().map(|(u, v)| format!("{u}\t{v}\n")).collect();
    let memory = Memory::from(Arc::new(Budget::new(1 << 30)));
    let reader = TextReader::open_within(
        MemorySource::new(text.into_bytes()),
        &TextOptions::default(),
        &Memory::unlimited(),
    )
    .expect("text");
    let options = BuildOptions::new(graph, NonZeroUsize::new(2).expect("2"));
    let built = build_tuned(
        &reader,
        &options,
        &memory,
        &MemoryScratch,
        MemorySource::new(Vec::new()),
        &Silent,
        &BUILD_TUNING,
    )
    .expect("build");
    let (sink, _) = built.commit(Provenance::default()).expect("commit");
    let path = dir.join(format!("{name}.eg"));
    std::fs::write(&path, sink.into_inner()).expect("write");
    path
}
