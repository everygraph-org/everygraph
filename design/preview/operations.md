# Preview — the new operations, and which rows come first

**Decided on 2026-12-25** (#440, #833, #837): the ★ form of each choice, by the coordinator,
after the page was shown to the owner; the rows are in [`../DECISIONS.md`](../DECISIONS.md).
The names `distances` and `reach`, their columns and their first lines are the owner's of
2026-12-06 (E22 and E23 of [`explain.md`](explain.md)). This page draws what was not drawn:
their parameters, what they print at the edges, the form of `eigenvector`, which rows
`--top N` shows for each operation, and five small cases of a plan and a refusal. Each
choice draws two or three forms; the recommended one is first, marked ★, with its reason.

The figures of `ny.eg` (USA-road-d.NY) are those of `explain.md` § 10.15 and § 10.16;
the blocks marked **Today** were printed on 2026-12-25 by a build of 06dffe86f; the other
figures are invented, to show the shape. Every line fits 80 columns.

---

## O1. The parameters of `distances`

`distances` gives each node its smallest summed cost from one node, by a weight column.

> **O1 — the parameters, and a graph with no weight.**
> ★ **A.** The source, then `weight` and `direction`, the names `path`, `pagerank` and
> `bfs` already have. The graph's own weight column is the default. A graph with none is
> refused, with the two calls that answer the question. *Nothing new to learn; and a
> distance without costs is a count of hops, which is `bfs`, with another type.*

```text
>>> d = g.distances(1)                          # by the graph's weight column
>>> d = g.distances(1, weight="time")           # by another edge column
>>> d = g.distances(1, direction="both")        # out (default), in, both

$ everygraph run distances ny.eg 1
$ everygraph run distances ny.eg 1 --weight time --direction both
```

```text
$ everygraph run distances roads.eg 1
✗ roads.eg has no weight column to add up.

  Ways forward:
    everygraph run distances roads.eg 1 --weight COLUMN
                            by an edge column of the graph: time, lanes
    everygraph run bfs roads.eg 1
                            the number of hops, which needs no weight

Nothing was changed. Exit status 2.
```

> **B.** With no weight each edge costs 1, and the summary says so. *No error to meet;
> but the call is a slower `bfs` with real numbers, and a user who forgot the weight at
> `ingest` reads hops as costs.*

- A negative, NaN or infinite weight is refused before any work, in the words of the
  contract (§ 6.1): `Cannot use length as a weight: it has negative values.`
- A node that the source does not reach has no distance: `null` in Python and in JSON, an
  empty cell in the table, as in `bfs`.
- The parents come with all the shortest paths (#91); the column is added then, after `distance`.

## O2. The parameters of `reach`

`reach` searches from many sources at once. For each node it gives how many sources reach
it and the sum of its hops from them.

> **O2 — the sources, and one that is not in the graph.**
> ★ **A.** `reach(sources)` with `direction` and `max_hops`, as `bfs`; on the command line
> `--sources FILE`, in the forms that `--personalize FILE` takes. An identifier that is
> not in the graph stops the call before any work, and says how many there are. *A list
> with a wrong line would give counts that are too low and look right.*

```text
>>> r = g.reach([1, 2, 3, 4], max_hops=20)
$ everygraph run reach ny.eg --sources sources.txt --max-hops 20
```

```text
$ everygraph run reach ny.eg --sources sources.txt
✗ 2 of the 4 sources are not in ny.eg.

  The first is 900001, on line 3 of sources.txt.

Nothing was changed. Exit status 6.
```

> **B.** The sources that are not in the graph are left out, with a warning that counts
> them. *It suits a list from another data set; but a script does not read warnings.*

- In Python it is an `UnknownNode`, as for a call about one node: a script tells it from a
  file that cannot be read.
- The rule for every call that takes many identifiers: a set that is the input of a
  calculation (`reach`, `personalize=`) stops the call; a set that is only looked up gives a
  row of nulls for each unknown one and counts them (`docs/api-sketch.md` § 2.2).
- A source counts for itself, at distance 0. A source given twice is one source.
- `meta["levels"]` has the nodes at each distance, for each source.

## O3. The form of `eigenvector`

The name follows the rule of `docs/api-sketch.md` § 7. The kernel repeats a step until the
values change by less than `tol`. That is not the same as being right to `tol`: on a path
of 32 nodes the last change was 8.2e-7 and the error 6.5e-4 (#440). `pagerank` does not
have this problem: its damping bounds the error by the change.

The changes can give an estimate of the error, not a proof. When the two largest
eigenvalues are equal to rounding, the values settle at once on a wrong mixture of two
answers, and no change shows it (`eigenvalues_equal_to_rounding_give_no_answer`, in
`crates/everygraph-oracle/src/reference.rs`).

> **O3 — what the result says about its own error.**
> ★ **A.** `tol` is compared with an estimate of the error, not with the change: the run
> goes on until the estimate that its changes give is below `tol`. The summary prints it
> as an estimate, and the documentation says what it cannot see. When `max_iter` ends the
> run first, the summary says that the values are not settled. *The estimate is nearer to
> what a user means by "to six digits" than the change is, and the word does not claim a
> proof.*

```text
>>> e = g.eigenvector()                 # tol=1e-6, max_iter=100, weight=True
$ everygraph run eigenvector lj.eg --top 3
34 iterations · estimated error 7.1e-7

node      eigenvector   rank
8737        0.0213847      1
2914        0.0209963      2
18964       0.0201128      3
```

```text
$ everygraph run eigenvector path.eg --top 3
100 iterations · not settled: the last change was 3.1e-7, the estimated error
2.4e-4
  to go further: everygraph run eigenvector path.eg --top 3 --max-iter 1000
```

> **B.** `tol` is compared with the last change, as in NetworkX, and the documentation
> says so. *Fewer iterations; but `converged` is then true for values that are wrong in
> the fourth digit.*

- If a cheap check can recognize two equal eigenvalues, the summary says
  `no single answer: two groups of nodes weigh the same` in place of the estimate. The
  lane of #440 finds out; without the check, the documentation names the case.
- Both graphs are tests of the operation: the path of 32 nodes with kept loops at 11 and
  23, and the path with two equal heavy edges.

## O4. Which rows `--top N` shows

`--top N` and Python's `.top(N)` rank by the last numeric column, the largest first. For
three operations that is not what the result is about. **Today**, on a graph of 1,899
nodes:

```text
$ everygraph run components cm.eg --top 3   $ everygraph run bfs cm.eg 1 --top 3
node  component  rank                       node  distance  parent  rank
1812  3          1                          21    4         20      1
1813  3          2                          25    4         29      2
1797  2          3                          205   4         204     3
```

These are the nodes of the smallest group, and the farthest nodes. `triangles` ranks by
`clustering`, where any node of two neighbours in one triangle has the highest value, 1.

> **O4 — the order of the first rows.**
> ★ **A.** Each operation declares the column and the end that its result is about, and
> `--top` follows it. `by=` in Python still takes any column, largest first. *One word in
> the operation's declaration; the first rows are then the ones a person looks for.*

| Operation | First rows |
|---|---|
| `pagerank`, `eigenvector` | the highest score (as today) |
| `kcore` | the highest core (as today) |
| `degrees` | the highest `degree` (as today); with a weight column too, still `degree` |
| `triangles` | the most `triangles`; with `use_direction`, the highest `clustering` |
| `components`, `components --strong` | a row for each component, the largest first: below |
| `communities` | a row for each community, the largest first, as `docs/api-sketch.md` § 5.3 decided (#1024 builds it; today it prints nodes) |
| `bfs`, `distances` | the nearest to the source, the source first |
| `reach` | the highest `reached_by`; among equals, the smallest `distance_sum` |

```text
$ everygraph run bfs cm.eg 1 --top 3
node  distance  parent  rank
1     0                 1
2     1         1       2
3     1         1       3
```

**Components print components.** The first nodes of the largest component all say 0, which
answers nothing: a person asks how many components there are and how large. So the command
line prints what `.sizes()` gives in Python, as it does for communities:

```text
$ everygraph run components cm.eg --top 3
4 components · the largest holds 1,893 of 1,899 nodes

component  nodes  rank
0          1893   1
1             2   2
2             2   3
```

The component of each node is a table of a row per node: it leaves through `--out`, and
in Python it is `g.components()`, as today.

- The declaration has no default: a test over the registry fails for an operation that
  names no column and end. Label propagation (#65) gives its own when it comes.

> **B.** `--top` stays on the largest value of the last column, and a new `--by COLUMN`
> changes it. *One rule with no exception; but the default stays wrong for three
> operations, and each user has to find the option.*

## O5. A holder that takes the room there is

Strong components keep the pairs that they find. With more memory they keep more, with
less they do more rounds, and they write nothing to scratch. **Today** the plan has the
words of a holder that writes to scratch:

```text
  1  keep per-node state            memory  15.7 MB
     up to 189 MB more, then 0 B of scratch
```

> **O5 — the words when there is no scratch.**
> ★ **A.** What it takes, and when. *True at every budget, and it does not name a disk
> that the run does not use.*

```text
  1  keep per-node state            memory  15.7 MB
     up to 189 MB more if the budget has room
```

> **B.** What less memory costs. *It says more; but only this one operation cuts its
> work into rounds, so the words would be its own.*

```text
     up to 189 MB more, or more rounds
```

- With scratch the approved words stay: `up to 9.1 MB more, then 33.9 MB of scratch`.

## O6. A call that reads no edges

A call can find all that it needs in what its session keeps. **Today** it says
`the edges (0 B) fit the memory budget`.

> **O6 — the words of the plan and of its `why` line.**
> ★ **A.** That it reads no edges, and why.

```text
  plan     in memory — it reads no edges
  …
  why      the lists it needs are kept from earlier calls
```

> **B.** The `plan` line as today, and no line about the edges under `why`.

## O7. A read refused on its plain copy, when the copy is not large

R2 of [`refusals.md`](refusals.md) is approved for a plain copy that is larger than its
plan guessed. An input that hardly compresses gives a copy that is not larger, and the
read can still be refused there, because the copy shows its rows. **Today** that refusal
has the words of a refusal before any work.

> **O7 — the lead of that refusal.**
> ★ **A.** What the plan now rests on: the copy and its rows. *It is true for every
> copy, and it says why the first plan fitted and this one does not.*

```text
✗ Not enough memory to go on.

  The plain copy of edges.csv.gz holds 680 kB in about 97,000 rows, more rows
  than the 41,000 its plan guessed. ingest needs 31.8 MB on 1 thread: 8.2 MB for
  the text blocks in flight, 14.1 MB for the memory outside the ledger and
  9.5 MB for the rest. The budget is 28.0 MB.

  Ways forward:
    --memory 32MB           the least it needs (1 thread)

Nothing was written.
```

> **B.** The lead `The plan was made again on the plain copy of edges.csv.gz.`, with no
> figure of the copy.

- When neither the bytes nor the rows are above the guess, the lead is B's.

## O8. Fewer threads than asked, because of the budget

Each thread holds memory of its own, so the planner takes the most threads that the budget
holds (P-14). It never changes a result, but it changes the time, and nothing says it.
**Today**, for `run pagerank big.eg --memory 110MB --threads 16`, the plan has `threads  12`,
the run prints no number of threads, and the plan document has `"threads": 12` with
`"threads_from": "argument"`, though the argument was 16.

> **O8 — how a plan and a run say it.**
> ★ **A.** The plan gives both numbers and what all the threads need; the run says it in
> one line under its result, only when the budget is the reason. *The user learns why the
> run is slower than it can be, and the one figure that changes it.*

```text
  threads  12 of 16 · all 16 need 118 MB · reads: pagerank read-ahead asked
```

```text
  ran on 12 of 16 threads: all 16 need 118 MB
```

> **B.** The plan only. *A shorter output; but a run prints no plan when it is short, and
> then nothing says it.*

- The run's line is on standard error, dim, as the note of F2 in [`friction.md`](friction.md),
  and not printed with `--json`.
- The plan document gets `threads_asked` beside `threads`; `threads_from` says where the
  number asked for came from.
- When another cause lowers the threads (a small input), the plan says both numbers and no
  figure of memory: `1 of 16 · the input is small`. The run says nothing.
- An ingest that goes on with fewer threads at a checkpoint (#702) says the same line.

## O9. What a read keeps, in Python

A read that is refused for memory after its plan keeps the plain copy and the finished
phases, and the same call goes on from them (C-8 of `docs/ux-contract.md`). The command
says so in its last line. **Today** Python's message ends with `Nothing was written.`

> **O9 — the last line of Python's refusal and stop when work is kept.**
> ★ **A.** The command's sentence, with the call in place of the command. *One sentence on
> both surfaces; without it a user removes the scratch, or reads for minutes again.*

```text
Kept the plain copy, reading in edges.eg.partial: once there is room, make the
same call again.
```

> **B.** An attribute of the exception only. *Shorter; but nobody looks for it.*

- With nothing kept the line stays `Nothing was written.`
- A stop while the plain copy is made or checked says the same, on both surfaces, in place
  of `kept nothing` when a whole copy is there.

---

### The choices, in short

| Choice | ★ Recommended |
|---|---|
| O1 the parameters of `distances` | `source`, `weight`, `direction`; no weight column: refused, with `bfs` named |
| O2 the sources of `reach` | `--sources FILE`; one that is not in the graph stops the call, exit status 6 |
| O3 what `eigenvector` says of its error | `tol` is compared with an estimated error; the summary prints the estimate, or that the values are not settled |
| O4 the rows of `--top N` | the column and the end that each operation declares; `components` prints a row per component |
| O5 a holder with no scratch | `up to 189 MB more if the budget has room` |
| O6 a call that reads no edges | `it reads no edges`; `the lists it needs are kept from earlier calls` |
| O7 a read refused on a copy that is not large | the copy's bytes and rows against the plan's guess |
| O8 fewer threads than asked | `12 of 16 · all 16 need 118 MB` in the plan, one line under the run's result |
| O9 what a read keeps, in Python | the command's sentence, with `make the same call again` |
