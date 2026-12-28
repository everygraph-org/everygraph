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

**A `.jsonl` of `no-oom`** has one run of the command line in each row, under a hard limit
with no swap and with no page of the file in memory: the plan of `explain` under that limit,
the warnings of the run, the bytes that it read from the disk and the peak of its group. A
`status` of 137 is a run that was stopped after `seconds`.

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
