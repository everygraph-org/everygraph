# Preview — two kinds of node in one table

**For the owner's eye** (#632, and the issue on identifier spaces that #569 asks for). A
table of users and films has two kinds of node, and both often count from 1. Today user 1
and film 1 become one node, and nothing says it. This page draws the line that says how the
nodes were read, the option that keeps two kinds apart, and how a node of a kind is named
and shown. Each choice draws two or three forms; the recommended one is first, marked ★.

The block marked **Today** was printed on 2026-12-25 by a build of 06dffe86f; the other
blocks are drawn, on the same four rows (sizes and times are invented). Every line fits 80 columns.

**Today:**

```text
$ everygraph ingest ratings.csv
ratings.csv | 40 B | 4 rows

  ids       integers
  edges     undirected (the column names give no direction)
            duplicates kept as events | self-loops dropped
  columns   user -> source | film -> target | ignored: stars
…
ok ratings.eg | 36.9 kB | 3 nodes | 2 edges | 77 ms
  dropped: 2 self-loops
```

The table has 3 users, 2 films and 4 ratings, so the right graph has 5 nodes and 4 edges.
A table `follower,followee` with the same rows is read rightly as 3 nodes: only the user
knows which of the two it is.

---

## K1. The line that says how the nodes were read

> **K1 — `nodes`, between `ids` and `edges`.**
> ★ **A.** The rule, with the user's own column names, and the option for the other
> reading. *The wrong graph is seen before the run, by the person who knows the data.*

```text
  ids       integers
  nodes     one set: user 1 and film 1 are the same node
            two kinds of node: --kinds user,film
  edges     undirected (the column names give no direction)
```

> **B.** A warning after the run, when an identifier is in both columns. *Shorter plans;
> but it comes after the work, and a graph of followers would warn each time.*
>
> **C.** A refusal until the user chooses. *Nothing goes wrong; but every plain edge list
> then needs an option.*

- The line is there only where it can matter: the names of the two columns are not a known
  pair of a direction (`from` and `to`, `source` and `target`), and the identifiers are
  integers or text. Two kinds never share a hexadecimal address or a UUID by chance.
- `1` is an example, not a value of the file; for text it is `user "a" and film "a"`. In a
  file with no header: `1 in column 1 and 1 in column 2 are the same node`.
- The second line comes with the option. In Python it reads `kinds=("user", "film")`.
- The plan document has `detected.nodes`: `{"kinds": null, "columns": ["user", "film"]}`,
  and with the option `{"kinds": ["user", "film"], "columns": ["user", "film"]}`.

## K2. The option

> **K2 — how the user says that there are two kinds.**
> ★ **A.** `--kinds user,film`: a name for the nodes of the source column and one for those
> of the target column. *The names are needed anyway, to name a node and to show it; and a
> word for any table, not only for a bipartite one.*

```text
$ everygraph ingest ratings.csv --kinds user,film
ratings.csv | 40 B | 4 rows

  ids       integers
  nodes     two kinds: user and film
  edges     undirected (the column names give no direction)
            duplicates kept as events
  columns   user -> source | film -> target | ignored: stars
…
ok ratings.eg | 37.1 kB | 5 nodes | 4 edges | 78 ms
  nodes: 3 user, 2 film
```

```text
>>> g = eg.read("ratings.csv", kinds=("user", "film"))
>>> g
Graph ratings.eg · 5 nodes (3 user, 2 film) · 4 edges · undirected
```

> **B.** `--bipartite`, with the column names as the kinds. *A known word; but it says what
> the graph is, not what the identifiers mean, and it has no place for the names of a file
> with no header.*
>
> **C.** `--source-ids user --target-ids film`, as Neo4j's importer has `:START_ID(user)`.
> *Exact; two options where one is enough.*

- A file that declares two kinds needs no option: KONECT's first line `% bip` gives
  `nodes  two kinds: left and right (the first line of the file says bip)`. `--kinds` gives
  them better names.
- With two kinds no row is a self-loop, so the `edges` line does not speak of them.
- A kind changes no calculation: PageRank and communities see five nodes, as they would
  with a prefix on each identifier. A type of node with a meaning of its own stays a column.
- A name of a kind has letters, digits, `_` and `-`. The same name twice is one set of
  nodes, which is the default: a usage error says so.

## K3. The name of a node

> **K3 — one node, in a call.**
> ★ **A.** `film:1` on the command line and in a file of identifiers, `("film", 1)` in
> Python. The kind may be left out where only one kind has that identifier. *Short, and
> never a guess: an identifier that two kinds have is refused with both.*

```text
$ everygraph run bfs ratings.eg film:1
$ everygraph run bfs ratings.eg 1
✗ ratings.eg has a user 1 and a film 1.

  Ways forward:
    everygraph run bfs ratings.eg user:1
    everygraph run bfs ratings.eg film:1

Nothing was changed. Exit status 2.
```

> **B.** The kind always. *One rule; but `user:alice` where only `alice` exists is a word
> for nothing.*
>
> **C.** An option, `--kind film 1`. *No new form of a name; but a file of sources needs one
> anyway.*

- A kind that the graph does not have, or an identifier that the kind does not have, is an
  unknown node, exit status 6, in the words of today: `✗ film:9 is not in ratings.eg.`
- `film:1` is split only in a graph with kinds, at the first `:`, and only when what is
  before it is one of its kinds. In every other graph it is an identifier like any other.

## K4. The kinds in a result

> **K4 — a table with one row per node.**
> ★ **A.** A column `kind` before `node`; only a graph with kinds has it. *`node` keeps the
> type and the values of the user's own column, so a join with the table of films works.*

```text
$ everygraph run pagerank ratings.eg --top 3
kind    node    pagerank    rank
film    1       0.2459      1
film    2       0.2459      2
user    1       0.2391      3
```

> **B.** One text column, `film:1`. *One column; but it joins with nothing, and integers
> become text.*
>
> **C.** A column for each kind, with nulls. *It shows the table's own names; but the
> columns of a result then change with the graph.*

- A table with one row per edge has `source_kind` before `source` and `target_kind` before
  `target`.
- When one kind has integers and the other text, `node` is text.
- `everygraph info` prints `nodes  5 | 3 user, 2 film`; its document has `kinds`, with the
  name, the nodes and the type of the identifiers of each.

---

### The choices, in short

| Choice | ★ Recommended |
|---|---|
| K1 how the nodes were read | a `nodes` line in the plan, with the user's column names and the option |
| K2 the option | `--kinds user,film`; `kinds=("user", "film")`; a file that says `bip` needs none |
| K3 the name of a node | `film:1`, `("film", 1)`; the kind may be left out where only one has the identifier |
| K4 the kinds in a result | a column `kind` before `node` |
