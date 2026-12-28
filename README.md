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

Everygraph is an engine for the analysis and the visualization of graphs, on one computer. It
puts large graphs, of millions and billions of links, in the reach of anyone who has a
laptop, a workstation or one server: no cluster, and nothing to configure.

- **It uses the machine that you have.** The same call runs with 1 GB or with 1 TB of memory,
  on one core or on all of them, and gains from each. What does not fit in memory is read from
  the disk. It plans before it starts, and never takes more memory than you give it.
- **The same question has the same answer,** bit for bit: on any machine, with any number of
  threads, in memory or from the disk.
- **It is made to be fast.** Each calculation follows the best method known for it. The parts
  that all of them share are optimized once, for all. The aim is to stand beside the best tool
  for each calculation.
- **It takes any graph.** Social, web, road, payments, molecules; directed or not, with weights,
  times, text names and repeated links. No default is tuned for one kind.
- **It is an engine to build on.** An algorithm is a short program that says what happens to
  nodes and links. Memory, disk, threads and equal results are the work of the engine.
- **Its files are open formats.** `.eg` holds a graph with its columns and its results; `.egmap`
  holds its map. Both have a public specification that any program can follow.
- **It draws the graph too.** The map goes from the whole graph down to one node and its links,
  in a browser, from one file.
- **One engine, three ways in:** a Python module, a command line and Rust crates, with the
  same names and the same results.

> **Early development.** Nothing is released yet. The map, the Rust interface and the
> algorithms of one's own are not in the reach of a user yet: [what works
> today](#what-works-today) and [what comes next](#what-comes-next) say where each part is.
> What this page shows builds from the source and runs.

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
or separated by spaces), plain or as `.gz` or `.zst`, or Parquet. `everygraph run --help` lists the
calculations, and `everygraph explain pagerank messages.eg` shows how much memory one
takes before it runs. The budget is `--memory 8GB` on the command line and `memory="8GB"`
in Python; without one the engine takes a default from the memory that the process may use.

## What works today

- **Tables of edges become graphs:** text in any common form, plain or compressed, and
  Parquet, one file or a folder of them, with a table of nodes. Weights, times, text
  identifiers and repeated edges are kept.
- **Operations on the whole graph,** each with a plan that you can read before it runs
  (`everygraph explain`). `everygraph run --help` lists them.
- **Results** as a table, or as Parquet, Arrow, CSV and JSON; in Python, as Arrow and
  pandas. They stay in the graph file, and the same call reads them from there.
- **The memory budget,** on the command line and in Python, on graphs larger than the
  memory too.

## What comes next

The map in the command line and in Python, questions on single nodes and paths, communities
on graphs larger than the memory, the engine as a Rust library on which you write your own
algorithm, and packages that you install with one command. After them, more algorithms,
graphs that change, and graphs of a trillion links.
[docs/ROADMAP.md](docs/ROADMAP.md) has the whole plan and its order.

## Build and test

```sh
cargo build
tools/gate.sh fast
```

`tools/gate.sh fast` runs the checks a push must pass. [CONTRIBUTING.md](CONTRIBUTING.md)
has the other checks, the coding rules and what the project asks of a change. Issues and
pull requests are welcome; there is no contributor licence agreement.
[GOVERNANCE.md](GOVERNANCE.md) says who decides. Conduct follows the
[code of conduct](CODE_OF_CONDUCT.md). Report a vulnerability privately, as
[SECURITY.md](SECURITY.md) says.

## Where to look

- [docs/DESIGN.md](docs/DESIGN.md): what the product is for, what it guarantees, how it is made.
- [docs/api-sketch.md](docs/api-sketch.md): everything that you can type, in Python, on the
  command line and in Rust.
- [docs/spec/](docs/spec/): the file formats and the meaning of every result.
- [docs/adr/](docs/adr/README.md): each decision, with its reasons.
- [docs/ROADMAP.md](docs/ROADMAP.md): what is built, and in which order.

## Licence

Code is dual-licensed under [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your
option. Documentation and format specifications are under [CC BY 4.0](LICENSE-DOCS),
which lists the exact paths. Third-party files keep their own licences
([THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)). The format specifications are public
and versioned, and no feature will be held back for a paid edition.

**No telemetry.** Everygraph sends nothing anywhere unless you ask it to.
