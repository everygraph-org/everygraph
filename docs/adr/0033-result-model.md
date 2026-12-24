# ADR 0033 — The result model

- **Status:** accepted, partly validated
- **Decision:** § 4 in [DESIGN.md](../DESIGN.md#4-decisions), row D29
- **Date:** 2026-11-30

## Context

At 8c2e8cdd a result is one per-node column: `Column` is `U32`, `F64` or `F32`
(in `everygraph-kernels`), one stored column per result, and one `VERSION`
constant covers every operation. It cannot hold a scalar, a table of pairs, a hierarchy
or a top-k list, so each operation that needs one invents its own shape, and an upgrade
of one algorithm changes the cache key of all (r11 § 3.1 fact 9, code read). The `.eg`
results section (`docs/spec/eg-container.md` § 6) and the Python types bind whatever is
decided, so it must be decided before the `.eg` freeze (#273) and 0.1.

Production systems fix the schema of a result from the parameters alone, before the run:
Polars' field function, DuckDB's bind step. NetworKit puts ranking and top-k once on the
shared algorithm base (r11 A3).

## Decision

**A result is a set of named, typed columns over a declared domain.** The domains:

- **nodes:** one row per node, in graph order;
- **pairs:** one row per pair or edge;
- **levels:** the levels of a hierarchy, with its parts (`eg-container.md` § 6, "Parts of
  a result");
- **node-keyed rows and groups:** a sparse set of rows, each keyed by a node id, alone or
  within a group key, for results that cover only some nodes or hold several rows per
  node: k-hop and BFS from a source (the nodes reached), top-k, paths (a group per path,
  its nodes in order), per-community tables (a group per community);
- **one row:** scalars, such as a count or a modularity.

The registry entry (ADR 0032) declares the schema from the parameters, before the run.

**The run's facts are attached** to the result: iterations, whether it converged, the
plan, the adaptations of the executor and the measured rates (#419). The facts never
enter the cache key.

**Each operation has its own version**, in its registry entry, and the version enters the
cache key. An upgrade that changes one algorithm keeps every other stored result.

**Ids in results** are graph ids or the user's external ids, never the ids of a derived
artifact (a reordered copy, a view's internal numbering). **Public ids are u64-capable**
(ADR 0003). Inside the engine they stay u32 until #114. A stored column of node ids is
`u32` while the graph has fewer than 2^32 nodes and `u64` otherwise, and every reader of
the 1.x format accepts both (`eg-container.md` § 6).

**One stored key per result**, which names its columns. Ranking, top-k and the maximum
are helpers on the shared type, written once.

**The stored form** (`eg-container.md` § 6, decided by #432):
each column of a result is a property column (kinds 7–9, `eg-columns.md`) under the
result's name, with a column descriptor (the Arrow field, and in the key the domain and
each column's role: node id, group key or value) and a null rule (a null means "no value
for this row", never a sentinel). A result is keyed by the graph identity, a digest of the
logical graph computed at build, so a re-encoding of the same graph keeps every stored
result; it names the columns it read by their digests, so a changed column makes stale
only the results that read it.

## Evidence

- Code read at 8c2e8cdd (r11 § 3.1, fact 9): one column type, one version for all.
- The hierarchy result already needs parts (`eg-communities.md`); scalars and pair tables
  have no stored form today.
- r8 and r6 T1 (ADR 0021): external engines and Arrow consumers need u64 ids, so the
  public side must not be fixed at u32.

Nothing was measured for the model; it is a schema. For the stored form, an exploratory
A/B (in the pull request of #432, an in-memory file, f64 values, interleaved, a
loaded machine): reading every value of a result costs 0.78× to 0.93× in the Arrow form
of what it costs in EGRES from 2^20 to 2^27 values, and a look-up 1.6 to 3 µs more (the
layout section and the check of the framing). EGRES with a descriptor would need its own
reader, fuzz target and Python reader beside those of the columns, and no Arrow tool
would read it.

## Consequences

- #419 (result model) builds it, takes #248's run facts, and moves every result of the
  registry to it, in the stored form of `eg-container.md` § 6; a result written before
  is listed and never served. Results with parts (the hierarchy and the map of
  `eg-communities.md`) keep typed values (kind 10) until the `.eg` freeze (#273, in F5)
  fixes the stored form and decides whether they move to columns.
- `docs/api-sketch.md` describes results by domain and schema; the Python `Table` and the
  CLI's table output read the schema from the registry.
- A derived result names the results it was computed from, by key and section hash
  (`eg-container.md` § 6, rule R8 of r9).

## What would change our mind

- An operation's result cannot be stated as columns over one of the five domains (a
  result whose shape depends on the data in a way the parameters cannot declare): the
  model gains a domain, by an amendment, before the `.eg` freeze if possible.

## Closed by

#273 (the `.eg` freeze fixes the stored form).
