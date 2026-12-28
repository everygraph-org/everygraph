# ADR 0026: a rate of ingest is quoted with its case, and the sustained one is reported

- **Status:** accepted
- **Open:** #439, the rate of the product on Friendster and on real inputs

## Context

"A file becomes a graph at so many edges a second" is the first number a user looks for. It is not
one number. While the bytes that a build writes fit in memory, or in the fast part of the drive,
the processor sets the rate. On a larger graph the drive sets it, and a drive that has rested
writes several times faster than one that has worked for a minute. The same build can so differ by
half from one run to the next.

## Decision

- **Every quoted time of an ingest names its case:** the writes fit, the drive is rested, or the
  drive is at its sustained rate.
- **On a graph whose writes do not fit, the sustained figure is the one reported.** A rested
  figure may stand beside it, never instead of it.
- **A benchmark that writes a lot runs one repetition that is not timed,** so that every measured
  one meets the sustained rate. Its rows hold the bytes written and the state of the drive.
- **The report of an ingest gives the bytes written** and the rate of each phase, which is the
  bytes of the phase over its time (`docs/ux-contract.md` § 4.7). It is not the speed of the
  drive, and the product states no such speed.
- **We compare with loaders that give the same output:** a compressed graph with an index, built
  in a budget, with equal bytes in every run. The comparison says what each tool writes and
  whether it syncs.
- **A prototype's rates are not the product's.** The prototype gave about 100 million edges a second
  when the writes fit, and about 60 million for Friendster with 32 GB (49 with 8 GB). A document
  that quotes them says so. What the product does is in `docs/FINDINGS.md`.

## Why

- **The drive is the limit on a large graph.** Friendster (1.8 billion edges) took 17.7 and 19.5 s
  on a rested drive and 29.1 s at the sustained rate, with 45 GB written. The first used 14 to 16
  cores, the second 8 to 9 (32 threads, 32 GB, one NVMe drive, official).
- **The drive has two speeds.** After 5 idle minutes it wrote about 10 GB at 5.3 GB/s, then went
  on at 1.4 to 1.6 GB/s. Whether this is the drive or the state in which this host leaves it is
  not known.
- **The prototype did less than the product.** It wrote plain arrays with no hash, no check and no
  sync. The product takes 33 s for 537 million rows of text, 16 million a second (kron-25, 16
  threads, 8 GB, exploratory, #439).

Record: `3ee50142d:bench/results/headline/20261125T114658Z-0ffe756ac9ac.jsonl`.

## Consequences

- On a large graph fewer bytes written is what makes an ingest faster.
- The quoted rates change when the product is measured on Friendster (#439). The new
  number replaces them here.

## What would change it

- The product, after the repetition that is not timed, ingests Friendster at the rate of the small
  graphs. One rate is then enough.
- Another drive has another sustained rate. The figure for a large graph is then a rule in bytes
  written a second, not a number of edges.
