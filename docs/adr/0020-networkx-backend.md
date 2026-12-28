# ADR 0020: the NetworkX backend is a way in, not the product

- **Status:** accepted
- **Open:** #86, the backend

## Context

NetworkX can send a call to a backend with no change in the user's code. That reaches its users
at little cost, but it starts from the graph objects of NetworkX.

## Decision

- The product is Everygraph's own API with its own reader. The backend is a separate package,
  after version 0.1.
- **The backend is a lazy subclass of `nx.Graph`.** It holds the Everygraph graph, and makes the
  dictionaries of NetworkX only when a call needs them, with a warning.
- The functions that it has are chosen by their use in real scripts, not by the size of the
  catalogue of NetworkX.
- No sentence says "N times faster than NetworkX" without the cost of the conversion beside it.

## Why

- **The conversion decides.** On com-livejournal it takes 23.4 s. With it, PageRank is 2.0 times
  faster than NetworkX and components are slower (0.92 times); on a graph that is already
  converted, PageRank is 29 to 38 times faster.
- **A backend without a function gives the graph back,** and NetworkX converts it. A lazy
  subclass pays that only when it happens.
- With our own reader, loading counted, the same file gives 9.0 times for PageRank and 5.9 times
  for components.

A prototype on 3 threads, exploratory.

## Consequences

- The semantics are those of NetworkX: its tolerance is multiplied by the number of nodes, its
  default weight is the column `weight`, and results are in the order of insertion.

## What would change it

- NetworkX gives a graph to a backend without a copy: the backend can then carry the claim of
  speed.
