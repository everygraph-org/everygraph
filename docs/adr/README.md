# Architecture decision records

An ADR here records one design decision of `docs/DESIGN.md` § 4 (D1…D25): what was decided,
what was measured, how far the measurement supports it, and what would make us change it.
ADR `NNNN` ratifies decision `DN`; ADR 0000 records the assumptions the first lab
overturned, so they are not brought back by accident.
ADRs from 0026 on record a decision that is not one of D1…D25, such as the wording of a
product promise in `docs/DESIGN.md` § 2; their header names what they decide (a promise,
a decision row or a section) instead of `DN`. ADRs 0030–0033 are the rows D26–D29 of
`docs/DESIGN.md` § 4; ADR 0034 records the array type of D2; ADRs 0035 to
0041 are rows D30 to D36; ADR 0043 is row D37.

A decision changes only through a new or amended ADR, with `docs/DESIGN.md` updated in the
same pull request (`CLAUDE.md` § 5). Implementing
something different without one is drift.

## Status vocabulary

| Status | Meaning |
|---|---|
| `accepted` | The evidence supports the decision as written. Nothing is pending. |
| `accepted, partly validated` | We build on it, but part of it is unmeasured or was measured narrowly (one graph family, one kernel, a prototype, a shared machine). The ADR names the experiment or issue that closes the gap. |
| `open — needs experiment` | The evidence does not support the decision as `DESIGN.md` states it. The unsupported part is not built until the named experiment or issue reports. |
| `proposed` | Written from exploratory evidence and not yet in force. `docs/DESIGN.md` points to it from the decision's status, but its decision text does not change until the ADR is accepted. The ADR names the run or issue that accepts it. |
| `superseded by ADR NNNN` | Replaced; kept for the record. |

## Evidence rules

Every number names where it comes from: the `docs/FINDINGS.md` section and, where it exists,
the result file under `lab/*/results`. In the same sentence it says the graph, the thread
count, the numeric precision where it matters, and the machine state:

- **idle** — the idle-machine re-runs of 2026-11-24 (FINDINGS "Idle-machine re-runs"):
  `79446ebc88b2:lab/b1-core/results/bench/`; `lab/b2-leiden/results/scaling/`, `…/quality/`,
  `…/hier/` and `…/refs/` with their whole-machine tables in
  `lab/b2-leiden/results/summary.txt`; and `9f0476a5d069:lab/a-baselines/results/`;
- **shared** — every other lab number, taken while up to eight experiments ran at once
  (load average 10–45; ±30% typical). Sizes, hashes and modularity are not affected by
  load; timings are.

A number that could not be traced to a result file is written as "not traced". An
extrapolation is labelled as one every time.

## Template

```markdown
# ADR NNNN — <title>

- **Status:** accepted | accepted, partly validated | open — needs experiment | proposed
- **Decision:** DN in [DESIGN.md](../DESIGN.md#4-decisions)  (from ADR 0026 on, when not a D-row: promise N in [DESIGN.md § 2](../DESIGN.md#2-the-product), or the section)
- **Date:** YYYY-MM-DD

## Context
Why the question arises; what forces act on it.

## Decision
The decision as it stands, in one paragraph.

## Evidence
Each number with its source, graph, threads, precision and machine state. What was not
measured, said as plainly as what was.

## Consequences
What follows for the code, the plan and the claims.

## What would change our mind
A measurable condition.

## Closed by
(Required unless the status is `accepted`.) The experiment or issue, as #N, that closes it.
```

## Index

