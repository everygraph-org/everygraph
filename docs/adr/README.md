# Architecture decision records

A record says one decision that the code or the plan rests on: what was decided, why, and what
would change it. This index is the only list of the decisions.

- **A record says what is true today.** When a decision changes, its record is written again in
  the same change as the code, and git keeps the old text. To build something else without that
  is a defect.
- **The number of a record never changes** and is never used again. A number that is not in the
  index belonged to a record whose content is now in another place.
- **A rule has one owner.** The bytes of a format are in `docs/spec/`. What a person sees or
  types is in the document that owns the subject: the head of `design/DECISIONS.md` lists them. A
  choice there that changes a decision here changes both.

## The form

```markdown
# ADR NNNN: what is decided

- **Status:** accepted
- **Open:** #N, what is not built or not measured yet

## Context
## Decision
## Why
## Consequences
## What would change it
```

- The status is `accepted`, or `proposed` while the decision is not in force. A `proposed` record
  has an `Open` line for what would settle it, and the part that nothing measured supports is
  not built before that issue reports.
- There is one `Open` line for each open issue that holds a part of the decision, and none when
  nothing is missing. A closed issue is not cited.
- **Why** has the few numbers that carry the decision, each with its graph, its threads and the
  word "exploratory" or "official". An official number names its result file. It also has what was
  tried and lost, one line each.
- **The full record of the exploratory numbers,** with every graph and condition, is in the text of
  the same record at commit `3ee50142d`: `git show 3ee50142d:docs/adr/FILE`. A record names another
  source only when it has one, as `COMMIT:PATH`.
- **What would change it** is a condition that somebody can measure or see.

`docs/tools/check_adrs.py` checks the form and this index.

## The decisions

### The guarantees: the budget and the same answer

| ADR | Decision | Status | Open |
|---|---|---|---|
| [0044](0044-two-guarantees.md) | **Two guarantees, and no promise of a speed:** a run stays within its memory, and the same question has the same answer; an algorithm with no repeatable form says so | accepted | #439 |
| [0035](0035-what-the-budget-covers.md) | **What the budget covers.** Every byte of the engine is counted; what the system holds for the process is in a reserve of two terms and a margin, checked by runs under a hard limit | accepted | #298, #525, #1028 |
| [0031](0031-planner-v2.md) | **The planner** counts memory exactly from what each stage declares, takes the obvious choice, names a budget that works when it refuses, and predicts no time | accepted | #448, #435, #434, #447, #464, #525 |
| [0047](0047-a-build-reserves-what-its-stages-declare.md) | **A stage of a build is a table of terms,** and the run holds memory only through a term: the plan sums the table, a ledger of the tests checks each term on small inputs, and only what is counted may refuse | proposed | #1226 |
| [0014](0014-deterministic-by-default.md) | **The same bits by default,** on any machine, thread count, budget and way to read the graph; a form that does not repeat only when the caller asks, or when no other exists, and always said | accepted | #54, #60, #93, #259 |
| [0030](0030-validation-matrix.md) | **A default enters only after the validation matrix** of graph families, sizes, budgets and machines; there are no numeric targets | accepted | #525, #434, #451, #114 |

### The graph file

| ADR | Decision | Status | Open |
|---|---|---|---|
| [0007](0007-eg-container.md) | **One `.eg` file for each graph,** of sections with a digest each; results are appended; a map is a file of its own | accepted | |
| [0027](0027-single-file-builds.md) | **A graph is one file at every moment.** A build keeps its parts in scratch space, and never makes a directory | accepted | |
| [0004](0004-compressed-adjacency-default.md) | **Lists are stored compressed, in lines of 48 nodes, and every operation runs on that form.** A raw copy is a cache in memory, never the file | accepted | #438, #525, #834, #840 |
| [0006](0006-in-adjacency.md) | **A directed graph stores its out-lists and its in-lists;** the undirected form of it is built when needed, not stored | accepted | #435, #439 |
| [0028](0028-pairs-and-events.md) | **The lists store each pair once, and its events stand beside it,** so that analysis does not pay for the history; the rules for a file that grows | accepted | #1037, #94, #111, #439 |
| [0003](0003-dense-u32-ids.md) | **Node ids are dense 32-bit numbers inside and can hold 64 bits outside;** an id is never used again | accepted | #114 |
| [0008](0008-id-dictionary.md) | **The identifiers of the user have a type.** Integers are found by a bitmap, all others by a minimal perfect hash | accepted | #439, #500, #752, #111 |
| [0009](0009-property-columns.md) | **Properties are Arrow columns.** One that a kernel reads lies beside the lists; the others stand once for each edge | accepted | #839, #834 |
| [0026](0026-ingest-rate-and-the-drive.md) | **A time to read a graph names the state of the drive;** when the writes do not fit in memory, the sustained rate is the one reported | accepted | #439 |
| [0005](0005-webgraph-files.md) | **WebGraph files are read by our own code,** in every package, and are never the storage | accepted | #720 |
| [0046](0046-files-read-and-written.md) | **Which files are read and written:** read where graphs live, written where a next step opens, and what a form cannot hold is said | accepted | #85, #1025, #1201, #1144, #720, #839 |

