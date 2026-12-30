# Idea: the next operations, and which rows come first

`distances`, `reach` and `eigenvector` are not built (#440). This page sketches their names,
their parameters and what they print at the edges, which rows `--top N` shows for every operation,
a result that is not kept, four small cases of a plan, what `degrees` counts in each direction,
and a word for the quality of `communities`. A direction, not an obligation; most figures are
invented. The numbers O1 to O11 are those that the issues cite.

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
write nothing to scratch. The plan says `up to 189 MB more, then 0 B of scratch`, a disk that
the run does not use. In place of it (#1027):

```text
  1  keep per-node state            memory  15.7 MB
     up to 189 MB more if the budget has room
```

With scratch the words stay: `up to 9.1 MB more, then 33.9 MB of scratch`.

## O6. A call that reads no edges

A call can find all that it needs in what its session keeps. The plan says `the edges (0 B) fit
the memory budget`, which is said of nothing. In place of it (#1027):

```text
  plan     in memory — it reads no edges
  …
  why      the lists it needs are kept from earlier calls
```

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

- `in_neighbors`, `out_neighbors`, `neighbors` for the three degrees. The word is clearer to who does
  not know graphs. But `degree` is the name in every other tool, in `g.top("degree")` and in the
  filters, and a kept loop adds 2 to it, which is no number of neighbours.
- `in_amount`, or the name of the weight column (`in_value`): the names would change with the data,
  and a weight column called `degree` would give a second `in_degree`.
- `in_strength`: the word of the papers, which no user of a table of payments knows.
- `payments`: the graph does not know what an edge is.

## O10. The dry run of a compressed input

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

## O11. `--quality`: better communities, or sooner

A person who wants good groups does not know how many iterations of Leiden that takes. So the
number goes, and a word says what you get (#455):

```text
$ everygraph run communities friends.eg --quality high
```

```python
g.communities(quality="high")
```

| Value | What you get | Today |
|---|---|---|
| `low` | sooner, a little less good | `--iterations 1` |
| `normal` | the default | `--iterations 3` |
| `high` | a little better, for about three times as long | `--iterations 10` |

The price is said before the run, by `explain` and by `--dry-run`:

```text
$ everygraph explain communities friends.eg --quality high
Plan for communities() on friends.eg
…
  1  keep per-node state                                memory  161 MB
  2  find communities, about 3 × the time of normal     memory  402 MB
     at most 250 passes
```

- `--precision full|low` has the same form. `--fast` stays what it is: sooner, and not repeatable.
- The result says it: `quality high` stands in its line and in `meta["parameters"]`, and
  `meta["iterations"]` still says how many iterations ran.
- A result of another quality has its own key, so none is given in place of another.
- `--iterations` leaves. The number behind a word can then change with what we measure, and no
  call has two answers to one question.

**Not taken:**

- `--thorough`, a flag, beside `--iterations`: a call can give both, and one of them must lose. It has
  no word for sooner either.
- `--effort high`: it says what the machine does, not what the person gets.
- `--quality best`: nobody can promise the best.
- `--iterations` alone with a word as its value: the number is still the name.
