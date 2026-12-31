# Roadmap

What is built, and in which order. The issues on GitHub hold the work and its details. What
the product is for is in [DESIGN.md](DESIGN.md).

## Goals

1. **Version 0.1, when the product is really usable:** open, ask and see, with the two
   guarantees ([DESIGN.md](DESIGN.md) § 1), installed with one command on Linux, macOS and
   Windows. The user configures nothing: `eg.read(...)`, `g.pagerank()`,
   `g.communities()`, `g.map().show()`; a budget only if they want another one.
2. **The full LDBC Graphalytics suite on one machine:** all six algorithms on every
   official dataset up to graph500-30 (447 M nodes, 17 B edges), which does not fit in
   this machine's memory.
3. **The target scale:** graphs of billions of nodes and hundreds of billions of edges on
   one workstation with 64–128 GB of RAM and 1–2 TB of disk.

## How work is accepted

- **No numeric targets.** A milestone is accepted on guarantees and recorded comparisons:
  - no OOM: every refusal names a budget that works, the smallest where it is known before
    the work, and that budget then runs;
  - the same bits for deterministic operations on every machine, budget and thread count;
  - memory estimates monotone in the budget; a view never needs more than its parent;
  - recorded in every cell of the validation matrix: regret against the best measured
    plan, steps across budgets, and the gap to the best known implementation, like for
    like, with the form of the graph that each row ran on.
- **A piece is finished** when its issue says, with the proof, which of these it is: near
  the limit (the least that the hardware and the problem allow); limited by a promise
  (which one, and its price); not worth it (why). A piece that can still be improved is
  not finished, and its issue says by how much and how. Work on it also stops when the
  attempts give no gain that a user notices. A figure written as a goal is indicative: the
  measure is the distance from the limit.
- **A gain is protected.** The theme that brings it adds its case to the nightly gate
  (`bench/specs/gate.toml`), or a count that the load does not change (instructions,
  rounds, entries read). The gate runs small graphs on 4 cores, so a gain at 16 threads
  needs a count.
- **The common piece first.** An improvement that serves many operations goes before one
  that serves one. What a faster program does enters if it fits an engine that is general,
  exact, deterministic and inside its budget; else its issue says why not.
- **An idea that was not tried is not lost.** Each road that looked good and was not tried is
  a line of #1057: the idea, why it may pay, the trial that decides it, and when to look at it
  again. The end of each zone, and each version, read them.
- **Every graph, every machine.** No default rests on a few graphs or on this host. The
  validation matrix (graph families × sizes × budgets × machine shapes:
  [ADR 0030](adr/0030-validation-matrix.md)) gates every default.
- **Production systems first, papers second,** as the source of design ideas.
- **Existing code meets the design first,** before new features build on it. When the
  design changes, old code is reworked, merged or deleted.
- **A zone of the code ends** by `docs/WORK.md` § 8: compared with the baseline, and read by one
  who wrote none of it.

## A release and a freeze

