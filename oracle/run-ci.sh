#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The oracle suite that runs on every pull request (issue #6; job `gate (oracle)` in
# .github/workflows/ci.yml). Needs cargo, uv, zstd and tar. The only download after
# `uv sync` is the LDBC test graphs (registry dataset ldbc-test, 10 kB, checksums pinned),
# and none when $EVERYGRAPH_DATA/ldbc-test holds them: they are copied from there and
# verified against the registry's checksums. They are not committed: LDBC states no
# licence for them (datasets.toml, `local_only`).
#
#   oracle/run-ci.sh                      # work directory under $TMPDIR, removed at the end
#   ORACLE_WORK=dir oracle/run-ci.sh      # keep the corpus and references in `dir`
#   ORACLE_PART=corpus oracle/run-ci.sh   # one of the two halves CI runs in parallel:
#   ORACLE_PART=seeded oracle/run-ci.sh   # `seeded` is the seeded bugs, `corpus` the
#                                         # rest (default: both)
#
# The oracle crate's own tests and the planner's on the CI corpus are not here: nextest
# runs them in every gate and CI test job, on a part of the corpus that EVERYGRAPH_TIER
# sets.
#
# On a shared machine run it under a memory limit, for example
#   systemd-run --user --scope -p MemoryMax=8G -p MemorySwapMax=0 oracle/run-ci.sh
# The Python reference runs bound themselves too (--max-memory-gib per job).
#
# Each step prints its own summary; the script stops at the first failure.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
if [[ -n "${ORACLE_WORK:-}" ]]; then
    WORK="$ORACLE_WORK"
    mkdir -p "$WORK"
else
    WORK="$(mktemp -d)"
    trap 'rm -rf "$WORK"' EXIT
fi
JOBS="${ORACLE_JOBS:-2}"
PART="${ORACLE_PART:-all}"
part() { [[ "$PART" == all || "$PART" == "$1" ]]; }
MEM="${ORACLE_MEMORY_GIB:-3}"
step() { printf '\n== %s (%s, %d s)\n' "$1" "$(date +%T)" "$((SECONDS - START))"; }
START=$SECONDS
. "$ROOT/oracle/ldbc-unpack.sh"
# The oracle checks answers, not speed: fat LTO would cost most of the build time.
export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16

step "Rust: build the oracle, the dataset fetcher and the tests that read the corpus"
cargo build -p everygraph-oracle -p everygraph-bench --release --locked
if part corpus; then
    cargo test --release --locked --no-run -p everygraph-kernels --test oracle --test ldbc
    cargo test --release --locked --no-run -p everygraph-query --test oracle
fi
if part seeded; then
    cargo test --release --locked --no-run -p everygraph-oracle --test seeded_bugs
fi
RELEASE="${CARGO_TARGET_DIR:-$ROOT/target}/release"
ORACLE="$RELEASE/everygraph-oracle"

step "Corpus: CI tier"
rm -rf "$WORK/ci"
"$ORACLE" corpus --tier ci --out "$WORK/ci"

step "Generated tier-1 datasets of the registry (no network)"
"$RELEASE/everygraph-bench" fetch --data "$WORK/data" \
    synth-weighted-gnm-1000-5000 synth-bipartite-300x200 synth-path-100 synth-cycle-100 \
    synth-star-100 synth-complete-20 synth-grid-30x30 synth-barbell-10 synth-gnm-1000-5000 \
    > "$WORK/fetch.log" 2>&1 || { cat "$WORK/fetch.log"; exit 1; }
echo "9 generated datasets in $WORK/data"

step "Python: references (NetworkX, python-igraph, scipy), tests, semantics probe, golden files"
cd "$ROOT/oracle"
uv sync --locked --quiet
uv run --locked oracle-ref run "$WORK/ci" --jobs "$JOBS" --max-memory-gib "$MEM"
uv run --locked pytest -q
uv run --locked oracle-ref probe --check > /dev/null && echo "semantics probe unchanged"
uv run --locked oracle-ref golden --check --data-root "$WORK/data"
cd "$ROOT"

if part corpus; then
    step "In-process references against the Python references"
    "$ORACLE" check --corpus "$WORK/ci" --plugin reference --require-python

    step "Toy kernel against everything"
    "$ORACLE" check --corpus "$WORK/ci" --plugin toy --require-python

    step "Edge-map kernels (#44, #47–#50) against everything, on every source and configuration"
    EVERYGRAPH_ORACLE_CORPUS="$WORK/ci" cargo test -p everygraph-kernels --release --locked \
        --test oracle -- --nocapture

    step "Point queries (#90) against everything, on every source"
    EVERYGRAPH_ORACLE_CORPUS="$WORK/ci" cargo test -p everygraph-query --release --locked \
        --test oracle -- --nocapture

    step "Golden files (karate and the generated tier-1 datasets)"
    "$ORACLE" golden --dir "$ROOT/oracle/golden" --data-root "$WORK/data"

    step "LDBC Graphalytics test graphs against their reference outputs"
    if [[ -n "${EVERYGRAPH_DATA:-}" && -d "$EVERYGRAPH_DATA/ldbc-test" ]]; then
        mkdir -p "$WORK/data/ldbc-test"
        cp "$EVERYGRAPH_DATA"/ldbc-test/*.tar.zst "$WORK/data/ldbc-test/"
        chmod u+w "$WORK/data/ldbc-test"/*
    fi
    ldbc_unpack "$RELEASE/everygraph-bench" "$WORK/data" "$WORK/ldbc" ldbc-test
    "$ORACLE" ldbc --graphs "$WORK/ldbc" --expect "$ROOT/oracle/ldbc-expected.json"
    EVERYGRAPH_LDBC_GRAPHS="$WORK/ldbc" cargo test -p everygraph-kernels --release --locked \
        --test ldbc -- --nocapture
fi

if part seeded; then
    step "Seeded bugs, with the Python references"
    EVERYGRAPH_ORACLE_CORPUS="$WORK/ci" cargo test -p everygraph-oracle --release --locked \
        --test seeded_bugs -- --nocapture
fi

printf '\noracle CI suite passed in %d s\n' "$((SECONDS - START))"
