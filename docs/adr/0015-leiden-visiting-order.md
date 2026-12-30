# ADR 0015: how Leiden runs: the order of its visits, its result and its memory

- **Status:** accepted
- **Open:** #1134, what refinement reads on com-friendster at three budgets
- **Open:** #60, Leiden out of core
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
- **A person asks for a quality,** and not for a number of iterations: `quality="normal"`, the
  default, is three of them; `"low"` is one, sooner and a little less good; `"high"` is ten, a
  little better for about three times as long. A number says nothing to who wants good groups, and
  the count behind a word can follow what we measure.
- **An iteration ends** when refinement joins no two nodes, or when it leaves more than 80 % of
  them alone. Nodes without a neighbour are left out of that count. A level where no node moves
  does not end it: a community can still hold several refined ones, which move as wholes on the
  next level.
- **So it always ends, and no limit on the levels is needed.** Of `m` nodes that have a neighbour,
  a level that another one follows leaves at most `0.8·m`. There are at most
  `log(m) / log(1.25) + 2` levels, 101 for the 2^32 nodes that a graph can have, with at most
  `5·m` of these nodes on all of them together. A level makes at most 20 sweeps.
- **No iteration is run where no two communities can merge.** A node joins only a community that it
  has an edge to. When no edge leaves a community, a later iteration could only take one apart,
  which the levels that built it did not do. So the run ends with those, and with the levels that
  it has.
- **No result is worth less than single nodes, and no iteration ends below its start.** At the end
  of the moves of a level, what its communities are worth is counted without rounding. Where that
  is less than at the start of the level, the level takes back the communities that it began with.
  This holds in both modes, for each objective, seed and resolution.
- **A graph is not cut for nothing.** Where the communities at the end of an iteration are worth no
  more than all the nodes in one, the result is the connected parts of the graph.
- **The deterministic mode is the default** (ADR 0014).

**One level**

- **Local moving stops** when a sweep gains at most a tenth of what the first sweep of that level
  gained. The rule has no unit, so it holds on each level, on each graph and for each objective.
- **A node can also leave for a community of its own,** which is worth nothing: more than the one it
  is in, when that has grown too large for it.
- **Refinement takes the best gain among the well-connected** (Traag et al. 2019, Algorithm A.2,
  with no draw). A node joins only when it is well connected to the rest of its community, and only
  a refined community that is.

