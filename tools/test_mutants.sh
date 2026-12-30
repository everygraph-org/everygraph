#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Test of tools/mutants.sh with a stub `cargo`: a run builds in a directory of its own, and
# an empty one. A mutated crate left in a build directory that others use is fresh to cargo,
# because the true source is older: the next build there takes it as it is. And a run gives
# way: it has the CPU weight `idle`, no time limit of a test (the profile
# `mutants`, which has the order of the tests too), every core.
#
#   tools/test_mutants.sh
set -euo pipefail
unset CI RUSTC_WRAPPER "${!EVERYGRAPH_@}"  # what the gate, CI or a person sets is not the test's
src=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/test-mutants.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
fails=0
expect() {  # expect NAME WANTED ACTUAL
  if [ "$2" = "$3" ]; then echo "ok: $1"; else echo "FAIL: $1: wanted [$2], got [$3]"; fails=$((fails + 1)); fi
}

mkdir -p "$tmp/repo/tools" "$tmp/bin" "$tmp/shared"
cp "$src/tools/mutants.sh" "$src/tools/host_lock.sh" "$src/tools/bound.sh" "$tmp/repo/tools/"
cat >"$tmp/bin/cargo" <<'EOF'
#!/usr/bin/env bash
echo "${EVERYGRAPH_CPU_WEIGHT:-none} $NEXTEST_PROFILE ${RUSTC_WRAPPER:-none} $(nproc)" >"$STUB.how"
group=/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/cpu.idle
cat "$group" >"$STUB.idle" 2>/dev/null || true
echo "$CARGO_TARGET_DIR: $(ls -A "$CARGO_TARGET_DIR" 2>/dev/null | wc -l)" >>"$STUB"
mkdir -p "$CARGO_TARGET_DIR"; touch "$CARGO_TARGET_DIR/mutated"
out=$(dirname "$CARGO_TARGET_DIR")/mutants.out
# `ends`: until the one that watches the limit, a child of this process, has seen the end.
case ${FIRST:-} in
  hangs) exec sleep 60 ;;
  ends) mkdir -p "$out"; touch "$out/outcomes.json"; while pgrep -P $$ >/dev/null; do sleep 0.1; done ;;
esac
EOF
chmod +x "$tmp/bin/cargo"
export PATH="$tmp/bin:$PATH" STUB="$tmp/builds" EVERYGRAPH_LOCK_DIR="$tmp"
own=$tmp/repo/target/mutants/build
run() { : >"$STUB"; "$tmp/repo/tools/mutants.sh" "$@" >/dev/null; cat "$STUB"; }

expect "a caller's build directory is not used" "$own: 0" "$(CARGO_TARGET_DIR=$tmp/shared run crate a)"
expect "nothing is left in it" "" "$(ls -A "$tmp/shared")"
expect "a run starts from an empty directory" "$own: 0" "$(unset CARGO_TARGET_DIR; run file a b.rs)"

expect "a run gives way, and has every core" "idle mutants none $(nproc)" "$(cat "$STUB.how")"
if [ -s "$STUB.idle" ]; then
  expect "its control group is idle" 1 "$(cat "$STUB.idle")"
fi
# A test killed for its time is a failed one, and its endless mutant would be caught.
# The slow tests start last, also those that start first in a gate.
expect "the profile of the mutants kills no test for its time, and starts the slow ones last" \
  "{'max-fail': 1, 'terminate': 'immediate'}|priority -100|slow-timeout ['period'], priority 0 for all()" \
  "$(python3 -I -c '
import sys, tomllib
p = tomllib.load(open(sys.argv[1], "rb"))["profile"]["mutants"]
slow, every = p["overrides"]
print(p["fail-fast"], "priority {priority}".format(**slow), "slow-timeout {}, priority {priority} for {filter}".format(
    list(every["slow-timeout"]), **every), sep="|")' "$src/.config/nextest.toml")"
expect "in a job of the queue it stays in the group of the job" "none mutants none $(nproc)" \
  "$(EVERYGRAPH_LOCK_HELD=long run crate a >/dev/null; cat "$STUB.how")"

# The run without a mutant has a limit of its own: cargo-mutants gives it none.
first() { status=0; out=$(FIRST=$1 EVERYGRAPH_MUTANTS_FIRST_S=$2 "$tmp/repo/tools/mutants.sh" crate a 2>&1) || status=$?; }
first ends 50
expect "nobody watches a run whose first tests have ended" "0 " "$status $out"
# The outcomes of the run before are still there.
first hangs 1
expect "one whose first tests do not end is stopped, and says so" \
  "yes [mutants] the code without a mutant has not passed its tests after 1 s: stopped" \
  "$([ "$status" != 0 ] && echo yes) $(grep '^\[mutants\]' <<<"$out")"

[ "$fails" = 0 ] || { echo "$fails failed"; exit 1; }
