# Graph semantics: direction, self-loops, repeated edges, weights, time

What an edge file means, and what each operation computes from it. Every reader, the build, the
columns, the kernels, community detection, the queries and the views follow this document.
`oracle/` and `crates/everygraph-oracle` check them against it, with implementations of their own.

`docs/api-sketch.md` has the names and the signatures, `docs/ux-contract.md` the words on the
screen, `oracle/SEMANTICS.md` the cases where the reference libraries disagree. The rules S1 to
S6 are those of § 5.

Contents: 1 Terms · 2 Ingest · 3 The analytic graph · 4 Weights · 5 Self-loops in the
kernels · 6 What each operation does on each kind of graph · 7 Refusals · 8 What the oracle
checks · 9 Not built · 10 Decided here.

---

## 1. Terms

| Term | Meaning |
|---|---|
| **row** | One record of the input: a source, a target and optional columns. |
| **event** | A row that became a stored edge. `g.num_edges` counts events. |
| **pair** | On a directed graph, an ordered pair `(u, v)`; on an undirected graph, an unordered pair `{u, v}` (the rows `a,b` and `b,a` are the same pair). A **loop** is the pair of a node with itself. |
| **multiplicity** `mult(p)` | The number of events of pair `p`. |
| **analytic graph** | What the kernels see: one entry per pair, with its multiplicity and aggregated columns (§ 3). Every kernel runs on it; none sees events one by one except `num_edges`, `edges()`, the event counts of `c.table()` and the time filters. |
| **undirected projection** | Of a directed graph: the pair `{u, v}` is present when `(u, v)` or `(v, u)` is, and aggregates the events of both directions. Of an undirected graph: the graph itself. |
| **kept loop** | A loop of a graph read with `self_loops="keep"`. Repeated loop rows of one node are one pair, like any repeated pair. |
| **N(v)** | The neighbours of `v` in the analytic graph; it contains `v` itself exactly when `v` has a kept loop. **N'(v)** = N(v) \ {v}. On a directed graph N⁺(v) and N⁻(v) are the out- and in-neighbours, N(v) the neighbours in the undirected projection. |

## 2. Ingest

### 2.1 The options

The public options are those of `docs/api-sketch.md` § 3.1 (`eg.read`, `eg.from_edges`)
and § 5.2 (`everygraph ingest`). The values that the plan and the summary print are the
enumerations of `docs/ux-contract.md` § 3.6 (`detected.edges`).

<!-- check: options -->
| Option | Values | Default | Printed in the plan's `edges` line and in `detected.edges` |
|---|---|---|---|
| `directed=` / `--directed`, `--undirected` | `True`, `False`, `None` | `None`: inferred (§ 2.2) | `directed`, `undirected`; `directed_from`: `caller`, `comment`, `column names`, `default` |
| `self_loops=` / `--self-loops` | `"drop"`, `"keep"` | `"drop"` | `self-loops dropped`, `self-loops kept` — values `dropped`, `kept` |
| `duplicates=` / `--duplicates` | `"events"`, `"collapse"`, `"sum"` | `"events"` | `duplicates kept as events`, `duplicates collapsed`, `duplicates summed` — values `kept as events`, `collapsed`, `summed` |
<!-- /check: options -->

`weight=` and `time=` name the weight and time columns (§ 2.6). A column of a text or a table
is asked for by its name in the header, or by its position from 1; a name that is a number
wins. A column without a name is `column 3`, and so is one whose name has more than 512 bytes.

**A name that may mean two columns is none of them.** A name is that of the column that has it
letter by letter, else of the one that has it in another case. Where two have it, the table is refused
with their positions, and a position says which one is read. This holds also for a name that no one
asked for: that of the ends (§ 2.3) and that of the identifiers in a table of nodes. Two columns of one
name that nothing looks for are no reason to refuse.

A weight and a time may also be the name of a folder on the path of a Parquet file, `w=2`: its position
comes after those of the columns. Where a column and a folder have the name, they are two that it may
mean. No other column is the name of a folder, so of an end and an identifier it means the column.

**In a table of several files** a column is found once, in the first file, and in each other file it
is the column of that name, wherever it is there: also where it was asked for by its position. A name in
another case is that name where no other column of the two files has it so. A file without the name is
refused. Where the first file has no name for the column, or has two of that name, the column is at the
same position in each file, asked for or not, and a file with another name there is refused.

The options are not in the graph's identity, which keys the stored results; what they make of
the input is (`eg-container.md` § 6): the number of nodes, the direction, the pairs with the
kept loops, and the multiplicity of each pair. So the same rows read with `"events"` and with
`"sum"` are one graph (§ 2.4), and with `"collapse"` another when a pair repeats. The weight and
time columns are outside the identity: a result that reads one names the column and its digest.

### 2.2 Direction

The caller gives it. When `directed=None`, the first of these that speaks decides:

1. a comment at the head of a text file (§ 2.3): `# Directed graph` or `# Undirected graph`
   (SNAP), or `% asym` or `% sym` on the first line (KONECT);
2. the names of the source and target columns: the graph is directed if they are a pair of the
   list below, in this order and in any case;
3. else the graph is undirected.

| Source | Target | |
|---|---|---|
| `from` | `to` | |
| `source` | `target` | |
| `src` | `dst` | |
| `sender` | `receiver` | |
| `payer` | `payee` | |
| `buyer` | `seller` | The money goes so |
| `citing` | `cited` | |
| `origin` | `destination` | |
| `follower` | `followed` | |
| `caller` | `callee` | |
| `parent` | `child` | |

A name of the first three pairs may go on after a blank, `_`, `-` or `.`, both in the same way:
`from_account` and `to_account`. The same list finds the two columns and the header (§ 2.3). Before
all of them come `:START_ID` and `:END_ID`, the ends of an edge in the headers of `neo4j-admin`,
alone or after a name (`buyer:START_ID(User)`).

The summary says which and why, with the option for the opposite unless the caller gave the
direction: `directed (from the comment # Directed graph; to change: --undirected)`, `directed (from
the column names; …)`, `undirected (nothing says a direction; to change: --directed)`. The graph
keeps this, and says it wherever it is shown (`docs/ux-contract.md` § 3.2).
`eg.from_edges` defaults to `directed=False` and `eg.from_scipy` to "directed unless the matrix
is symmetric" (`docs/api-sketch.md` § 3.1).

### 2.3 Order of the treatments, and the node set

Each row goes through these steps, in this order, and lands in exactly one outcome:

1. **Read.** A row that cannot be read (another number of fields than the header or the
   first row, a value not of its column's type) is **rejected**. The input is read to its
   end, and then the ingest stops with `InvalidInput` (exit status 3); with
   `skip_invalid=True` / `--skip-invalid` the rejected rows are left out and counted. Where
   every row is rejected it stops all the same: no graph is made of none of the rows.
2. **Self-loops.** A row whose source equals its target is a loop row. With
   `self_loops="drop"` it is dropped and counted; with `"keep"` it goes on to step 3
   like any row. Loops are treated before duplicates: a dropped loop row is never also
   counted as a duplicate.
3. **Duplicates.** A row whose pair (§ 1) was already seen in an earlier row is a
   repeated row. `"events"`: stored as its own event. `"collapse"`: dropped and counted;
   the pair keeps its first row in input order. `"sum"`: merged into the pair's one
   edge (§ 2.4) and counted.
4. **Stored** as an event.

**Input order** is the order of the rows in the file, the files of a folder or a pattern in the
order of their paths, row groups of a Parquet file in file order. It decides which row `collapse` keeps and breaks
ties in the storage order (§ 2.5); it never depends on threads or the budget.

**Nodes.** Every identifier that appears in a row that was read (steps 2–4) is a node, including
one whose only rows were dropped loops: it is then an isolate, counted in the report. *The node
set does not change with an option that is about edges, and no identifier that the user gave
disappears without being counted.*

**A table of nodes** (`nodes=` / `--nodes`) adds the identifiers of one of its columns. Each is a
node, also when no row of the edges has it, and a repeated one is one node. Its rows come before
those of the edges, so where the order is `first-appearance` its nodes are the first of the graph.
A row with a null or an empty identifier is rejected, as in step 1.

**A file of nodes** for a calculation is a list of one's own or what a pipe wrote (`docs/api-sketch.md`
§ 2.2). A known limit: no sign tells the two apart in a table of more than one column between tabs, each
of whose backslashes begins `\\`, `\t`, `\n`, `\r` or `\x80` to `\xff`, which is a byte that is not UTF-8.
It is read as what a pipe wrote: `e\\f` is the node `e\f`, with nothing said, where the graph has no node
`e\\f`. With both in the graph the call stops. A CSV file names each node as it is written.

**Graph order** is the order of the dense node ids at the build, and of `g.nodes()`
(`docs/api-sketch.md` § 2.2, ADR 0008). Integers are in the order of their values (`sorted-key`).
Every other kind of identifier is in the order in which the input first names it
(`first-appearance`).

**The source and the target column** are the ones asked for, by name or by position from 1.

