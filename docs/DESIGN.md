# Everygraph: the product and its architecture

What Everygraph is for, what it guarantees, and how it is made. Each decision has its record in
[adr/](adr/README.md); the formats and the meaning of every result are in [spec/](spec/); what
a person types and reads is in [api-sketch.md](api-sketch.md) and
[ux-contract.md](ux-contract.md); the order of the work is in [ROADMAP.md](ROADMAP.md).

## 1. The goal

**Whoever has a graph can study it and see it, whatever its size, on the computer that they
have.**

Today a large graph asks for a choice. The tools that are easy stop at a certain size. The tools
that go further need a cluster, a server or a specialist. To prepare, study and look at one
graph, people chain several of them, convert the data at each step, and leave most of the machine
unused. Everygraph does the whole way in one place, from a file of links to an answer and from
the answer to a map: an engine, two open file formats and a map viewer, used from Python, from
the command line and from Rust.

### The eight parts of the product

They have the same weight. None is an addition to the others, and the work on one does not put
another aside.

| | What it means | Where it is decided |
|---|---|---|
| **Your machine is enough** | The same program runs on a laptop and on a large server, with little memory or much, on one core or on all, and uses well what it finds. A graph larger than the memory is read from the disk | [ADR 0031](adr/0031-planner-v2.md), [ADR 0035](adr/0035-what-the-budget-covers.md) |
| **The same question has the same answer** | Bit for bit, whatever the machine, the threads, the budget and the place of the data; for the same rows in the same order where the identifiers are text ([ADR 0008](adr/0008-id-dictionary.md)) | [ADR 0014](adr/0014-deterministic-by-default.md), [spec/numerics.md](spec/numerics.md) |
| **It is made to be fast** | The parts that all calculations share are optimized once, for all. The aim is to stand beside the best tool of each field, calculation by calculation, at equal work and equal results, measured in public | [ADR 0030](adr/0030-validation-matrix.md), [`bench/`](../bench/README.md) |
| **Every kind of graph is welcome** | Every family, size and shape; directed or not; weights, types, times and columns on nodes and links. Links count as much as nodes | [ADR 0028](adr/0028-pairs-and-events.md), [ADR 0039](adr/0039-how-a-default-is-chosen.md) |
| **You can build on it** | The engine is useful by itself. An algorithm on top of it is a short program that says what happens to nodes and links; memory, disk, threads and the order of the sums are the work of the engine | [ADR 0012](adr/0012-edge-map-framework.md), [ADR 0032](adr/0032-operation-registry.md) |
| **Its files are open** | `.eg` for the graph, `.egmap` for the map: one file each, with a public and versioned specification that other programs can read and write | [spec/](spec/) |
| **You see the whole graph** | A map from all of it down to one node, where every link has a mark and every number is exact; pictures for a page; a viewer that other pages can embed | [ADR 0040](adr/0040-every-link-has-one-mark.md), [ADR 0041](adr/0041-viewer-package.md) |
| **Python, the terminal or Rust** | A Python module, a command line and Rust crates, over the same engine, with the same names, plans, messages and results | [api-sketch.md](api-sketch.md), [ux-contract.md](ux-contract.md) |

Two of them are **guarantees**, because the others lean on them
([ADR 0044](adr/0044-two-guarantees.md)). Every part keeps the first, with no exception, and the
second but for what says that it does not:

1. **It stays within the memory you give it.** The engine plans before it starts. When no plan
   fits, it refuses before any work and names a budget that works, the smallest one where it is
   known before the work. A run is never refused for being slow: it says so before it starts.
2. **The same question has the same answer.** An algorithm that has no form that repeats, and a
   faster form that the caller asks for, say so in their help and in their result.

### The principles, in order

When two of them pull apart, the first wins.

1. **Exact.** A result is exact, or says by how much it is not. No approximation without a
   name.
2. **Inside the memory.** Speed is never bought with memory that was not given.
3. **It finishes.** A slow answer is better than none. What is computed is kept.
4. **It says what it does:** what it read, what it plans, where it is, why it stopped, and
   what to do next.
5. **Fast and light.** The least work for the answer: the shared pieces first, because
   every operation gains from them.
6. **Nothing to configure.** The engine takes the choices, from counts of the graph and of
   the machine. An option exists when it changes what the result means, or when the
   user knows something that the engine cannot ([ADR 0039](adr/0039-how-a-default-is-chosen.md)).

**Every graph, every size, every machine.** No choice rests on one family of graphs or on one
computer: a default holds on social, web, road, citation, bipartite and random graphs, from
ten links to billions and, as the plan goes on, to a trillion, on Linux, macOS and Windows
([ADR 0030](adr/0030-validation-matrix.md)).

### Who it is for

