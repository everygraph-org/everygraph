# ADR 0036 — The organisation's repositories: the product here, the rest beside it

- **Status:** accepted
- **Decision:** § 4 in [DESIGN.md](../DESIGN.md#4-decisions), row D31
- **Date:** 2026-12-09

## Context

This repository holds the product and everything that was written on the way to it. At
the end of F1 it had about 137,000 lines of Rust in `crates/*/src` and 76,000 in their
`tests/`, beside 98,000 lines under `docs/research`, 35,000 under `bench/` (specs,
references, runners and results), 21,000 under `design/` and 5,600 under `lab/`. The
research material and the competitor runs are larger than any crate and most of it has
no reader in the work of a milestone; the owner decided (2026-12-08) that exhaustive
measurement, timing grids and comparisons with other systems belong to a repository of
their own, and that a site and a visitors' gallery of graphs will come later
(ADR 0030 already says so for the timing grids). Every repository of the organisation is
public unless it says why not; a public repository is an announced, irreversible step
(`CLAUDE.md` § 8).

## Decision

The organisation `everygraph-org` has these repositories, each with one purpose:

| Repository | Holds | Does not hold |
|---|---|---|
| `everygraph` (this one) | The product's code, its tests and the checks that decide a merge (the oracle, memtest, the determinism suite, fuzzing, the validation matrix's guarantees at the planner's thresholds, the bench harness they use), the decisions (ADRs, specs, the contract, `design/` previews that a page or a row still cites), the plan, the user documentation's sources | Competitor runs, timing grids, official benchmark results beyond the last one a decision cites, research reviews and notes no decision cites, prototypes no issue cites |
| `everygraph-bench` (new) | Like-for-like comparisons with other systems (the references and runners of `bench/references` and `bench/runners`, the competitors' builds), timing grids, the official runs and their history, plots, Graphalytics runs; it uses a released or pinned version of `everygraph` | The guarantees' checks: those stay where a merge needs them |
| `everygraph-site` (public; made 2026-12-09) | The site of everygraph.org: the landing page, the rendered user documentation built from this repository's sources at a release, the showcase, later the visitors' gallery | The documentation's sources |
| `everygraph-research` (new, private) | The reviews, notes and the owner's handoff under `docs/research`, the library's index; kept private because it holds working material and third-party texts, not a product | Anything a decision of this repository rests on: what an ADR or a spec cites is quoted into that ADR or spec before the move |

What moves, and when: at the close of Speed (#451) an audit lists, for every file under
`docs/research`, `lab/`, `bench/references`, `bench/runners`, `bench/results` and
`design/preview`, who cites it in the present tree; what nothing cites is deleted (git
keeps it), what only the benchmark work needs goes to `everygraph-bench`, what only
research needs goes to `everygraph-research`, and each citation that stays is rewritten
to the repository and commit it now points to. The crates written ahead of their milestone
(`everygraph-map`, `everygraph-query`) stay only if their code follows the present design;
otherwise they are deleted and written again at their milestone.

Each new repository is created only after it is announced in the session report and
`docs/STATE.md`, in a later session (`CLAUDE.md` § 8), the others at the close of Speed.
`everygraph-site` was made earlier, at the owner's request on 2026-12-09, and is public:
PyPI asked for a page at everygraph.org before it approves the organization; Vercel
serves the site from the repository, and its page says the project's state as it is.

## Evidence

- Line counts of the tree at `99b51c6e7` (2026-12-09): `crates/*/src` 137,463 Rust lines,
  `crates/*/tests` 76,440; `docs/research` 98,187 lines; `bench/` 35,260; `design/`
  20,978; `lab/` 5,605.
- ADR 0030: the validation matrix keeps the guarantees; exhaustive grids and timing need a
  quiet machine and many runs, which the development host's queue cannot give beside the
  gates.

## Consequences

- This repository's size follows the product: a crate's tests and the checks that decide
  a merge stay beside the code; material without a reader in the present work leaves.
- A benchmark number that a decision of this repository cites is copied into the ADR or
  FINDINGS with its source commit in `everygraph-bench`, so no decision depends on a
  repository that can change under it.
- The bench harness (`everygraph-bench`'s crate) stays here while the matrix uses it; the
  competitors' build scripts and their results leave.
- Nothing moves before the close of Speed; until then new competitor runs and research notes go
  to the scratch area, not to the tree.

## What would change our mind

- A merge check that needs a competitor's build or a timing run on every merge: then that
  part stays here.
- A research note that a present decision keeps citing in full: it stays, or is quoted
  into the decision.
- A cost in keeping the repositories in step (a pinned version drifting, a citation that
  breaks) larger than the size it saves.

## Closed by

#451 (the close of Speed: the audit and the moves); #99 (the site builds the documentation from
this repository's sources); #100 and #209 (the comparisons and the Graphalytics runs in
`everygraph-bench`).
