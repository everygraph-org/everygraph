# lab — research code that a benchmark still runs

Research code written to answer specific questions. It is not the product: it contains
lab-only build flags (`target-cpu=native`), lightly tested options and `unsafe` shared-memory code that has not been through Miri or
ThreadSanitizer.

**What stays** is the rule of `CONTRIBUTING.md`, "Nothing unused". The directories deleted
last, `lines` and `m2-03-codec`, are cited at `af90ff49ec6f` (`af90ff49ec6f:lab/<dir>/<file>`),
those before them at `9f0476a5d069`, and the first ones at `79446ebc88b2`.
`docs/tools/check_adrs.py` checks that each such path in an ADR exists at its commit.

| Directory | Question | Record | Run by |
|---|---|---|---|
| `b2-leiden` | Parallel and deterministic Louvain/Leiden, hierarchy | FINDINGS § B2 | `bench/specs/leiden.toml` and `bench/specs/references.toml`: the reference arm, as production Leiden is slower than it (#259) |
| `refinement-in-blocks` | #1134, the reads of Leiden from a file and the quality of refinement in blocks | FINDINGS § F3-06 | by hand, until com-friendster has run at its three budgets |
| `m2-04-segvec` | #31, segmented arrays against `Vec` | ADR 0002 | `bench/specs/segvec.toml` (its harness; the measured code is `everygraph-core`) |
| `m3-12-reference-runs` | #55 and #265, production kernels against the best-known codes | `README.md` | `tables.py` makes the per-kernel comparison from the `bench/specs/references.toml` rows, for the official window of #451 (f2-99-close) |

Benchmark specs that measured a lab prototype as the product are retired
(`bench/README.md`, "Retired specs").

**Inputs.** Lab code reads the raw CSR directories that `everygraph-bench export` writes
from the product's graph files (`bench/README.md`, "Inputs"). Datasets and build outputs
are not in the repository.
