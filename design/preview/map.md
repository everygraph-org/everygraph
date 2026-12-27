# Preview — the map from the command line and Python: names, layers, summaries, sharing

**Approved by the owner on 2026-12-09: the ★ forms** (#458; `design/DECISIONS.md`). Seven places where building
the map of F4 needs words or options that no approved page gives. Each choice draws two
or three forms; the recommended one is first, marked ★, with its reason. The viewer's states that `style/viewer.html` does not
show are drawn in [`style/map-states.html`](style/map-states.html).

**The figures are invented** to show the shape, on the machine and the graph of
`cli.md` § 1 (`transfers.eg`, 212,418,907 addresses). Every line fits 80 columns. What
is already approved is not drawn again: the plan block, the four phase lines and the
result block of `map` (`docs/ux-contract.md` § 4.1, § 4.4), the notice of `open`
(§ 6.3), `--out` with `--reveal` (`docs/api-sketch.md` § 3.8).

| | Choice | Issue that waits for it |
|---|---|---|
| [M1](#m1-the-names-of-regions) | how a region gets its name, and the option that chooses a column | #69 (tile builder), #1031 (layers and names), #1033 (`--label`, `label=`) |
| [M2](#m2-layers-colour-by-a-result-or-a-property) | how a result or a property becomes a colour of the map | #1031, #1033 |
| [M3](#m3-a-summary-map-the-smallest-group) | the smallest group of a summary map: its option, its default, its words | #196 (summary export), #75 (the warning) |
| [M4](#m4-what-an-export-prints-and-detail-presets) | what an export prints, and whether it has detail presets | #75 (static export) |
| [M5](#m5-open-when-there-is-no-map-an-old-map-a-shared-folder) | `open` with no map, with a map older than its graph, on a shared folder | #722 (map entry points), #75 |
| [M6](#m6-the-embed) | the element that embeds a map in a page | #1032, #75 |
| [M7](#m7-the-map-in-python-after-an-export) | `Map`'s text form once it has layers and exports | #1033 |

---

## M1. The names of regions

Approved (`choices.md` B3): a region is named automatically from its most central
members, or from a column the user chooses, with "Region 1842" as the fallback. Not
drawn: what "most central" is, the option's name, and what a name from a column reads
like. The names are computed once, at build, and are part of the map file.

> **M1a — "most central", for the automatic name.**
> ★ **A. The most connected members**, by degree. *It needs no extra phase: the degrees
> are in the graph file. The map's bytes then depend only on the graph and the options,
> never on which results happen to be stored.*

```text
Brasil                                   the main members: at most three, one a line,
Portugal                                 as many as fit inside the disc,
Japão                                    and the count below
19,711
#3 · 4,118,306                           a region with no member that stands out:
                                         its key in its parent, and its count

Brasil, Portugal, Japão and 19,708 other nodes        in the panel, and for a screen reader
```

> **B. By PageRank**, computed as a fifth phase of `map` (`ranking`, one more line and
> about ten more passes over the edges). *A better "central" on graphs where a few
> spam hubs have the highest degree; it costs time on every map.*

> **M1b — a name from a column.**
> ★ **A. `--label COLUMN`** (`g.map(label="COLUMN")`): a region takes the most common
> value of that node column among its members; a region whose most common value is
> missing keeps its automatic name. The panel lists the top values with exact counts.
> *One word, the same as the column's role; "the most common value" is a count, with no
> threshold to tune.*

```console
$ everygraph map transfers.eg --label kind
```

```text
Exchanges                                on the map: the value alone
  kind      exchange 1,204,118 · bridge 310,402 · other 96,055   in the panel
```

> **B. `--names COLUMN`**, the same rule. *Says what it is for; but the previews and the
> API already call the column `label` (story 6, `choices.md` B3).*
>
> **C. The two most common values** on the map ("exchange, bridge"). *More informative
> for mixed regions; longer labels, fewer of them fit.*

- A column that does not exist is the approved "missing column" error (§ 6.1).
- The fallback "Region 1842" of B3 becomes the key decided on 2026-11-26 (`#3`: third
  largest in its parent), which the Connections panel already uses.

## M2. Layers: colour by a result or a property

The approved viewer colours the map by region, by an attribute or by a metric
(`viewer.html`, colour modes). In 0.1 the viewer reads a static file, so what it can
colour by must be written into the map at build (`layers.*`, `docs/spec/egmap.md`
§ 5.6). Not drawn: how the user says which.

> **M2 — which results and properties a map carries.**
> ★ **A. Named at build: `--layer NAME`, repeatable** (`g.map(layers=["pagerank",
> "kind"])`). `NAME` is a stored result or a node column. With none, the map has the
> region colours only. Adding a layer to an existing map keeps the four phases and
> rewrites only the map file. *The file holds what was asked for and nothing else: its
> size is predictable, and a shared map reveals no result its author did not name.*

```console
$ everygraph map transfers.eg --layer pagerank --layer kind
transfers.eg · 9.3 GB · 212,418,907 nodes · 1,830,397,917 edges

  machine   16 cores · 61 GB RAM (16 GB free) · 1.4 TB free on disk
  budget    8.0 GB memory (default)
  plan      edges on disk, read in passes — the graph is 1.2× the memory budget
  needs     peak 2.1 GB · 3.0 GB scratch · result 5.8 GB

  communities  kept
  hierarchy    kept
  layout       kept
  tiles        ████████████████  1,204,118 tiles · 2 layers          1 min 31 s

✓ transfers.egmap · 5.8 GB · 1 min 31 s
  open it:   everygraph open transfers.eg
  share it:  everygraph map transfers.eg --out shared.egmap --reveal summary
```

> **B. Every stored result and every node column**, automatically. *Nothing to type;
> but the map grows with every result (about 4 bytes a node each), is rebuilt after
> each new result, and an export carries results the author may not want to share.*
>
> **C. None in 0.1**: colour by region only; layers come with the live map of 0.2.
> *Least work; the approved "colour by attribute" and "colour by metric" states would
> not exist in 0.1.*

- A name that is neither a stored result nor a column is an error with the names that
  exist, in the approved form:

```text
✗ No result or column named "pagerankk" in transfers.eg.

  Ways forward:
    --layer pagerank        a stored result
    --layer kind            a column of the nodes
    everygraph info transfers.eg
                            lists every result and column

Nothing was changed.
```

## M3. A summary map: the smallest group

Approved: a map written for sharing says what it reveals; `--reveal summary` holds
regions and counts only (`design/DECISIONS.md`, "What a shared map reveals"). The rule
that makes it safe merges every group of fewer than **k** addresses into a larger one,
so no shown number can be subtracted to find a hidden one
(#196). Not drawn: k's default, its option, and the
words.

> **M3a — the default smallest group.**
> ★ **A. 10.** *The threshold most statistical offices publish with for counts of
> people is between 3 and 10 (the handbook cited in the issue); 10 is the cautious end,
> and a map's regions of fewer than 10 addresses are below what its labels can show
> anyway.*
>
> **B. 5.** *More detail in small graphs; closer to the least the offices accept.*
>
> **C. No default: `--reveal summary` needs the option below.** *Nothing is chosen for
> the user, as with `--reveal`; one more thing to type for a choice few can judge.*

> **M3b — the option and the words.**
> ★ **A. `--smallest-group N`** (`m.export(…, reveal="summary", smallest_group=10)`),
> and "groups of fewer than 10 are merged" wherever the map says it. *Says what the
> number is in the user's words; "k" stays in the specification.*

```console
$ everygraph map transfers.eg --out shared.egmap --reveal summary
  communities  kept
  hierarchy    kept
  layout       kept
  tiles        ████████████████  18,402 tiles                              9 s

✓ shared.egmap · 212 MB · with viewer.html · 9 s
  reveals:   regions and counts only · groups of fewer than 10 are merged
  open it:   everygraph open shared.egmap
```

```text
83 regions at this level · groups of fewer than 10 addresses are merged ·
no links drawn until you select something        the caption of a summary map
```

> **B. `--k N`** and "k = 10" in the caption. *The literature's letter; says nothing
> to a reader of the map.*

- A second summary of the same graph with another smallest group, seed or options
  warns, because two summaries can be compared to undo the merging:

```text
! A summary of this graph was already written with groups of fewer than 10
  merged. Two different summaries can be compared to find what each one hides:
  share only one of them.
```

## M4. What an export prints, and detail presets

#75 asked for "detail presets with the output size
shown before export". The plan block already shows the size before anything is written
(`needs … result 212 MB`), and the two values of `--reveal` are already a small and a
whole file.

> **M4 — presets.**
> ★ **A. None in 0.1.** `--reveal summary` is the small file and `--reveal full` the
> whole one; the plan shows the size first; the result block says what the file reveals
> and how to open it (drawn in M3; the `open it:` line exists only with M5c's A, and the
> hosting recipes are a page of the documentation, not a hint: a hint is a command). *One choice instead of two that
> overlap; a preset can be added later without changing a file.*
>
> **B. `--detail regions|nodes|links`** for a full map: regions only, regions and
> nodes, or everything with the links of every node (the largest part of a full map).
> *A full map that fits a small host; a second axis beside `--reveal`, and a full map
> without links answers "who is connected to this address" with nothing.*

```console
$ everygraph map transfers.eg --out shared.egmap --reveal full
  …
✓ shared.egmap · 4.1 GB · with viewer.html · 14 s
  reveals:   every address and the links shown
  open it:   everygraph open shared.egmap
```

## M5. `open` when there is no map, an old map, a shared folder

Approved: `everygraph open GRAPH` serves the map on this computer only and prints the
notice of § 6.3. Not drawn: the cases below.

> **M5a — `open` on a graph that has no map yet.**
> ★ **A. It refuses and names the command.** *`open` then never starts minutes of
> work that the user did not ask for; the plan of `map` is seen before it runs.*

```text
✗ transfers.eg has no map yet.

  Ways forward:
    everygraph map transfers.eg
                            builds it: communities, layout, tiles

Nothing was changed.
```

> **B. It builds the map first**, printing the plan and the phases of `map`, then
> serves it. *One command from a graph to the browser; `open` becomes a long job with
> a budget.*

> **M5b — the map is older than its graph** (edges were appended since).
> ★ **A. It serves the map and says so in one line**, and the viewer's "About this
> map" says the same. *The old map is still a true map of the graph it was built
> from; refusing would force a rebuild to look at anything.*

```text
Serving on http://127.0.0.1:7461 (this computer only) — opening your browser.
The map was built before the last change to transfers.eg; rebuild it with
  everygraph map transfers.eg
Ctrl-C to stop.
```

> **B. It refuses** until the map is rebuilt.

> **M5c — a shared folder on the recipient's computer.** A browser does not let
> `viewer.html`, opened by a double click, read the map beside it.
> ★ **A. Both: the page asks for the file, and `open` takes a map.** Opened from a
> folder, `viewer.html` shows one sentence and a button ("This page was opened from a
> folder. Choose the map file beside it: shared.egmap"), drawn in
> `style/map-states.html` § V3; and `everygraph open shared.egmap` serves any map
> file for those who have the command. *Works for a recipient with nothing
> installed, in two clicks, and in one command for the others.*
>
> **B. Only the page's button.** *One way; `open` keeps one meaning (a graph's map).*

- A port in use: `open` takes the next free one and prints it in the notice; no option
  in 0.1.

## M6. The embed

Approved: the share dialog's `<iframe>` snippet and the look of an embedded map
(`style/export.html` § 4). #75 adds a web component
for pages that load the viewer as a module. Not drawn: its name.

> **M6 — the element.**
> ★ **A. `<everygraph-map src="shared.egmap">`.** *The product's name and the thing
> shown; the attributes are the URL's state (`select`, `colour`), so a link and an
> embed are written the same way.*
>
> **B. `<eg-map>`.** *Shorter; `eg` is the alias of the Python import only (the
> spelling row of 2026-11-25).*

```html
<script type="module" src="viewer.js"></script>
<everygraph-map src="shared.egmap" select="5" style="height: 520px"></everygraph-map>
```

## M7. The map in Python, after an export

Approved: the text form of story 5 (`docs/api-sketch.md`). With M2 and M3 a map can
have layers and summaries; the form says so in the same lines.

> **M7 — `Map`'s text form.**
> ★ **A. One line more for each thing that exists**, none when it does not.

```text
>>> m
Map of transfers.eg · 6 zoom levels · 83 regions at the top level
  the 74 largest communities and 9 aggregates holding the other 31,886
  colours    by region · pagerank · kind
  shared     shared.egmap · regions and counts only · groups under 10 merged
  see it     m.show(), or: everygraph open transfers.eg
  share it   m.export("shared.egmap", reveal="summary")
```

> **B. As approved, unchanged**; layers and exports are read from `g.info()`.

- The `see it` line changes with either choice: in 0.1 a notebook shows this text form
  and `m.show()` opens the viewer (the row of 2026-11-30 on the widget), so the line
  names `m.show()`.
