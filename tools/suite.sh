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
# nextest refuses with `--no-run` the options that say when a run stops.
build=() skip=0
for a in "$@"; do
  case $a in
    --) build+=("${@:$((skip + ${#build[@]} + 1))}"); break ;;
    --no-fail-fast | --fail-fast | --max-fail=*) skip=$((skip + 1)) ;;
    *) build+=("$a") ;;
  esac
done
cargo nextest run --no-run "${build[@]}" 6>&-
take_host_lock "$class" "[suite]" "tools/suite.sh $*" || exit 75
# A stop of this script ends the tests, and the lock is free only once they have ended.
EVERYGRAPH_LOCK_HELD=$class env --default-signal=INT cargo nextest run "$@" 6>&- 8>&- & run=$!
trap 'kill "$run" 2>/dev/null || true' INT TERM
status=0
while :; do
  wait "$run" && status=0 || status=$?
  kill -0 "$run" 2>/dev/null || break
done
exit "$status"
