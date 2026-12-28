# Idea: the map from the command line and Python

`everygraph map` and `everygraph open` are not built (#722), nor `g.map()` (#1033). The plan
block, the phase lines and the result block are in `docs/ux-contract.md` § 4, the names of the
methods in `docs/api-sketch.md` § 3.8. This page sketches the words and the options that they
leave open. A direction, not an obligation; the figures are invented.

## M1. Names from a column

A region takes its name from its main members (ADR 0043). `--label COLUMN`, in Python
`g.map(label="COLUMN")`, names it from a column of the nodes instead: the most common value
among its members. A region whose most common value is missing keeps the name from its members.
The panel lists the top values with their exact counts. Issues #1031, #1033.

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
Adding a layer keeps the communities, the hierarchy and the layout. Issues #1031, #1033.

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
Issues #722, #75.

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
Serving on http://127.0.0.1:7461 (this computer only) — opening your browser.
The map was built before the last change to transfers.eg; rebuild it with
  everygraph map transfers.eg
Ctrl-C to stop.
```

**A shared folder.** A browser does not let a page opened with a double click read the file
beside it. So `viewer.html` then shows one sentence and a button to choose the file (built), and
`everygraph open shared.egmap` serves any map file for who has the command.

**A port in use:** `open` takes the next free one and prints it. There is no option for it.

## M6. The embed

`<everygraph-map src="shared.egmap">` shows a map in another page: the name of the product and
the thing shown. Its attributes are the state in the viewer's address, so a link and an embed
are written the same way. The look is in
[`../system/pages/export.html`](../system/pages/export.html). Issue #1032.

```html
<script type="module" src="viewer.js"></script>
<everygraph-map src="shared.egmap" select="5" style="height: 520px">
</everygraph-map>
```

- Not `<eg-map>`: `eg` is only the short name of the Python import.

## M7. The map in Python, after an export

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
