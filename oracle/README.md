# The correctness oracle

Everygraph computes one answer through many paths: in memory, mapped or streamed; from raw or
compressed storage; on one thread or many; natively or in WebAssembly. The oracle checks that
every path gives the right answer, and that all give the same one.

| Where | What |
|---|---|
| [`crates/everygraph-oracle`](../crates/everygraph-oracle), Rust, never published | Generators, the corpus, the exchange form, the analytic graph, in-process references, comparators, invariants, relations, the trait `KernelUnderTest` and its harness, a toy kernel with seeded bugs, golden files, LDBC Graphalytics, the command `everygraph-oracle` |
| `oracle/`, Python, locked by `uv` | Reference runners on NetworkX 3.7, python-igraph 1.0.0 and scipy 1.18.1 (`oracle-ref`), the builder of the golden files, the semantics probe, the quality of the communities |

No crate of the engine depends on this Python, and nothing of it is shipped. python-igraph and
leidenalg are under the GPL, which is right for a test tool that is not distributed: neither
may move into a shipped package.

What each operation answers is in
[`docs/spec/graph-semantics.md`](../docs/spec/graph-semantics.md).
[`SEMANTICS.md`](SEMANTICS.md) records where the libraries differ, and what the oracle does so
that their answers can be compared.

## How a kernel is checked

For each graph of a corpus and each kernel that the graph lists, the harness (`plugin::run`):

1. runs the kernel under every configuration that it declares (threads, chunk size, storage,
   regime);
2. checks that every result equals the first one, **bit for bit**;
3. compares the result with the **in-process reference** (`reference.rs`), textbook
   sequential code;
4. compares it with the answer of each **Python library** in `reference.json`;
5. checks the **invariants** of the kernel (`invariants.rs`), which need no reference;
6. runs the **relations** (`relations.rs`): the kernel again, on a transformed graph or from
   another source, once per storage and regime, and checks how the two answers relate.

The five families are independent. References and invariants run on every distinct result, so
a bug in one configuration is seen by all of them. A finding names the check, the graph, the
kernel and the configuration, and a graph is made again from its name.

**What Python does not check.** The quotient graph has only the in-process reference and the
invariants (`plugin::python_computes`). Graphs above 2^20 nodes, the families with sparse ids,
do not go to Python, since their answers would take hundreds of megabytes.

**An eigenvector can have no answer.** Where the two largest eigenvalues are too close, the
power iteration cannot tell them apart. The harness then reports `no-answer`, so no corpus
holds such a graph. The property tests draw another graph, and fail when more than one in a
hundred is such.

**Zero weights** are allowed: free on a path, nothing for PageRank, and a node whose
out-weights are all 0 is dangling. Each corpus has cycles of weight 0, pairs whose sum is 0,
and paths and stars whose sinks give their mass to the teleport vector.

## Certificates and relations

A bound in one direction accepts wrong answers in the other. So a kernel has a **certificate**
where one exists (McConnell et al., "Certifying algorithms", 2011): a witness that the checker
derives from the answer in linear time and that proves it right. Where none exists, two or
more **relations** stand in. Both also check the graphs that are too large for Python.
`tests/all/invariants.rs` holds ten wrong outputs that plain bounds accept, and each is
rejected.

| Kernel | Certificate | Relations |
|---|---|---|
| weak components | a search from the smallest node of each class, inside it, reaches the whole class; no edge joins two classes; labels are smallest ids | relabel, union, cut, reverse |
| strong components | searches forward and backward from the smallest node of each class reach the whole class; the graph of the classes has no cycle; labels are smallest ids | relabel, union, cut, reverse |
| BFS | the source is at 0; an edge raises the level by at most 1; every other node has a parent one level closer | relabel, union, cut, zero-arc, reroot |
| SSSP | the source is at 0; d(v) ≤ d(u) + w on every edge; every node with a distance is reached along edges with d(u) + w = d(v), and that path has the stated length (this catches cycles of weight 0) | relabel, union, cut, scale, zero-arc, reroot |
| core numbers | each node has at least core(v) neighbours with core ≥ core(v); by increasing core, each node can be removed with at most core(v) neighbours left | relabel, union, cut, reverse |
| degrees | the length of the list in the analytic graph; the sum is 2m | relabel, union, cut, reverse |
| has edge, common neighbours, edges between two sets | none: a node has as many edges as its degree; the lists of common neighbours are as long as the paths of two edges from the node; each edge has its ends in the two sets | reverse (common neighbours; the others undirected), relabel (has edge) |
| PageRank | one more step moves the answer by at most (1 + α) × its tolerance, so it is within the residual / (1 − α) of the fixed point | relabel, union, scale (weighted), reverse (undirected) |
| eigenvector centrality | none: no negative value and a unit norm only | relabel, scale (weighted), diagonal, reverse (undirected) |
| communities (`everygraph-community`) | none for the optimum; each community is connected, and the modularity equals the formula of the oracle and that of the quotient graph | no community spans two parts of a union, and isolated nodes change nothing else; on clear planted partitions, relabel and union keep the partition |
| triangles, clustering, transitivity | `Σ T(v)` is three times the total, and each `T(v)` equals the edges among the neighbours of `v`, found by merges of their lists | relabel, union, cut, reverse; an added edge adds exactly the common neighbours of its ends |

