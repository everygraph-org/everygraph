# ADR 0042 — Lists are found by lines of 48 nodes, and short lists have a form of their own

- **Status:** accepted, partly validated
- **Decision:** D4 in [DESIGN.md](../DESIGN.md#4-decisions) (amends ADR 0004: conditions 1 and 4,
  the blocks, and the word "never" of its planner rule)
- **Date:** 2026-12-27

## Context

An operation reads every list through the index of the adjacency. ADR 0004 chose that index
(two Elias–Fano sequences, the places of the records and the entry offsets) and was measured
on four social graphs, where a list has tens of entries. Most nodes of most graphs have a
short list: a road graph has 2 or 3 entries a node, and a web or a citation graph has many
nodes with fewer than 16. There, to find a list costs more than to read it: two walks for
each list in a scan, six `select` for a list taken at random. The product reads the graph
file and never plain arrays, so a user pays this in every operation: BFS on roadNet-CA at 16
threads took 49.9 ms on the file and 17.9 on plain arrays (#1049).

Two ways were built outside the repository and measured in one program:

- **A, lines:** new bytes.
- **B, a better reader of the same bytes:** one cursor for the lists of a task, taken in
  increasing order, and a leaner decoder for the scans.

## Decision

**A.** The adjacency has version 2 of its index, and a second form of list:

1. **One line of 64 bytes for each 48 nodes,** aligned to a cache line. It holds a place in the
   data, the number of entries before the line, and one byte for each node. The byte of a
   short list gives its length and the width of its entries, so its degree and its place come
   from the line alone. A list is found with one read of the index, or two when it is long.
2. **A list of 1 to 15 entries is short:** each entry is its difference from the node, in 1 to
   4 bytes, one width for the list. **A longer list is the record of ADR 0004, unchanged,** so
   its decoders and its prefixes stay. A small table in the index gives the degree and the
   place of each long list.
3. **The data of a line has its long records first, then its short lists.** A writer sends a
   long record out at once and holds at most 2,880 bytes of short lists. It never holds a
   whole line, which on twitter-sym has 51 M entries.
4. **The entry order does not change.** Weights, times, `edges` and `.events` are found as
   before, and so is the graph's identity.
5. **No blocks.** In version 1 a block of about 64K entries is the unit of encoding, its codec
   byte is kept for other codings (an archival one, a chunk directory in long records, #174),
   and the readers of a whole graph take their batches from it. In version 2 the unit of
   encoding is the list; the free values of a node byte (0x40 to 0x7F, 0x81 to 0xFF) take the
   place of the codec byte; and a batch closes before the list that would take it past 65,536
   entries, or at 65,536 nodes, with a longer list alone, which is the bound of today. Tasks
   are cut at any node. The reduction blocks of D14 follow from the graph alone, as before. The
   unit of memory is the list, never the line.
6. **The index is read once into the ledger,** and its hash and its rules are checked on that
   copy: a mapped file can change after a check. Each read of a short list checks that its
   entries rise.
7. **One writer and one reader.** A file of version 1 is refused with "build it again" (#1023),
   and no reader of the earlier form stays in the code.

Conditions 2 (scans decode batches of lists) and 3 (queries decode prefixes) of ADR 0004 hold.
Its rule on the decoded copy said "never" for PageRank, components, k-core, triangles and
Leiden, from social graphs alone: it stays the default, and #447 measures it again on lines.
The flat index of condition 6 was never built; #337 says on lines whether it has a use.

The flag `sparse` of ADR 0028 (A1) stays reserved: its sequence of the nodes that have a list
goes after the table, and the lines then cover only these nodes.

The choice follows ADR 0039. No form is the best on every graph. Both together would be two
readers and two writers of the same lists, so the engine cannot choose for each graph at a
small cost. Of the two, A has the smaller harm in its worst case.

## Evidence

A quiet host (Ryzen 9 7950X, 16 cores), 2026-12-27; graphs in memory; exploratory. Plain
arrays, B and A in turn in one program; the 67 results compared are equal; medians of 4 to 66
turns at 16 threads. The rows, the program and the counts of bytes are in `lab/lines/`; the
tables at 1 and 32 threads (fewer turns, a direction only) in
https://github.com/everygraph-org/everygraph/issues/1049#issuecomment-8107172738.

**Time of A against B, 16 threads, in %:**

| | roadnet-ca | usa-road | forest-20 | web-google | dblp | rmat-20-a570 | lj | orkut | mean |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| PageRank | −33 | −11 | −31 | −16 | −8 | −4 | −7 | +4 | −14 |
| Components, one pass | −23 | −20 | −17 | −7 | −14 | −3 | −5 | +1 | −11 |
| BFS | −21 | −21 | −16 | −21 | −32 | −16 | −19 | −8 | −19 |
| SSSP | −13 | −11 | −27 | −5 | −3 | −6 | −3 | −1 | −9 |
| k-core | −25 | −24 | −20 | −7 | −16 | −5 | −4 | −2 | −13 |
| A random read | −73 | −54 | −62 | −42 | −46 | −32 | −27 | +2 | −46 |

**Time over that of plain arrays, 16 threads, geometric mean of the eight graphs:**

| | PageRank | Components | BFS | SSSP | k-core | A random read |
|---|--:|--:|--:|--:|--:|--:|
| B | 1.11 | 1.21 | 1.53 | 1.18 | 1.26 | 2.30 |
| A | 0.95 | 1.07 | 1.23 | 1.07 | 1.10 | 1.24 |

- **The worst cases.** Of 151 pairs of figures, A is slower than B by more than 2 % in two, both
  on com-orkut: PageRank at 16 threads (+4 %, turns that overlap; −2 % at 32 threads) and a
  random read at 1 thread (+9 %, one turn). There a list takes three misses in a row: line,
  table, record. Two short runs at 6 threads on a busy host, the day before, had com-orkut 9 to
  14 % slower on PageRank and 21 to 27 % on a random read. The quiet window had no run at 6
  threads, and com-orkut is the graph to measure again. The −73 % on roadNet-CA is against a B that had
  two speeds in this run; against the better one it is about −61 %.
- **The price in bytes,** of the index and the data of one adjacency, not of a whole file. On
  the graphs above 3 MB: −12.6 % (a path) to +14.3 % (the in-lists of Wikipedia's clicks);
  usa-road +10.6 %, com-orkut +1.7 %, Friendster +1.0 %. A small graph grows more, because its
  lines are whole: −10 to +37 % at about 1,000 nodes, and 1.8 to 2.5 times at 8 to 10 nodes,
  which is some hundred bytes.
- **The price in memory,** of the index: 10.7 bits a node, and for each long list 32 bits more,
  or 128 in a line of very long ones; so at most 139, but for the whole lines of a graph of a
  few nodes. roadNet-CA goes from 9.5 to 10.7 bits a node, com-orkut from 19.4 to 36.5,
  rmat-20-a250 from 17.2 to 42.6, and the worst graph of the matrix, ldbc-dota-league, from
  27.7 to 126.5 (0.2 to 1.0 MB).
- **The price at open.** The check with its hash takes 6.6 ms on com-orkut on one thread, where
  version 1 takes 4.4 with no hash. On the other five graphs measured it is faster.
- **Damage that a read does not see.** The part of the changed bits in the data that give a
  wrong list with no error, version 1 → lines: roadNet-CA 84 → 71 %, com-livejournal 82 → 78,
  web-google 75 → 72, rmat-20-a570 68 → 68, forest-20 74 → 75. Without the check of point 6 it
  would be 99 % on roadNet-CA. Only `verify`, which reads the hash of the data, finds the rest,
  as before.
- **The choices inside A** (48 nodes, 15 entries, the order in a line, the two sizes of a table's
  item) have their reasons and figures in the specification,
  https://github.com/everygraph-org/everygraph/issues/1049#issuecomment-8107173073.

**Not measured:** lists streamed from the file, a run under a budget, weights and `.events` on
lines, a processor without SSSE3 (NEON, wasm), the writer on many threads, the smallest
budgets. Each is a box of #1049.

## Consequences

- `docs/spec/eg-adjacency.md` gets its version 2 with the code. Until then it describes the
  bytes of today.
- The code that finds, writes or cuts lists changes (#1049): the format, the kernels' edge map,
  the ingest, the engine (`represent.rs`, the planner's bounds), the stored hierarchies of
  `everygraph-community`, `verify`, the fuzz targets, `tools/eg_container.py` and
  `tools/wasm-codec`. The container, the `.events` section and the columns do not change.
- `.stats` gets a new version with it: its size of the in-lists takes the new size of a list, and
  its least size becomes one byte an entry, because today's rule would refuse a right file.
- The graph files of a user and of this host are built again once.
- A graph of long lists needs a larger smallest budget, because its index grows. #1049 records
  it on every graph of the matrix.
- B's cursor is not built. A prefetch for frontiers and a gap-coded short list are ideas not
  tried (#1055, #1056).

## What would change our mind

- In the product, on the validation matrix, an operation is slower on lines than on version 1
  by more than the noise, and a repair is not found. On com-orkut the limit is 5 % for an
  operation and 10 % for a random read.
- The build of twitter-2010 needs a larger smallest budget than today.
- A processor without SSSE3 reads lines slower than version 1.

After the freeze (#273) a change of these bytes costs a user's files; until then it costs one
more build.

## Closed by

#1049 (the code, its boxes for what was not measured).
