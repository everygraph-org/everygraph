# The correctness oracle

Everygraph computes the same answer through many paths: in memory, memory-mapped or
streamed; from raw or compressed storage; on 1 or N threads; natively or in WebAssembly.
The oracle checks that every one of those paths gives the right answer, and the same
answer (issue #6, DESIGN D11, D12, D14).

It has two halves:

| Where | Language | What |
|---|---|---|
| [`crates/everygraph-oracle`](../crates/everygraph-oracle) | Rust (`publish = false`) | generators, the corpus, the exchange form, the analytic graph, in-process references, comparators, invariant checkers, the `KernelUnderTest` trait and harness, the external-kernel protocol, a toy kernel with seeded bugs, golden-file checks, the `everygraph-oracle` command |
| `oracle/` (this directory) | Python, managed by `uv` with a lock file | reference runners on NetworkX 3.7, python-igraph 1.0.0 and scipy 1.18.1 (`oracle-ref`), golden-file builder, semantics probe; the quality of the communities (its section below) |

Python exists only here. No engine crate depends on it, and nothing in it is shipped.
python-igraph is GPL-2.0-or-later and leidenalg GPL-3.0-or-later: that is acceptable for a
test tool that is never distributed, and they must never move into a shipped package.

## How a kernel is checked

For each graph of a corpus and each kernel the graph lists, the harness
(`plugin::run`):

1. runs the kernel under every configuration the implementation declares (threads,
   chunk size, storage, regime);
2. **cross-configuration identity**: every result equals the first one bit for bit
   (D14);
3. **in-process reference** (`reference.rs`): the result matches it under the
   comparator's rules;
4. **Python references**: it matches each library's answer in `reference.json`;
5. **invariants** (`invariants.rs`): it satisfies every invariant of its kernel, which
   needs no reference at all. Where a kernel has one, the invariants form a certificate
   (below);
6. **relations** (`relations.rs`): after every kernel of a graph has run, each
   metamorphic relation runs the kernel again on a transformed graph (or from another
   source), under the first configuration of each source (storage and regime), and
   checks how the two answers relate.

The five families are independent: an invariant knows nothing of the references, a
reference knows nothing of configurations, and a relation knows only the kernel's own
answers. A finding names the check that fired, the graph (reproducible from its name; a
transformed graph is named `<graph>~<relation>`), the kernel and the configuration.

## Certificates and relations

A check that bounds an answer in one direction accepts wrong answers in the other: the
review of 2026-12 (r7-trust E3) fed ten wrong outputs to the bounds of the time, and all
ten passed. So each kernel has a **certificate** (McConnell et al. 2011, "Certifying
algorithms", as LEDA does it): a witness, derived by the checker from the answer in
linear time, that proves the answer right. Where no certificate exists, two or more
**metamorphic relations** stand in. Relations need no reference, so they also check the
graphs above the Python cap. `tests/all/invariants.rs` replays the ten wrong outputs of E3;
each is rejected.

| Kernel | Certificate (`invariants.rs`) | Relations (`relations.rs`) |
|---|---|---|
| weak components | a search from each class's smallest node, inside the class, reaches the whole class (a spanning forest); no edge joins two classes; labels are smallest ids | relabel, union, cut, reverse |
| strong components | searches forward and backward from each class's smallest node, inside the class, reach the whole class; the graph of classes has no cycle; labels are smallest ids | relabel, union, cut, reverse |
| BFS | the source is at 0; an edge raises the level by at most 1; every other node has a parent one level closer | relabel, union, cut, zero-arc, reroot |
| SSSP | the source is at 0; d(v) ≤ d(u) + w on every edge; every node with a distance is reached from the source along edges with d(u) + w = d(v), and that tree path has the stated length (this catches zero-weight cycles) | relabel, union, cut, scale, zero-arc, reroot |
| core numbers | each node has ≥ core(v) neighbours with core ≥ core(v) (not too high); by increasing core, each node can be removed with ≤ core(v) neighbours left (not too low) | relabel, union, cut, reverse |
| degrees | a degree is a count of the analytic graph's list, recounted by the in-process reference; Σ degree = 2m | relabel, union, cut, reverse |
| PageRank | the fixed-point residual: one step of S1 moves the answer by at most (1 + α) × its tolerance, so it is within the residual / (1 − α) of the fixed point | relabel, union, scale (weighted), reverse (undirected) |
| eigenvector centrality | none: non-negative values and a unit norm only | relabel, scale (weighted), diagonal, reverse (undirected) |
| Leiden (`everygraph-community`) | none for optimality; each community connected, the modularity equal to the oracle's formula (`crates/everygraph-community/tests/all/leiden.rs`) and to that of the quotient graph (`src/tests.rs`) | on the CI corpus: no community spans two parts of a union, isolated nodes change nothing else; on clear planted partitions: relabel and union keep the partition |
| triangles, clustering, transitivity | `Σ T(v)` is three times the total, and each `T(v)` equals the edges among `v`'s neighbours, found by merges of their lists (`crates/everygraph-kernels/tests/all/triangles.rs`) | relabel, union, cut, reverse; adding an edge (R4) adds exactly its ends' common neighbours )|

The relations (R numbers are those of `docs/research/sota-testing.md`, challenge 2):

| Relation | Graph G′ | Expected |
|---|---|---|
| relabel (R1) | the ids permuted by a fixed pseudo-random π | `out'(π v) = out(v)`; partitions equal as partitions |
| union (R2) | `G ⊔ π(G)`, the copy on ids `n..2n` | `G`'s answer on both parts; BFS and SSSP do not reach the copy; PageRank `x / 2` on each part (personalized: `x`, and 0 on the copy); totals doubled |
| cut (R3) | only rows inside the half of the ids that holds the source | inside the half: counts not larger, distances not smaller, classes inside `G`'s classes; outside: 0, unreachable, alone |
| reverse (R5) | every row reversed | equal (in- and out-degree swapped); directed graphs: only kernels of the undirected projection and strong components |
| scale (R7) | every weight × 2^5 | distances × 2^5; weighted PageRank, modularity and eigenvector centrality equal |
| zero-arc (R11) | an arc of weight 0 from the source to a node that is not its neighbour | that node at 1 hop (BFS) or at 0 (SSSP); no distance grows |
| reroot (R11) | the same graph, from the farthest node `t` | `d_s(x) ≤ d_s(t) + d_t(x)` and back; undirected: `d_t(s) = d_s(t)` |
| diagonal | a kept loop of weight 1 at every node | eigenvector centrality equal: `A + cI` has the eigenvectors of `A` |

Integers, labels and counts are compared exactly, reals with the kernel's tolerance: a
relation is not a claim of bit identity.

**Zero weights.** The semantics allow a weight of 0 (`docs/spec/graph-semantics.md`
§ 4.4): free on a path, nothing for PageRank, a node whose out-weights are all 0 is
dangling. The last ten graphs of each tier have zero weights: cycles of weight 0, pairs
whose summed weight is 0, and directed paths and stars whose sinks' PageRank mass
follows the teleport vector, uniform or personalized.

The in-process references are textbook sequential code, so property-based tests can
compare against something without leaving Rust. They are checked against the three
libraries on every CI run (`check --plugin reference`).

**One kernel has no Python witness.** Quotient is checked by the in-process reference
and the invariants only (`plugin::python_computes`). Adjacency (the CSR itself, which
the point queries list) has NetworkX's sorted neighbours as its witness.
Graphs with more than 2^20 nodes, the sparse-id families, are not run through Python at
all: their per-node answers would make `reference.json` hundreds of MB. They are checked
by the in-process references, the invariants and cross-configuration identity.

**An eigenvector can have no answer.** Where the two largest eigenvalues are too close,
the in-process power iteration does not tell them apart (`reference::eigenvector`). The
harness then checks nothing and reports a finding, `no-answer`, so a corpus cannot hold
such a graph. The property tests draw another graph, and fail when more than one in a
hundred is such.

References and invariants run on **every distinct result** of a kernel, not only on the
first configuration's. A bug confined to one configuration (say, compressed storage) is
then seen by every family, not only by cross-configuration identity.

## Running it

```sh
oracle/run-ci.sh          # what CI runs on every pull request (budget: 10 minutes)
# Both under a memory limit on a shared machine:
#   systemd-run --user --scope -p MemoryMax=8G -p MemorySwapMax=0 oracle/run-ci.sh
oracle/run-nightly.sh     # larger corpus, 2,000 proptest cases, all golden files
```

Or step by step:

```sh
cargo build -p everygraph-oracle --release
target/release/everygraph-oracle corpus --tier ci --out /tmp/oracle/ci   # 311 graphs
cd oracle && uv sync --locked
uv run oracle-ref run /tmp/oracle/ci                                     # reference.json per graph
cd ..
target/release/everygraph-oracle check --corpus /tmp/oracle/ci --plugin reference --require-python
target/release/everygraph-oracle check --corpus /tmp/oracle/ci --plugin toy --require-python
target/release/everygraph-oracle seeded-bugs --corpus /tmp/oracle/ci
target/release/everygraph-oracle golden --dir oracle/golden --data-root ROOT   # see Golden files
```

**What runs where.**

- **CI**, job `gate (oracle)` of `.github/workflows/ci.yml`, which runs `run-ci.sh` in two
  parallel parts (`ORACLE_PART=corpus`, and `ORACLE_PART=seeded`: the seeded bugs; the
  planner's tests on the CI corpus run in the job `gate (tests)`, on the part of the
  corpus that `EVERYGRAPH_TIER` sets):
  - the CI corpus through the Python references, the in-process references, the toy and
    the seeded bugs;
  - the semantics probe;
  - the golden files of karate and of the 11 generated tier-1 datasets;
  - the 14 LDBC Graphalytics test graphs against their reference outputs (§ LDBC
    Graphalytics below).

  After `uv sync` it downloads only the LDBC test graphs (10 kB), and nothing when
  `$EVERYGRAPH_DATA/ldbc-test` holds them (copied, then checked against the registry's
  checksums). The seeded-bug tests
  (`tests/seeded_bugs.rs`) run here, in release, on the CI corpus with the Python
  references. The oracle's other Rust tests (unit tests, 5 properties at 96 cases each,
  the karate golden file) run with the rest of the workspace, in the gate's step
  `nextest`.
