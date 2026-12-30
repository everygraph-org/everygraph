#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Runs a command under a hard memory limit, with every other one that it runs under one cap.
#
#   tools/bound.sh [--first] [--weight N] LIMIT COMMAND [ARGS...]
#
# LIMIT is the command's own, such as 8G: its processes above it are ended by the kernel,
# and the command goes on (OOMPolicy=continue). All that runs through here is in the slice
# everygraph.slice of the user's systemd, whose cap is 4/5 of the host's memory, with no
# swap. So a run without a bound, or many at once, never slow the host down or end a
# session. Above the cap the kernel ends the largest process of the slice: one without
# --first goes before one with it (a merge gate, a timed trial), whose memory would have to
# be half the cap larger. Linux 7.0 often ends a second one too, before the memory of the
# first is back, when that one is growing; 6.12 does not. --weight is the share of the CPU
# among them (CPUWeight, 100 for the others); `idle` is the least: the command gets only the
# time of a core that no other wants. The command has it in EVERYGRAPH_CPU_WEIGHT, for the
# scopes that it opens itself (tools/matrix.py).
#
# A whole test suite (`cargo nextest run` or `cargo test` with no test chosen by name) is refused:
# it uses every core, and takes its turn with the gates in tools/suite.sh. A job of the long-run
# queue has its turn already.
#
# The server of the shared compile cache is a service of its own in the slice, on every core
# and with a limit of 20G; while a measurement of time runs, tools/longrun.sh keeps it on the
# half of the gates. Else the first command that compiles starts it: it then stays in that
# command's limit and on that command's cores, and compiles there for everyone. A server that
# runs already is left as it is.
#
# Pages of a file count while they are in memory, in the limit and in the cap, and leave when
# the room is needed: a timing says under which limit it ran.
#
# Without a systemd of the user (macOS, CI, a container) the command runs with no limit, and
# a line says so.
set -euo pipefail

usage() { sed -n '/^#   tools/s/^#   //p' "$0" >&2; exit 2; }
adjust=500 weight=()
while :; do
  case ${1:-} in
    --first) adjust=0; shift ;;
    --weight) weight=(-p "CPUWeight=${2:?}"); export EVERYGRAPH_CPU_WEIGHT=$2; shift 2 ;;
    *) break ;;
  esac
done
if ! [[ ${1:-} =~ ^[0-9]+[KMG]?$ ]] || [ $# -lt 2 ]; then usage; fi
limit=$1; shift

# whole_suite COMMAND...: whether it is cargo that runs tests, and no test is chosen by name.
whole_suite() {
  while [ $# -gt 0 ] && [ "$(basename -- "$1")" != cargo ]; do shift; done
  [ $# = 0 ] || shift
  [[ ${1:-} != +* ]] || shift
  case ${1:-}/${2:-} in
    nextest/run | nextest/r) shift 2 ;;
    test/* | t/*) shift ;;
    *) return 1 ;;
  esac
  while [ $# -gt 0 ]; do
    case $1 in
      --no-run | --doc) return 1 ;;
      -E | --filterset | --filter-expr) [[ ${2:-} != *test\(* ]] || return 1; shift ;;
      -E* | --filterset=* | --filter-expr=*) [[ $1 != *test\(* ]] || return 1 ;;
      -p | --package | --exclude | --bin | --example | --test | --bench | -F | --features | -P | --profile | \
        --cargo-profile | --target | --target-dir | --manifest-path | -j | --jobs | --build-jobs | \
        --test-threads | --retries | --max-fail | --no-tests | --skip | --partition | --run-ignored | \
        --config | -Z | --color | --message-format | --*output | --*status-level) shift ;;
      -*) ;;
      *) return 1 ;;
    esac
    [ $# = 0 ] || shift
  done
}
if [ "${EVERYGRAPH_HOST_CLASS:-}" != long ] && whole_suite "$@"; then
  echo "bound: a whole suite takes its turn with the gates: tools/bound.sh 16G tools/suite.sh with the options of \`cargo nextest run\`. Or choose the tests by name" >&2
  exit 2
fi

if ! command -v systemd-run >/dev/null || ! systemctl --user show-environment >/dev/null 2>&1; then
  echo "bound: no systemd of the user: $1 runs without a memory limit" >&2
  exec "$@"
fi

# A service of the user's systemd starts above 0, and may not go below that: it keeps what it
# has, which is still far under the 500 of the others.
if [ "$adjust" = 0 ] && ! choom -n 0 -- true 2>/dev/null; then adjust=$(cat /proc/self/oom_score_adj); fi
slice=${EVERYGRAPH_SLICE:-everygraph.slice}
cap=${EVERYGRAPH_CAP:-$(awk '/^MemTotal:/ { printf "%dK", $2 * 4 / 5 }' /proc/meminfo)}
systemctl --user set-property --runtime "$slice" MemoryMax="$cap" MemorySwapMax=0
server=${slice%.slice}-sccache
if [ "$(basename "${RUSTC_WRAPPER:-none}")" = sccache ] && ! systemctl --user -q is-active "$server" &&
  ! pgrep -xu "$(id -u)" sccache >/dev/null; then
  # Two that start it at once: the second is refused, and the first one serves both.
  systemd-run --user -q --collect --unit="$server" --slice="$slice" -p MemoryMax=20G -p MemorySwapMax=0 \
    -p OOMPolicy=continue -p OOMScoreAdjust=500 \
    -E SCCACHE_START_SERVER=1 -E SCCACHE_NO_DAEMON=1 -E SCCACHE_IDLE_TIMEOUT=0 -E "PATH=$PATH" \
    "$(command -v sccache)" 2>/dev/null || true
fi
exec systemd-run --user --scope -q --collect --slice="$slice" -p MemoryMax="$limit" -p MemorySwapMax=0 \
  -p OOMPolicy=continue "${weight[@]}" choom -n "$adjust" -- "$@"
