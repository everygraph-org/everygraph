# ADR 0005: WebGraph files are read by our own code, and are never the storage

- **Status:** accepted
- **Open:** #720, the reader; it is not built

## Context

BVGraph, the codec of WebGraph, is the reference for compressed web graphs, and webgraph-rs is
its Rust form. Many public web graphs are published only in this format: those of the Laboratory
for Web Algorithmics, up to 92 billion links, and Software Heritage. Three graphs of our own
validation matrix are among them (uk-2005, twitter-2010, sk-2005).

## Decision

- **The storage of Everygraph is its own** (ADR 0004).
- **A small reader of our own, in every package, takes a `.graph` and `.properties` pair** as a
  source of the ingest, with no library of others. It reads the lists in order, from first to
  last, under the budget, and holds only the lists of the last nodes (the window). It needs no
  file of offsets.
- **It is a reader of untrusted bytes:** it has bounds and a fuzz target, and refuses a damaged
  file.
- **webgraph-rs is a tool of the tests only.** The product has no code of it, with any feature.
- **The product does not write this format.** Which files are read and written is
  [ADR 0046](0046-files-read-and-written.md).

## Why

All figures are of one shared host and exploratory.

- **As a storage it is smaller only on web graphs, and slow.** uk-2005 takes 2.11 bits an edge
  against 11.43 with Stream VByte; on orkut it is 15.41 against 16.66. A scan decodes 5 to 22
  times slower, at 1 and at 32 threads: about 100 million arcs a second on one core. An iteration
  of PageRank on orkut takes 3.5 times as long.
- **A reader in every package serves the person who has the file.** No installed package has an
  optional feature, so a reader behind one reaches nobody.
- **To read in order needs little:** the codes of the gaps and one window of lists. Random access,
  which needs the offsets, serves a storage and not an ingest.
- **webgraph-rs is hard to carry.** It has native dependencies that cannot be switched off
  (ADR 0001) and had four breaking releases in a year.
- **To write it gives a person nothing that they cannot have.** The tool of WebGraph makes the
  file from our CSV with one command (`webgraph from arcs`). Such a file holds the links alone: it
  loses names, weights and columns. Its small size comes from an order of the nodes, LLP, that the
  same tool computes: 26 % off the size of orkut, in about 9 minutes.

## Consequences

- Every operation runs on the default storage, after an import.
- The product has no archival form that is smaller than its own. #173 asks if one is worth it.
- Until the reader is built, a graph that exists only as BVGraph must be turned into a list of
  edges by another tool.

## What would change it

- On the validation matrix (ADR 0030), the size of web graphs costs a user more than the time to
  decode them: the storage is then looked at again.
- A graph too large to pass through a text, or a form of our own that is not small enough for an
  archive of web graphs (#173): the format is then written too.
