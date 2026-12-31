// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The native module of the Python package, `everygraph._native` (`PyO3`, abi3;
//! ADR 0019). What lives here: graphs opened or built for Python (modules `graph`,
//! `read`), the operations of the registry as the package reads them (`operations`), each
//! planned and run on them with the interpreter released through one generic call
//! (`kernels`, through `everygraph_engine::planner` and `run::execute`), and results
//! handed over as Arrow C streams without copying their numeric columns (module
//! `table`).
//!
//! The Python package (`python/everygraph`) owns the public API: names, arguments and
//! their defaults, and exceptions (`docs/api-sketch.md` § 3). The text it prints comes
//! from the renderer the command line shares (module `text`). This module raises
//! `NativeError` with the class name and the fields of an error document
//! (`docs/ux-contract.md` § 6.1), which the package turns into its exception.

#![forbid(unsafe_code)]

mod error;
mod graph;
mod kernels;
mod operations;
mod read;
mod run;
mod source;
mod table;
mod text;

use pyo3::prelude::*;

/// The allocator of this module's Rust code, not of the Python process: large blocks go
/// back to the system when they are freed, and what it holds beyond the ledger is a fact
/// of each run (ADR 0031).
#[global_allocator]
static HEAP: everygraph_io::Heap = everygraph_io::Heap;

/// The module `everygraph._native`.
#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add("NativeError", m.py().get_type::<error::NativeError>())?;
    m.add_class::<graph::Graph>()?;
    m.add_class::<table::Table>()?;
    m.add_function(wrap_pyfunction!(graph::open, m)?)?;
    m.add_function(wrap_pyfunction!(operations::operations, m)?)?;
    m.add_function(wrap_pyfunction!(graph::process_budget, m)?)?;
    m.add_function(wrap_pyfunction!(read::read, m)?)?;
    m.add_function(wrap_pyfunction!(read::inspect, m)?)?;
    m.add_function(wrap_pyfunction!(read::is_separator, m)?)?;
    m.add_function(wrap_pyfunction!(read::are_missing, m)?)?;
    m.add_function(wrap_pyfunction!(read::are_node_types, m)?)?;
    m.add_function(wrap_pyfunction!(read::is_time_format, m)?)?;
    m.add_function(wrap_pyfunction!(machine_memory, m)?)?;
    m.add_function(wrap_pyfunction!(default_threads, m)?)?;
    m.add_function(wrap_pyfunction!(job_id, m)?)?;
    m.add_function(wrap_pyfunction!(text::plan_text, m)?)?;
    m.add_function(wrap_pyfunction!(text::needs_text, m)?)?;
    m.add_function(wrap_pyfunction!(text::long, m)?)?;
    m.add_function(wrap_pyfunction!(text::phase_line, m)?)?;
    m.add_function(wrap_pyfunction!(text::running, m)?)?;
    m.add_function(wrap_pyfunction!(text::redrawn, m)?)?;
    m.add_function(wrap_pyfunction!(text::stop_text, m)?)?;
    m.add_function(wrap_pyfunction!(text::error_text, m)?)?;
    m.add_function(wrap_pyfunction!(text::disk_read, m)?)?;
    m.add_function(wrap_pyfunction!(text::made_text, m)?)?;
    m.add_function(wrap_pyfunction!(text::message, m)?)?;
    m.add_function(wrap_pyfunction!(text::unkept, m)?)?;
    m.add_function(wrap_pyfunction!(text::budget_above_machine, m)?)?;
    m.add_function(wrap_pyfunction!(text::budget_on_machine, m)?)?;
    m.add_function(wrap_pyfunction!(text::nearest, m)?)?;
    m.add_function(wrap_pyfunction!(text::counted, m)?)?;
    m.add_function(wrap_pyfunction!(text::size, m)?)?;
    m.add_function(wrap_pyfunction!(text::format_of_file, m)?)?;
    m.add_function(wrap_pyfunction!(text::weighted_by, m)?)?;
    m.add_function(wrap_pyfunction!(text::duration, m)?)?;
    m.add_function(wrap_pyfunction!(text::parse_size, m)?)?;
    Ok(())
}

/// The memory the process may use in all and can take now, and the default budget of
/// the process from them on its default threads (`SystemMemory::default_budget`), in
/// bytes; `None` where the system reports no memory figure
/// (`everygraph_io::SystemMemoryProbe`).
#[pyfunction]
fn machine_memory() -> Option<(u64, u64, u64)> {
    use everygraph_core::MemoryProbe;
    let memory = everygraph_io::SystemMemoryProbe::new().probe().ok()?;
    let default = memory.default_budget(everygraph_io::physical_cores().get());
    Some((memory.total(), memory.available(), default))
}

/// The 16 hexadecimal digits that name a job: the one fingerprint of
/// `everygraph_ingest::native::job_id`.
#[pyfunction]
fn job_id(parts: Vec<String>) -> String {
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    everygraph_ingest::native::job_id(&parts)
}

/// The threads a call uses at most by default: the physical cores this process may use;
/// the planner may take fewer.
#[pyfunction]
fn default_threads() -> usize {
    everygraph_io::physical_cores().get()
}