| Relation | The other graph | Expected |
|---|---|---|
| relabel | the ids permuted by a fixed pseudo-random π | `out'(π v) = out(v)`; partitions equal as partitions |
| union | `G ⊔ π(G)`, the copy on ids `n..2n` | the answer of `G` on both parts; BFS and SSSP do not reach the copy; PageRank `x / 2` on each part (personalized: `x`, and 0 on the copy); totals doubled |
| cut | only the rows inside the half of the ids that holds the source | inside: counts not larger, distances not smaller, classes inside the classes of `G`; outside: 0, unreachable, alone |
| reverse | every row reversed | equal, with in- and out-degree swapped; on a directed graph only the kernels of the undirected projection and strong components |
| scale | every weight × 2^5 | distances × 2^5; weighted PageRank, modularity and eigenvector centrality equal |
| zero-arc | an arc of weight 0 from the source to a node that is not its neighbour | that node at 1 hop (BFS) or at 0 (SSSP); no distance grows |
| reroot | the same graph, from the farthest node `t` | `d_s(x) ≤ d_s(t) + d_t(x)` and back; undirected: `d_t(s) = d_s(t)` |
| diagonal | a kept loop of weight 1 at every node | eigenvector centrality equal, since `A + cI` has the eigenvectors of `A` |

A relation compares integers, labels and counts exactly, and reals with the tolerance of the
kernel: it does not claim equal bits.

## Running it

```sh
oracle/run-ci.sh          # what CI runs before `main` moves
oracle/run-nightly.sh     # a larger corpus, 2,000 cases per property, all golden files
```

On a shared machine, run either under a limit: `systemd-run --user --scope -p MemoryMax=8G -p
MemorySwapMax=0 oracle/run-ci.sh`. Step by step, with `DIR` an empty directory:

```sh
cargo build -p everygraph-oracle --release
target/release/everygraph-oracle corpus --tier ci --out DIR
cd oracle && uv sync --locked && uv run oracle-ref run DIR && cd ..    # reference.json per graph
target/release/everygraph-oracle check --corpus DIR --plugin reference --require-python
target/release/everygraph-oracle check --corpus DIR --plugin toy --require-python
target/release/everygraph-oracle seeded-bugs --corpus DIR
target/release/everygraph-oracle golden --dir oracle/golden --data-root ROOT
```

### What runs where

- **`run-ci.sh`** (job `gate (oracle)` of `ci.yml`) runs the CI corpus through the Python
  references, the in-process references, the toy kernel, the kernels and the point queries of
  the product; the semantics probe; the golden files whose sources it can generate; the LDBC
  test graphs; and the seeded bugs. `ORACLE_PART=corpus` and `ORACLE_PART=seeded` are its two
  halves. It downloads only the LDBC test graphs (10 kB), and nothing when
  `$EVERYGRAPH_DATA/ldbc-test` holds them.
- **`run-nightly.sh`** (`.github/workflows/oracle.yml`; a failed night opens an issue) runs
  the nightly corpus (up to 100,000 rows, nodes with 2^16 neighbours, sparse ids up to 2^24),
  2,000 cases per property, all the golden files, the relations on the two golden graphs above
  the limit of Python, and the LDBC graphs graph500-22 and dota-league.
- **`run-quality.sh`** (the job `quality` of `oracle.yml`, each night) runs the small graphs and
  the planted ones of "The quality of the communities". The table is in the summary of the run. The
  larger graphs run on a workstation, under a limit of memory.
- **The tests of the crate** (unit tests, properties at 96 cases each, the golden file of
  karate) run with the rest of the workspace.

