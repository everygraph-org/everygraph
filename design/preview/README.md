# Ideas for what is not built

This folder holds sketches of things that Everygraph does not have yet. **A page here is a
direction, not an obligation.** It shows one way that was thought through, so that the builder
does not start from nothing. The builder may do better: say what is better and why, change the
page, and write the rule that results in [`../DECISIONS.md`](../DECISIONS.md) or in the document
that owns it.

- **A visible change has a page here before it is built.** Few pages: add to one that exists.
- **When a thing is built, it leaves this folder.** Its words are then in
  `docs/ux-contract.md`, its names in `docs/api-sketch.md`, its look in
  [`../system/`](../system/README.md).
- **The data is invented,** to show the shape: names, counts, sizes and times. A page that has
  figures of runs says which.
- The HTML pages open from the disk, in light and in dark. They read their colours and type
  from [`../system/tokens.css`](../system/tokens.css).

| Page | What it sketches | Issues |
|---|---|---|
| [`viewer.html`](viewer.html) | the whole viewer: time, share, compact density, phone; an older drawing of the search and the colour, which are built in another form | #78, #79, #74, #75 |
| [`map-states.html`](map-states.html) | the list of the groups beside the focus, and what a screen reader hears | #197 |
| [`overview.html`](overview.html) | the matrix: how a region's parts are connected, beside the map | #504 |
| [`map.md`](map.md) | `map` and `open` on the command line and in Python: plan, progress and end, a map that does not fit, no node, names, layers, summaries | #722, #1033, #75, #196 |
| [`operations.md`](operations.md) | `distances`, `reach`, `eigenvector`; which rows come first; what `degrees` counts; what a plan says of the memory: pages beside the budget, a count, why the edges stay on disk, reading again, the steps, a worst case | #440, #1027, #837, #1178 |
| [`own-data.md`](own-data.md) | a table in memory and what is refused; a dataset in Parquet, a table of nodes, more than one file; the type of an edge; rows left out; DECIMAL | #1025, #839, #33 |
| [`release.md`](release.md) | the page of a release: the names of the programs to download, how to check one, what macOS and Windows show | #1125 |
| [`ingest-progress.md`](ingest-progress.md) | what an ingest counts while it runs | #1022 |
| [`refusals.md`](refusals.md) | two drives; a graph that the budget does not open; an ingest with no memory figure, or with its scratch in memory; memory that the system does not give; a container; `EVERYGRAPH_MEMORY`; a file in use; a wide table; names that are not UTF-8; rounded weights | #1027, #874, #298, #1022, #837, #839 |
