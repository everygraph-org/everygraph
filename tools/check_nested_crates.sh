#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Clippy over the crates outside the workspace that have their own lock file: the
# reference drivers under bench/references/, the programs of the wasm32 checks, the TSan
# canary and the fuzz packages. They build against the product crates of this commit, so
# a change of a product API breaks them; the workspace's checks never compile them.
#
#   tools/check_nested_crates.sh
set -euo pipefail
cd "$(dirname "$0")/.."
target=${CARGO_TARGET_DIR:-target}
# Pruned, not filtered: other steps of the gate write and delete under target/ meanwhile.
find . \( -name target -o -name .git \) -prune -o \
  -name Cargo.lock -not -path ./Cargo.lock -print | sort | while read -r lock; do
  dir=$(dirname "${lock#./}")
  # A fuzz package compiles with `--cfg fuzzing`, as `cargo fuzz` builds it.
  flags="" sub=nested
  if [[ $dir == */fuzz ]]; then flags="--cfg fuzzing" sub=nested-fuzzing; fi
  echo "clippy: $dir"
  RUSTFLAGS=$flags CARGO_TARGET_DIR=$target/$sub \
    cargo clippy --manifest-path "$dir/Cargo.toml" --all-targets --locked -- -D warnings
done
