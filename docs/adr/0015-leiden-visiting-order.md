# ADR 0015 — Leiden with block-permuted visiting order and a connectivity guarantee

- **Status:** accepted, partly validated
- **Decision:** D15 in [DESIGN.md](../DESIGN.md#4-decisions)
- **Date:** 2026-11-25
- **Amended:** 2026-12-01, by #454 (leiden schedule): the schedule of the
  deterministic mode, chosen from r3 E1 ("Amendment" below); 2026-12-01, by #532
  (#532): refinement in blocks, option B ("Second amendment"
  below), measured in the product on 2026-12-28 by #1134; 2026-12-27, by #316: the memory of a run ("Third amendment" below);
  2026-12-28, by #1134, for a bug of #455: where an iteration ends ("Fourth amendment" below).

## Context

Community detection is the heart of the map. Fast parallel implementations (GVE, PLM)
visit vertices in id order; Louvain can return disconnected communities; one Leiden
iteration is fast but below the best references.

## Decision

Leiden, visiting vertices in a block-permuted order (blocks of 64 ids), with an explicit
step that splits disconnected communities. One iteration is the fast default; three is
"quality".

## Evidence

All idle, 16 threads, async mode unless noted (FINDINGS § B2 and "Idle-machine re-runs";
`lab/b2-leiden/results/summary.txt`, `lab/b2-leiden/results/quality/`,
`lab/b2-leiden/results/scaling/`, `lab/b2-leiden/results/refs/`,
`9f0476a5d069:lab/a-baselines/results/baselines.jsonl`):
- **Order vs algorithm**: id order costs lj 1.95 and orkut 2.14 modularity points against
  block-permuted order at one iteration (0.7302 vs 0.7497; 0.6475 vs 0.6689), and 3.45 and
  4.47 points against three iterations. Louvain vs Leiden at the same order differ by at
  most 0.37 points (lj 0.7483 vs 0.7497; orkut 0.6726 vs 0.6689). Order matters more, as
  DESIGN says. Like for like on the idle machine it is 2.0–2.1 points at one iteration;
  shared-machine runs on 6 dev cores gave lj 4.2 and orkut 2.6 points.
- **Price of the order**: block-permuted takes 1.38× (lj 0.76 vs 0.55 s) and 1.63×
  (orkut 1.43 vs 0.88 s) the id-order time. FINDINGS' "1.5–2×" is from shared runs; the idle figure was added on 2026-11-25.
- **Iterations**: three iterations reach lj 0.7647 and orkut 0.6922. Best references:
  lj 0.7704 (NetworKit ParallelLeiden at its defaults, 3 iterations with randomized
  order, `refs/lj_nk_leiden_rand.json`) and
  0.7695 (igraph Leiden, 2 iterations, `baselines.jsonl`); orkut 0.6924 (igraph) and 0.6911
  (NetworKit randomized). Three iterations are 0.62–0.74% below on lj and between 0.03%
  below and 0.16% above on orkut. One iteration is 2.7% (lj) and 3.2–3.4% (orkut) below;
  FINDINGS' "0.7–2.7%" is from shared runs; the idle figure was added on 2026-11-25.
- **Connectivity**: Leiden left 0 disconnected communities in every run; Louvain left 85
  (lj) and 18 (orkut). The split-last step fired: +27 communities on lj, +476 on
  Friendster (FINDINGS § B2; shared).
- **Narrowness**: two undirected, unweighted social graphs. No web, road, bipartite,
  weighted or directed graph (DESIGN § 5, item 8).
- *Added 2026-11-25 (#16, FINDINGS § M1-02):* a seeded relabelling of ids at ingest with
  storage-order visits (L1) was measured promising on Friendster (async, 1 iteration, 16
  threads, idle: Q 0.611 against 0.605, and level-0 local moving at its in-RAM cost under
  8 and 4 GiB; `bench/results/ooc-leiden/20261125T160906Z-e501e2cf5727.jsonl`). #146
  (#146) rejected it: a random relabelling
  costs 5–31% of storage and slows every kernel, and Leiden's quality does not need it.
  The decision is unchanged.

## Consequences

- Production Leiden (#57) is built with these choices. #259 confirms or changes the
  default of one iteration with quality and time at 1, 2, 3 iterations and at
  convergence on six graph families (`design/DECISIONS.md`, 2026-11-25).
- The connectivity step is part of every mode, deterministic and fast.

## What would change our mind

- On the graph families of the validation matrix (#455), block-permuted order does not beat id order in modularity by
  more than the spread from seed to seed, or its time costs more than its quality gains
  against the best references (#61).
- Three iterations fall below the best reference on a family by more than the spread
  from seed to seed (#61 records the comparison). The schedule chosen by r3 E1
  (#454) may amend this ADR: done, "Amendment" below.

## Amendment (2026-12-01, #454): the schedule of the deterministic mode

**Context.** The deterministic mode visits a sweep in sub-rounds; in a sub-round every
node decides against the state at its start. Until this amendment local moving drew a
sub-round for each group of 16 consecutive nodes at level 0 and for each node above it,
and refinement drew one for each node. Out of core a 4 KiB frame holds the lists of about
26 nodes on Friendster, so a pass read each frame in many sub-rounds: 305–331 GB at
8 GiB for level 0 (ADR 0029), about 70% of it in refinement (r3 T1). r3 E1
(`docs/research/review-2026-12/r3-communities/experiments/e1.md`) measured draws per
block of entries (option A) and swap prevention (Krause et al. 2025, § 6).

**The rule of the issue, applied.**

1. *Option B* (block-sequential with a per-block overlay) was not built in E1, so it has
   no measurement and is not adopted.
2. *Option A in both phases* fails: on roadNet-CA refinement cancels almost every join
   when neighbours share a sub-round (Q 0.40 against 0.99), and lj falls below today's
   seed spread (E1 § 3). *Option A in local moving with swap prevention* is in or above
   today's spread on all five E1 graphs, at 0.95–1.08× of today's time (E1 § 4): it is
   adopted for local moving (in the form below, measured again in this issue). For
   refinement, option D was not measured (r3 E4, owned by
   #474), so refinement keeps its draw per node.
3. *Swap prevention* lowers the sweeps: it removes the 20-sweep cap on four of five E1
   graphs (E1 § 3), and blocks need it (without it, blocks in local moving give Q
   0.69–0.72 on roadNet-CA, E1 § 4). It stays. E1's form cancels every move to the
   larger of two labels that also see moves the other way; in this issue's runs it cost
   modularity on graph500-22 and orkut. The form adopted keeps, per pair of communities,
   the direction whose moves gain more in total: over 5 seeds, graph500-22 0.06961
   against 0.06787 with E1's form, orkut 0.67124 against 0.66473, roadNet-CA, lj and
   web-google within 0.0003 (FINDINGS § F3-02).
4. *E is not a constant.* With E forced to 2^12 at every level, orkut seed 1 collapsed to
   Q 0.003: a coarse level of 38 nodes fell into one block, so every node decided at once.
   On roadNet-CA the level-0 sweeps grow with E (7, 9 and 12 for 2^10, 2^12 and 2^14).
   Elsewhere Q is flat over 2^10–2^14 (FINDINGS § F3-02). So E comes from counts: a
   block holds at most 1/32 of an average sub-round's entries, and at most 2^14 entries, the largest
   size measured. With `R` sub-rounds and `M` entries of positive weight on a level,
   `E = 2^min(14, floor(log2(M / 32R)))`, at least 1. The 32 is a choice, not a
   measurement; #259 (performance pass) measures 8, 32 and 128. Large levels read runs of 2^14
   entries (64 KiB raw); small levels decide almost node by node.

**Decision.** In the deterministic mode, local moving draws a sub-round for each block:
a run of consecutive nodes cut at the multiples of `E` of the prefix sums of their entries
of positive weight, at every level, the prolongation's included. A node starts a new
block only at such a multiple, so a hub of more than `E` entries shares its block with
the nodes before it and the blocks after it hold no node start. A sub-round's decisions
are committed with swap prevention. Refinement draws a sub-round for each node. The count
of sub-rounds is unchanged (`clamp(next_pow2(m / 65,536), 4, 1,024)`). The schedule is a
function of the graph, the seed, the level, the iteration and the stage only, never of the budget, the thread
count or the source, so D14 holds unnarrowed (ADR 0014's ladder is not used). Every
deterministic hash changed once with this amendment; for example lj, seed 1, one
iteration: `fce0a7fa87aa9316` before, `14732a6849aafc89` after.

**Evidence** (exploratory; FINDINGS § F3-02 holds the table of Q, time and sweep caps
per graph against the previous rule and the fast mode, with its result files
`bench/results/leiden-schedule/exploratory/20261201-*.jsonl`; 16 threads, 7 seeds,
twitter-sym 3 seeds and one iteration only).

- The E1 criterion holds on the five E1 graphs at one iteration (in, or above on
  roadNet-CA and twitter-sym), on europe-osm at one and three iterations, and on
  graph500-22 at three iterations.
- **Read literally, the issue's rule fails on one E1 cell:** orkut at three iterations,
  7 seeds, the median of after (0.68790) is below before's range (0.68852–0.69739). The
  decision overrides it: over seeds 1–14 the median is inside the range (mean 0.0022
  lower), the miss is smaller than orkut's seed spread, and every other E1 cell is in
  or above. The cause is not measured; #259 runs orkut and
  twitter-sym at three iterations with 14 seeds, swap prevention on and off.
  twitter-sym has 3 seeds and no 3-iteration run.
- graph500-22 at one iteration is about 1% below on every seed: swap prevention cancels
  useful moves on a graph with little community structure. Its cost and an alternative
  (the afterburner) go to #259.
- One hash per graph at 1, 4 and 16 threads (seed 1); on four graphs also over the
  streamed, mapped, compressed and cached sources and under a budget near the peak
  (FINDINGS § F3-02).
- E1's phase profile judges ADR 0014's trigger: not fired (ADR 0014, "What would change
  our mind").

**Consequences.**

- Out of core (Friendster, level 0, 16 threads, block cache of 2.5 GiB, K = 64, under
  `MemoryMax=8G`; the store's data part is 10.3 GB): level 0 read 288.0 and 287.5 GB
  against 330.7 GB before (two runs each). Local moving alone (refinement off) read
  63.2 GB against 106.5 GB: less the 20.3 GB that whole scans read, 1.04 stores per
  sweep against 2.09 (4 sweeps), where the model of r3 § 1.1 gives 1.07. Refinement still reads about
  21.8 stores per pass (224.8 GB). The hash at 8 GiB through the cache equals the hash at
  16 GiB through a memory map, which read the store once (`d6e3ae5f3626bed9`). Times,
  loaded machine (load 35–48): 0.77–0.81× of before, paired by round. Option B or D
  for refinement (r3 E4, #474), or option E, is what
  #60 (out-of-core Leiden) still needs.
- The deterministic schedule has no other form in the code: the group-of-16 rule and
  the per-node draws of local moving are gone.
- A node woken by a move that swap prevention then cancels stays woken. This is
  intended (the cancelled node stays active too); its cost in sweeps and bytes is
  measured in #259.

## Second amendment (2026-12-01, #532): refinement drawn per block (option B)

**Context.** After the first amendment local moving reads the store about once per sweep
out of core, but refinement still draws a sub-round per node and reads about 21.8 stores
per pass on Friendster at 8 GiB (224–225 GB of 288 GB). Option A (blocks in refinement,
all nodes of a sub-round deciding at once) breaks refinement on roadNet-CA (r3 E1). Two
other options were built as lab arms on the product's schedule
(`9f0476a5d069:lab/f3-05-refinement-ooc/`, `arms.patch`):

- *Option B*: refinement draws a sub-round per block of local moving (the same blocks of
  at most `E` entries). In a sub-round each block runs on one worker, visits its nodes in
  id order and applies each join at once to a block-local overlay (its nodes' refined
  communities and the mass it added to each). Other blocks see the state frozen at the
  sub-round's start. At the end all joins are committed, except a join into a node that
  itself joined another community in the same sub-round (today's rule, now across blocks
  only).
- *Option D* (pLeidenR, `gilbert-2026-pleiden` § V-B): one scan picks for each node one
  neighbour of positive gain in its community, a seeded rank orients the picks into a
  forest, pointer jumping finds the roots, a second scan sums the weights, and each tree
  keeps its longest prefix of positive gains. Two scans, no sub-rounds. `dbest` picks the
  neighbour of the largest gain instead of a drawn one.

**Measurement** (exploratory, shared machine; FINDINGS § F3-05, result files
`bench/results/refinement-ooc/exploratory/20261201-*.jsonl`; 16 threads, greedy
refinement, deterministic mode).

- *Bytes.* Level 0 through the block cache with about a quarter of the store as cache,
  stores read by refinement per pass: today 21.2–60.0, B 1.01–1.22, D 1.77–1.96, on
  web-google, roadNet-CA, lj, orkut, twitter-sym and Friendster. Friendster at 8 GiB
  (2.5 GiB of frames, two rounds): level 0 reads 296 GB today, 83.7 GB with B, 92.9–94.0 GB
  with D and 63.2 GB with refinement off; the peak RSS is 6.8–6.9 GiB in every arm; B takes
  0.37–0.41× of today's time, paired by round.
- *Quality* (7 seeds, one and three iterations, Q median against today's seed range). B
  is in or above today's range on all 8 cells of web-google, roadNet-CA, lj and orkut, at
  0.89–1.04× of today's time in RAM. On twitter-sym (one iteration, 7 seeds) B's median 0.47789 is inside
  today's range 0.47675–0.48036 (today's median 0.47802). Paired by seed, B is lower on 5
  of 7 seeds (mean −0.085%, worst −0.47%). Seeds 4–7 were added after seeds 1–3 put B's
  median below the range (0.47667 against 0.47675–0.47829): optional stopping, so this
  cell is weaker evidence than the others. D is below
  today's range on 6 of the 8 cells, `dbest` on 2. D makes the level-1 quotient up to
  2.6× larger than today (orkut; 1.5× on twitter-sym), and on twitter-sym every D and `dbest`
  run ended with SIGKILL under a 32 GiB limit (the machine was loaded; which killer, the
  scope's limit or the system's, was not recorded).
- *Same bits.* One hash per graph and arm at 1, 4 and 16 threads (seed 1; today and B on five graphs,
  D and `dbest` on four, none on twitter-sym);
  full runs through the block cache give the raw source's hash on web-google,
  roadNet-CA, lj and orkut (seed 1, every level, 16 threads, and 4 threads for B).

**Decision.** In the deterministic mode refinement draws a sub-round for each block of
local moving's schedule and runs it block-sequentially as option B above, in RAM and out
of core: one schedule, so the result does not depend on the budget, the thread count or
the source, and D14 holds unnarrowed. Every deterministic hash changed once, when the
product took it. Option D is rejected: lower quality on most
cells, two scans per pass instead of one, and a larger quotient. Option E (a seeded
relabelled working copy) stays the escape hatch of #60 if bytes out of
core do not follow the model.

*As built.* It is the rule of every refinement: greedy or randomized, with or without
direction. A sub-round is drawn for each block with a node that has an entry, by the
block's place among them, so a mask over a graph and its copy give the same bits. A block
keeps what its joins added in a sorted list, not in the shared sums. A node whose row is too
wide for a table (third amendment) decides after the joins of its sub-round are made, one
such node after another in id order. A join is undone only when a node of another block
moved the community away: a node that its own block joined is no longer alone, and stays.
The room of the blocks that run at once is that of the largest sub-round (16 bytes for each
of its nodes in the greedy form), so it does not grow with the threads.

*Measured in the product* (FINDINGS § F3-06, exploratory). With the ending of the fourth
amendment, over 18 cells, greedy, randomized and directed, the median Q is in or above the
seed range of the rule before. On six graphs refinement reads 1.1 to 1.7 stores, where it
read 15 to 54. com-friendster and twitter-2010 have not run yet (#1134).

*The rule that the product keeps.* Option B is the only rule of refinement, in RAM and out of
core. What reads the file most is then the build of the first quotient graph: it takes the lists
of each community's members, one member after the other, and nearly every list costs its own page.
In stores, on 16 threads, cold, with direct reads (FINDINGS § F3-06):

| Graph | Level 0, all of it | The first quotient graph | By its model |
|---|--:|--:|--:|
| com-orkut | 10.5 | 24.2 | 23.5 to 28.0 |
| rmat-20-a570 | 7.0 | 42.3 | 42.0 to 42.3 |
| com-livejournal | 10.5 | 76.2 | 76.3 to 77.8 |
| web-google | 8.0 | 154.3 | 154.3 |
| roadnet-ca | 34.5 | 202.1 | 201.9 |
| forest-20 | 10.1 | 541.4 | 541.4 |

So #60 starts from another build of that graph: one pass in the order of the nodes writes the
entries into ranges of communities, and each range is then sorted and added up. By the same model
it reads one store, and what leaves the memory is written once and read once.

*The version of a stored result.* The communities and the map tree of a graph file carry the
version of the rule in their key (`docs/spec/eg-communities.md` § 4), and this rule is a new one:
2 for the communities, 3 for the map tree. A result of the rule before is not served.

**Consequences.**

- Level 0 of deterministic Leiden reads about one store per sweep and per refinement pass
  out of core (Friendster: 83.7 GB against 296 GB today, of which 63.2 GB is local
  moving).
- The bytes refinement reads become one more sweep's worth; the remaining large share is
  local moving's sweeps and the whole scans, the target of the resident share
  (#60, r3 E3).
- In RAM, B's time is close to today's: medians per cell 0.89–1.04×, per seed 0.71–1.28×
  (paired by seed, loaded machine, exploratory).

## Third amendment (2026-12-27, #316): the memory of a run does not grow with its threads

**Context.** Each worker had a table of its own that grew to the widest row it met. The plan
could only declare a bound that no graph reaches: 3.5 GB of tables on 16 threads, two
quotient graphs each as large as the graph, and an upper bound for every other holder; in
all 3.3 to 13 times what a run held. Friendster was refused on a host where it fits. While a
table grew, its worker held the old and the new slots and the ledger counted one of the two.
And a row was one task, at its community's smallest node: on com-orkut at 16 threads the
busiest thread read 7.5 times the mean of the first quotient graph's entries.

**Decision.** The visiting order and the results stay as they are. What changes is how a run
sums the weights of a row by community, how the quotient graph is built, and what the entry
declares.

1. *A small table for each worker, and the wide rows in a second phase* (TeraPart, Salwasser
   et al. 2024, § III-B, Algorithm 2). A worker's table has at most 2^16 slots, of which half
   hold keys, whatever the row asks (`SLOTS`; `T` = 2^15 keys below). A row that finds more
   keys is set aside; so is a row of more than 2^18 entries (`WHOLE`), untried, because one
   worker would hold it while the others wait. When the others are done, the rows set aside
   are built one after another by every thread, over one array of sums with a cell for each
   community (8 bytes), which is made at the first such row. A row is cut into pieces of 2^13
   entries (`PIECE`), a long list into several, and a worker sums a piece in its own table
   before it adds it to the array. Local moving, refinement and the quotient graph share this
   code; the rows are taken in id order, so the deterministic mode has one result.
2. *The quotient graph's tasks are cut by the work of the members:* 2^14 entries and members
   a task (`TASK`), at most 2^12 tasks. A row lists its targets in the order its members'
   lists first name them, as before: the array keeps the first place that named each key.
3. *One pass, or two.* The rows are counted before the arrays are made. The count keeps them,
   encoded, while the budget has room for them and for the arrays that they go to, and the
   arrays are decoded from them. At the first task whose rows have no room, it drops them
   and only counts from there on, and the rows are built again. Whatever else is refused
   beside the kept rows (a table beyond the first 16, the buffer of a reader, an array) gives
   them up too, and the step that was refused is made again without them. So the rows refuse
   no budget that holds two passes, on any number of threads. The quotient graph is the
   same array. For the first quotient graph the room is the bound of the plan, so it is
   built in one pass where the budget holds that bound. For the later ones it is what the
   checkpoint counted: two graphs as large as the first, of which one is being read.
4. *The weights of a quotient graph take 4 bytes* where those of the graph add up to less
   than 2^32: every graph without weights of fewer than about 2^32 entries.
5. *The entry counts what it holds.* Its strengths, its membership, its level state and its
   tables (never fewer than 16, so that 1 and 16 threads take the same) are exact, and
   reserved before the run works. The quotient graphs alone have a bound; the run counts the
   first at a checkpoint (ADR 0031, P-22), before a byte of it is reserved, and the second is
   at most the first. A later iteration may make a larger first one, so with more than one
   iteration the bound stays.
6. *Randomized refinement* (the `arms` feature; no interface has it) draws a community by the
   Gumbel method: the largest of `gain / θ` plus a draw for each candidate, found in one pass
   over the sums in any order. It held a list of the candidates before. The distribution is
   the same and the draws are others, so the results of this arm change once.

**Evidence** (exploratory, 2026-12-27). The memory, the hashes, the wide rows and the
instructions do not depend on the load of the host. The times and the share of the busiest
thread do; they are from paired runs on 8 cores of their own (com-youtube, com-livejournal,
com-orkut and rmat-20-a570 at 1 and 16 threads) or on a quiet host (the rest).

- *The hashes are the same* as before the change at 1, 4 and 16 threads on ego-facebook,
  com-youtube, web-google, cit-patents, roadnet-ca, com-livejournal, com-orkut and
  rmat-20-a570, at 16 on com-friendster, and on the graphs of the determinism grid
  (`recorded`, in the crate's tests).
- *What a run declares and holds*, MB: its plan at the start, its plan once the first
  quotient graph is counted, and the peak of the ledger; before is e82b23dbc.

  | Graph, threads | Before: plan → held | Plan at the start | At the count | Held |
  |---|---|---|---|---|
  | com-livejournal, 16 | 6,064 → 890 | 1,688 | 804 | 668 |
  | com-livejournal, 1 | 2,686 → 790 | 1,653 | 799 | 667 |
  | com-orkut, 16 | 9,882 → 1,350 | 4,269 | 1,210 | 1,001 |
  | com-orkut, 1 | 6,501 → 1,091 | 4,231 | 1,204 | 1,001 |
  | cit-patents, 16 | 5,562 → 679 | 1,761 | 988 | 564 |
  | cit-patents, 1 | not measured | 1,727 | 985 | 564 |
  | roadnet-ca, 16 | 2,321 → 176 | 401 | 217 | 158 |
  | roadnet-ca, 1 | not measured | 367 | 214 | 158 |
  | com-friendster, 16 | 157,900 → 33,900 | 66,700 | 30,254 | 17,249 |
  | com-friendster, 1 | 103,900 → not measured | 66,700 | 30,246 | 17,249 |

  com-friendster ran in a budget of 53.2 GB, the default of a host with 64 GB, under a hard
  limit of that size without swap, and gave the same communities on 1 and on 16 threads. Its
  figures are from before the pieces of 2^13 entries, which add 85 MB to its level state. On
  one, as the product runs it, it is admitted at its checkpoint and takes 985 s and 27.6 GB for
  the process. On 16 it takes 113 s and 27.7 GB, with a trial build that keeps its threads: the
  product falls to one thread in this budget, because the bound at the start is above it
  (#1021).

  By holder, declared → held at 16 threads (at one thread they are the same):

  | Holder | com-livejournal | com-orkut | cit-patents | roadnet-ca | com-friendster |
  |---|---|---|---|---|---|
  | Community tables | 21 → 21 | 21 → 21 | 21 → 21 | 21 → 21 | 21 → 21 |
  | Level state | 232 → 232 | 184 → 184 | 218 → 218 | 113 → 113 | 3,800 → 3,795 |
  | Strengths | 32 → 32 | 25 → 25 | 45 → 30 | 16 → 16 | 525 → 525 |
  | Quotient graphs, at the start | 1,302 | 3,897 | 974 | 183 | 60,900 |
  | Quotient graphs, at the count | 480 → 367 | 911 → 759 | 445 → 173 | 53 → 0 | 24,500 → 12,645 |

  The quotient graphs are the one holder that is planned at more than twice what it holds.
  At the start nothing but the graph's own size bounds them. At the count the second is taken
  as large as the first, though it has 0.27 to 0.52 of its entries; and what the level state
  of a smaller level leaves free holds a part of them, on roadnet-ca all. The strengths of
  cit-patents count 4 bytes a node for weights, which the run gives back when every pair
  weighs 1.
- *com-livejournal in 1 GB:* admitted at its checkpoint, and it comes to its end under a hard
  limit of 1 GB without swap, on one thread: a peak of 603 MB in the ledger, 739 MB for the
  process.
- *The share of the entries read by the rows that find more than `T` keys,* for each quotient
  graph, `T` = 2^15 as built (the bounds of #316 were for 2^16, where com-orkut has 24.5 % and
  none, and com-livejournal 4.4 and 3.6 % and none):

  | Graph | First | Second | Third |
  |---|---|---|---|
  | com-friendster | 31.1 % (530 rows) | 64.4 % (157) | 36.9 % (11) |
  | com-orkut | 26.8 % (18) | 1.7 % (1) | none |
  | com-livejournal | 5.0 % (3) | 6.5 % (5) | 17.4 % (3) |
  | rmat-20-a570 | 0.2 % (1) | 4.1 % (8) | none |
  | cit-patents, roadnet-ca, web-google, com-youtube, ego-facebook | none | none | none |

  The rows of more than 2^18 entries that find fewer keys, set aside untried, have besides up
  to 1.8, 22.1 and 19.9 % of the entries on com-orkut, 0.4 and 8.7 % on com-livejournal, 27.7 %
  of the third on rmat-20-a570, and 3.3 and 17.4 % of the second and third on com-friendster.

- *The entries of the busiest thread against the mean,* in the pass that builds each of the
  first three quotient graphs, before → after (medians of 7 runs):

  | Graph, threads | First | Second | Third |
  |---|---|---|---|
  | web-google, 16 | 5.52 → 1.17 | 3.42 → 1.13 | 5.87 → 1.42 |
  | com-orkut, 16 | 7.49 → 1.12 | 5.23 → 1.12 | 3.68 → 1.17 |
  | web-google, 32 | 7.24 → 1.30 | 6.84 → 1.52 | 11.73 → 1.43 |
  | com-orkut, 32 | 7.55 → 1.14 | 8.34 → 1.24 | 5.92 → 1.27 |

  The sizes of the tasks and pieces alone would give at most 1.08 at 16 threads on these six,
  if each went to the thread that is free first (FINDINGS § K). The rest is most likely
  threads that begin late, which was not measured: it is largest where the pass is shortest,
  and the third of web-google has 0.7 M entries, 43,000 for a thread. com-friendster had 1.07, 1.09
  and 1.22 with the sizes of before, at 16 threads (one run).
- *The time with these sizes* against tasks of 2^16 entries and pieces of 2^15 (16 threads on
  8 cores of their own, paired rounds): 0.91 on ldbc-graph500-22 and 0.94 on rmat-20-a570 in
  11 rounds, 0.94 and 0.97 in 21 new ones, where the second does not pass the rule of the last
  point below; within 2.5 % on com-orkut, com-youtube, web-google, com-livejournal,
  ego-facebook, roadnet-ca and sx-stackoverflow. They cost 3 and 1 MB on the first two, for
  the list of the pieces.
- *Time and work* against the tables of before (A) and against a table for each worker that
  starts small and grows with the keys it finds (B). The times are medians of paired ratios:
  11 pairs at 16 threads (com-orkut 7, com-friendster 2), 5 at one (com-orkut 3). They are from
  before the tasks were handed out one at a time, which takes the time of a whole run to
  between 0.98 and 1.00 (FINDINGS § K).

  | Graph | 16 threads: new / A | B / A | 1 thread: new / A | B / A | 1 thread, instructions: new / A | B / A |
  |---|---|---|---|---|---|---|
  | ego-facebook | 0.96 | 1.21 | 0.89 | 1.24 | 0.94 | 1.29 |
  | com-youtube | 0.93 | 1.16 | 0.91 | 1.15 | 0.99 | 1.23 |
  | web-google | 0.89 | 1.09 | 0.88 | 1.11 | 0.96 | 1.16 |
  | roadnet-ca | 0.99 | 1.02 | 0.91 | 1.05 | 0.96 | 1.08 |
  | cit-patents | 0.88 | 1.11 | 0.91 | 1.12 | 0.99 | 1.22 |
  | com-livejournal | 0.85 | 1.12 | 0.90 | 1.14 | 1.01 | 1.30 |
  | com-orkut | 0.71 | 1.07 | 0.92 | 1.25 | 1.04 | 1.46 |
  | rmat-20-a570 | 0.69 | 1.37 | 0.95 | 1.53 | 1.10 | 1.75 |
  | com-friendster | 0.61 | 1.21 | none | none | none | none |

  Two things cost instructions on one thread. A row that the count keeps is written twice,
  encoded and then into the arrays: on rmat-20-a570, a graph with hardly any communities
  (modularity 0.08), the first two quotient graphs keep 97 and 75 % of the graph's entries,
  and this takes 6.7 of 30.2 G instructions. A wide row is summed twice, in the worker's
  table and in the shared array: 6.8 of 150 G on com-orkut, 0.7 on rmat-20-a570. Whole runs of
  the command line on the stored graphs take between 0.94 and 1.05 of the instructions of
  before on nine graphs of the validation matrix: 0.99 on rmat-20-a570, and the most on
  ldbc-graph500-22 (1.05, modularity 0.07) and rmat-20-a450 (1.03, modularity 0.12).
- *One pass or two* (counts, 14 graphs at 16 threads in a budget of 14 GB): one pass builds the
  first quotient graph of each. Two passes build only the second of rmat-20-a570, rmat-20-a450
  and ldbc-graph500-22, which has 0.77, 0.98 and 0.70 of the entries of the first; no other has
  more than 0.54. There the count on rmat-20-a570 has encoded about 85 % of the rows when it meets
  the first task without room, about 1.8 of the 38.6 G instructions of the run. To keep the
  tasks that fit and build only the others again would spare them, with a third way to write
  a row; it was not built. Since the count holds the room of the arrays beside the rows, it
  has filled what the checkpoint left when it stops: the ledger's peak is 2,105 MB on
  ldbc-graph500-22 and 535 on rmat-20-a570, where a count that keeps every row first and then
  drops them has 1,925 and 492. The plan at the count says 2,158 and 552.
- *With no budget* the kept rows take memory too: on com-friendster, on raw lists at 16
  threads, the ledger's peak is 27.7 GB, against 32.5 to 33.9 of A and 25.3 of B. In the
  budget above it is 17.2 GB.

- *`T` is flat from 2^15 keys up* (16 threads on 8 cores of their own, paired rounds with a
  copy of the first arm). An arm counts when its median is off by more than 3 % and a sign
  test of its pairs has p ≤ 0.02, in 11 rounds and again in 21 new ones. Tables of 2^16 and
  2^17 keys against 2^15 on 19 graphs of the validation matrix: on 18 the medians are between
  0.95 and 1.05, and none counts; on ldbc-graph500-22 they are 0.94 and 0.93 in the new
  rounds, and count. That was with tasks of 2^16 entries and pieces of 2^15, where one thread
  held 1.8 times the mean of its second quotient graph. With the sizes above, 2^16 keys count
  on none of five graphs with wide rows: ldbc-graph500-22 0.96 (9 of 11 rounds, p 0.07),
  rmat-20-a570 1.00, com-orkut 0.99, com-livejournal 1.00, sx-stackoverflow 0.97 (9 of 11,
  p 0.07; its copy 0.98). Two of the five lean towards the larger table, below the rule. So
  the smaller one stays: 1.3 MB a thread, not 2.6. Smaller ones were run on a loaded host
  only: 2^14 and 2^13 keys took 1.43 and 1.94 of the time on ldbc-graph500-22, and 1.31 and
  2.16 on rmat-20-a700.

**Rejected.** *A table that grows with the keys it finds, with no second phase* (B above): it
is less code, but it is slower than A on every graph, a worker still holds the largest row it
meets, and that row is one task. *One large table that a worker waits for:* it builds the wide
rows one after another, and they are 27 % of the first quotient graph's entries on com-orkut
and 64 % of the second's on com-friendster. *The room of every table reserved before the first
row is kept:* it does not keep the promise of decision 3, because the buffer of a reader grows
with the longest list it meets, also on one thread. A count made again costs one more reading
of the lists, and only in a budget where something was refused.

**Consequences.**

- A run needs no more memory on 16 threads than on one but its read buffers and the partial
  values of its passes, which the engine counts. Beyond 16 each thread adds a table of
  1.3 MB.
- A graph of a few thousand nodes reserves the 16 tables too, up to 1.3 MB each at 2^15 nodes.
- A refusal at the checkpoint comes after local moving and refinement of the first level. The
  second quotient graph is planned as large as the first; its own count is #1021's.
- `T`, `WHOLE`, `PIECE` and `TASK` are counts that hold on every machine: the first is
  measured, the others are chosen by the share of the busiest thread, which is counted
  (FINDINGS § K).

**What would change our mind.** A graph where the rows set aside, built one after another,
take more of the time than the rows of the tables; or one whose rows set aside are so many
that the fork of each costs more than the work it splits.

## Fourth amendment (2026-12-28, #1134 for #455): where an iteration ends

**Context.** An iteration ended on a level where local moving made no move. But the nodes of a
level start in the community they were refined from, and such a community can hold several of
them. No single node has a better place, and still the community as a whole can have one. On
blocks in groups an iteration stopped at the blocks and never saw the groups.

**Decision.** An iteration ends on the first of these levels, in both modes and with every
refinement, objective and source:

- refinement merged nothing: the communities are as many as the nodes. The next level would be
  the same graph;
- refinement left more than 80 % of the nodes alone (99 % for the upper level of a map);
- it is the tenth level (the sixtieth for the upper level of a map).

That no node moved is not a reason to end. An iteration still ends: the nodes of a level are the
refined communities of the one below, fewer than its nodes. When the last level brings nothing
new, the hierarchy keeps no level for it, as before.

**Evidence** (FINDINGS § F3-07, exploratory). With the order of refinement held the same, the new
ending lowers the modularity of no run. On nested blocks every seed finds the groups, where some
stopped at the blocks. One iteration on the real graphs measured gives the same partition as
before. At three iterations com-orkut gains up to 0.001 and web-google 0.00001, for the same
instructions within 1 %; on LFR graphs three iterations take up to 1.15 times the instructions, because the
second and the third now go on past their second level.

**What would change our mind.** A graph where the levels after one without a move take much of
the time and bring nothing.

## Closed by

#455 (block-permuted against id order on the graph families beyond social networks), #259 (default number of iterations, measured on production Leiden).
