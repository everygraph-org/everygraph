# Preview — the text of `explain`

**§§ 1–9 were approved on 2026-12-05 and [§ 10](#10-what-the-text-does-not-show-yet) on
2026-12-06 (#700); [§ 10.18](#1018-a-direct-read-that-the-budget-asks-for-851) is new and
for the owner's eye (#851).** Slice 6 of #424 (planner v2,
Design step 7). It shows `explain` with what the planner now knows: stages, holders with
their least and most, derived representations, the regime and its reason, the read mode
and its reason, the counted passes, and the two budgets of a refusal. §§ 1–9 are
built (PRs #673, #674).

**The figures** are real counts where they exist and computed from the registry's
formulas otherwise: com-orkut (3,072,441 nodes, 117,185,083 edges, edges 481 MB, PR #625),
twitter-2010 (41,652,230 nodes, 1,468,365,182 arcs; the in-lists 6.2 GB, `docs/FINDINGS.md`),
com-friendster (65,608,366 nodes, 1,806,067,135 edges; a plan of 9.0 GB, PR #638). The
machine (16 cores, 61 GB, 40 GB free, so a default budget of 40.0 GB) is invented, and
so are the read rate, the compute per byte, the elapsed times and the counted figure of
§ 5. No operation counts at a checkpoint yet, so § 5 is the shape, not a run.

**How to read the blocks.** Each block is what the terminal shows, with one column added
in front: `+` (green) marks a line that is **NEW** and needs the owner's eye; a blank
marks a line that is **already approved** (word for word, in `notebook.html`, `cli.md`,
`docs/ux-contract.md` or `design/DECISIONS.md`) or already printed by `main`. Python and
the command line print the same text (`docs/ux-contract.md` § 3.4); in Python the plan is
the repr of the `Plan` that `g.explain(...)` returns.

**What changes against `main` today** (`crates/everygraph-engine/src/planner/document.rs`):

- the `fits` line names where the budget came from: `(default)`, `(memory=)`, `(--memory)`;
- a `plan` line gives the regime and its reason, in the words of the plan block (P-6);
- a `stages` block lists each stage with its holders, their counts, `≤` for a bound and
  `least … most` for a range (the rows the owner chose on 2026-12-01);
- a refusal gives two budgets when they differ, in the words of `cli.md` § 2
  (`(1 thread)`, not `main`'s `, on 1 thread`), and a refused plan in Python lists Python
  calls, not `--memory`;
- the line of a plan that is decided at its checkpoint, and the refusal there.

The step table, `why`, `reads`, `threads` and the `measured` lines keep their words.
Seen while preparing this page, and not changed by it: `main`'s headline lists every
parameter, and a step-table row with a long `work` text, so both can pass the 80 columns
of `docs/ux-contract.md` § 2.4 (94 columns for PageRank's headline). That is wording
inside an approved layout, for the slice that builds this page.

---

## 1. A plan in memory, at the default budget

PageRank on a social graph. The page cache can keep the edges beside the run, so the plan
is in memory and the edges are not counted in the budget.

```diff
 >>> g = eg.open("com-orkut.eg")
 >>> g.explain("pagerank")
 Plan for pagerank() on com-orkut.eg — damping 0.85, max_iter 100, precision full, tol 0.000001
+  fits     peak 172 MB of 40.0 GB budget (default)
+  plan     in memory — the page cache can keep the graph: 39.9 GB free
 
   1  keep per-node state              memory            98.7 MB
   2  compute ranks                    memory             2.2 MB   at most 101 passes
   3  write the result                 disk                    —
 
+  stages
+    opening                                                    71.0 MB
+    pagerank, at its peak                                       172 MB
+      graph indexes                                            19.2 MB
+      strengths                  3,072,441 × 8 bytes           24.6 MB
+      ranks                      3,072,441 × 24 bytes          73.7 MB
+      node sets                                                 384 kB
+      partial values                                           ≤ 98 kB
+      page rounding                                           ≤ 2.1 MB
+      outside the ledger         reserve                       51.5 MB
 
   why      3,072,441 nodes × 32 bytes = 98.7 MB of state
            the edges (481 MB) are read from the page cache, beside the budget
   reads    mapped · in place, through the graph file's memory map
   threads  16 · reads: pagerank read-ahead asked
```

- `stages` lists every stage of the run in order with its total; the largest is marked
  `at its peak`, the words of `cli.md` § 2. A stage that only opens the file is one line.
- A holder's count is shown when its figure is one count times a size (`3,072,441 × 8
  bytes`, `16 × 4.2 MB`); a figure made of several terms shows the figure alone.
- `≤` marks a holder whose figure is an upper bound with no known least (`cli.md` § 2).
- Holder names are the registry's (`graph indexes`, `strengths`, `ranks`). The reserve
  is the row `outside the ledger · reserve` of `cli.md` § 2.
- Sizes are powers of 10 everywhere (`cli.md` Choice 9): `cli.md`'s `16 × 4 MiB` becomes
  `16 × 4.2 MB`.

> **E1 — where the budget's origin goes.**
> ★ **A.** On the `fits` line, as above: `peak 172 MB of 40.0 GB budget (default)`. One
> line fewer; the budget is printed once.
> **B.** A `budget` line, as in the plan block of a run:
>
> ```diff
>  Plan for pagerank() on com-orkut.eg — damping 0.85, max_iter 100, precision full, tol 0.000001
>    fits     peak 172 MB of 40.0 GB budget
> +  budget   40.0 GB memory (default) · 16 threads
> +  plan     in memory — the page cache can keep the graph: 39.9 GB free
>    …
> ```

> **E2 — the regime.** ★ A `plan` line under `fits`, as above, in the words of the plan
> block (`docs/ux-contract.md` § 3.2, P-6). Or no `plan` line: the `why` lines already
> say where the edges are, but not the regime's name nor the figure it was chosen on.
> Decided by Claude unless the owner objects: P-6 asks that a regime is never shown
> without its reason, and `explain` is where people look for it.

> **E3 — every stage, or the peak only.**
> ★ **B.** Every stage with its holders, as above. A run that builds something first has
> a second large stage (§ 3), and the holders of both explain the run. The acceptance
> criterion asks for each stage and its holders, and there is no verbose switch to put
> them behind (`cli.md` Choice 2).
> **A.** The stages on one line and the holders of the peak only, under `at its peak`;
> the rest in `--json` and `plan.to_dict()`:
>
> ```diff
>    …
> +  stages   opening 71.0 MB · pagerank 172 MB
>    at its peak
> +    graph indexes                                              19.2 MB
> +    strengths                    3,072,441 × 8 bytes           24.6 MB
> +    ranks                        3,072,441 × 24 bytes          73.7 MB
> +    node sets                                                   384 kB
> +    partial values                                             ≤ 98 kB
> +    page rounding                                             ≤ 2.1 MB
> +    outside the ledger           reserve                       51.5 MB
>    …
> ```

## 2. A plan that streams: the budget is below the edges

The same call with a budget of 400 MB, in a container of 400 MB (PR #625 ran this case
under `MemoryMax`). The edges (481 MB) do not fit, so they stay on disk and are read in
passes; the page cache cannot keep them either, so the reads go around it.

```diff
 >>> g.explain("pagerank", memory="400MB")    # in a container of 400 MB
 Plan for pagerank() on com-orkut.eg — damping 0.85, max_iter 100, precision full, tol 0.000001
+  fits     peak 238 MB of 400 MB budget (memory=)
+  plan     edges on disk, read in passes — the graph is 1.2× the memory budget
 
   1  keep per-node state              memory            98.7 MB
   2  compute ranks                    edges from disk   69.3 MB   at most 101 passes
   3  write the result                 disk                    —
 
+  stages
+    opening                                                    71.0 MB
+    pagerank, at its peak                                       238 MB
+      graph indexes                                            19.2 MB
+      strengths                  3,072,441 × 8 bytes           24.6 MB
+      ranks                      3,072,441 × 24 bytes          73.7 MB
+      node sets                                                 384 kB
+      read buffers               16 × 4.2 MB                 ≤ 67.1 MB
+      partial values                                           ≤ 98 kB
+      page rounding                                           ≤ 2.1 MB
+      outside the ledger         reserve                       50.7 MB
 
   why      3,072,441 nodes × 32 bytes = 98.7 MB of state
            the edges (481 MB) stay on disk and are read in passes, 4.2 MB at a time
   reads    direct · the page cache cannot keep the edges: 132 MB free
   threads  16 · reads: pagerank read in order
```

- The read mode and its reason are the `reads` line, unchanged (`docs/ux-contract.md`
  § 3.2 lists the reasons).
- The counted passes are in the step table: `at most 101 passes` (one for the strengths,
  at most 100 iterations). No time is predicted (P-19).
- `read buffers` shows the readers behind its figure: 16 threads, one window each.

## 3. A plan that builds a derived representation

PageRank on a directed graph reads the in-lists, which `twitter-2010.eg` does not hold.
The run builds them first (`transposing`) and keeps them for later calls. The build is
the largest stage, so it is the peak.

```diff
 >>> g = eg.open("twitter-2010.eg")             # directed
 >>> g.explain("pagerank")
 Plan for pagerank() on twitter-2010.eg — damping 0.85, max_iter 100, precision full, tol 0.000001
+  fits     peak 12.7 GB of 40.0 GB budget (default)
+  plan     in memory — the page cache can keep the graph: 27.3 GB free
 
   1  keep per-node state              memory             1.3 GB
   2  transpose the edges into memory  memory             6.2 GB   once, kept for later calls
   3  compute ranks                    memory             3.4 MB   at most 100 passes
   4  write the result                 disk                    —
 
+  stages
+    opening                                                     384 MB
+    transposing, at its peak                                   12.7 GB
+      graph indexes                                             333 MB
+      edges turned around                                    ≤ 12.3 GB
+      outside the ledger         reserve                       87.0 MB
+    pagerank                                                    7.9 GB
+      graph indexes                                             333 MB
+      edges turned around                                     ≤ 6.2 GB
+      strengths                  41,652,230 × 8 bytes           333 MB
+      ranks                      41,652,230 × 24 bytes          1.0 GB
+      partial values                                          ≤ 1.3 MB
+      page rounding                                           ≤ 2.1 MB
+      outside the ledger         reserve                       77.6 MB
 
   why      41,652,230 nodes × 32 bytes = 1.3 GB of state
            the edges (5.8 GB) are read from the page cache, beside the budget
   reads    mapped · in place, through the graph file's memory map
   threads  16 · reads: transposing read in order, pagerank read-ahead asked
```

- The step `transpose the edges into memory … once, kept for later calls` is `main`'s.
- With E3 A, only the `transposing` rows would show, and the 1.0 GB of ranks would not.

## 4. A refusal before any work: two budgets

The budget is below what the plan holds. The smallest budget that works is on one thread;
the default 16 threads need more. Each line is a command to run as it is: with the
smaller budget the planner takes fewer threads by itself.

```diff
 $ everygraph run pagerank com-orkut.eg --memory 100MB   # 400 MB container
 ✗ Not enough memory for this step.
 
+  pagerank needs 238 MB on 16 threads: 98.7 MB for per-node state (3,072,441
   nodes × 32 bytes), and 139 MB for buffers and the graph's indexes. The budget
   is 100 MB. The edges stay on disk either way.
 
   Ways forward:
     --memory 150MB           the smallest budget that works (1 thread)
     --memory 240MB           the budget for all 16 threads
 
 Nothing was changed.
```

The same in Python (`docs/ux-contract.md` § 6.1):

```diff
 >>> g.pagerank(memory="100MB")
 Traceback (most recent call last):
   …
+InsufficientBudget: pagerank() needs 238 MB on 16 threads: 98.7 MB for per-node
 state (3,072,441 nodes × 32 bytes), and 139 MB for buffers and the graph's
 indexes; the budget is 100 MB.
 The edges stay on disk either way.
 
   Ways forward:
     g.pagerank(memory="150MB")    the smallest budget that works (1 thread)
     g.pagerank(memory="240MB")    the budget for all 16 threads
 
 Nothing was changed.
```

`explain` returns the refused plan instead of raising it; its `Ways forward` are Python
calls in Python:

```diff
 >>> g.explain("pagerank", memory="100MB")
 Plan for pagerank() on com-orkut.eg — damping 0.85, max_iter 100, precision full, tol 0.000001
   fits     no — needs 238 MB, the budget is 100 MB
   …  the same steps, stages, why, reads and threads as above
 
   Ways forward:
+    g.pagerank(memory="150MB")    the smallest budget that works (1 thread)
+    g.pagerank(memory="240MB")    the budget for all 16 threads
```

- The two lines are word for word `cli.md` § 2. Only one line is printed when both round
  to the same budget (P-14): here 141 MB rounds to `150MB` and 238 MB to `240MB`.
- **NEW:** `needs 238 MB on 16 threads`. Without `on 16 threads`, `needs 238 MB` above
  `the smallest budget that works` of 150 MB reads as a contradiction.
- The error document keeps its keys: `smallest_budget_bytes` is the one-thread figure,
  and each way has its `needs_bytes`.

## 5. A plan decided after counting, and a refusal there

Some sizes are known only after the run has counted them. Triangles will count their
forward lists first (#424 slice 5b, #583). With 7 GB the run
can count them (2.1 GB), but what comes after can reach 9.0 GB, so it goes on only if
the counted figure fits. The plan says that in plain words.

```diff
 >>> g = eg.open("com-friendster.eg")
 >>> g.explain("triangles", memory="7GB")
 Plan for triangles() on com-friendster.eg
+  fits     2.1 GB of 7.0 GB budget (memory=) to count the forward lists,
+           then up to 9.0 GB: decided once they are counted
+  plan     in memory — the page cache can keep the graph: 31.0 GB free
 
   1  keep per-node state              memory             8.4 GB
   2  count triangles                  memory             2.6 MB   2 passes
   3  write the result                 disk                    —
 
+  stages
+    opening                                                     580 MB
+    triangles, at its peak                             2.1 GB … 9.0 GB
+      graph indexes                                             525 MB
+      neighbours                 65,608,366 × 4 bytes           262 MB
+      forward lists and counters, then the result
+                                 counted first         1.3 GB … 8.1 GB
+      counts per list position   1 × 481 kB                   ≤ 481 kB
+      page rounding                                           ≤ 2.1 MB
+      outside the ledger         reserve                       57.0 MB
 
+  why      8.4 GB of state, counted per holder above
            the edges (10.2 GB) are read from the page cache, beside the budget
   reads    mapped · in place, through the graph file's memory map
   threads  1 · reads: triangles read-ahead asked
```

- The `why` line is the new one of § 7: this state grows with the edges too.
- The holder that is counted first says so: `counted first`, with its range
  `1.3 GB … 8.1 GB`.
- Until the count, the run takes fewer threads so that more of the budget is left for the
  rest (PR #647), so `threads 1`. The line says only the number, as today.

> **E5 — the `fits` line of a plan decided after counting.**
> ★ **B.** Two lines, as above: what counting needs, what it counts, and the most after.
> Each line fits 80 columns.
> **A.** One line, as `main` prints it now (provisional, `design/DECISIONS.md` row of
> 2026-12-05 on admission). With these figures it is 82 columns, and "peak … 9.0 GB of
> 7.0 GB budget" reads as if it did not fit:
>
> ```diff
>  Plan for triangles() on com-friendster.eg
>    fits     peak between 2.1 GB and 9.0 GB of 7.0 GB budget: decided after counting
>    …
> ```

The counted figure is above the budget: the run stops there, after its progress line,
with the figure now counted exactly. The shape is `cli.md` § 2's, approved on 2026-12-01;
only the sentence that says what was counted is new.

```diff
 $ everygraph run triangles com-friendster.eg --memory 7GB
   triangles     ██████░░░░░░░░░░  counting                     41 s
 
 ✗ Not enough memory to go on.
 
+  The forward lists of 65,608,366 nodes hold 1,806,067,135 entries:
+  triangles needs 7.8 GB, now counted exactly. The budget is 7.0 GB.
 
   Ways forward:
     --memory 8GB             the smallest budget that works for this graph
 
 Nothing was changed.
```

```diff
 >>> g.triangles(memory="7GB")
 Traceback (most recent call last):
   …
+InsufficientBudget: triangles() cannot go on: the forward lists of 65,608,366
+nodes hold 1,806,067,135 entries, so it needs 7.8 GB, now counted exactly;
+the budget is 7.0 GB.
 
   Ways forward:
     g.triangles(memory="8GB")     the smallest budget that works for this graph
 
 Nothing was changed.
```

- The document of this error is the same as before any work, with `"when": "checkpoint"`
  (P-22); the text says it as `to go on` and `now counted exactly`, never "checkpoint".
- One budget only: on 16 threads the counted plan rounds to the same `8GB`.

## 6. After a run: what was measured

The lines of `notebook.html` (approved), under the same plan. A run in memory reads no
bytes, so it shows its passes only (`design/DECISIONS.md`, 2026-12-05, "What a run
measures"):

```diff
 >>> pr = g.pagerank()
 >>> g.explain("pagerank")
 Plan for pagerank() on com-orkut.eg — damping 0.85, max_iter 100, precision full, tol 0.000001
   fits     peak 172 MB of 40.0 GB budget (default)
   …  the same lines as before the run
   threads  16 · reads: pagerank read-ahead asked
   measured 21 passes
   elapsed  1 s
```

A run that streamed shows the bytes it read, the read rate and the compute per byte:

```diff
 >>> pr = g.pagerank(memory="400MB")
 >>> g.explain("pagerank", memory="400MB")
 Plan for pagerank() on com-orkut.eg — damping 0.85, max_iter 100, precision full, tol 0.000001
   fits     peak 238 MB of 400 MB budget (memory=)
   …  the same lines as before the run
   threads  16 · reads: pagerank read in order
   measured 21 passes · 10.1 GB read at 2.4 GB/s · 0.9 core-s per GB
            core-s per GB: processor seconds for each GB read
   elapsed  5 s
```

- `21 passes · 10.1 GB read` is PR #625's figure for this case; the rate, the compute per
  byte and the elapsed times are invented.
- A `changes` line appears only when the run changed something at a pass boundary
  (#447), as `notebook.html` shows it.

## 7. Leiden (experimental)

When this was drawn, Leiden's entry declared every holder as an upper bound from the
counts, and a run reserved a tenth to a sixth of it on lj and orkut. The same form shows
that. The entry now counts all but the quotient graphs exactly, so its plan has no note;
an experimental operation whose holders are all upper bounds still has it:

```diff
 >>> g.explain("communities")
 Plan for communities() on com-orkut.eg — resolution 1, iterations 1, repeatable true
+  fits     peak 9.8 GB of 40.0 GB budget (default)
+  plan     in memory — the page cache can keep the graph: 30.2 GB free
+  note     experimental: these figures are upper bounds; a run holds far less
 
   1  keep per-node state              memory             9.7 GB
   2  find communities                 memory             2.2 MB   at most 24 passes
   3  write the result                 disk                    —
 
+  stages
+    opening                                                    71.0 MB
+    communities, at its peak                                    9.8 GB
+      graph indexes                                            19.2 MB
+      strengths                  3,072,441 × 8 bytes         ≤ 24.6 MB
+      levels                     3,072,441 × 36 bytes         ≤ 111 MB
+      quotient graphs                                         ≤ 5.7 GB
+      level state                3,072,441 × 126 bytes        ≤ 388 MB
+      community tables           16 × 218 MB                  ≤ 3.5 GB
+      partial values                                           ≤ 98 kB
+      page rounding                                           ≤ 2.1 MB
+      outside the ledger         reserve                       70.2 MB
 
+  why      9.7 GB of state, counted per holder above
            the edges (481 MB) are read from the page cache, beside the budget
   reads    mapped · in place, through the graph file's memory map
   threads  16 · reads: communities read-ahead asked
```

- **NEW `why` line.** Leiden's state grows with the edges (`quotient graphs`) and the
  threads (`community tables`), so `3,072,441 nodes × 3,161 bytes`, which `main` would
  print, is true arithmetic but misleading. Where the state is not per node only, the
  `why` line points to the rows instead.
- `community tables` is per thread: `16 × 218 MB`. That is why the two budgets of a
  refusal differ so much here:

```diff
 >>> g.communities(memory="6GB")
   …
+InsufficientBudget: communities() needs 9.8 GB on 16 threads: 5.7 GB for the
+quotient graphs, 3.5 GB for the community tables (16 × 218 MB) and 0.6 GB for
+the rest; the budget is 6.0 GB.
 
   Ways forward:
     g.communities(memory="7GB")   the smallest budget that works (1 thread)
     g.communities(memory="10GB")  the budget for all 16 threads
 
 Nothing was changed.
```

- **NEW refusal sentence.** P-13's `X for per-node state (n nodes × b bytes)` does not fit
  a state that is mostly per edge and per thread; the sentence names the two largest
  holders with their counts instead.

> **E7 — how `explain` says that an operation is experimental.**
> ★ **B.** A `note` line, as above, that also says what it means for the figures.
> **A.** One word on the `fits` line, and nothing about the figures:
>
> ```diff
>  Plan for communities() on com-orkut.eg — resolution 1, iterations 1, repeatable true
> +  fits     peak 9.8 GB of 40.0 GB budget (default) · experimental
>    …
> ```

## 8. In a notebook

The repr of a `Plan` is the text above. Displayed on its own, it is the plan card of
`notebook.html` (cell 3), which keeps its head, its `Fits` status with the bar, its step
table and its foot. NEW: the card adds the regime under the status, and a **Stages**
table under the steps, one row per holder, grouped by stage, the peak stage open and the
other stages folded (the card can fold; text cannot). For § 1:

| **Plan for `pagerank()`** · nothing has run yet | damping 0.85 · max_iter 100 · precision full · tol 0.000001 |
|---|---|
| **✓ Fits** · peak **172 MB** of the **40.0 GB** budget (default) | the bar, 0.4 % full |
| *NEW:* In memory: the page cache can keep the graph, 39.9 GB free | |

| Stage · holder | Count | Memory |
|---|---|--:|
| ▸ opening | | 71.0 MB |
| ▾ **pagerank, at its peak** | | **172 MB** |
| graph indexes | | 19.2 MB |
| strengths | 3,072,441 × 8 bytes | 24.6 MB |
| ranks | 3,072,441 × 24 bytes | 73.7 MB |
| node sets | | 384 kB |
| partial values | | ≤ 98 kB |
| page rounding | | ≤ 2.1 MB |
| outside the ledger | reserve | 51.5 MB |

A plan decided after counting (§ 5) shows the status **Decided after counting** in the
warning colour, with the bar to 2.1 GB solid and to 9.0 GB hatched past the budget's
mark. A refused plan is the error card of `notebook.html` (cell 7) with the two ways as
two numbered ways forward. After a run the card adds the `measured` rows of
`notebook.html` unchanged.

## 9. Ranges: how a holder with a least and a most is written

`least … most` appears where a holder has a known least: triangles' forward lists, and
Leiden's holders once #583 (tight registry bounds) gives them one.

> **E4 — the form of a range.**
> ★ **A.** `1.3 GB … 8.1 GB`, and `≤ 481 kB` when no least is known, in the figure column
> (§ 5). `…` is already the form of a range in `everygraph info` (`2024-01-01 …
> 2024-12-31`), and the column stays one figure wide.
> **B.** Words, on lines of their own:
>
> ```diff
> +      forward lists and counters, then the result
> +                                 counted first            up to 8.1 GB
> +                                                       at least 1.3 GB
> +      counts per list position   1 × 481 kB               up to 481 kB
> ```

## The owner's choices (2026-12-05)

The owner approved the recommended alternative of each choice:

1. **Stages:** every stage with its holders, always (E3 B).
2. **Budget origin:** `(default)`, `(memory=)` or `(--memory)` at the end of the `fits`
   line (E1 A).
3. **Ranges:** `1.3 GB … 8.1 GB` and `≤ 481 kB` (E4 A).
4. **A plan decided after counting:** two lines that say what is counted (E5 B).
5. **Experimental:** a `note` line that says the figures are upper bounds (E7 B).

The other alternatives stay on this page only as the record of what was compared.

---

## 10. What the text does not show yet

**For the owner's eye** (#700). The text built
from §§ 1–9 (PRs #673, #674) meets cases that this page gives no form for: the list in
PR #673's body, the cause of a build's regime (review of PR #712), and two cases of other
issues that need approved words first (#585, #440). Each
choice draws two or three forms. The recommended one is first, marked ★, with its reason.

**The figures are from real runs** of the command built from `dev` on 2026-12-06, on a
machine of 16 cores under a `MemoryMax` of 8 GB, so the default budget is 6.9 GB. The
graphs are com-youtube (1,134,890 nodes, 2,987,624 edges), soc-Epinions1 (75,879 nodes,
508,837 arcs), roadNet-CA (1,965,206 nodes, 5,533,214 edges) and USA-road-d.NY (264,346
nodes, 733,846 arcs with their lengths). The distances and hops of §§ 10.15–10.16 come
from the same NY file, computed by a short script (Dijkstra, and BFS from four sources),
because those operations have no registry entry yet. A figure that is invented says so
where it appears.

**How to read the blocks.** A block is the terminal text as it would print. There is no
`+` column: every alternative is new. A block marked **Today** is what `dev` prints now,
and its long lines are measured in the text. Every other line fits 80 columns. Outside
§ 10.7, the blocks use the headline of E14 ★ (parameters at their defaults left out).

### 10.1 A budget from `EVERYGRAPH_MEMORY` or `eg.open(memory=)`

These two origins are `environment` and `graph` in the plan document. Both surfaces
read `EVERYGRAPH_MEMORY`; only Python has `graph`.

> **E8 — the label of these two origins.**
> ★ **A.** The place where the budget was set, as `(memory=)` and `(--memory)` already
> are: `(EVERYGRAPH_MEMORY)`, `(eg.open)`, `(eg.read)`. *It says where to change the
> budget, in words that can be typed, and the `fits` line stays short.*

```text
>>> os.environ["EVERYGRAPH_MEMORY"] = "4GB"      # before the first call
>>> g = eg.open("com-youtube.eg")
>>> g.explain("pagerank")
Plan for pagerank() on com-youtube.eg
  fits     peak 95.9 MB of 4.0 GB budget (EVERYGRAPH_MEMORY)
  plan     in memory — the graph fits the memory budget
```

```text
>>> g = eg.open("com-youtube.eg", memory="4GB")
>>> g.explain("pagerank")
Plan for pagerank() on com-youtube.eg
  fits     peak 95.9 MB of 4.0 GB budget (eg.open)
  plan     in memory — the graph fits the memory budget
```

> Where the first line of a plan decided after counting (E5 B) would pass 80 columns,
> its two lines are filled to 80 and break between words (triangles at a budget of
> 90 MB; § 10.3 gives the figures):

```text
  fits     86.9 MB of 90.0 MB budget (EVERYGRAPH_MEMORY) to count the
           forward lists, then up to 98.9 MB: decided once they are counted
```

> **B.** The words of the plan block's `budget` line (`docs/ux-contract.md` § 3.4): one
> set of words in both places, but longer.

```text
  fits     peak 95.9 MB of 4.0 GB budget (set when the graph was opened)
```

> **C.** No label on `fits`; a `budget` line under it, only for these two origins, with
> the call that set the budget.

```text
  fits     peak 95.9 MB of 4.0 GB budget
  budget   set when the graph was opened: eg.open(..., memory="4GB")
```

- `docs/ux-contract.md` § 3.4 lists the origins the engine's plan document has.

### 10.2 A plan without a bound

Strong components hold the pairs they find, and no bound is known for them before the
run. Today the plan prints no stages, and its first step row is 95 columns:

**Today** (soc-Epinions1):

```text
Plan for components() on soc-epinions1.eg — strong true
  fits     peak at least 41.1 MB of 6.9 GB budget: no bound
  plan     in memory — the graph fits the memory budget

  1  keep per-node state              memory             1.9 MB   and the pairs found: no bound
  2  search both ways from sources    memory             1.2 MB   rounds that double
  3  write the result                 disk                    —

  why      75,879 nodes × 24 bytes = 1.9 MB of state
```

> **E9 — the stages of a plan without a bound.**
> ★ **A.** The stages, as for every plan; the holder says `no bound` in the figure
> column, and its stage `at least`. The `fits` line gains its origin. *The holders explain
> the "at least", as they explain every other figure (E3 B: every stage, always).*

```text
Plan for components() on soc-epinions1.eg — strong
  fits     peak at least 41.1 MB of 6.9 GB budget (default): no bound
  plan     in memory — the graph fits the memory budget

  …  the steps (§ 10.8)

  stages
    opening                                                    34.0 MB
    components, at its peak                           at least 41.1 MB
      graph indexes                                             4.4 MB
      per-node state                                   996 kB … 1.6 MB
      pairs found                                             no bound
      node set tasks                                          ≤ 3.2 kB
      partial values                                          ≤ 172 kB
      read buffers               8 × 156 kB                   ≤ 1.2 MB
      page rounding                                          ≤ 49.1 kB
      outside the ledger         reserve                       33.6 MB

  why      75,879 nodes × 24 bytes = 1.9 MB of state
           the edges (1.8 MB) fit the memory budget
```

> **B.** The same rows with symbols: `≥` for the stage, `—` for the holder.

```text
    components, at its peak                                  ≥ 41.1 MB
      pairs found                                                    —
```

> **C.** No stages, as today; only the origin is added to `fits`.

```text
  fits     peak at least 41.1 MB of 6.9 GB budget (default): no bound
```

- The figures are the plan document's: the per-node state needs 996,075 bytes at the
  least and can reach 1,632,139.

### 10.3 What a checkpoint counted, in words

The approved sentence (§ 5) gives counts: `The forward lists of 65,608,366 nodes hold
1,806,067,135 entries:`. A kernel gives only bytes at its checkpoint today
(`Checkpoint::reached`), so `dev` prints the rest of the refusal without it. No registry
entry has a checkpoint yet. Drawn on com-youtube's triangles at 90 MB, between what
counting needs (86.9 MB) and the most after (98.9 MB). The forward lists hold one entry per
pair: 2,987,624 entries for 1,134,890 nodes (real counts). The counted 94.6 MB is invented.

> **E10 — the sentence of what was counted.**
> ★ **A.** The kernel reports its counts at the checkpoint, and the approved sentence is
> printed. *The reason for a figure is the count behind it (row of 2026-12-01), and
> #583 needs the same channel.*

```text
$ everygraph run triangles com-youtube.eg --memory 90MB
  …  the progress line of the counting pass

✗ Not enough memory to go on.

  The forward lists of 1,134,890 nodes hold 2,987,624 entries:
  triangles needs 94.6 MB, now counted exactly. The budget is 90.0 MB.

  Ways forward:
    --memory 95MB            the smallest budget that works for this graph

Nothing was changed.
```

```text
>>> g.triangles(memory="90MB")
Traceback (most recent call last):
  …
InsufficientBudget: triangles() cannot go on: the forward lists of 1,134,890
nodes hold 2,987,624 entries, so it needs 94.6 MB, now counted exactly; the
budget is 90.0 MB.
```

> **B.** The bytes the kernel gives today, in place of the counts.

```text
  The forward lists, now counted, take 30.4 MB:
  triangles needs 94.6 MB, now counted exactly. The budget is 90.0 MB.
```

> **C.** No first sentence, as `dev` prints it now.

```text
  triangles needs 94.6 MB, now counted exactly. The budget is 90.0 MB.
```

### 10.4 Why a default budget is 0

`explain` has no `budget` line (E1 A), so the approved words of that line (§ 3.4: `the
30 MB free now is less than the process's reserve`) have no place. In a container of
19 MiB (19.9 MB) the default is four fifths of it, 15.9 MB, less the 16.8 MB that the
process itself needs, so 0.

**Today** (`systemd-run --scope -p MemoryMax=19M`):

```text
$ everygraph explain pagerank com-youtube.eg
✗ Not enough memory for this step.

  Everygraph needs 16.8 MB for the process itself.
  The budget is 0 B, and 0 B of it was left.

  Ways forward:
    --memory 100MB          at least this; the whole run may need more

Nothing was written.
```

> **E11 — where the reason goes.**
> ★ **A.** In the refusal's sentence, with its arithmetic. *The refusal is what the user
> sees; the reason belongs beside the figure it explains, and no new line is needed.*

```text
✗ Not enough memory for this step.

  Everygraph needs 16.8 MB for the process itself. The default budget is 0 B:
  four fifths of the 19.9 MB this container allows is 15.9 MB, less than that.

  Ways forward:
    --memory 19MB           at least this; the whole run may need more

Nothing was changed.
```

> From 18.9 MB of machine (the reserve of the process and one thread) up to 100 MB, the
> way is that budget; below 18.9 MB it is `a machine with at least 100 MB of memory`
> (PR #761, 2026-12-07).

> Where the free memory is the smaller figure, the second line is `the 12.0 MB free now
> is less than that.`

> **B.** The plan block's `budget` line, with its approved second line, above the
> refusal.

```text
$ everygraph explain pagerank com-youtube.eg
  budget    0 B memory (default)
            the 15.9 MB it may take now is less than the process's reserve

✗ Not enough memory for this step.

  Everygraph needs 16.8 MB for the process itself.
  …
```

> **C.** A refused plan, returned, with the reason on its `fits` line.

```text
Plan for pagerank() on com-youtube.eg
  fits     no — the default budget is 0 B: 15.9 MB, four fifths of what this
           container allows, is less than the 16.8 MB the process needs
```

- Seen here, and fixed with any choice: `--memory 100MB` is more than the container allows,
  a usage error (P-16), so the way forward is § 3.5's `a machine with at least …`; and
  a refusal of `explain` says `Nothing was changed.`, not `Nothing was written.`

### 10.5 Forced choices in `explain`

Every choice of the planner can be forced in Rust (`Force`: the regime, the decode tier,
the read advice, the threads, the read mode), and `docs/api-sketch.md` § 7 says `explain`
always shows them. Today only the read mode does (`reads    direct · forced`). A forced
regime prints the arithmetic of a choice it did not make, 114 columns:

**Today** (a stream forced on 4 threads):

```text
  plan     edges on disk, read in passes — the graph is 0.0× the memory budget, and the state leaves 6.8 GB of it
```

> **E12 — how a forced choice shows.**
> ★ **A.** The word `forced` in place of the reason, on each line it changes. *The
> `reads` line already prints it so; P-6 still holds (no regime without a reason), and
> nothing else moves.*

```text
Plan for pagerank() on com-youtube.eg
  fits     peak 68.6 MB of 6.9 GB budget (default)
  plan     edges on disk, read in passes — forced

  …  the steps, stages and why

  reads    direct · forced
  threads  4, forced · reads: pagerank read in order
```

> **B.** A `forced` line that names what was forced; the other lines keep the planner's
> words.

```text
  fits     peak 68.6 MB of 6.9 GB budget (default)
  plan     edges on disk, read in passes — the graph is 0.0× the memory budget
  forced   edges read in passes · direct reads · 4 threads
```

> **C.** `forced`, and what the planner would have chosen.

```text
  plan     edges on disk, read in passes — forced; without it in memory: the
           graph fits the memory budget
  reads    direct · forced; without it mapped
  threads  4, forced · reads: pagerank read in order
```

- 68.6 MB is the plan on 4 threads in memory. A forced stream holds its own read
  buffers, so its figure differs a little.

### 10.6 Python's `Force`

The Python test of the streamed path needs to force a stream on a small graph.
`docs/api-sketch.md` § 7 gives an expert override a public Python name only when a
measured case shows that the default is wrong.

> **E13 — how Python forces a choice.**
> ★ **A.** A private keyword, in no signature and no help, that takes the fields of
> the engine's `Force`. *The tests get it now, and the public API stays as § 7 decided.*

```text
>>> g.pagerank(_force={"regime": "streamed", "read_mode": "direct"})
>>> g.explain("pagerank", _force={"regime": "streamed", "threads": 4})
```

> **B.** A public class and keyword.

```text
>>> g.pagerank(force=eg.Force(regime="streamed", read_mode="direct"))
```

> **C.** An environment variable, read when a call starts, on both surfaces.

```text
$ EVERYGRAPH_FORCE="regime=streamed read_mode=direct" python test_stream.py
$ EVERYGRAPH_FORCE="regime=streamed" everygraph run pagerank com-youtube.eg
```

### 10.7 The headline

The headline lists every parameter, at its default too: 112 columns for PageRank and
135 for communities.

**Today:**

```text
Plan for pagerank() on com-youtube.eg — damping 0.85, max_iter 100, precision full, tol 0.000001, weight edges
```

> **E14 — the parameters in the headline.**
> ★ **A.** Only the parameters set away from their defaults, and a node the call is
> about. A headline that still passes 80 columns breaks after a comma. *A Python way
> forward already leaves the defaults out, and `--json` keeps them all
> (`parameters`).*

```text
$ everygraph explain pagerank com-youtube.eg
Plan for pagerank() on com-youtube.eg
```

```text
$ everygraph explain pagerank com-youtube.eg --damping 0.9 --max-iter 50
Plan for pagerank() on com-youtube.eg — damping 0.9, max_iter 50
```

```text
$ everygraph explain communities com-youtube.eg --resolution 0.5 --fast \
      --seed 7
Plan for communities() on com-youtube.eg — resolution 0.5, deterministic false,
  seed 7
```

> **B.** Every parameter, on a `with` line under the headline.

```text
Plan for pagerank() on com-youtube.eg
  with     damping 0.85, max_iter 100, precision full, tol 0.000001,
           weight edges
  fits     peak 95.9 MB of 6.9 GB budget (default)
```

> **C.** Every parameter, the headline broken at 80 columns.

```text
Plan for pagerank() on com-youtube.eg — damping 0.85, max_iter 100, precision
  full, tol 0.000001, weight edges
```

### 10.8 Step rows

The grid of `notebook.html` (`docs/ux-contract.md` § 2.5) starts the work at column 67,
so 14 columns are left for it. Rows from the plans above:

**Today** (84, 83, 93 and 95 columns):

```text
  2  compute ranks                    memory             2.8 MB   at most 102 passes
  2  search from the source           memory             2.9 MB   a level at a time
  2  merge both directions into memory memory             2.8 MB   once, kept for later calls
  1  keep per-node state              memory             1.9 MB   and the pairs found: no bound
```

> **E15 — the grid of the steps.**
> ★ **A.** Each column as wide as its longest entry in this plan, two spaces apart. A
> row that still passes 80 columns puts its work on the next line, under the step.
> *Every plan above but one then fits on one line a row, and no words are lost.*

```text
  1  keep per-node state  memory  36.6 MB
  2  compute ranks        memory   2.8 MB  at most 102 passes
  3  write the result     disk          —
```

```text
  1  keep per-node state                memory  1.6 MB
  2  merge both directions into memory  memory  2.8 MB
     once, kept for later calls
  3  peel cores                         memory  1.2 MB  a peel round at a time
  4  write the result                   disk         —
```

> **B.** The grid as it is; a row that passes 80 columns puts its work on the next
> line, under the step.

```text
  1  keep per-node state              memory            36.6 MB
  2  compute ranks                    memory             2.8 MB
     at most 102 passes
  3  write the result                 disk                    —
```

> **C.** The grid as it is, and shorter words. Some cannot be made short enough:
> `and the pairs found: no bound`, `up to 9.1 MB more, then 33.9 MB of scratch`.

```text
  2  compute ranks                    memory             2.8 MB   ≤ 102 passes
  2  search from the source           memory             2.9 MB   by levels
  2  merge both directions            memory             2.8 MB   once, kept
```

### 10.9 A reason or a `why` line past 80 columns

com-youtube with `--memory 100MB` in a container of 100 MiB: the edges stay on disk
because the state leaves 1.9 MB of the budget, though they are 0.1× of it.

**Today** (116 and 85 columns):

```text
  plan     edges on disk, read in passes — the graph is 0.1× the memory budget, and the state leaves 1.9 MB of it
  …
  why      1,134,890 nodes × 32 bytes = 36.6 MB of state
           the edges (14.0 MB) stay on disk and are read in passes, 57.3 kB at a time
```

> **E16 — a line too long for its reason.**
> ★ **A.** It breaks at a clause and goes on under the value, as the two `fits` lines
> of E5 B do. *The words of P-6 stay, the ratio stays the document's, and the cause is
> said.*

```text
  plan     edges on disk, read in passes — the graph is 0.1× the memory budget,
           and the state leaves 1.9 MB of it
  …
  why      1,134,890 nodes × 32 bytes = 36.6 MB of state
           the edges (14.0 MB) stay on disk and are read in passes,
           57.3 kB at a time
```

> **B.** One line each: the ratio to the memory left, which is what decides.

```text
  plan     edges on disk, read in passes — the graph is 7.4× the memory left
  …
  why      1,134,890 nodes × 32 bytes = 36.6 MB of state
           the edges (14.0 MB) are read in passes, 57.3 kB at a time
```

> **C.** Fewer words and no ratio (against P-6, which asks for the arithmetic).

```text
  plan     edges on disk, read in passes — 1.9 MB left beside the state
```

### 10.10 The reason of a build that says its cause

`ingest` of com-youtube at 150 MB goes to disk though its edge records (33.9 MB) are 0.2×
the budget: while they are filled, the text blocks in flight (67.0 MB), the spill buffers
(8.5 MB) and the memory outside the ledger (50.5 MB) hold 126.1 MB, so 23.9 MB is left for
them. Today the reason reads as a contradiction:

**Today:**

```text
$ everygraph ingest com-youtube.ungraph.txt.gz --memory 150MB --dry-run
com-youtube.ungraph.txt.gz · 10.6 MB · ~2.82 M rows
  …
  budget    150 MB memory (--memory)
  plan      build on disk — the graph is 0.2× the memory budget
  needs     peak 150 MB · 17 MB scratch · result 24 MB
```

> **E17 — the cause in a build's reason.** Decide it as E16: A in both, or B in both.
> ★ **A.** A second line, in the words of a call's reason (§ 10.9). *One form for the
> build and the call, and the approved first line is unchanged.*

```text
  budget    150 MB memory (--memory)
  plan      build on disk — the graph is 0.2× the memory budget,
            and the rest of the build leaves 23.9 MB of it
  needs     peak 150 MB · 17 MB scratch · result 24 MB
```

> **B.** The ratio to the memory left (33.9 MB over 23.9 MB).

```text
  plan      build on disk — the graph is 1.4× the memory left for it
```

> **C.** The cause in words, without a ratio.

```text
  plan      build on disk — the rest leaves 23.9 MB for a graph of 33.9 MB
```

### 10.11 Ways forward past 80 columns

**Today** (85, 90 and 114 columns: the command line, Python, and `ingest`):

```text
    --precision low          32-bit state: about half the memory, slightly less exact
    g.pagerank(precision="low")   32-bit state: about half the memory, slightly less exact
    --threads 1             the least it needs on 1 thread is 26.8 MB; the per-node state needs more, by the input
```

> **E18 — a way forward with a long note.**
> ★ **A.** The note breaks and goes on under itself. *It works for every note, also
> those written later, and no words change.*

```text
  Ways forward:
    --memory 62MB            the smallest budget that works (1 thread)
    --memory 96MB            the budget for all 16 threads
    --precision low          32-bit state: about half the memory, slightly
                             less exact
```

```text
  Ways forward:
    g.pagerank(memory="62MB")     the smallest budget that works (1 thread)
    g.pagerank(memory="96MB")     the budget for all 16 threads
    g.pagerank(precision="low")   32-bit state: about half the memory,
                                  slightly less exact
```

```text
  Ways forward:
    --threads 1             the least it needs on 1 thread is 26.8 MB; the
                            per-node state needs more, by the input
```

> **B.** Shorter notes, each within the room left (50 columns on the command line, 46
> in Python).

```text
    --precision low          32-bit state: half the memory, a little less exact
    g.pagerank(precision="low")   32-bit state: half the memory, less exact
```

> **C.** The note on its own line under the way.

```text
    --precision low
        32-bit state: about half the memory, slightly less exact
```

### 10.12 The `threads` line of several phases

Each phase adds its name and its advice. Two phases fit (`threads  8 · reads: merging
warmed ahead, kcore warmed ahead`, kcore on soc-Epinions1: 61 columns); three can pass
80. The blocks use the words of E21 ★; the three phases are there to show the break.

> **E19 — a `threads` line too long.**
> ★ **A.** It breaks after a comma and goes on under the first phase. *The line keeps
> its approved form, and a phase is never cut.*

```text
  threads  16 · reads: transposing read in order, merging read in order,
                       kcore read-ahead asked
```

> **B.** One phase a line, under a label of its own.

```text
  threads  16
  advice   transposing: read in order
           merging: read in order
           kcore: read-ahead asked
```

> **C.** The advice in the plan document only.

```text
  threads  16
```

### 10.13 The counts that kept results give

The plan document has the nodes of the largest component and the levels of a search,
each with the result it came from (`graph.hints`, PR #561), and the text has neither.
roadNet-CA keeps a `components()` result: 1,957,027 of its 1,965,206 nodes are in the
largest component. A `bfs()` result is not kept yet, so the levels are unknown today; the
555 below is the search from node 0 run here (554 hops, and one), shown as if kept.

> **E20 — where these counts go.**
> ★ **A.** A `known` line under `plan`, one count a line, each with its result; no line
> when no kept result gives a count. *It is in the grid of the other labels, and says
> once where each count came from (§ 3.2).*

```text
$ everygraph explain bfs roadnet-ca.eg 0
Plan for bfs() on roadnet-ca.eg — source 0
  fits     peak 79.0 MB of 6.9 GB budget (default)
  plan     in memory — the graph fits the memory budget
  known    largest component 1,957,027 nodes (99.58%), from components()
           555 levels, from bfs(0)
```

> **B.** In the `why` lines, as facts behind the figures.

```text
  why      1,965,206 nodes × 9 bytes = 18.9 MB of state
           the edges (8.9 MB) fit the memory budget
           the largest component has 99.58% of the nodes (kept components())
           a search from 0 had 555 levels (kept bfs(0))
```

> **C.** Under the headline, with no label (`docs/ux-contract.md` § 3.2 puts `graph` in
> the headline).

```text
Plan for bfs() on roadnet-ca.eg — source 0
  from kept results: largest component 1,957,027 nodes (99.58%) · 555 levels
  fits     peak 79.0 MB of 6.9 GB budget (default)
```

- The share has two decimals, as a share in a result (`docs/ux-contract.md` § 2.6).

### 10.14 The advice "warmed ahead"

One `MADV_WILLNEED` call reads at most the device's read-ahead (#585), so
`warmed ahead` claims a result the engine does not check. Today: `threads  16 · reads:
bfs warmed ahead`.

> **E21 — the words of the advice.**
> ★ **A.** `read-ahead asked`: what the engine does; `read ahead` once #585 checks that
> the bytes are resident. *It is true now, and two phases still fit 80 columns.*

```text
  threads  16 · reads: bfs read-ahead asked
  threads  16 · reads: transposing read in order, pagerank read-ahead asked
```

> **B.** In plainer words: `asks the system to read ahead`. Two phases pass 80 (87
> columns).

```text
  threads  16 · reads: bfs asks the system to read ahead
```

> **C.** No word until it is checked: the phase is left out of the line until #585
> makes the bytes resident, then `bfs read ahead`.

```text
  threads  16
```

### 10.15 The name of single-source distances

`crates/everygraph-kernels/src/sssp.rs` gives each node its smallest summed cost from a
source, by a weight column. `docs/api-sketch.md` § 7 leaves it without a name until
this preview. On USA-road-d.NY, from node 1, with `length` as the weight column given at
`ingest`: all 264,346 nodes are reached, the farthest (node 90644) at 1,440,081.

> **E22 — the name.**
> ★ **A.** `distances`. The weight column is a cost, as in `g.path` (§ 3.7); by default
> the one given at `ingest`. *A method is named for what you get (§ 2.1), and `bfs`
> keeps its one meaning: hops.*

```text
>>> d = g.distances(1)                 # by the weight column, length
$ everygraph run distances ny.eg 1
264,346 nodes reached · the farthest at distance 1,440,081

node   distance
1             0
2           803
3         50999
4         50841
5         20130
…
```

```text
Plan for distances() on ny.eg — source 1
```

> **B.** `bfs` with a weight: one name for every search from a node, but `distance`
> changes type (hops in `uint32`, costs in `float64`) with a parameter.

```text
>>> d = g.bfs(1, weight="length")
$ everygraph run bfs ny.eg 1 --weight length
```

> **C.** `sssp`, the textbook's name.

```text
>>> d = g.sssp(1)
$ everygraph run sssp ny.eg 1
```

### 10.16 The name of a search from many sources

`multi_bfs` (`crates/everygraph-kernels/src/traversal.rs`) searches from many sources at
once and gives, for each node, how many of them reach it and the sum of its hops from
them; and for each source, the nodes at each distance. On USA-road-d.NY from nodes 1, 2,
3 and 4: every node is reached by all four, and the farthest is 642 hops away.

> **E23 — the name, the columns and the sources.**
> ★ **A.** `reach`, with the columns `reached_by` and `distance_sum`; the nodes at each
> distance, per source, in `meta["levels"]`. On the command line the sources come from a
> file, as `--personalize FILE` (#440). *Named for what you get, and one
> call has one table shape.*

```text
>>> r = g.reach([1, 2, 3, 4])
$ everygraph run reach ny.eg --sources sources.txt
4 sources · 264,346 nodes reached · the farthest 642 hops away

node   reached_by   distance_sum
1               4             90
2               4             92
3               4             92
4               4             90
5               4            116
…
```

> **B.** `bfs` with a set of nodes: one name, but the columns change with the type of
> the argument.

```text
>>> r = g.bfs([1, 2, 3, 4])            # node, reached_by, distance_sum
```

> **C.** No public name: it stays inside `g.closeness()` (sampled) and an estimate of
> the diameter, and the box of #440 changes.

```text
>>> c = g.closeness(sample=64)
```

### 10.17 The stage after the run (PR #772, 2026-12-07)

The rows a command prints are allocated after the run has freed its working memory, so
the plan has a stage after the run: what the graph holds, the result, and the rows. The
smallest budget is what the graph holds plus the larger of the run's peak and the result
with its rows. The approved `stages` block gains that stage; `at its peak` moves to the
stage that sets the peak.

```text
    components                                                 18.9 MB
      graph indexes                                              219 B
    result, at its peak                                        18.9 MB
      graph indexes                                              219 B
      result                                                 ≤ 8.2 kB
      rows                                                      2.0 kB
      outside the ledger         reserve                       18.9 MB
```

A refusal at that stage names the rows in its sentence: `… 2.0 kB for the rows`.

> **E24 — the stage after the run.** ★ The approved `stages` block with a stage `result`
> and its holders. *No new layout: one more stage, in the words the block already uses.*

### 10.18 A direct read that the budget asks for (#851)

**For the owner's eye.** Not built. A stream that reads through the page cache makes the
system keep an index of the pages it read, which the system cannot drop: the edge bytes
/ 435, in the reserve (P-21). A stream that reads direct has no such index, so it needs
less, and its budget is the smallest of the call. That smallest budget must be the same
on every machine (ADR 0035, decision 7), so the read mode there cannot follow the memory
that is free: **a stream reads direct when its budget does not hold the index of a
buffered stream**, where direct reads are possible. Today a direct read has one cause,
`the page cache cannot keep the edges`, and that is false on a machine with free memory.
The `reads` line needs one more reason (`docs/ux-contract.md` § 3.2 lists them).

**The figures.** PageRank on com-orkut on 1 thread, under the `MemoryMax` of 8 GB. The
smallest budget of the stream today is 127,422,745 bytes (the command built from `dev` on
2026-12-09), and the index of its edges is 480,892,478 / 435 = 1,105,500 bytes. So a
direct stream will need about 126.3 MB, and a budget of 127 MB lacks 422,745 bytes of a
buffered stream's. The new lines are computed from these, not printed by a build. On
com-friendster the index is 23.7 MB (10,320,908,773 / 435), and on a graph of 1 TB
2.3 GB.

**Today** a budget of 127 MB is refused, with the reason of a buffered stream:

```text
$ everygraph explain pagerank com-orkut.eg --memory 127MB --threads 1
Plan for pagerank() on com-orkut.eg
  fits     no — needs 127 MB, the budget is 127 MB

  …  the steps, stages and why

  reads    buffered · the page cache can keep the edges: 8.5 GB free
  threads  1 · reads: pagerank read in order
```

> **E25 — the reason of a direct read that the budget asks for.**
> ★ **A.** What the budget lacks, in the words the line already has (`this platform
> reads through the page cache`). *The figure is the one to act on: a budget larger by
> it reads through the page cache. It is the arithmetic of the choice (P-6), and no new
> word enters the page.*

```text
$ everygraph explain pagerank com-orkut.eg --memory 127MB --threads 1
Plan for pagerank() on com-orkut.eg
  fits     peak 127 MB of 127 MB budget (--memory)
  plan     edges on disk, read in passes — the graph is 3.8× the memory budget

  …  the steps, stages and why

  reads    direct · the budget lacks 423 kB to read through the page cache
  threads  1 · reads: pagerank read in order
```

> **B.** The index by its name, with its size. It says what the memory is for, in a word
> the page does not use elsewhere, and its figure is the same at every budget: it does
> not say how far the budget is.

```text
  reads    direct · the budget has no room for the page cache's index: 1.1 MB
```

> **C.** The budget to give, as a way forward gives it. A way forward rounds up to two
> digits (`--memory 130MB`), and 128 MB already reads through the page cache: exact, the
> figure is long (`127,422,745 bytes`).

```text
  reads    direct · a budget of 130MB reads through the page cache
```

- The reason prints only where the page cache could keep the edges, or holds them. Where
  it cannot, the approved reason stays (`direct · the page cache cannot keep the edges:
  132 MB free`): a larger budget would not change the read there. `forced` stays first.
- From 127,422,745 bytes up the line is the approved one again: `buffered · the page
  cache can keep the edges: 8.5 GB free`.
- The figure is rounded up, as a budget is: 422,745 bytes print as `423 kB`.
- Where direct reads are not possible (macOS, Windows, a file system held in memory or
  one that refuses them), the read stays buffered with its approved reason (`this
  platform reads through the page cache`), the plan counts the index, and the smallest
  budget there is larger by the edge bytes / 435. ADR 0035 will say so.
- What else changes, in words already approved: the row `outside the ledger` of a direct
  stream is smaller by the index, and a refusal names the direct stream's budget (on
  com-friendster 23.7 MB less than today).
- The plan document's `regime.read_mode_because` gains the code `budget`, with `bytes`:
  what the budget lacks.

### Seen while preparing § 10

- `everygraph explain bfs ny.eg 1` prints `— source 0`. The headline gives the node's
  number in the graph, not the identifier as typed; NY's identifiers start at 1.
- The refusal of a default budget of 0 offers a budget larger than the container, and
  says `Nothing was written.` (§ 10.4).
- `ingest`'s refusal breaks `8.5` from `MB` across two lines (#701).

### The choices of § 10, in short

| Choice | ★ Recommended |
|---|---|
| E8 a budget from the environment or `eg.open` | `(EVERYGRAPH_MEMORY)`, `(eg.open)`, `(eg.read)` on `fits` |
| E9 a plan without a bound | the stages, `no bound` on the holder, `at least` on its stage |
| E10 what a checkpoint counted | the kernel reports counts; the approved sentence |
| E11 why a default is 0 | the refusal's sentence says it, with its arithmetic |
| E12 forced choices | `forced` in place of the reason, on each line it changes |
| E13 Python's `Force` | a private keyword `_force={...}`, no public name |
| E14 the headline | parameters away from their defaults only |
| E15 step rows | columns as wide as the plan needs; long work on the next line |
| E16 a long reason | break at a clause, go on under the value |
| E17 a build's cause | `and the rest of the build leaves 23.9 MB of it` (as E16) |
| E18 a long way forward | the note breaks under itself |
| E19 a long `threads` line | break after a comma, under the first phase |
| E20 counts from kept results | a `known` line, each count with its result |
| E21 "warmed ahead" | `read-ahead asked` |
| E22 single-source distances | `g.distances(source)`, `run distances` |
| E23 a search from many sources | `g.reach(sources)`: `reached_by`, `distance_sum` |
| E24 the stage after the run | a `result` stage with the result and its rows |
| E25 a direct read that the budget asks for (for the owner's eye) | `the budget lacks 423 kB to read through the page cache` |
