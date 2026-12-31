# ADR 0019: Python binds the core with PyO3 on the stable ABI, and results leave as Arrow

- **Status:** accepted
- **Open:** #83, results without a copy in each library, and the structure of a graph as Arrow

## Context

The first users work in Python. Results must reach NumPy, pandas, Polars and DuckDB without a
copy, few wheels must cover many versions of Python, and the cost of a call must not count.

## Decision

- The package binds the core with PyO3 on the stable ABI.
- **Two wheels for each platform:** `cp310-abi3` for CPython 3.10 and later, and
  `cp315-abi3.abi3t` for 3.15 and later, the free-threaded build too. There is no wheel for one
  version of Python.
- **Results leave through the Arrow PyCapsule interface.** The API works on whole columns; a
  call for one node is there for convenience.
- The methods, their options and their help come from the registry
  ([ADR 0032](0032-operation-registry.md)).
- A kernel runs without the GIL.

## Why

- A result of 4 million rows became a table in 0.5 to 4.4 ms, at the same address in memory, in
  pyarrow, Polars and pandas.
- An empty call costs about 30 to 40 ns. The neighbours of one node cost 238 ns in a call for
  each node, and 171 ns in a call for many.

Both exploratory, com-livejournal.

## Consequences

- Every operation on one node has a form for many nodes.
- The tests run on a free-threaded Python too, and on macOS and Windows (`.github/workflows/wheels.yml`).

## What would change it

- The stable ABI has no way to do something that the package needs.
- A supported library cannot import a result without a copy.
