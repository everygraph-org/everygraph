# Idea: the map from the command line and Python

`everygraph map` and `everygraph open` are built (M5, M8 to M11; of M9, a phase that says what it
needs before it works: #1034). `g.map()` is not (#1033). The plan block, the phase lines and the
result block are in `docs/ux-contract.md` § 4, the names of the methods in `docs/api-sketch.md`
§ 3.8. This page has the words and the options that they leave open. A direction, not an
obligation; the figures of M1 to M6 are invented. Those of M8 to M11 are of com-youtube, from the
program that measures the phases (`map_bench`, 16 threads, a loaded host), or are marked. There is
no M7.

## M1. Names from a column

A region takes its name from its main node (ADR 0043). `--label COLUMN`, in Python
`g.map(label="COLUMN")`, names it from a column of the nodes instead: the most common value
among its members. A region whose most common value is missing keeps the name from its members.
The panel lists the top values with their exact counts. Issue #1033.

```console
$ everygraph map transfers.eg --label kind
```

```text
Exchanges                                          on the map: the value alone
  kind   exchange 1,204,118 · bridge 310,402       in the panel
```

A column that does not exist is the "missing column" error of `docs/ux-contract.md` § 6.1.

- Not `--names COLUMN`: the other pages call the column `label`.
- Not the two most common values: the names are longer, so fewer of them fit.

## M2. Layers: colour by a result or a property

The viewer reads a static file, so what it colours by is written into the map when the map is
built (`layers.*`, `docs/spec/egmap.md` § 5.6). `--layer NAME`, repeatable, in Python
`layers=["pagerank", "kind"]`, takes a stored result or a column of the nodes. With none, the
map has the colours of its regions only. The file then holds what was asked for and nothing
else: its size is known before, and a shared map shows no result that its author did not name.
Adding a layer keeps the communities, the hierarchy and the layout. Issue #1033.

```console
$ everygraph map transfers.eg --layer pagerank --layer kind
…
  communities  kept
  hierarchy    kept
  layout       kept
  tiles        ████████████████  1,204,118 tiles · 2 layers         1 min 31 s
```

```text
✗ No result or column named "pagerankk" in transfers.eg.

  Ways forward:
    --layer pagerank        a stored result
    --layer kind            a column of the nodes
    everygraph info transfers.eg
                            lists every result and column

Nothing was changed.
```

- Not every result and column by itself: the map grows by about 4 bytes a node for each, and an
  export then shows results that its author did not mean to share.

## M3. A summary map: the smallest group

`--reveal summary` writes regions and counts only. Every group of fewer than k nodes is merged
into a larger one, so that no hidden number comes out of a subtraction (#196).

- **The default is 10.** Statistical offices publish counts of people with a threshold between
  3 and 10; 10 is the careful end, and a region of fewer than 10 nodes is too small for a name
  on the map.
- **The option is `--smallest-group N`,** in Python `smallest_group=10`. The words are "groups
  of fewer than 10 are merged". The letter k stays in the specification: it says nothing to who
  reads a map.

```console
$ everygraph map transfers.eg --out shared.egmap --reveal summary
…
✓ shared.egmap · 212 MB · with viewer.html · 9 s
  reveals:   regions and counts only · groups of fewer than 10 are merged
  open it:   everygraph open shared.egmap
```

The caption of such a map says it too: `83 regions at this level · groups of fewer than 10
nodes are merged`.

Two different summaries of one graph can be compared to undo the merging. So a second one with
another smallest group, seed or option warns (#75):

```text
! A summary of this graph was already written with groups of fewer than
  10 merged. Two different summaries can be compared to find what each one
  hides: share only one of them.
```

## M4. What an export prints

The plan shows the size before anything is written, and the result says what the file reveals
and how to open it. There are no presets of detail: `--reveal summary` is the small file and
`--reveal full` the whole one. Issue #75.

```console
$ everygraph map transfers.eg --out shared.egmap --reveal full
…
✓ shared.egmap · 4.1 GB · with viewer.html · 14 s
  reveals:   every node and the links shown
  open it:   everygraph open shared.egmap
```

- Not `--detail regions|nodes|links`: a second axis beside `--reveal`, and a full map without
  links does not answer "who is connected to this node". It can come later without a change of
  the file.

## M5. `open`: no map, an older map, a shared folder

`everygraph open GRAPH` serves the map on this computer only (`docs/ux-contract.md` § 6.3).
Issues #1033, #75.

**No map yet: `open` refuses and names the command.** It never starts minutes of work that
nobody asked for, and the plan of `map` is seen before it runs.

```text
✗ transfers.eg has no map yet.

  Ways forward:
    everygraph map transfers.eg
                            builds it: communities, layout, tiles

Nothing was changed.
```

**A map older than its graph: `open` serves it and says so,** and so does "About this map" in
the viewer. It is still a true map of the graph that it was built from.

```text
Serving on http://127.0.0.1:7461/9f86d081884c7d659a2feaa0c55ad015/
For this computer only, and who has this address. Opening your browser.
The map was built before the last change to transfers.eg; to build it again:
  everygraph map transfers.eg
Ctrl-C to stop.
```

**A shared folder.** A browser does not let a page opened with a double click read the file
beside it. So `viewer.html` then shows one sentence and a button to choose the file (built), and
`everygraph open shared.egmap` serves any map file for who has the command.

**A port in use:** `open` takes the next free one and prints it. There is no option for it.

M11 has what `open` prints in each other case.

## M6. The map in Python, after an export

The text form of `Map` (`docs/api-sketch.md` § 3.8) has one line more for the layers and one for
each export, and no line for what does not exist. Issue #1033.

```text
>>> m
Map of transfers.eg · 6 zoom levels · 83 regions at the top level
  the 74 largest communities and 9 aggregates holding the other 31,886
  colours    by region · pagerank · kind
  shared     shared.egmap · regions and counts only · groups under 10 merged
  see it     m.show()
  share it   m.export("shared.egmap", reveal="summary")
```

## M8. `map`: the plan, the phases, the end

Issue #1033.

```console
$ everygraph map com-youtube.eg
com-youtube.eg · 43.1 MB · 1,134,890 nodes · 2,987,624 edges

  groups    by the links: each pair counts 1 (no weight column)

  machine   16 cores · 67 GB RAM (48 GB free) · 410 GB free on disk
  budget    47.2 GB memory (default)
  plan      in memory — the graph fits the memory budget
  needs     peak 350 MB for communities · no scratch
            com-youtube.eg grows by up to about 300 MB
            each later phase is checked when it starts, and may need scratch

  communities  ████████████████  5,440 · modularity 0.732                  4 s
  hierarchy    ████████████████  6 levels · 95,488 groups                  6 s
  layout       ████████████████                                            3 s
  tiles        ████████████████  21,787 tiles                             19 s

✓ com-youtube.egmap · 83.6 MB · 33 s
  open it:   everygraph open com-youtube.eg
```

- **The plan is printed for every map,** however small the graph: a map is four phases of work.
- **`groups`** says what the nodes were grouped by, for the map says it too: `by value: each pair
  counts the sum of value`. Without a weight column it is `by the links`, and each pair counts its
  edges where some pair has more than one, else 1. With `--no-weight` each pair counts 1.
- **`needs` names the phase that it speaks of.** One figure for the four would be a false one until
  each phase declares its memory (#1034). Then the line is `needs     peak 350 MB · no scratch`, and
  the second line goes.
- **The file of the graph grows by what the phases keep,** and the plan says by how much at the most:
  what a graph without any structure takes, whose groups have links to all others. This one grows by
  55 MB. How many links the groups have is known once they are found, so there is no closer figure
  before the work. A disk with less room is a warning, before the work and again before the scratch.
- `6 levels`, not `6 zoom levels`: they are the levels of the groups. This map has zooms 0 to 10.
- The line `share it:` comes with the option that it names (#75).
- **After an ingest the hint is** `next: everygraph map com-youtube.eg`, in place of `info`: the map
  is what a person wants to see first, and `info` is in the help.

A dry run ends with what would be made:

```text
  phases    communities → hierarchy → layout → tiles
  result    com-youtube.egmap; communities, hierarchy, layout kept in com-youtube.eg

Dry run: nothing was written.
  to run it: the same command without --dry-run
```

**The same command after a stop or a refusal** goes on from the phases that are in the graph's file:

```text
  communities  ████████████████  5,440 · modularity 0.732                 kept
  hierarchy    ████████████████  6 levels · 95,488 groups                 kept
  layout       ████████████████                                            3 s
  tiles        ████████████████  21,787 tiles                             19 s
```

**When the map is there and current,** nothing is built, and the status is 0:

```text
com-youtube.egmap is up to date with com-youtube.eg: nothing was built.
  open it:   everygraph open com-youtube.eg
```

- Not a refusal with `--overwrite`: a map is made from its graph, so an older one is replaced. A file
  of that name that is no map is refused as any other output is.
- **A map of another graph is replaced too,** and the end says so in a line: `q.eg` and `q.graph` both
  have `q.egmap`. A map of this graph before it changed looks the same, so the line says what is sure:

```text
✓ q.egmap · 83.6 MB · 33 s
  it took the place of the map "q.graph", which was of other data
  open it:   everygraph open q.eg
```

- `--recompute` runs the four phases again, and the file grows as much again: what is replaced stays in
  it until `everygraph compact`. After a stop or a refusal the way on leaves the option out, for what
  ended is made: `run the same command without --recompute`.
- **Who reads the graph reads its map:** the map has the mode of the graph's file, and what is
  unfinished is for the user alone.
- **A second map of the graph while the first is made** is refused before its work, `Another program is
  writing com-youtube.egmap.`, with the way `run the same command again once it has finished`.

**`--json`** gives the file document (`docs/ux-contract.md` § 4.7):

```json
{
  "schema": 1,
  "job": "7c1e04b9a2f35d68",
  "operation": "map",
  "made": {"path": "com-youtube.egmap", "kind": "map", "bytes": 83586520},
  "counts": {
    "nodes": 1134890, "edges": 2987624, "communities": 5440,
    "levels": 6, "groups": 95488, "tiles": 21787
  },
  "dropped": {},
  "kept": ["communities", "hierarchy"],
  "elapsed_seconds": 32.7,
  "map": {
    "name": "com-youtube.eg", "description": "",
    "credit": "com-youtube.ungraph.txt.gz", "weight": "edges"
  }
}
```

**In Python** (#1033) the same blocks are printed, and `g.map()` returns the `Map`:

```text
>>> m = g.map(memory="8GB")
>>> m
Map of com-youtube.eg · 6 levels · 95,488 groups
  see it     m.show(), or: everygraph open com-youtube.eg
```

**`info` has one line for the map.** Today it has one for each stored part, with the names of the
program (`map (deterministic, fan_out 64, …`), 190 columns wide:

```text
  computed so far, dates in UTC
    map       23.9 MB · 6 levels · 95,488 groups · 13 s · 2026-12-30 · just now
```

## M9. `map` when it does not fit

**Before any work,** the refusal of its first phase is that of `run communities`, in the name of the
map. The ways are those of O16 of [`operations.md`](operations.md).

```text
✗ Not enough memory for this step.

  communities, the first phase of the map, needs at least 200 MB on 16 threads
  to count its first quotient graph. Its worst case is 351 MB. The budget is
  100 MB.

  Ways forward:
    --memory 320MB          enough for communities, whatever it counts;
                            a later phase may need more
    --memory 170MB          at least this; it goes on if what it counts fits

Nothing was changed.
```

**Between two phases** the finished ones are in the graph's file, so the last line says so and the
same command goes on from there. A phase that declares its memory names the smallest budget. The
figures are those of the layout of com-youtube on 1 thread; the budget is an example:

```text
✗ Not enough memory to go on.

  layout, the third phase of the map, needs 115 MB on 1 thread. The budget is
  100 MB.

  Ways forward:
    --memory 120MB          the smallest budget that works for layout;
                            a later phase may need more

Kept communities, hierarchy in com-youtube.eg: run the same command again with
more memory.
```

`hierarchy` declares nothing yet (#1034): it is stopped by its budget, on 1 thread, and says what it
held. The figures are examples:

```text
✗ Not enough memory to go on.

  hierarchy, the second phase of the map, needs at least 302 MB: how much in
  all is not known before it ends. The budget is 250 MB.

  Ways forward:
    --memory 310MB          at least this; it may need more

Kept communities in com-youtube.eg: run the same command again with more memory.
```

- In `--json` it is `InsufficientBudget` with `"when": "checkpoint"`, `step` the phase, and `kept`
  with its `phases` and `path`, the graph's file; `smallest_budget_bytes` is null where the words
  are `at least`. In Python the ways are `g.map(memory="310MB")`.
- Not a map with fewer levels, or without its links, as a way: it would be another map, and nobody
  asked for it. Not `--threads 1`: each phase lowers the threads by itself. `hierarchy` finds out as it
  works that they are too many, and starts again on half of them.
- Where no phase is kept the headline is `Not enough memory for this step.`: there is nothing to go on
  from.

**The disk** refuses a phase when it is full, with the words that every file has. What `tiles`
writes is not counted before, so a disk that may be too small for its scratch is a warning:

```text
✗ Not enough disk space to go on.

  tiles could not write com-youtube.egmap: its disk is full.

  Ways forward:
    free some room          on that disk

Kept communities, hierarchy, layout in com-youtube.eg: once there is room, run
the same command again.
```

**A graph's file that cannot be written** does not stop a map. One line says it before the work:

```text
! The phases will not be kept in g.eg: the file cannot be written.
```

## M10. The name, the description and the credit

A map says what it is above the picture, and in a link that somebody sends. Three options, in Python
`g.map(name=…, description=…, credit=…)`:

```console
$ everygraph map com-youtube.eg --name "Friends on YouTube" \
      --description "Who follows whom, 2006" \
      --credit "SNAP, com-Youtube"
```

| Option | Where it shows | Left out |
|---|---|---|
| `--name TEXT` | the bar at the top, the title of the page | the name of the graph's file, `com-youtube.eg` |
| `--description TEXT` | under the name, in "About this map" (#78) | none: nothing is made up |
| `--credit TEXT` | the end of the caption of a figure; "About this map" (#78) | the name of the file that was read, `com-youtube.ungraph.txt.gz` |

- A name of a file, never its path: a path has the name of a person or of a customer in it.
- Another name for a map that is there keeps the three phases, and writes the map file again.
  Without the options the texts of the map that is there stay.
- Each is one line of text:

```text
✗ --name has more than one line.

  Ways forward:
    --description TEXT      for a longer text; it is one line too

Nothing was changed. Exit status 2.
```

- Not `--title`: the metadata of the map and `docs/spec/egmap.md` say `name`. Not `--source` for the
  credit: on `ingest` it is the column of the source.

## M11. A small graph, and `open`

**A graph with no node** has a map, and the end says what it shows. Its size is from a run:

```text
  communities  ████████████████  0                                      0.3 ms
  hierarchy    ████████████████  0 levels                                43 ms
  layout       ████████████████                                         6.3 ms
  tiles        ████████████████  4 tiles                                 29 ms

✓ empty.egmap · 17.2 kB · 79 ms
  it has no node to show: it says "This graph has no nodes."
  open it:   everygraph open empty.eg
```

- Not a refusal: a script that makes a map for each day must not stop at a day with nothing in it.
- A graph whose nodes have no edge, or that has one node, needs no word of its own.

**`open`** prints the address and stays until Ctrl-C:

```console
$ everygraph open com-youtube.eg
Serving on http://127.0.0.1:7461/9f86d081884c7d659a2feaa0c55ad015/
For this computer only, and who has this address. Opening your browser.
Ctrl-C to stop.
^C
Stopped serving.
```

- **The address has a secret, another one at each start.** On a computer that several people use, each
  of them reaches 127.0.0.1, and a map has every identifier of its graph. Without the whole address
  the server answers 404 to everything, and does not say that it has a map.
- **Ctrl-C is its end, not a failure:** the status is 0. Every other command has 130.
- `everygraph open com-youtube.egmap` does the same with the file itself.
- In Python `m.show()` prints the first two lines, returns, and serves until Python ends.

**Where no browser can be opened,** as over SSH, the address is what is left to use:

```text
Serving on http://127.0.0.1:7461/9f86d081884c7d659a2feaa0c55ad015/
For this computer only, and who has this address.
No browser opened here: open the address in one. From another computer, first:
  ssh -L 7461:127.0.0.1:7461 THIS_COMPUTER
Ctrl-C to stop.
```

- Not an option that listens on every address: the address and the map would go over the network as
  they are, and who reads them there would have each identifier.

**A file that `open` cannot show:**

```text
✗ pay.csv is not a graph file or a map.

  Ways forward:
    everygraph ingest pay.csv
                            reads it as a table of edges

Nothing was changed.
```

```text
✗ Cannot read com-youtube.egmap: an earlier version of Everygraph wrote it.

  Ways forward:
    everygraph map com-youtube.eg
                            builds it again

Nothing was changed.
```

**With `--json`** the first line of standard output is a document, for a program that starts the
server and opens the page itself. No browser is opened then:

```json
{
  "schema": 1,
  "operation": "open",
  "serving": "http://127.0.0.1:7461/9f86d081884c7d659a2feaa0c55ad015/",
  "map": "com-youtube.egmap",
  "current": true
}
```

- `current` is `false` for a map older than its graph, and `null` where a map file was given: its
  graph is not known then.
- Not `--no-browser`: who wants no browser is a program, and a program takes `--json`.
- The browser is started with another address, which leads to the page once, and only a program of the
  user who started the server: the other users of the computer can list the arguments of a program.
  Where the system does not say whose program asks, no browser is started, as over SSH.
