---
title: Wheels: two stable-ABI wheels per platform on free runners
milestone: F2 · Engine on every machine
labels: type:infra, area:python, P0, risk:low, size:M, lab-evidence
---
**Goal.** `pip install everygraph` works on Linux, macOS and Windows, for every CPython from 3.10, GIL and free-threaded, with the CLI binary and the viewer assets inside the wheel.

**Context**
- ADR 0019 left free-threaded Python open. PEP 803 (Final) answers it: a `cp315-abi3.abi3t` wheel loads on 3.15 and later, GIL and free-threaded; it cannot serve 3.14 or earlier. With `requires-python >= 3.10` that is **two** wheels per platform, `cp310-abi3` and `cp315-abi3.abi3t`, and no per-version 3.13t/3.14t wheels (r12 § 2.9, T3, PEP 803 read in full). maturin and PyO3 0.29+ build `abi3.abi3t`.
- Our classes are `frozen` and PyO3 0.30 assumes thread safety, but no test has run on a free-threaded interpreter (r12 § 6).
- CI must stay on free GitHub runners (owner's rule). rustworkx builds its wheels with cibuildwheel on free runners, `ubuntu-26.04-arm` included, with trusted publishing (r12 § 2.9).
- The runner probe ran PageRank and WCC on five machines (Linux x86-64 AMD and Intel, Linux arm64, macOS arm64 with 16 KiB pages, Windows): one hash per case on all five (REPORT § 5.1).
- Lab: a PyO3 abi3 wheel served CPython 3.10–3.14; `uv run --with` worked on 3.10, 3.12, 3.14.
- Platforms for 0.1 (`design/preview/choices.md` D6, approved): Linux and macOS fully supported; Windows builds and passes tests. Windows direct reads drop cached pages and macOS `F_NOCACHE` still serves cached pages (runner probe), so the read mode differs by platform (REPORT § 6.8 step 2).

**Design**
- maturin + cibuildwheel on free runners: manylinux and musllinux (x86_64, aarch64), macOS (arm64, x86_64), Windows (x86_64). Two wheels per platform: `cp310-abi3` and `cp315-abi3.abi3t`.
- Runtime CPU-feature dispatch (AVX2, AVX-512, NEON) instead of `target-cpu=native`.
- The `everygraph` CLI binary is in the wheel's scripts; the viewer assets are in the wheel once {{#m5-09-static-export}} lands.
- An sdist that builds with a stock Rust toolchain. A conda-forge recipe after 0.1.
- Publishing by trusted publishing. The first upload to PyPI is the pre-release ({{#f2-98-pre-release}}): announced in `docs/STATE.md` and done in a later session (CLAUDE.md § 8); creating the PyPI project and its trusted publisher needs the owner's login.
- The wheels are built in F2, for the pre-release, from the package as {{#f1-14-python-from-registry}} leaves it; the 0.1 Python core ({{#f5-01-python-core}}) and the viewer assets join the same wheels when they land.

**Lane.** Packages, block 1 (`docs/ROADMAP.md`, "F2's lanes"): the packaging of `everygraph-py` (`pyproject.toml`, the build configuration, a workflow of its own for the wheels) and the lock `ci-yml`; no Rust source of a crate changes. Opus medium; Tier 1 (the gate and the coordinator's read). It builds on GitHub's free runners and compiles little on this host. The upload to TestPyPI needs the owner's TestPyPI project and its trusted publisher (`CLAUDE.md` § 8): the workflow is written with the step, and until the owner has made them the step is checked by `twine check` on the built wheels and is skipped on a tag; the pull request says exactly what the owner sets up.

**Acceptance criteria**
- [ ] CI builds both wheels for every platform above on free runners.
- [ ] On each platform, a clean environment runs `pip install` of the built wheel, then a smoke test: ingest a small file, PageRank, WCC. The result hashes equal those of Linux x86-64 (test prints them).
- [ ] A free-threaded job (CPython 3.15t) runs story 10 and a threaded point-query loop (r12 E2) with no error and the same hashes.
- [ ] `uv run --with <wheel>` runs a plain script on 3.10 and on the newest CPython.
- [ ] The PR records each wheel's size beside the peers' sizes in r12 § 2.9 (rustworkx, igraph, NetworKit, DuckDB, Polars). No size bar.
- [ ] A publishing workflow uploads to TestPyPI on a tag; the PyPI step exists and is off until the release.
- [ ] The wheel installs the `everygraph` binary in its scripts, and the binary needs no runtime library beyond the system's C library: on each platform a CI job runs `everygraph --version` after a clean `pip install` and lists the binary's linked libraries (`ldd`, `otool -L`, `dumpbin /dependents`) (from m8-01-cli)

**Depends on** {{#f1-14-python-from-registry}}

**Design reference (decided 2026-11-25, `design/DECISIONS.md`).** Platforms: `design/preview/choices.md` D6. Packaging: ADR 0019 as amended for two stable-ABI wheels.
