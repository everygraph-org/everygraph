# Idea: the next operations, and which rows come first

`distances`, `reach` and `eigenvector` are not built (#440). This page sketches their names,
their parameters and what they print at the edges, which rows `--top N` shows for every operation, a result that is not kept, and four small
cases of a plan. A direction, not an obligation; most figures are invented. The numbers O1 to O8
are those that the issues cite.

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
  of nulls for each unknown one, and counts them. Issue #1024 builds it for `personalize=`.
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

  The plain copy of edges.csv.gz holds 680 kB in about 97,000 rows, more rows
  than the 41,000 its plan guessed. ingest needs 31.8 MB on 1 thread: 8.2 MB for
  the text blocks in flight, 14.1 MB for the memory outside the ledger and
  9.5 MB for the rest. The budget is 28.0 MB.

  Ways forward:
    --memory 32MB           the least it needs (1 thread)

Nothing was written.
```

When neither the bytes nor the rows are above the guess, the lead is `The plan was made again on
the plain copy of edges.csv.gz.`

## O8. A run on fewer threads than asked

An ingest that the budget keeps on fewer threads says so (`docs/ux-contract.md`, P-14). A run
says nothing: `run pagerank big.eg --memory 110MB --threads 16` works on 12 threads and nobody
knows why it is slow. The same words serve it: `12 of 16 · all 16 need 118 MB` on the plan's
`threads` line, and `ran on 12 of 16 threads: all 16 need 118 MB` under the result, on standard
error, only when the budget is the reason. Issue #837.

When another cause lowers the threads, the plan says both numbers and the cause: `1 of 16 · the
input is small`. The run says nothing.

## A result that is not kept, one computed again, and a copy without results

A calculation keeps its result in the graph's file, and the next call reads it from there. That
stays the default. Three options change it. A file under a checksum or shared by many must not
change because somebody asked a question; who doubts a result, or measures how long it takes,
wants it computed again; and who gives a graph away may not want to give their results with it.
Issue #1024.

```console
$ everygraph run pagerank transfers.eg --out pagerank.parquet --no-keep
✓ pagerank.parquet · 6.1 GB · 212,418,907 rows · 2 min 11 s
```

```console
$ everygraph run pagerank transfers.eg --recompute
…
10 of 212,418,907 rows shown
full result: transfers.eg · export with --out pagerank.parquet
```

- `--no-keep`, in Python `keep=False`: the result is neither read from the file nor written
  there. The file stays the same byte for byte, and the last line does not say `also kept in`.
  Under a table the line is `not kept in transfers.eg, as asked`.
- `--recompute`, in Python `recompute=True`: the result is computed although the file has it,
  and takes the place of the one that is there. Not `--force`, which says nothing of what it
  forces; not `--no-cache`, because the result is kept in the graph and is no cache.
- The two together are refused: `--no-keep` computes it anyway.
- Only an operation that keeps a result has them, and `run --help` lists them for those. It
  says of each operation whether its result is kept, and when it is not.

```console
$ everygraph compact transfers.eg --drop-results --out to-share.eg
✓ to-share.eg · 7.6 GB · the graph alone: 3 results left out · 38 s
```

- Without `--out` the file itself is replaced, once the copy is whole.
- What the graph was built with stays: the degrees and the lists of incoming edges are of the
  graph and not of a question.

## A result that leaves by its first rows only

`run communities web.eg --json` gives 10 rows, and nothing keeps the others. The document says
so where a program reads it, in the key `whole`: the rows of the whole result, one for each
node, and the command that writes them.

```json
"whole": {"rows": 875713, "command": "everygraph run communities web.eg --out communities.parquet"}
```

With `--out` it is `null`: the file has them.
