# ADR 0028: the adjacency stores each pair once, and its events stand beside it

- **Status:** accepted
- **Open:** #1037, windows of time, and #94, values by bucket of time
- **Open:** #111, data added to a graph file as segments
- **Open:** #439, the cost of the events in the build, on a graph with repeated pairs

## Context

In transactions, messages and citations with a time, one pair of nodes has many edges. Most
analysis asks about pairs; a window of time asks about each edge. Both must be fast, and by
default no row of the input is lost.

## Decision

- **An adjacency stores pairs.** Each list holds each neighbour once, in increasing order.
- **The events of a pair stand beside it.** When some pair has more than one event, the section
  `.events` gives the first event of each pair (`docs/spec/eg-adjacency.md` § 3.1). The events
  of a pair are in the order of time, then of the input, the same from both its ends.
- **A column of the edges is per event or per pair.** A time is per event. A sum over the events
  of a pair is per pair, and it is what a weighted kernel reads. Kernels read pairs, never
  events.
- **A graph without a repeated pair has no `.events` section** and pays nothing. A flag in the
  index says that the section exists, so a file that lost it is damaged, not another graph.
- **An id of an edge is itself a column per event.** Columns that are wide or rarely read stand
  behind it.
- **The identity of a graph covers how many times each pair repeats,** wherever that is stored.
  So the same rows kept as events or summed are one graph, and a result of one serves the other
  (`docs/spec/eg-container.md` § 6).
- **The order of a sum that enters a result** follows ranges of nodes fixed by the graph, never
  the storage, the threads or the budget.

**Rules for a graph file that grows** (#111; the format reserves what they need, no code writes
it):

- *One batch is one run* with its own lists and events. The runs before it are not written
  again.
- *A merged run is byte-identical* to the run that an encoder writes for the same events, so
  `verify` can check a merge.
- *The sum of a pair is exact over all runs:* the newest run that touches a pair stores its sums
  over all. A graph with rows already summed in floating point cannot grow.
- *Statistics are kept for each run and for the whole graph,* and are never found again from the
  older runs.
- *The order of the nodes* is the base, then the new nodes of each run as its input names them.
- *The identity is a chain over the batches,* `id_k = BLAKE3(id_{k−1} ‖ digest_k)`. A merge
  never changes it, so it loses no stored result.
- *An edge id is given once and kept,* and no id is used again. An event that is withdrawn
  leaves a gap.
- *A result depends on the batches,* not on how the runs were merged.

## Why

- **The history costs nothing to who does not use it.** With one entry for each event, every
  kernel would decode every event, remove the repeats and count them, on each pass, and a degree
  would not come from the index.
- **It is not about space.** By arithmetic the section takes `1 + r` bits for a pair with `r`
  events on average below 2, and about `3 + log2 r` above.
- **Growth.** A new event of an old pair goes in a new run, and the list of the pair stays as it
  is. Iceberg and Delta keep the same two rules: a compaction does not change the data, and an
  id of a row is copied, not made again.

Weighed, and not taken:

- *equal neighbours in a list:* one section less, and the costs above for every kernel;
- *events only behind an edge id:* a window would still need the way from a pair to its events;
- *one row for each pair by default:* the times would be lost.

Nothing was measured on a graph with repeated pairs.

## Consequences

- `num_edges`, `edges()` and windows of time read the events. Everything else reads pairs.
- A view on a window counts the repeats and the sums again, from the events that it keeps.
- A summed graph has a column of the counts, and no events.

## What would change it

- On a graph in time with repeated pairs, the section takes more than `3 + log2 r` bits for a
  pair, or a window over it is slower than a scan of one entry for each event by more than the
  kernels gain.
- Kernels that need every event become common.
