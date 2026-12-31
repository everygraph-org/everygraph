# ADR 0008: identifiers have a type, and a minimal perfect hash finds them

- **Status:** accepted
- **Open:** #439, string identifiers at the scale of Friendster
- **Open:** #500, keys sent to the workers by their hash, so that each key is in one table
- **Open:** #1260, the budget named at the identifiers checkpoint
- **Open:** #111, dictionaries in layers for a file that grows

## Context

Real inputs name nodes with integers, hexadecimal strings, UUIDs or any text. A build must turn
billions of endpoints into dense ids (ADR 0003), and every result must come back with the names
of the input. The dictionary is often larger than the edges, and it is part of the file, so its
bytes must not depend on the threads or on the budget.

## Decision

**Keys have a type.** The kinds are integers, hexadecimal, UUID, base58, fixed-size binary and
bytes or text. The caller gives the kind, or the build finds it from a sample; a key that does not
fit is an invalid row, which the report counts, and never a reason to read the column another way.
A typed key is stored as its short bytes. A key has at most 64 KiB.

**Two forms, chosen by the keys alone,** never by the budget:

- **A rank bitmap** for integers in sorted order, when every key is in `0..2^32` and the largest
  key `m` satisfies `m + 1 ≤ 64·n`. It takes at most 8 bytes a key.
- **A minimal perfect hash** for everything else: the hash function, the id of each slot, and
  the keys in the order of their ids. A look-up reads the id and compares the key.

**The hash function is ours, in safe Rust** (`crates/everygraph-ingest/src/ids/`). It is the
construction of PtrHash: skewed buckets, one 8-bit pilot for each bucket, a load of about 0.99.
The keys are hashed with XXH3-128 and split into parts of about 2^15 keys. Each part is solved
as a function of its keys only, so ids and bytes do not depend on threads or budget. The
documentation of the module owns the stored form, and `ids.header` carries its version.

**By default ids follow the order of the keys for integers, and the first appearance in the input
for every other kind.** The caller can choose either.

**A search by prefix** has an index of its own, in memory and inside the budget. The first
search builds it: the keys in sorted order, front-coded in blocks of 16. It serves the kinds
that are stored as they are (text, bytes, fixed-size binary).

**Appends** (#111). The order of the nodes is that of the base file, then the new keys of each
segment in the order they appear. Each segment has a dictionary of its new keys. A merge may
rebuild one dictionary for several segments, and it keeps every id (ADR 0003).

## Why

- **Size and speed.** The hash function takes 2.61 bits a key. 65 million hexadecimal keys build
  in 9.3 to 9.6 s, and 3.6 billion endpoints are mapped in 34 to 38 s (16 threads, official).
- **It holds a small budget.** 500 million keys of 20 bytes build in 76 s with a budget of 4 GiB
  under a limit of 5 GiB, with a peak of 3.5 GiB and 24.3 bytes a key in the file (16 threads,
  official).
- **Own code instead of the `ptr_hash` crate.** The crate draws from a random generator that is
  seeded by the clock, so the same keys give other bytes in each run. It also brings a
  dependency under a licence that `deny.toml` refuses, and its stored form follows its version.

Record: `3ee50142d:bench/results/id-dictionary/`.

**Tried and lost:**

- *An FST as the dictionary.* On random keys of 20 bytes it takes 1.91 times the bytes of the
  keys, and its build uses one thread (113 s for 65 million keys). On keys like URLs it is the
  smallest form, 0.28 times, so it stays possible for a prefix index, not as the default.
- *A mapping by sorting, with no hash.* It writes every endpoint with its key: 82 to 111 bytes
  of scratch for each edge, against 22 to 58. The dictionary was faster in 16 of 16 pairs of
  runs, although it also builds the stored form (exploratory, 0.5 to 3.6 billion endpoints).
- *A record of key and id in each slot.* It finds an unknown key with one read in place of two,
  and builds slower. A dictionary in that layout is refused as unreadable.

## Consequences

- We maintain the solver and the stored form. A part that cannot be solved is tried again with
  the next seed.
- For string identifiers the pass that finds the distinct keys is the slow part of a build, not
  the look-ups. A worker's table holds every key that the worker sees, so the scratch holds a key
  many times (#500).
- A prefix search needs every key in memory, once, and 16 bytes for each key while it sorts them.
- A sorted order cannot take a new key between two old ones: a file that will grow needs ids by
  first appearance.

## What would change it

- A mapping by sorting that writes less scratch for each edge and is as fast on the validation
  matrix (ADR 0030).
- Inputs of long keys with common prefixes are most of what users bring, and an FST built on all
  the threads is less than half the size at the same build time.
