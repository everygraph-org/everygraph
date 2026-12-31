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
- **No connected part of a graph is cut for nothing.** Where the communities of a connected part are
  worth no more at the end of an iteration than that part as one, it is one community.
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
Both, and the sentence on 0.0002, were added **after** two batches of seeds were seen. No dated
trace shows that they were written before the rows of the last check
([FINDINGS](../FINDINGS.md#the-default-of-the-communities)). The sentence on 0.0002 decides the
choice: without it none of the four variants of the last check passes. The rule has not changed
since, and it was asked again on seeds 101 to 121, after the repair of the joint moves.

**A later change of the schedule** is not worse when, on each graph of the last check, its mean
modularity is not below that of the default before by more than 0.0002, on seeds that no choice has
seen, the same for both. That is less than the noise of some graphs. So a graph has enough seeds
when the standard error of the mean difference, seed by seed, is at most 0.0001: `(σ / 0.0001)²`
seeds, with `σ` the standard deviation of the difference on one seed. 21 seeds are enough for `σ` up
to 0.0004; planted-20x100-80-8 has a `σ` of 0.0035 and needs about 1,200. Where a graph is too large
for that, the difference stands with its standard error, and does not decide. The number of seeds
was added when the repair of the joint moves had been seen on seeds 61 to 81: planted-20x100-80-8 was
0.0008 below there, with a standard error of 0.0011, and 0.0003 above on 2,000 more seeds, with one
of 0.0001.

**The order, in the deterministic mode.** A sweep visits the nodes in sub-rounds. All the nodes
of a sub-round decide on the state at its start, and then their moves are applied together.

- A level with `m` nodes that have an edge has `clamp(next_pow2(m / 65,536), 4, 1,024)`
  sub-rounds.
- **A sub-round has at most 262,144 nodes,** or a 256th of those of the level where that is more:
  over three times those of an average one. A draw gives more only where most of the nodes are in a
  few blocks and these come together. Then the sub-round is cut, in refinement
  between two blocks, and each part decides on what the one before left. So the memory of a
  sub-round has a bound that holds for every graph and every seed.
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
7. **The state of a level is counted from what bounds each step,** and the schedule keeps to the same
   functions: arrays of a value for each node, what the nodes of the largest sub-round take, and
   what the blocks take. Refinement holds 40 bytes a node, and 40 more only for the nodes of one
   sub-round: where each of them goes is one value a node, and what the joins of a block bring to a
   community is one sum, because all of them are made or none is. A row too wide for a table asks
   for 8 bytes a node.

**A change of the schedule changes every deterministic result.** It is made on purpose: the
recorded hashes change in the same commit, this record states the new rule, and the results kept
in graph files take a new version, so that an older one is not served.

## Why

All figures are for 16 threads and exploratory unless a line says otherwise.

**The order** ([FINDINGS](../FINDINGS.md#the-order-of-the-visits)). In the fast mode the drawn order
is a reason for quality. Visits in the order of the ids cost 2.0 to 2.1 points of modularity against
blocks of 64 in random order (com-livejournal and orkut, one iteration, idle host), while Louvain
and Leiden in the same order differ by 0.4 at most. The random order took 1.38 to 1.63 times as long.
With the present default, on 20 graphs, the draw wins by more than the spread between seeds on four: by
0.023 on soc-epinions1, 0.011 on com-orkut, 0.003 on com-livejournal and 0.00001 on web-google.

**In the deterministic mode the draw is no reason for quality.** On the same 20 graphs neither order
is better by more than the spread on any: the largest gaps are 0.0032 on w-karate and 0.0021 on
com-youtube, both for the ids. The draw is kept so that both modes have one rule. The reads speak
for the ids: 1.54 times less on level 0 of com-friendster through a memory map and 1.17 times less
in windows, with a hard limit of 8 GB, and 1.1 to 1.6 times less for a sweep in windows of 64 KiB.
But a whole run reads 1.2 % less at the most today, because about 97 % of its reads are for the
first quotient graphs. So the choice is made again when these are built in one pass (#60).

**Blocks and swap prevention.** A 4 KiB page of Friendster holds the lists of about 26 nodes, so a
draw for each node reads each page again in many sub-rounds. With blocks, local moving reads the
file 1.04 times in a sweep, in place of 2.09. Swap prevention is what makes blocks possible:
without it, the modularity of roadNet-CA falls from 0.99 to about 0.70. `E` must follow the size
of the level: with a fixed 2^12 a coarse level of 38 nodes was one block, and the modularity of
orkut fell to 0.003.

**The default** ([FINDINGS](../FINDINGS.md#the-default-of-the-communities)). One iteration, the
default before, was below the best reference by more than the spread on 17 of 23 graphs. Of 101
sets of options, the present one passes on seeds 31 to 51 on every family but one: the planted
graphs, where it is 0.00004 below on lfr-0.2 and 0.00012 on lfr-0.4. A gap under 0.0002 of
modularity on one family is one that no person can see, so it is still the default. On seeds 101 to
121, with the repair of the joint moves and on the 18 small and middle graphs, it fails on lfr-0.2
alone, by 0.00002. Without the repair it would have failed on two families there, by 0.0073 on
lfr-0.2. It costs 2.1 to 2.8 times the instructions of one iteration before.

**The other two qualities** ([FINDINGS](../FINDINGS.md#the-three-qualities)), on 23 graphs beside the
default. `low` takes 0.44 times the instructions, and is below the best reference by more than the
spread on 17 of them, by up to 0.030. `high` takes 2.9 times, is below on none, and gains at most
0.0032 on the default.

*What the default was compared with:*

- *Two iterations with prolongation* cost less, 2.0 to 2.4 times, but the last communities then
  move on the finer levels, and the levels of the result are no longer those of the run. They fail
  on the same two graphs, on web-google and on europe-osm.
- *The random choice of the original refinement* is above the best gain on no graph of 19 where the
  seeds show a difference, and takes 0.97 to 1.42 times the instructions.
- *The best gain without the test of good connection* takes 0.93 to 0.98 times the instructions.
  It fails on two families, and the rule forgives a small gap on one: on web-google it is 0.00005
  below the present refinement, and on the planted graphs it is no better.
- *A stop at a fifth* takes 0.99 times the instructions, and on seeds 11 to 17 it fails on the
  planted graphs alone, as a tenth does. So the letter of the rule would let it in. It was left
  out for another reason: on 15 graphs it was better on two, the same on five
  and worse on eight, on w-karate by 0.0018. One instruction in a hundred is not worth that.
- *A limit of ten levels* cut europe-osm while communities still merged: 12,876 of them in place of
  3,017, and modularity 0.99850 in place of 0.99894, at the same cost.
- *A share of the first sweep* in place of a fixed gain moves the quality little between a
  twentieth and a fifth. It is taken because it has no unit: a fixed gain means another thing on
  each graph and for the other objective.

**Joint moves** ([FINDINGS](../FINDINGS.md#moves-that-lose-together)). All the nodes of a sub-round
decide on the same state, so many can join one community at once, each with a gain that is true
only alone. The harm was there before the present default, and three iterations with the new stop
made it worse at a resolution of 50 and 100. Four rules repair it, and each is needed:

- *Joint gain.* A star of 100 nodes, with the Constant Potts Model at 0.1: 18 of 21 runs
  ended below single nodes, which are worth 0, with a mean of −8.3. The best that there is, 4.5,
  is now the result of all 21. Without this rule every run loses and takes back the communities that
  it began with: the mean is 0.9 and the lowest is 0.
- *A community of its own.* The same star gives 1.0 without it, in place of 4.5: a node that joined
  what grew too large had nowhere to go. At a resolution of 1 it is worth 0.0001 on ego-facebook and
  0.00003 on web-google.
- *No level below its start.* The other two look at one sub-round, and a sweep can still lose: a node
  joins a community that the node which drew it leaves. Ten hubs with the same 1,000 leaves, at a
  resolution of 1.2: without this rule 48 of 60 runs end below single nodes, the worst at −0.102
  where these have −0.030.
- *No cut for nothing.* Three hubs with the same 3,000 leaves: each cut in equal parts has a
  modularity of 0, as the whole graph has, so the seed alone decides. Of 100 seeds the whole graph
  came out with 94 before the present default, with 58 before the repair, with 12 after the first
  three rules, and with all 100 now. Each connected part is judged alone: with the graph judged as
  a whole, one separate edge beside these hubs was enough for 6 of 50 seeds to cut them.
  Of 1,256 recorded results this changed four, all of the Constant Potts Model on graphs of
  several parts: three are worth more, and one 0.01 % less, as its later iterations began from
  other communities.

The third and the fourth are for what is left, and ordinary graphs do not need them. At a resolution
of 1, on 14 small graphs with 21 seeds and on four middle ones with 7, neither changes a run.

The four take 0.99 to 1.03 times the instructions, and no more memory: the moves are sorted
where they are, and the communities that a level began with are held as it is.

**A resolution of 1 needed the repair too.** With seed 103 the default as it was chosen gave lfr-0.2
a modularity of 0.624, where every other seed gives 0.778. No run of the last check had shown it.

**Refinement in blocks.** It reads the file 1.1 to 1.7 times on six graphs, in place of 15 to 54
with a draw for each node. (These are without the pass for the cuts, which reads it once more:
"Consequences".) The quality is in or above the spread between seeds of that draw in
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

**The memory.** These figures are of one iteration, with a level state of 49 bytes a node, 3 less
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
- *A joint gain that counts the edges between the nodes that join.* It costs nothing and gives
  nothing that a person can see: on 108 pairs of a graph and a resolution up to 100, the most is 0.0002
  ([FINDINGS](../FINDINGS.md#moves-that-lose-together)).
- *Tables that grow with the keys they find.* A worker still holds the widest row, and that row
  is one task: slower on nine graphs of nine.
- *One large table that workers wait for.* Wide rows are 27 % of the first quotient graph of orkut
  and 64 % of the second of Friendster, and it builds them on one thread.

## Consequences

- Out of core, a sweep of local moving and the refinement read the file about once each. What
  reads it most is the build of the first quotient graph: it takes the lists of the members of each
  community, and nearly every list costs a page of its own. It reads 24 to 541 times the file,
  where all of level 0 reads 7 to 35 times. #60 builds it in one pass, in the order of the nodes.
- **The default reads about three times as much as before** when its budget is below the memory of
  the graph: 480 times the file on web-google in place of 161, and 630 in place of 213 on
  com-youtube, for it has three iterations. The refinement also reads every list once more in each
  iteration, for the weights that a good connection asks for: 2.11 times the file in place of 1.11,
  and 2.49 in place of 1.48 (windows of 64 KiB, 4 threads).
- **The state of a level takes about 52 bytes for each node** of a graph of millions of nodes: 48 for
  the refinement and for the build of the quotient graph, and 4 for the communities of the iteration
  before. On a graph of fewer than 262,144 nodes one sub-round can have them all, and it is up to
  92 with a few kilobytes for the blocks. The run reserves all of it at its start
  ([FINDINGS](../FINDINGS.md#the-state-of-a-level)).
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

- In the deterministic mode, the order of the ids is better than the drawn one by more than the
  spread between seeds on a family, or reads clearly less from the disk.
- The default falls below the best reference tool by more than the spread, and by 0.0002 or more, on
  a family.
- The reads of refinement do not follow the model on com-friendster (#1134).
- A graph where the wide rows take more time than all the others.