**The rule that chose the default** (#455). The default is the cheapest variant that

1. keeps each level of its result, because the product gives them to a person
   ([api-sketch](../api-sketch.md), § 3.5);
2. on most families of graphs is above the best of the reference tools, or not told from it by the
   seeds; and
3. on no family is below that tool by more than the spread, which is 2.7 standard deviations of
   the tool over its seeds: the range to expect of seven draws. So a variant gains nothing from
   its own noise.

A gap under 0.0002 of modularity on one family does not refuse a variant: no person can see it. The
issue had the rule before any run, with neither the first point nor a definition of the spread.
Both, and the sentence on 0.0002, were added **after** two batches of seeds were seen, and before
the last check, on seeds that nothing had used
([FINDINGS](../FINDINGS.md#the-default-of-the-communities)).

**A later change of the schedule** is not worse when, on each graph of the last check, its mean
modularity is not below that of the default before by more than 0.0002, on seeds that no choice has
seen, the same for both. This sentence was written before the first such run, and it asks to see
less than the noise of some graphs. So a graph has enough seeds when the standard error of the mean
difference, seed by seed, is at most 0.0001: `(σ / 0.0001)²` seeds, with `σ` the standard deviation
of the difference on one seed. 21 seeds are enough for `σ` up to 0.0004. planted-20x100-80-8 has a
`σ` of 0.0035 and needs about 1,200. Where a graph is too large for that, the difference stands with
its standard error, and does not decide. The number of seeds was added later: after the first 21
seeds of the repair of the joint moves, and after the 2,000 more of planted-20x100-80-8 and the 300
of lfr-0.7, whose number and whose right to decide were fixed before they ran.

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
- **Joint gain.** Each node counts the community that it joins without the others that join it at
  once. Of those, only as many are applied as gain together, the largest gain first. The edges
  between them are not looked at, so the sum is on the safe side.
- **Refinement draws a sub-round for each block too,** the same blocks as local moving, with or
  without directions. One worker visits a block in the
  order of the ids. A node that is still alone decides on the state at the start of the sub-round
  and on the joins of its own block, which no other block sees. At the end every join is applied
  but one into the community of a node that itself joined another: that is a node of another block.
  The nodes whose row is too wide for a table decide after that, one after another.
- The schedule is a function of the graph, the seed, the level and the iteration.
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
recorded hashes change in the same commit, this record states the new rule, and the results kept
in graph files take a new version, so that an older one is not served.

## Why

All figures are for 16 threads and exploratory unless a line says otherwise.

**The order.** Visits in the order of the ids cost 2.0 to 2.1 points of modularity against blocks
of 64 in random order (com-livejournal and orkut, fast mode, idle host), while Louvain and Leiden
in the same order differ by 0.4 at most. The random order takes 1.38 to 1.63 times as long.

**Blocks and swap prevention.** A 4 KiB page of Friendster holds the lists of about 26 nodes, so a
draw for each node reads each page again in many sub-rounds. With blocks, local moving reads the
file 1.04 times in a sweep, in place of 2.09. Swap prevention is what makes blocks possible:
without it, the modularity of roadNet-CA falls from 0.99 to about 0.70. `E` must follow the size
of the level: with a fixed 2^12 a coarse level of 38 nodes was one block, and the modularity of
orkut fell to 0.003.

**The default** ([FINDINGS](../FINDINGS.md#the-default-of-the-communities)). One iteration, the
default before, was below the best reference by more than the spread on 17 of 23 graphs. Of 90
sets of options, the present one passes on new seeds on every family but one: the planted graphs,
where it is 0.00004 below on lfr-0.2 and 0.00012 on lfr-0.4. A gap under 0.0002 of modularity on
one family is one that no person can see, so it is still the default. It costs 2.1 to 2.8 times
the instructions of one iteration before, and 31 more bytes for each node.

- *Two iterations with prolongation* cost less, 2.0 to 2.4 times, but the last communities then
  move on the finer levels, and the levels of the result are no longer those of the run. They fail
  on the same two graphs, on web-google and on europe-osm.
- *The random choice of the original refinement* is above the best gain on no graph of 19 where the
  seeds show a difference, and takes 0.97 to 1.42 times the instructions.
- *The best gain without the test of good connection* takes 0.93 to 0.98 times the instructions,
  and is below on web-google by 0.00005, which is enough to fail there.
- *A limit of ten levels* cut europe-osm while communities still merged: 12,876 of them in place of
  3,017, and modularity 0.99850 in place of 0.99894, at the same cost.
- *A share of the first sweep* in place of a fixed gain moves the quality little between a
  twentieth and a fifth. It is taken because it has no unit: a fixed gain means another thing on
  each graph and for the other objective.

**Joint moves** ([FINDINGS](../FINDINGS.md#moves-that-lose-together)). All the nodes of a sub-round
decide on the same state, so many can join one community at once, each with a gain that is true
only alone. At a resolution of 20 and more this gave results far below single nodes. Three things
were tried, alone and together:

- *The joint gain alone* takes the harm away, and moves the modularity at a resolution of 1 by less
  than 0.0001 on 16 graphs of 18. The seeds do not tell the other two from no change.
- *A move to an empty community alone* does not: it repairs what is done, later and not always.
  With the joint gain it raises the modularity a little on nearly every graph, for no cost that
  shows. So the rule is both.
- *The check at the end of a level* is what makes the rule certain, for the two others look at one
  sub-round. It adds up what the communities are worth, once for a level.

**A cut for nothing.** Where all the nodes of one side have the same neighbours, as three hubs
with the same 3,000 leaves, each cut in equal parts has a modularity of 0, as the whole graph has.
Which one a run gave was a matter of the seed: 7 of 15 were cut before the repair and 8 of 10 after
it, some of them below 0. Such a cut tells a person of groups that are not there.

**Refinement in blocks.** It reads the file 1.1 to 1.7 times on six graphs, in place of 15 to 54
with a draw for each node. The quality is in or above the spread between seeds of that draw in
all of 18 cases: the best gain and the random one, one iteration and three, with and without
directions. Long chains lose a little: a path of 300,000 nodes goes from 0.99575 to 0.99516,
lower with every seed, and europe-osm with three iterations from 0.99892 to 0.99891. With one
iteration europe-osm gains 0.0001. No rule for these graphs alone is worth a second order. In a
prototype, level 0 of Friendster in 8 GiB read 84 GB in place of 296, in 0.37 to 0.41 of the time
([FINDINGS](../FINDINGS.md#communities-below-the-memory-of-the-graph)).

**Where an iteration ends.** An iteration that ends where no node moves stops at the blocks of a
graph whose groups hold blocks, and more iterations change nothing. The present rule finds the
groups with every seed. On a forest it makes levels where no node moves, for the same partition.
There each community is a whole tree, so the later iterations are not run.

**The memory.** These figures are of one iteration, with a level state of 49 bytes a node, 31 less
than now; com-friendster has not run with the present default (#455). On 16 threads it holds
18.0 GB in the ledger. What its plan says:

| When | Needs at least | Enough for sure |
|---|--:|--:|
| before the work | 5.8 GB | 66.9 GB |
| once the first quotient graph is counted | 20.2 GB | 31.7 GB |
| once the second is | 20.2 GB | 20.2 GB |

It ends on all 16 threads, with the same communities, in the default budget of a machine with 64 GB
(51.2 GB) and in that of one with 32 GB (25.6 GB), each under a hard limit of that budget with no
swap. In the first it reads 31 GB from the disk, in the second 163 GB, 15.7 times the edges, for 5.4
GB are left to them (`bench/results/no-oom/exploratory/20261228T170017Z-ea2c4dde0d77.jsonl`).

com-livejournal runs in 1 GB on one thread. The time against tables that grow with the widest row is
0.61 to 0.99 on nine graphs. The sizes are counts that hold on every machine: tables of 2^16 and
2^17 keys gain nothing that can be measured, and tables of 2^14 and 2^13 take 1.43 and 1.94 times as
long on a graph with few communities.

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

- Out of core, a sweep of local moving and the refinement read the file about once each. What
  reads it most is the build of the first quotient graph: it takes the lists of the members of each
  community, and nearly every list costs a page of its own. It reads 24 to 541 times the file,
  where all of level 0 reads 7 to 35 times. #60 builds it in one pass, in the order of the nodes.
- Coarser levels are in memory only (#60).
- A run whose budget is less than its plan at the start can be refused at a count. Each iteration
  makes a new quotient graph of the whole graph, whose size nobody knows before: so a run counts
  up to twice in each iteration, and only a count of the last names the smallest budget. The
  others name what is enough for sure, which is the plan of the start. Work is lost, more of it
  the later the count, and a run that a later count may still refuse says so at the first. With
  `quality="low"` there are two counts.
- Each thread above 16 adds a table of 1.3 MB. A graph of a few thousand nodes reserves the 16
  tables too.
- On a graph with hardly any communities the quotient graph is almost as large as the graph, and
  swap prevention costs about 1 % of the modularity.
- A node that a cancelled move woke stays awake: one more look, never a wrong result.

## What would change it

- On the families of the validation matrix, block order does not beat id order by more than the
  spread between seeds, or costs more time than its quality is worth (#455).
- The default falls below the best reference tool by more than the spread, and by 0.0002 or more, on
  a family.
- The reads of refinement do not follow the model on com-friendster (#1134).
- A graph where the wide rows take more time than all the others.
