---
title: An unfrozen pre-release after F2: the engine, the command line and Python, formats marked as not frozen
milestone: F2 · Engine on every machine
labels: type:feature, area:launch, P0, risk:medium, size:M
---
**Goal.** Users can install and try the engine before 0.1. A pre-release ships what F2 built: ingest, every exposed kernel inside a budget, the command line and the Python package, on Linux, macOS and Windows. It has no map and no out-of-core Leiden. Its formats are not frozen, and it says so everywhere a user meets it. Version 0.1 stays the first frozen release ({{#m8-08-release}}).

**Context**
- Without it, nothing reaches a user until F5, after the map and out-of-core Leiden, the two longest and riskiest chains (`docs/ROADMAP.md`, "The risks that decide the plan"). Feedback on the engine, the planner's refusals and the Python surface would come last.
- The owner agreed to an unfrozen pre-release after F2 (2026-11-30).
- Production practice: Polars, DuckDB and Ruff published usable pre-1.0 versions for years, with breaking changes stated in release notes; PEP 440 pre-releases (`0.1.0a1`) are installed by `pip` only when asked for (`--pre` or an explicit version), and Cargo treats `0.1.0-alpha.1` the same way.
- The first release on a package registry is announced in `docs/STATE.md` and done in a later session (CLAUDE.md § 8). This pre-release is that first release.
- The wheels come from {{#m6-02-wheels}}. What `eg.config`, cancellation and "did you mean" add is {{#f5-01-python-core}}'s and may land after the pre-release.

**Design**
- **What ships:** the engine crates, the `everygraph` command line and the Python package as F2 leaves them: `ingest`, `info`, `verify`, `run` with every operation of the registry that is `stable` or `experimental` and runs inside a budget, `explain` and `--dry-run`. Not shipped: `map`, `open`, the viewer, `g.communities()` beyond RAM.
- **Versions:** `0.1.0a1` on PyPI and `0.1.0-alpha.1` on crates.io; later pre-releases count up. The GitHub release is marked as a pre-release.
- **Formats not frozen.** Decide and record in `design/DECISIONS.md` how a file written by a pre-release is marked, so that a 0.1 reader refuses it with a message that names the version that wrote it, instead of misreading it (for example a pre-release value in the header's format version). The release notes, `README.md`, `everygraph --version`, the `info` document and `eg.__version__` say that files written by a pre-release may not open in 0.1.
- **The API is not frozen either:** names may change before 0.1 ({{#f5-02-api-stability}}); the release notes say so.
- **Release automation:** the workflow of {{#m6-02-wheels}} and a crates.io publish step, both by tag, both off until the owner has set up the credentials. A changelog file starts here.
- **Feedback:** the release notes ask for issues on GitHub, with a template that records the platform, the plan (`explain`) and the result hash.

**Acceptance criteria**
- [ ] On each platform of {{#m6-02-wheels}}, a clean environment installs the pre-release from TestPyPI with `pip install --pre`, ingests a small file, runs PageRank and WCC, and gets the hashes of Linux x86-64 (a CI job)
- [ ] A 0.1 reader built from the release branch refuses a file written by the pre-release with the message decided above (a test with a fixture file)
- [ ] The release notes, README, `--version`, the `info` document and `eg.__version__` say "pre-release, formats and names not frozen" (a test greps the outputs)
- [ ] `docs/STATE.md` announced the pre-release in an earlier session (CLAUDE.md § 8)
- [ ] The pre-release is published on PyPI and crates.io, and the GitHub release is marked as a pre-release
- [ ] `cargo package` of every published crate builds its tests: the heap tests of `everygraph-format` and `everygraph-ingest` include `everygraph-memtest/src/counting.rs` and `ledger.rs` by `#[path]`, which a packaged crate does not contain (review of PR #637)

**Needs the owner's hands.** Creating the PyPI project with its trusted publisher and the crates.io API token (or trusted publishing there) need the owner's logins. Everything else is prepared first; the publish steps stay off until then.

**Design reference.** `docs/api-sketch.md` (every public name, not frozen) and `docs/ux-contract.md` (the `info` document); `design/preview/style/web.html` (README header); the decision on how a pre-release file is marked is recorded in `design/DECISIONS.md`.

**What it waits for (2026-12-24).** The pre-release goes out as soon as the kernels are exposed with their progress and stops, an admitted ingest completes, the build reads Parquet, the wheels build, and no issue labelled `correctness` is open. The adaptation at pass boundaries, the frontier kernels out of core, the queries and views, the measured product ingest and the scheduled no-OOM and determinism jobs are F2's work after it: the pre-release's formats and names are not frozen, and it says so.

**Depends on** {{#f1-12-close}}, {{#f2-07-expose-kernels}}, {{#f2-44-progress-and-stop-checks}}, {{#f2-41-dictionary-leftovers}}, {{#m2-06-parquet-reader}}, {{#m3-16-metamorphic-oracle}}, {{#m6-02-wheels}}, and the issues labelled `correctness`: {{#f2-13-small-untracked-slopes}}, {{#f2-52-ingest-buffers-reserved}}, {{#f2-61-opening-planned}}, {{#f2-66-freed-small-blocks-held}} (correctness findings a release waits for)
