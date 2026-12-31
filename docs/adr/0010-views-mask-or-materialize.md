# ADR 0010: a view is a mask or a graph of its own, and the planner chooses

- **Status:** accepted
- **Open:** #1037, views on the command line and in Python, and the measurement that decides the
  planner's rule
- **Open:** #1037, views that are saved, and views that skip whole lists

## Context

A question about a part of a graph ("only 2024", "edges above 10", "this group") must work with
every operation. The part can be a mask over the lists of the whole graph, or a graph of its own
that is built first. The mask needs little memory and still reads every list. The graph of its
own must be built, and is then faster to read.

## Decision

- **Both forms exist,** and every kernel reads both through the same interface.
- **They give the same bits** (ADR 0014). So the choice is the planner's and the user never sees
  it in a result.
- **The rule** (`planner::view_form`): a view becomes a graph of its own when the work reads its
  lists two times or more and the copy fits in the memory that is free. Else it is a mask. The
  copy takes 8 bytes for each node, 8 more, and 4 for each entry.
- **The part of the edges that is kept does not enter the rule.** No threshold on it is
  supported by a measurement.

The rule is provisional: it follows the evidence below, which is one graph.

## Why

One iteration of PageRank on orkut, over the time on the whole graph (exploratory, 32 threads):

| Edges kept | Mask | Graph of its own | Time to build it |
|--:|--:|--:|--:|
| 1 % | 1.03 | 0.09 | 47 ms |
| 10 % | 0.98 | 0.17 | 69 ms |
| 50 % | 1.42 | 0.81 | 135 ms |
| 90 % | 0.91 | 0.69 | 111 ms |

- **For work of many passes the graph of its own wins at every share,** its build included.
- **For work of one pass the mask wins:** BFS on half of the edges takes 0.23 s with a mask and
  0.28 s with the build.
- **The mask is far smaller:** 29 MB against 493 MB at half of the edges.
- **Tried and lost:** a threshold, a mask above 25 % of the edges and a graph of its own below.
  Nothing measured supports it.

## Consequences

- An operation says how many times it reads its lists.
- Views are in the Rust library only.
- A copy that fits the free memory can leave less for what the run builds later. The rule does
  not see this today (#1037).

## What would change it

The measurement of `bench/specs/views.toml`: PageRank, BFS and components at 1, 5, 10, 25, 50 and
90 % of the edges, on at least two graphs, with the time to build and the memory. If the point
where the two forms cross depends on the share kept, the rule takes it.
