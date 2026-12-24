# Preview — two frictions of the command line

**Approved by the owner on 2026-12-09:** A of F1 and A of F2, the ★ forms
(`design/DECISIONS.md`; #837). The dogfood
pass of the F1 close met two places where a user trips and where no approved page said
what the command should do. Each choice draws two or three forms; the recommended one is
first, marked ★, with its reason.

A later row of `design/DECISIONS.md` narrows F2: the line is said only when the pages of
the graph file hold the rest, and Python has none. It wins where the two differ;
`docs/ux-contract.md` § 6.3 is the current reference.

**The figures are invented** to show the shape, on a machine of 16 cores and 61 GB. A
block marked **Today** is what `dev` prints now, with the same invented figures. Every
line fits 80 columns.

---

## F1. The order of `run bfs`'s arguments

Every command takes its file first: `run pagerank GRAPH`, `info GRAPH`,
`export GRAPH`, `query khop GRAPH NODE`. `run bfs` takes the graph, then the node it
starts from (`docs/api-sketch.md` § 5.1). A user who types the node first meets an error
about a file that does not exist. **Today**:

```text
$ everygraph run bfs 42 lj.eg
error: Cannot read 42: No such file or directory.

  Ways forward:
    check the path, and that the file can be read

Nothing was changed.
```

> **F1 — what a node typed before the graph does.**
> ★ **A.** The order stays `GRAPH NODE`, as on every command, and the error says which
> argument is the graph when the first one is not a file and the second one is. *One
> rule for every command: the file comes first; the user learns it from the one error
> that teaches it, with the command to type.*

```text
$ everygraph run bfs 42 lj.eg
error: run bfs takes the GRAPH first, then the NODE.

  Ways forward:
    everygraph run bfs lj.eg 42

Nothing was changed. Exit status 2.
```

> **B.** Either order is taken: the argument that is a graph file is the graph. *No
> error to meet; but an identifier that is also the name of a file in the directory
> makes the call mean something else, and the help can no longer show one form.*

> **C.** The node becomes an option, `run bfs lj.eg --source 42`, as the Python
> parameter is named. *No order to remember; but it is the one required option of the
> command line, and every other node a call takes is an argument.*

---

## F2. A process that holds more than its budget, as the system counts it

A run on a graph file reads the file through its memory map. The pages of the map count
in the process's resident memory (what `top` and `/usr/bin/time` show), but they are not
the run's memory: they are file pages that the system can drop and read again. A user who
gave `--memory 4GB` and sees 9.4 GB resident reads it as a broken promise. **Today** the
command says nothing; `--json` holds `process_peak_bytes` beside the ledger's
`peak_memory_bytes`, with no word on what the difference is.

> **F2 — saying what the rest is.**
> ★ **A.** After a run whose process peaked above its budget, one dim line under the
> result on standard error: the peak, and what the rest is. Printed only when the
> process's peak is above the budget, so a run that stays within it prints nothing new.
> Python puts the same line in the result's `meta` as `memory_note`, and prints nothing.
> *The user sees the one figure that worried them, next to its cause, at the moment
> they see it.*

```text
$ everygraph run pagerank lj.eg --memory 4GB
...
10 of 4,847,571 rows shown
full result: lj.eg · export with --out pagerank.parquet
the process peaked at 9.4 GB resident: the run held 3.9 GB, within its
4.0 GB budget; the rest are pages of lj.eg that the system can drop
```

> **B.** Nothing is printed; `explain` after the run shows the process's peak beside
> the run's in its measured block, with the same words. *The result stays two lines;
> but the user who looked at `top` has to know to ask `explain`.*

> **C.** Nothing is printed and nothing is added: `docs/ux-contract.md` says what
> resident memory counts. *No new text; the question stays with the user.*

---

### The choices, in short

| Choice | ★ Recommended |
|---|---|
| F1 a node typed before the graph | the order stays `GRAPH NODE`; a usage error names it, with the command to type |
| F2 a process above its budget, as the system counts it | one dim line under the result: the peak, what the run held, and that the rest are file pages the system can drop |
