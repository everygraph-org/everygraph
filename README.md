<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="design/system/mark/nest-dark.svg">
    <img src="design/system/mark/nest-light.svg" alt="" width="40" height="40" align="top">
  </picture>
  Everygraph
</h1>

**Every graph, every size, every machine.**

[![CI](https://github.com/everygraph-org/everygraph/actions/workflows/ci.yml/badge.svg?branch=dev)](https://github.com/everygraph-org/everygraph/actions/workflows/ci.yml?query=branch%3Adev)
[![Licence: Apache-2.0 or MIT](https://img.shields.io/badge/licence-Apache--2.0%20or%20MIT-6b6258)](#licence)
[![MSRV: Rust 1.101](https://img.shields.io/badge/MSRV-Rust%201.101-6b6258)](CONTRIBUTING.md#rust-version)
[![Status: early development](https://img.shields.io/badge/status-early%20development-6b6258)](#what-works-today)

Everygraph is one engine that turns a file of edges into a graph, analyzes it and draws a
map of it, on one computer, inside a memory budget it never exceeds. It is a Rust core and
one open file format, with a command line, Python and a map viewer on top. It aims at
graphs from thousands of edges to billions, with exact results, and with defaults that
hold on every kind of graph and every machine. You configure nothing; a memory budget is
optional.

> **Status: early development.** Nothing is released; everything on this page builds from
> source.

```python
import everygraph as eg

g = eg.read("facebook_combined.txt.gz")   # runs today
g.pagerank().top(10)                      # runs today
g.communities()                           # runs today
g.map().show()                            # not built yet (milestone F4)
```

## Three promises

1. **Open anything fast.** A file of edges becomes a graph you can analyze, and the
   engine says what it read.
2. **Never run out of memory.** The engine plans before it starts and stays inside the
   budget. When no plan fits, it refuses and names the smallest budget that would work.
3. **See it and trust it.** A zoomable map of the whole graph with exact numbers at every
   level, bit-identical across runs and thread counts, shareable as one static file.

[docs/DESIGN.md § 2](docs/DESIGN.md#2-the-product) says how each promise is measured.

## Install from the source

You need Rust 1.101 or newer, and Python 3.10 or newer for the module:

```sh
git clone https://github.com/everygraph-org/everygraph
cd everygraph
cargo install --locked --path crates/everygraph-cli
pip install ./crates/everygraph-py
```

## Quick start

Save these lines as `messages.csv`. Each one says who wrote to whom:

```csv
from,to
Ada,Bo
Ada,Cleo
Bo,Cleo
Bo,Dan
Cleo,Dan
Dan,Eva
Eva,Finn
Eva,Gus
Finn,Gus
Finn,Hana
Gus,Hana
```

On the command line:

```sh
everygraph ingest messages.csv
everygraph run pagerank messages.eg --top 3
everygraph run communities messages.eg --out communities.csv
everygraph info messages.eg
```

`ingest` writes the graph file `messages.eg` beside the input and says how it read each
column. `run` prints a table, or writes the whole result to the file that `--out` names:
Parquet, Arrow, CSV or JSON. The result stays in the graph file too, and the same call
reads it from there. `info` lists what the file holds.

In Python:

```python
import everygraph as eg

g = eg.read("messages.csv")
print(g.pagerank().top(3))
print(g.communities())
```

```text
┌──────┬──────────┬──────┐
│ node │ pagerank │ rank │
├──────┼──────────┼──────┤
│ Hana │   0.2276 │    1 │
│ Eva  │   0.1645 │    2 │
│ Gus  │   0.1608 │    3 │
└──────┴──────────┴──────┘
top 3 of 8 rows by pagerank
┌──────┬───────────┐
│ node │ community │
├──────┼───────────┤
│ Ada  │         0 │
│ Bo   │         0 │
│ Cleo │         0 │
│ Dan  │         0 │
│ Eva  │         1 │
│ Finn │         1 │
│ Gus  │         1 │
│ Hana │         1 │
└──────┴───────────┘
8 rows · in graph order
```

`.to_pandas()` and `.to_arrow()` give a result to other tools. `eg.open("messages.eg")`
opens the graph file that the command line wrote.

Your own file goes in the place of `messages.csv`: text with a row for each edge (CSV, TSV
or separated by spaces), plain or as `.gz` or `.zst`. `everygraph run --help` lists the
calculations, and `everygraph explain pagerank messages.eg` shows how much memory one
takes before it runs. The budget is `--memory 8GB` on the command line and `memory="8GB"`
in Python; without one the engine takes a default from the memory that the process may use.

## What works today

Today the command line and Python build a graph from a file and run whole-graph
operations. `everygraph run --help` lists them; this page does not, so it cannot go out
of date.

- **Command line:** `everygraph --help` lists the commands. They build a graph file
  (`.eg`) from a file of edges, run an operation on it, and inspect, export, verify and
  compact the file. A result prints as a table or goes to Parquet, Arrow, CSV or JSON.
- **Python:** `eg.read` builds a graph from a file of edges, and `eg.open` opens a `.eg`
  file. The operations are methods of the graph, and their results convert to Arrow and
  pandas. The package builds from source, as above.
- **The memory budget:** `--memory 8GB` on the command line, `memory="8GB"` in Python.
  Without one, the engine takes a default from the memory the process may use.
- **The plan:** every run is planned against the memory budget first;
  `everygraph explain NAME GRAPH` and `g.explain(...)` show the plan: what holds memory
  and how much, and how the edges are read. When no plan fits, the run is refused before
  it starts, with the smallest budget that would work.

This page quotes no measurement. Every measured number is quoted in
[docs/DESIGN.md](docs/DESIGN.md) or [docs/FINDINGS.md](docs/FINDINGS.md) beside its
result file under [bench/results/](bench/results/README.md).

## Not built yet

Not built yet: the map (milestone F4), communities on graphs larger than memory (F3),
installable packages and a Rust API (F5). Graphs past 2^32 nodes and ingests of 10^11
edges come after 0.1 (milestone 0.x · Scale). [docs/ROADMAP.md](docs/ROADMAP.md) has the
order; [docs/STATE.md](docs/STATE.md) has the current work.

![A map of com-Orkut, drawn by the lab prototype](docs/img/map-overview-orkut.png)

<sub>com-Orkut (3,072,441 nodes, 117,185,083 edges) in the lab prototype's viewer
(`9f0476a5d069:lab/e-map`). Each circle is a community. This is research code, not the product's
map.</sub>

## Build and test

```sh
cargo build
tools/gate.sh fast
```

`tools/gate.sh fast` runs the checks a push must pass. [CONTRIBUTING.md](CONTRIBUTING.md)
has the other checks, the coding rules and what the project asks of a change. Issues and
pull requests are welcome; there is no contributor licence agreement. The project is
developed by AI agents for one maintainer: [GOVERNANCE.md](GOVERNANCE.md) says who
decides and who answers for the work. Conduct follows the
[code of conduct](CODE_OF_CONDUCT.md). Report a vulnerability privately, as
[SECURITY.md](SECURITY.md) says.

## Where to look

- [docs/DESIGN.md](docs/DESIGN.md): the product, the architecture and the decisions,
  each with its evidence and its record under [docs/adr/](docs/adr/README.md).
- [docs/api-sketch.md](docs/api-sketch.md): the Python, Rust and command-line surface.
- [docs/spec/](docs/spec/): the file formats and the graph semantics.
- [docs/ROADMAP.md](docs/ROADMAP.md): the milestones, their order and the critical path.
- [docs/STATE.md](docs/STATE.md): where the work is now.

## Licence

Code is dual-licensed under [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your
option. Documentation and format specifications are under [CC BY 4.0](LICENSE-DOCS),
which lists the exact paths. Third-party files keep their own licences
([THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)). The format specifications are public
and versioned, and no feature will be held back for a paid edition.

**No telemetry.** Everygraph sends nothing anywhere unless you ask it to.
