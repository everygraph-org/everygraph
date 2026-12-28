#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The quality of the communities on the small graphs of the six families and on planted
# ones: Everygraph and the reference tools (oracle/README.md, "The quality of the
# communities"). Fails when a tool fails, when Everygraph leaves a community disconnected,
# or when it says another modularity than the one measured; a gap to a reference is only
# recorded. Needs the network (the datasets, SNAP's groups, the source of GVE-Leiden).
#
#   oracle/run-quality.sh DIR      # the rows go to DIR/quality.jsonl, their tables to DIR/quality.md
#   ORACLE_DATA=dir oracle/run-quality.sh DIR   # reuse a data root already holding tier 1
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="$(mkdir -p "${1:?usage: oracle/run-quality.sh DIR}" && cd "$1" && pwd)"
DATA="${ORACLE_DATA:-$OUT/data}"
cd "$ROOT"

# The numbers are of the partitions, not of the time: fat LTO would cost most of the build.
export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
cargo build -p everygraph-cli -p everygraph-bench --release --locked
RELEASE="${CARGO_TARGET_DIR:-$ROOT/target}/release"
"$RELEASE/everygraph-bench" fetch --data "$DATA" ego-facebook com-youtube web-google roadnet-ca \
    synth-bipartite-300x200 wiki-clickstream-ptwiki-2024-01 soc-epinions1
oracle/gve/build.sh "$OUT/gve"

cd oracle
uv sync --locked --quiet
status=0
uv run --locked oracle-ref quality run \
    karate ego-facebook com-youtube web-google roadnet-ca synth-bipartite-300x200 \
    w-karate wiki-clickstream soc-epinions1 soc-epinions1@random \
    planted-20x100-80-8 lfr-0.2 lfr-0.4 lfr-0.6 lfr-0.7 \
    nested-sbm-0.2 nested-sbm-0.4 nested-sbm-0.6 nested-sbm-0.7 \
    --data-root "$DATA" --work "$OUT/work" --everygraph "$RELEASE/everygraph" --gve "$OUT/gve/leiden" \
    --out "$OUT/quality.jsonl" || status=$?
uv run --locked oracle-ref quality report "$OUT/quality.jsonl" > "$OUT/quality.md"
exit "$status"
