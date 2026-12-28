# ADR 0005: the WebGraph codec is an optional feature, not the storage

- **Status:** accepted
- **Open:** #720, the reader, the export and the archival tier; none of them is built

## Context

BVGraph, the codec of WebGraph, is the reference for compressed web graphs, and webgraph-rs is
its Rust form. It also brings LLP, an order of the nodes that makes files smaller. Many public
web graphs are published only in this format.

## Decision

The storage of Everygraph is its own (ADR 0004). webgraph-rs may come in only behind an optional
feature, for three uses: to read and write BVGraph files, to compute an LLP order, and to keep a
web graph in an archival form. The default build contains no webgraph code and no dependency of
it.

## Why

All figures are of one shared host and exploratory.

- **It is much smaller only on web graphs.** uk-2005 takes 2.11 bits an edge against 11.43
  with Stream VByte. On orkut it is 15.41 against 16.66.
- **It decodes 5 to 22 times slower** in a scan, at 1 and at 32 threads: about 100 million arcs
  a second on one core. An iteration of PageRank on orkut takes 3.5 times as long.
- **LLP helps and is slow.** It takes 26 % off the size of orkut in BVGraph, in about 9
  minutes.
- **It is hard to carry.** It has native dependencies that cannot be switched off (ADR 0001) and
  had four breaking releases in a year.

## Consequences

- Who needs the smallest file of a web graph will use the archival form and accept slow
  decoding. Every operation runs on the default storage, after an import.
- Today a graph that exists only as BVGraph must be turned into a list of edges by another tool.

## What would change it

- On the validation matrix (ADR 0030), the size of web graphs costs a user more than the time to
  decode them.
- webgraph-rs has a build in Rust alone that runs in WebAssembly, stable releases, and a decoder
  whose speed at 16 threads no longer outweighs its gain in size.
