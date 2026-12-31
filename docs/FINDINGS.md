# Measurements that hold today

This document holds the measurements on which a choice of the engine rests, and what the
product does today. The decisions are in [DESIGN.md](DESIGN.md) and [adr/](adr/).

- **Official** means: the benchmark harness on an idle machine, with a result file under
  [`bench/results/`](../bench/results/README.md). Only an official number may be quoted as the
  speed of the product.
- **Exploratory** means: a number that guided a choice and has no such file. A ratio comes from
  runs taken in turn on the same machine. Where the host was loaded, it says so.
- A count (bytes, entries, instructions, page faults) does not depend on the load.
- `K`, `M`, `B` and `GB` are decimal. `MiB` and `GiB` are binary.
- Q is the modularity of a partition.

Most of the numbers come from one machine and from a few graphs, so they show an effect on
those graphs only. A constant of the code is fixed only where the validation matrix
([bench/README.md](../bench/README.md#the-validation-matrix)) shows a flat result.

The full record of the experiments, with the prototypes that the product replaced, is
`git show 3ee50142d:docs/FINDINGS.md`.

## The machine and the graphs

**The reference machine.** AMD Ryzen 9 7950X: 16 cores in two groups of 8, each group with its
own L3 cache, and 32 threads. 61 GB of memory. A Samsung 990 PRO 2 TB drive (NVMe, ext4). Linux
6.12.

- **The drive reads 7.1 GB/s** with direct sequential reads at 4 to 32 threads, and 5.5 GB/s at
  one (official, `bench/results/io/20261125T205022Z-21498df39590.jsonl`, 10.7 GB of
  com-friendster). `dd` reads 7.0. Without a bound on the bytes in flight, the rate falls to 5.4
  to 6.2 GB/s at 8 to 32 threads.
- **The drive writes 5.3 GB/s for about 10 GB after a rest, then 1.4 to 1.6** (exploratory). A
  large ingest is bounded by the drive and not by the processor. Measure it after a warm-up run
  that is not timed.
- **A drive has a cache of its own.** The same blocks read twice in a row measure that cache.
  The harness turns between two copies of each dataset for a cold run.
- **Memory bandwidth** bounds a scan of plain arrays at 50 to 55 GB/s, from 16 threads
  (exploratory).
- **The second thread of a core** gives nothing to PageRank, components, BFS and k-core, and
  helps triangles (exploratory).
- **Another job disturbs a run.** One foreign thread changed the time of a kernel by 10 to 42 %
  (exploratory). An official run needs an idle machine.

**The graphs** are in [datasets/README.md](../datasets/README.md), with their sources and
licences. The ones named here most:

| Graph | Nodes | Edges | Kind |
|---|--:|--:|---|
| com-livejournal | 4.0 M | 34.7 M | social |
| com-orkut | 3.07 M | 117.2 M | social |
| twitter-2010 | 41.65 M | 1.468 B, directed | social, one node with 2,997,469 out-edges |
| com-friendster | 65.6 M | 1.806 B | social |
| roadNet-CA | 1.97 M | 2.77 M | road |
| web-google | 0.88 M | 5.1 M, directed | web |

The com-friendster of LDBC Graphalytics is the graph of SNAP, with the same identifiers.

## The product today

### Opening a file

- **A text file of 537 M edges (9.3 GB, `kron-25`) opens in 33.3 s** on 16 threads with 8 GB of
  memory (exploratory, quiet host; #439 holds the official measurement).
- **com-friendster opens with 4.42 GB of memory at the least,** in 256 s (exploratory, #439).
- **Less memory costs bytes read.** The 26 GB of text of twitter-2010 read 74 GB with 24 GB of
  memory and 129 GB with 6 GB (exploratory, #439).
- **The lists of in-edges** of twitter-2010 take 16.5 s on 16 threads, with 24 GB or with 4 GB
  of memory (official, `bench/results/transpose/20261127T010049Z-2510b9c16c0a.jsonl`).

### Identifiers

Official, 16 threads: `bench/results/id-dictionary/20261125T220117Z-c855fdd77cf9.jsonl`, and
`20261126T042659Z-c0d7f248bb47.jsonl` for the last line.

- A dictionary of 65 M keys of 42 hexadecimal characters is built in 9.4 s and takes 24.3 bytes
  a key. Its hash function takes 2.61 bits a key.
- A look-up of a key takes 0.40 µs at the median when the file is in memory. The way back, from
  a node to its key, takes 0.11 µs. From a cold drive they take 93.8 µs (two
  reads) and 46.7 µs (one read).
- The other layout, one array of slots, needs one read for a key and two for the way back (53.8
  and 110.7 µs cold), and 28.3 bytes a key. It was not taken.
- 3.6 B look-ups, one for each end of the edges of com-friendster, take 34.1 s. With a check of
  each key they take 37.6 s.
- 500 M keys of 20 bytes are built in 76.4 s with a budget of 4 GiB, in a control group of
  5 GiB. The ledger's peak is 4.29 GB.

### Kernels against the best known implementations

**Official** (`bench/results/references/20261127T023349Z-2510b9c16c0a.jsonl`): com-orkut, plain
arrays in memory, 16 threads, median of 6. The kernels have changed since that commit, so #100
runs the table again.

| Kernel | Everygraph, s | Best other tool, s | Ratio |
|---|--:|--:|--:|
| PageRank, f64, 20 iterations | 0.505 | 0.456 (GAP) | 1.11 |
| Components | 0.0181 | 0.0127 (GAP, Afforest) | 1.43 |
| BFS, with parents | 0.0836 | 0.0156 (GAP) | 5.4 |
| Shortest paths, f64 | 0.232 | 0.185 (GAP, built for f64) | 1.25 |
| Core numbers | 0.572 | 0.455 (Parallel-KCore) | 1.26 |

**Exploratory,** quiet host, time over that of GAP. The row of PageRank is older than the lines of
48 nodes: on six graphs an iteration then took 0.62 to 1.01 of the time before. The row of the
triangles is older than the count by identifier, which takes 0.40 of the time before on
roadNet-CA.

| Kernel | com-orkut | com-livejournal | rmat-20-a570 | web-google | roadNet-CA | Issue |
|---|--:|--:|--:|--:|--:|---|
| PageRank, one iteration on the graph file, 16 threads | 0.97 | 1.3 | 1.4 | | 3.4 | #438 |
| Triangles, 16 threads | 0.81 | 1.37 | 1.05 | 1.26 | 8.7 | #838 |
| Shortest paths, 16 threads | | | 1.84 | 1.29 | 2.29 | #670 |

Shortest paths are level with GAP on one thread (0.83 to 1.03 times its time on five graphs).
BFS on plain arrays takes 1.15 to 1.83 times GAP's time on 16 threads. What is left on small
graphs and on road graphs is the fixed cost of a round (#670, #1054).

### The file against plain arrays

Time of a kernel on the graph file, resident in memory, over the same kernel on plain arrays.
Geometric mean of eight graphs, 16 threads, exploratory
([ADR 0004](adr/0004-compressed-adjacency-default.md)):

| PageRank | Components | BFS | Shortest paths | Core numbers | Read of a random list |
|--:|--:|--:|--:|--:|--:|
| 0.95 | 1.07 | 1.23 | 1.07 | 1.10 | 1.24 |

### Communities of a graph

16 threads, exploratory, a loaded host (#259). One iteration, which was the default:

| Graph | Deterministic | `--fast` |
|---|---|---|
| com-orkut | 4.09 s, Q 0.680 | 3.47 s, Q 0.661 |
| com-livejournal | 2.02 s, Q 0.7535 | 1.45 s, Q 0.7495 |

### Less memory than the graph

Official, com-friendster, 16 threads, an earlier adjacency format
(`bench/results/semi-external/20261127T002845Z-2510b9c16c0a.jsonl`). The ratios guide the
planner. The absolute times belong to that format.

| Kernel | In memory | 2 GiB | 4 GiB | 8 GiB |
|---|--:|--:|--:|--:|
| PageRank, f32, 10 iterations | 34.7 s | 51.0 s | 50.0 s | 46.8 s |

- **PageRank read from the drive takes 1.35 to 1.47 times its time in memory.** The time changes
  little with the budget. The anonymous peak was 1.70 GB in each case.
- **Components take 1.01 s against 0.48 s.** They do little work for each byte, so the drive
  bounds them.
- **Compressed lists read from the drive win over plain ones:** 14.4 s against 26.8 s for
  PageRank on twitter-2010 in both directions, because they are fewer bytes.
- **Direct reads cost 7 to 11 % on data that is already in the page cache** (exploratory), and
  they keep the page cache out of the budget.
- **Other tools in the same memory** (exploratory): up to 16 GiB on com-friendster, Everygraph
  runs components from 2 GiB and PageRank from 4 GiB. GAP, GBBS and COST run out of memory
  there.

### The same result on other machines

- PageRank and components on web-google and roadNet-CA gave one hash for each case on the
  reference machine and on free GitHub runners: Linux on AMD, Intel and arm64, macOS on arm64,
  and Windows.
  Their peaks of memory were under the estimate everywhere and equal to 0.1 MB (exploratory).
- Each run of the validation matrix checks the hashes, the peaks and that the estimates are
  monotone ([bench/README.md](../bench/README.md#the-validation-matrix)).

## Reading and writing files

- **Decompression is the slow part of a gzip file.** One gzip stream gives 0.3 to 0.6 GB/s on
  one core. The parser takes 7 to 10 GB/s on all of them.
- **A row of com-livejournal costs 1,750 instructions from text to the graph file,** 4,011 when
  the identifiers are text (`user_N`) and 3,473 when they are integers spread below 2^64
  (undirected, 8 threads, 8 GB; the peak is 1,344 MB). It took 3,530 before the build took its
  input in batches of columns. The same rows cost as much from Parquet with Snappy, and 850
  more with Zstandard, which is what its decompression takes. A nightly check holds a
  limit on these counts (`tools/check_ingest_cost.py`).
- **Direct reads help a large input that is read once,** front to back. They hurt small writes
  at the end of a temporary file.
- **Many threads that write one output file do not scale** on ext4: 32 threads are no faster
  than a few.
- **A map whose pages are in memory is as fast as the heap.** PageRank (f32) on com-orkut, 32
  threads: 0.380 s on the map, 0.375 s on the heap. So a graph in memory is a mapped graph whose
  pages are resident, and there is no separate "load".
- **Mapped pages are not a demand on memory.** The kernel takes them back when it needs them.
  Only the anonymous memory, the state for each node, must fit. A kernel that kept 4 bytes a
  node outside its ledger ran out of memory at a budget that it should fit.
- **Ask for a whole frontier before touching it.** A cold search of two steps on com-orkut went
  from 8.7 to 0.47 ms (#92).
- **A cold read of 4 KiB takes 55 to 90 µs.** The neighbours of a random node of com-friendster
  take 105 µs at the median under 3 GiB.
- **A miss in a map reads 128 KiB around the page.** `MADV_RANDOM` turns that off, and helps
  only a phase with random access whose data does not fit:
  - Level 0 of the communities of com-friendster read 0.15 times the bytes at 8 GiB, and 0.07
    to 0.09 at 4 GiB. A cold read of one list reads 8.2 KiB in place of 256.
  - When the data fits, the same advice made the layout 2.9 times slower.
  - A scan with the advice takes 1.44 to 1.58 times the time, because it loses its read-ahead.

  So the advice belongs to one phase, and the phase resets it
  ([ADR 0011](adr/0011-execution-regimes.md)).
- **There is no block cache.** At equal memory, a cache of 2.5 GiB read 305 to 331 GB where the
  map with `MADV_RANDOM` read 263 GB.

All of this section is exploratory, but for the figures of the drive. Record:
`3ee50142d:docs/FINDINGS.md`, sections "Execution regimes" and F1.

## Storage and node orders

The present format, lines of 48 nodes, and its own measurements are in
[ADR 0004](adr/0004-compressed-adjacency-default.md). What follows holds for any format of lists. Exploratory; record:
`3ee50142d:docs/FINDINGS.md`, section M1-13.

- **A kernel takes entries in batches of 8,192.** That is 1.35 to 1.38 times faster than list by
  list.
- **A list needs its own place in the index.** With an index of blocks only, a random list took
  10 to 33 µs.
- **A smaller graph is a faster graph when only it fits.** Compressed lists against plain ones
  that do not fit: PageRank 1.2 to 1.9 times faster, components and BFS on com-friendster 5.4 to
  8.8 times.
- **A web graph can be much smaller, at a price in access time.** uk-2005, bits an entry: byte
  codes 11.4, BVGraph 2.1, byte codes with zstd 2.4 at 44 µs a random list (#173). Social graphs
  take 13.5 to 23.2 bits with each codec tried.
- **The mean of the logarithm of the gaps predicts the size** of the lists (Pearson 0.998). A
  trial of an order does not need the encoder.
- **No order of the nodes is the best everywhere,** so ingest keeps the order of the file (#61).
  Size against that order:

  | Order | com-livejournal | com-orkut | twitter-2010 | com-friendster |
  |---|--:|--:|--:|--:|
  | Random | +25.8 % | +16.0 % | +31.3 % | +5.3 % |
  | By the community hierarchy | −14.2 % | −12.2 % | +7.6 % | −15.2 % |
  | Recursive bisection | −12.5 % | −16.4 % | −8.3 % | |

  Recursive bisection took 74, 282 and 9,714 s. LLP, the order of the WebGraph framework, saves
  26 % of BVGraph's bits on com-orkut.
- **A directory inside the list of a hub does not pay.** It helps only the read of the whole
  list of one hub (0.42 and 0.54 of the time) and the common neighbours of a hub (0.003). BFS,
  core numbers, PageRank and triangles gain nothing.
- **A path between two nodes takes 0.16 to 0.56 ms at the median** on com-livejournal and
  twitter-2010, with a search from both ends on one thread. The slowest hundredth, through hubs,
  takes 27 to 32 ms (#91, #1043).
- **Weights lie beside the targets.** To reach a weight through the number of its edge makes
  weighted PageRank 1.7 to 2.1 times slower.
- **A filter as a mask or as a copy.** With a mask, an iteration of PageRank on com-orkut takes
  0.91 to 2.09 times the time without a filter. On a copy of the edges that pass, it is faster at
  each share measured (1 to 90 %): 0.09 at 1 %. The copy takes 47 to 135 ms to make. So the
  number of passes decides (#834).

### The check of the blocks

What a check of each block at its first read adds to whole operations, by hash and by size of
the block ([ADR 0004](adr/0004-compressed-adjacency-default.md)). Six graphs of six families:
roadNet-CA, web-google, cit-patents, com-livejournal, com-orkut and ldbc-dota-league. One
thread; the least and the most of the six, over the same operation without a check. Counts of one
round, exploratory: `5849f45c6:lab/blocks/first/`.

Instructions of the first pass, in memory:

| Hash and block | PageRank, one iteration | Components | 16 searches | 10,000 look-ups of a list |
|---|--:|--:|--:|--:|
| **XXH3-64, 4 KiB** | +0.9 to 4.2 % | +1.7 to 6.9 % | +0.1 to 49 % | 1.2 to 4.3 times |
| XXH3-64, 16 KiB | +0.9 to 4.0 % | +1.7 to 6.6 % | +0.3 to 58 % | 1.3 to 7.9 times |
| XXH3-64, 64 KiB | +0.9 to 3.9 % | +1.6 to 6.5 % | +0.8 to 73 % | 1.4 to 14.5 times |
| XXH3-64, 256 KiB | +0.9 to 3.9 % | +1.6 to 6.5 % | +1.0 to 77 % | 1.4 to 19.7 times |
| BLAKE3, 16 KiB | +3.5 to 19.1 % | +6.5 to 31.3 % | +1.6 to 287 % | 2.5 to 35 times |
| BLAKE3, 64 KiB | +3.4 to 18.5 % | +6.3 to 30.3 % | +4.0 to 355 % | 3.0 to 67 times |
| BLAKE3, 256 KiB | +3.3 to 18.3 % | +6.2 to 30.1 % | +4.2 to 370 % | 3.0 to 92 times |

Bytes read by the first pass, from the drive, for either hash:

| Block | PageRank, one iteration | Components | One search | 10,000 look-ups of a list |
|---|--:|--:|--:|--:|
| **4 KiB** | +0 % | +0 % | +0 % | +0 % |
| 16 KiB | +0 to 27 % | +0 to 0.1 % | +0.9 to 60 % | +16 to 236 % |
| 64 KiB | +0 to 27 % | +0 to 0.6 % | +1.2 to 189 % | +20 to 735 % |
| 256 KiB | +0 to 27 % | +0 to 1.6 % | +1.3 to 254 % | +21 to 1,079 % |

- **A second pass costs nothing** on PageRank and components, and one test of a bit for each
  look-up: 0.2 to 9 % of its instructions.
- **The search that pays the most is that of ldbc-dota-league:** it reads a few of its lists, and
  they are long. The 27 % of PageRank is web-google; the other graphs are below 6 %.
- **A byte costs 0.65 instructions with XXH3-64, 3.2 with BLAKE3 and AVX2,** and 15.9 with BLAKE3
  without vector code.
- **Whole commands of the product,** one thread, against the same commands without the check
  (`dev` at `f5c3c6942`; roadNet-CA, web-google, cit-patents and com-livejournal, directed):

  | PageRank, one iteration | Components | Core numbers | Triangles | Degrees | Ingest |
  |--:|--:|--:|--:|--:|--:|
  | +0.5 to 2.3 % | +0.1 to 3.6 % | +4 to 5 % | −4 to +6 % | +4 to 14 % | +0.1 to 0.4 % |

  Core numbers, triangles and degrees read the out-list and the in-list of each node one by
  one, to merge them. There the test of the block takes some 45 instructions a list, beside the
  230 to find and read it, until all the blocks are checked. A file is 0.2 % longer.
- **The times of the first pass say the same of the two hashes,** in memory, at one thread. Five
  paired rounds, exploratory; the geometric mean of the six graphs, over no check:

  | Hash and block | PageRank, one iteration | Components | 16 searches | 10,000 look-ups of a list |
  |---|--:|--:|--:|--:|
  | **XXH3-64, 4 KiB** | +3 % | +5 % | +12 % | 3.5 times |
  | XXH3-64, 16 KiB | +1 % | +2 % | +12 % | 4.2 times |
  | XXH3-64, 64 KiB | −2 % | +1 % | +12 % | 3.4 times |
  | XXH3-64, 256 KiB | +0 % | +3 % | +11 % | 3.1 times |
  | BLAKE3, 16 to 256 KiB | +12 to 13 % | +20 to 22 % | +45 to 55 % | 11 to 17 times |

  The host had other work. On the second pass of PageRank, where a check runs the same
  instructions as no check, one graph moves by −7 to +11 % and the mean by −2 to +2 %: the four
  sizes with XXH3-64 are too near to be told apart on the full passes. The 10,000 look-ups take
  0.2 to 10 ms without a check.
- **From the drive, at one thread, the noise is larger than the cost of XXH3-64.** The mean of the
  six graphs is −4 to +4 % on the first pass of PageRank and −2 to +3 % on that of components
  (BLAKE3: −1 to +12 % and +10 to +19 %), where one graph moves by −15 to +15 % on the second
  pass, which checks nothing. Searches and look-ups move by more, and are not in a table. At
  16 threads the noise was larger than the cost in memory too (#100).

## Communities: order, sub-rounds, refinement

The rule of the algorithm is [ADR 0015](adr/0015-leiden-visiting-order.md). Exploratory unless a
line says other; record: `3ee50142d:docs/FINDINGS.md`, sections B2, M1-02, M1-03, M1-04, F3-02
and F3-05.

- **In the fast mode a sweep in the order of the identifiers loses quality:** 2.0 to 2.1 points of Q
  on com-livejournal and com-orkut, one iteration. In the deterministic mode it does not
  ([below](#the-order-of-the-visits)). So the blocks of nodes are visited in an order
  drawn from the seed, which takes 1.4 to 1.6 times the time. An order that follows the locality
  of the graph loses 0.5 to 1 point against it on com-orkut (#61).
- **Refinement takes the best gain among the well-connected.** Against that, the random choice of
  the original algorithm is on no family better by more than the noise
  ([below](#the-default-of-the-communities)).
- **A last step splits what is not connected.** It is needed: it made 27 more communities on
  com-livejournal and 476 on com-friendster. After it, no community is disconnected.
- **The number of sub-rounds** of a sweep is `clamp(next_pow2(n / 65,536), 4, 1,024)`, where `n`
  is the number of nodes of the level that have an edge. A small fixed number raises the work
  1.4 to 2.3 times. The size of a block comes from the counts of the graph too: a fixed 4,096
  nodes collapsed one run of com-orkut to Q 0.0029.
- **Heavy vertices move one at a time.** On the coarse levels of com-friendster three vertices
  hold 24.3, 22.8 and 18.8 % of the weight. Two of them that move at once each join the place
  that the other leaves, and lose `2·k_u·k_v / (2m)²` together. Without a rule, Q was between
  0.4456 and 0.6037 over 50 runs. When a vertex above 0.001 of the total weight moves alone, it
  is 0.6034. The cost of the rule was not measured.
- **Swaps of two neighbours are prevented.** Without that, roadNet-CA stays at Q 0.7222 in place
  of 0.9921. The price is about 1 % of Q on ldbc-graph500-22 (#455).
- **com-friendster has Q 0.605** after one iteration of the deterministic mode.
- **An iteration has no limit on its levels.** With the ten that it had, a road graph and a grid at
  a low resolution stopped while nodes still merged ([europe-osm](#the-default-of-the-communities)).

**Refinement in the blocks of local moving** has the quality of a sub-round drawn for each node on
most graphs, and loses a little on long chains. In none of 18 cases is its median Q, over 7 seeds,
below the range of the other rule: web-google,
roadnet-ca, com-livejournal and com-orkut with the best gain at one and three iterations and with
the random gain at one, and web-google, soc-epinions1 and cit-patents with directions, both
gains. On roadnet-ca it is above, by 0.0001 to 0.0002. The weakest case is soc-epinions1: lower on
5 and 6 seeds of 7, by a mean of 0.0004 and 0.0005, where the seeds spread over 0.016. One hash at
1, 4 and 16 threads. (`bench/results/refinement-ooc/exploratory/`, `20261228-quality`,
`-ending-order` and `-hash`; raw lists in memory, a limit of 8 GiB, seeds 11 to 17.)

Two families show a difference that the seeds confirm (`20261228-ending-order-paths`, seeds from 21).
Median Q, with the least and the largest:

| Graph | Iterations | A draw for each node | A draw for each block | Lower on |
|---|--:|---|---|--:|
| Path of 300,000 nodes, ids in order, best gain | 1 | 0.99575 [0.99569, 0.99583] | 0.99516 [0.99509, 0.99520] | 7 of 7 |
| The same, random gain | 1 | 0.99568 [0.99564, 0.99574] | 0.99502 [0.99490, 0.99506] | 7 of 7 |
| europe-osm, best gain | 3 | 0.99892 [0.99892, 0.99893] | 0.99891 [0.99890, 0.99891] | 5 of 5 |
| europe-osm, best gain | 1 | 0.99838 [0.99837, 0.99839] | 0.99850 [0.99848, 0.99852] | 0 of 5 |

**An iteration ends when refinement joins nothing,** not when no node moves. With the second rule,
these runs ended on a level where a community still held several refined nodes. Median Q over
seeds 11 to 17, and instructions as a ratio (`20261228-ending-rule`, `-counter`,
`-instructions`; forest-20: `-ending-forest`, seeds 21 to 25):

| Graph | Iterations | Iterations cut short | When no node moves | When refinement joins nothing | Instructions |
|---|--:|--:|--:|--:|--:|
| nested-sbm-0.2 | 1 | 5 of 7 | 0.78997 | 0.85012 | 1.03 to 1.04 |
| nested-sbm-0.2 | 3 | 19 of 21 | 0.78997 | 0.85012 | 1.07 to 1.09 |
| nested-sbm-0.4 | 1 | 6 of 7 | 0.80052 | 0.80052 | 0.99 to 1.00 |
| nested-sbm-0.4 | 3 | 20 of 21 | 0.80052 | 0.80052 | 1.02 |
| lfr-0.2 | 3 | 14 of 21 | 0.77819 | 0.77830 | 1.12 to 1.14 |
| lfr-0.4 | 3 | 14 of 21 | 0.58064 | 0.58080 | 1.14 to 1.15 |
| lfr-0.6 | 3 | 12 of 21 | 0.38101 | 0.38107 | 1.03 to 1.09 |
| lfr-0.7 | 3 | 12 of 21 | 0.28341 | 0.28341 | 1.00 to 1.04 |
| web-google | 3 | 2 of 21 | 0.97812 | 0.97812 | 1.00 |
| com-orkut | 1 | 1 of 7 | 0.67523 | 0.67523 | 1.00 |
| com-orkut | 3 | 11 of 21 | 0.69269 | 0.69279 | 1.00 |
| forest-20 | 1 | 5 of 5 | 0.99971 | 0.99971 | 1.10 |
| forest-20 | 3 | 15 of 15 | 0.99971 | 0.99971 | 1.57 |

- On nested-sbm-0.4 the seeds 1 to 7 show the gain: 3 of them ended at 0.596 to 0.598, and all 7
  now reach 0.80052 (`20261228-ending-seeds-1-7`).
- **On a forest the rule costs and gives nothing.** A run on forest-20 builds 10 levels in place of
  7 or 8, and with three iterations 30 in place of 11 or 12. The partition is the same, bit for
  bit, with each seed. Two planted graphs of 300,000 nodes take 1.16 and
  1.22 times the instructions with three iterations, for a small gain of Q.
- **Now a forest pays for one iteration.** No edge leaves a community there, so no later iteration
  can move a node, and none is run: the same bits. On forest-20 the default takes 1.11 to 1.17
  times the instructions of the earlier default, in place of 3.03 to 3.05, and 1.00 times those of
  one iteration (seeds 31 to 33, `bench/results/leiden-default/exploratory/20261230-forest.jsonl.xz`).
  One edge between two communities is enough for every iteration to run.
- Q falls in none of 224 pairs of runs, those with the random gain included. One iteration of the
  LFR graphs and of web-google, and all of roadnet-ca and com-livejournal, give the same partition.

### Communities below the memory of the graph

**The reads of level 0, and of the first quotient graph** (#1134). In stores, the bytes read over
the size of the data: direct reads of windows of 256 KiB, 16 threads, cold, a limit of 2 GiB, one
iteration, seed 11. "Before" draws a sub-round of refinement for each node. The model of a sweep
reads each block of the schedule once, in whole pages of 4 KiB. (`20261228-reads-after` and
`-reads-before`.)

| Graph | A sweep, by the model | Sweeps, least to most | Refinement: before → now | Level 0: before → now | First quotient graph | By its model |
|---|--:|--:|--:|--:|--:|--:|
| web-google | 1.18 | 1.19 to 1.23 | 16.18 → 1.11 | 23.0 → 8.0 | 154.3 | 154.3 |
| roadnet-ca | 1.64 | 1.94 to 2.27 | 33.11 → 1.67 | 65.5 → 34.5 | 202.1 | 201.9 |
| com-livejournal | 1.20 | 1.17 to 1.25 | 53.92 → 1.15 | 63.2 → 10.5 | 76.2 | 76.3 to 77.8 |
| com-orkut | 1.20 | 1.19 to 1.25 | 33.35 → 1.18 | 42.7 → 10.5 | 24.2 | 23.5 to 28.0 |
| rmat-20-a570 | 1.24 | 1.27 to 1.30 | 15.43 → 1.17 | 21.3 → 7.0 | 42.3 | 42.0 to 42.3 |
| forest-20 | 1.33 | 1.61 to 1.74 | 16.67 → 1.34 | 25.2 → 10.1 | 541.4 | 541.4 |

- **The present default reads about three times as much,** for it has three iterations, and its
  refinement reads each list once more, for the cuts. With windows of 64 KiB, 4 threads and
  seed 31, one iteration before and now: refinement 1.11 → 2.11 stores on web-google and 1.48 → 2.49
  on com-youtube, and the whole run 161 → 480 and 213 → 630 (`20261230-reads`).
- **The bytes do not follow the budget:** refinement reads the same within 0.04 stores at 1 GiB
  and 512 MiB, and each run that ends has the hash of the run in memory. These budgets are above
  what level 0 holds on these graphs (0.05 to 0.18 GB). A tight one is not tried: com-friendster
  at 16, 8 and 4 GiB has not run, nor twitter-2010 (#1134).
- **The first quotient graph is the largest read of a run.** It is built from the lists of the
  members of each community, so nearly every list costs a page of its own. Its model walks the
  members and counts those pages. For com-friendster it says at most 27 stores for one walk.
- **In one pass, in the order of the nodes,** the same build reads one store by the model. What
  leaves the memory is written once and read once: at most 58 GB each way on com-friendster, with
  records of 16 bytes. Not built (#60).
- **The model holds on one thread.** A worker takes a reader for each 256 nodes, and one that gets
  the reader of another worker reads the page at the cut again. The first sweep of roadnet-ca
  reads 1.63 stores on 1 thread, 1.9 on 4 and 2.6 to 2.7 on 16, and that of europe-osm 2.22 and
  3.57 on 1 and 16. It shows where the lists are short and the blocks small
  (`20261228-readers`).

**The time.** The prototype of the asynchronous mode on com-friendster, official
(`3ee50142d:bench/results/ooc-leiden/`), against 74.8 s in memory:

| 16 GiB | 8 GiB | 5 GiB | 4 GiB |
|--:|--:|--:|--:|
| 1.17 | 2.34 | 2.88 | 3.49 |

- **The entries go into buckets in one pass** to build the next level, and each next level is a
  mapped file. That part follows the budget.
- **Local moving pays there,** because the prototype reads lists in a random order: 6.0 to 12.8
  times the store in a sweep. In the order of the present schedule it reads 1.04 times the store.
- **With refinement in the same blocks,** in a prototype, level 0 of com-friendster at 8 GiB reads
  83.7 GB in place of 296, in 0.37 to 0.41 of the time. Without refinement it reads 63.2.
- **A copy of the graph in the new order** gave 1.28 and 1.43 at 8 and 4 GiB. It stays the way
  out when the blocks are not enough.
- **The refinement of pLeidenR,** where each node draws one neighbour, loses quality on most
  graphs and makes the next level up to 2.6 times larger.

## Quality of the communities

These rows are of the rule before #455: one iteration, which was the default, and three, with a
refinement that did not ask for good connection. What the default gives now is in
[the next section](#the-default-of-the-communities).

Leiden beside NetworKit (`ParallelLeiden` and `PLM`), igraph (Leiden and multilevel), leidenalg and
GVE-Leiden. Exploratory; no measure here depends on the load. Every tool runs with its own
defaults on the same graph: no loops, no directions, a pair counted once or by the sum of its
weights. The resolution is 1, with 7 seeds. [oracle/README.md](../oracle/README.md#the-quality-of-the-communities)
has the tools, the measures and the commands; the rows are in `bench/results/quality/exploratory/`.
Those of Everygraph are in the three files that end with `9ec9131c3be3`, the revision of the
harness; the program is that of `4e7a842e5`, and its code of Leiden is that of `4473b28db`. In the
other files only the rows of the references count: those of Everygraph come from an earlier rule.
leidenalg did not run on com-livejournal, cit-patents and dblp-author-paper.

The numbers are the mean Q. A difference in **bold** is one that the seeds show: an exact
permutation test on the two sets of seeds gives p < 0.01.

| Graph | Kind | 1 iteration | 3 iterations | `--fast` | Best reference | 1 iteration − best | 3 iterations − best |
|---|---|--:|--:|--:|---|--:|--:|
| karate | social | 0.4185 | 0.4198 | 0.4188 | NetworKit Leiden 0.4198 | −0.0013 | +0.0000 |
| ego-facebook | social | 0.8350 | 0.8356 | 0.8352 | NetworKit Leiden 0.8357 | **−0.0007** | −0.0001 |
| com-youtube | social | 0.7222 | 0.7298 | 0.7222 | NetworKit Leiden 0.7313 | **−0.0090** | −0.0015 |
| com-livejournal | social | 0.7521 | 0.7696 | 0.7533 | NetworKit Leiden 0.7671 | **−0.0149** | +0.0026 |
| web-google | web | 0.97755 | 0.97811 | 0.97748 | NetworKit Leiden 0.97818 | **−0.00063** | **−0.00006** |
| roadnet-ca | road | 0.99232 | 0.99317 | 0.99230 | NetworKit Leiden 0.99315 | **−0.00083** | +0.00002 |
| synth-bipartite-300x200 | bipartite | 0.2519 | 0.2690 | 0.2342 | leidenalg 0.2648 | **−0.0129** | +0.0042 |
| dblp-author-paper | bipartite | 0.7897 | 0.8208 | 0.7890 | NetworKit Leiden 0.8177 | **−0.0280** | **+0.0031** |
| w-karate | weighted | 0.4264 | 0.4288 | 0.4312 | GVE-Leiden 0.4312 | −0.0048 | −0.0024 |
| wiki-clickstream | weighted | 0.8449 | 0.8530 | 0.8446 | NetworKit Leiden 0.8523 | **−0.0074** | **+0.0007** |
| soc-epinions1 | directed | 0.4477 | 0.4547 | 0.4465 | NetworKit Leiden 0.4515 | −0.0038 | **+0.0032** |
| cit-patents | directed | 0.8106 | 0.8349 | 0.8100 | igraph Leiden 0.8332 | **−0.0226** | **+0.0018** |

- **One iteration is below the best reference** by 0.0006 to 0.028 where the
  seeds show it. The references run two or three.
- **With three iterations** it is above the best reference on four graphs, below on one by
  0.0001, and on the other seven the seeds do not tell them apart.
- **`--fast` has the quality of the deterministic mode,** at one iteration each: of these twelve
  graphs, the seeds tell them apart on web-google, where it is 0.0001 below, and on the synthetic
  bipartite graph, where it is 0.018 below. Of the planted graphs below, they do on
  planted-20x100-80-8, where it is 0.014 below, and on lfr-0.2 and lfr-0.4, where it is 0.0002 and
  0.0001 above.
- **No community of ours is disconnected.** The two Louvain programs, `PLM` and igraph's
  multilevel, leave some in 56 of their 154 partitions each.
- **Two seeds give partitions that differ far more than their Q.** The element-centric likeness
  of two runs of one iteration is 0.94 on web-google, 0.56 on roadnet-ca, 0.52 on com-livejournal,
  0.45 on cit-patents and 0.40 on dblp-author-paper. The references have 0.38 to 0.98 on those
  graphs. Three iterations add 0.02 to 0.15.
- **The groups that SNAP knows** are inside our communities, which are far larger: the community
  that fits one best holds 0.97 of it on com-livejournal and 0.86 on com-youtube, with a mean
  precision of 0.11 and 0.01. No tool is above 0.17 and 0.021.

**Graphs with planted groups.** The likeness is a mean too; `oracle-ref quality report` prints
medians.

| Graph | 1 iteration | 3 iterations | `--fast` | Best reference | 1 iteration − best | Likeness to the planted groups: 1 iteration, best |
|---|--:|--:|--:|---|--:|---|
| planted-20x100-80-8 | 0.2660 | 0.2851 | 0.2517 | igraph Leiden 0.2840 | **−0.0180** | not kept |
| lfr-0.2 | 0.7782 | 0.7783 | 0.7783 | igraph Leiden 0.7783 | **−0.00018** | 0.70, 0.72 |
| lfr-0.4 | 0.5807 | 0.5808 | 0.5808 | igraph Leiden 0.5809 | **−0.00023** | 0.55, 0.56 |
| lfr-0.6 | 0.3805 | 0.3810 | 0.3803 | igraph Leiden 0.3811 | **−0.00060** | 0.33, 0.34 |
| lfr-0.7 | 0.2782 | 0.2837 | 0.2783 | igraph Leiden 0.2831 | **−0.00486** | 0.20, 0.20 |
| nested-sbm-0.2 | 0.8501 | 0.8501 | 0.8501 | 6 of 6 tools 0.8501 | +0.0000 | 1.00, 1.00 |
| nested-sbm-0.4 | 0.8005 | 0.8005 | 0.8005 | 5 of 6 tools 0.8005 | +0.0000 | 1.00, 1.00 |
| nested-sbm-0.6 | 0.7514 | 0.7514 | 0.7514 | 6 of 6 tools 0.7514 | +0.0000 | 1.00, 1.00 |
| nested-sbm-0.7 | 0.7248 | 0.7248 | 0.7248 | 6 of 6 tools 0.7248 | +0.0000 | 1.00, 1.00 |

**Neither of two other orders of the nodes gives a higher Q than the published one.** On web-google,
roadnet-ca and wiki-clickstream, with one iteration and with three, the seeds never show ids at
random, or an order by recursive bisection, above the ids as published. They show them below in
three cases, all with one iteration: roadnet-ca at random by 0.0002 and by bisection by 0.0001, and
wiki-clickstream by bisection by 0.0007. So an ingest does not number the nodes again for the sake
of the communities.

com-orkut, europe-osm, twitter-2010 and com-friendster are not measured this way (#61).

## The default of the communities

The default is three iterations with the well-connected refinement. Local moving stops at a sweep
that gains at most a tenth of the first sweep of its level, and the levels have no limit. The rule
that chose it is in [ADR 0015](adr/0015-leiden-visiting-order.md). Exploratory; the machine had
other work, and the variants ran in turn. Q, the levels and the communities do not depend on the
load. Rows: `bench/results/leiden-default/exploratory/`.

**How the choice was made** (#455).

1. The rule was in the issue before any run: the cheapest variant that is on no family below the
   best reference by more than the spread between seeds. It did not define the spread.
2. 101 sets of options ran: the iterations, the refinement, the rule that stops a sweep, the limit
   on the levels, prolongation (the last communities move again on the finer levels), and when the
   communities are split. 65 of them had seven seeds or more on eight graphs or more.
3. The finalists were chosen on seeds 11 to 17, where the spread was the larger of the two ranges
   over seven seeds. On seeds 21 to 27, two that had passed did not: this default, and the same with
   two iterations and prolongation. Each lost on lfr-0.2 and lfr-0.4, where the reference moves by a
   few 0.00001 between seeds. This default was also 0.0039 below on karate, where the reference
   gives one Q with every seed: seed 22 ends at 0.39218.
4. **After both batches were seen,** three things were added: the spread is 2.7 standard deviations
   of the best reference over its seeds; the default keeps the levels, which excludes
   prolongation; and a gap under 0.0002 on one family does not refuse a variant. By this spread,
   seeds 21 to 27 refuse the default on karate too.
5. **No dated trace shows that these three were written before the rows of the last check.** All is
   of 30 December 2026. The rows of the small graphs were complete at 10:10, and those of the four
   middle graphs at 10:17. The first file with the 2.7 standard deviations is a program of commit
   `6f9e5cdb9`, of 10:45. The sentence on 0.0002 is first in commit `f1c19c00c`, of 11:01. It
   decides the choice: without it the default is refused, by 0.00012 on lfr-0.4.
6. The last check ran four variants on seeds that nothing had used: 31 to 51, and 31 to 37 on
   com-orkut and europe-osm. com-livejournal, cit-patents and dblp-author-paper had 31 to 37 too
   when their first table was written, and got 38 to 51 after it: no verdict changed.
7. A review then found that joint moves can lose ([below](#moves-that-lose-together)). The repair
   changes every result, so the rule was asked again, word for word, on seeds 101 to 121.

**The last check.** Mean Q less that of the best reference, in units of 0.00001. **Bold:** below by
more than the spread. ≠: an exact permutation test tells the two sets of seeds apart (p < 0.01).
"Before" is one iteration with at most ten levels; "two, prolonged" is two iterations that stop at a
half, with prolongation. "Chosen" is the default as this check chose it: the repair of the joint
moves came after it, and [the same check with the repair](#moves-that-lose-together) is below.

| Graph | Family | Best reference | Spread | Before | Before, no cap | **Chosen** | Two, prolonged |
|---|---|---|--:|--:|--:|--:|--:|
| karate | social | leidenalg 0.41979 | 0.0 | **−38.7** | **−38.7** | 0 | 0 |
| ego-facebook | social | NetworKit Leiden 0.83570 | 31.9 | **−74.5** ≠ | **−74.5** ≠ | −7.5 | −4.2 |
| com-youtube | social | NetworKit Leiden 0.73126 | 283.0 | **−764.8** ≠ | **−764.8** ≠ | −6.1 | +48.5 |
| com-livejournal | social | NetworKit Leiden 0.76705 | 538.3 | **−1573.7** ≠ | **−1573.7** ≠ | +151.5 | +224.5 |
| com-orkut | social | NetworKit Leiden 0.68214 | 2156.6 | −815.6 | −815.6 | +1153.1 ≠ | +1228.7 ≠ |
| web-google | web | NetworKit Leiden 0.97818 | 2.1 | **−62.9** ≠ | **−62.9** ≠ | −1.2 | **−2.7** ≠ |
| roadnet-ca | road | NetworKit Leiden 0.99315 | 5.6 | **−84.7** ≠ | **−82.5** ≠ | +1.1 | −2.4 |
| europe-osm | road | NetworKit Leiden 0.99903 | 0.1 | **−52.9** ≠ | **−9.2** ≠ | +0.4 ≠ | **−0.3** ≠ |
| synth-bipartite-300x200 | bipartite | leidenalg 0.26480 | 1132.2 | **−1349.0** ≠ | **−1349.0** ≠ | +353.4 | +72.9 |
| dblp-author-paper | bipartite | NetworKit Leiden 0.81769 | 111.2 | **−2807.8** ≠ | **−2804.7** ≠ | +307.0 ≠ | +452.1 ≠ |
| w-karate | weighted | GVE-Leiden 0.43120 | 0.0 | **−108.2** | **−108.2** | +45.6 | +101.2 |
| wiki-clickstream | weighted | NetworKit Leiden 0.85233 | 58.3 | **−763.0** ≠ | **−763.0** ≠ | +37.2 ≠ | +45.2 ≠ |
| soc-epinions1 | directed | NetworKit Leiden 0.45154 | 549.4 | **−730.4** ≠ | **−730.4** ≠ | −20.0 | −98.5 |
| cit-patents | directed | igraph Leiden 0.83318 | 108.6 | **−2181.3** ≠ | **−2181.0** ≠ | +194.6 ≠ | +427.9 ≠ |
| planted-20x100-80-8 | planted | igraph Leiden 0.28399 | 1212.8 | **−1982.9** ≠ | **−1982.9** ≠ | +294.5 | +3.4 |
| lfr-0.2 | planted | igraph Leiden 0.77834 | 2.3 | **−14.5** ≠ | **−14.5** ≠ | **−3.6** ≠ | **−5.4** ≠ |
| lfr-0.4 | planted | igraph Leiden 0.58089 | 8.8 | **−26.1** ≠ | **−26.1** ≠ | **−12.1** ≠ | **−10.7** ≠ |
| lfr-0.6 | planted | igraph Leiden 0.38109 | 18.6 | **−73.0** ≠ | **−73.0** ≠ | −7.3 | −5.8 |
| lfr-0.7 | planted | igraph Leiden 0.28306 | 570.9 | −519.5 ≠ | −519.5 ≠ | +76.3 | +45.3 |
| nested-sbm-0.2 | planted | NetworKit Leiden 0.85012 | 0.0 | 0 | 0 | 0 | 0 |
| nested-sbm-0.4 | planted | NetworKit Leiden 0.80052 | 0.0 | 0 | 0 | 0 | 0 |
| nested-sbm-0.6 | planted | NetworKit Leiden 0.75144 | 0.0 | 0 | 0 | 0 | 0 |
| nested-sbm-0.7 | planted | NetworKit Leiden 0.72477 | 0.0 | 0 | 0 | 0 | 0 |

- **On these seeds the default fails on one family, the planted graphs:** by 0.00004 on lfr-0.2 and
  by 0.00012 on lfr-0.4. A gap under 0.0002 of modularity on one family is one that no person can see, so it is
  still the default.
- **It is above every reference** by more than the spread on europe-osm, dblp-author-paper,
  w-karate and cit-patents.
- **What was the default fails on 17 of the 23 graphs.**

**What it costs and gives.** Mean Q of the default and its standard deviation over the seeds, in
units of 0.00001; then the default over what was the default, medians over the seeds, where "a →
b" are the two values. The small graphs ran on 1 thread, com-youtube, web-google, roadnet-ca and
wiki-clickstream on 4, the five largest on 14 up to seed 37 and on 8 after it (europe-osm: 14 up to
seed 36).

| Graph | Q | Its σ | Instructions | Time | Peak memory | Sweeps of level 0 | Levels | Communities | Of under 10 nodes |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| karate | 0.41979 | 0.0 | 2.72 | 1.42 | 1.12 | 4 → 6 | 3 → 3 | 4 → 4 | 2 → 2 |
| ego-facebook | 0.83562 | 10.4 | 2.45 | 2.15 | 1.01 | 5 → 10 | 6 → 6 | 15 → 15 | 0 → 0 |
| com-youtube | 0.73120 | 154.9 | 2.56 | 2.14 | 1.04 | 6 → 10 | 7 → 7 | 5,500 → 4,876 | 4,185 → 3,763 |
| com-livejournal | 0.76857 | 183.8 | 2.37 | 2.23 | 1.01 | 6 → 13 | 8 → 7 | 1,498 → 1,515 | 717 → 676 |
| com-orkut | 0.69368 | 314.8 | 2.26 | 2.35 | 1.01 | 6 → 12 | 8 → 8 | 28 → 26 | 0 → 0 |
| web-google | 0.97816 | 1.2 | 2.65 | 2.55 | 1.06 | 4 → 7 | 8 → 8 | 3,084 → 3,208 | 2,252 → 2,252 |
| roadnet-ca | 0.99316 | 2.2 | 2.15 | 1.66 | 1.04 | 13 → 11 | 10 → 11 | 3,028 → 3,011 | 2,595 → 2,595 |
| europe-osm | 0.99904 | 0.1 | 2.33 | 1.39 | 1.02 | 4 → 38 | 10 → 13 | 12,909 → 2,950 | 0 → 0 |
| synth-bipartite-300x200 | 0.26833 | 378.9 | 2.29 | 1.97 | 1.04 | 8 → 15 | 6 → 6 | 10 → 10 | 0 → 0 |
| dblp-author-paper | 0.82076 | 31.7 | 2.42 | 2.33 | 1.07 | 5 → 11 | 10 → 9 | 201,333 → 204,001 | 197,421 → 199,860 |
| w-karate | 0.43165 | 564.8 | 2.76 | 1.65 | 1.08 | 4 → 6 | 3 → 3 | 4 → 4 | 2 → 2 |
| wiki-clickstream | 0.85270 | 29.4 | 2.33 | 2.10 | 1.01 | 5 → 10 | 9 → 8 | 4,371 → 4,448 | 4,286 → 4,342 |
| soc-epinions1 | 0.45134 | 569.2 | 2.49 | 2.38 | 1.02 | 7 → 14 | 6 → 6 | 645 → 576 | 524 → 481 |
| cit-patents | 0.83513 | 47.1 | 2.27 | 1.81 | 1.03 | 7 → 12 | 10 → 10 | 3,679 → 3,677 | 3,589 → 3,589 |
| planted-20x100-80-8 | 0.28694 | 323.6 | 2.19 | 2.06 | 1.00 | 9 → 20 | 6 → 6 | 16 → 16 | 0 → 0 |
| lfr-0.2 | 0.77830 | 2.8 | 2.55 | 2.48 | 1.00 | 4 → 6 | 5 → 5 | 125 → 125 | 0 → 0 |
| lfr-0.4 | 0.58077 | 5.5 | 2.32 | 2.34 | 1.00 | 5 → 7 | 5 → 5 | 93 → 93 | 0 → 0 |
| lfr-0.6 | 0.38101 | 13.4 | 2.09 | 2.08 | 1.01 | 6 → 10 | 7 → 6 | 61 → 59 | 0 → 0 |
| lfr-0.7 | 0.28382 | 128.6 | 2.21 | 2.13 | 1.01 | 7 → 14 | 7 → 7 | 42 → 42 | 0 → 0 |
| nested-sbm-0.2 | 0.85012 | 0.0 | 2.34 | 2.23 | 1.00 | 5 → 7 | 6 → 6 | 10 → 10 | 0 → 0 |
| nested-sbm-0.4 | 0.80052 | 0.0 | 2.25 | 2.01 | 1.00 | 5 → 8 | 6 → 5 | 10 → 10 | 0 → 0 |
| nested-sbm-0.6 | 0.75144 | 0.0 | 2.23 | 2.06 | 1.00 | 7 → 10 | 5 → 5 | 10 → 10 | 0 → 0 |
| nested-sbm-0.7 | 0.72477 | 0.0 | 2.35 | 2.08 | 1.01 | 7 → 9 | 4 → 4 | 10 → 10 | 0 → 0 |

By family, the geometric mean over its graphs:

| | Social | Web | Road | Bipartite | Weighted | Directed | Planted |
|---|--:|--:|--:|--:|--:|--:|--:|
| Instructions | 2.47 | 2.65 | 2.24 | 2.35 | 2.53 | 2.38 | 2.28 |
| Time (exploratory) | 2.03 | 2.55 | 1.52 | 2.15 | 1.86 | 2.07 | 2.16 |
| Peak memory | 1.04 | 1.06 | 1.03 | 1.05 | 1.04 | 1.03 | 1.00 |
| Instructions of two, prolonged | 2.12 | 2.39 | 2.04 | 2.03 | 2.29 | 2.00 | 1.98 |

- **The memory:** the refinement holds more for each node than before
  ([the state of a level](#the-state-of-a-level)). The peaks of this table are those of the kernel
  alone, where the state shows
  on graphs whose peak is on level 0, and not where the quotient graphs hold more.
- **A sooner or a better answer:** [the three qualities](#the-three-qualities).
- **com-friendster is missing:** it has not run with the present default.

**europe-osm: the limit of ten levels was the cause.** With one iteration, each of its levels
leaves about half of the nodes. After ten, 47,353 communities were left that still merged: the
result was cut into 12,876 communities by the limit, and not by the graph. Without the limit the
same iteration has 14 levels:

| europe-osm, one iteration, seed 11 | Levels | Communities | Q | Instructions |
|---|--:|--:|--:|--:|
| At most ten levels | 10 | 12,876 | 0.99850 | 1.00 |
| No limit | 14 | 3,017 | 0.99894 | 1.00 |

NetworKit's Leiden, the best reference, has 3,117 to 3,144 communities and Q 0.99903. The default
reaches it. roadnet-ca, cit-patents and dblp-author-paper met the limit too, and lost at most
0.0001 by it.

**The rule that stops the sweeps matters little** between a twentieth and a fifth. Three iterations
with the refinement by best gain, seeds 11 to 17, mean over the graphs of a family of the gap to
the best reference, in units of 0.00001; more is better:

| A level stops at a sweep that gains at most | Social | Web | Road | Bipartite | Weighted | Directed | Planted | Instructions |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| a fixed share of the whole, 0.01 to 10⁻¹³ by level (before) | −6.6 | −5.2 | +0.2 | +204 | +31 | −23 | +21 | 1.00 |
| 0.05 of its first sweep | −6.8 | −5.1 | +2.3 | +502 | +28 | −18 | +32 | 1.00 |
| **0.1 of its first sweep** | −2.2 | −6.4 | +2.5 | +481 | +25 | −7 | +38 | 0.99 |

A fifth lost on the directed graphs (14 graphs, −55 against −7 at a tenth). With the present
refinement, a half was below a tenth on the social, bipartite and directed graphs, by 0.0002 to 0.005,
for 0.98 of the instructions. By the rule of the choice a fifth fails on the planted graphs alone,
as a tenth does, and takes 0.99 of its instructions: why it is not the default is in ADR 0015, "The
default".

**The refinement.** Three iterations and a stop at a tenth, seeds 11 to 17, against the refinement of
the default:

| Refinement | Graphs | Above, as the seeds show | Below, as the seeds show | Instructions |
|---|--:|---|---|--:|
| a random choice among the well-connected (the original); cit-patents on seeds 21 to 27 | 19 | none | roadnet-ca by 0.00007 | 0.97 to 1.42 |
| the best gain, with no test of good connection (before) | 23 | none | web-google by 0.00005 | 0.93 to 0.98 |

The rows of all but the last check, with the programs that judged them, are in git at
`41021733c:lab/455-default/`.

### Moves that lose together

All the nodes of a sub-round decide on the same state, so many can join one community at once, each
with a gain that is true only alone. The four rules against it, and what goes wrong without each,
are in [ADR 0015](adr/0015-leiden-visiting-order.md) ("Joint moves"). Exploratory; Q does not depend
on the load. Rows: `20261230-repair-*`.

**The rule of the choice, asked again** with the repair, on seeds 101 to 121, which no build had
seen before. The columns are as in the last check, in units of 0.00001; after ± is the standard
error. The small graphs ran on 1 thread, the four middle ones on 3.

| Graph | Family | Spread | As it was chosen | **Now** | Now less chosen, seed by seed | Instructions |
|---|---|--:|--:|--:|--:|--:|
| karate | social | 0.0 | 0 | 0 | 0 | 1.01 |
| ego-facebook | social | 31.9 | **−58.3** | +2.2 | +60.5 ± 50.6 | 1.01 |
| com-youtube | social | 283.0 | −119.4 | −111.9 | +7.4 ± 7.7 | 1.02 |
| web-google | web | 2.1 | −0.8 | +1.8 ≠ | +2.5 ± 0.2 | 1.02 |
| roadnet-ca | road | 5.6 | +0.9 | +3.8 ≠ | +2.9 ± 0.6 | 1.03 |
| synth-bipartite-300x200 | bipartite | 1132.2 | +338.6 | +327.3 | −11.3 ± 91.6 | 1.00 |
| w-karate | weighted | 0.0 | +111.9 | +111.9 | 0 | 1.01 |
| wiki-clickstream | weighted | 58.3 | +48.9 ≠ | +52.6 ≠ | +3.7 ± 2.8 | 1.02 |
| soc-epinions1 | directed | 549.4 | −68.3 | −28.0 | +40.3 ± 16.8 | 1.01 |
| planted-20x100-80-8 | planted | 1212.8 | +294.0 | +273.4 | −20.7 ± 72.2 | 1.00 |
| nested-sbm-0.2 | planted | 0.0 | 0 | 0 | 0 | 1.01 |
| nested-sbm-0.4 | planted | 0.0 | 0 | 0 | 0 | 1.01 |
| nested-sbm-0.6 | planted | 0.0 | 0 | 0 | 0 | 1.00 |
| nested-sbm-0.7 | planted | 0.0 | 0 | 0 | 0 | 1.00 |
| lfr-0.2 | planted | 2.3 | **−737.3** | **−2.4** | +735.0 ± 732.7 | 0.99 |
| lfr-0.4 | planted | 8.8 | **−12.6** ≠ | −7.2 ≠ | +5.4 ± 1.4 | 0.99 |
| lfr-0.6 | planted | 18.6 | −5.8 | −3.9 | +1.9 ± 2.7 | 1.00 |
| lfr-0.7 | planted | 570.9 | +101.9 | +110.0 | +8.1 ± 11.0 | 1.00 |

- **With the repair the default fails on one graph, lfr-0.2,** by 0.000024 where the spread is
  0.000023. That is one family, and under 0.0002: the default stays.
- **Without it, it would have failed on two families.** Seed 103 of lfr-0.2 ends at 0.624, where
  every other seed gives 0.778, and one seed of ego-facebook at 0.825 in place of 0.836. The seeds
  of the last check had shown no such run.
- **No graph is worse as the seeds show.** planted-20x100-80-8 is lower by 0.0002, with a standard
  error of 0.0007. On 2,000 pairs of seeds (1001 to 3000) it is higher by 0.0003, with one of 0.0001.
- **The cost** is 0.99 to 1.03 times the instructions, and the same peak memory.
- **More small communities stand.** On the same seeds soc-epinions1 has 754 in place of 624, and
  com-youtube 5,461 in place of 4,929; most of the new ones have fewer than 10 nodes. It is the rule
  that lets a node leave for a community of its own: without it they are 619, and 4,606 on seven
  seeds where all the rules have 5,355. So the numbers of communities in
  [the table above](#the-default-of-the-communities) are lower than those of now.

**At other resolutions the results were worse than none.** Mean over seeds 101 to 121 (com-youtube:
101 to 107), and in brackets the runs that ended below each node alone. "Before" is the default
before #455, one iteration; "chosen" has three, without the repair; "Potts" is the Constant Potts
Model, whose values are not modularity.

| Graph | Resolution | Each node alone | Before | Chosen | Now |
|---|--:|--:|--:|--:|--:|
| ego-facebook | 20 | −0.0121 | −1.41 (21 of 21) | −0.6522 (21 of 21) | 0.1959 |
| ego-facebook | 50 | −0.0302 | −0.1601 (7 of 21) | −1.58 (19 of 21) | 0.0796 |
| ego-facebook | 100 | −0.0604 | −0.0052 (1 of 21) | −1.92 (16 of 21) | 0.0086 |
| planted-20x100-80-8 | 20 | −0.0104 | 0.0549 | 0.0590 | 0.0588 |
| planted-20x100-80-8 | 50 | −0.0260 | −0.0022 | 0.0015 | 0.0032 |
| planted-20x100-80-8 | 100 | −0.0520 | −0.0600 (21 of 21) | −32.40 (21 of 21) | −0.0472 |
| com-youtube | 0.5, Potts | 0 | −320,737 (7 of 7) | −309,272 (7 of 7) | 154,433 |
| com-youtube | 0.8, Potts | 0 | −443,607 (7 of 7) | −747,433 (7 of 7) | 59,509 |
| star-100 | 0.05, Potts | 0 | 8.42 | 5.82 (3 of 21) | 9.49 |
| star-100 | 0.1, Potts | 0 | −8.31 (18 of 21) | −8.31 (18 of 21) | 4.50 |
| star-100 | 0.5, Potts | 0 | −141.36 (21 of 21) | −141.36 (21 of 21) | 0.5000 |

- **Three iterations with the new stop made it worse** on ego-facebook at 50 and 100 and on
  planted-20x100-80-8 at 100: each sweep and each iteration was one more chance to lose.
- **No run ends below each node alone now,** at any resolution, in both modes and for both
  objectives: `a_run_never_ends_below_where_it_began`.

On 18 graphs with seeds 61 to 67, up or down when a paired permutation test tells the two apart
(p < 0.05):

| Resolution | Runs below each node alone, chosen → now | Up | Down | Not told |
|---|--:|---|---|--:|
| 1.834 | 0 → 0 of 126 | 5, by 0.000002 to 0.0004 | none | 13 |
| 5 | 0 → 0 of 126 | 7, by 0.00001 to 0.006 | none | 11 |
| 20 | 7 → 0 of 126 | 5, ego-facebook from −0.853 to 0.196 | planted-20x100-80-8 by 0.0004 | 12 |
| 100 | 10 → 0 of 126 | 6, ego-facebook from −0.961 to 0.009, planted-20x100-80-8 from −26.9 to −0.047 | nested-sbm-0.2 and 0.6, lfr-0.4, 0.6 and 0.7, by 0.0002 to 0.001 | 7 |

"Now" is here the program with the first three rules. The fourth changes nothing above a resolution
of 1: the program of now, which judges each connected part alone, gives the same communities in all
of these 504 runs.

- **At 100 some planted graphs lose up to 0.001,** and planted-20x100-80-8 at 50 has 0.0032 in
  place of the 0.0055 that it has without the rule of the joint gain.

**The edges between the nodes that join together are not the cause.** The sum of the joint gain leaves
them out, so it holds back some moves that would gain. In a trial they were counted: when the nodes
that join a community do not all gain together without them, their lists are read once more. Seeds 61
to 81 on 14 small graphs and 61 to 67 on com-youtube, web-google, roadnet-ca and wiki-clickstream.
Each cell has the mean over the graphs of Q less that of now, in units of 0.00001; the other columns
have the graphs that a paired permutation test tells apart (p < 0.05), and the geometric mean of the
instructions. Rows: `20261230-joint-edges`.

| Resolution | With the edges | Told apart, of 18 | Instructions |
|---|--:|---|--:|
| 1 | −0.8 | none | 1.00 |
| 1.834 | −0.7 | none | 1.00 |
| 5 | −0.8 | none | 1.00 |
| 20 | +0.5 | none | 1.00 |
| 50 | +1.0 | ego-facebook, by 0.00007 | 1.00 |
| 100 | +2.7 | nested-sbm-0.2, by 0.0002; planted-20x100-80-8, by 0.000007 | 1.00 |

At 100 the trial gave the same bits on 1, 4 and 16 threads, with seed 61 on nested-sbm-0.2,
lfr-0.4 and com-youtube. **It does not pay:** nothing changes at a
resolution of 1, and the most that it gives is what no person can see. So it did not enter.

What costs Q at 100 is that the rule holds moves back at all, and at 50 and 100 each stricter form
costs more. Seeds
61 to 67, 12 of the small graphs, the mean over them as above, and in brackets the instructions:

| Of the nodes that join one community | 1 | 5 | 20 | 50 | 100 |
|---|--:|--:|--:|--:|--:|
| all, without the rule | +3.6 (1.00) | −2.1 (1.01) | +8.8 (1.03) | +17.3 (1.08) | +22.6 (1.14) |
| **as many as gain together** (now) | 0 | 0 | 0 | 0 | 0 |
| as many as gain the most together | +4.5 (1.00) | +5.9 (1.00) | +1.4 (1.00) | −9.4 (1.00) | −10.1 (0.98) |
| each that gains beside those before it | +4.1 (1.00) | +6.5 (1.00) | +1.2 (1.00) | −10.0 (1.00) | −10.3 (0.99) |
| the same, with the edges, in every group | +0.1 (1.06) | −2.9 (1.05) | −23.3 (1.02) | −41.4 (0.99) | −47.1 (0.93) |

Without the rule nine of these graphs gain at 100, by 0.0001 to 0.0009, for more sweeps. But the
stars and the Potts model of the table above need it, and a result there was far worse than none.

**The seeds of the repair.** Seeds 61 to 81 were seen while it was made, before its fourth rule: by
the rule of the choice, the first three together failed there on lfr-0.2 alone, by 0.000025 where
the spread is 0.000023. So they decide nothing, and seeds 101 to 121 do.

**karate, 1,000 seeds** (1000 to 1999): 998 runs end at 0.41979, which is the best that there is, and
2 at 0.4188. Before the repair 6 of 1,000 (seeds 0 to 999) ended at 0.392 to 0.402.

**The fast mode on europe-osm.** `--fast` makes three iterations too, where it made one. Seeds 101 to
103, 8 threads: a mean Q of 0.9990400 for the default and of 0.9990407 for `--fast`. The gap is
0.0000007, and 2.7 standard deviations of the default are 0.0000039 (`20261230-fast`).

### The three qualities

`low` is one iteration, `normal` three, and `high` ten at the most. Exploratory; the machine had
other work, and the three ran in turn. Seeds 101 to 121; on com-livejournal, com-orkut,
europe-osm, dblp-author-paper and cit-patents 101 to 105. The references are those of the last check,
seeds 1 to 7. The small graphs
ran on 1 thread, the others on 8. Rows: `20261230-qualities-*`.

**Against the best reference.** Mean Q less that of the reference, in units of 0.00001. **Bold:**
below by more than the spread. After ± is the standard error.

| Graph | Family | Best reference | Spread | `low` | **`normal`** | `high` | `high` less `normal`, seed by seed |
|---|---|---|--:|--:|--:|--:|--:|
| karate | social | leidenalg 0.41979 | 0.0 | **−192.9** | 0 | 0 | 0 |
| ego-facebook | social | NetworKit Leiden 0.83570 | 31.9 | **−112.5** | +2.2 | +6.1 | +3.9 ± 1.0 |
| com-youtube | social | NetworKit Leiden 0.73126 | 283.0 | **−1042.6** | −111.9 | −4.3 | +107.7 ± 12.9 |
| com-livejournal | social | NetworKit Leiden 0.76705 | 538.3 | **−1543.6** | +215.4 | +514.4 | +298.9 ± 49.1 |
| com-orkut | social | NetworKit Leiden 0.68214 | 2156.6 | −984.5 | +921.9 | +1206.8 | +284.9 ± 76.6 |
| web-google | web | NetworKit Leiden 0.97818 | 2.1 | **−66.1** | +1.8 | +4.3 | +2.6 ± 0.2 |
| roadnet-ca | road | NetworKit Leiden 0.99315 | 5.6 | **−85.5** | +3.8 | +28.6 | +24.8 ± 0.3 |
| europe-osm | road | NetworKit Leiden 0.99903 | 0.1 | **−9.3** | +0.7 | +3.5 | +2.8 ± 0.0 |
| synth-bipartite-300x200 | bipartite | leidenalg 0.26480 | 1132.2 | **−1281.1** | +327.3 | +650.9 | +323.6 ± 49.5 |
| dblp-author-paper | bipartite | NetworKit Leiden 0.81769 | 111.2 | **−2981.2** | +314.3 | +518.8 | +204.5 ± 5.2 |
| w-karate | weighted | GVE-Leiden 0.43120 | 0.0 | **−316.9** | +111.9 | +135.7 | +23.9 ± 23.9 |
| wiki-clickstream | weighted | NetworKit Leiden 0.85233 | 58.3 | **−854.3** | +52.6 | +138.3 | +85.7 ± 2.7 |
| soc-epinions1 | directed | NetworKit Leiden 0.45154 | 549.4 | **−905.5** | −28.0 | +169.2 | +197.2 ± 37.7 |
| cit-patents | directed | igraph Leiden 0.83318 | 108.6 | **−2489.4** | +201.1 | +375.7 | +174.6 ± 5.7 |
| planted-20x100-80-8 | planted | igraph Leiden 0.28399 | 1212.8 | **−1414.1** | +273.4 | +450.8 | +177.4 ± 46.7 |
| lfr-0.2 | planted | igraph Leiden 0.77834 | 2.3 | **−10.7** | **−2.4** | +0.1 | +2.5 ± 0.3 |
| lfr-0.4 | planted | igraph Leiden 0.58089 | 8.8 | **−19.1** | −7.2 | −1.2 | +6.0 ± 0.5 |
| lfr-0.6 | planted | igraph Leiden 0.38109 | 18.6 | **−50.7** | −3.9 | +4.9 | +8.8 ± 0.8 |
| lfr-0.7 | planted | igraph Leiden 0.28306 | 570.9 | −365.1 | +110.0 | +171.9 | +61.9 ± 5.6 |
| nested-sbm-0.2 | planted | NetworKit Leiden 0.85012 | 0.0 | 0 | 0 | 0 | 0 |
| nested-sbm-0.4 | planted | NetworKit Leiden 0.80052 | 0.0 | 0 | 0 | 0 | 0 |
| nested-sbm-0.6 | planted | NetworKit Leiden 0.75144 | 0.0 | 0 | 0 | 0 | 0 |
| nested-sbm-0.7 | planted | NetworKit Leiden 0.72477 | 0.0 | 0 | 0 | 0 | 0 |

- **`normal` fails on lfr-0.2 alone,** by 0.000024, as on the 18 graphs [above](#moves-that-lose-together).
  `high` fails on none. `low` fails on 17 of the 23, by 0.00009 to 0.030.
- **`high` gains a little:** 0.00003 to 0.0032, and nothing on karate and
  on the four nested-sbm, where `normal` finds the same communities. On w-karate the seeds do not
  show the gain. On the five graphs with five seeds each seed gains, but
  these are too few for a test.
- **`low` is not what the default was before #455,** though both are one iteration: it has the
  present refinement and the present stop. Against the last check, on other seeds, it is
  better by up to 0.006 on the planted graphs, and worse by up to 0.003 on most of the others.

**What they cost and give.** Ratios to `normal`, medians over the seeds, and medians of the counts.

| Graph | Instructions, `low` | `high` | Time, `low` | `high` | Communities, `low` → `normal` → `high` | Of under 10 nodes |
|---|--:|--:|--:|--:|--:|--:|
| karate | 0.52 | 2.74 | 0.72 | 2.15 | 4 → 4 → 4 | 2 → 2 → 2 |
| ego-facebook | 0.45 | 2.90 | 0.41 | 2.54 | 15 → 16 → 16 | 0 → 0 → 0 |
| com-youtube | 0.41 | 3.02 | 0.59 | 2.80 | 5,818 → 5,461 → 5,302 | 4,436 → 4,180 → 4,037 |
| com-livejournal | 0.43 | 2.89 | 0.52 | 2.88 | 1,637 → 2,198 → 2,084 | 835 → 1,025 → 873 |
| com-orkut | 0.42 | 2.83 | 0.41 | 2.66 | 30 → 35 → 35 | 1 → 1 → 1 |
| web-google | 0.40 | 3.07 | 0.42 | 2.65 | 3,137 → 3,352 → 3,371 | 2,252 → 2,253 → 2,253 |
| roadnet-ca | 0.42 | 3.01 | 0.58 | 2.35 | 3,022 → 3,035 → 3,043 | 2,595 → 2,595 → 2,595 |
| europe-osm | 0.40 | 3.07 | 0.52 | 3.51 | 3,063 → 3,158 → 3,219 | 0 → 0 → 0 |
| synth-bipartite-300x200 | 0.47 | 2.77 | 0.50 | 3.14 | 10 → 10 → 9 | 0 → 0 → 0 |
| dblp-author-paper | 0.41 | 3.01 | 0.33 | 3.45 | 201,341 → 204,699 → 204,867 | 197,424 → 199,999 → 200,094 |
| w-karate | 0.51 | 2.67 | 0.63 | 2.70 | 4 → 4 → 4 | 2 → 2 → 2 |
| wiki-clickstream | 0.43 | 2.93 | 0.45 | 2.73 | 4,376 → 4,526 → 4,535 | 4,287 → 4,374 → 4,376 |
| soc-epinions1 | 0.42 | 2.93 | 0.43 | 2.69 | 727 → 754 → 774 | 597 → 649 → 655 |
| cit-patents | 0.43 | 2.94 | 0.48 | 2.38 | 3,678 → 3,705 → 3,710 | 3,589 → 3,593 → 3,593 |
| planted-20x100-80-8 | 0.50 | 2.60 | 0.55 | 2.45 | 16 → 16 → 16 | 0 → 0 → 0 |
| lfr-0.2 | 0.41 | 3.02 | 0.44 | 2.89 | 129 → 127 → 127 | 0 → 0 → 0 |
| lfr-0.4 | 0.42 | 2.99 | 0.45 | 2.97 | 100 → 98 → 96 | 0 → 0 → 0 |
| lfr-0.6 | 0.44 | 2.92 | 0.43 | 2.84 | 64 → 62 → 62 | 0 → 0 → 0 |
| lfr-0.7 | 0.46 | 2.82 | 0.49 | 2.76 | 44 → 43 → 42 | 0 → 0 → 0 |
| nested-sbm-0.2 | 0.46 | 2.87 | 0.58 | 2.99 | 10 → 10 → 10 | 0 → 0 → 0 |
| nested-sbm-0.4 | 0.48 | 2.80 | 0.55 | 2.70 | 10 → 10 → 10 | 0 → 0 → 0 |
| nested-sbm-0.6 | 0.50 | 2.77 | 0.48 | 2.25 | 10 → 10 → 10 | 0 → 0 → 0 |
| nested-sbm-0.7 | 0.46 | 2.88 | 0.53 | 3.33 | 10 → 10 → 10 | 0 → 0 → 0 |

- **`low` takes 0.40 to 0.52 of the instructions** of `normal`, with a geometric mean of 0.44, and 0.33
  to 0.72 of the time. **`high` takes 2.6 to 3.1 times** the instructions, with a mean of 2.9, and
  2.2 to 3.5 times the time. Its peak memory is 1.00 to 1.05 times as high.
- **The plan says it:** `find communities, about 3 × the time of normal`, for `high`.

**Beside each tool.** Mean Q, and in brackets that of `normal` less it, in units of 0.00001. ≠: an
exact permutation test tells the two sets of seeds apart (p < 0.01). The tools are at their
defaults. "–" has not run.

| Graph | `low` | `normal` | `high` | GVE-Leiden | NetworKit Leiden | NetworKit PLM | igraph Leiden | leidenalg |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| karate | 0.41786 | 0.41979 | 0.41979 | 0.40204 (+1775.1 ≠) | 0.41979 (0) | 0.41461 (+517.8 ≠) | 0.41965 (+14.1) | 0.41979 (0) |
| ego-facebook | 0.83457 | 0.83572 | 0.83576 | 0.83481 (+91.1 ≠) | 0.83570 (+2.2) | 0.83464 (+108.3 ≠) | 0.83566 (+5.5) | 0.83563 (+8.4 ≠) |
| com-youtube | 0.72084 | 0.73014 | 0.73122 | 0.71065 (+1949.2 ≠) | 0.73126 (−111.9) | 0.71878 (+1136.7 ≠) | 0.72798 (+216.2 ≠) | 0.72415 (+599.6 ≠) |
| com-livejournal | 0.75162 | 0.76921 | 0.77220 | 0.72232 (+4688.9 ≠) | 0.76705 (+215.4) | 0.74290 (+2630.9 ≠) | 0.76513 (+407.6 ≠) | – |
| com-orkut | 0.67230 | 0.69136 | 0.69421 | 0.64986 (+4149.9 ≠) | 0.68214 (+921.9) | 0.66942 (+2194.3 ≠) | – | – |
| web-google | 0.97751 | 0.97819 | 0.97822 | 0.97722 (+97.4 ≠) | 0.97818 (+1.8 ≠) | 0.97760 (+59.6 ≠) | 0.97816 (+3.3 ≠) | 0.97799 (+19.8 ≠) |
| roadnet-ca | 0.99229 | 0.99319 | 0.99343 | 0.99229 (+89.4 ≠) | 0.99315 (+3.8 ≠) | 0.99229 (+89.6 ≠) | 0.99294 (+24.3 ≠) | 0.99267 (+51.4 ≠) |
| europe-osm | 0.99894 | 0.99904 | 0.99907 | 0.99875 (+29.0 ≠) | 0.99903 (+0.7 ≠) | 0.99895 (+9.4 ≠) | – | – |
| synth-bipartite-300x200 | 0.25199 | 0.26807 | 0.27131 | 0.23419 (+3387.7 ≠) | 0.25915 (+892.1 ≠) | 0.25221 (+1586.4 ≠) | 0.26464 (+342.6) | 0.26480 (+327.3) |
| dblp-author-paper | 0.78788 | 0.82084 | 0.82288 | 0.73952 (+8131.4 ≠) | 0.81769 (+314.3 ≠) | 0.78880 (+3203.5 ≠) | 0.81630 (+453.5 ≠) | – |
| w-karate | 0.42803 | 0.43231 | 0.43255 | 0.43120 (+111.9) | 0.43080 (+151.5) | 0.42036 (+1195.1) | 0.42873 (+357.9) | 0.42722 (+509.5) |
| wiki-clickstream | 0.84379 | 0.85286 | 0.85371 | 0.81543 (+3742.6 ≠) | 0.85233 (+52.6 ≠) | 0.84265 (+1020.4 ≠) | 0.85180 (+105.4 ≠) | 0.84792 (+494.1 ≠) |
| soc-epinions1 | 0.44249 | 0.45126 | 0.45323 | 0.44117 (+1009.5 ≠) | 0.45154 (−28.0) | 0.43355 (+1771.4 ≠) | 0.45083 (+43.5) | 0.44491 (+634.8 ≠) |
| cit-patents | 0.80829 | 0.83519 | 0.83694 | 0.79988 (+3531.5 ≠) | 0.83272 (+247.2 ≠) | 0.81156 (+2363.0 ≠) | 0.83318 (+201.1 ≠) | – |
| planted-20x100-80-8 | 0.26985 | 0.28673 | 0.28850 | 0.23772 (+4900.1 ≠) | 0.27214 (+1459.1 ≠) | 0.27078 (+1594.5 ≠) | 0.28399 (+273.4) | 0.28139 (+533.5) |
| lfr-0.2 | 0.77823 | 0.77831 | 0.77834 | 0.77827 (+5.0 ≠) | 0.77833 (−1.4) | 0.77831 (+0.6) | 0.77834 (−2.4) | 0.77827 (+4.8 ≠) |
| lfr-0.4 | 0.58070 | 0.58082 | 0.58088 | 0.58079 (+3.0) | 0.58078 (+3.9) | 0.58079 (+3.3) | 0.58089 (−7.2 ≠) | 0.58065 (+17.5 ≠) |
| lfr-0.6 | 0.38058 | 0.38105 | 0.38114 | 0.38052 (+52.7 ≠) | 0.37993 (+112.2 ≠) | 0.37531 (+574.3 ≠) | 0.38109 (−3.9) | 0.38073 (+31.9 ≠) |
| lfr-0.7 | 0.27940 | 0.28416 | 0.28477 | 0.27858 (+557.2 ≠) | 0.27718 (+697.9 ≠) | 0.27557 (+858.3 ≠) | 0.28306 (+110.0) | 0.28243 (+172.3 ≠) |
| nested-sbm-0.2 | 0.85012 | 0.85012 | 0.85012 | 0.85012 (0) | 0.85012 (0) | 0.85012 (0) | 0.85012 (0) | 0.85012 (0) |
| nested-sbm-0.4 | 0.80052 | 0.80052 | 0.80052 | 0.80052 (0) | 0.80052 (0) | 0.79059 (+993.0) | 0.80052 (0) | 0.80052 (0) |
| nested-sbm-0.6 | 0.75144 | 0.75144 | 0.75144 | 0.75144 (0) | 0.75144 (0) | 0.75144 (0) | 0.75144 (0) | 0.75144 (0) |
| nested-sbm-0.7 | 0.72477 | 0.72477 | 0.72477 | 0.72477 (0) | 0.72477 (0) | 0.72477 (0) | 0.72477 (0) | 0.72477 (0) |

The graphs of the 23 (21 for igraph, 18 for leidenalg) where the seeds tell the two apart:

| | GVE-Leiden | NetworKit Leiden | NetworKit PLM | igraph Leiden | leidenalg |
|---|--:|--:|--:|--:|--:|
| `low`: above / below / not told | 11 / 1 / 11 | 1 / 13 / 9 | 5 / 4 / 14 | 0 / 15 / 6 | 0 / 9 / 9 |
| **`normal`** | 17 / 0 / 6 | 10 / 0 / 13 | 16 / 0 / 7 | 7 / 1 / 13 | 10 / 0 / 8 |
| `high` | 18 / 0 / 5 | 13 / 0 / 10 | 17 / 0 / 6 | 11 / 0 / 10 | 12 / 0 / 6 |

The one graph where `normal` is below a tool is lfr-0.4, by 0.00007 against igraph.

### The state of a level

Besides the graph that it reads and the one that it builds, a level holds arrays of its nodes. A run
reserves all that they can need at its start. The refinement needs the most. Before, its plan had 80
bytes a node, for a sub-round with every node of the level. Now a sub-round has a bound, what a node
decides is one value in place of two, and the joins of a block are one sum for each
community (ADR 0015, "The memory"). Level 0 from each node alone, where each pair weighs 1, seeds 101
to 103, the most over them, in bytes a node; the plan is without the 4 of the communities of the
iteration before. The instructions are of a whole run on 4 threads, seed 101. Rows: `20261230-level-state`.

| Graph | Family | Nodes | Planned before | Held | **Planned now** | Held | Instructions |
|---|---|--:|--:|--:|--:|--:|--:|
| com-youtube | social | 1,134,890 | 88.6 | 49.1 | **57.5** | 41.9 | 0.91 |
| com-livejournal | social | 3,997,962 | 89.0 | 48.6 | **51.2** | 41.0 | 0.91 |
| web-google | web | 875,713 | 88.7 | 50.0 | **60.3** | 43.3 | 0.86 |
| roadnet-ca | road | 1,965,206 | 88.5 | 49.0 | **53.5** | 41.7 | 0.92 |
| europe-osm | road | 50,912,018 | 88.5 | 48.0 | **48.5** | 40.1 | – |
| dblp-author-paper | bipartite | 13,024,681 | 88.6 | 48.1 | **49.0** | 40.2 | 0.91 |
| wiki-clickstream | weighted | 288,605 | 88.6 | 55.2 | **84.6** | 52.0 | 0.91 |
| cit-patents | directed | 3,774,768 | 88.7 | 48.5 | **51.1** | 40.9 | 0.90 |
| lfr-0.4 | planted | 10,000 | 80.1 | 54.9 | **80.7** | 51.7 | 0.95 |
| pairs-8m | – | 16,000,000 | 88.4 | 48.1 | **48.7** | 40.2 | 0.92 |
| match-8m | – | 8,000,000 | – | – | – | – | 0.93 |

- **The communities have the same bits** on each of these graphs, and the peak of a run without a plan
  is the same or lower: 0.90 on pairs-8m, whose peak is on level 0.
- **A small graph gains nothing:** of fewer than 262,144 nodes one sub-round can have all.
- **What is planned and not held** is the 8 bytes a node for a row too wide for a table, which none of
  these has in the refinement of level 0, and on the smaller ones the largest sub-round that a draw can
  give. On the graph that asks for the most, with a seed of one in ten million that puts 17 of 20
  blocks in one sub-round of four, a level holds 99 % of what is planned but for such a row
  (`a_level_holds_what_its_plan_says_on_the_graph_that_asks_for_the_most`).
- pairs-8m is 8 million separate edges, and match-8m 4 million between nodes drawn anywhere.

### The order of the visits

A sweep of local moving takes the graph in blocks, in an order that the seed draws. The trial puts
the same blocks in the order of the ids: in the deterministic mode the first sub-round has the first
blocks, and so on; in the fast mode a sweep goes from the first node to the last. The rest is the
same, refinement too. Seeds as above, with 101 to 107 on the four middle graphs, and 101 to
105 on com-livejournal and com-orkut; exploratory.
Q of the ids less Q of the draw, in units of 0.00001; the spread is 2.7 standard deviations of the
draw over its seeds; p is of a paired permutation test. Rows: `20261230-order-*`.

**The deterministic mode**

| Graph | Family | Seeds | Draw | Ids less draw, seed by seed | Spread | p | Instructions | Time |
|---|---|--:|--:|--:|--:|--:|--:|--:|
| karate | social | 21 | 0.41979 | 0 ± 0.0 | 0.0 | 1.0000 | 0.98 | 1.15 |
| ego-facebook | social | 21 | 0.83572 | +3.2 ± 1.3 | 11.5 | 0.0229 | 1.05 | 1.11 |
| com-youtube | social | 7 | 0.73031 | +209.7 ± 56.6 | 361.8 | 0.0156 | 0.96 | 0.96 |
| com-livejournal | social | 5 | 0.76921 | −137.6 ± 81.7 | 543.9 | 0.1875 | 0.97 | 0.33 |
| com-orkut | social | 5 | 0.69136 | −72.8 ± 99.1 | 495.2 | 0.5625 | 0.94 | 0.83 |
| web-google | web | 7 | 0.97819 | +0.4 ± 0.2 | 2.1 | 0.0781 | 0.98 | 1.03 |
| roadnet-ca | road | 7 | 0.99319 | −1.4 ± 0.9 | 6.0 | 0.2031 | 0.98 | 1.07 |
| synth-bipartite-300x200 | bipartite | 21 | 0.26807 | −181.4 ± 105.3 | 1081.6 | 0.1017 | 0.93 | 0.69 |
| w-karate | weighted | 21 | 0.43231 | +318.2 ± 116.0 | 1586.3 | 0.0305 | 0.99 | 1.05 |
| wiki-clickstream | weighted | 7 | 0.85289 | +9.4 ± 27.9 | 126.2 | 0.7344 | 0.98 | 0.98 |
| soc-epinions1 | directed | 21 | 0.45126 | −200.8 ± 103.3 | 1292.2 | 0.0698 | 1.01 | 1.01 |
| planted-20x100-80-8 | planted | 21 | 0.28673 | +153.1 ± 112.2 | 1165.3 | 0.1876 | 1.05 | 1.16 |
| lfr-0.2 | planted | 21 | 0.77831 | −0.4 ± 0.4 | 6.2 | 0.3636 | 0.98 | 1.00 |
| lfr-0.4 | planted | 21 | 0.58082 | −1.2 ± 1.1 | 10.8 | 0.3039 | 0.99 | 0.97 |
| lfr-0.6 | planted | 21 | 0.38105 | −2.9 ± 3.2 | 31.4 | 0.3782 | 0.99 | 0.94 |
| lfr-0.7 | planted | 21 | 0.28416 | +35.8 ± 29.8 | 298.5 | 0.2543 | 0.98 | 0.95 |
| nested-sbm-0.2 | planted | 21 | 0.85012 | 0 ± 0.0 | 0.0 | 1.0000 | 1.02 | 1.03 |
| nested-sbm-0.4 | planted | 21 | 0.80052 | 0 ± 0.0 | 0.0 | 1.0000 | 1.03 | 0.98 |
| nested-sbm-0.6 | planted | 21 | 0.75144 | 0 ± 0.0 | 0.0 | 1.0000 | 1.09 | 1.08 |
| nested-sbm-0.7 | planted | 21 | 0.72477 | 0 ± 0.0 | 0.0 | 1.0000 | 1.12 | 1.12 |

**The fast mode**, whose Q changes with the threads: 1 on the small graphs, 4 on the middle ones,
8 on the two large ones.

| Graph | Family | Seeds | Draw | Ids less draw, seed by seed | Spread | p | Instructions | Time |
|---|---|--:|--:|--:|--:|--:|--:|--:|
| karate | social | 21 | 0.41979 | 0 ± 0.0 | 0.0 | 1.0000 | 1.00 | 1.05 |
| ego-facebook | social | 21 | 0.83576 | −9.3 ± 1.6 | 17.9 | 0.0000 | 0.98 | 0.65 |
| com-youtube | social | 7 | 0.73060 | −434.6 ± 115.8 | 672.2 | 0.0156 | 0.89 | 0.91 |
| com-livejournal | social | 5 | 0.76882 | −271.3 ± 133.5 | 183.9 | 0.1250 | 0.86 | 0.74 |
| com-orkut | social | 5 | 0.69152 | −1099.1 ± 252.7 | 1079.3 | 0.0625 | 0.90 | 0.78 |
| web-google | web | 7 | 0.97819 | −1.3 ± 0.3 | 1.0 | 0.0312 | 0.97 | 1.01 |
| roadnet-ca | road | 7 | 0.99319 | −2.0 ± 1.1 | 4.8 | 0.1094 | 0.97 | 0.84 |
| synth-bipartite-300x200 | bipartite | 21 | 0.26512 | −183.1 ± 86.9 | 949.4 | 0.0482 | 0.93 | 0.97 |
| w-karate | weighted | 21 | 0.43120 | 0 ± 0.0 | 0.0 | 1.0000 | 1.00 | 1.06 |
| wiki-clickstream | weighted | 7 | 0.85276 | +2.7 ± 13.2 | 54.4 | 0.8594 | 0.96 | 0.92 |
| soc-epinions1 | directed | 21 | 0.45190 | −2311.6 ± 88.9 | 1093.2 | 0.0000 | 0.70 | 0.65 |
| planted-20x100-80-8 | planted | 21 | 0.27858 | −102.2 ± 150.8 | 1202.1 | 0.5197 | 0.97 | 1.08 |
| lfr-0.2 | planted | 21 | 0.77834 | −4.6 ± 0.5 | 5.5 | 0.0000 | 0.98 | 0.93 |
| lfr-0.4 | planted | 21 | 0.58084 | −5.2 ± 1.0 | 7.9 | 0.0000 | 0.98 | 1.00 |
| lfr-0.6 | planted | 21 | 0.38104 | 0 ± 2.4 | 22.1 | 0.9964 | 0.97 | 1.00 |
| lfr-0.7 | planted | 21 | 0.28362 | +141.6 ± 32.5 | 322.3 | 0.0002 | 0.97 | 1.00 |
| nested-sbm-0.2 | planted | 21 | 0.85012 | 0 ± 0.0 | 0.0 | 1.0000 | 0.90 | 0.76 |
| nested-sbm-0.4 | planted | 21 | 0.80052 | 0 ± 0.0 | 0.0 | 1.0000 | 0.89 | 0.76 |
| nested-sbm-0.6 | planted | 21 | 0.75144 | 0 ± 0.0 | 0.0 | 1.0000 | 0.79 | 0.72 |
| nested-sbm-0.7 | planted | 21 | 0.72477 | 0 ± 0.0 | 0.0 | 1.0000 | 0.69 | 0.68 |

- **In the deterministic mode neither order is better** by more than the spread on any graph. The
  largest gaps are for the ids: 0.0032 on w-karate and 0.0021 on com-youtube. p is under 0.05 on
  these two and on ego-facebook, all for the ids; of 20 graphs chance gives one.
- **In the fast mode the draw is better** by more than the spread on soc-epinions1, by 0.023, on
  com-orkut, by 0.011, on com-livejournal, by 0.003, and on web-google, by 0.00001. The ids are better
  by more on none.

**What the two orders read from the disk.** Seed 101, one run for each figure.

| Graph | What ran | Draw | Ids | Draw / ids |
|---|---|--:|--:|--:|
| com-friendster, level 0 of three iterations | memory map, hard limit of 8 GB, 8 threads: bytes from the disk while Leiden ran | 398.5 GB | 258.1 GB | 1.54 |
| com-friendster, the same | windows of 64 KiB, hard limit of 8 GB, 8 threads: bytes from the disk while Leiden ran | 220.5 GB | 188.3 GB | 1.17 |
| com-friendster, one sweep | the same: times the file | 1.20 to 1.23 | 1.04 to 1.08 | 1.1 to 1.2 |
| web-google, one sweep | windows of 64 KiB, 4 threads: times the file | 1.16 to 1.17 | 1.04 to 1.08 | 1.1 |
| com-youtube, one sweep | the same | 1.58 to 1.65 | 1.04 to 1.08 | 1.5 to 1.6 |
| web-google, the whole run | the same | 479.7 | 480.2 | 1.00 |
| com-youtube, the whole run | the same | 632.4 | 625.0 | 1.01 |

The ids read less in each sweep. A whole run hardly shows it, because about 97 % of its reads are for
the first quotient graphs. On com-friendster the runs took 1,081 s with the draw and 1,122 s with the
ids through a memory map, and 1,773 s and 2,583 s in windows; the host had other work, so the times
decide nothing. Q after level 0 was 0.1280 and 0.1222: one seed, which decides nothing either.

## The map

Exploratory; record: `3ee50142d:docs/FINDINGS.md`, sections M1-05 to M1-12 and M1-14.

- **The tree of the map keeps the communities as they are** and splits or groups them. A parent
  has 4 to 64 children where the graph allows it. Share of the parents that do: com-livejournal
  98.06 %, com-orkut 92.12, web-google 92.33, roadNet-CA 99.95. Aggregates, the parents that
  only gather small communities, hold 3.0, 0, 3.0 and 5.5 % of the nodes.
- **The communities lose nothing.** What is drawn at the top loses 0.27, 0, 1.93 and 1.21 points
  of Q on the same graphs. A graph of hubs in a random body has no groups to find, and there the
  top loses all of it.
- **A level of groups above the communities helps only a graph with many of them.** It is made
  when more than 63 communities are needed to cover 90 % of the nodes. A choice that changes at
  one number would flicker between two versions of a graph, so the two directions differ (72 to
  gain the level, 56 to lose it).
- **The map of a changed graph is not the same map.** With 1 % of the edges removed, the
  agreement (adjusted Rand index) of the communities is 0.575 on com-livejournal and 0.696 on
  com-orkut, and one level deeper 0.377 and 0.540. A constant Potts model inside the regions is
  more stable and makes four times as many regions (#1048).
- **A region takes the square root of its share of the nodes as its size.** With a size by its
  depth alone, the depth and not the graph sets the median length of an edge.
- **Against published layouts** the map is ahead on what is near (neighbours, communities) and
  behind on what is far: the distances on the map and in the graph hardly agree. A stress step
  for each parent costs 1.8 times the processor time of the solver and helps com-orkut (#1048).
- **Other layout tools do not reach these sizes.** The FM³ layout of OGDF and sfdp of Graphviz
  were killed at 16 to 24 GB on com-livejournal.
- **The edges between the children of a parent are kept exactly.** They take 1.1 to 1.25 % of
  the bytes of the map. The strongest links alone show 25 % of the weight on com-livejournal.
- **com-friendster end to end with the prototype,** official (`3ee50142d:bench/results/tracer/`):
  layout 69.6 s with 17.7 GiB, tiles 244.5 s with 29.1 GiB, 847,925 tiles of 6.84 GB. #1034
  measures the product.

### The bytes of a map

The maps of the builder, with its default options, one node a name of its number, or for
wiki-clickstream the title of its page. Counts (`map_bench` of `everygraph-map`).

- **The level of the gzip is 9.** Against 6, the default of zlib, a map is 5.5 to 13.3 % smaller,
  for 40 to 57 % more instructions of its build. To check the whole file takes the same
  instructions within 0.6 %, so a reader pays nothing. The levels 7 and 8 save at most 0.8 %.

  | Graph | Level 6 | Level 9 | Smaller | Instructions of the build |
  |---|--:|--:|--:|--:|
  | roadNet-CA | 111.6 MB | 96.7 MB | 13.3 % | 144 → 208 G |
  | web-google | 67.4 MB | 63.7 MB | 5.5 % | 86 → 134 G |
  | wiki-clickstream, names as text | 37.4 MB | 34.2 MB | 8.6 % | 42 → 64 G |
  | com-livejournal | 410.4 MB | 371.6 MB | 9.5 % | 452 → 633 G |
  | com-orkut | 742.8 MB | 682.7 MB | 8.1 % | 541 → 800 G |

- **A measure is 1.5 to 1.9 % of a map.** The one of com-livejournal, the pairs, takes 66.7 MB in
  its arrays and 7.1 MB in the file; that of com-orkut 68.9 and 10.2 MB. Most of it is the amounts
  from each region to those around it, 7.3 M and 7.9 M of them. Without these it is 8.1 and 5.7 MB
  before compression, beside the 6.6 MB by arithmetic of
  [ADR 0037](adr/0037-what-a-map-says-of-its-data.md) for com-livejournal.
- **The pairs of siblings with a link between them are 539,217** on com-livejournal and 399,893 on
  com-orkut, for 236,624 and 158,555 regions.

### The search of the nodes

`search.*` of a map (`docs/spec/egmap.md` § 5.7), built on 8 threads. Counts (`map_bench map` and
`find`); the addresses are 40 hexadecimal digits that nothing compresses. The peak is that of the
ledger in the stage of the names, and what the plan says of it.

| Graph | Identifiers | Bytes | A node | Of the file | Levels | Peak, and planned | First search |
|---|---|--:|--:|--:|--:|--:|--:|
| com-livejournal | whole numbers | 2.1 MB | 0.52 | 0.6 % | 2 | 57 of 86 MB | 6,935 bytes |
| com-livejournal | addresses | 104.9 MB | 26.2 | 15.9 % | 3 | 204 of 236 MB | 18,023 bytes |
| com-orkut | whole numbers | 1.5 MB | 0.50 | 0.2 % | 2 | 47 of 72 MB | 5,442 bytes |
| com-orkut | addresses | 80.6 MB | 26.2 | 9.1 % | 3 | 162 of 189 MB | 18,019 bytes |
| wiki-clickstream | titles | 4.9 MB | 10.4 | 12.7 % | 2 | 30 of 40 MB | 15,602 bytes |
| a tree of 120 million nodes | whole numbers | 75.6 MB | 0.63 | 1.8 % | 3 | at most 2.2 GB | 8,942 bytes |

- **A first search of a text without letters is one request for each level,** and the next digit reads
  one page or none. The other spellings of a text with letters are asked for at the same time: `0x1a`
  is 5 requests with 39,032 bytes on the addresses of com-livejournal, and `roma` 4 with 41,020 on
  the titles, still with one wait for each level. A trial with blocks of a fixed number of
  whole numbers took 16 bytes a node and 47 KiB for a first search of com-livejournal.
- **The digits of an address are most of its index.** 20 bytes are in them that nothing can leave
  out, and the node id is 3 more.
- **The plan says the most that the index can have in the file,** and is far above it for whole
  numbers: 28.4 MB where 2.1 MB are there on com-livejournal, 176 MB for 105 MB of addresses. It is
  counted from the lengths of the names alone, before they are sorted.

### The work of a map

- **The labels, the links and the tiles are the long stages:** the labels on com-livejournal, the
  links on com-orkut. The seconds of each stage, the median of three runs in turn (exploratory: a
  build was up to 28 % from the median on one thread, 9 % on eight).
  The map has one measure, the pairs, and no other layer. The check of the whole file uses one
  thread, for 11.4 s and 17.9 s.

  | Graph | Threads | Order | Links | Measures | Labels | Tiles and directory | Whole build |
  |---|--:|--:|--:|--:|--:|--:|--:|
  | com-livejournal | 1 | 1.1 | 23.5 | 0.7 | 47.5 | 26.8 | 99.8 |
  | com-livejournal | 8 | 0.6 | 8.7 | 0.3 | 16.1 | 9.8 | 35.5 |
  | com-orkut | 1 | 0.9 | 47.7 | 0.4 | 22.9 | 20.4 | 91.8 |
  | com-orkut | 8 | 0.6 | 27.2 | 0.2 | 10.3 | 6.4 | 41.7 |

- **Two shorter ways for the labels gave nothing.** A node that has its name, or never gets one,
  can leave the list that each quarter of a zoom goes through; and a search can stop where a node
  has no quarter left. On com-livejournal the first looks at 186 M nodes in place of 244 M. The
  instructions of the build stay within 0.03 % with either (634.8, 634.9 and 634.8 G), so neither is
  there. The work is in the search for the names around a node that may have its own: 13 % of the
  cycles on one thread, where the gzip of the tiles takes about a third.
- **The curve of the tiles is followed from a quarter to its quarters,** not from the top for each
  tile: 732 to 635 G instructions on com-livejournal, for the same bytes.
- **Nothing was tried for the check.** 27 % of its cycles are the gzip of what it reads, and no
  other part has more than 11 %.

### Small graphs

The rules of [ADR 0017](adr/0017-layout-disc-packing.md) for a leaf and for the turn of a group,
beside the layout before them and the layout of Fruchterman and Reingold in NetworkX 3.7 and
igraph 1.0.0, at their defaults (the median of 3 starts, of 1 for ego-Facebook). Exploratory:
[`bench/results/small-graphs/`](../bench/results/README.md). Links are straight. Fewer crossings
and a lower stress are better.

| Graph | Nodes | Crossings, before → now | NetworkX, igraph | Stress, before → now | NetworkX, igraph |
|---|--:|--:|--:|--:|--:|
| Star | 61 | 0 → 0 | 0, 0 | 0.18 → 0.17 | 0.16, 0.16 |
| Star | 301 | 0 → 0 | 0, 0 | 0.19 → 0.18 | 0.18, 0.18 |
| Path | 100 | 7 → 0 | 9, 1 | 0.32 → 0.03 | 0.40, 0.16 |
| Cycle | 100 | 7 → 0 | 10, 1 | 0.42 → 0.03 | 0.35, 0.17 |
| Grid 30×30 | 900 | 2,996 → 0 | 1,059, 502 | 0.20 → 0.05 | 0.14, 0.09 |
| Grid 10×10 | 100 | 157 → 0 | 65, 0 | 0.26 → 0.07 | 0.12, 0.02 |
| Caterpillar, 25 with 3 legs each | 100 | 2 → 0 | 16, 0 | 0.07 → 0.04 | 0.21, 0.06 |
| Binary tree | 255 | 26 → 21 | 90, 9 | 0.17 → 0.17 | 0.19, 0.15 |
| Two cliques of 12, one link | 24 | 756 → 738 | 748, 734 | 0.13 → 0.11 | 0.18, 0.19 |
| Ring of 8 cliques of 8 | 64 | 501 → 448 | 385, 373 | 0.08 → 0.05 | 0.13, 0.13 |
| Karate club | 34 | 144 → 72 | 87, 77 | 0.19 → 0.14 | 0.10, 0.09 |
| Les Misérables | 77 | 1,239 → 976 | 1,028, 778 | 0.18 → 0.17 | 0.13, 0.12 |
| Southern women | 32 | 256 → 195 | 203, 203 | 0.25 → 0.19 | 0.12, 0.12 |
| Barabási-Albert, 2 links a node | 300 | 8,070 → 7,440 | 7,528, 5,860 | 0.26 → 0.24 | 0.17, 0.15 |
| Watts-Strogatz, 5 % rewired | 200 | 390 → 202 | 374, 318 | 0.25 → 0.21 | 0.15, 0.12 |
| 4 planted groups of 30 | 120 | 4,995 → 4,267 | 4,896, 4,744 | 0.17 → 0.15 | 0.13, 0.13 |
| Random, 1,000 edges | 500 | 25,101 → 22,832 | 16,400, 16,476 | 0.27 → 0.26 | 0.17, 0.17 |
| ego-Facebook | 4,039 | 71.8 M → 65.4 M | 84.1 M, 69.1 M | 0.16 → 0.16 | 0.21, 0.15 |

Where a force layout is better, the reason is one of these:

- **Groups in discs leave room between the groups.** Two linked nodes of two groups are farther
  apart than in one cloud. So the stress is higher on karate, Les Misérables, Southern women,
  Watts-Strogatz and the planted groups, and on ego-Facebook against igraph alone,
  while more neighbours are kept near: NP₁ is 0.58 in the mean, and 0.35 and 0.44 there.
- **A graph without groups is still cut.** Leiden finds groups in a random graph, in one of
  Barabási and Albert and in a tree. Links between the parts then cross. The random graph has 39 %
  more crossings than with a force layout. #456 is to say how weak such groups are.
- **A clique has its nodes on an even ring with one in the middle.** Each of the 8 cliques of 8
  then has 56 crossings. A force layout puts 2 to 4 of the 8 inside, and has 38 to 49. The two
  cliques of 12 are within 1 %.
- **A grid is cut into 8 regions or more,** each turned by itself. The 10×10 grid has no
  crossing, and a stress of 0.07 where igraph has 0.02.
- **A star fills its disc evenly.** A force layout leaves the inner part empty, which is 0.01 of
  stress.

**The order of the nodes moves the crossings.** Over 12 orders karate has 69 to 89 crossings (mean
78), and Les Misérables about 1,000 in the mean.

**On large graphs** the same rules keep more of what is near ([ADR 0017](adr/0017-layout-disc-packing.md),
"Why"). The largest tile of com-youtube falls from 92,512 bytes to 60,776, and all tiles from 61.3
to 59.6 MB, with 976 leaves of more than 64 nodes. Its build takes 92 MB of its plan of 126 MB.

## The browser

Exploratory; record: `3ee50142d:docs/FINDINGS.md`, section G (#108).

- **The engine runs in a browser with threads.** com-livejournal ran from the text file to
  PageRank and components in about 3 s, against 1.3 native, with the same bits.
- **A tab holds a graph of about 265 M edges at the most.** The memory of wasm32 is 4 GiB, and no
  single allocation passes 2 GiB. The 64-bit memory of WebAssembly is about 3 times slower.
- **One long call stays slow.** The engine V8 does not replace the code of a call that already
  runs, so a kernel that is one call ran 4.6 times slower. Kernels must be many short calls.
- **There is no map of a file,** so the reads of the browser are positional.
- **Without threads the same code runs its chunks in order.** Every parallel loop goes through
  one module of `everygraph-core` for that reason.

## Constants of the code

The code names the constant and points here. **All of it is exploratory,** taken while the
constant was set. Instructions and entries are counts. Unless a line says other: plain arrays,
time on a loaded host in runs taken in turn. Record: `3ee50142d:docs/FINDINGS.md`, section K.

### Driver of the kernels

- **The proof that a target is in range** (`edge_map/node.rs`). The bounds checks cost up to a
  third of the time of components on com-orkut on one thread.
- **`ALPHA` 15 and `BETA` 18** (`edge_map/frontier.rs`) are GAP's.
- **`RUN_ENTRIES`** (`edge_map/mod.rs`), 2^15. A task for each group of 300 short lists costs more
  than a body that does little for each entry.
- **`TASK_WORDS`** (`edge_map/node.rs`), 32. In a round of BFS on roadNet-CA on 16 threads, 16 and
  32 are level, 8 and 64 are slower.
- **`PASS_TASKS`** (`edge_map/node.rs`). Shortest paths on web-google on 16 threads take 0.76 of
  the time with 2^14 nodes a task in place of 2^18.
- **Chunks are handed out one at a time** (`everygraph-core`, `par.rs`), not in rayon's groups.
  BFS on com-livejournal takes 0.85 of the time on 16 threads and 0.90 on 32. No other of 7
  operations on 6 graphs changes by more than 3 %.
- **One long read-ahead window of 8 MiB** (`edge_map/compressed.rs`) is the request at which the
  drive reaches its full rate.

### Kernels

- **PageRank keeps one exact sum for each worker.** One for each block costs 4 % on com-orkut.
- **Triangles use the rank of a node, not its identifier,** where degrees differ: 19 % fewer
  instructions and 15 % fewer cycles on com-orkut. Where they are flat, the next section.
- **`BLOCKS`, 16** (`triangles.rs`). Two long lists are compared in blocks of 4 nodes. Wrong
  guesses of the processor fall from 5,002 to 1,458 M on com-orkut and from 1,518 to 410 M on
  rmat-20-a570. Time on 16 threads, quiet host: com-orkut 0.74, rmat-20-a570 0.69,
  com-livejournal 0.89, five others 0.97 to 1.01. From 8 nodes, web-google takes 5 % more
  instructions and gains nothing.
- **`SKEW`, 16** (`triangles.rs`). Galloping starts when a list is 16 times the other. The values
  8, 16 and 32 are level on eight graphs, and 64 loses 4 % on rmat-20-a570.
- **`LONG` of k-core,** 16 parts. A limit of 1,024 entries gave 11,741 rounds on twitter-2010 in
  both directions, against 2,185 without a limit, and was slower.
- **No pass for the loops in k-core.** The record of the file says if the graph has loops.
  Without the pass: 0.86 to 0.92 of the time on 16 threads, on eight graphs, quiet host.
- **`REST` of the strong components,** a quarter. One thread finishes the rest when it is at most
  a quarter of the graph: 0.70, 0.64 and 0.76 of the time on 16 threads (web-google, roadNet-CA
  with one-way streets, sx-stackoverflow, quiet host, before the two searches of a source ran at
  once). A half is as fast and its copy may be twice as large. An eighth is 12 % slower on
  web-google.

### Components, strong components and triangles

A loaded host. A ratio is the median over runs in turn, with the least and the most in brackets
where the runs spread. "Arrays" and "file" are plain arrays and the encoded lists in memory.
Every form gave the same hash on every graph.

- **`FLAT`, 8** (`triangles.rs`). Triangles are counted on the graph's own lists, by identifier,
  when the mean degree of the node of an entry is at most 8. Cycles by identifier over cycles by
  rank, one thread, arrays / file, with that mean:

  | Graph | Mean | Arrays | File |
  |---|--:|--:|--:|
  | path-1m | 2 | 0.38 | 0.45 |
  | forest-20 | 3 | 0.32 | 0.52 |
  | roadNet-CA | 3.2 | 0.33 | 0.40 |
  | cit-patents | 21 | 0.74 | 0.72 |
  | rmat-20-a250 | 33 | | 0.95 |
  | an R-MAT of 2^17 nodes | 37 | 1.00 | 1.23 |
  | dblp-author-paper | 51 | 0.56 | 1.39 |
  | web-google, com-livejournal, com-youtube | above | 1.14, 0.75, 0.86 | 1.70, 1.12, 1.97 |

  Between 8 and 32 the mean does not say which form is faster on the file, where a count by
  identifier decodes a list again for each pair. Made graphs of 500,000 or 1,000,000 nodes, file,
  one thread, median of 5 or 7 runs in turn, instructions / cycles by identifier over by rank.
  "Near" is each node with the nearest on each side, "window" pairs near each other, "uniform"
  random pairs:

  | Mean, about | Near | Window | Uniform |
  |--:|--:|--:|--:|
  | 8 | 1.09 / 0.93 | 1.11 / 0.84 | 1.14 / 0.73 |
  | 12 | 1.32 / 1.40 | 1.32 / 0.99 | 1.38 / 0.79 |
  | 20 | 2.02 / 2.30 | 1.86 / 1.65 | 2.00 / 0.83 |
  | 30 | 2.23 / 2.48 | 2.04 / 0.90 | 2.09 / 0.94 |

  So 8 is the highest of these at which no family loses cycles. Its gain on the file is in cycles
  only: at 4 the near graph takes 0.76 of the instructions. On arrays all three gain up to 20 (0.48
  to 0.80 of the cycles). The price of 8 is the gain on cit-patents. The sum has no bound on the
  degree of one node: with one of 4,096, a graph of 1.28 M nodes of mean degree 4 and a hub of
  31,248 passed as flat and took 3.9 times the instructions on the file. On arrays that graph loses
  by it: 0.87 of the instructions of before by rank, 0.53 by identifier.
  On 16 threads the time is 0.40 and 0.67 of that before on arrays, 0.37 and 0.52 on the file
  (roadNet-CA, forest-20). roadNet-CA takes 514 M instructions in place of 1,338 on arrays.
  On one thread it is 2.1 times the time of GAP, forest-20 1.8: GAP counts the triangles of the
  graph, and not those of each node.
- **Triangles on web-google and com-livejournal: the loss over GAP is not from the threads.**
  Median cycles over those of GAP, arrays, on one thread / 8 threads on one L3 cache / 8 on two /
  16 on both: web-google 1.15 / 1.04 / 1.01 / 1.09, com-livejournal 1.53 / 1.39 / 1.41 / 1.57.
  - The other L3 cache costs both programs the same: 1.10 and 1.14 of the cycles on web-google,
    1.06 and 1.05 on com-livejournal.
  - Without the additions to the shared counters of the nodes, web-google takes 0.88 of the
    cycles on one thread and 0.73 to 0.81 on more. com-livejournal shows no difference that is
    larger than the noise. GAP has no such counters: it counts the triangles of the graph.
  - The ranks and the copy are 10 % of the time on one thread on both. On 16 threads they are 25 %
    on web-google, 3 and 12 ms of 60, and 10 to 16 % on com-livejournal.
  - The busiest of 16 workers reads 1.3 to 1.7 times the mean on web-google, and 1.7 to 1.8 on
    com-livejournal. The host was loaded, so a worker on a busy core reads less. The first worker
    without a task waits for the last fifth of the count on web-google, for 3 % on
    com-livejournal.
- **Components read each list once, and leave it in the giant component** (`components.rs`). Time
  over a pass that reads every list whole, 16 threads, file: com-livejournal 0.54, com-orkut
  0.61, rmat-20-a570 0.57, com-youtube 0.65, sx-stackoverflow 0.67, dblp-author-paper 0.89,
  web-google 0.91, forest-20 0.93, cit-patents 0.93, rmat-20-a250 0.95, roadNet-CA 1.06.
  A pass that samples a few neighbours first, on the same graphs: 1.09, 0.66, 0.75, 1.29, 0.84,
  1.29, 1.38, 0.81, 1.53, 1.14, 0.97. With the first two neighbours, as GAP does: 0.74, 0.76,
  0.76, 1.18, 0.67, 1.21, 1.06, 1.47, 1.20, 0.77, 1.66.
- **Why a sample loses in crawl order.** The first neighbours of a node are in its own cluster:
  after the first neighbour of each node of web-google no component is a giant, and the second
  pass still reads all the entries. The first two leave it 3.5 %, but were read in a pass of
  their own.
- **`DRAWN`, 1,024** (`components.rs`). The hub is the node of highest degree among them. The number
  was not varied: beside the constant stands why no value can harm. FastCC pushes from the hub
  before the pass: with that step the times are level, so it is not there.
  Time over the full pass / over the pass that samples / over GAP, arrays, median of 3 rounds
  where the table says no other number:

  | Graph | 1 thread | 16 threads |
  |---|--:|--:|
  | com-orkut | 0.16 / 0.23 / 0.45 | 0.32 / 0.48 / 0.74 |
  | twitter-2010, both directions | 0.09 / 0.33 / 0.22 | 0.29 / 0.67 / 0.70 (2 rounds) |
  | com-friendster | 0.18 / 0.58 / 0.93 (1 round) | 0.07 / 0.63 / 0.62 (2 rounds) |
  | sk-2005, both directions | | 0.44 / 0.84 / 0.66 |

  GAP waits for work asleep here (`OMP_WAIT_POLICY=passive`), or it loses 5 times on a loaded
  host.
- **The table of the sizes is gone from the numbers of components** (`by_key.rs`, `KEYS`, 512).
  The roots are sorted by size in parallel, and no loop has a step for each possible size. The
  number of keys was not varied: beside the constant stands what bounds its cost.
  Time over the table, arrays, on 1 / 4 / 16 threads: roadNet-CA 0.96 / 0.95 / 0.92, com-youtube
  1.07 / 1.09 / 0.88, forest-20 (many components) 1.17 / 0.95 / 0.90. The runs spread by
  a fifth, so only the instructions are sure: 0.89, 0.99 and 1.03.
- **The two searches of one source run at once** (`scc.rs`), from the hub by the product of the
  two degrees. Time over Tarjan's algorithm on one thread and arrays:

  | 16 threads, median of 5 | Arrays | File | PASGAL | GBBS |
  |---|--:|--:|--:|--:|
  | web-google | 0.35 [0.26, 0.38] | 0.42 [0.36, 0.44] | 0.27 [0.21, 0.52] | 1.09 [0.82, 1.30] |
  | roadNet-CA, one-way streets | 0.69 [0.40, 0.83] | 0.75 [0.69, 0.99] | 0.58 [0.50, 0.68] | 2.69 [1.81, 2.91] |
  | sx-stackoverflow | 0.055 [0.050, 0.075] | 0.071 [0.070, 0.097] | 0.053 [0.050, 0.071] | 0.075 [0.059, 0.078] |

  On one thread and arrays: web-google 0.87, the road graph 1.53, sx-stackoverflow 0.21. The form
  before, with one search after the other from a random source: 1.57 to 1.8, 2.07 to 2.33 and
  0.29 to 0.33. The road graph is roadNet-CA with a quarter of its streets in one direction.
- **Local search in strong components was dropped.** A push went on from the nodes that it
  claimed for about 512 entries, as in PASGAL. On the road graph with one-way streets it took
  0.70 of the time on 16 threads and 1.3 on one, and web-google gained nothing that the noise
  shows. The entries that it reads depend on the threads, so a count of the work would no longer
  be equal from run to run.

### Shortest paths

All in `sssp.rs`, but for the marks.

- **`FUSE`, 1,024 nodes a worker.** A worker goes on with its own nodes in the same round. Time
  on 16 threads, quiet host, over a kernel that does so only in small rounds, with 1,024 / 4,096
  / 16,384 nodes: usa-road-d-usa 0.57 / 0.50 / 0.51, roadNet-CA 0.71 / 0.68 / 0.68, web-google
  0.83 for each, dblp-author-paper 1.04 / 1.10 / 1.09. 1,024 does the least harm. Without a
  bound, dblp-author-paper relaxes 395 M entries in place of 216 M.
- **`SMALL`, 1,024 nodes.** In such a round a worker relaxes a node at once: roadNet-CA takes 687
  rounds in place of 1,225, with 1 % more entries.
- **`BATCH`, 64 nodes.** Without groups, roadNet-CA takes 6 % more instructions.
- **`QUEUES`, 64,** was not measured. It is twice the threads of the reference machine.
- **The loop is inlined.** A call for each row makes the processor wait for a value that it has
  just stored: 2.4 times as many such conflicts and 1.3 times the time on web-google, one
  thread. A call for each node that is lowered costs 3 % of the instructions.
- **No pass for the marks of the buckets** (`edge_map/buckets.rs`). A node enters its bucket when
  its key changes: 2 to 10 % fewer instructions.

### Tables of the communities

Counts on nine graphs, on the pass that builds the graph of the next level.

- **`SLOTS`, 2^16** (`table.rs`). Two and four times as many are faster on none of 19 graphs.
- **`PIECE`, 2^13 entries** (`shared.rs`). The busiest of 32 threads has 1.35 times the mean on
  ldbc-graph500-22 and 1.13 or less on the other large ones. With 2^14 it has 1.83. With 2^12
  there are twice the pieces, and a fifth more additions to the shared array.
- **`TASK`, 2^14 entries** (`aggregate.rs`). The busiest of 16 threads has 1.02 to 1.04 times the
  mean, against 1.06 to 1.38 at 2^15.
- **`WHOLE`, 2^18 entries** (`table.rs`). At a half, rmat-20-a570 reads 24 % more entries through
  the shared array. At the double, one thread holds the largest row of com-youtube, and the
  ratio goes from 1.41 to 1.86.

### Queries

- **The set of nodes that a query has seen is bits only when they are smaller than the table**
  (`seen.rs`). Bits of up to 8 times the table made a search of three steps on com-orkut 1.12
  times slower.

## Memory and native I/O

What set the choices of `everygraph-core` and `everygraph-io`. **Exploratory,** on a loaded host.
Byte and fault counts do not depend on the load. Record, with the tables of each case:
`3ee50142d:docs/FINDINGS.md`, the section of the same name.

### Memory that the allocator keeps

- **glibc keeps freed blocks outside the ledger.** It raises its threshold for mapped blocks
  after each free, up to 32 MiB (mallopt(3)), and keeps what is below. A dictionary build held
  1.2 to 2.3 times its budget while the ledger was within it. Hence `PAGES`, which maps each
  large block on its own.
- **A large block starts at 128 KiB,** glibc's first threshold. At 1 MiB, the build of 500 M keys
  held 1.08 to 1.10 times its ledger; at 128 KiB, 0.95.
- **Freed blocks are kept for the next call.** When every freed block is unmapped, components
  called nine times on com-orkut take 1.10 times the time, and communities on roadNet-CA 1.08,
  with 116,155 page faults in place of 18,225.
- **Kept blocks show in the peak of a run and not in its estimate.** PageRank read from the drive
  on com-orkut held 60 to 68 MB above its ledger, and 5 MB with no block kept. The peak can so
  pass the estimate, but not the budget.
- **Kept blocks leave room for the reserve.** Without that, 8 of 50 runs of PageRank on
  wdc-host-2012 were killed at a budget that the planner names; with it, none of 50. Hence the
  reserve of a claim is held from the claim on.
- **A kept block counts with its page tables.** Beside 11.55 GB of kept blocks, a call was killed
  in 3 runs of 3 for the 23.8 MB of their page tables; with them counted, in none.
- **A kept block is given back whole.** To unmap only the tail that is over the limit saves no
  time (0.99, 0.95 and 0.99 in three cases), and leaves a higher peak in one of them.

### The heap of the process

- **The heaps of the threads are outside every ledger.** A directed ingest on 16 threads held
  64 MiB there and was killed at a budget that it fits. Hence `Heap`, the global allocator of the
  command line and of the Python module.
- **Buffers of 16 to 32 KiB stay in glibc,** because it gives memory back only from the top of a
  heap. The build of dblp-author-paper on 8 threads held 39 to 57 MB above its ledger. Lower
  thresholds cost 1.4 to 1.8 times the processor time. jemalloc was killed with its usual
  setting; mimalloc held 31 to 100 MB. With the slabs of `Heap` the build stays 0.6 to 5.6 MB
  below its ledger, at the same processor time.
- **The slabs have one lock.** In a loop that only allocates, 64 shards are up to 11 times faster
  on 32 threads. In product runs they change no time, they hold about 11 MB of the reserve on 16
  threads, and their page tables passed the allowance of the no-OOM suite.
- **`Heap` is not inlined.** Inlined at each allocation it makes the Python extension 2.0 MB
  larger; called, 0.2 MB.
- **A build must not hold more as its input grows.** From 250,000 to 1,000,000 keys at a budget
  of 32 MiB, the excess over the ledger grew by 18 to 52 MB on glibc's heap, and by 3 MB or less
  with `PAGES`. The test allows 8 MiB. It reads the excess after the build and not at its peak:
  the ledger counts a block when it is reserved, the kernel a page when it is first written.

- **Windows keeps nothing beyond the ledger that matters.** An ingest and the fast mode of the
  communities of rmat-20-a570 (16.8 M rows), each under a job limit equal to its budget, from
  the smallest budget to three times it: the 29 runs that were not refused all ended, and the
  peak commit charge was at most 2.4 MB above the peak of the ledger, where the reserve is 19 to
  25 MB. So no size class below a page is needed there. Rows:
  `bench/results/matrix/exploratory/20261229T*-default-*-windows-latest.jsonl.xz`.

### What the system calls available

- **macOS answers `host_statistics64` from a cache.** After a few calls in a second, of any
  processes together, the kernel gives the figures of an earlier call. While a program took 840
  MB, 17 commands in a row, each a new process, stated the same free memory, at the end 440 MB
  too much (run 52435419251 of `matrix.yml`, macOS 26). The counters of `sysctl` moved at each
  read, and were within 4 MB of `vm_stat` on a quiet machine. Hence the probe reads those.
- **A system swaps before nothing is available:** the figures of three systems, and of Linux in
  five sizes, are in [ADR 0031](adr/0031-planner-v2.md), "Why".

### The reserve

The reserve is the memory that the process holds and no ledger counts
([ADR 0035](adr/0035-what-the-budget-covers.md)). The validation matrix checks it: no run is
killed, and no anonymous peak is above the budget, on 1 to 16 threads.

- **Page tables: `(m + l) / 511`** of the mapped and the anonymous bytes. A map of 4 GiB held
  8,404,992 bytes: 2,048 tables and the 4 above them. A share of 1 / 512 counts the last level
  only, and is one page short for each GiB.
- **The index of the page cache: 1 / 435 of the file.** The kernel charges it to the group that
  reads the file first: a node of 592 bytes for each 64 pages. PageRank on com-friendster, one
  thread, cold, at its smallest budget, was killed 12 times of 12 for 24 MB of it, and never when
  another group had read the file before. A direct read is charged nothing (4,000 bytes for a file
  of 4 GiB, against 9.8 MB through a map).
- **The reserve is checked as a whole.** A check of each term was red on memory that killed no
  run. In its place, a cold run is repeated under a hard limit of its own peak plus its reserve
  ([bench/README.md](../bench/README.md#the-tight-limit-run)). With the reserve cut by hand, 24
  of 64 first runs and 3 of 4 second runs were killed, so the check sees a term that is missing.
  Under 5 GB it does not see the two terms above, which are 0.4 to 2.2 MB on such files: they
  need a file of 4 to 8 GB on one thread.

### File pages at the smallest budget

- **A scan needs no room for its file.** At the smallest budget the pages of the lists were read
  once in each pass, within 2 %, on five graphs up to com-friendster.
- **k-core reads its lists 91 to 204 times** through the map at its smallest budget on one
  thread, because each miss reads 128 KiB. With `MADV_RANDOM` it reads 10 to 34 times. The times
  do not decide between the two (0.34 to 1.39 on one graph); paired runs on an idle host are
  #448's. With 240 MB more, com-orkut reads its lists 37 times, in 41 s in place of 223.

### Copies and fills

- **A copy out of a map goes front to back, in pieces of 1 MiB.** One `memcpy` may run back to
  front, and the kernel reads nothing ahead of that: the check of a graph of 2.2 GB took four
  times as long. On a warm map, pieces of 64 KiB copy at 0.83 of the speed of one copy, 256 KiB
  at 0.96, one page at 0.4.
- **Direct reads have a bound on the bytes in flight,** 32 MiB. Without it, 8 threads read at 0.74
  to 0.81 of the rate of 4, and 32 at 0.68 to 0.76.
- **An array for each node is filled in parallel from the start.** Safe code writes each element
  twice: 1.70 times the time at 2^24 elements of 4 bytes, 2.12 at 2^27, on 16 threads. At 3 M
  elements the two are level.

## Other tools

Exploratory; record: `3ee50142d:docs/FINDINGS.md`, section F2.

- **One shortest path on com-livejournal, 3 threads:** Neo4j 6.4 ms, igraph 291 ms, LadybugDB
  2,550 ms, rustworkx 4,785 ms; DuckPGQ ran out of memory. The versions of DuckPGQ and LadybugDB
  are old: run them again before a comparison is published (#95).
- **NetworkX with a faster backend spends its time in the conversion:** 23.4 s for
  com-livejournal. With the conversion counted, a fast PageRank gains 2.0 times over plain
  NetworkX, and components nothing (0.92) (#86).
- **A call from Python costs 28 to 40 ns,** so a loop of single look-ups in Python is bounded by
  Python.
- The times of GBBS, ConnectIt, PASGAL, COST, NetworKit, igraph and GVE-Leiden on com-orkut are
  in the file of [Kernels against the best known implementations](#kernels-against-the-best-known-implementations).
