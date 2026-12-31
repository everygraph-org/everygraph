# Benchmark results

The rows of the runs that a statement of today rests on. The protocol and the form of a row
are in [bench/README.md](../README.md); the rules for a number are in
[CONTRIBUTING.md](../../CONTRIBUTING.md#numbers).

| Directory | What it holds |
|---|---|
| `<spec>/` | Official runs of one spec: an idle machine, the harness, one file per run |
| `<spec>/exploratory/`, `matrix/`, `no-oom/` | Runs beside other work, kept because a document or an issue cites their peaks, hashes or refusals. Their times are not results |
| `quality/exploratory/` | What `oracle-ref quality run` writes: the communities beside the reference tools ([oracle/README.md](../../oracle/README.md#the-quality-of-the-communities)). It has no spec |
| `refinement-ooc/exploratory/` | How Leiden refines, where its iterations end and what it reads from the file, for ADR 0015. It has no spec: `examples/leiden_bench.rs` of `everygraph-community` made the rows |
| `leiden-default/exploratory/` | The last check of the default of the communities, for ADR 0015: four variants beside the reference tools. It has no spec: `examples/leiden_bench.rs` of `everygraph-community` made the rows |
| `small-graphs/exploratory/` | The layout of the map before and after the rules for small graphs, on 18 small graphs beside two force layouts, on five large ones, and the constants of the rules, for ADR 0017. It has no spec |
| `close/` | The baseline of the last closed milestone, which `tools/baseline.sh` writes ([docs/close.md](../../docs/close.md)) |

**The programs of `refinement-ooc`** are builds of `leiden_bench` (`cargo build --release --locked
-p everygraph-community --features arms --example leiden_bench`) from commits of the pull request
[#1150](https://github.com/everygraph-org/everygraph/pull/1150). The files of `20261228-` have the
results of these:

| Sub-round of refinement | An iteration ends when | Commit | Rows |
|---|---|---|---|
| for each node | no node moves | `dc639483b` | "before" of `quality` and `ending-counter`; `reads-before` |
| for each node | refinement joins nothing | `dc639483b` with the change below | "before" of `ending-order` and `ending-order-paths` |
| for each block | no node moves | `7d8807ba9` | "after" of `quality` and `ending-counter`; "before" of `ending-rule`, `ending-seeds-1-7` and `ending-forest`; "today" of `ending-instructions`; `reads-after` |
| for each block | refinement joins nothing | `81a318f52` | "after" of the other `ending-` files; "trial" of `ending-instructions` |

The change, in `crates/everygraph-community/src/leiden.rs`:

```diff
-    let first_of_later = ctx.iteration > 0 && ctx.level == 0;
-        || (stats.moves == 0 && !first_of_later)
+        || stats.communities == n
```

**The files of `leiden-default`** are of `leiden_bench` too, from commit `41021733c` with the
feature `arms`, on graphs as raw lists in memory. `lab/455-default/` of that commit has the scripts that ran
them and made the tables, and the rows of the trials before.
Those of the repair (`20261230-repair-`, `-fast`, `-reads`) are of `leiden_bench` from the commit that
made it, `5315570d0`, and `lab/455-repair/` of `17cabbd8e` has their scripts, with the patch that
switches a rule off.
Those of the three qualities and of the order (`20261230-qualities-`, `-order-`) are of `leiden_bench` from
`8ea78a416`, and `lab/455-quality/` of that commit has their scripts, with the patch that visits the blocks
in the order of the ids.

| File | What it holds |
|---|---|
| `20261230-check-` | The last check: `small` on 1 thread, `mid` on 4, `large` on 14 and its last seeds on 8 (each row says it). Variant `0` is what was the default, `1` the same with no limit on the levels, `c3` the default as it was chosen, `c2p.5` two iterations with prolongation |
| `20261230-networkit` | NetworKit's Leiden on com-orkut and europe-osm, seeds 1 to 7. The other references are in `quality/exploratory/` |
| `20261230-one`, `20261230-forest` | Three iterations and one, before the repair of the joint moves; `forest` has `0` and `c3` beside them |
| `20261230-repair-check` | The rule of the choice asked again on seeds 101 to 121: `6` is the default without the repair, `7` with it. The small graphs ran on 1 thread, the middle ones on 3 |
| `20261230-repair-rules` | What each of the four rules is for: `old` is the default before #455, `chosen` is `6`, `all` is `7`, and `-A` to `-D` leave out one: a community of its own, the joint gain, no level below its start, no cut for nothing. `of` has the objective and the resolution; `C` and `D` count how often the last two acted. The 60 seeds of the ten hubs in ADR 0015 are in `csweep.log` beside the scripts |
| `20261230-repair-resolutions` | Four resolutions on 18 graphs, seeds 61 to 67, on 6 to 8 threads: `before` is `6`, `now` has the first three rules, `final` is `7`, for 422 of them |
| `20261230-repair-seeds` | More seeds: 1000 to 1999 of karate by `7`, and 200 to 5,000 pairs on five graphs whose noise is large, `before` by `6` and `normal` with the first three rules |
| `20261230-fast` | `7` and its fast mode on europe-osm, 8 threads |
| `20261230-reads` | What each step reads from the file, `old` and `7`: windows of 64 KiB, 4 threads |
| `20261230-qualities-` | `low`, `normal` and `high` (`quality_asked`; `quality` is the value of the objective): `small` on 1 thread, `mid` and `large` on 8. `resolutions` has the 504 runs of `20261230-repair-resolutions` made again, on 4 threads |
| `20261230-order-` | The blocks in the drawn order, `b`, and in that of the ids, `i`, with `bf` and `if` in the fast mode: `small` on 1 thread, `mid` on 4. `reads` has what each order (`0` drawn, `1` ids) reads from the file: `step_bytes`, what each step asked for through windows, and `read_bytes`, from the disk while Leiden ran, for com-friendster |

**A `.jsonl` of `no-oom`** has one run of the command line in each row, under a hard limit
with no swap and with no page of the file in memory: the plan of `explain` under that limit,
the warnings of the run, the bytes that it read from the disk and the peak of its group. A
`status` of 137 is a run that was stopped after `seconds`.

**The rows of `small-graphs`** come from `examples/map_bench.rs` of `everygraph-map`: `encode` and
`tree`, then `layout --places` (large graphs) or `--store` (small ones). "Before" is commit
`3ed4a5515`, and the other is the pull request of #1047. A run needs `measures` before `layout` now.

- *Measures.* Two links cross when they have no common node and their straight lines do. The stress
  is the mean over the pairs of `(s·x − d)² / d²`, with `d` the distance in hops, `x` that on the
  map and `s` the best scale. NP₁ is the mean over the nodes of `|A ∩ B| / |A ∪ B|`, with `A` the
  neighbours of a node and `B` as many nearest nodes. On the large graphs they are over samples:
  20,000 nodes for NP₁, 60 sources with 2,000 nodes each for the stress and Spearman's ρ, 10,000
  regions of a depth for the neighbours kept among regions (`np10`: value, standard error, number
  of regions). `gt10` is the share of the 10 nearest nodes in the same known community.
  `measures_of` is the commit whose places they are of: `897b9126c` had a finer unit for the sums
  of directions, and its places on the graphs that were measured twice differ in NP₁ by less than
  a fifth of the standard error.
- *The small graphs* are made by NetworkX 3.7, with seed 1 where there is one, but for
  ego-Facebook. The force layouts run at their defaults: the median of 3 starts, of 1 for
  ego-Facebook.
- *The constants* are means over 6 orders of the nodes of each graph. `PULL` is the pull, `PS` its
  sweeps, `ROOM` the area over that of the discs, `DR` the rounds of drawing together, `TWINS` the
  least number of twins, `AP` the gap between children without a path, `LAST` the turn at the end.

**The name of a file** is `<timestamp>-<revision>.jsonl`: the start of the run in UTC and
the first 12 digits of the commit it measured. A file of the matrix has the subset and the
system in place of the revision, which its rows hold. `.xz` files are read with `xz -dc`.

`id-dictionary`, `io` and `semi-external` have no spec in the tree: their rows hold the
command, and the spec is in git at the commit in the name of the file. The results of
experiments whose question is settled are not here: `git show 3ee50142d:bench/results/PATH`
prints them.

A document that quotes a number cites its file beside it. When a newer run replaces the
number, the old file leaves with it.

```sh
everygraph-bench report bench/results/<spec>/<timestamp>-<revision>.jsonl
```

prints each case with its statistics.
