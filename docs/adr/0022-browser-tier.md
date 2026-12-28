# ADR 0022: the engine comes to the browser as a build of the same core

- **Status:** accepted
- **Open:** #108, the browser build

## Context

"Every machine" includes a browser: a file is dropped on a page and becomes a map, with nothing
installed. A browser gives at most 4 GiB of memory, and has traps of its own for speed.

## Decision

- After version 0.1, the same core is built for wasm32, with the same results as the native
  build.
- **Two builds:** one with threads, and one on a single thread for a page that cannot send the
  headers that threads need.
- It is meant for graphs up to about 100 million edges. That is a judgement from the prototype:
  the limits of memory are measured in each browser before one is promised.
- The core keeps the rules of [ADR 0002](0002-portable-core.md) today, so the browser needs a
  shell and not a port.

## Why

- A prototype read com-livejournal (35 million edges) and ran PageRank and components in about 3
  s in Chromium, against 1.3 s native on 32 threads, with the same results. Its largest graph
  had 265 million edges.
- A kernel that runs as one long call stays in the slow tier of V8, 4.6 times slower. The core
  makes short calls ([ADR 0012](0012-edge-map-framework.md)).
- 64-bit memory is about 3 times slower, and Safari does not have it.

Exploratory; Firefox and Safari were not measured.

## Consequences

- The CI builds the core and the crates above it for wasm32, although no page uses them yet.

## What would change it

- The graphs that people bring to a browser need more memory than it gives.
- The build cannot open a file of edges as a map in Firefox on a laptop, with the results of the
  native one (#108).
- Every browser has 64-bit memory at the speed of 32-bit: the limit goes away.
