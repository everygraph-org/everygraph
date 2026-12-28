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
- **All the data is invented,** to show the shape: names, counts, sizes and times. Only the
  pictures of [`page.md`](page.md) are of real maps.
- The HTML pages open from the disk, in light and in dark. They read their colours and type
  from [`../system/tokens.css`](../system/tokens.css).

| Page | What it sketches | Issues |
|---|---|---|
| [`viewer.html`](viewer.html) | the whole viewer: search, colour by a result, legend, time, share, compact density, phone | #72, #1129, #78, #79, #74, #75 |
| [`page.md`](page.md) | the page around the map: the bar, the panel at the first view, one name for each group; pictures of a try on real maps | #1149, #1124 |
| [`map-states.html`](map-states.html) | the map for the keyboard and a screen reader; the name beside the focus; a link made on another map | #72, #197 |
| [`overview.html`](overview.html) | the matrix: how a region's parts are connected, beside the map | #504 |
| [`map.md`](map.md) | `map` and `open` on the command line and in Python: names, layers, summaries, the embed | #722, #1031, #1032, #1033, #75, #196 |
| [`node-types.md`](node-types.md) | two types of node in one table | #984 |
| [`operations.md`](operations.md) | `distances`, `reach`, `eigenvector`; which rows come first; a result that is not kept | #440, #1024, #837 |
| [`own-data.md`](own-data.md) | a table in memory | #1025 |
| [`verify.md`](verify.md) | what `verify`, `info` and a run say of a damaged graph file | #1141 |
| [`refusals.md`](refusals.md) | two drives; a file that does not fit beside its run; a run that counts twice | #1027, #1021 |
