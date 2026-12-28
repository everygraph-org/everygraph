# ADR 0001: a Rust core with no C or C++ dependency

- **Status:** accepted

## Context

The same engine must run fast on a workstation, install as a wheel, be embedded from Python
and Rust, and run in a browser. A C or C++ library in the core makes the WebAssembly build,
the wheels and the licence review harder, and each target pays for it.

## Decision

The core is written in Rust and links no C or C++ library.

- A core crate has no `cc` or `cmake` build step and no `-sys` crate that wraps a C library.
- SIMD is written in Rust, not linked from C.
- A native library may come in only behind an optional feature, outside the core.
- When a common library has a C form and a Rust form, the core takes the Rust form (`ruzstd`
  for zstd, the `pure` feature of BLAKE3).

## Why

- **Speed does not need C++.** With each tool's own algorithm on orkut, uncompressed arrays in
  memory, idle host, Rust kernels took 0.43 s for PageRank (NetworKit 2.79 s), 13 ms for
  connected components (247 ms) and 0.28 s for k-core (1.23 s). NetworKit ran at its best
  thread count, 32; the Rust kernels at 16, 16 and 8. The comparison is between
  implementations: it does not show that a C++ core would be slower.
- **One source for every target.** The same code compiled to WebAssembly gives the same
  results as the native build.
- **Tried and lost:** webgraph-rs as a core dependency. It pulls in native libraries that
  cannot be switched off, so a WebAssembly build is unlikely (judged from its dependency tree).

## Consequences

- `deny.toml` keeps `rayon` inside `everygraph-core` and `memmap2` inside `everygraph-io`;
  `tools/check_core_portability.py` keeps the list of what the core may depend on. A new
  dependency of the core changes that list in the same pull request.
- A capability that exists only as a C++ library is written again in Rust, or waits.

## What would change it

- A capability that version 0.1 needs exists only in C or C++, and every Rust implementation
  is clearly slower in a like-for-like comparison on the validation matrix (ADR 0030).
- The production kernels, at equal threads on an idle host, are slower than NetworKit on the
  same graphs.
