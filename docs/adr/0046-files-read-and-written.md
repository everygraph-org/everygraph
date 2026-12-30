# ADR 0046: which files Everygraph reads and writes

- **Status:** accepted
- **Open:** #85, the files of the graph programs and of Neo4j, and the converters in Python
- **Open:** #1025, data in memory, in Python
- **Open:** #1201, JSON, Arrow and Excel, and results in Excel
- **Open:** #1144, DIMACS, METIS, N-Triples and N-Quads
- **Open:** #720, the reader of WebGraph files
- **Open:** #839, every column of the table in the graph and in its export

## Context

People chain several tools and convert the data at each step ([DESIGN.md](../DESIGN.md) § 1).
Everygraph takes that work away on the way in, and does not close anybody inside on the way out.
There are many forms of file, and each reader and writer is code to keep right: a rule says which
ones are worth it.

## Decision

1. **A form is read when graphs or tables of links live in it,** and to turn it into another form
   is a work for the person or loses something. Being old or rare is no reason against it.
2. **A form is written when it opens a next step that the forms already written do not open**
   without a loss or a work. The whole graph always has a way out that loses nothing: the tables
   of nodes and links, with every column (#839, #85).
3. **What a form cannot hold is said when it is written:** the names, the weights, the columns,
   the kept loops.
4. **Each form is one reader or one writer over the same tables,** streamed, inside the budget.
   None changes the engine.

| Form | Read | Written | What it is for |
|---|---|---|---|
| CSV | today, also `.gz` and `.zst` | today, plain | every tool |
| TSV, text with separators | today, also `.gz` and `.zst` | no | every tool; who reads them reads CSV too |
| Parquet: a file, a folder, a pattern | today | today, a file | tables of any size |
| Arrow | #1201 | today | other programs, without a copy |
| JSON | #1201 | today | the web, logs |
| Excel | #1201 | #1201, tables of results | an analyst goes on there |
| Data in Python: DataFrame, NumPy, NetworkX, SciPy | #1025 | #85, igraph too | notebooks |
| GraphML, GEXF | #85 | #85 | Gephi, Cytoscape, igraph, NetworkX |
| GML | #85 | no | old public collections |
| Pajek (`.net`) | #85 | no | networks of the social sciences |
| Matrix Market | #85 | #85 | numerical programs |
| CSV of nodes and of links of Neo4j | #85 | #85, as the tables of nodes and links | Neo4j |
| DIMACS | #1144 | no | roads and challenges |
| METIS | #1144 | #1144 | programs that cut a graph into equal parts |
| N-Triples, N-Quads | #1144 | no | knowledge graphs (Wikidata, DBpedia): the predicate is the type of the link |
| WebGraph (BVGraph) | #720 | no | public web graphs ([ADR 0005](0005-webgraph-files.md)) |
| `.eg`, `.egmap` | today | today | our own, with an open specification |

## Why

- **GML and Pajek are read only.** Who reads them reads GraphML too, which holds more.
- **DIMACS is read only.** The next steps of its files are paths and flow, which are operations
  here (#440, #494).
- **METIS is written.** To cut a graph into equal parts is not an operation here, and the programs
  that do it (KaHIP, METIS) read nothing else. Names, direction and weights that are not whole
  numbers do not fit it: they are refused or said.
- **A table of results goes to Excel, because a CSV opens badly there.** Excel rounds identifiers
  of more than 15 digits, and does not split the columns where the decimal mark is a comma. A
  sheet has at most 1,048,576 rows: above them the write is refused, with the way.
- **WebGraph is not written.** Its own tool makes the file from our CSV, and the file holds the
  links alone ([ADR 0005](0005-webgraph-files.md)).

No measurement carries this record: it follows from what each form holds and which programs read
it.

## Consequences

- A new form is judged by points 1 and 2, and gets its row here in the same change.
- Each reader takes untrusted bytes: it has bounds, a fuzz target and a refusal for a damaged file.
- A form that is read and not written has no test out and back. It is compared with the same graph
  in a form that is.
- A database (SQLite, PostgreSQL) has no reader of its own: DuckDB reads it and gives its table
  (#95).

## What would change it

- Graphs that live in a form that is not in the table, and that no tool turns into one of these
  without a loss: the form is read.
- A next step, in another program, that no written form opens without a loss or a work: the form
  that opens it is written.
- A form whose reader cannot keep the budget, or cannot refuse a damaged file: it leaves the table.
