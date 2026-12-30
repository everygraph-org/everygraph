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
- **All the data is invented,** to show the shape: names, counts, sizes and times.
- The HTML pages open from the disk, in light and in dark. They read their colours and type
  from [`../system/tokens.css`](../system/tokens.css).

| Page | What it sketches | Issues |
|---|---|---|
| [`viewer.html`](viewer.html) | the whole viewer: search, colour by a result, legend, time, share, compact density, phone | #72, #1129, #78, #79, #74, #75 |
| [`map-states.html`](map-states.html) | the map for the keyboard and a screen reader; the name beside the focus; a link made on another map | #72, #197 |
| [`overview.html`](overview.html) | the matrix: how a region's parts are connected, beside the map | #504 |
| [`map.md`](map.md) | `map` and `open` on the command line and in Python: names, layers, summaries, the embed | #722, #1031, #1032, #1033, #75, #196 |
| [`node-types.md`](node-types.md) | the first rows of one type of node; a column that gives the type of each row | #984 |
| [`operations.md`](operations.md) | `distances`, `reach`, `eigenvector`; which rows come first; what `degrees` counts | #440, #1027, #837, #1178 |
| [`own-data.md`](own-data.md) | a table in memory; a dataset in Parquet and a table of nodes | #1025, #33 |
| [`queries.md`](queries.md) | `everygraph query`: neighbours, steps, one edge, what two nodes share, the edges between two sets; nodes from a file or a pipe; an answer cut short | #840 |
| [`release.md`](release.md) | the page of a release: the names of the programs to download, how to check one, what macOS and Windows show | #1125 |
| [`refusals.md`](refusals.md) | two drives; a graph that the budget does not open; an ingest with no memory figure, or with its scratch in memory; memory that the system does not give | #1027, #874, #298, #1022 |