They are two acts. A version that people can install comes out when it is useful, and freezes
nothing: any later version may change a name, a result or a format, and its notes say what
changed. **The freeze** is one act of its own: the formats and the public names (#273).
No issue and no milestone waits for it.

Until then the repository has one state of each format, the last. A file of another version
is refused with "build it again", and no reader of an earlier form stays in the
code. So a change of the bytes needs no reason but its worth, and is never hurried by a
date.

## The order

The code is written again in its best form before anybody installs it, and no feature is written
while that goes on. The base comes first, because everything stands on it. It has one writer. One
issue is one theme; its text says what is done, what is decided and what is left.

**First, two small repairs, each in its final form:** a commit that a failed sync can lose, and one
owner for each file that is written (#1131, #298); then a small weight beside a large one, and rows
put in order by a rounded number (#1227, point 1). Then the nightly comparison of the times and of
the growth is made to see what it compares (#866, #1261), since the work that follows leans on it.

### 1. The base

| What a person gets | Issue |
|---|---|
| The rules of work are one page, and the tools that serve them one command | #1261 |
| The tests are few and fast, ask from outside, and a red one always shows a defect | #866 |
| A graph file is never lost and never wrong, and is opened in one way | #1131 |
| What is planned is what is held: one ledger, read by the plan and by the run | #1226 |
| An ingest, a call and a map have one driver, and all that writes a file has one output | #298 |
| The words of a plan, a result and a refusal are true, and the same on each surface | #1027 |

### 2. The zones

Each zone of the code and its tests, from the worst to the best (#1227). Before its page, the part
of the reading that #1227 lists for it. Right after the base the packages are built, and tried on the
three systems, with no announcement (#1045).

### 3. What a person meets first

| What a person gets | Issue |
|---|---|
| A table is read right, and no row or column is taken wrongly in silence | #1260 |
| Every column of the table reaches the graph and comes back with the same values | #839 |
| Python reads data in memory and saves it | #1025 |
| **The engine can be installed: the pre-release** | #1045 |

### 4. Before version 0.1

| What a person gets | Issues, in their order |
|---|---|
| The map from Python, with one's own names and colours | #1033 |
| The groups are found once, kept, and read level by level | #281 |
| A part of a graph is taken by every operation; how two nodes are connected | #1037, #1043 |
| Results and their identifiers leave fast, without a copy | #83 |
| Every operation on a graph larger than the memory, with the same bits | #435 |
| An ingest on all the cores; each operation near the best known implementation | #439, #438 |
| To and from NetworkX, igraph, SciPy, Neo4j and file formats | #85 |
| The map says what it shows; it is for everybody, is shared, is in a notebook, and holds any real graph | #78, #77, #75, #76, #1034 |
| Groups of a graph larger than the memory; groups as good and as fast as the best tools | #60, #259 |
| What kind of graph this is; what a group is made of; distances and what is in the middle | #183, #1197, #52 |
| A Rust program embeds the engine; an algorithm of one's own | #723, #1146 |
| The command line and Python, whole | #247 |
| The site: to learn, to compare, to see | #99, #100, #1064 |
| The product tried as a person uses it, on three systems | #450 |
| **Version 0.1** | #105 |

**Version 0.1 is accepted when:**

- Each issue above it in "The order" is closed.
- The guarantees hold in every cell of the validation subset, on this host restricted and
  on the GitHub runners (Linux, macOS, Windows).
- It works end to end: a file becomes a graph; every 0.1 operation runs inside a budget,
  also on a graph of more than 2^27 nodes; communities run on Friendster under a budget
  smaller than in RAM; the map of a 10^9-edge graph is built under a budget and opens
  from a static URL.
- `pip install` works on Linux, macOS and Windows; the CLI and Python list the same
  operations from one registry.
- The oracle's certificates catch known wrong outputs; the paired-round gate runs on
  benchmark changes.
- Every kernel has an official like-for-like comparison with the best known
  implementation (#100), and every gap is recorded with its cause and an issue.
- The last simplification pass found no unused or duplicated code.

### 5. After version 0.1

They do not depend on each other but for the line `Depends on` of each issue.

| Theme | What a person gets |
|---|---|
| Proof | LDBC Graphalytics on every official dataset (#209); the comparison that anyone can make again, and the paper (#104) |
| Questions | Questions in time (#94); a shape asked for (#110); a fast answer on a graph larger than the memory (#92) |
| Map | The engine beside the map (#74); a link and a filter (#1061); one's own groups and names (#1126); a map with no person in it (#196); a figure and a report of one page (#1062); how the parts of a group are joined (#504); notes (#484); each node where the data says (#985); a faster layout (#1053) |
| Data | A workbook, GML, Pajek (#1201); the files of other fields (#1144); a graph that grows (#111) |
| Operations | Alike nodes, and a row of numbers for each (#1143); weak points, tight parts, the order of tasks (#489); colours, pairs, independent nodes (#490); flow (#494); from who does what to a network (#495); graphs made from a seed (#488) |
| Scale | A hundred billion links, and more than 4.29 billion nodes (#500) |
| Other ways in | NetworkX calls Everygraph (#86); a page in the browser (#108); an assistant (#109); a desktop application (#113) |

**Outside the order:** the freeze (#273), funding and a second maintainer (#115), a lawyer's answer
(#122), and the ideas that are not planned (#1057).

## The risks that decide the plan

1. **Groups of a graph larger than the memory, with the same bits.** Local moving and refinement
   read the file about once each time. Most of what Leiden reads from the disk is now the build
   of its first smaller graph, and #60 builds it in one pass. If com-friendster does not follow
   the model (#60), a working copy with the nodes in another order is the way out: slower, and
   known to work.
2. **The planner without a time model.** The planner decides by declared memory and the
   obvious choice, and the budget that is left over holds a part of the graph. If the matrix
   shows regret, two ideas of #1057 (a rule by measured rates, a cost model) ask what would
   remove it.
3. **Operations by levels, from disk.** The choice per level, by bytes, of the lists to
   read comes from papers (FlashGraph, Graphene, GridGraph), not from a production engine.
   Without it, BFS and k-core run on a graph of high diameter that does not fit, and
   say that they are slow (#435).
4. **The code is written again before people have it.** What it promises is held by tests from
   outside (#866) and by a baseline of results, time and memory, taken before the first change.
   A zone that is worse than its baseline does not end.
5. **Generality.** Most measurements come from few graphs and one computer. The validation
   matrix, with web, road, bipartite, citation and synthetic graphs and the GitHub runners, is
   the answer.
6. **One maintainer.** Answered by scope discipline and by the funding and governance
   work of #115 (sustainability).
