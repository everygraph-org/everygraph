# ADR 0015: how Leiden runs: the order of its visits, its result and its memory

- **Status:** accepted
- **Open:** #1134, refinement drawn for each block of the file, and its reads at three budgets
- **Open:** #60, Leiden out of core
- **Open:** #455, the number of iterations, the rule that stops, and block order against id order on more families
- **Open:** #61, our quality against the reference tools on six families of graphs
- **Open:** #259, where the time goes

## Context

Communities are the ground of the map. Three things make them hard. The order in which the nodes
are visited decides the quality more than the algorithm does. On many threads, neighbours that
move at the same time undo each other or make the result depend on the schedule, which ADR 0014
does not allow. And the memory is set by a graph that nobody knows before the run: the quotient
graph, whose nodes are the communities found so far.

## Decision

The algorithm is Leiden: on each level, local moving, then refinement inside the communities
found, then a quotient graph for the next level.

**The result**

- **No community is disconnected.** The communities of the last level are split into their
  connected parts, in every mode.
- **One iteration is the default,** and three are the quality mode. An iteration ends when nothing
  moves, after ten levels, or when refinement leaves more than 80 % of the nodes alone.
- **The deterministic mode is the default** (ADR 0014).

**The order, in the deterministic mode.** A sweep visits the nodes in sub-rounds. All the nodes
of a sub-round decide on the state at its start, and then their moves are applied together.

- A level with `m` nodes that have an edge has `clamp(next_pow2(m / 65,536), 4, 1,024)`
  sub-rounds.
- **Local moving draws a sub-round, from the seed, for each block of nodes,** not for each node.
  A block is a run of nodes with about `E` entries of positive weight, so that a sweep reads each
  list once and in long runs. `E` is `2^min(14, floor(log2(M / 32R)))`, at least 1, with `M`
  the entries of the level and `R` its sub-rounds.
- **Swap prevention.** When some nodes go from community C to D while others go from D to C, only
  the direction with the larger total gain is applied. On a tie it is the moves to the smaller
  label.
