# Idea: the next operations, and which rows come first

`distances`, `reach` and `eigenvector` are not built (#440). This page sketches their names, their
parameters and what they print at the edges, which rows `--top N` shows for every operation, a
result that is not kept, the cases of a plan that said something untrue, and what `degrees` counts
in each direction. A direction, not an obligation. The figures of O1 to O4 and O7 to O10 are
invented; those of O5, O6 and O11 to O17 are from runs of today or added up from them, on com-orkut,
com-friendster, com-youtube, com-livejournal and cit-patents, on a machine with 16 cores and 67 GB.
The words are new. The numbers O1 to O17 are those that the issues cite.

## O1. `distances`

`distances` gives each node its smallest summed cost from one node, by a column of weights:
`distances(source, *, weight, direction)`, the names that `path`, `pagerank` and `bfs` have. The
graph's own weight column is the default. A distance without costs is a count of hops, which is
`bfs`, so a graph with no weight is refused with the two calls that answer the question.

```text
$ everygraph run distances ny.eg 1
264,346 nodes reached · the farthest at distance 1,440,081

node   distance
1             0
2           803
3         50999
…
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

- A negative, NaN or infinite weight is refused before any work (`docs/ux-contract.md` § 6.1).
- A node that the source does not reach has no distance: `null` in Python and in JSON, an empty
  cell in the table, as in `bfs`.
- Not `bfs` with a weight: `distance` would change type, hops or costs, with a parameter. Not
  `sssp`: a method is named for what it gives.
- Not a cost of 1 for each edge when there is no weight: who forgot the weight at `ingest` would
  read hops as costs.

## O2. `reach`

`reach` searches from many sources at once. For each node it gives how many sources reach it and
the sum of its hops from them: `reach(sources, *, direction, max_hops)`; on the command line
`--sources FILE`, in the forms that `--personalize FILE` takes.

```text
$ everygraph run reach ny.eg --sources sources.txt
4 sources · 264,346 nodes reached · the farthest 642 hops away

node   reached_by   distance_sum
1               4             90
2               4             92
…
```

An identifier that is not in the graph stops the call before any work and says how many there
are. A list with a wrong line would give counts that are too low and look right.

```text
$ everygraph run reach ny.eg --sources sources.txt
✗ 2 of the 4 sources are not in ny.eg.

  The first is 900001, on line 3 of sources.txt.

Nothing was changed. Exit status 6.
```

- In Python it is an `UnknownNode`, as for a call about one node.
- **The rule for every call that takes many identifiers:** a set that is the input of a
  calculation (`reach`, `personalize=`) stops the call. A set that is only looked up gives a row
  of nulls for each unknown one, and counts them. `personalize=` has it.
- A source counts for itself, at distance 0. A source given twice is one source.
- `meta["levels"]` has the nodes at each distance, for each source.
- Not `bfs` with a set of nodes: the columns would change with the type of an argument.
- Not a warning that counts the sources left out: a script does not read warnings.

## O3. `eigenvector`, and what it says of its error

The kernel repeats a step until the values change by less than `tol`. That is not the same as
being right to `tol`: on a path of 32 nodes the last change was 8.2e-7 and the error 6.5e-4
(#440). `pagerank` does not have this problem: its damping bounds the error by the change.

So `tol` is compared with an estimate of the error that the changes give, and the summary prints
it with that word. It is no proof: when the two largest eigenvalues are equal to rounding, the
values settle at once on a wrong mixture of two answers
(`eigenvalues_equal_to_rounding_give_no_answer`, in
`crates/everygraph-oracle/src/reference.rs`). The documentation says so.

```text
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

- If a cheap check can recognize two equal eigenvalues, the summary says `no single answer: two
  groups of nodes weigh the same` in place of the estimate.
- Two tests: the path of 32 nodes with kept loops at 11 and 23, and the path with two equal
  heavy edges.
- Not `tol` on the last change, as in NetworkX: `converged` would be true for values that are
  wrong in the fourth digit.

## O4. Which rows `--top N` shows

Built for the operations there are: `docs/ux-contract.md` § 6.6 has the rule. The others follow it:

| Operation | First rows |
|---|---|
| `eigenvector` | the highest score |
| `distances` | the nearest to the source, the source first |
| `reach` | the highest `reached_by`; among equals, the smallest `distance_sum` |

## O5. A holder that takes the room there is

Strong components keep the pairs that they find: with less memory they do more rounds, and they
write nothing to scratch. The plan of cit-patents says `up to 1.5 GB more, then 0 B of scratch`, a
disk that the run does not use. In place of it (#1027):

```text
  1  keep per-node state            memory  122 MB
     up to 1.5 GB more if the budget has room
  2  search both ways from sources  memory  3.9 MB  rounds that double
```

With scratch the words stay: `up to 9.1 MB more, then 33.9 MB of scratch`. The document is as today:
`how.code` is `grows`, and `scratch_bytes` 0 says which words.

## O6. A call that reads no edges

A call can find all that it needs in what its session keeps, or its result in the graph's file. The
plan then says `the edges (0 B) fit the memory budget`, which is said of nothing. In place of it
(#1027,
#837), the second `g.triangles(keep=False)` on com-youtube:

```text
Plan for triangles() on com-youtube.eg
  fits     peak 75.6 MB of 48.6 GB budget (default)
  plan     in memory — it reads no edges
  …
  why      18.3 MB of state, counted per holder above
           the lists that it needs are kept from an earlier call
  threads  4
```

and one whose result is in the file:

```text
  why      the result is kept in com-youtube.eg, from an earlier call
```

- There is no line `reads`: how the run reads the edges is said of nothing too.
- In the document `regime.because` is `{"code": "no_edges"}`. `working_bytes` stays 0.

## O7. A read refused on its plain copy, when the copy is not large

An input that hardly compresses gives a plain copy that is not larger than the plan guessed, and
the read can still be refused there, because the copy shows its rows. That refusal has the words
of a refusal before any work. The lead says what the plan now rests on (#1027):

```text
✗ Not enough memory to go on.

  The plain copy of edges.csv.gz holds 680 kB in ~97.0k rows, more than the
  ~41.0k its plan guessed. ingest needs 31.8 MB on 1 thread: 8.2 MB for the text
  blocks in flight, 14.1 MB for the memory outside the ledger and 9.5 MB for the
  rest. The budget is 28.0 MB.

  Ways forward:
    --memory 32MB           the least it needs (1 thread)

Nothing was written.
```

When neither the bytes nor the rows are above the guess: `On the plain copy of edges.csv.gz, which
holds 680 kB, ingest needs 31.8 MB on 1 thread: …`

## O8. A run on fewer threads than asked

An ingest that the budget keeps on fewer threads says so (`docs/ux-contract.md`, P-14). A run
says nothing: `run pagerank big.eg --memory 110MB --threads 16` works on 12 threads and nobody
knows why it is slow. The same words serve it: `12 of 16 · all 16 need 118 MB` on the plan's
`threads` line, and `ran on 12 of 16 threads: all 16 need 118 MB` under the result, on standard
error, only when the budget is the reason. Issue #837.

When another cause lowers the threads, the plan says both numbers and the cause: `1 of 16 · the
input is small`. The run says nothing.

## O9. `degrees`: who receives most, and how much

A person has a table of payments and asks which account receives most, and how much. The first
table answers. It is built; `docs/ux-contract.md` § 6.6 has the rule of the first rows:

```text
$ everygraph run degrees payments.eg
node               in_weight   in_edges   in_degree     out_weight   rank
0x28c6…1d60   16,612,345,678      3,298       2,984   16,401,220,155      1
0xdac1…1ec7    9,204,118,341      1,120         388      912,440,007      2
0x7a25…488d    4,871,002,955      2,907       2,615    5,120,338,411      3
…

10 of 40,000 rows shown, the highest in_weight first · weighted by amount
not kept in payments.eg: the next call computes it again
degree: distinct neighbours · edges: each edge · weight: the sum of amount
not shown: out_edges, out_degree, degree · all with --out degrees.parquet
```

`in_` is what comes to the node, `out_` what leaves it.

**Three things are counted, and each has its word:**

| The word | What it counts | There when |
|---|---|---|
| `degree` | the distinct neighbours: 2,984 accounts paid this one | always |
| `edges` | each edge, also those that repeat: it was paid 3,298 times | the edges of a pair repeat |
| `weight` | the sum of the weight column: it was paid 16.6 billion | the graph has a weight |

| Graph | Columns, in this order |
|---|---|
| directed | `in_weight` · `in_edges` · `in_degree` · `out_weight` · `out_edges` · `out_degree` · `degree` |
| undirected | `weight` · `edges` · `degree` |

- **What comes in stands together,** then what goes out: a row reads "it received 16.6 billion, in
  3,298 payments, from 2,984 accounts". `degree` alone is of both directions: who paid the node and
  was paid by it is one neighbour.
- **No sum of both directions** on a directed graph: it answers no question, and a person takes it
  for what the node received.
- An edge from a node to itself, where they are kept, is in `in_` once and in `out_` once. On an
  undirected graph it counts twice in each column, as in `degree` today.
- **Where no edge repeats, there is no column `edges`:** it would be `degree` again. So where
  `in_degree` could be taken for the number of payments it is that number, or `in_edges` stands
  beside it.

**The first rows** are those with the most that comes in: the highest `in_weight`, without a weight
the highest `in_edges`, without repeated edges the highest `in_degree`. On an undirected graph
`weight`, `edges`, `degree`. `--by COLUMN` ranks by another column, as `by=` does in Python:

```text
$ everygraph run degrees payments.eg --top 3 --by out_edges
node              out_edges        in_weight   in_edges   in_degree   rank
…

3 of 40,000 rows shown, the highest out_edges first · weighted by amount
…
```

```text
$ everygraph run degrees payments.eg --by amount
✗ degrees has no column amount to rank by.

  Ways forward:
    --by in_weight          or in_edges, in_degree, out_weight, out_edges,
                            out_degree, degree

Nothing was changed. Exit status 2.
```

- **A terminal shows the first rows, not the first nodes of the graph,** ten accounts of no
  interest. The same holds for each operation with a row for each
  node, as `components` and `communities` print their largest groups already. A pipe and `--out`
  give every row in the order of the graph, as before.
- **What does not fit in 80 columns is named under the table.** The column that ranks is always
  shown. Not a wider table: the terminal would break each row in two.

```python
g.degrees().top(3)                   # the same rows
g.top("in_edges", 3)
```

**A weight that is NaN or infinite is refused,** in the words that `pagerank` has: a sum with one is
`nan`, and `nan` would come first. Negative weights are summed: a net amount means something.

**Not taken:**

- `in_neighbors`, `out_neighbors`, `neighbors` for the three degrees. The word is clearer to who
  does not know graphs. But `degree` is the name in every other tool, in `g.top("degree")` and in
  the filters, and a kept loop adds 2 to it, which is no number of neighbours.
- `in_amount`, or the name of the weight column (`in_value`): the names would change with the data,
  and a weight column called `degree` would give a second `in_degree`.
- `in_strength`: the word of the papers, which no user of a table of payments knows.
- `payments`: the graph does not know what an edge is.

## O10. The plan of a compressed input

A dry run does not decompress its input: it counts four bytes of text for each compressed one, and
15 for each row. The dry run of com-orkut fits in 60 MB, and the run is refused there. It ends with
that (#1022):

```text
Dry run: nothing was written.
  only a guess: the run decompresses the input first, and may then need more
  memory. It says how much, and keeps the decompressed text
  to run it: the same command without --dry-run
```

`--json` says it as today: the `basis` of the figures is `model`.

A plan that is printed says it too, under its figures, and the scratch and the result have their
`about`, as the peak has:

```text
  needs     peak about 1.2 GB · about 61 GB scratch · result about 9.3 GB
            a guess until the input is decompressed
```

Once the plain copy is written, the build is planned again on a sample of it. The line comes again,
with those figures, in the place of the guess:

```text
  needs     peak about 1.4 GB · about 48 GB scratch · result about 7.1 GB
  reading      1,830,402,118 rows                 1 min 41 s
```

- Not the whole plan block again: the machine, the budget and the input are the same.
- Not two figures, from the least to the most: of a table of names the most is many times what is
  written. They are in the plan document.

## O11. The pages of the graph file, beside the budget

The budget is what the engine owns. The pages of the graph file come beside it: the system lends
them, and takes them back when it needs the room. Only `explain` says so. Who runs PageRank on
com-orkut in a budget of 150 MB sees the process at 623 MB. The plan of `run` says it before
(#1027):

```text
  machine   16 cores · 67 GB RAM (47 GB free) · 420 GB free on disk
  budget    180 MB memory (--memory)
  plan      in memory — the page cache can keep the graph: 47 GB free
  needs     peak 170 MB · no scratch · result 25 MB in com-orkut.eg
            beside the budget, up to 482 MB of pages of com-orkut.eg, which the
            system takes back when it needs them
```

- **The second line of `needs`** is there when the run reads the file through the system: in place,
  or in passes through the page cache. A run that reads around it, or on a graph in memory, has
  none.
- `up to`: the edges that the run reads. How many of them stay is for the system to say.
- `explain` has the line `beside` under `fits`, with the same words.
- Not a sum, `peak 652 MB`: in a container of 210 MB the run works too, and reads the file again.

**The end** has the words of today, when the process passed its budget:

```text
the process peaked at 623 MB resident: the run held 148 MB, within its 150 MB
budget; the rest are pages of com-orkut.eg that the system can drop
```

**`--json`:** the plan has `estimate.file_pages_bytes`, and the result `meta.run.file_pages_bytes`,
the pages of the file that the process held at its end. That one is absent where the system does not
say it, as `process_peak_bytes` is. The words are those above in Python too, where the plan is
printed.

```json
{
  "estimate": {
    "peak_memory_bytes": {
      "value": 168615556, "low": 132841832, "high": 168615556, "basis": "model"
    },
    "file_pages_bytes": {
      "value": 481611685, "low": 0, "high": 481611685, "basis": "model"
    }
  }
}
```

(`low` of the peak is an example.)

## O12. What a run needs that is decided at a count

`communities` counts on its way, and knows only then what it needs. `explain` says both figures. The
plan of `run` says the budget again: `needs     peak 1.0 GB`. In place of it (#1027):

```text
  needs     485 MB to count its first quotient graph, then at most 4.4 GB,
            its worst case · no scratch
```

- Where the budget holds the worst case, there is nothing to decide, and the line is `peak 4.4 GB at
  most · no scratch`.
- For the operation with one count: `2.1 GB to count the forward lists, then at most 9.0 GB`.
- The document has both already: `stages[].counting_bytes` and `stages[].bytes`.
  `estimate.peak_memory_bytes` stays: the budget is a true bound of the run.
- Not `485 MB … 4.4 GB`: a range reads as a doubt of ours, and the first figure is exact.

## O13. Why the edges stay on disk

`the graph is 0.6× the memory budget, and the state leaves 1.4 MB of it`: the budget does not decide
this. The pages of the file are not in it (O11). What decides is the memory that is free for them.
In place of it, for cit-patents under a limit of 194 MB (#1027):

```text
  budget    170 MB memory (--memory)
  plan      edges on disk, read as needed — the edges take 47.2 MB, and 25.1 MB
            are free for them
```

- The same words when the run reads in passes: `edges on disk, read in passes — the edges take
  482 MB, and 245 MB are free for them` (PageRank on com-orkut under 420 MB). `nothing is
  free for them` where the run leaves none.
- **A run that is decided at a count** can be on disk with much memory free, because its worst case
  does not fit the budget: `— its worst case, 4.4 GB, does not fit the budget`.
- The edges are those that the run reads. PageRank on a directed graph reads the lists of what comes
  in: 47.2 MB of 94.6 MB. Today the line `why` of `explain` says `the edges (94.6 MB)` and the
  warning `47.2 MB`; both say the second.
- In the document `regime.because` is `{"code": "too_small", "bytes": 25136901}`, the word that
  `read_mode_because` has for it, or `{"code": "worst_case", "bytes": 4389667134}`.
- An ingest keeps `the graph is 4.6× the memory budget`: there the budget decides.

## O14. A file that may be read again

The warning says as a fact how often the file is read. A run that holds less than its plan, or a
system that finds more room, reads it less often: this one was told `20 times`, and the disk gave 59
MB, once. And its figures do not add up: 47.2 less 25.1 is 22.1, and it asked for 39.1 MB more. In
place of it (#1027), the same run:

```text
! cit-patents.eg does not fit in memory beside this run: it may be read
  up to 20 times.

  The run holds up to 169 MB. The edges take 47.2 MB, and 25.1 MB are free for
  them: 22.1 MB are missing. 20 passes read up to 940 MB from the disk.

  Faster:
    with 40 MB more free on the machine, or in the container's limit:
                            the 22.1 MB, and 17.0 MB to be safe

  The run goes on. Ctrl-C stops it safely.
```

- **A fact:** what the edges take, what is free now, how many passes the run makes when it knows
  them. **`up to`:** what the run holds, and what the disk gives.
- **The sum can be checked:** 47.2 − 25.1 = 22.1, and 22.1 + 17.0 = 39.1, which is rounded up to 40
  MB.
- `to be safe`: under the limit of a container the system counts what is free only to about that
  much (P-23 of `docs/ux-contract.md`). Where nothing is added the way ends at `limit`, with no
  second line: `with 260 MB more free on the machine`.
- Where the passes are not known, as in k-core on com-livejournal under the same limit:
  `it may be read many times.` and `The run holds up to 135 MB. The edges take 152 MB, and 59.0 MB
  are free for them: 93.0 MB are missing.`
- The line `note` of a plan: `cit-patents.eg does not fit in memory beside this run: it may be read
  up to 20 times, 940 MB; with 40 MB more free, once`.
- In the document `missing_bytes` stays all that must be free, and `margin_bytes` says how much of
  it is to be safe. `passes` stays.
- Not the word `margin` on the screen: who reads it asks of what.

## O15. The steps of the memory, in `explain`

A person asks what more memory would give. The answer has steps, and between two of them nothing
changes. Two things move them, and one is not the budget: the budget is for the run, and what is
free beside it keeps the file (O11). PageRank on com-orkut (#1027):

```text
Plan for pagerank() on com-orkut.eg
  fits     peak 169 MB of 180 MB budget (--memory)
  plan     in memory — the page cache can keep the graph: 47 GB free
  memory   --memory 140MB  the smallest budget: 1 thread
           --memory 170MB  all 16 threads; a larger budget changes nothing
           482 MB free beside it: the file is read once, else up to 101 times
           together 660 MB, as the limit of a container; 47 GB are free now
```

- **Bytes and reads, no time** (ADR 0031).
- `else up to 101 times`: the passes of the plan. Where the passes are not known, `else many times`;
  for a run that reads the edges once the last two lines go, for more memory gives it nothing.
- **The last line is the one figure for a container,** whose limit holds the pages too: 169 + 482
  MB, rounded up. Its second half says on which step this run stands.
- For a run with a count the first two are `--memory 450MB  the least: it goes on if what it counts
  fits` and `--memory 4.4GB  its worst case; a larger budget changes nothing`.
- A budget that is refused has the lines too: they are what its ways rest on.
- In `run` it is not printed: a run that starts has its budget, and O14 says what is missing.

On com-friendster, the graph of the issue:

```text
  memory   --memory 2.4GB  the smallest budget: 1 thread
           --memory 2.5GB  all 16 threads; a larger budget changes nothing
           10.4 GB free beside it: the file is read once, else up to 101 times
           together 13 GB, as the limit of a container; 47 GB are free now
```

In the document, the same steps with their exact bytes:

```json
{
  "memory_steps": [
    {"budget_bytes": 132841832, "threads": 1, "beside_bytes": 0,
     "reads": {"low": 2, "high": 101}},
    {"budget_bytes": 168615556, "threads": 16, "beside_bytes": 0,
     "reads": {"low": 2, "high": 101}},
    {"budget_bytes": 168615556, "threads": 16, "beside_bytes": 481611685,
     "reads": {"low": 1, "high": 1}}
  ]
}
```

- Not a table of budgets with a column of reads: it would say that a larger `--memory` reads the
  file less often, which is not so. Two runs at 200 MB and at 2 GB read it alike.
- Not a curve: there is nothing between the steps.

## O16. `communities` that may need more than there is

Until #60 is in, the plan counts the worst case of the quotient graphs, which is many times what a
run holds: com-orkut is told `at most 4.4 GB`, and ends in 1 GB. In a container of 730 MB the
refusal of today says that figure and then offers 450 MB alone, so who reads it gives up. In place
of it (#1027):

```text
✗ Not enough memory for this step.

  communities needs at least 485 MB on 16 threads to count its first quotient
  graph: 412 MB for per-node state (3,072,441 nodes × 134 bytes), and 72.9 MB
  for buffers and the graph's indexes. The budget is 300 MB.

  What it needs then is known only by counting, twice on the way. It goes on
  each time that the count fits the budget. 4.4 GB is the worst case, not what
  it is expected to need.

  Ways forward:
    --memory 4.4GB          enough for sure: the worst case
    --memory 450MB          at least this; it goes on if what it counts fits
```

- **The second paragraph is the news:** what the figure is, that the run counts again, and when it
  goes on. `The edges stay on disk either way.` goes: it answers nothing here.
- `it goes on if what it counts fits`, not `it may be refused again once it has counted`: the same
  fact, said as what to hope for. The refusal at the count says its own.

**Where the worst case is more than there is,** the best try is all that is free, and it comes
first:

```text
  … 4.4 GB is the worst case, more than the 730 MB of this container, and not
  what it is expected to need.

  Ways forward:
    --memory 730MB          what is free now: the best try;
                            it goes on if what it counts fits
    --memory 450MB          at least this
```

Com-friendster is this case on a computer with 32 GB: it needs 8.3 GB to count, its worst case is
69.3 GB, and the issue reports a run that ended in 26 GB. Today the only way offered is `--memory
8.3GB`.

**The warning of a run that goes on** has the same words:

```text
! communities may need more than its budget, late in the run.

  It needs at least 959 MB, by what it has counted so far. It counts once more,
  and goes on if that fits the budget of 1.0 GB. 4.4 GB is the worst case.

  To be sure:
    --memory 4.4GB          enough, whatever it counts

  The run goes on. Ctrl-C stops it safely.
```

This run went on, and ended with 33 communities.

- `explain` has `485 MB of 1.0 GB budget (--memory) to count the first quotient graph, then 4.4 GB
  in the worst case: decided once it is counted, and again at the next quotient graphs`.
- The document does not change but for one way: `note.kind` is `free`, with `then` as today.
  `cause.at_most_bytes` is the worst case.
- In Python the same text with `communities()`, and `g.communities(memory="4.4GB")`.
- Not a guess of what a run will need, from graphs like it: no figure on this screen is a guess.

## O17. Weights that count as no link

`communities` adds its weights as whole numbers, so that every run gives the same groups. A weight
that is very small beside the sum of all rounds to 0 and joins nobody. The run counts them and says
nothing (#837). Three triangles that share no node, of payments of 1e20 in one and of 1 in the others:

```text
$ everygraph run communities three.eg
7 communities · modularity 0.000

community   nodes   rank
0               3      1
1               1      2
2               1      3
…

7 of 7 rows shown · weighted by w
not kept in three.eg: the next call computes it again
each node's community: --out communities.parquet
! 6 of 9 pairs count as no link: beside the others their weight rounds to 0.

  The groups are made without them: a node that has no other pair is alone.

  Ways forward:
    --no-weight             each edge counts as 1
```

- **A warning, since the groups are not those of the weights.** With exact fractions the best groups
  are the three triangles. It comes after the result, as that of a result that did not converge, also
  with `--out` and with `--json`.
- **`pairs`,** each once: the lists of an undirected graph have a pair at both of its ends.
- A pair whose weight is 0 in the table is not counted: the table says it.
- **In Python** a `RuntimeWarning` at the line of the call, so a script that shows no table hears it
  too. `meta["rounded_to_zero"]` has the number, as `--json` has, and 0 when each pair counts. A graph
  without weights has no such key.
- **`map` says the same,** when it makes the groups and when it goes on with those that it kept.
- `--no-weight` is the way that works on the graph as it is: here it gives the three triangles. Who
  needs the weights ingests a table with the logarithm of 1 + each, which gives the three too: a line for
  `communities` in `docs/api-sketch.md`, not for the warning. A cap does not go in: one of 1e18 changes
  nothing here, and one that is low enough is lower than most weights of a real table.