| Who | What they want | How they use it |
|---|---|---|
| A data scientist or a researcher | the structure of a graph inside a notebook, with no cluster | Python |
| An analyst | a file opened, understood and shared | the command line and the map |
| Who studies very large graphs | scale, and results that others can repeat | the command line, scripts |
| A developer | a graph or a map inside another program | the Rust crates, the file formats, the viewer |
| Who invents an algorithm | to write the idea, and have it run on any size at full speed | the engine, from Rust |
| An AI agent | exact answers about a graph that no context holds | the command line with `--json`, an MCP server later (#109) |

Ten stories in [api-sketch.md](api-sketch.md) § 1 say what each of them does, step by step.

### What it is not

A transactional database, a distributed system, a framework for neural networks, a hosted
service, or an editor of figures. It reads from and writes to the tools that are.

No tool that we know gives the eight together. One of them alone is not the reason to choose
Everygraph.

## 2. How it is made

```
     command line        Python        Rust              (later: browser, MCP, GQL)
          └────────────────┬─────────────┘
                 OPERATION REGISTRY       one entry for each operation: parameters,
                           │              result columns, memory, counted work, run
                           ▼
   call and budget ──►  PLANNER  ◄──  counts of the graph (in its file)
                           │          and what the system says of the machine
                           │  a plan that a person can read (`explain`)
                           ▼
                        RUN ─── reserves in ───►  MEMORY LEDGER   one for each process
                           │
              SHARED PIECES       per-node arrays, frontiers, buckets, balanced splits,
                           │      exact sums, sorted intersections
                           ▼
                     LISTS OF THE GRAPH       in memory, mapped, or streamed from the disk
                           │
                     FORMATS       .eg: the graph, its columns, its results
                                   .egmap: the map
```

**One rule holds it together:** every physical choice changes time and bytes, never the
result. Threads, budget, order of the reads and place of the data are free, because work is
cut by counts of the graph alone and sums do not depend on their order
([ADR 0014](adr/0014-deterministic-by-default.md), [spec/numerics.md](spec/numerics.md)).

- **An operation is one declaration and its kernel** ([ADR 0032](adr/0032-operation-registry.md)).
  The command line, Python, the help, the planner and the tests of the two guarantees read the
  declaration. An operation that needs more shows a defect of the engine.
- **The planner decides from bytes, not from seconds** ([ADR 0031](adr/0031-planner-v2.md)).
  Each operation declares what it holds, stage by stage. If the graph and the work fit, they
  stay in memory; else the lists are streamed. There are no constants of a machine, no profile
  to calibrate and no prediction of time.
- **The ledger is the guarantee** ([ADR 0035](adr/0035-what-the-budget-covers.md)). Every large
  buffer is reserved before it is allocated, for every graph and every call of the process.
  What the system holds for the process is covered by a reserve. The systems on which this
  is verified are a table of [ux-contract.md](ux-contract.md) (P-21).
- **A kernel is written once** ([ADR 0012](adr/0012-edge-map-framework.md)). It asks for the
  lists of the nodes and does not know where they are: in memory, in a mapped file, on the
  disk, or in a part of the graph.
- **Lists are stored compressed** ([ADR 0004](adr/0004-compressed-adjacency-default.md)): smaller on the disk, faster to read, with the place of each
  list found at once.
- **A graph is one file** ([ADR 0007](adr/0007-eg-container.md)): lists, identifiers, columns and
  the results computed on it, each with what it was computed from. A crash never damages
  what the file held.
- **A damaged file gives an error, and never a number** ([ADR 0004](adr/0004-compressed-adjacency-default.md),
  [spec/eg-container.md](spec/eg-container.md) § 7). Each block of 4 KiB is checked the first
  time that a run reads it, against the value written with it. The run then ends, names the part
  that is damaged and keeps nothing.
  - *It finds* every change since the block was written, by a disk, a network, a copy or another
    program, whatever its size, but for a chance of 2^-64 for each changed block.
  - *It does not find* a change before the block was written, in the input or in the scratch files
    of a build; a change after the check, in memory, in a mapped file that another program writes,
    or on a drive that the run reads again; and a file that someone changed on purpose, with its
    values.
- **The map is made by the same engine:** communities, regions inside regions, a place for each
  region and node, and one file that any static host serves
  ([ADR 0016](adr/0016-two-community-outputs.md), [ADR 0018](adr/0018-data-tiles.md),
  [ADR 0040](adr/0040-every-link-has-one-mark.md)). The viewer is a package of its own
  ([ADR 0041](adr/0041-viewer-package.md)).

### The crates

| Crate | What it owns |
|---|---|
| `everygraph-core` | types, the memory ledger, threads, sources of bytes; no file system, no clock: it runs in a browser too |
| `everygraph-io` | files, mapped files, direct reads, what the system says |
| `everygraph-format` | the bytes of `.eg`: lists, columns, results |
| `everygraph-ingest` | from a table of edges to a graph |
| `everygraph-kernels` | the shared pieces and the kernels written on them |
| `everygraph-community` | communities, their hierarchy, the tree of the map |
| `everygraph-query` | questions on nodes and parts |
| `everygraph-map` | places, tiles, the `.egmap` file |
| `everygraph-engine` | the registry, the planner, the run |
| `everygraph-host` | what the command line and Python share on a real system |
| `everygraph-cli`, `everygraph-py` | the two ways in |
| `viewer/` | the map in a browser, in TypeScript |

The others are for development and are never shipped: `-oracle` (answers computed in another way),
`-determinism` and `-memtest` (the two guarantees), `-fixtures`, `-bench`.

## 3. The limits of today

What the design does not reach yet. Each has the issue that changes it.

- **An algorithm of one's own** is written inside the repository only: the Rust interface that a
  program can use, and extend, is not public yet (#723).
- **The map is not in the command line or in Python** (#722, #1033). The places, the tiles and the
  viewer exist and are tested.
- **Communities need the graph in memory.** From the disk, the first of the smaller graphs that
  they build reads the file tens to hundreds of times (#60).
- **BFS, shortest paths and k-core from the disk** read more than the part that they need (#448).
- **The ingest is the slowest part** next to the best loaders (#439).
- **Questions on nodes and on parts of a graph** are written and not reachable yet (#840, #1037).
- **More than 2^32 nodes, and graphs of 10^11 edges,** do not fit the ids and the disk that a build
  takes today (#114, #500).
- **A graph does not change:** new data means a new build (#111).
- **Most measurements come from one computer.** The guarantees are checked on Linux, macOS and
  Windows; the speed is not (#100).
