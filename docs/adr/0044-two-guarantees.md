# ADR 0044: two guarantees, and no promise of a speed

- **Status:** accepted
- **Open:** #439, the speed of the ingest beside the best loaders

## Context

A product tells people what they can count on. Some of it can be kept in every run, on every
machine and every graph. The rest depends on the processor, the drive and the graph, and a
sentence that states it as a number is true in one case only.

## Decision

- **Everygraph guarantees two things:** it stays within the memory that it is given, and the same
  question has the same answer, bit for bit ([DESIGN.md](../DESIGN.md) § 1). A run that breaks one
  of them has a bug, whatever else it does well.
- **The memory has no exception.** The same answer has one, which is always said. The rule for an
  algorithm ([ADR 0014](0014-deterministic-by-default.md) has it in the same words):

  1. An algorithm that can give the same bits every time does so by default.
  2. A form that does not repeat is offered beside it when a person notices what it gains. The caller
     asks for it, and the result says it (`fast`).
  3. A useful algorithm that has no repeatable form may enter the product. Its entry, its help and
     its result say so.

- **The other parts of the product have the same weight, and are not guarantees.** Each is judged
  in its own way. Speed is judged beside the best tool of each field, at equal work and equal
  results ([ADR 0030](0030-validation-matrix.md)). The map is judged by its rules: every link has
  a mark, every number is exact, one file holds it all ([ADR 0040](0040-every-link-has-one-mark.md),
  [ADR 0041](0041-viewer-package.md)).
- **No text of the product promises a speed.** A speed is quoted with its case, its result file
  and the tool beside it ([ADR 0026](0026-ingest-rate-and-the-drive.md)).
- **To open a file fast stays a goal.** The distance from the best loader is a gap, with its cause
  and its issue (#439).

## Why

- **A guarantee is what a test can refuse.** A run under a hard limit of memory ends or does not,
  and two results have the same hash or do not, on any machine. A rate has no such test: the same
  build of Friendster took 17.7 s and 29.1 s on one host (official,
  [ADR 0026](0026-ingest-rate-and-the-drive.md)).
- **The other parts lean on these two.** A fast answer that ends out of memory, or that changes
  from run to run with nothing said, is of no use. A slow answer that is right is.
- **An answer that does not repeat, and says so, can be of use.** Some algorithms have no form that
  repeats, and a faster form can be worth more to a person than the last bits: the fast mode of the
  communities takes 0.24 s in place of 0.56 on roadnet-ca (8 threads, a loaded host, exploratory).
  A run that takes more memory than it was given is of no use to anybody.

**Tried and lost:**

- *"A file becomes a graph at about 100 million edges a second"* as the first promise. The number
  is a prototype's, which wrote plain arrays with no hash, no check and no sync. The product
  takes 33 s for 537 million rows of text, 16 million a second (kron-25, 16 threads, 8 GB,
  exploratory, #439). And no rate holds on every drive.
- *"See it and trust it"* as a promise of the map alone. What can be guaranteed in it is that two
  runs give the same map, which is the second guarantee, and holds for every result.

## Consequences

- The README, the site and the notes of a release state a speed only as a recorded comparison.
- A slow operation holds back no release by itself. It is a gap that is written down, with its
  cause.
- An operation that cannot stay within its memory is not in the product
  ([ADR 0035](0035-what-the-budget-covers.md)).
- An operation with no repeatable form is in the product only if its entry, its help and its result
  say so. One that keeps a part of the second guarantee has a record that narrows it by name
  ([ADR 0014](0014-deterministic-by-default.md)).

## What would change it

- A system where the memory of a run cannot be bounded, or a result that cannot be the same on
  every machine: the guarantee is then narrowed, with the evidence.
- A rate of ingest that holds on every drive and every graph of the validation matrix. It could
  then be promised.
