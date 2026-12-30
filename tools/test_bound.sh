#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Tests of tools/bound.sh, in a slice of its own with a cap of 300 MiB: a command keeps its
# status; one above its own limit is ended; and when two pass the cap together, the one
# without --first is ended, whichever came first, and the other lives on where it does not
# grow at that moment (see the header of bound.sh). A whole test suite is refused. Without a systemd of the user (a
# container) only the way without a limit is tested.
#
#   tools/test_bound.sh
set -euo pipefail
unset CI RUSTC_WRAPPER "${!EVERYGRAPH_@}"  # what the gate, CI or a person sets is not the test's
bound=$(cd "$(dirname "$0")" && pwd)/bound.sh
export EVERYGRAPH_SLICE=everygraphtest$$.slice EVERYGRAPH_CAP=300M
tmp=$(mktemp -d "${TMPDIR:-/tmp}/test-bound.XXXXXX")
# shellcheck disable=SC2317  # called by the trap
cleanup() {
  systemctl --user stop "$EVERYGRAPH_SLICE" 2>/dev/null || true
  systemctl --user revert "$EVERYGRAPH_SLICE" 2>/dev/null || true
  rm -rf "$tmp"
}
trap cleanup EXIT
fails=0
expect() {  # expect NAME WANTED ACTUAL
  if [ "$2" = "$3" ]; then echo "ok: $1"; else echo "FAIL: $1: wanted [$2], got [$3]"; fails=$((fails + 1)); fi
}
status() { local s=0; "$@" >/dev/null 2>&1 || s=$?; echo "$s"; }

expect "a limit that is no size is refused" 2 "$(status "$bound" many true)"
expect "a call without a command is refused" 2 "$(status "$bound" 1G)"
expect "a command keeps its status" 7 "$(status "$bound" 1G sh -c 'exit 7')"
mkdir "$tmp/bin" "$tmp/stub"
printf '#!/bin/sh\nexit 7\n' >"$tmp/stub/cargo"; chmod +x "$tmp/stub/cargo"
runs() { PATH=$tmp/stub:$PATH status "$bound" 1G "$@"; }  # 7 when cargo is reached
while read -r wanted command; do
  read -ra words <<<"$command"
  expect "a whole suite is refused, other calls of cargo run: $command" "$wanted" "$(runs "${words[@]}")"
done <<'EOF'
2 cargo nextest run
2 cargo nextest run --locked -p a -p b --no-fail-fast
2 cargo nextest run -p a --test planner -E binary(planner)
2 env A=b timeout 3000 cargo test -p a --lib -- --nocapture --test-threads 1
2 cargo +nightly test
7 cargo nextest run -p a a_test
7 cargo nextest run -p a -E test(/^builds::/)
7 cargo nextest run -p a --no-run
7 timeout 3000 cargo test -p a --test planner -- --nocapture --test-threads=1 lab
7 cargo test --doc
7 cargo build -p a
7 cargo mutants --in-diff d
EOF
expect "a job of the long-run queue has its turn" 7 "$(EVERYGRAPH_HOST_CLASS=long runs cargo nextest run)"
for tool in bash sh env sed basename; do ln -s "$(command -v $tool)" "$tmp/bin/"; done
expect "without systemd the command runs, and a line says that it has no limit" \
  "ran bound: no systemd of the user: sh runs without a memory limit" \
  "$(PATH=$tmp/bin "$bound" 1G sh -c 'echo ran' 2>"$tmp/said") $(cat "$tmp/said")"

if command -v systemd-run >/dev/null && systemctl --user show-environment >/dev/null 2>&1; then
  # eat.py MIB FILE: holds MIB of memory, then writes FILE and waits for FILE.end.
  cat >"$tmp/eat.py" <<'PY'
import pathlib, sys, time
held = bytearray(b"\1") * (int(sys.argv[1]) << 20)
pathlib.Path(sys.argv[2]).touch()
while not pathlib.Path(sys.argv[2] + ".end").exists():
    time.sleep(0.05)
PY
  touch "$tmp/alone.end"
  expect "a command within its limit ends well" 0 "$(status "$bound" 200M python3 -I "$tmp/eat.py" 100 "$tmp/alone")"
  expect "a command above its own limit is ended" 137 "$(status "$bound" 50M python3 -I "$tmp/eat.py" 100 "$tmp/alone")"
  expect "what is first runs from a service too" 7 \
    "$(status systemd-run --user --pipe --wait -q --collect -E EVERYGRAPH_SLICE -E EVERYGRAPH_CAP "$bound" --first 1G sh -c 'exit 7')"
  declare -A pid
  settled() { [ -e "$tmp/$1" ] || ! kill -0 "${pid[$1]}" 2>/dev/null; }  # it holds its memory, or it ended
  collide() {  # collide ORDER: the statuses of what is first and of the other
    rm -f "$tmp"/{first,lane}{,.end}
    for who in $1; do
      options=(); mib=150; [ "$who" = lane ] || { options=(--first); mib=200; }
      "$bound" "${options[@]}" 1G python3 -I "$tmp/eat.py" $mib "$tmp/$who" 2>/dev/null &
      pid[$who]=$!
      for _ in $(seq 1200); do ! settled "$who" || break; sleep 0.05; done
    done
    touch "$tmp/first.end" "$tmp/lane.end"
    first=0 lane=0
    wait "${pid[first]}" || first=$?
    wait "${pid[lane]}" || lane=$?
  }
  collide "first lane"
  expect "what is not first and passes the cap is ended, and what is first lives on" "0 137" "$first $lane"
  collide "lane first"
  expect "when what is first passes the cap, the other is ended" 137 "$lane"
fi
[ "$fails" = 0 ] || { echo "$fails failed"; exit 1; }
echo "bound: all ok"
