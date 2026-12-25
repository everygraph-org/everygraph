# Preview — two types of node in one table

**Decided on 2026-12-25** (#632, and the issue on identifier spaces that #569 asks for):
the ★ form of each choice; the rows are in [`../DECISIONS.md`](../DECISIONS.md). A table of
users and films has two types of node, and both often count from 1. Today user 1 and film 1
become one node, and nothing says it. This page draws the line that says how the nodes were
read, the option that keeps two types apart, and how a node of a type is named and shown.

The block marked **Today** was printed on 2026-12-25 by a build of 06dffe86f; the other
blocks are drawn, on the same four rows (sizes and times are invented). Every line fits 80
columns.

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
> ★ **A.** The rule, with the user's own column names; then the option, under its
> condition. *The wrong graph is seen before the run, by the person who knows the data;
> and nobody with a table of followers reads an advice.*

```text
  ids       integers
  nodes     one set: user 1 and film 1 are the same node
            if they are two types of node: --node-types user,film
  edges     undirected (the column names give no direction)
```

> **B.** A warning after the run, when an identifier is in both columns. *Shorter plans;
> but it comes after the work, and a graph of followers would warn each time.*
>
> **C.** A refusal until the user chooses. *Nothing goes wrong; but every plain edge list
> then needs an option.*

- The line is there only where it can matter: the names of the two columns are not a known
  pair of a direction (`from` and `to`, `source` and `target`), and the identifiers are
  integers or text. Two types never share a hexadecimal address or a UUID by chance.
- `1` is an example, not a value of the file; for text it is `user "a" and film "a"`. In a
  file with no header: `1 in column 1 and 1 in column 2 are the same node`, and
  `--node-types NAME,NAME` in the second line.
- The second line comes with the option. In Python it reads `node_types=("user", "film")`.
- The plan document has `detected.nodes`: `{"types": null, "columns": ["user", "film"]}`,
  and with the option `{"types": ["user", "film"], "columns": ["user", "film"]}`.

## K2. The option

> **K2 — how the user says that there are two types.**
> ★ **A.** `--node-types user,film`: a name for the nodes of the source column and one for
> those of the target column. *The names are needed anyway, to name a node and to show it;
> and it is the word that graph learning libraries use.*

```text
$ everygraph ingest ratings.csv --node-types user,film
ratings.csv | 40 B | 4 rows

  ids       integers
  nodes     two types: user and film
  edges     undirected (the column names give no direction)
            duplicates kept as events
  columns   user -> source | film -> target | ignored: stars
…
ok ratings.eg | 37.1 kB | 5 nodes | 4 edges | 78 ms
  nodes: 3 user, 2 film
```

```text
>>> g = eg.read("ratings.csv", node_types=("user", "film"))
>>> g
Graph ratings.eg · 5 nodes (3 user, 2 film) · 4 edges · undirected
```

> **B.** `--bipartite`, with the column names as the types. *A known word; but it says what
> the graph is, not what the identifiers mean, and it has no place for the names of a file
> with no header.*
>
> **C.** `--source-ids user --target-ids film`, as Neo4j's importer has `:START_ID(user)`.
> *Exact; two options where one is enough.*
>
> **D.** `--kinds`. *Shorter; but `kind` is already what a region of a map is, in tables
> that are about nodes too.*

- A file that declares two types needs no option: KONECT's first line `% bip` gives
  `nodes  two types: left and right (the first line of the file says bip)`. `--node-types`
  gives them better names.
- With two types no row is a self-loop, so the `edges` line does not speak of them.
- A type changes no calculation: PageRank and communities see five nodes, as they would
  with a prefix on each identifier. It is a part of the node's name (ADR 0038); a type with
  a meaning of its own, or with many values, is a column of the nodes.
- A name of a type has letters, digits, `_` and `-`. The same name twice is one set of
  nodes, which is the default: a usage error says so.

## K3. The name of a node

> **K3 — one node, in a call.**
> ★ **A.** `film:1` on the command line and in a file of identifiers, `("film", 1)` in
> Python. The type may be left out where only one type has that identifier. *Short, and
> never a guess: an identifier that two types have is refused with both.*

```text
$ everygraph run bfs ratings.eg film:1
$ everygraph run bfs ratings.eg 1
✗ ratings.eg has a user 1 and a film 1.

  Ways forward:
    everygraph run bfs ratings.eg user:1
    everygraph run bfs ratings.eg film:1

Nothing was changed. Exit status 2.
```

> **B.** The type always. *One rule; but `user:alice` where only `alice` exists is a word
> for nothing.*
>
> **C.** An option, `--node-type film 1`. *No new form of a name; but a file of sources
> needs one anyway.*

- A type that the graph does not have, or an identifier that the type does not have, is an
  unknown node, exit status 6, in the words of today: `✗ film:9 is not in ratings.eg.`
- `film:1` is split only in a graph with node types, at the first `:`, and only when what is
  before it is one of its types. In every other graph it is an identifier like any other.
- **What goes out can come back.** Wherever a table with a column `node` is accepted as a set
  of nodes (`--sources`, `--personalize`, a set in Python), its column `node_type` is read
  too when it is there. So a result that `--out` wrote names the same nodes when it is given
  back. Without that column, an identifier that two types have is refused as above.

## K4. The types in a result

> **K4 — a table that names nodes.**
> ★ **A.** Each column of identifiers has the column of its type before it: `node_type`
> before `node`. Only a graph with node types has them. *`node` keeps the values of the
> user's own column, so a join with the table of films works.*

```text
$ everygraph run bfs ratings.eg film:1
node_type    node    distance    parent_type    parent
film         1       0
user         1       1           film           1
user         3       1           film           1
film         2       2           user           1
user         2       3           film           2
```

> **B.** One text column, `film:1`. *One column; but it joins with nothing, and integers
> become text.*
>
> **C.** A column for each type, with nulls. *It shows the table's own names; but the
> columns of a result then change with the graph.*

- **One rule for every table:** a column of identifiers `X` comes after `X_type`, and
  `node` after `node_type`. So `parent_type` in `bfs`, `neighbor_type` in `neighbors()` and
  `common_neighbors()`, `source_type` and `target_type` in every table of edges, and the
  same in the tables of a path. A test over the registry and the queries fails for a column
  of identifiers with no type.
- The names are the engine's in a graph with node types, as `node` is in every graph. A
  column of the user's table that would be stored under one of them (`source_type`) is
  refused before the read, with its name and the way: another name for it. In a graph with
  no node types nothing changes.
- When one type has integers and the other text, `node` is text.
- `everygraph info` prints `nodes  5 | 3 user, 2 film`; its document has `node_types`, with
  the name, the nodes and the type of the identifiers of each.

## K5. The first rows of one type

"The ten best films" is the first question about such a graph, and `--top 10` mixes users
and films. A view of the films alone does not answer it: it has no edges.

> **K5 — the rows that `--top N` shows.**
> ★ **A.** `--top 10 --node-type film`, in Python `pr.top(10, node_type="film")`. It keeps
> the rows of one type and changes nothing in the calculation. *The word of the option that
> made the types, for one of them.*

```text
$ everygraph run pagerank ratings.eg --top 2 --node-type film
node_type    node    pagerank    rank
film         1       0.2459      1
film         2       0.2459      2
```

> **B.** `--top film:10`. *Shorter; but it looks like the name of a node.*
>
> **C.** Nothing: the whole result with `--out`, then a filter. *Nothing to build; but the
> first question needs a second tool.*

- `rank` counts the rows of that type. `--out` writes the same rows that are shown when
  `--top` is given, and every row when it is not, as today.
- It may be built after the rest. Until then the help of `--top` says that the rows mix the
  types.

---

### The choices, in short

| Choice | ★ Decided |
|---|---|
| K1 how the nodes were read | a `nodes` line in the plan, with the user's column names, and the option under its condition |
| K2 the option | `--node-types user,film`; `node_types=("user", "film")`; a file that says `bip` needs none |
| K3 the name of a node | `film:1`, `("film", 1)`; the type may be left out where only one has the identifier; a table with `node_type` and `node` is a set of nodes |
| K4 the types in a result | before each column of identifiers, the column of its type |
| K5 the first rows of one type | `--top 10 --node-type film` |