| ADR | Title | Status | Closed by |
|---|---|---|---|
| [0000](0000-overturned-assumptions.md) | Assumptions the first lab overturned | accepted | — |
| [0001](0001-rust-core.md) | Rust core, no C/C++ dependencies in the core | accepted | — |
| [0002](0002-portable-core.md) | A core portable by construction (amended by the review of 2026-12: the segment rule) | accepted | — |
| [0003](0003-dense-u32-ids.md) | Dense u32 node ids inside, u64-capable outside; ids never reused | accepted | — |
| [0004](0004-compressed-adjacency-default.md) | Compressed adjacency is the default storage (amended by #118: five conditions; by the review of 2026-12: the flat index, the trigger's measurement level; by 0042: the index) | accepted, partly validated | #713, #337 |
| [0005](0005-webgraph-optional.md) | webgraph-rs is an optional feature | accepted | — |
| [0006](0006-in-adjacency.md) | Directed graphs store out- and in-adjacency | accepted | — |
| [0007](0007-eg-container.md) | One `.eg` file per graph; maps as PMTiles (amended by #28: specified and validated) | accepted | — |
| [0008](0008-id-dictionary.md) | ID dictionary: typed keys and minimal perfect hash | accepted, partly validated | #33 |
| [0009](0009-property-columns.md) | Properties as Arrow-compatible columns | accepted, partly validated | #713 |
| [0010](0010-views-mask-or-materialize.md) | Views: mask or materialize | open — needs experiment | #713 |
| [0011](0011-execution-regimes.md) | Execution regimes, read modes and the resident share (result of #16 added; amended by 0029 and by the review of 2026-12) | accepted, partly validated | #60, #1021 |
| [0012](0012-edge-map-framework.md) | One edge-map framework: a sealed Source, shared primitives | accepted | — |
| [0013](0013-threads-per-kernel.md) | Threads: the physical cores the process may use | accepted, partly validated | #22, #259, #316 |
| [0014](0014-deterministic-by-default.md) | Deterministic by default, across threads, platforms, budgets and regimes | accepted, partly validated | #54, #60 |
| [0015](0015-leiden-visiting-order.md) | Leiden with block-permuted order and a connectivity guarantee | accepted, partly validated | #455, #259 |
| [0016](0016-two-community-outputs.md) | Two community outputs, one artifact: the partition T inside the map tree (amended by #63: the bounds are guarantees, measures and summaries beside the tree) | accepted | #280 |
| [0017](0017-layout-disc-packing.md) | Layout by hierarchy-constrained disc packing (amended by #67: what is stored, the packing, no curve, the product's measures) | accepted, partly validated | #280 |
| [0018](0018-data-tiles.md) | Data tiles in PMTiles v3 and a WebGL2 viewer (amended by 0037: what the file says of its data; by 0040: every link; and with the arrays of the edges, the builder's stages, the number of the format, and the tiles that are not in the file) | accepted, partly validated | #69, #77, #1034, #726 |
| [0019](0019-python-pyo3-arrow.md) | Python through PyO3 abi3 and Arrow PyCapsule | accepted | — |
| [0020](0020-networkx-backend.md) | The NetworkX backend is an adoption channel | accepted | — |
| [0021](0021-queries-traversal-api.md) | Queries in v0.1: a traversal API, no query language | accepted, partly validated | #91 |
| [0022](0022-browser-tier.md) | Browser tier after v0.1 | accepted, partly validated | #108 |
| [0023](0023-licence-and-open-specs.md) | Apache-2.0 OR MIT; published format specs | accepted | — |
| [0024](0024-visual-system.md) | One visual system, Vernier | accepted | — |
| [0025](0025-user-facing-choices.md) | User-facing choices live in `design/DECISIONS.md` | accepted | — |
| [0026](0026-ingest-rate-and-the-drive.md) | Promise 1's ingest rate, and the drive's sustained write rate | accepted, partly validated | #439 |
| [0027](0027-single-file-builds.md) | A graph is one file in every state; builds in progress use the job's scratch | accepted | — |
| [0028](0028-pairs-and-events.md) | Pairs in the adjacency, events beside it (amends 0009; rules for appends; identity chain and stable edge ids; the identity covers the multiplicity) | accepted, partly validated | #439, #94, #111 |
| [0029](0029-random-access-under-a-budget.md) | Random access under a budget: per-phase advice, not plain mmap (amends 0011, regime 2) | accepted, partly validated | #60 |
| [0030](0030-validation-matrix.md) | Every graph, every machine: the validation matrix | accepted, partly validated | #566, #447, #451 |
| [0031](0031-planner-v2.md) | The planner: exact memory, the obvious choice, adaptation from measured rates; what promise 2 bounds | accepted, partly validated | #53, #296, #1021, #447, #448 |
| [0032](0032-operation-registry.md) | The operation registry and the engine crate | accepted, partly validated | #54 |
| [0033](0033-result-model.md) | The result model | accepted, partly validated | #1059 |
| [0034](0034-per-node-array.md) | One per-node array type, with placement | accepted, partly validated | #114, #22 |
| [0035](0035-what-the-budget-covers.md) | What the budget covers: exact inside, bounded outside, watched, and where it is verified (amends 0031 and 0011) | accepted, partly validated | #851 (reserve counts what the plan holds), #879, #525, #566, #1028, #1021, #296 |
| [0036](0036-repositories.md) | The organisation's repositories: the product here, the rest beside it | accepted | #451 (F2's close) |
| [0037](0037-what-a-map-says-of-its-data.md) | What a map says of its data: named exact measures, any grouping, the layout's kind, the view, data from outside (amends 0018) | accepted, partly validated | #1031 |
| [0038](0038-one-graph-model.md) | One graph model, and what stays outside it | accepted | — |
| [0039](0039-how-a-default-is-chosen.md) | How a default or an option is chosen when graphs disagree | accepted | — |
| [0040](0040-every-link-has-one-mark.md) | Every link of a map has one mark, at every zoom (amends 0018 and 0025) | accepted, partly validated | #69, #73, #77 |
| [0041](0041-viewer-package.md) | The viewer package and its checks: the tools, the browsers, the modules, the order of drawing, the seam for tools | accepted, partly validated | #71, #73, #77 |
| [0042](0042-lines.md) | Lists are found by lines of 48 nodes, and short lists have a form of their own (amends 0004) | accepted, partly validated | #1049 |
| [0043](0043-what-a-tile-shows.md) | From far, a region has the names of its main members; a tile leaves nothing out; labels change at quarters of a zoom (amends 0018) | accepted, partly validated | #69, #77 |

`docs/tools/check_adrs.py` checks that this index, the ADR files and the decision table of
`docs/DESIGN.md` agree, that each ADR has the required sections and a known status, that
every cited `lab/` path exists and that no DESIGN.md status cell calls an accepted ADR
proposed. With `--github` it also fails when a cited issue does not exist, or when a
closed one is still cited in a "Closed by" or in a DESIGN.md status cell.
