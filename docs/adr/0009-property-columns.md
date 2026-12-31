# ADR 0009: properties are Arrow columns, beside the lists when a kernel reads them

- **Status:** accepted
- **Open:** #839, the edge type and the columns that nobody declared
- **Open:** #1131, the cost of a weight column on weighted graphs

## Context

A kernel reads a small property, such as a weight or a time, at every edge it visits. A user can
attach many more, wide or rarely read. An undirected edge appears in two lists, so its property
can be stored at both ends, or once behind an edge id.

## Decision

Every property is a column in Arrow's form. `docs/spec/eg-columns.md` owns the bytes and the
names.

- **A hot column lies beside the adjacency,** in the order of its lists, and is stored at both
  ends of an edge. It has one value **per pair**, found by the entry offset (the summed weight
  of a pair, which kernels read), or one **per event**, found by the event offset (the time and
  the weight of each row). ADR 0028 says what a pair and an event are.
- **A cold column is stored once for each edge,** in the order of the input. An edge id for each
  event leads to it: `u32` below 2^32 events, `u64` from there.
- **The user says which columns are hot,** by naming the weight, the time and the edge type when
  the graph is read. The engine does not guess.

## Why

- **An edge id costs a random read for each edge.** Weighted PageRank on orkut takes 1.7 times
  as long through an edge id at 4 threads, and 2.1 times at 32 (one kernel, one graph,
  exploratory).
- **To store a column twice costs little when it is small.** For columns of `P` bytes in all,
  two copies take `2·P` bytes an edge, and an edge id `8 + P`. The edge id is smaller only
  above 8 bytes an edge.
- **Arrow's form is read by other tools with no copy.**

## Consequences

- The weight, the time and the edge type make a file larger by two copies of each.
- A kernel never follows an edge id. An operation that needs a cold column takes it as hot, which
  means to read the graph again with that column declared.
- Cold columns are not built. A column of the input that is not declared does not reach the file.

## What would change it

- Weighted PageRank with the weight beside the lists is as slow as through an edge id, in an
  interleaved comparison on the validation matrix (ADR 0030).
- Usual inputs have several hot columns for each edge, so that the copies cost more memory than
  the slower reads are worth.
