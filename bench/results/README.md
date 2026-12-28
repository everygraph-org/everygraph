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
