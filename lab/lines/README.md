# Lines against a better reader of version 1 (#1049, ADR 0042)

One program holds the same graph as plain arrays, as version 1 of the adjacency with the best
reader found for it (`today` in the rows), and as lines, and runs the same kernels on the three
in turn. Quiet host (Ryzen 9 7950X, 16 cores), 2026-12-27, 01:01 to 01:08; graphs in memory;
exploratory.

| File | What it has |
|---|---|
| `rows.tsv` | One row a turn: graph, kernel, threads, form, turn, milliseconds, instructions and cycles (millions), hash of the result. `query` is a random read of lists; its hash changes with the threads, because each thread has its own reads |
| `tables.py` | `python3 tables.py rows.tsv`: the tables of the ADR |
| `sizes.txt` | Index and data of one adjacency, version 1 and lines, on each graph of the matrix; the memory of the index in bits a node. The rows of twitter-2010, of its symmetric form and of wdc-host-2012 are in the specification in #1049 |
| `damage.txt` | The part of the changed bits of the data that give a wrong list with no error |
| `lines_ref.py` | The format in plain Python. `python3 lines_ref.py example` and `edges` need nothing else |
| `trial.patch` | The Rust of the trial, on `crates/` at e82b23dbc. `examples/fair.rs` of `everygraph-kernels` is the program: `fair run NAME OUT-LISTS IN-LISTS THREADS KERNELS FORMS SECONDS TURNS ROWS` writes the rows |

`trial.patch` is a trial: its buffers are outside the ledger, it reads 64 bytes past the data,
and its errors name no node. The code of #1049 is written new. This directory goes when #1049
closes.