- When neither is asked for, they are the first pair of the list of § 2.2 that the names hold, the
  whole names before those that go on; else the first two, as § 2.3 says where one has no name ("A column
  without a name"). In a table without a header every column counts. An end that is found by its name,
  where another column has the same, is refused (§ 2.1): `from,to,to` does not say its target.
- A column asked for in another role (the weight, the time, the edge type, one to keep) is left
  out of these: with `user,time,item`, `--time time` reads `user` and `item`.
- When only one of the two is asked for, the other is its counterpart in the pair of names that
  holds it, else in the pair that there is, whichever of the two was asked for. With the header
  `id,source,target`, `--source source` reads `target` as the target, and so does `--source id`;
  `--source target` reads `source`. With `from,to,source,target`, `--source source` reads
  `target`. With `a,b`, `--source b` reads `a`.
- One column asked for as both is refused with `InvalidInput`, because every row would be a
  self-loop, and so is a table whose other roles leave fewer than two columns.

A text and a table follow one rule. A header with `:ID` and without `:START_ID` and `:END_ID` is that
of a table of nodes, in which no edge is read unless an end is asked for.

**Two types of node.** By default the source and the target are one set of nodes: the same
identifier in the two columns is one node. `node_types=("user", "film")` / `--node-types user,film`
names the nodes of the source and those of the target, and then each type has a set of its own
(`eg-ids.md` § 1): user 1 and film 1 are two nodes, and no row is a self-loop. Where both names are
those of columns, in any case, and neither end is asked for, these two columns are the ends, in the
order of the names; but where the header says the opposite direction, the edges and the types go in
that one. A type with the name of a column of another role, the other end, the weight or the time, is refused.
So is one with the name of a column that is no end, where its own end was not asked for: with the columns
`film`, `user` and `day`, `--node-types movie,day` may mean the types `movie` and `user`, or users of the
type `day`. The options of the refusal give the one or the other: `--node-types movie,user`, or `--source
film --target user`. A column that the folders of a Parquet table give is no end, so `--node-types film,day`
is refused too where `day` is one. The nodes of the source come first in
graph order. Each type has its own kind of identifier, chosen from its column
alone. The rest of this document does not depend on it: a type changes no calculation. The first
line `% bip` of a KONECT file says that its columns are two types: they are `left` and `right`,
where the caller gives no names. So does a header of `neo4j-admin` that gives the ends two groups of
identifiers, `:START_ID(User)` and `:END_ID(Film)`: the types have the names of the groups. An end
without a group, or whose group cannot be the name of a type, is of the type `START_ID` or `END_ID`.
One group for both, or none, is one set. A table of nodes does not say the type of each, so it is
refused beside types of node.

**The type of each row.** `source_type=` and `target_type=` / `--source-type` and `--target-type`
name two columns that give the type of the source and that of the target of each row. Without the
options they are the columns `X_type` right before the column `X` of each end, in any case, where both
are there, neither has another role and `node_types=` is not given.

- The types of the graph are the values of the two columns, in the order of their bytes, and this is
  also the order of the sets of nodes. So a graph of two types that `node_types=` gave in another
  order comes back from its export with the same edges, and its nodes in this order.
- One value in both columns is one type. An edge is a self-loop where both ends have one type and
  one identifier.
- The identifiers of the two columns are read as those of one set are: as integers where all of them
  are integers, else as text.
- A value that is empty or cannot be the name of a type (`docs/api-sketch.md` § 2.2) makes its row
  invalid (§ 2.3). A table with more than 64 types is refused.

`types=False` / `--no-types` reads the nodes as one set, whatever the file says of their types: by such
columns, by the groups of a header of `neo4j-admin`, or by the first line `% bip`. A name that two types
have is then one node. It is refused beside an option that names the types.

**The lines of a text file.** The head of the file is its empty lines and its comments, the
lines that start with `#` or `%` after any blanks, up to the header or the first row. After
it every line that is not empty is a row, also one that starts with `#`. The comments are
counted (§ 2.8); `comments=False` / `--no-comments` reads them as rows.

**The header.** The caller says whether there is one (`header=` / `--header yes`, `no`). Else the
first of these cases that holds decides what the first line is, by the first 100 lines:

| | The first line | It is | Known by |
|---|---|---|---|
| 1 | has `weight`, `time`, a name of the first three pairs of § 2.2, `:START_ID`, `:END_ID`, `:ID`, a whole pair of that list, or `Unnamed: 0`, as pandas calls a blank cell; or a column is asked for by its name, and a field of the line is not a number, or its fields are exactly the names asked for | a header | its words |
| 2 | has a figure, a number, a date or an amount, and no word | a row | its words |
| 3 | is the only line, or has a quote out of its place, or a figure at an end, the source or the target | a row | a guess |
| 4 | has in a column the one mark, or an arrow, that every line has there, as `anna -> bruno` | a row | its words |
| | has at an end what an end of another line is, or a part of a list there | a row | a guess |
| 5 | has a word over a column of figures; or, where it has no figure, no mark where every other line has an arrow, or no digit where every other line has one at an end | a header | its words; a guess when it has a figure too, as the year in `who;whom;amount;2025`, and by the digits alone, since `EGFR,MYC` over `TP53,BRCA1` may be a row |
| 6 | has a digit at an end where that end of another line has one (`user1`), and no empty end | a row | a guess |
| 7 | has a figure | a row | a guess |
| 8 | is words over words | a header where a mark separates the fields, which is what a program writes, or where it has no value at an end or in a column where every other line has one, or no digit in a column where two other lines or more, and each of them, have one; a row where blanks separate them, which is what a person writes | a guess |

A figure is a number, with an exponent too (`1e5`), or hexadecimal after `0x`, a date, a time of the
day, a share (`5%`), an amount of money, or digits with marks between them (`10.0.0.1`). A mark is text
without a letter, a digit or a picture: a name of emoji alone is a name. What a program writes for a
value that is missing (`NA`, `null`, `-`, `n.d.`) is no word. The
summary always says what the first line was taken for, and after a guess the option for the
opposite. The only line of a file has a rule of its own, among the files refused below. The line is a
header too where it has both names of `node_types=`, and these are no numbers. Under a first line `% bip`
it is one only by its words, since KONECT writes none. A guess that it is a row gives way, to a guess,
where an end has no value in any line below it, or where a rule is drawn under it: a header then. The
note after a guess is there only where the opposite gives a graph too, with the same two ends: `--header
yes` leaves no row of a table of one row. Of a line with more than 128 fields only the first 128 are looked
at for a figure or a name; a field after them is a word where it has no digit.

**A rule.** Programs that print a table draw a line under the names: `---------- ----------`,
`-----+-----`, `|---|:---:|`. A line that has two marks that draw a line side by side (`-`, `=`, `_`,
`~`, `*`, `+` or a character of the box drawing of Unicode), and nothing but such marks, the separator,
`|`, `:` and blanks, is no row, where one of the first 100 lines is so. Every such line of the file is then
passed over and counted, and the end of the ingest says how many. A line with one in quotes is a row, and
so is `-,-`. So are the lines of a table of such marks, as the strands `++,--` and `--,++` of DNA: two that
differ, one of which has no more than two marks in a cell.

**Before the table.** `skip_lines=` / `--skip-lines N` passes over the first N lines, whatever they
hold. A title is no header and no row, and the file is refused where the first line may be one:

- it has one name for several columns, the first (`Payments,,` over names), or leaves two or more without
  one, beside that of the first column, and a later line has a value in every column and may name them;
- it is words, one fewer than the next line has fields or as many, no word of it is a name (case 1), and
  the next line surely names the columns: by its words, by a blank first cell over names
  (`,from,to`), or, for as many words, by a whole pair of names (`Our friends` over `from to`) or by words
  over figures at both ends.

The options are the N that reads what is below it, and the line as the names of the columns or as an
edge, where the first lines are a table so. The same options are looked for where a file is no table as it
was asked for. Each of its first 40 lines, whatever it looks like, may be the first of the table. The
options start with the line that leaves out the fewest rows. Where nothing says what that line is there are
two, one with it as the names and one with it as an edge, and then those of the next line that may be the
first. With `skip_invalid=True` no row that is not valid would refuse
the file, and the title would be the one edge of it: so a file whose first line alone has its form, above
more than two rows of another, is refused then too.

A line `sep=;`, which Excel writes for itself, says the separator and is no row.
A first line of tabs alone is an empty line. It may be an empty row that a spreadsheet has above its
table, or the names of columns that are all blank, and no sign tells the two apart. The next line is then
the first: of names over names (`anna<tab>bruno`) it is taken for the header, which is a guess, and the
summary has the option for the opposite.

**A column without a name.** Programs leave out the name of the column that names the rows, a mark may
end each row and not the names, and a person leaves a cell of the header blank or writes a title. The
same bytes may be of two of these, and are then of two graphs. So a column without a name is never made
an end of the edges, nor passed over, by a guess. An end is read with nothing said only where a name of §
2.2 or an option says it, or where the first 100 lines leave one answer (`text/layout/`). An answer
is left out by a mark that a program or the text itself writes, never because another is more likely. In
one form alone, where of two answers one is much more common and the other is seldom, the table is read
by the common one, with a warning that has the command of the other (`row-numbers`, `docs/ux-contract.md`
§ 6.2): the numbered rows below. In every other the table is refused, with an option for each answer that
is left. The option says each column by its name, or by its position where the name is of two columns, is a
number or is longer than 512 bytes; and all by their positions where one of them has no name. It keeps
what the names say of the weight, the time and the direction. A pair of names of § 2.2, or the columns
that the caller asks for, decide before all of this: `,source,target,amount` has its two ends whatever its
first column holds.

**An option is tried on the first lines before it is offered,** in this refusal and in every other: the
file read with it is that table, gives a graph, and leaves nothing open. Where rows of it are not valid the
option has `--skip-invalid`, and its words say how many it leaves out: `1 of the first 9 rows is not valid,
and left out`, or `1 of the 300 rows` where the whole file was read. Where no row is valid, or the call has
that option already, it is not offered. Of a file in Parquet with more rows after the first it is, and its
words say `the first 20,000 rows have no edge, and are left out`. An option
that passes over lines above the table names the line where the table starts.

Where the first line has a name or a blank for each column, a column without a name is passed over only
in the three forms of a closed list, which are the first three rows of the table. Nothing else that a
column holds is a reason, under a name or without one: codes with a point (`250.00`), dates, numbers with
a fraction and whole numbers in any order are nodes in real tables of pairs. So the index of a table that
was sorted, or whose rows were chosen, before `to_csv()` wrote it, and an index of times, are refused
with the pair after the first column as the first option. A column that has a name is never passed over
in silence, and what such an end is, is the question of the next rule.

**An end that only its place says.** Where no pair of names of § 2.2 and no option says an end, it is
one of the first two columns that are left. Such a column may be no end where one value of it in the
first 100 lines is a number that is no whole one or a date, where it is the type of the column beside it
(`user_type` of `user`), or where its name, in any case, is one of `id`, `index`, `weight`, `score`,
`rating`, `amount`, `price`, `quantity`, `count`, `time`, `timestamp`, `date`, `datetime`, `year`. What
is such a number or a date is what the readers of the weights and of the times take: `0.5`, `1e-05`,
`inf`, `1/2/2020`, `3 Jan 2020`; and a time of the day (`10:30`), a share (`5%`) and a bound (`<2e-16`) are
as they are. A column whose every value is a mark alone or stands for no value has the same sign.
A cell that stands for no value, empty or `NA`, says nothing beside another value. A number of letters
and digits alone may be a name, as the hash `12e4567` is: it counts only where every value of the column
is a number or a date. One with a point, a comma, a sign or a blank counts whatever is beside it, as
`1.2e-15` beside `low` does, and so does `Inf`. Three capitals before or after a whole number are an
amount where they are a code of ISO 4217: `EUR 5` is one, and `CSE 101` is a name. No sign tells a part
number of the form of a date (`01-02-0345`) from a date, nor a name `Inf` from a number. The table is
then refused, with an option for each answer: the first two columns that have no such sign, and the first
two of all (`user,score,item` over `5,0.5,a`: `--source user --target item`, or `--source user --target
score`). Where both of the first two have such a sign, as codes with a point do, that pair is the first
option. A table whose only columns are these two is read, and its summary has them; a column that has
values and no name is another one, also after the two (`user,score,` over `5,0.5,a`). In Parquet the
names are the same signs, and a type that no identifier has is one: that column is in no option. A column
with another name and with integers or text is an end by its place, and the line `columns` of the summary
says which are the ends and how to choose others. A known limit: a word between the two nodes has no
sign. The relation of `a pp b` (SIF of Cytoscape) and of `<a> <knows> <b> .` (N-Triples) is read as the
target; `--source 1 --target 3` reads the nodes.

**A mark between the two nodes**, as people print an edge. An arrow has a head, `->`, `=>`, `→`, `>`,
`<-` or `<->`, or is a line of two dashes or a long one, `--`, `–`. Where no name and no option says the
ends, and each of the first lines has an arrow, the table is refused:

- **The arrow is a column by itself** between two others, wherever that is (`0 -> 1`, `10:30 anna ->
  bruno`), and one arrow may be another in another line. The first option is the two columns beside it.
  A comparison is no arrow: `<`, `>`, `<=` or `>=` with a number after it in every line and not before it,
  as in `TP53 d1 < 0.05`.
- **The arrow is in a text** (`Anna Rossi -> Bruno Verdi`, `0->1 5`), so that no two columns are surely the
  nodes. The refusal has what to write in its place: the mark that separates the fields, or one that no
  line has where blanks do, if only two names are around the arrow (a name of more than one word has a
  letter in each); between quotes, the mark with a quote on each side of it; and a blank where the arrow is
  in a word between blanks. Where some of the cells have quotes and others none, no one change does it,
  and the way is to write the two nodes in two columns. `--`, `>`, `<` and the long line are in names too
  (`Home > Kitchen`): between commas, semicolons, `|` or tabs they count only where the column beside has
  no nodes, `0.15,anna > bruno`.

An option has `--directed` where the arrow has a head to the right alone in every line: `<->`, `<-` and `--`
say no direction, nor do arrows of two directions. Where the change makes an edge of the first line, or
leaves it with one name fewer than there are columns, the option says so with `--header no`, after
`--skip-lines 1` for the latter. Where a colon, a semicolon or a comma ends every value beside the arrow,
as the `:` of `a.80 > b.443: Flags`, the way is to take that mark off: `b.443:` and `b.443` are two nodes.
Between commas, semicolons, `|` or tabs an arrow in the text of a column that is no end (`1,2,anna ->
bruno`) is said in the summary, beside the columns that are ignored: `column 3 (each value has ->)`. An
arrow that a line does not have (`a->b 5` over `c 6`) says nothing.

| The first line | The column without a name | Where |
|---|---|---|
| has a name or a blank for each column: an empty cell, or `Unnamed: 0`, as pandas calls one when it writes the table again | numbers the rows, and is passed over | it is the first column, and its whole numbers count by one from 0 or 1, as `to_csv()` of pandas writes its index |
| | names the rows, and is passed over | it is the first column, and R wrote it (`write.csv()`): an empty name, every name and every value of it in quotes, and no two values the same |
| | has no value, and is passed over | no first row has a value in it, wherever it is |
| | is an end | it is one of the first two columns that are left after those three forms, and these two are the only ones left: `Unnamed: 0,friend` over names, `Unnamed: 0,icd_b` over codes. Where two are left only with a first column of the first two forms, the table is refused with that one pair |
| | is an end, or is none: refused | it is one of the first two columns that are left, and another column is left. Its place and its values do not matter: `who,,whom` over `anna,3,bruno` or over `anna,0.5,bruno`; `Diagnoses,,patients` over `250.00,401.9,12`; `,who,whom` over names of rows, over dates, or over whole numbers that do not count; `Unnamed: 0.1,Unnamed: 0,who,whom`, whose second column is not the first; an index of two levels; `,Unnamed: 0,friend` over `3,anna,bruno` |
| has one name fewer than each row has fields | is the first, and has the name of each row | the first fields count up by one from 0 or 1 over two rows or more; or no two are the same, as `read.table` of R asks; or a program wrote the names. Where it did not write the names of the rows too, no end is then one that says how much or when (the rule above), and none is empty in every row, but where the rows count; nor is one of the first two columns after it in question by the rule above where a mark ends each row and not the first line, and the columns in question have names: `name,friend,note` over `r1,anna,0.5,` |
| | is the last | a mark ends each row, with not even `""` after it: this alone is read. Or its name is missing, which is never read, since a weight would be left out in silence. It is not missing where a program wrote the names of the rows too |
| | is none: the first line is a title | no program wrote the names, no word of it is a name (case 1 above), no mark ends each row, and it is not so that the rows count and only the ends after their numbers are alike |

The first two columns that are left are the ends. Where one of them has no name, or may have no nodes by
the rule above, it is in question, and so is every such column up to the second one that is surely an end.
There is an answer for none of these, for each one and for each two of them as an end; the others have no
nodes, and the ends are the first two columns that are left. The first answer is the one with the fewest
of these, or the first two columns that have a name where both have a sign of the rule above, since two
ends that are alike are a sign for one another; the second is that of the first two columns. A refusal
shows four options and says how many more tables there are. Where more than eight columns are in question
there is no option. The condition of each names every column in question that it counts on, the ones that
are ends and the ones before its last end that are none, also a first column that the list passes over:
`if column 3 has nodes and column 2 has none`, and `if column 1 numbers or names the rows` where the
first column alone is passed over. So an option whose condition is true gives the graph:
`,user,score,item` over `7,5,0.5,a` has `if columns 1 and 3 have no nodes`, `if column 1 has nodes`, and
`if column 3 has nodes and column 1 has none`.

The pair may be in no option: the last way is always to name the two columns of an edge with `--source`
and `--target`. Of the values of a column after the 128th nothing is known: it has nodes there unless its
name says otherwise. Where only their places say the ends, a column without a name that was passed over for
no value must be empty in every row: a later row with a value there, or after the mark that ends each
row, is not valid. The refusal has no option that leaves such rows out, and its options are the places of
the two ends that were found, `--source 1 --target 3`, and those of others: the ends are then said, and
the column is not looked at. One name alone among two blank cells or more is a title. A first line that
has one name fewer may have a blank cell or a column in question too: the answers are then those of each
way in which its names may lie, first the table that is the same in both, then the others in turn, and
the condition says both, `if the first field of each row is its name and column 3 has no nodes`.

A program wrote the names where each is in quotes and so is each first field, as `write.table` of R has
them, or where every line is as long as the first, which starts with blanks: `to_string()` of pandas and
`print()` of R align the columns so. It wrote the names of the rows too where the first fields count, or
the two ends after them are alike; and R, whose signs are the quotes, has no two rows of one name. Two
ends are alike where both have integers, or both have text. `My network` over `1 2 5`, `2 3 4` may be a
title. `from,to` over `1,anna,5`, and `"from","to"` over `"anna","bruno",5`, may lack the name of a
weight. Without names pandas numbers the columns, `0 1`, which is such a first line where the rows count
from 0. A first line that has `Unnamed: 0` is a header (case 1 above).

**The numbered rows.** R writes them without a sign with `write.table(quote=FALSE)`: `who whom` over
`1 anna bruno`, `2 bruno carla`. The first fields count, the two ends after them are alike, no mark ends
each row, and it is not so that the line may be a title and the first two columns are alike too. The first
column is then taken for the numbers of the rows. The last name may be missing all the same, as that of
the times is in `source,target` over `1,2,1217567877`, `2,3,1217567878`: so the read warns of it, with the
command that reads the first two columns as the ends, but where both answers are one table, as they are
with `source=2, target=3`. An end of the numbered rows with a value that says how much or when (the rule
above) leaves the other answer alone, which is refused as every other: `source,target` over
`1,anna,3 Jan 2020`.

That two ends are alike is a sign of a first line with one name fewer, and only where one type of node
is at both ends. In a table of two types (`node_types=`, § 2.2, or a first line `% bip`) it says nothing,
for an answer or against one. An option gives the types again where its pair has them in the other order:
`,film,seats` over `anna,Alien,2`, with the types `film,user`, has the pair of columns 1 and 2 with
`user,film`.

In Parquet the rule is the same. No value is read before the plan, so no form of the list is seen
there, and a type is none: a column without a name is an end where two columns are all that is left,
and the file is refused where one is before an end. A pair of integers and text is a graph only of two
types of node, and a pair with a type that no identifier has is none: it has no option. Where no answer
can be a graph by its types, the file is refused for the types of the first answer, as it is without its
columns that have no name: `Unnamed: 0`, `who`, `score` of numbers with a fraction, `whom` is refused for
the type of `score`.

**The fields of a line** are separated by the mark that the caller gives (`separator=` / `--separator`:
a character, `tab` or `space`), else by the one of tab, comma, semicolon and `|` that can separate them:
it gives more than half of the first lines two fields or more, and none of the first two ends inside a
bracket that is closed after it, or inside a text in quotes that starts after a blank (`anna bruno
"hello, world"`). Where every line has a tab right after another mark, and no such mark without one, the
tab is a blank of that mark (`1,<tab>2`). Where none can, they are separated by runs of blanks, and then
those at the ends of a line are no field. Where blanks are inside brackets too, the file is refused:
`(1, 2)`, as Python prints a pair, `Boston (MA, USA),Portland (OR, USA)`. So is one where a mark is
inside brackets or quotes and outside them too, `Acme "Foo, Bar" Inc,Beta`; it has the option of the
blanks where these can separate the columns. And so is a file where the first word of every line after
the first ends with `:`: `0: 1` may be an edge by the colon, `0: 1 2` a node and its neighbours, and
`Dr: anna` a name. The refusal has the colon, the mark that would be taken, and what to do with a list.
A file whose first line is one of KONECT (`% sym`, `% asym`, `% bip`) is separated by blanks and tabs,
whatever else it holds.

Where two marks or more can, or a mark and blanks, one is taken only by a sign, and else the file
is refused, with every one of them: a refusal costs one more command, and the wrong mark makes a
wrong graph with nothing said. A sign decides when it holds for one mark alone. The strong ones are
looked at first:

1. The first line names both ends by it: a whole pair of case 1 (`from,to,note`), or the two names
   that `source=` and `target=` ask for.
2. It is a tab, and every one of the first lines has as many fields, or the first line one fewer:
   text has few tabs. Not where
   each has another mark before its first tab: `Verdi, Inc.,<tab>Bianchi` may be three columns.
3. It is blanks, against the comma alone, and in every line both ends are integers and another
   field follows: `1 2 a,b`. Where a line has only digits before its first comma, this is a weak
   sign: `333 123 4567,347 765 4321` may be two phone numbers. Against `;` and `|` it is a reason
   to refuse.
4. It is no comma, every comma is in a number or an amount by it (`$2,603.50`), or between quotes, and
   none is in one of the two ends, but that of an integer with a fraction of zeros (`10,0`):
   `anna;bruno;1,50`. `1,5;2,5` shows nothing.

The weak ones decide only where no mark has a strong one:

5. It is the only mark in the first line, and more than half of the lines have as many fields by it
   as the first: `Payer;Payee;Note` over notes with commas. It does not count where the first line
   may be a title, `Payments, December 2026`: it has two fields, or another number than the second
   line, and another mark gives more than half of the lines after it one number of fields.
6. It is blanks, and sign 4 holds for them: `anna bruno 1,50`. `Via Roma 12,45` has the same form,
   so a file with this sign for blanks and sign 5 for the comma is refused. The first line may then have
   one name fewer than the others have fields, as a data frame that R or pandas prints.

The name of one end is no sign, nor `weight` or `time`: `Date, Time` may be the name of one
column. Nor is it one that a mark gives every line as many fields: one malformed row of the other
would then choose it. Blanks are in names too, so they count beside a mark only where the first
line and more than half of the lines have one number of fields between them, and no tab does the
same: with a sign, or where no mark does that.

Of the marks that no sign tells apart, one that gives fewer fields than the last column that the
caller asks for by its position is not it: `--weight 3` over `payer;payee;amount, EUR`.

These forms are read wrongly, with nothing said but the first row in the summary, since another
table has the same form:

- `anna bruno a,b`, one comma in every row and no header, is split at the comma, as
  `Anna Rossi,Bruno Verdi` is;
- `12 5 Main St,45`, names that start with two integers, is split at the blanks, as `1 2 a,b` is;
- a title with as many commas as every row has, `Network, December, 2026`, over rows separated by
  another mark and without a header, makes the comma the mark;
- a title of as many words as there are columns, over names between blanks and without a pair of § 2.2, is
  a row; so is one over names that have a digit where it has one;
- `New York Los Angeles {'w': 1}`, names with blanks in them between blanks, has five fields;
- `u3 -- u35,anna`, an edge in one cell by a mark that names have too, beside a column with nodes, is one
  node.

`separator=` reads the first two, and `skip_lines=` the titles. The others need another separator in the
file.

Between blanks, a last field that starts with `{` goes on to the `}` that ends its line: NetworkX
writes the attributes of an edge so (`1 2 {'weight': 3, 'year': 2020}`), as many as that edge has.
A bracket in a text in quotes there, `{'note': 'a } b'}`, is text.

Every row has as many fields as the header, or without one as the first row; a list of neighbours
(`a,b,c`, `b,c`) has rows of different lengths, and is refused for that. A list of integers in one field
(`0<tab>1,2,3`, `[1, 2]`, `1;2;3`) is one node, and the summary says so.

A field between two quotes is what is between them, with `""` for a quote, any separator and any
line end: a note of several lines is one field of one row, wherever the file is divided for the
threads. A row above 1 MiB cannot be read. In
a file separated by commas, semicolons or `|`, a quote that starts a field and does not end it
makes the row one that cannot be read (RFC 4180). In a file separated by tabs or blanks such a
field is read as it is written, quote included: programs write names that start with a quote
there.

**The identifier type of a text file.** A text file has no column types, so ingest
chooses one from the sources and targets of the first 100 lines (`docs/api-sketch.md` § 2.2):

| The first lines hold | Type | The dictionary's column type and normalized key (`everygraph_ingest::ids`) |
|---|---|---|
| decimal integers, all below 2^64 | `uint64` | `UInt { bits: 64 }`; the value as 8 bytes, big-endian |
| decimal integers, some negative, all in `int64` | `int64` | `Int { bits: 64 }`; the value with its sign bit flipped as 8 bytes, big-endian, so that the bytes sort as the values |
| decimal integers, some negative and some above 2^63 − 1 | text | `Utf8`; the bytes of the text. The summary says why |
| decimal integers, some of whose digits start with a zero (`00100`, `00`, `-01`; not `0` or `-0`) | text | `Utf8`; the bytes of the text. The summary says why, with the first of them |
| in one of the two columns, only decimal integers with a fraction of zeros (`10.0`, `10,0`; not `1.000`, which may be a thousand), as pandas writes a column of integers with a missing value | that of the values, with each of these as its integer | as theirs: `10.0` is 10 in both columns, which name the same nodes, also beside a word or `2.5` in the other; the summary says so. One of 2^53 or more may have lost its last digits: the file is refused |
| anything else | text | `Utf8`; the kind that every identifier of the file has: hexadecimal with one number of digits, in lowercase; UUIDs, in lowercase; base58; else the bytes of the text, where each form of hexadecimal or UUID that every identifier of one column has is in lowercase, in whichever column it stands. The first 4,096 say which one, and a later one of another form makes it the bytes: the file is read again |

A value after the first lines that does not fit the chosen type is an invalid row (step 1).
`00100` does not fit an integer type: `00100` and `100` are two identifiers, and one would
disappear. A Parquet column has a type: its integers have no zeros to lose, and its text
stays text. An empty identifier makes its row one that cannot be read, in a text and in a
table.

**A word for no value at an end.** `NA`, `N/A`, `n.a.`, `n.d.`, `NaN`, `null` and `none` (small letters
or capitals; `Na` is sodium, and `Nan` a name), `-`, `?`, `\N` and `#N/A` are what programs and people
write for a value that is missing. In a text only the other values of the column tell one from a name:

- **It is a node among codes of its form,** those of countries (`ZA`, `BW`, `NA`), of currencies, of
  shares: where every other value of the first 100 lines is of one to five capitals, or of up to three
  small letters, and where all have one number of letters, up to three, the word has it too. Where all
  those are between quotes, one without them is none, as R writes it. The nodes made so are counted, and
  the end of the ingest says how many and how to leave them out: `--missing NA --skip-invalid`.
- **Else its row cannot be read:** among numbers, among names, or alone in its column. It says nothing of
  the type of its column. The refusal has the two ways: `--ids string`, by which each word is a node, and
  `--skip-invalid`. Where a column of such words alone is one of the first two of three or more, the
  question is which columns have the nodes, and the option for it as an end has `--ids string` too.

The first lines settle this for the whole file: a word that comes only later is treated in the same
way, and the count at the end is of all the rows. A Parquet file has its own missing values, so `NA` is
text there.

**The values for none that the caller gives** (`missing="NA"`, `missing=["NA", "-"]` / `--missing NA
--missing=-`): a cell that has one of them is an empty one, in every column that is read: the ends, the
types of node, the weight, the time and the identifiers of a table of nodes. Its row cannot be read.

- In a text, and in a column of text of Parquet, the cell has a value where its whole text is that value.
- A column of numbers or of times of Parquet has the value that this text is in its type: `999` is 999 in
  a column of integers and 999.0 in one of floating-point numbers, `0.1` in 32 bits is the one of 32 bits,
  `NaN` is every NaN, and `9999-12-31`, a date or a time in ISO 8601 (§ 2.6), is that moment. An integer is
  written as a text has it: `007` is not 7. A value that the type cannot have, as `NA` among integers, is in
  none of its cells. So a value as the text of a table has it, `999` or `999.0`, is in the same cells of that
  table in Parquet, and both are one graph.
- The name of a folder that gives a weight or a time is a cell of each row of its files, compared as text:
  `day=__HIVE_DEFAULT_PARTITION__`.

The cells of each value are counted, and the end of the ingest says how many, also where there is none: a
value may have a wrong letter. The values are one of the parameters of the graph, each once and in one
order: the same call, also with its values in another order, opens the file that it made, and one with
other values does not. They have 1,024 bytes in all at the most: a call with more is refused before the read.

The columns of the two ends, and that of a table of nodes, have one type: else 1 and `1`
would be two nodes, or one. The caller cannot ask for another. A UUID column, of 16 bytes, is
read as the text of its UUIDs, and is refused beside one of bytes that nothing says to be UUIDs or text.

Of a text the caller can give the type instead (`ids=` / `--ids`: `uint64`, `int64`, `string`). Every
value is checked against it. An integer type that was given reads `00100` as 100, because the
caller said that the column holds numbers, and the identifiers that lost a zero are counted.
Text is kept as its bytes, also when they are not UTF-8; such identifiers are counted, because a table
in a file and JSON cannot hold them (`docs/api-sketch.md` § 5.3).

**A file that is not a table of edges** is refused before the read, with `InvalidInput`, also
with `skip_invalid=True`:

- one of another format, told by its first bytes, after decompression by gzip or zstd: a graph file
  (`.eg`), whose refusal gives the command that opens it, a map (`.egmap`, PMTiles), a zip, 7z or tar
  archive, bzip2, xz, an Excel workbook, an SQLite database, an Arrow file, UTF-16, GML, GraphML, GEXF,
  JSON (a `{` before `"` or `}`, or a `[` before a value: `[deleted]` is a name), Matrix Market
  (`%%MatrixMarket`, in any case; #85) and DIMACS (a first line `p WORD N M` with two whole numbers,
  after lines whose first word is `c`; WORD is the name of a problem: `max`, `min`, `asn`, `edge`, `col`,
  `sp`, `cnf`), whose line of sizes would be an edge, and any other with a zero byte in what is looked
  at;
- one whose lines end with `\r` alone;
- one whose header, or first row, is longer than what is looked at for the columns (2 MiB). A
  comment may have any length; any other line above 1 MiB is a row that cannot be read;
- one without a header or a row: no byte, or comments alone. A header alone is an empty graph.
  The only line of a file is a header when it holds a name that a header has (case 1 above) or
  one that was asked for;
- one of whose first 100 rows, when there are at least 10, fewer than 1 in 10 can be read.

**Ids are never reused** (ADR 0003). A node id, once given, names the same identifier for the
life of the file. The same holds for edge ids (`eg-columns.md` § 6). A graph of today does not
change after its build; the rules for one that grows by appends, its order included, are in
`eg-container.md` § 13 (#111).

### 2.4 What each `duplicates` value stores

| | `"events"` (default) | `"collapse"` | `"sum"` |
|---|---|---|---|
| Edges stored per pair | one per row | one | one |
| The weight column | each row's value | the first row's value | the exact sum of the rows' values (§ 4.3), under the weight column's name |
| The time column | each row's time | the first row's time | replaced by `first` and `last`: the earliest and latest non-null time of the rows (null when all are null) |
| `edges` (uint64) | — (the multiplicity is counted from the events) | — (multiplicity 1) | the number of rows merged into the edge, ≥ 1 |
| `num_edges` | rows stored | pairs | pairs |
| What the analytic graph sees | multiplicity and aggregates of the events | multiplicity 1, the first row's values | multiplicity = `edges`, weight = the stored sum, first/last time |

Under every option the adjacency holds **one entry per pair**; under `"collapse"` and
`"sum"` each pair has one event, so there is no `.events` section (§ 2.5) and every edge
column is per pair.

**Consequence, by design:** a graph read with `"sum"` gives the same result as the same
input read with `"events"` for every operation that works on pairs — degrees, PageRank,
communities, components, core numbers, triangles, `neighbors()` — because the analytic
graph is the same. What is lost is what needs the events: time windows (refused, § 7),
the smallest event weight (a weighted path uses the sum, § 6), and the event counts
(`num_edges`, `internal_edges`, which count stored edges). `"collapse"` changes results
wherever multiplicity or a weight enters: the file is smaller, and the history is gone.

The smallest and the largest weight of a pair are not offered.

### 2.5 The event model and storage order

The adjacency stores one entry per pair, in increasing internal id of the neighbour, which is
graph order until a renumbering (#179). The events of a pair are stored in the event columns, in
**(time, input order)** order with nulls of time last, at the event offsets that the adjacency's
`.events` section gives (`eg-adjacency.md` § 3.1). So they are contiguous. On an undirected
graph each pair appears in the lists of both ends, with the same events in the same order at
both; a loop appears once, in its node's list. On a directed graph the in-adjacency is ordered
the same way.

The analytic graph is the adjacency itself. Each entry gives the neighbour and the pair's
multiplicity: the number of stored events `ev[e + 1] − ev[e]`, or 1 when there is no `.events`
section. Under `"sum"` the multiplicity is the `edges` column instead (§ 2.4), so that `"sum"`
and `"events"` give the same pair results. The build computes the sum of each pair's weights and
stores it as a per-pair column, because every weighted kernel reads it; `eg-columns.md` § 6 says
what else is stored per pair and what is computed from the events when asked. Kernels read
pairs, multiplicities and per-pair columns, never per-event columns. Time windows, `edges()` and
event counts read the events through the event offsets.

The input and the options fix the storage order, never threads, budget or regime.

Results that list nodes or neighbours "in graph order" (`docs/api-sketch.md` § 2.12:
`neighbors()`, the position in a parent's list that orders `khop()`, the `bfs()` parent) are
ordered by graph position, not by storage order; the two differ only after a renumbering.

### 2.6 Column types

| Role | Accepted Arrow types | Stored as | Notes |
|---|---|---|---|
| source, target | integers; text; byte arrays. Of a Parquet file, the byte arrays with no logical type, or with STRING, ENUM, JSON, BSON or UUID | an identifier of the dictionary (ADR 0008) | An identifier is compared by its integer or by its bytes, so equal values must have equal bytes. A decimal, a float, an interval or a time is refused as a column of the wrong type: `0x0001` and `0x01` are both the decimal 1. |
| weight | in a text, a number as programs of several countries write it, below; `float32`, `float64`; `int8`–`int64`, `uint8`–`uint64`; `decimal128(p, s)`, `decimal256(p, s)` | the input type, exactly; until #839 always `float64` | Integers and decimals are kept exact: a token amount with 18 decimals does not fit in `float64`. Until #839 a weight is stored as `float64`, and those with more digits than it keeps are counted (§ 2.8): the `float64`, written with as many significant digits as the number has, is another number. So 0.1 is not counted, and 9007199254740993 is. The zeros at the end of a number are none of its digits: `1.10` has as many as `1.1`. Where the `float64` is halfway between two numbers of so many digits, neither is counted, as programs write either. A number above the largest `float64` is infinite there, and is counted. Text in a weight column is `InvalidInput` (3). |
| time | Arrow `timestamp` (any unit; a zone is converted to UTC, a naive time is UTC), `date32`/`date64` (stored as the day's first instant), any integer type (compared in its own unit: block number, epoch count) | timestamp in UTC, or the integer type | In a text file, whole numbers are an integer type, `int64`, and a date is ISO 8601, or in the format that the caller gives (`time_format=` / `--time-format %d/%m/%Y`), stored as `timestamp[us]`; a column of dates in another form is refused, with each format that reads its first lines; the first time in the first 100 rows says which of the two the column has, and a value of the other is an invalid row. A unit that the caller gives (`time_unit=` / `--time-unit`: `s`, `ms`, `us`, `ns`) makes the numbers of a text or of an integer column times since 1970 in UTC: `ns` is stored as `timestamp[ns]`, the others as `timestamp[us]`. What is kept is a microsecond, or a nanosecond with the unit that asks for it (and of a Parquet timestamp in nanoseconds): a time with a digit beyond that, other than zero, loses it and is counted (§ 2.8), and so does an `INT96`. A floating-point time that is a whole number is that number. One with a fraction is read as the shortest decimal number that gives it, in 32 or in 64 bits as its column has it, which is what a text file has for it. The unit is never guessed: a number with a fraction and no unit is refused, and so is a unit for a column of dates. Windows and filters on it: `docs/api-sketch.md` § 2.3 ("Time windows"). |
| edge type | a dictionary-encoded or text column with few distinct values | dictionary-encoded, `uint8` codes up to 256 values, `uint16` up to 65,536, otherwise `uint32` (`eg-columns.md` § 6) | A small categorical column, for filters (`g.filter(edges="kind == 'swap'")`). No kernel treats it specially. Not read yet (§ 9). |

**The numbers of a weight in a text.** The mark before the decimals is one for the whole column. The
caller gives it (`decimal=` / `--decimal`: `.` or `,`), else the numbers of the first 100 lines say
it: `1.234,56`, `12,5` and `1.234.567` have a decimal comma, `1,234.56`, `12.5` and `0.500` a decimal
point. The other mark, a blank or an apostrophe is then between the thousands, in groups of three.
Where every mark could be either, as in a column of `1.500`, the file is refused with both
readings. A number in the other form, or of a later line that is the first to need the mark, is an
invalid row. A currency sign or code (`€ 5`, `5 CHF`) is left out, and one of another currency makes
the row invalid; a minus sign may be after the number. The summary shows the first number that is
not written as it is read. The result shows the sum and the range of the column.

**Parquet.** The pages may be plain or compressed with Snappy, gzip or zstd. Those with LZ4,
Brotli or LZO are refused with `InvalidInput`, which says how to write the file again. No writer
in wide use takes one of them by default (Spark, pandas, Polars, DuckDB, ClickHouse and Iceberg
write Snappy or zstd), so each would be a decoder of untrusted bytes more, for files that few
have. An encrypted file is refused too.

**Nulls.** A null weight is skipped in sums (a pair whose weights are all null weighs 0)
and never used as a path cost; a null time is never inside a window (a comparison with a
null is false) and is skipped by `first` and `last`. A null source or target is a row
that cannot be read (`InvalidInput`).

### 2.7 Column statistics, recorded by the build

For every numeric edge column (weight, time and any other) the build records, over the
stored values (after `sum` where it applies), these statistics. Those of each column are a section
of their own (`eg-columns.md` § 5).

| Statistic | Type | Use |
|---|---|---|
| `count` | uint64 | non-null values |
| `null_count` | uint64 | nulls |
| `nan_count` | uint64 | NaN values (0 for exact types) |
| `min`, `max` | the column's type, null when there is no non-NaN value | over the non-null, non-NaN values; ±∞ shows up here |
| `sum` | float64 | the exact sum rounded once (§ 4.3), over the non-null, non-NaN values |

and, per graph, the largest multiplicity of a pair (the provenance parameter `multiplicity.max`,
`eg-columns.md` § 6).

A column is **clean**, usable as a weight or a cost by every operation, when `nan_count = 0`,
`min ≥ 0` (or there is no value), and `sum` is 0 or from `2^-962` to `2^1022`.

*Why this range.* The column holds a pair of a directed graph once, and one of an undirected
graph in the lists of both its ends. An operation can sum more: a pair of the projection at both
its ends, and a kept loop twice (§ 3). Every value is non-negative, so every such partial sum is
at most twice `sum`, but for the rounding of the pair weights. So no pair weight, strength or
total can overflow, and a total that is not 0 is large enough for `communities` to scale it to
an integer.

An operation on the whole graph decides from these statistics alone, before any work. A clean
column is accepted without reading it. Any other is refused with `InvalidInput` (exit status 3),
which names the column and, from the statistics, the kind of bad value (negative, NaN, infinite,
or a total too large or too small to sum). Of a column with negative values, `sum` does not bound
the sums on the way to it. Its total is too large when its rows times its largest magnitude are
above `2^1022`.

The statistics do not hold how far the smallest positive value is from the largest. PageRank's
state holds weights that span a factor of about `2^2000`, or `2^240` with `precision="low"`,
less one bit for each doubling of the entries. A column that spans more stops the run with the
same `InvalidInput`, and nothing is kept.

On a view the check is made during the pass, on the edges that the view uses
(`docs/api-sketch.md` § 2.13). NaN, infinite and negative values are stored as they are: only
the operations that need weights refuse them, and only when they use them.

### 2.8 The ingest report

The report is stored in the file's provenance and printed in the result block and the file
document (`docs/ux-contract.md` § 4.4, rules G-11 and G-12, and § 4.7):

| Count | Meaning | Where it appears |
|---|---|---|
| `rows` | rows read | `counts.rows` |
| `rejected` | rows that could not be read, left out with `skip_invalid=True` (§ 2.3) | `dropped.rejected`, left out when 0 |
| `self_loops` dropped | loop rows dropped (`"drop"`) | `dropped.self_loops`; `dropped: 4,201 self-loops` |
| `duplicates` dropped | repeated rows dropped (`"collapse"`) | `dropped.duplicates` |
| `merged` | repeated rows merged into an earlier row's edge (`"sum"`) | `counts.merged` |
| `edges` | events stored (`num_edges`) | `counts.edges` |
| `self_loops` kept | loop rows stored (`"keep"`); part of `edges` | `counts.self_loops` |
| `repeated` | rows stored as events that repeat a pair (`"events"`); part of `edges` | `counts.repeated` |
| `pairs` | pairs of the analytic graph, kept loops included (the `m` of § 3) | `counts.pairs` |
| `nodes` | nodes (§ 2.3) | `counts.nodes` |
| `isolates` | nodes with no stored edge (a node whose only edge is a kept loop is not an isolate) | `counts.isolates` |
| `comments` | lines at the head of a text file passed over as comments (§ 2.3) | `counts.comments` |
| `leading_zeros` | identifiers read as an integer without the zeros that they start with, because the caller gave an integer type; one for each time it is in a row | `counts.leading_zeros` |
| `not_utf8` | identifiers that are not UTF-8, one for each time it is in a row | `counts.not_utf8` |
| `rounded_weights` | weights with more digits than a `float64` keeps, stored as the nearest one (§ 2.6) | `counts.rounded_weights` |
| `truncated_times` | times with a digit beyond a microsecond, or beyond a nanosecond where these are kept, stored without it (§ 2.6) | `counts.truncated_times` |
| `rules` | lines of a text that draw a rule, passed over (§ 2.3) | `counts.rules`, left out when 0 |
| `missing_as_nodes` | words for no value, `NA`, read as nodes among codes of that form (§ 2.3); one for each time it is in a row | `counts.missing_as_nodes`, left out when 0 |
| `missing_cells` | of each value that the caller gave for none (§ 2.3), the cells that have it, in the columns that are read, of every row that has all its cells | `counts.missing_cells.NA` for the value `NA`, also when 0; left out where no value was given |

`comments` and `rules` count lines, `missing_cells` cells of all the rows, and the five between them are of the
rows that were read: not of a rejected row, also of one dropped as a loop or as a duplicate, or
merged. None of the eight is in the sum below.

**The report adds up exactly:**

    rows = rejected + dropped.self_loops + dropped.duplicates + merged + edges

and, inside `edges`, `edges = pairs + repeated` under `"events"` (with `repeated = 0`
under `"collapse"` and `"sum"`, where `edges = pairs`). The oracle checks both on every graph
of its corpus.

## 3. The analytic graph

Let `w(p)` be the weight of pair `p` under the weight setting of the call (§ 4.1); with
`weight=False`, or for a kernel that is unweighted, `w(p) = 1`.

**Adjacency.** One matrix convention for everything, the one under which a loop adds 2 to
the undirected degree:

- directed graph: `A[u][v] = w((u, v))` for u ≠ v, and `A[v][v] = w((v, v))` for a kept
  loop;
- undirected graph, and the undirected projection of a directed graph:
  `A[u][v] = A[v][u] = w({u, v})` for u ≠ v, and `A[v][v] = 2·w({v, v})` for a kept
  loop. In the projection of a directed graph, `w({u, v}) = w((u, v)) + w((v, u))` when
  weighted and 1 when not; `w({v, v}) = w((v, v))`. Each of the two weights is a pair's
  sum, rounded once (§ 4.3), and their sum is rounded once more. So with decimal fractions
  it can differ in the last bit from the weight of the same rows read as undirected, which
  is rounded once: 0.1 and 0.2 one way and 0.3 back give 0.6000000000000001, not 0.6.

**Degrees and strengths.** With `w = 1`:

    degree(v)     = Σ_u A[v][u] in the undirected projection = |N'(v)| + 2·[v has a kept loop]
    out_degree(v) = |N⁺(v) \ {v}| + [kept loop]          (directed graphs only)
    in_degree(v)  = |N⁻(v) \ {v}| + [kept loop]          (directed graphs only)

`degrees()` has two more columns of each kind. `edges` is the same sum with `w = mult`, the
number of edges at the node; `weight` is the strength `s(v) = Σ_u A[v][u]`, with the sum of the
column that its `weight=` names. On a directed graph each direction has its own, `in_` and
`out_`, where a kept loop of weight `w` adds `w` to each; on an undirected graph it adds `2w`.

**Size.** `m` = the number of pairs, kept loops included; `W` = Σ over pairs of `w(p)`,
each loop once. Then `Σ_v degree(v) = 2m` and `Σ_v s(v) = 2W` on the undirected
projection, and `Σ out_degree = Σ in_degree = m` on a directed graph.

## 4. Weights

### 4.1 Which weight

`weight=` as in `docs/api-sketch.md` § 2.4:

| `weight=` | `w(p)` |
|---|---|
| `True`, a weight column declared at read | the pair's sum of that column (§ 4.3); under `"sum"` the stored sum; under `"collapse"` the kept row's value |
| `True`, no weight column | `mult(p)`: under `"events"` the number of events, under `"sum"` the `edges` column, under `"collapse"` 1 |
| a column name | the pair's sum of that numeric edge column |
| `False` | 1 |

The result records which: `meta["weight"]` is the column's name, `"edges"` or `None`.

### 4.2 Paths

`path(weight="col")` takes a **cost**, not the weight of § 4.1: the cost of a step over a
pair is the **smallest** non-null event cost of the pair, as NetworkX and igraph do;
under `"sum"` it is the stored sum (the events are gone) and under `"collapse"` the kept
row's value. A pair whose costs are all null cannot be used. Zero costs nothing. A kept
loop never shortens a path and is never a step.

### 4.3 Arithmetic

- A pair's sum is the **exact** sum of its event values, rounded once to `float64` (round
  to nearest, ties to even) for the kernels. So it does not depend on the order of
  the events, the direction they were read from, the threads or the regime, and an
  integer or decimal column loses precision only in that one rounding. The Python references of
  the oracle sum in row order in `float64`, and agree within the tolerances of
  `oracle/tolerances.json`.
- Results that report a sum keep exact types (`docs/api-sketch.md` § 3.4): the
  columns of the weight of `degrees()`, the weight column of `neighbors()`, `edges_between()`
  and `p.edges()`, and the column stored by `"sum"` are `float64` for a floating-point
  input; `decimal128(38, 0)` for an integer input; `decimal128(38, s)` for
  `decimal128(p, s)` with p ≤ 26; `decimal256(76, s)` for a larger `decimal128` or any
  `decimal256(p, s)`. A sum that overflows its type is `InvalidInput` (3) naming the
  column; under `"sum"` the way forward is `duplicates="events"`. Until #839 every weight is
  read as `float64`, and so is its sum.
- Kernels compute in `float64` (PageRank's state may be `float32` with
  `precision="low"`, `docs/api-sketch.md` § 2.4). The exact types are for what is
  reported, not for iteration.

### 4.4 Values a weight may take

| Value | Weighted PageRank, communities, a path cost | The sums of `degrees()` | `neighbors()` and other reported values | Unweighted operations |
|---|---|---|---|---|
| positive, finite | used | summed | summed | ignored |
| zero | allowed: the pair counts nothing for PageRank and communities and costs nothing on a path; it is still a pair (a neighbour, a degree). A node whose out-weights are all 0 is dangling | summed | summed | ignored |
| negative | `InvalidInput` (3) | summed as it is (a net amount is meaningful) | as in `degrees()` | ignored |
| NaN, ±∞ | `InvalidInput` (3) | `InvalidInput` (3) | the IEEE result (NaN, ±∞) | ignored |
| finite, with a total too large to sum (§ 2.7) | `InvalidInput` (3) | `InvalidInput` (3) | the IEEE result | ignored |
| finite, with a total too small to sum (§ 2.7) | `InvalidInput` (3) | summed | summed | ignored |
| null | skipped; all null → weight 0, or no step for a path | skipped; all null → 0 | skipped; all null → 0 | ignored |

`degrees()` ranks the nodes by their sums, which are always finite: a sum of NaN has no place
among them, and an infinite one says nothing of the rest. With `False` for `weight=` it gives its
counts. The values of one node that `neighbors()` reports are shown beside their neighbours, so
they are never refused.

## 5. Self-loops in the kernels

The reference libraries disagree on graphs with kept self-loops (`oracle/SEMANTICS.md`,
"Self-loops"). One principle settles every case:

> **A kept loop is a pair `{v, v}` of weight `w`, written into the adjacency with the
> convention of § 3 (2w on the diagonal of an undirected graph, w on a directed one).
> Measures of volume and flow — degrees, strengths, PageRank, modularity, the quotient
> graph — count it through that matrix. Measures of cohesion among *other* nodes — core
> numbers, triangles, clustering, transitivity — and of reachability — components,
> traversals, paths — ignore it, because a loop joins a node to no one.**

It agrees with the degree, to which a loop adds 2, keeps `Σ degree = 2m`, and is the
convention under which aggregating a graph into communities preserves modularity (§ 5.5).

The probe graph is that of `oracle/SEMANTICS.md`: triangle 0-1-2 with a loop at 0, undirected,
loops kept. Its values are in `oracle/semantics/probe.json`.

### 5.1 PageRank (S1)

    s(u)  = Σ_v A[u][v]                (out-strength; strength when undirected)
    D     = { u : s(u) = 0 }           (dangling)
    x(v)  = (1 − α)·t(v) + α·( Σ_u x(u)·A[u][v] / s(u)  +  t(v)·Σ_{u∈D} x(u) )

`α` is `damping`; `t` is the teleport vector, `1/n` everywhere or uniform over the
`personalize` set; dangling mass follows `t` (NetworkX and igraph agree, checked on a
personalized directed path with an isolate). The result is the fixed point.

**Rule.** A kept loop is the entry `A[v][v]`: `2w` on an undirected graph, `w` on a
directed one. A walker at `v` stays with probability `A[v][v] / s(v)`. A node whose only
edge is a loop is not dangling.

**Reason.** On a directed graph NetworkX and igraph agree (one arc `v → v`). On an undirected
graph they do not: NetworkX puts `w` on the diagonal, igraph `2w`. With `2w`, PageRank uses the
same matrix as the degree that the user sees and as modularity (§ 5.5): as `α → 1` on a
connected undirected graph, PageRank tends to `s(v) / 2W`, the strength that `degrees()` shows.
The literature on random walks also counts a loop twice in the degree.

Probe values: undirected `[19/40, 21/80, 21/80] = [0.475, 0.2625, 0.2625]` (igraph; NetworkX
gives `[0.416, 0.292, 0.292]`); with the loop's weight 3, `[38/63, 25/126, 25/126]`
(igraph, and NetworkX given the loop weight 6); directed, 3-cycle with a loop at 0,
`[0.480056, 0.254024, 0.265920]` (both).

**Eigenvector centrality** (`g.eigenvector()`) uses the same
matrix: the eigenvector of the largest eigenvalue of `Aᵀ`, with a kept loop as `A[v][v]` =
`2w` undirected and `w` directed, unit L2 norm and no negative value. igraph counts an
undirected loop twice as well; NetworkX matches when given the loop weight `2w`, as for
PageRank. Probe: the triangle 0-1-2 with a loop at 0, undirected, gives
`[0.8165, 0.4082, 0.4082]` (both libraries; the eigenvector of `[[2, 1, 1], [1, 0, 1],
[1, 1, 0]]`).

### 5.2 Core numbers (S2)

**Rule.** Core numbers ignore kept loops. The k-core is the largest induced subgraph `H`
of the undirected projection with `|N'_H(v)| ≥ k` for every `v` in `H`; `core(v)` is the
largest `k` whose k-core contains `v`. Multiplicity and weight do not enter.

**Reason.** NetworkX refuses graphs with loops (`NetworkXNotImplemented`). igraph counts the
loop's 2 in the degree, which makes a single node with a loop a 2-core, and a pair of nodes with
a loop each a 3-core (probe: `[2, 0]` and `[3, 3]`). A k-core is about how many *other* members
a node is tied to (Seidman 1983; Batagelj and Zaversnik 2003 define it on simple graphs), and a
loop ties a node to nobody. So no number of a cohesion measure changes between
`self_loops="drop"` and `"keep"`. `core(v) ≤ degree(v)` still holds.

Probe: `[2, 2, 2]`.

### 5.3 Clustering (S3)

**Rule.** The loop's +2 does **not** enter `k(k − 1)`:

    k'(v) = |N'(v)|                    (distinct neighbours other than v, undirected projection)
    T(v)  = number of pairs {a, b} ⊆ N'(v), a ≠ b, with {a, b} a pair of the graph
    c(v)  = 2·T(v) / (k'(v)·(k'(v) − 1)),   and 0 when k'(v) < 2

So `k'(v) = degree(v) − 2` at a node with a kept loop.

**Reason.** NetworkX and igraph both ignore loops here (probe: `[1, 1, 1]`, and
`[1, 1, 1/3, 0]` with a pendant). Counting the loop would give the corner of a complete
triangle a clustering of `2/(4·3) = 1/6`: the coefficient would no longer be "the
fraction of my neighbours' pairs that are linked", and a node would be counted as its
own neighbour in a triangle it is not part of.

### 5.4 Transitivity (S4)

**Rule.**

    τ = Σ_v T(v) / Σ_v k'(v)·(k'(v) − 1)/2,   and 0 when there is no connected triple

with `T` and `k'` as in § 5.3; `Σ_v T(v)` is three times the number of triangles.

**Reason.** Both libraries ignore loops (probe: 0.6 on the triangle with a pendant and a
loop, as without it), and transitivity must stay consistent with clustering and
triangles.

### 5.5 Modularity (S5) and the quotient graph (S6)

**Rule.** Modularity counts a kept loop as a pair inside its node's community, through the
matrix of § 3:

    Q = Σ_c [ L(c) / W  −  γ·( S(c) / 2W )² ],    and 0 when W = 0

where `L(c)` = Σ of `w(p)` over the pairs with both ends in `c`, **loops included** (each
loop once); `S(c)` = Σ_{v∈c} s(v), with the loop's `2w` in `s(v)`; `W` = Σ over all pairs
of `w(p)`, each loop once. This is `(1/2W)·Σ_ij [A_ij − γ·s_i·s_j / 2W]·δ(c_i, c_j)`
with `A[v][v] = 2w`. On a directed graph with `use_direction=False` it is computed on
the undirected projection, with its weights. With `use_direction=True` it has the
Leicht–Newman form:

    Q_d = (1/W)·Σ_ij [ A_ij − γ·s⁺_i·s⁻_j / W ]·δ(c_i, c_j),   A[v][v] = w

and CPM has the binomial form of Traag, Van Dooren and Nesterov (2011),
`Σ_c [ L(c) − γ·n_c·(n_c − 1)/2 ]`, with the loops in `L(c)`. `leidenalg`'s
`CPMVertexPartition` reports twice this, less `2γn` on a graph with a loop; the best
partition is the same. Weights as in § 4.1; `weight=False` gives every pair 1.

**A run never ends below its start.** For its objective and at its resolution, the communities of
a run are worth no less than each node alone, whatever the mode, the seed and the resolution. An
iteration that starts with the communities of the one before is worth no less than those. **Nor is
a connected part cut for nothing:** where the communities of a connected part of the graph are worth
no more than that part as one, it is one community.

Community detection reads real weights as fixed-point integers: each weight becomes
`round(w·2^s)`, with one scale `s`, the largest with `T·2^s < 2^60`. So every sum above is
exact in any order and on any quotient. Each weight is then a multiple of `2^-s` and is
off by at most `2^-(s+1)`; a weight below that counts as 0. Integer weights with
`T < 2^60` are exact. The record of a stored result has `s` (`eg-communities.md` § 1).

`T` is the exact sum of the weights of the entries that the run reads, rounded once to a
`float64`. A pair is an entry of both its nodes, a loop of its one node:

- on an undirected graph, `T` adds up `w(p)` twice for each pair and once for each loop;
- on a directed graph with `use_direction=False`, the same over the pairs of the projection,
  where `w(p)` is the weight of the arcs of the pair together;
- with `use_direction=True`, each entry has the weight of its arc out and that of its arc in,
  so `T` adds up the weight of each arc twice, and that of each loop twice.

So a graph of one pair, or of one arc, of weight 1 has `T = 2` and `s = 58` in all three.

**The quotient graph** of a partition (the aggregation step of Louvain and Leiden, and
the oracle's `quotient` kernel) has one node per community, an edge between communities
`a ≠ b` of weight Σ of `w(p)` over the pairs between them, and **a loop at `a` of weight
`L(a)`** — kept loops of the input included. Σ of its weights is `W`.

**Reason.** NetworkX and igraph agree (probe: −0.125 for {0, 1} {2}, and −1/18 with the loop's
weight 3; directed −0.125 both). This is also the only choice under which Louvain and Leiden are
correct on such graphs. Their aggregation turns the edges inside a community into a loop of the
aggregate node (Blondel et al. 2008), and the modularity of the aggregated graph must equal the
modularity of the partition that it represents. So a loop that came from the input and a loop
that came from aggregation count the same way, and the quotient carries input loops on its
diagonal. `internal_edges` of `c.table()` counts a kept loop's events too: both ends are in the
community.

### 5.6 Summary of the probe graph with loops kept

<!-- check: probe -->
| Kernel | Everygraph, loops kept | NetworkX | igraph | Rule |
|---|---|---|---|---|
| degree | [4, 2, 2] | [4, 2, 2] | [4, 2, 2] | § 3 |
| PageRank, undirected | [0.475, 0.2625, 0.2625] | [0.416, 0.292, 0.292] | [0.475, 0.2625, 0.2625] | S1, as igraph |
| PageRank, directed (3-cycle + loop at 0) | [0.480056, 0.254024, 0.265920] | same | same | S1 |
| core numbers | [2, 2, 2] | refuses | [2, 2, 2] (but [2, 0] for a lone loop) | S2, as NetworkX on the loop-free graph |
| triangles | [1, 1, 1] | [1, 1, 1] | [1, 1, 1] | already checked |
| clustering | [1, 1, 1] | [1, 1, 1] | [1, 1, 1] | S3 |
| transitivity | 1 | 1 | 1 | S4 |
| modularity, {0, 1} {2} | −0.125 | −0.125 | −0.125 | S5 |
<!-- /check: probe -->

The library values are those of NetworkX 3.7 and python-igraph 1.0.0
(`oracle/semantics/probe.json`).

## 6. What each operation does on each kind of graph

Every operation of `docs/api-sketch.md` § 6 that reads the graph's edges; that section says which
exist. Cells say what the operation does; refusals give the exception and the exit status of
`docs/api-sketch.md` § 2.7 and § 5.4. "Pairs" means the analytic graph (§ 3); "events"
the stored edges. Columns:

- **Direction**: on a directed graph / on an undirected graph.
- **Repeated pairs**: under `duplicates="events"`, `"collapse"`, `"sum"` (§ 2.4).
- **Kept loop**: with `self_loops="keep"`. With `"drop"` there are no loops and nothing
  in this column applies.
- **Weights**: unweighted, weighted (§ 4.1), and bad weights (§ 4.4).

<!-- check: kernel-table -->
| Operation | Direction | Repeated pairs | Kept loop | Weights | Refusals |
|---|---|---|---|---|---|
| `g.degrees()` — `degree`, `edges`, `weight`, each with `in_` and `out_` | Directed: each column into the node and out of it; `degree` = distinct neighbours in either direction. Undirected: the three without `in_` and `out_` | `degree`: distinct neighbours, whatever the multiplicity. `edges`: the multiplicity, present when some pair has more than one edge. `weight`: same under `events` and `sum`; `collapse` uses the kept rows | Once in each column of a direction; twice in `degree`, and in `edges` and `weight` of an undirected graph | `weight` present when the graph has a weight column; sums of § 4.3 with exact types; negative values are summed (§ 4.4) | NaN, ∞ weight, or a total too large to sum: `InvalidInput` (3) |
| `g.pagerank()` | Directed: out-edges. Undirected: both ways | `weight=True`: summed weight, or multiplicity (`edges` under `sum`, 1 under `collapse`); `weight=False`: 1 per pair | `A[v][v]` = 2w undirected, w directed (S1) | Zero weight: the pair counts nothing; a node with zero out-strength is dangling | Negative, NaN, ∞ weight: `InvalidInput` (3); personalize set empty: `ValueError` (2) |
| `g.components()` | Weak: the undirected projection. `strong=True`: strongly connected components | No effect | No effect | Unweighted | `strong=True` on an undirected graph: `Unsupported` (2) |
| `g.kcore()` | The undirected projection; `meta["direction"]` is `"ignored"` | No effect | Ignored (S2) | Unweighted | none |
| `g.triangles()` — `triangles`, `clustering`, `transitivity`, `triangles_total` | The undirected projection. `use_direction=True`: the clustering of LDBC Graphalytics, the arcs among the neighbours in either direction over `k'(k' − 1)` | No effect | Ignored: not a triangle, not in `k'` (S3, S4) | Unweighted | `use_direction=True` on an undirected graph: `Unsupported` (2) |
| `g.bfs()` | `direction=`, default `"out"`. Undirected: every value means all neighbours | No effect | Never followed | Unweighted (hops) | Unknown source: `UnknownNode` (6) |
| `g.top()` | As the measure it ranks | As the measure | As the measure | As the measure | As the measure |
| `g.communities()` — modularity, CPM, `c.table()`, `c.modularity` | `use_direction=False` (default): undirected projection, weights of both directions summed. `use_direction=True`: Leicht–Newman | As PageRank. `internal_edges`, `external_edges` count stored edges (events; pairs under `collapse` and `sum`) | A pair inside its node's community: in `L(c)` once, `2w` in `S(c)`; in the quotient's loop (S5, S6); its events in `internal_edges` | Zero weight allowed; a graph whose total weight is 0 has modularity 0 | Negative, NaN, ∞ weight: `InvalidInput` (3); `use_direction=True` on an undirected graph: `Unsupported` (2) |
| `g.map()` | As `communities()`; the layout ignores direction | As `communities()` | As `communities()`; a loop is not drawn as a link | As `communities()` | As `communities()` |
| `g.neighbors()` | `direction=`, default `"out"`. Undirected: all neighbours | One row per distinct neighbour: `edges` = multiplicity (`edges` column under `sum`, 1 under `collapse`), the summed weight, `first`, `last` | `v` is its own neighbour, once (`docs/api-sketch.md` § 2.13) | Reported sums (§ 4.4): never refused | Unknown node, one node asked: `UnknownNode` (6) |
| `g.khop()` | `direction=`, default `"out"` | No effect | Never followed; `v` is at distance 0 only | Unweighted | Unknown node: `UnknownNode` (6) |
| `g.path()` | Out-edges on a directed graph | Hops: no effect. `weight=` cost: the smallest event cost of the pair; the stored sum under `sum`, the kept row under `collapse` (§ 4.2) | Never a step | A cost of 0 is free; null: the pair is not used | Negative, NaN, ∞ cost: `InvalidInput` (3); unknown end: `UnknownNode` (6) |
| `g.has_edge()` | Directed: an event `source → target`. Undirected: either way | True when the pair has at least one event | `has_edge(a, a)` is true exactly when `a` has a kept loop | — | Unknown node: `UnknownNode` (6) |
| `g.common_neighbors()` | Neighbours in either direction (the undirected projection) | One row per common neighbour; `edges_a`, `edges_b` are the events joining it to `a` and to `b`, both directions | `a` and `b` themselves are never listed | — | Unknown node: `UnknownNode` (6) |
| `g.edges_between()` | One row per pair with one end in each set; on a directed graph, per direction (`source`, `target` as stored) | `edges`, summed weight, `first`, `last` per pair | A loop at `v` is listed when `v` is in both sets | Reported sums (§ 4.4) | none |
| `g.filter()`, `g.window()`, `g.subgraph()` | Views of the same kind as the base graph | The view's events: multiplicities, sums and first/last are recomputed on the edges the view keeps; nodes as `docs/api-sketch.md` § 3.3 | Kept loops in the view are kept loops of the view | Bad weights are found on the edges the view uses, during the pass (§ 2.7) | `window()` without a time column, or on a graph read with `duplicates="sum"`: `Unsupported` (2); start after end: `ValueError` (2); bad filter: `InvalidExpression` (2) |
| `g.num_nodes`, `g.num_edges` | — | `num_edges` counts stored edges: events, pairs under `collapse` and `sum` | A kept loop's events count | — | none |
| `g.nodes()`, `g.edges()` | `edges()`: one row per stored edge, `source`, `target` as read (an undirected edge once) | Under `sum`: the summed weight, `edges`, `first`, `last` | Loop rows appear as stored | Values as stored | none |
| `g.save()` | Writes the stored edges | As stored | As stored | As stored | none |
| `g.to_networkx()`, `g.to_igraph()` | `DiGraph` / `Graph`, directed igraph or not | One edge per pair with `edges` and the summed weight | A loop edge with its `edges` and weight. NetworkX's own PageRank on the result uses `w`, not `2w`, on an undirected loop (§ 5.1) | Values as summed | Above `max_edges`: `Unsupported` (2) |
| `g.to_scipy()` | Directed: `M[u][v]`; undirected: symmetric | One entry per pair: § 4.1's weight | Diagonal entry `w`, not `2w` — the convention of `networkx.to_scipy_sparse_array`, so the matrix round-trips through NetworkX | Values as summed, never refused | none |
<!-- /check: kernel-table -->

Every whole-graph operation on a graph with no nodes returns its usual columns and no
rows; on nodes without edges: PageRank `1/n`, one component and one community per node,
core 0, triangles 0, clustering 0, transitivity 0, modularity 0.

## 7. Refusals

All refusals happen before any work on the whole graph (from the column statistics and
the graph's kind), and at the first bad edge met on a view. Exit statuses are those of
`docs/api-sketch.md` § 5.4.

<!-- check: refusals -->
| Case | Exception | Exit status |
|---|---|---|
| A row that cannot be read; a weight column that is not numeric; an exact sum that overflows its type | `InvalidInput` | 3 |
| A negative, NaN or infinite weight used by PageRank or communities, or as a path cost; a column whose total is not finite | `InvalidInput` | 3 |
| `components(strong=True)`, `communities(use_direction=True)` or `triangles(use_direction=True)` on an undirected graph | `Unsupported` | 2 |
| `window()` on a graph without a time column, or read with `duplicates="sum"` | `Unsupported` | 2 |
| `to_networkx()`, `to_igraph()` above `max_edges` | `Unsupported` | 2 |
| A filter that does not parse | `InvalidExpression` | 2 |
| A call about one node that is not in the graph or view | `UnknownNode` | 6 |
<!-- /check: refusals -->

The message of each follows `docs/ux-contract.md` § 6.1. For a bad weight: what (the
column), why (the statistic: "3 values are negative, the smallest −12.5"), and the ways
forward — `weight=False`, another column, or a view that leaves the bad edges out
(`g.filter(edges="value >= 0")`). For `window()` on a summed graph: why ("repeated edges
were summed when the graph was read, so the time of each event is gone") and the way
forward, reading the input again with `duplicates="events"`.

## 8. What the oracle checks

The oracle defines an answer for every kernel on every graph of its corpus, with kept loops and
every value of `duplicates` among them. The Rust reference is `crates/everygraph-oracle`, the
Python references are in `oracle/src`.

- **Kept loops.** The Rust reference adds the loop to `A` as in § 3 for PageRank, modularity and
  the quotient, and leaves core numbers, clustering and transitivity on the loop-free
  projection. For PageRank on an undirected graph the Python references give igraph the loop as
  an edge, which igraph doubles, and NetworkX the loop with weight `2w`. Core numbers are on the
  loop-free graph for both libraries.
- **Repeated pairs.** The analytic graph under `sum` equals that under `events`. Under
  `collapse` it has multiplicity 1 and the first row's values.
- **Invariants**, checked on every result without a reference: `Σ degree = 2m`; a list that
  holds its own node once, exactly when it has a kept loop; the modularity of a partition equal
  to that of its quotient graph under singletons; `Σ` of the quotient's weights `= m`; PageRank
  that sums to 1; the two identities of the ingest report (§ 2.8).
  `crates/everygraph-oracle/src/invariants.rs` lists them all.

## 9. Not built

- **Label propagation** (#65). It will be synchronous, as CDLP of LDBC Graphalytics: the first
  label of a node is its position in the order of the original identifiers, and a tie goes to the
  smallest label. *It is the only standard that is deterministic, so results can be checked
  against its reference outputs.* It never takes the place of Leiden when the memory is short.
- **Edge types and other columns.** `eg.read` reads the source, target, weight and time columns
  and lists the others as ignored. The option that reads one more has no name yet (#839).
- **Exact weights.** Integers and decimals become `float64` when they are read (§ 2.6, #839).
- **Windows and saved views** (#1037, #93).

## 10. Decided here

1. **S1–S6, self-loops in the kernels** (§ 5). *One matrix for every volume measure, so that
   PageRank, degree and modularity agree; cohesion is about other nodes; Leiden's aggregation is
   correct only this way.*
2. **The node set** includes identifiers whose only rows were dropped loops, as isolates
   (§ 2.3). *No identifier disappears uncounted, and an edge option does not change `n`.*
3. **Loops before duplicates** (§ 2.3). *A row is counted once, under the first treatment that
   applies.*
4. **`"sum"` is `"events"` for analysis** (§ 2.4): multiplicity from `edges`, weight from the
   stored sum. *The only loss is the history that the user chose to give up.*
5. **`window()` on a summed graph is refused** (§ 7). *A window over times that no longer exist
   would be a silent approximation.*
6. **A pair's sum is exact, rounded once** (§ 4.3), and exact input types stay exact in reported
   sums. *The bits do not depend on the order, and token amounts add up to the cent.*
7. **Column statistics include `null_count` and `sum`**, beside min, max and NaN count (§ 2.7).
   *A finite `sum` with `min ≥ 0` proves that no pair sum, strength or total can overflow, so a
   clean column is accepted without reading it.*
8. **Reported sums never refuse** (§ 4.4). *Degrees describe the data.*
9. **`to_scipy()` puts `w`, not `2w`, on the diagonal** (§ 6). *The matrix is for other tools,
   and NetworkX's convention lets it round-trip.*
10. **Dangling mass follows the teleport vector** (§ 5.1). *NetworkX and igraph both do this.*
