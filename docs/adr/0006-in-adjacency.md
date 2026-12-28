# ADR 0006: a directed graph stores its out-lists and its in-lists

- **Status:** accepted
- **Open:** #435, streams of the in-lists and of the undirected projection
- **Open:** #439, the time to build the in-lists on a large graph

## Context

On a directed graph, a question about who points to a node, a kernel that pulls along reversed
edges and a search from both ends all need the lists turned around. To compute them for each
question is too slow. To store them doubles the edges in the file.

## Decision

- **A build of a directed graph writes both adjacencies,** out and in, unless the caller asks
  for the out-lists alone. The in-lists can be added later, and the bytes are then the same.
- **When a file has no in-lists,** an operation that needs them builds them in memory for that
  run, or for the session. The build is a phase of its own in the plan and counts in its peak.
- **The undirected projection of a directed graph is not stored.** It is merged from both lists
  when an operation asks for it.
- **An undirected graph stores one symmetric adjacency** and no second one.

## Why

- **They cost what the out-lists cost.** On twitter-2010 (1.47 billion arcs) the in-lists take
  15.9 bits an arc and the out-lists 16.5.
- **They make a search between two nodes fast.** A bidirectional BFS on that graph takes 0.56 to
  0.59 ms (median, 1 thread, idle host, exploratory).

## Consequences

- The file of a directed graph is about twice as large in its edges.
- A graph whose in-lists do not fit in memory beside the state needs them in the file: the ones
  built during a run are always in memory.

## What would change it

- On the validation matrix (ADR 0030), a build that writes the in-lists costs more than to turn
  the edges around in each session that needs them.