### How a run reads and works

| ADR | Decision | Status | Open |
|---|---|---|---|
| [0001](0001-rust-core.md) | **The core is Rust,** with no C or C++ library | accepted | |
| [0002](0002-portable-core.md) | **The core is portable by construction:** no file, thread or map of its own; builders count, then fill; every large allocation can fail | accepted | #613 |
| [0012](0012-edge-map-framework.md) | **A kernel is written once,** over one framework that reads lists from memory, a map, a stream or a view | accepted | #434 |
| [0034](0034-per-node-array.md) | **One type for every array of one value for each node,** reserved before it is allocated, with its placement | accepted | #114, #309, #613 |
| [0011](0011-execution-regimes.md) | **Three ways to run a graph:** in memory, streamed, mapped; the choice follows from bytes and never changes a result | accepted | #448, #434, #60, #585, #525 |
| [0013](0013-threads-per-kernel.md) | **A run takes the physical cores that the process may use,** and fewer on a small graph or a small budget | accepted | #1054, #438, #259 |
| [0010](0010-views-mask-or-materialize.md) | **A view is a mask or a graph of its own.** The planner chooses, and both give the same bits | accepted | #1037, #93 |

### Operations and results

| ADR | Decision | Status | Open |
|---|---|---|---|
| [0032](0032-operation-registry.md) | **An operation is one declaration beside its kernel.** The planner, Python, the command line and the checks are derived from it | accepted | #641 |
| [0033](0033-result-model.md) | **A result is named, typed columns over one of five domains,** known before the run, with a version for each operation | accepted | #1059, #114 |
| [0015](0015-leiden-visiting-order.md) | **How Leiden runs:** blocks of nodes in a drawn order, three iterations by default, never a community in two parts | accepted | #1134, #60, #455, #61, #259 |
| [0021](0021-queries-traversal-api.md) | **Questions on nodes are a traversal API with limits.** No engine of others goes inside; a small language of our own comes only after a trial | accepted | #840, #1043, #91, #110 |

### The map

| ADR | Decision | Status | Open |
|---|---|---|---|
| [0016](0016-two-community-outputs.md) | **The communities stay exact inside the tree of the map.** A region has at most 64 children on every graph, and one that has no groups is never cut | accepted | #1034, #1052, #456, #78 |
| [0017](0017-layout-disc-packing.md) | **The layout is nested discs at every size,** solved region by region and turned toward their links, with no option and no seed; distance between large regions means little | accepted | #1034, #1053 |
| [0018](0018-data-tiles.md) | **A map is one file of data tiles, with every link beside them** in arrays; no pixels, no empty tile, a builder that keeps to a budget | accepted | #722, #1034, #77, #74 |
| [0037](0037-what-a-map-says-of-its-data.md) | **A map says what its numbers count and where its parts come from:** exact named measures, any grouping, the view, layers from outside | accepted | #1037, #1126 |
| [0043](0043-what-a-tile-shows.md) | **From far, a region shows the name of its main node.** The least size of what is drawn is the only limit of a tile | accepted | #77 |
| [0040](0040-every-link-has-one-mark.md) | **Every link has one mark at every zoom:** a line, a band, inside a closed region, or counted as left out | accepted | #1145, #77 |
| [0041](0041-viewer-package.md) | **The viewer is one package with no runtime dependency,** in WebGL 2: its tools, browsers, checks, modules and order of drawing | accepted | #77, #1129 |
| [0024](0024-visual-system.md) | **One visual system, Vernier,** for the viewer, the documents, the notebook, the terminal and figures | accepted | #77 |

### Interfaces

| ADR | Decision | Status | Open |
|---|---|---|---|
| [0019](0019-python-pyo3-arrow.md) | **Python through PyO3 on the stable ABI,** two wheels for each platform, and results as Arrow without a copy | accepted | #83 |
| [0020](0020-networkx-backend.md) | **The NetworkX backend is a way in, not the product:** a package of its own, after 0.1, with the operations that both have, and one table of what differs | accepted | #86 |
| [0022](0022-browser-tier.md) | **The browser gets a build of the same core,** after 0.1, with and without threads | accepted | #108 |

### The product and the project

| ADR | Decision | Status | Open |
|---|---|---|---|
| [0038](0038-one-graph-model.md) | **One graph model:** nodes, pairs, events and columns; how each other kind of graph is expressed in it, and what is outside | accepted | #459 |
| [0039](0039-how-a-default-is-chosen.md) | **How a default is chosen when graphs disagree:** good for both, then the engine chooses, then the smaller harm, then an option | accepted | |
| [0036](0036-repositories.md) | **This repository holds the product as it is today.** Git is the archive; the site and the public measurements have repositories of their own | accepted | #100, #99 |
| [0045](0045-programs-to-download.md) | **The programs to download are those of the wheels, and they are not signed:** two ways to check them, and what a signature would take | accepted | #1125, #105 |
| [0023](0023-licence-and-open-specs.md) | **The code is Apache-2.0 OR MIT, and each file format has a published specification** | accepted | |