- **Refinement draws a sub-round for each block too,** the same blocks as local moving. One worker
  visits a block in the order of the ids and applies each join at once, inside the block. Other
  blocks see the state at the start of the sub-round. At its end every join is applied but one
  into a node that itself joined another community. **This is not built** (#1134): today
  refinement draws a sub-round for each node.
- The schedule is a function of the graph, the seed, the level, the iteration and the stage.
  It is the same in memory and out of core.

**The order, in the fast mode.** A sweep visits blocks of 64 ids in a seeded random order and
applies each move at once. Its result changes from run to run.

**The memory.** A run needs about the same memory on 16 threads as on one.

1. **Each worker has one small table,** of at most 2^16 slots and 2^15 keys, to add the weights of
   a row by community. A run always reserves 16 of them.
2. **A wide row waits.** A row with more keys than a table holds, or with more than 2^18 entries,
   is set aside. When the others are done, all the threads build the wide rows one after another,
   in pieces of 2^13 entries, over one shared array with a cell for each community. Local moving,
   refinement and the quotient graph share this code.
3. **The quotient graph is cut into tasks by the work of its members,** 2^14 entries and members
   for each, at most 2^12 tasks.
4. **It is built in one pass when the budget has room,** else in two. The count of the rows keeps
   them, encoded, while there is room; when there is none it drops them, and the rows are built
   again. So the kept rows never refuse a budget that holds two passes.
5. **Its weights take 4 bytes** when those of the graph add up to less than 2^32, else 8.
6. **Every holder but the quotient graphs is exact** and is reserved before the work. Each of the
   first two quotient graphs is counted at a checkpoint of its own (ADR 0031) before a byte of it
   is reserved. Until its count the second is planned from none to as large as the first: it has no
   more nodes and no more entries. The later ones are no larger than the two that a level holds, so
   they need no count.

**A change of the schedule changes every deterministic result.** It is made on purpose: the
recorded hashes change in the same commit, and this record states the new rule.

## Why

All figures are for 16 threads and exploratory unless a line says otherwise.

**The order.** Visits in the order of the ids cost 2.0 to 2.1 points of modularity against blocks
of 64 in random order (com-livejournal and orkut, fast mode, idle host), while Louvain and Leiden
in the same order differ by 0.4 at most. The random order takes 1.38 to 1.63 times as long. Three
iterations are within 0.74 % of the best reference tool on these two graphs; one is 2.7 to 3.4 %
below.

**Blocks and swap prevention.** A 4 KiB page of Friendster holds the lists of about 26 nodes, so a
draw for each node reads each page again in many sub-rounds. With blocks, local moving reads the
file 1.04 times in a sweep, in place of 2.09. Swap prevention is what makes blocks possible:
without it, the modularity of roadNet-CA falls from 0.99 to about 0.70. `E` must follow the size
of the level: with a fixed 2^12 a coarse level of 38 nodes was one block, and the modularity of
orkut fell to 0.003.

**Against the other tools.** On twelve graphs of six families, one iteration is 0.0006 to 0.028 of
modularity below the best of six tools, which run two or three. With three it is above on three
graphs, below on one by 0.0001, and the seeds do not tell them apart on the other eight
([FINDINGS](../FINDINGS.md#quality-of-the-communities)).

**Refinement in blocks.** It reads the file 1.01 to 1.22 times in a pass, in place of 21 to 60.
Level 0 of Friendster in 8 GiB then reads 84 GB in place of 296, in 0.37 to 0.41 of the time. The
quality is in or above the spread between seeds on the graphs measured, and the time in memory is
0.89 to 1.04 times. It was measured for greedy refinement on undirected graphs only.

**The memory.** Friendster on 16 threads holds 17.2 GB in the ledger. Its plan says 66.7 GB at the
start and 30.3 GB once the first quotient graph is counted. com-livejournal runs in 1 GB on one
thread. The time against tables that grow with the widest row is 0.61 to 0.99 on nine graphs. The
sizes are counts that hold on every machine: tables of 2^16 and 2^17 keys gain nothing that can be
measured, and tables of 2^14 and 2^13 take 1.43 and 1.94 times as long on a graph with few
communities.

**Tried and lost:**

- *Refinement where all the nodes of a block decide at once.* It cancels almost every join when
  neighbours share a sub-round: modularity 0.40 in place of 0.99 on roadNet-CA.
- *Refinement as a forest of picks (pLeidenR).* Its quality is lower on 6 of 8 cases, and the
  quotient graph up to 2.6 times larger.
- *A seeded renumbering of the nodes when a file is built.* It costs 5 to 31 % of the size and
  slows every operation. A renumbered copy for the run alone stays the way out for #60, if the
  reads do not follow the model.
- *Tables that grow with the keys they find.* A worker still holds the widest row, and that row
  is one task: slower on nine graphs of nine.
- *One large table that workers wait for.* Wide rows are 27 % of the first quotient graph of orkut
  and 64 % of the second of Friendster, and it builds them on one thread.

## Consequences

- Out of core, local moving reads the file about once in a sweep, but refinement still reads it
  many times (#1134). Coarser levels are in memory only (#60).
- A run whose budget is less than its plan at the start can be refused at a count: at the first
  after about half of its time, at the second late. Work is lost. The first refusal names what is
  enough for sure, the second the smallest budget, and a run that the second may still refuse
  says so at the first.
- Each thread above 16 adds a table of 1.3 MB. A graph of a few thousand nodes reserves the 16
  tables too.
- On a graph with hardly any communities the quotient graph is almost as large as the graph, and
  swap prevention costs about 1 % of the modularity.
- A node that a cancelled move woke stays awake: one more look, never a wrong result.

## What would change it

- On the families of the validation matrix, block order does not beat id order by more than the
  spread between seeds, or costs more time than its quality is worth (#455).
- Three iterations fall below the best reference tool by more than that spread. They do on
  web-google, by 0.0001, and on two LFR graphs, by 0.0003 ([FINDINGS](../FINDINGS.md#quality-of-the-communities), #455).
- Refinement in blocks loses quality on directed graphs or with random refinement, or its reads do
  not follow the model (#1134).
- A graph where the wide rows take more time than all the others.
