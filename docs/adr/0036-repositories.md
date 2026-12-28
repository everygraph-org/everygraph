# ADR 0036: this repository holds the product as it is today, and nothing else

- **Status:** accepted
- **Open:** #100, the public measurements, for which `everygraph-bench` is made
- **Open:** #99, the documentation on the site, built from this repository

## Context

A repository that keeps every note, trial and old result is hard to read: what is true today
stands beside what was true once. Git keeps the history without that cost.

## Decision

| Repository | Holds |
|---|---|
| `everygraph` (this one) | the code of the product, its tests, the checks that decide a merge, the decisions, the specifications, the sources of the user's documentation, the plan |
| `everygraph-site` (public) | the site everygraph.org: the pages, and the documentation built from this repository |
| `everygraph-bench` (public, made when the public measurements start) | comparisons with other systems, grids of times, official runs and their history |

- **This repository holds only the present.** Research notes, reports of milestones, prototypes
  and old results of benchmarks are not in the tree. The commit `3ee50142d` is the last one that
  has them, and git is their archive.
- **A decision holds its own evidence.** The number that carries it is in the record, with the
  commit and the path of its source. So no decision depends on a file that can change or on
  another repository.
- **What decides a merge stays here:** the oracle, the runs under a memory limit, the grid of
  determinism, the fuzzing, the guarantees of the validation matrix
  ([ADR 0030](0030-validation-matrix.md)) and the harness that they use.
- **New trials and notes** go to scratch space, not to the tree.
- A private repository for research material is made only if it is ever needed.

## Why

- The notes and the results were larger than any crate, and most had no reader in the work of
  the day.
- Comparisons and grids of times need a quiet machine and many runs, which the checks of a merge
  must not wait for.

## Consequences

- The size of this repository follows the product.
- `everygraph-bench` uses a released or pinned version of the product, never the tree of the
  day.
- The crate `everygraph-bench` of this repository is the harness, and stays.

## What would change it

- A check of a merge needs the build of another system, or times: that part stays here.
- To keep the repositories in step costs more than the size that it saves.
