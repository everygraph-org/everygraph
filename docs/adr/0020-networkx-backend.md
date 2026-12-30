# ADR 0020: the NetworkX backend is a way in, not the product

- **Status:** accepted
- **Open:** #86, the backend, and whether it needs a lazy class

## Context

NetworkX can send a call to a backend with one more line in the user's script. That reaches its
users at little cost, but it starts from the graph objects of NetworkX. And its answers have rules
of their own: a tolerance, a default weight, labels of any kind, an order, a set of exceptions.

## Decision

- The product is Everygraph's own API with its own reader. The easy way both ways comes first:
  `eg.from_networkx` (#1025) and `to_networkx` (#85), with a page that puts the calls of the two
  side by side (#99).
- **The backend is a separate package,** `nx-everygraph`, after version 0.1. It has only the
  operations of our registry that NetworkX has too, and declines every other call in the way that
  NetworkX gives a backend.
- **It does not promise the answers and the exceptions of NetworkX.** What differs (tolerance,
  weights, labels, order) is one table, and a test checks each row. The faults of NetworkX and its
  exceptions are not imitated.
- **Whether it needs a lazy subclass of `nx.Graph`** is decided by three scripts, measured with the
  cost of the conversion. Such a class holds the Everygraph graph, and makes the dictionaries of
  NetworkX only when a call needs them, with a warning.
- No sentence says "N times faster than NetworkX" without the cost of the conversion beside it.

## Why

- **The conversion decides.** On com-livejournal it takes 23.4 s. With it, PageRank is 2.0 times
  faster than NetworkX and components are slower (0.92 times); on a graph that is already
  converted, PageRank is 29 to 38 times faster.
- **With our own reader,** loading counted, the same file gives 9.0 times for PageRank and 5.9
  times for components. So the way in and out serves a person more than the backend.
- **To imitate NetworkX is a second product.** Each function would have two meanings to keep right,
  and the person would get the answers of NetworkX and not those that the rest of Everygraph gives.
- **A backend without a function gives the graph back,** and NetworkX converts it. A lazy subclass
  pays that only when it happens.

A prototype on 3 threads, exploratory.

## Consequences

- A script gives the numbers of Everygraph, which can differ from those of NetworkX: NetworkX
  multiplies its tolerance by the number of nodes, takes the column `weight` by default, and gives
  results in the order of insertion. The table says so.
- A new operation of the registry that NetworkX has too is one more row of the package.

## What would change it

- NetworkX gives a graph to a backend without a copy: the backend can then carry the claim of
  speed.
- The three scripts show that the conversion eats the gain also with a lazy class: the way in and
  out is then the whole answer.