### Memory

The references are for small and medium graphs. `oracle-ref run` skips a graph with more rows
than `--max-rows` (2,000,000) without loading it. Each worker (`--jobs`, 2 by default) runs
under a limit on its address space (`--max-memory-gib`, 3 by default) with one BLAS thread; a
kernel that would pass it is recorded as skipped, and the run exits non-zero. Every sparse
product is taken over the degree-ordered orientation, which is bounded by O(m^1.5): `A @ A` of
a star with 2^16 leaves has 2^32 entries.

The Rust commands that load graphs (`golden`, `check`, `seeded-bugs`) take `--max-memory`
(GiB, 4 by default) and refuse a source whose estimate is above it: 400 bytes per row and 160
per node (`golden::estimate`). The tests read registry data only from
`$EVERYGRAPH_ORACLE_DATA`, never from `$EVERYGRAPH_DATA`.

## The quality of the communities

A partition has no right answer to compare with, so the oracle measures it: `oracle-ref
quality` runs Everygraph and the reference tools on the same graphs, and one routine measures
every partition. The comparison is recorded and never stops a merge: a gap to a reference is a
finding. The results are in [`docs/FINDINGS.md`](../docs/FINDINGS.md#quality-of-the-communities).

```sh
cargo build --release -p everygraph-cli -p everygraph-bench
oracle/gve/build.sh oracle/.cache/gve            # GVE-Leiden, from its pinned source
target/release/everygraph-bench fetch --data ROOT web-google
cd oracle
uv run oracle-ref quality run web-google karate --data-root ROOT --work WORK --out rows.jsonl
uv run oracle-ref quality report rows.jsonl      # a Markdown table for each graph
uv run oracle-ref quality score WORK/web-google labels.csv   # one partition of any tool
```

**The same graph for all** (`quality/graphs.py`). Each source is written once as a list of
edges. Everygraph ingests that file; the references and the measures take the plain arrays made
from it, without loops and directions, each pair once. A pair counts 1, or the sum of its
weights. A run fails when the modularity that Everygraph prints is not the one measured on those
arrays. `com-friendster` and `twitter-2010` come from the arrays of `everygraph-bench export`.
The groups that SNAP knows are downloaded into `oracle/.cache`, with a fixed SHA-256.

**The tools** (`quality/tools.py`), each in a process of its own and with its own defaults:

| Name | What runs | Iterations | Threads |
|---|---|--:|---|
| `everygraph`, `everygraph-low`, `everygraph-high`, `everygraph-fast` | `everygraph run communities`: the default of ADR 0015, `--quality low` and `high`, `--fast` | 3, 1, 10, 3 at most | `--threads` |
| `networkit-leiden`, `networkit-plm` | NetworKit 11.3 (MIT), `ParallelLeiden` and `PLM` (Louvain) | 3, none | `--threads` |
| `igraph-leiden`, `igraph-multilevel` | python-igraph 1.0.0, `community_leiden` and `community_multilevel` (Louvain) | 2, none | 1 |
| `leidenalg` | leidenalg 0.12.0, `RBConfigurationVertexPartition` | 2 | 1 |
| `gve-leiden` | GVE-Leiden at `f741a40` (MIT), by `gve/leiden.cxx`: `f32` weights, no seed | none | `--threads` |
| `igraph-optimal` | the exact optimum, by the integer program of igraph; graphs of at most 40 nodes | none | 1 |

`NAME:N` asks another tool for N iterations. The settings differ, so the table compares results and
not times. The parallel references and `--fast` depend on the schedule: a seed does not repeat
their partition. The exact optimum of Bayan (Aref et al. 2022) is not used: it needs a commercial
solver.

**The measures** (`quality/measure.py`), each checked against scikit-learn, igraph, NetworkX,
leidenalg or the definition (`tests/test_quality.py`):

- **Of one partition:** the modularity, the Constant Potts Model when asked, the number of
  communities, of those not connected inside and of those under 10 nodes, the median and the
  largest size, the median conductance, and the share of *poorly connected* communities, whose
  smallest cut is at most log10 of their nodes.
- **Over the seeds, 7 by default:** the mean, the least and the largest modularity; how alike the
  partitions are, by the element-centric similarity and by NMI; the *frustrated* nodes, whose
  mean similarity is under one half; and what a second seed keeps of the pairs of nodes and of
  the communities of 10 nodes or more.
- **Between two tools or two orders:** the difference of the mean modularity, with the p of an
  exact permutation test over the seeds. Below 0.01 it is a difference: the tables make about 80
  such comparisons. The best reference is chosen on the same seeds, which favours it a little.
- **Against the 5,000 best groups of SNAP:** the precision and the recall of the community that
  fits each one best. This is agreement with one kind of metadata, not accuracy.
- **On planted graphs,** LFR and nested blocks: the similarity with the planted groups. A run
  refuses a graph whose planted groups are not connected.

**Another order of the nodes.** `NAME@random` is the graph with its nodes numbered at random, and
`NAME@ORDER` takes the new places from `WORK/NAME/ORDER.u32`. Its rows say what of the partition of
the first graph is kept: a structure that moves with the numbers or the seed is not one of the
graph. The order `bp`, by recursive bisection, comes from a program that is in git only. From an
empty directory DIR, with WORK/NAME prepared by a run on NAME:

```sh
git archive 9f0476a5d069 | tar -x -C DIR && cd DIR/lab/*-hierarchy-order
sed -i -e '/^mod eval;/d' -e '/eval::main/d' -e 's/eval::permute(.*)/load(Path::new(""))/' src/main.rs
cargo build --release
target/release/m109 order --graph WORK/NAME --method bp --out WORK/NAME/bp.u32
```

The orders of the rows in `bench/results/quality/exploratory/` have these SHA-256:

| Graph | `bp.u32` |
|---|---|
| web-google | `5f89a79e0aa334dc88a5a61d8c5acd8531de32cc768a3ce15c8f522eb31671fb` |
| roadnet-ca | `e6a7a7874c4f37a8e5580d6d9b978209f0735f3eec33f66d80f88de9b10d0ba5` |
| wiki-clickstream | `49992181c625b350ac810cfa42f6c8654883ae7490736eafccbb4928abc40bde` |

## Exchange formats

One directory per graph, written by `everygraph-oracle corpus` and read by Rust, by Python and
by external kernels (`exchange.rs`, `graph.py`):

- **`graph.json`** holds:
  - `format` (`"everygraph-oracle-graph"`) and `version` (1);
  - `name`, `n` (isolated nodes included), `directed`, `rows`;
  - `columns` (`src`, `dst`, then optional `weight` and `time`);
  - `semantics` (`{"self_loops": "drop" | "keep", "duplicates": "events" | "collapse" |
    "sum"}`; `duplicates` is `events` when absent);
  - `partition` (a file name or null);
  - `kernels`: the kernels to check, for example `{"kernel": "bfs", "source": 3}`;
  - `provenance`: the generator spec, which makes the graph again.
- **`edges.tsv`** has one row per event, `src<TAB>dst[<TAB>weight][<TAB>time]`, with ids in
  `0..n` and one leading `#` line. A weight is written in the shortest form that reads back to
  the same double.
- **`partition.txt`** holds one community label per node, one per line.
- **`reference.json`**, written by `oracle-ref run`, holds `libraries` with their versions,
  `adjustments` ([SEMANTICS.md](SEMANTICS.md#adjustments-to-the-libraries)), `results` (per
  kernel, the answer of each library and whether they agree), `disagreements` and `errors`.

**An output** is an object with one key:

| Key | Meaning |
|---|---|
| `ints` | one integer per node, `null` = no value |
| `reals` | one real per node, `null` = no value |
| `labels` | one label per node, compared after relabelling each class by its smallest member |
| `count` | a single count |
| `real` | a single real |
| `csr` | `offsets` and `targets` of an adjacency, or of one list of nodes per node |
| `counts` | named counts of the ingest report (`counts.rows`, `dropped.self_loops`, …); the answer of Python is under the name `python` |
| `quotient` | community `sizes` and weighted `edges` |

**An external kernel** (`external.rs`) is a program that runs once per graph, kernel and
configuration as `<program> [args] --graph DIR --kernel '<json>' --config '<json>'` and prints
one output as JSON.

## Tolerances

`tolerances.json` is read by both halves. A real `a` passes against a reference `b` when
`|a − b| ≤ abs + abs_over_n / n + rel·|b|`. Integers, labels, counts and adjacency are
compared exactly, and the results of two configurations bit for bit.

| Quantity | Tolerance | Why |
|---|---|---|
| PageRank, per node | `rel = 1e-9`, `abs_over_n = 1e-9` | The references are at the fixed point to about 10⁻¹¹ relative. Values shrink as 1/n, so an absolute bound would be loose on a large graph: the floor is 10⁻⁹ of the uniform value |
| PageRank, sum | `abs = 1e-9` | n additions of values whose exact sum is 1 |
| eigenvector centrality | `abs = 1e-9` | the vector has unit norm |
| clustering | `abs = 1e-12` | one division of exact integers; the slack covers another equivalent formula |
| transitivity | `abs = 1e-12` | the same |
| modularity | `abs = 1e-10` | a sum over communities whose order differs between libraries: about n·ε, below 10⁻¹¹ up to 10⁵ nodes |
| weighted distances | `rel = 1e-12`, `abs = 1e-12` | two shortest paths of equal length may round differently. Most weights of the corpus are multiples of 1/16, whose sums are exact |

## Golden files

`golden/*.json` hold known answers on real graphs: Zachary's karate club, every tier-1 graph
of the [registry](../datasets/README.md), and three small SNAP graphs. Each holds:

- the counts of nodes, rows, self-loop and duplicate rows, pairs or arcs, and the largest
  degree; the count and the largest of the weak and strong components;
- the total of the triangles, the largest core number and the histogram of the core numbers;
- the SHA-256 of the triangles and of the core numbers per node, as little-endian `u64` in
  node order;
- the degree, core number and triangles of the first node, the last one, and the one of
  largest degree;
- `parse`, the rules by which Rust and Python read the same rows from the same bytes, the
  SHA-256 of the file, the versions of the libraries, and the published figure of SNAP where
  there is one.

A node id is the rank of the original id among those that appear in a row.

| Graph | Source | Kind | n | m | Triangles | = SNAP | Max core | Python witnesses |
|---|---|---|---|---|---|---|---|---|
| karate | vendored (`golden/karate.tsv`, identical in NetworkX and igraph) | u | 34 | 78 | 45 | – | 4 | NetworkX, igraph, scipy |
| email-Eu-core | SNAP download | d | 1,005 | 24,929 | 105,461 | yes | 34 | all three |
| ca-GrQc | SNAP download | u | 5,242 | 14,484 | 48,260 | yes | 43 | all three |
| p2p-Gnutella08 | SNAP download | d | 6,301 | 20,777 | 2,383 | yes | 10 | all three |
| ego-facebook | registry | u | 4,039 | 88,234 | 1,612,010 | yes | 115 | all three |
| soc-epinions1 | registry | d | 75,879 | 508,837 | 1,624,481 | yes | 67 | all three |
| soc-sign-bitcoin-otc | registry | d | 5,881 | 35,592 | 33,493 | – | 21 | all three |
| college-msg | registry | d | 1,899 | 20,296 (from 59,835 messages) | 14,319 | – | 20 | all three |
| wiki-clickstream-ptwiki-2024-01 | registry (string ids) | d | 288,605 | 983,234 | 529,749 | – | 19 | igraph, scipy |
| com-youtube | registry | u | 1,134,890 | 2,987,624 | 3,056,386 | yes | 51 | igraph, scipy |
| roadnet-ca | registry | u | 1,965,206 | 2,766,607 | 120,676 | yes | 3 | igraph, scipy |
| web-google | registry | d | 875,713 | 5,105,039 | 13,391,903 | yes | 44 | igraph, scipy |
| usa-road-d-ny | registry (DIMACS: the `a` lines) | d | 264,346 | 730,100 | 6,529 | – | 3 | all three |
| 11 generated `synth-*` | registry (made by `everygraph-bench`, no network) | u | 20–4,096 | 91–26,794 | 0–138,027 | – | 1–43 | all three |

- **Up to 600,000 pairs,** NetworkX, igraph and scipy must agree on every value.
- **Above that,** NetworkX does not run, because its graph takes several gigabytes. igraph and
  scipy must agree on counts, components and triangles; core numbers have igraph and the
  in-process reference.
- Every published triangle count and largest component of SNAP is confirmed. Its edge counts
  include the self-loops (642 in email-Eu-core, 12 in ca-GrQc).

The registry's graphs come from a data root that `everygraph-bench fetch tier1 --data ROOT`
fills: `--data-root ROOT`, else `$EVERYGRAPH_ORACLE_DATA`, else `$EVERYGRAPH_DATA`. The three
other SNAP graphs come from `oracle-ref golden --fetch`, into `oracle/.cache/`. A golden file
whose source is missing is skipped, or fails with `--require-all`.

```sh
uv run oracle-ref golden --write --data-root ROOT     # write them again, after an upgrade of a library
uv run oracle-ref golden --check --data-root ROOT
target/release/everygraph-oracle golden --dir oracle/golden --data-root ROOT --require-all
```

## LDBC Graphalytics

LDBC Graphalytics publishes graphs with the reference output of six deterministic algorithms
(specification 1.0.5, arXiv 2011.15028). They are the references above 10^5 edges. The module
`ldbc` holds:

- `read`: the files of a data set. Vertex ids become dense indices in increasing order, so
  "smallest label" means "smallest id". It refuses self-loops, repeated edges and unknown
  vertices, which the specification excludes.
- `spec`: BFS, PageRank with fixed iterations, WCC, CDLP, LCC with its directed definition,
  and SSSP, sequential, written from the specification.
- `validate`: its rules of a match: exact (BFS, CDLP), equivalence (WCC), and `|r - s| <= 1e-4
  |r|` (PageRank, LCC, SSSP).
- `run`: runs `spec`, `first-seen` (CDLP with the initial labels in input order) and `oracle`
  (the references of this crate, up to 2^20 edges). Kernels of other crates are checked
  through `ldbc::run::row` (`crates/everygraph-kernels/tests/ldbc.rs`).

```sh
everygraph-bench fetch ldbc-test --data ROOT        # then unpack: oracle/ldbc-unpack.sh
everygraph-oracle ldbc --graphs DIR --expect oracle/ldbc-expected.json [--json OUT]
```

`DIR` holds one unpacked data set per subdirectory. `spec` must always match. The other
outcomes, mismatches included, are pinned in `ldbc-expected.json` with their causes, so a
change either way fails the run. The results are **not LDBC Benchmark Results**, a name that
is reserved for audited runs.

## Plugging in a kernel

A crate adds `everygraph-oracle` as a dev-dependency and implements `KernelUnderTest`:

- `supports(kernel, case)` says which kernels and graphs it handles;
- `configurations()` lists what must not change the answer: thread counts, chunk sizes (one of
  64 entries, at which the adversarial graphs aim), storage and regime;
- `run(case, kernel, config)` returns the result in canonical form.

Three tests then cover it: `plugin::run` over `corpus::entries(Tier::Ci)`, which needs no
Python; the same over a directory loaded with `Prepared::load` after `oracle-ref run`, which
adds the libraries; and property tests over `strategies::arb_graph`.

## Seeded bugs

`toy.rs` is a chunked, threaded kernel with seven bugs that can be switched on.
`everygraph-oracle seeded-bugs` prints which checks catch each one on a corpus, and
`tests/seeded_bugs.rs` asserts the checks of `Bug::required`. On the CI corpus:

| Seeded bug | Invariants | References | Cross-config | Relations |
|---|---|---|---|---|
| off-by-one-last-list-of-chunk | `degree_sum`, `labels_constant_along_edges`, `pagerank_fixed_point`, `quotient_weights_sum_to_m` | Rust, NetworkX, igraph, scipy | yes | relabel, union, cut |
| drops-kept-self-loop | `degree_sum`, `entries_equal_m`, `self_loop_exactly_where_kept`, `pagerank_fixed_point`, `quotient_weights_sum_to_m` | Rust, NetworkX, igraph, scipy | no | none |
| unsymmetrized-edge | `adjacency_symmetric`, `degree_sum`, `entries_equal_m`, `labels_constant_along_edges`, the three PageRank checks, `quotient_weights_sum_to_m` | Rust, NetworkX, igraph, scipy | no | reverse, relabel, union, cut |
| thread-dependent-float-sum | none | none | yes | none |
| offset-overflow-at-2^8 | `offsets_monotone`, `degree_sum`, `labels_constant_along_edges`, `classes_connected`, `pagerank_fixed_point`, `quotient_weights_sum_to_m` | Rust, NetworkX, igraph, scipy | no | relabel, union, cut |
| undirected-loop-once-in-pagerank | `pagerank_fixed_point` | Rust, NetworkX, igraph | no | none |
| merges-across-chunks | `classes_connected` | Rust, NetworkX, igraph, scipy | yes | relabel, union, cut |

The float sum is the reason for the check across configurations: its drift is a few units in
the last place, inside every tolerance. The merge across chunks is the reason for the
certificate of components: classes that were merged by error have no edge between them, so no
bound sees them.

A reduction whose blocks follow the chunks of the scan rounds differently when the chunk size
or the storage changes. So a kernel reduces over blocks of a constant number of nodes.
