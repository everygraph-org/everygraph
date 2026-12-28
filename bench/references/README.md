# Everygraph against the best known kernels

The spec [`references.toml`](../specs/references.toml) times the kernels of Everygraph beside
GAP, GBBS, ConnectIt, Parallel-KCore, PASGAL, the COST line, NetworKit, python-igraph and
GVE-Leiden, on the same machine and the same graphs. This directory builds the C++ and Rust
tools. [`bench/runners/`](../runners/run.py) runs the Python ones, converts the inputs and checks
the outputs. #100 owns the comparison.

A ratio between two tools is a result only from an official run
([bench/README.md](../README.md#official-measurements)). The rows of the spec run on plain
arrays in memory; the same kernels on the graph file are #100's.

## The method

- **The same input.** `everygraph-bench export` writes the plain arrays of each graph file
  (symmetric, sorted, no loops, the node numbers of the file). `run.py convert` writes them once in
  the format of each tool. No graph has a node without edges.
- **The same work.**
  - PageRank: f64, damping 0.85, 20 iterations, tolerance 0. The damping and the 1/n of GAP stay
    f32, so its L1 distance to ours is about 4e-8; that of the others is about 1e-16.
  - BFS and shortest paths: from the same 64 sources, which GAP's own picker draws
    (`gap_sources.cc`). BFS returns parents (Everygraph, GAP, GBBS, igraph) or distances (PASGAL,
    NetworKit).
  - The cost of an edge is that of its undirected pair, an integer from 1 to 255 (`pair_costs` in
    `run.py`). It is the same both ways, so PASGAL keeps its pull step. Everygraph and one build of
    GAP use f64; GAP and PASGAL also use integers. The sums are exact in each.
  - Communities: 2 iterations for NetworKit and igraph. GVE-Leiden has no such number and runs
    until it converges. The settings differ, so a time stands beside its modularity, with no ratio.
- **The same statistic.** A process runs a kernel 5 times and reports the median. It runs a search
  once from each source and reports the mean. It finds communities once. The harness repeats the
  process.
- **The same flags.** No tool is built with `-march=native` (`build.sh generic`), and each keeps
  its own optimization level. The `native` cases build the tools both ways.
- **The same cores.** Every process runs under [`pin.sh`](pin.sh) on the 16 physical cores. The
  threads of OpenMP (GAP, NetworKit, GVE) are bound one to a core. Those of Rayon and Parlay have
  no such binding and keep only the mask. The condition `placement` of each row says which.
- **The storage is stated.** GBBS maps its graph file. The other tools read the graph into the
  heap. The load time is apart where the tool reports it.

## The outputs are checked

`run.py validate` runs each tool once on 16 threads and compares its result with Everygraph's:

- the partition into components, with the labels numbered by their first node;
- each core number;
- each distance from the first of the 64 sources (each parent must be a neighbour);
- PageRank, with an L1 distance of 1e-6 at the most;
- the number of triangles, between the tools only (#100);
- the modularity of the communities, 0.10 under the best tool at the most. The partitions differ
  with reason: the tools that work lie up to 0.049 under the best, and a broken run lies far below.

A `validate` case fails when a check fails or is skipped. [`tables.py`](tables.py) drops each row
whose tool did not pass the last validation of its graph and kernel. The rows on one thread are not
checked, because the outputs of these kernels do not depend on the number of threads.

Not run: igraph's PageRank, which solves the system exactly in place of 20 iterations, and GAP's
Gauss-Seidel PageRank, which gives other values at each iteration.

## What each tool runs

| Tool | Version | Kernels |
|---|---|---|
| Everygraph | the working tree, through [`eg-driver`](eg-driver) | the product kernels, unchanged |
| GAP | 941462c | `pr_spmv` in f64, `cc` (Afforest), `bfs` with parents, `sssp` with Δ = 2, `tc` |
| GBBS | b1a90f5, the last commit with makefiles | PageRank, components, k-core, BFS with parents, triangles |
| ConnectIt | in the tree of GBBS | union-find with k-out sampling |
| Parallel-KCore | b4966c8. It has no licence: it is built here and never committed | core numbers |
| PASGAL | f7817ba | BFS with distances, ρ-stepping |
| COST | d5bef75, rewritten in [`cost-line`](cost-line) | union-find and PageRank on one thread |
| NetworKit | 11.3 | PageRank, components, core numbers, BFS on one thread, triangles, Leiden, Louvain |
| python-igraph | 1.0.0 | components, core numbers, BFS, Leiden, on one thread |
| GVE-Leiden | f741a40 | Leiden in f32 and f64 |

`build.sh` changes one line of GBBS's PageRank: at the cap of iterations it returned an array that
it had already set to zero.

## The commands

The head of [`references.toml`](../specs/references.toml) has the commands of the official window in
their order. An estimate of its time: one repetition of the com-orkut cases takes 32 minutes, and
the whole spec at 6 repetitions more than 10 hours.

`tables.py` prints the tables:

```sh
python3 bench/references/tables.py VALIDATION_DIR ROWS.jsonl --best     # against the fastest tool
python3 bench/references/tables.py VALIDATION_DIR ROWS.jsonl --times    # each case, with its spread
python3 bench/references/tables.py --capacity ROWS.jsonl                # time or outcome by memory
```

`VALIDATION_DIR` is `{work}/refs/validation`, where the `validate` cases of the spec write one file
for each graph.

**The order check** shows whether the order of the cases changes a result. Run the seven com-orkut
cases `pagerank-eg`, `pagerank-gap`, `pagerank-gbbs`, `cc-eg`, `cc-gap`, `kcore-eg` and `kcore-pkc`
on 16 threads with 6 repetitions, first in a row and then with `--interleave`, and compare the two
files:

```sh
python3 bench/references/tables.py --order IN_A_ROW.jsonl INTERLEAVED.jsonl
```

**The strong components** are apart from the spec, on three directed graphs: Tarjan's algorithm on
one thread, Everygraph, PASGAL and GBBS, in turn, with the times in ms. [`strong.sh`](strong.sh)
builds and runs them; it is a `time` job of the long-run queue. `REFS` holds the built tools:

```sh
bench/references/strong.sh REFS [ROUNDS]
```

The test of `tables.py`: `python3 -m unittest test_tables` in this directory.
