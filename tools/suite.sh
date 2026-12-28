#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Runs a whole test suite by hand, in its turn with the gates of the host:
#
#   tools/bound.sh 16G tools/suite.sh -p everygraph-engine [ARGS of `cargo nextest run`...]
#
# The suite of a crate uses every core. Two at once, or one beside the tests of a gate, make
# both slow and stop tests at their time limit. So the tests are built first, and the run then
# takes the lock of the class `gate` (tools/host_lock.sh), after a merge gate that waits. A few
# tests chosen by name need no turn: `cargo nextest run -p everygraph-engine NAME...`.
set -euo pipefail
cd "$(dirname "$0")/.."

[ $# -gt 0 ] || { sed -n '4,11p' "$0" | sed 's/^# \{0,1\}//' >&2; exit 2; }
# shellcheck source=tools/host_lock.sh
. tools/host_lock.sh
class=${EVERYGRAPH_HOST_CLASS:-gate}
[ "$class" != gate ] || gate_cores
# nextest refuses the one option with `--no-run`.
build=(); for a in "$@"; do [ "$a" = --no-fail-fast ] || build+=("$a"); done
cargo nextest run --no-run "${build[@]}" 6>&-
take_host_lock "$class" "[suite]" "tools/suite.sh $*" || exit 75
EVERYGRAPH_LOCK_HELD=$class cargo nextest run "$@" 6>&- 8>&-