- **Nightly**, `run-nightly.sh`, in `.github/workflows/oracle.yml` (a failed night opens
  an issue), or by hand:
  - the nightly corpus: 1,598 graphs, up to 100,000 rows, hubs with 2^16 neighbours, and
    sparse ids up to n = 2^24. It gets the same checks as CI;
  - 2,000 cases per property;
  - all 20 tier-1 graphs of the registry and the three extra SNAP graphs,
    fetched and verified, with all 24 golden files checked, and the relations
    (`golden --relations`) on the two above the Python cap, com-youtube and roadnet-ca;
  - LDBC Graphalytics graph500-22 and dota-league against their reference outputs.

Measured times and peaks are in the pull request that introduced the oracle (#6).

**Memory.** Reference implementations are for small and medium graphs; large graphs are
checked by invariants. `oracle-ref run` bounds memory twice:

- It skips any graph with more rows than `--max-rows` (default 2,000,000) without
  loading it.
- Each worker process runs under an address-space limit (`--max-memory-gib`, default
  3 GiB), with one BLAS thread. A kernel that would grow past the limit fails with
  `MemoryError`, which is recorded as a skipped case; the run then exits non-zero.

The summary line reports the largest worker resident set. Workers default to 2
(`--jobs`), so the default total stays near 6 GiB. On the lab machine, run anything that
is not a unit test under a hard limit as well:

```sh
systemd-run --user --scope -p MemoryMax=8G -p MemorySwapMax=0 uv run oracle-ref run DIR --jobs 2
```

The Rust commands that load graphs (`golden`, `check`, `seeded-bugs`) take
`--max-memory` (GiB, default 4) as well. The crate forbids `unsafe`, so they cannot set
RLIMIT_AS; instead they refuse a source whose estimate exceeds the limit, before loading
it. The estimate is 400 bytes per row plus 160 per node
(`everygraph_oracle::golden::estimate`), calibrated on web-google's measured 1.76 GB.
`tests/all/golden.rs` reads registry data only from `$EVERYGRAPH_ORACLE_DATA`, an explicit
opt-in, never from `$EVERYGRAPH_DATA`.

This is a lesson learned the hard way. The first version computed scipy's triangle
counts as `diag(A³)/2`. On the nightly tier's star with 2^16 leaves, `A @ A` has 2^32
entries: one worker reached 61.5 GB before it was stopped. The graph has only 65,536
edges. Every product is now taken over the degree-ordered orientation, which is bounded
by O(m^1.5).

## The quality of the communities

A partition has no right answer to compare with, so the oracle measures it instead:
`oracle-ref quality` runs Everygraph's Leiden and the reference tools on the same graphs,
and one routine measures every partition (#61). The comparison is recorded, never gated:
a gap to a reference is a finding.

```sh
cargo build --release -p everygraph-cli -p everygraph-bench
oracle/gve/build.sh oracle/.cache/gve            # GVE-Leiden, from its pinned source
target/release/everygraph-bench fetch --data ROOT web-google
cd oracle
uv run oracle-ref quality run web-google karate --data-root ROOT --work WORK --out rows.jsonl
uv run oracle-ref quality report rows.jsonl      # a Markdown table a graph
uv run oracle-ref quality score WORK/web-google labels.csv   # one partition of any tool
```

**The same graph.** `quality/graphs.py` names the graphs, by family. Each source is
written once as an edge list; Everygraph ingests that file, and Python reads it into the raw
CSR (offsets, targets, weights) that every reference and every measure takes: self-loops
dropped, direction ignored, a pair once. A pair counts 1, or on a weighted graph the sum of
its weights. A run fails when the modularity that Everygraph prints is not the one measured
on that CSR. `com-friendster` and `twitter-2010` are read from the raw CSR of
`everygraph-bench export` instead. SNAP's known groups are downloaded into `oracle/.cache`,
their SHA-256 pinned.

**The tools** (`quality/tools.py`), each in its own process, with its own defaults:

| Name | What runs | Iterations | Threads |
|---|---|--:|---|
| `everygraph`, `everygraph:3`, `everygraph-fast` | `everygraph run communities`: the default, the quality mode of ADR 0015, `--fast` | 1, 3, 1 | `--threads` |
| `networkit-leiden`, `networkit-plm` | NetworKit 11.3 (MIT), `ParallelLeiden` and `PLM` (Louvain) | 3, none | `--threads` |
| `igraph-leiden`, `igraph-multilevel` | python-igraph 1.0.0, `community_leiden` and `community_multilevel` (Louvain) | 2, none | 1 |
| `leidenalg` | leidenalg 0.12.0, `RBConfigurationVertexPartition` | 2 | 1 |
| `gve-leiden` | GVE-Leiden at `f741a40` (MIT), by `gve/leiden.cxx`: `f32` weights, no seed | none | `--threads` |
| `igraph-optimal` | the exact optimum, by igraph's integer program; graphs of 40 nodes or fewer | none | 1 |

`NAME:N` asks a tool for N iterations. Settings differ from tool to tool, so the table
compares results, not times. The parallel references and `--fast` depend on the schedule: a
seed does not repeat their partition.

The exact optimum takes the place of Bayan (Aref et al. 2022): Bayan needs Gurobi, a
commercial solver that without a licence stops at 44 nodes, and its own licence is GPL with
the Commons Clause.

**The measures** (`quality/measure.py`), each checked in `tests/test_quality.py` against
scikit-learn, igraph, NetworkX, leidenalg or the definition:

- of one partition: modularity at the resolution, the Constant Potts Model when asked,
  the number of communities, of those not connected inside and of those under 10 nodes,
  the median and the largest size, the median conductance, and the share of *poorly
  connected* communities, whose minimum edge cut is at most log10 of their nodes;
- over 7 seeds: the mean, minimum and maximum modularity; how alike the partitions are, by
  the element-centric similarity, with the *frustrated* nodes, those whose mean similarity
  is under one half, and NMI beside it; the share of the pairs of nodes, and of the
  communities of 10 nodes or more, that a second seed keeps;
- between two tools, or two stored orders: the difference of the mean modularity, with the p
  of a permutation test over the seeds (`report` prints them). Below 0.01 it is a
  difference;
- against SNAP's 5,000 best groups: the precision and the recall of the community that fits
  each best. This is agreement with one kind of metadata, not accuracy;
- on planted graphs, LFR and a nested block model over the mixing: the similarity with the
  planted communities. A run refuses a graph whose planted communities are not connected.

`NAME@random` is the graph with its nodes renumbered at random, and `NAME@ORDER` with the new
places of the file `WORK/NAME/ORDER.u32`. Its rows say what of the partition of the first
graph, at the same seed, is kept: a structure that moves with the ids or the seed is not one
of the graph. The order `bp`, by recursive bisection, comes from the lab's program, which no
longer builds whole; from an empty directory DIR, with WORK/NAME prepared by a run on NAME:

```sh
git archive 9f0476a5d069 | tar -x -C DIR && cd DIR/lab/m1-09-hierarchy-order
sed -i -e '/^mod eval;/d' -e '/eval::main/d' -e 's/eval::permute(.*)/load(Path::new(""))/' src/main.rs
cargo build --release
target/release/m109 order --graph WORK/NAME --method bp --out WORK/NAME/bp.u32
```

The orders behind the rows in `docs/FINDINGS.md`, the same at 4 and 16 threads, have these
SHA-256:

| Graph | `bp.u32` |
|---|---|
| web-google | `5f89a79e0aa334dc88a5a61d8c5acd8531de32cc768a3ce15c8f522eb31671fb` |
| roadnet-ca | `e6a7a7874c4f37a8e5580d6d9b978209f0735f3eec33f66d80f88de9b10d0ba5` |
| wiki-clickstream | `49992181c625b350ac810cfa42f6c8654883ae7490736eafccbb4928abc40bde` |

**What runs where.** `run-quality.sh`, in the job `quality` of `oracle.yml` each night, runs
the small graphs and the planted ones; the table is in the run's summary. The larger graphs
of the table run on a workstation, under a memory limit. A result that a document cites is in
`bench/results/quality/exploratory/`.

## Exchange formats

One directory per graph, written by `everygraph-oracle corpus` and read by Rust, by
Python and by external kernels (`exchange.rs`, `graph.py`):

- **`graph.json`** holds:
  - `format` (`"everygraph-oracle-graph"`) and `version` (1);
  - `name`, `n` (isolated nodes included), `directed`, `rows`;
  - `columns` (`src`, `dst`, then optional `weight` and `time`);
  - `semantics` (`{"self_loops": "drop" | "keep", "duplicates": "events" | "collapse" |
    "sum"}`; `duplicates` defaults to `events` when absent);
  - `partition` (file name or null);
  - `kernels`: the kernels to check, for example `{"kernel": "bfs", "source": 3}`;
  - `provenance`: the generator spec, which regenerates the graph exactly.
- **`edges.tsv`** has one row per event, `src<TAB>dst[<TAB>weight][<TAB>time]`, with ids
  in `0..n` and one leading `#` comment line. Weights are written in the shortest form
  that reads back to the same double.
- **`partition.txt`** holds one community label per node, one per line.
- **`reference.json`** is written by `oracle-ref run`:
  - `libraries` with their versions;
  - `adjustments`, see SEMANTICS.md;
  - `results`: per kernel, each library's answer and whether they agree;
  - `disagreements` and `errors`.

**Output form.** Each output is an object with one key:

| Key | Meaning |
|---|---|
| `ints` | one integer per node, `null` = no value |
| `reals` | one real per node, `null` = no value |
| `labels` | one label per node, compared after relabelling each class by its smallest member |
| `count` | a single count |
| `real` | a single real |
| `csr` | `offsets` and `targets` of an adjacency |
| `counts` | named counts: the ingest report (`counts.rows`, `dropped.self_loops`, ...), compared exactly; the Python side's answer is under the name `python` |
| `quotient` | community `sizes` and weighted `edges` |

**External kernels** (`external.rs`) are programs run once per (graph, kernel,
configuration) as `<program> [args] --graph DIR --kernel '<json>' --config '<json>'`.
They print one output as JSON. This is how the Python binding can be checked.

## Semantics

Kernels run on the *analytic graph* (`projection.rs`, `graph.py`), the rules of
`docs/spec/graph-semantics.md` applied to the rows:

- self-loops are dropped and counted, unless the graph keeps them; a kept loop is the
  pair {v, v}, `A[v][v] = 2w` undirected and `w` directed for degrees, PageRank,
  modularity and the quotient, ignored by core numbers, triangles, clustering,
  transitivity, components and traversals;
- a repeated pair is analysed once, with its multiplicity, summed weight and smallest
  weight (`duplicates = events`); `collapse` keeps the pair's first row only; `sum`
  analyses as `events`, except that a step's cost is the summed weight;
- the undirected projection of a directed graph has {u, v} if either arc exists.

The ingest report (`ingest_report` kernel) and its two identities are checked on every
graph. Where NetworkX and
igraph disagree, [`SEMANTICS.md`](SEMANTICS.md) records the case, what each does and what
Everygraph does. It ends with the decisions (Q1–Q13, 2026-11-25) taken where no earlier rule applied.

## Tolerances

`tolerances.json` is read by both halves. A real `a` passes against a reference `b` when
`|a − b| ≤ abs + abs_over_n / n + rel·|b|`. Integers, labels, counts and adjacency are
compared exactly; results of one kernel under two configurations are compared bit for
bit.

| Quantity | Tolerance | Why |
|---|---|---|
| PageRank, per node | `rel = 1e-9`, `abs_over_n = 1e-9` | The references are at the fixed point to about 10⁻¹¹ relative or better (PRPACK; NetworkX at `tol = 1e-14 / n`, see SEMANTICS.md; the in-process power iteration shrinks the initial error by 10⁻¹⁷). Values scale as 1/n, so a bare absolute bound would be loose on large graphs and meaningless on small ones: the bound is 10⁻⁹ relative, floored at 10⁻⁹ of the uniform value 1/n. #47 asks for agreement "within 1e-9"; this is that, made scale-free. On the CI corpus every comparison passes, including those of the lab prototype, which runs a fixed 300 iterations |
| PageRank, sum | `abs = 1e-9` | n additions of values that sum to 1 in exact arithmetic |
| local clustering | `abs = 1e-12` | `2t / (d(d−1))` is one division of exact integers, so every correct implementation gives the same correctly rounded double. The slack only covers a different but equivalent formula |
| transitivity | `abs = 1e-12` | same reason, one division |
| modularity | `abs = 1e-10` | a sum over communities whose order differs between libraries: about n·ε relative error, which is below 10⁻¹¹ for n ≤ 10⁵ |
| weighted distances | `rel = 1e-12`, `abs = 1e-12` | sums along paths; two shortest paths of equal length may round differently. The corpus mostly uses dyadic weights (multiples of 1/16), whose sums are exact |

## Golden files

`golden/*.json` hold known answers on real graphs: Zachary's karate club, **all 20 tier-1
graphs of the registry** (`datasets/datasets.toml`, #5), and three small SNAP graphs the
registry does not list. Each file is about 2–3 KB. Values are compact:

- counts: nodes, rows, self-loop and duplicate rows, pairs or arcs (`m`), the maximum
  degree;
- components: weak and strong, count and largest;
- triangles: the total, and the SHA-256 of the per-node counts;
- core numbers: the SHA-256 of the per-node values, the maximum and the histogram;
- three exact samples (first node, last node, node of largest degree): degree, core
  number and triangles.

Per-node arrays are hashed as little-endian `u64` in node order. Each file carries:

- its `parse` block, the few rules (separator, comment prefix, id columns, row filter,
  integer or string ids) by which Rust and Python read the same rows from the same
  bytes;
- the SHA-256 of the file read and of the download;
- the library versions;
- SNAP's published figure where SNAP gives one (checked against the dataset pages on
  2026-11-25).

Node ids are the rank of the original id among those that appear in a row.

**Witnesses depend on size,** so that every run stays within its memory limit:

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

- **Up to 600,000 pairs**, NetworkX, igraph and scipy must agree on every value.
- **Above that**, NetworkX is not run (its graph objects take several GB). igraph and
  scipy must agree on counts, components and triangles. Core numbers have igraph as their
  one Python witness; the Rust check (`everygraph-oracle golden`, in-process reference)
  is the second.
- **No kernel is skipped on any tier-1 graph.**

Measured on this machine, under `MemoryMax=8G`:

- writing 21 of the files: 30 s, largest resident set 1.66 GB (web-google);
- the Rust check of those 21: 13.8 s, 1.76 GB.

The SNAP figures confirm every published triangle count, largest WCC and largest SCC.
Where SNAP's edge count differs it is because SNAP counts self-loops as edges
(email-Eu-core: 642, ca-GrQc: 12; recorded in each file's `notes`).

**Where the sources are:**

- The registry's datasets come from a data root filled by `everygraph-bench fetch tier1
  --data ROOT` (about 72 MB). Pass `--data-root ROOT`, or set `$EVERYGRAPH_ORACLE_DATA`
  (then `$EVERYGRAPH_DATA`).
- The three extra SNAP graphs come from `uv run oracle-ref golden --fetch`, into
  `oracle/.cache/`.
- Karate is vendored.

A golden file whose source is missing is skipped, not failed; `--require-all` fails it.
CI checks karate and the 11 generated datasets, which need no network. Nightly fetches
tier 1 and checks all 24.

Commands:

```sh
target/release/everygraph-bench fetch tier1 --data ROOT
uv run oracle-ref golden --write --data-root ROOT     # recompute (after a library upgrade)
uv run oracle-ref golden --check --data-root ROOT
target/release/everygraph-oracle golden --dir oracle/golden --data-root ROOT --require-all
```

## LDBC Graphalytics

LDBC Graphalytics publishes graphs up to billions of edges with the reference output of
six deterministic algorithms (issue #177; specification v1.0.5, arXiv 2011.15028). They
are the oracle's references above 10^5 edges. The module `ldbc`
(`crates/everygraph-oracle/src/ldbc/`) holds:

- `read`: the data set's `.properties`, `.v`, `.e` and `<g>-<ALGO>` files. Vertex ids
  become dense indices in increasing id order, so "smallest label" means "smallest id".
  It refuses self-loops, repeated edges and unknown vertices, which the specification
  excludes.
- `spec`: BFS, PageRank (fixed iterations, sinks spread uniformly, f64), WCC, CDLP, LCC
  (the directed definition included) and SSSP, sequential, written from § 2.3.
- `validate`: the match rules of § 2.4: exact (BFS, CDLP), equivalence (WCC), and
  `|r - s| <= 1e-4 |r|` (PageRank, LCC, SSSP).
- `run`: runs `spec`, `first-seen` (CDLP with initial labels in input order) and
  `oracle` (this crate's references, Everygraph's semantics; graphs up to 2^20 edges).

```sh
everygraph-bench fetch ldbc-test --data ROOT        # then unpack: oracle/ldbc-unpack.sh
everygraph-oracle ldbc --graphs DIR --expect oracle/ldbc-expected.json [--json OUT]
```

`DIR` holds one unpacked data set per subdirectory. `spec` must always match. The other
outcomes, mismatches included, are pinned in `oracle/ldbc-expected.json` with their
causes, so a change either way fails the run. Kernels of other crates are checked by calling `ldbc::run::row` on their result (the proof
kernels: `crates/everygraph-kernels/tests/ldbc.rs`, run by both scripts). Results checked this way are **not LDBC Benchmark
Results**; the name is reserved for audited runs.

## Plugging in a kernel (issue #45 onwards)

A kernel crate adds `everygraph-oracle` as a dev-dependency and implements
`KernelUnderTest` in a test:

- `supports(kernel, case)` says which kernels and graph kinds it handles;
- `configurations()` lists what must not change the answer: thread counts, chunk sizes
  (including one at 64 entries, the size the adversarial families aim at), storage (raw,
  compressed) and regime (in memory, mmap, stream);
- `run(case, kernel, config)` returns the result in canonical form.

Three tests then cover it:

- `plugin::run` over `corpus::entries(Tier::Ci)`, which needs no Python;
- the same over a corpus directory loaded with `Prepared::load` after `oracle-ref run`,
  which adds the three libraries;
- property tests over `strategies::arb_graph`.

From M2 the minimal Python binding can be checked the same way through the external
protocol.

## Seeded bugs

`toy.rs` is a chunked, threaded kernel with seven switchable bugs. `everygraph-oracle
seeded-bugs` prints which checks catch each one, and `tests/seeded_bugs.rs` asserts the
checks of `Bug::required`. On the CI corpus with the Python references (deterministic
counts of findings are in the command's output; this table lists the checks):

| Seeded bug | Invariants | References | Cross-config | Relations |
|---|---|---|---|---|
| off-by-one-last-list-of-chunk | `degree_sum`, `labels_constant_along_edges`, `pagerank_fixed_point`, `quotient_weights_sum_to_m` | Rust, NetworkX, igraph, scipy | yes | relabel, union, cut |
| drops-kept-self-loop | `degree_sum`, `entries_equal_m`, `self_loop_exactly_where_kept`, `pagerank_fixed_point`, `quotient_weights_sum_to_m` | Rust, NetworkX, igraph, scipy | no | none |
| unsymmetrized-edge | `adjacency_symmetric`, `degree_sum`, `entries_equal_m`, `labels_constant_along_edges`, the three PageRank checks, `quotient_weights_sum_to_m` | Rust, NetworkX, igraph, scipy | no | reverse, relabel, union, cut |
| thread-dependent-float-sum | none | none | yes | none |
| offset-overflow-at-2^8 | `offsets_monotone`, `degree_sum`, `labels_constant_along_edges`, `classes_connected`, `pagerank_fixed_point`, `quotient_weights_sum_to_m` | Rust, NetworkX, igraph, scipy | no | relabel, union, cut |
| undirected-loop-once-in-pagerank | `pagerank_fixed_point` | Rust, NetworkX, igraph | no | none |
| merges-across-chunks | `classes_connected` | Rust, NetworkX, igraph, scipy | yes | relabel, union, cut |

The fourth bug is the reason the cross-configuration check exists: its drift is a few
units in the last place, far inside every reference tolerance. The last one is the
reason the components certificate exists: over-merged classes have no edge between them,
so no bound sees them; only the spanning forest, the references and the relations do.

A lesson from building the toy: a reduction whose blocks follow the *scan's* chunks gives
a different rounding when the chunk size changes, and with it when the storage block size
changes. The toy's first version did this, and the harness flagged it at once. The fixed
version reduces over blocks of a constant number of nodes. Production kernels will meet
the same trap whenever raw and compressed storage cut lists differently.
