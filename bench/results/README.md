# Benchmark results

This directory holds the rows of benchmark runs. The protocol, the harness and the specs
are in [bench/README.md](../README.md); the rules for a measurement are in
[docs/WORKER.md](../../docs/WORKER.md) § 1 and § 2.

## What the directories hold

- `<spec>/`: one directory per benchmark spec, of `bench/specs/` or retired
  (`bench/README.md`, "Retired specs"). It holds the **official** runs of that spec: an
  idle machine, the benchmark harness, one result file per run.
- `<spec>/exploratory/`: rows that a pull request, an issue or an ADR cites as evidence.
  They come from a shared or loaded machine and are not official numbers.
- `quality/exploratory/`: what `oracle-ref quality run` writes, the quality of the
  communities beside the reference tools. It has no spec: its rows and the command that
  prints them are in [oracle/README.md](../../oracle/README.md), "The quality of the
  communities".

## How a result file is named

`<spec>/<timestamp>-<revision>.jsonl`: the UTC start of the run and the first 12 hex
digits of the commit it measured. Each line is one row: the command, the machine, the
load, the memory limit and the peak, the conditions of the case and its times. A file
`<timestamp>-<revision>.program.jsonl` beside it holds what the program under test logged
during that run.

## Where the numbers are quoted

This page quotes no number. A document that quotes a measurement cites the result file
beside the number: [docs/DESIGN.md](../../docs/DESIGN.md) for the numbers behind a
decision, [docs/FINDINGS.md](../../docs/FINDINGS.md) for what the lab and the product
measured, the ADRs under [docs/adr/](../../docs/adr/README.md) for their evidence. A
number with no file is not a result of this project.

## Reading a file

```sh
everygraph-bench report bench/results/<spec>/<timestamp>-<revision>.jsonl
```

prints each case with its statistics (`bench/README.md` has the other commands).
