#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The nightly oracle suite (issue #6): the CI suite at larger scale, the golden files of
# every tier-1 dataset of the registry and of the extra SNAP graphs, the LDBC Graphalytics
# graphs of the S class (issue #177). Needs network (SNAP, Wikimedia, LDBC).
#
#   oracle/run-nightly.sh               # work directory under $TMPDIR, removed at the end
#   ORACLE_WORK=dir oracle/run-nightly.sh
#   ORACLE_DATA=dir oracle/run-nightly.sh   # reuse a data root already holding tier 1
#
# On a shared machine run it under a memory limit:
#   systemd-run --user --scope -p MemoryMax=8G -p MemorySwapMax=0 oracle/run-nightly.sh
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
DATA="${ORACLE_DATA:-$WORK/data}"
JOBS="${ORACLE_JOBS:-2}"
MEM="${ORACLE_MEMORY_GIB:-3}"
step() { printf '\n== %s (%s, %d s)\n' "$1" "$(date +%T)" "$((SECONDS - START))"; }
START=$SECONDS
# The oracle checks answers, not speed: fat LTO would cost most of the build time.
export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16

step "Rust: property-based tests with 2,000 cases each"
EVERYGRAPH_TIER=release cargo test -p everygraph-oracle --release --locked

cargo build -p everygraph-oracle -p everygraph-bench --release --locked
ORACLE="$ROOT/target/release/everygraph-oracle"

step "Corpus: nightly tier"
rm -rf "$WORK/nightly"
"$ORACLE" corpus --tier nightly --out "$WORK/nightly"

step "Python: references"
cd "$ROOT/oracle"
uv sync --locked --quiet
uv run --locked oracle-ref run "$WORK/nightly" --jobs "$JOBS" --max-memory-gib "$MEM"
cd "$ROOT"

# Before the downloads: a host that does not answer does not hide what these find.
step "In-process references, toy kernel and seeded bugs on the nightly corpus"
"$ORACLE" check --corpus "$WORK/nightly" --plugin reference --require-python
"$ORACLE" check --corpus "$WORK/nightly" --plugin toy --require-python
"$ORACLE" seeded-bugs --corpus "$WORK/nightly"

step "Golden files: tier 1 of the registry and the extra SNAP graphs (downloads, checksums verified)"
cd "$ROOT/oracle"
"$ROOT/target/release/everygraph-bench" fetch tier1 --data "$DATA"
uv run --locked oracle-ref golden --fetch
uv run --locked oracle-ref golden --check --data-root "$DATA"
cd "$ROOT"
# --relations: the in-process references, their invariants and the metamorphic relations
# on the graphs above the Python cap (com-youtube, roadnet-ca), which no Python
# reference checks.
"$ORACLE" golden --dir "$ROOT/oracle/golden" --data-root "$DATA" --require-all --relations --max-memory 7

step "LDBC Graphalytics: test graphs, graph500-22 and dota-league against their reference outputs (330 MB)"
. "$ROOT/oracle/ldbc-unpack.sh"
ldbc_unpack "$ROOT/target/release/everygraph-bench" "$DATA" "$WORK/ldbc" \
    ldbc-test ldbc-graph500-22 ldbc-dota-league
# graph500-22 needs about 3 GiB; LCC on dota-league (50 M edges on 61 k vertices) takes
# a few minutes, sequential.
"$ORACLE" ldbc --graphs "$WORK/ldbc" --expect "$ROOT/oracle/ldbc-expected.json" --max-memory 7
EVERYGRAPH_LDBC_GRAPHS="$WORK/ldbc" cargo test -p everygraph-kernels --release --locked \
    --test ldbc -- --nocapture

printf '\noracle nightly suite passed in %d s\n' "$((SECONDS - START))"
