#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Builds oracle/gve/leiden.cxx against the pinned source of GVE-Leiden (MIT), with the
# flags of its main.sh. Needs git, g++ with OpenMP, and the network.
#
#   oracle/gve/build.sh DIR      # the source goes to DIR/src, the program to DIR/leiden,
#                                # and the commit, for the version in the rows, to DIR/COMMIT
set -euo pipefail

# github.com/puzzlef/leiden-communities-openmp, as bench/references/build.sh.
COMMIT=f741a40717a1b207d53289c5cdda36ce858477a7
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DIR="${1:?usage: oracle/gve/build.sh DIR}"

mkdir -p "$DIR/src"
git -C "$DIR/src" init -q
git -C "$DIR/src" fetch -q --depth 1 https://github.com/puzzlef/leiden-communities-openmp "$COMMIT"
git -C "$DIR/src" -c advice.detachedHead=false checkout -q "$COMMIT"
echo "$COMMIT" > "$DIR/COMMIT"
g++ -std=c++17 -O3 -fopenmp -I"$DIR/src" "$HERE/leiden.cxx" -o "$DIR/leiden"
