#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# What the check of the blocks of a data part costs in whole operations (#1141): one iteration
# of PageRank, components, 16 searches and 10,000 look-ups of a list, each as a first pass,
# which checks what it reads, and as a second one, which does not. Without a check, with BLAKE3
# at 16, 64 and 256 KiB, and with XXH3-64 at 4, 16, 64 and 256 KiB. In each round the variants
# run one after another, the first of them another in each round, so that the rows of one round
# are pairs. Mapped and read around the page cache, at 1 and at 16 threads, on six graphs of six
# families in $EVERYGRAPH_DATA, of format 0.1, which this reads as they are and does not write.
#
#   lab/blocks/times.sh [ROUNDS]       (default 5)
#   tools/longrun.sh add @COMMIT time lab/blocks/times.sh     as a job of the queue
#
# The rows go to lab/blocks/times/*.tsv of $EVERYGRAPH_SCRATCH, and the table to the output
# (table.py).
set -euo pipefail
cd "$(dirname "$0")/../.."
data=${EVERYGRAPH_DATA:?the directory of the graphs}
rows=${EVERYGRAPH_SCRATCH:-$(dirname "$data")/scratch}/blocks-times/$(date +%Y%m%d-%H%M%S)
mkdir -p "$rows"
cargo build --release -q -p everygraph-determinism --example blocks
blocks=${CARGO_TARGET_DIR:-target}/release/examples/blocks
files=()
for g in roadnet-ca web-google cit-patents com-livejournal com-orkut ldbc-dota-league; do
  files+=("$data/$g/$g.eg")
done
for mode in mapped direct; do
  for threads in 1 16; do
    # From the drive one search is enough: a search is long there, and the bytes are exact.
    SEARCHES=$([ "$mode" = mapped ] && echo 16 || echo 1) \
      "$blocks" "$mode" "$threads" "${1:-5}" "${files[@]}" >"$rows/$mode-$threads.tsv"
  done
done
python3 lab/blocks/table.py ms "$rows"/*.tsv
echo "rows: $rows"
