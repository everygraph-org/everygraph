#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Tests of tools/longrun.sh in a scratch repository with a local origin, a fake `cargo`,
# fake tools/fuzz.sh, tools/mutants.sh and tools/matrix.py, and a `systemd-run` that only
# runs its command: no network. The queue runs one job at a time, each holding the host
# lock's class `long`, each with one result line; a job stays in the queue until then. A
# job that exits 0 and shows no tests or runs is `empty`; any other exit is `failed`.
#
#   tools/test_longrun.sh
set -euo pipefail
unset CI EVERYGRAPH_LOCK_HELD EVERYGRAPH_HOST_CLASS EVERYGRAPH_LOCK_WAIT_S EVERYGRAPH_TIER
src=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/test-longrun.XXXXXX")
pids=()
# shellcheck disable=SC2317  # called by the trap
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT
fails=0
expect() {  # expect NAME WANTED ACTUAL
  if [ "$2" = "$3" ]; then echo "ok: $1"; else echo "FAIL: $1: wanted [$2], got [$3]"; fails=$((fails + 1)); fi
}
await() {  # await FILE PATTERN: 60 s at most
  local _
  for _ in $(seq 600); do grep -q "$2" "$1" 2>/dev/null && return 0; sleep 0.1; done
  echo "FAIL: no [$2] in $1 after 60 s"; cat "$1" 2>/dev/null; exit 1
}

export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.org
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.org
git init -q --bare -b dev "$tmp/origin.git"
git clone -q "$tmp/origin.git" "$tmp/repo" 2>/dev/null
cd "$tmp/repo"
mkdir tools
cp "$src/tools/longrun.sh" "$src/tools/host_lock.sh" "$src/tools/bound.sh" tools/
# The fake fuzz.sh: a find (status 1) after 100 runs. libFuzzer then prints no Done line.
printf '#!/bin/sh\nprintf "\\n#2\\tINITED cov: 5\\n#100\\tpulse  cov: 9\\n==1== ERROR: deadly signal\\n"\nexit 1\n' >tools/fuzz.sh
# The fake mutants.sh: `diff BASE` records BASE; `pr` writes two caught mutants and exits
# with the status in $tmp/status-mutants.
cat >tools/mutants.sh <<EOF
#!/bin/sh
case \$1 in
  diff) echo "\$2" >>"$tmp/bases"; echo 2 ;;
  pr) mkdir -p target/mutants/mutants.out; printf 'a\\nb\\n' >target/mutants/mutants.out/caught.txt
    exit \$(cat "$tmp/status-mutants" 2>/dev/null || echo 0) ;;
esac
EOF
# The fake matrix.py: records its arguments, then the row file on a line of its own, writes four rows there and
# exits with the status in $tmp/status-matrix.
cat >tools/matrix.py <<EOF
import os, sys
a = sys.argv[1:]
out = a[a.index("--out") + 1]
open("$tmp/matrix-args", "w").write(" ".join(x for x in a if x not in ("--out", out)) + "\n" + out + "\n")
open(out, "w").write("".join('{"kind": "%s"}\n' % k for k in ("sweep", "cell", "cell", "skipped")))
sys.exit(int(open("$tmp/status-matrix").read()) if os.path.exists("$tmp/status-matrix") else 0)
EOF
chmod +x tools/fuzz.sh tools/mutants.sh
git add -A; git commit -q -m base; git push -q origin dev

# The fake cargo prints the lines of $tmp/say-WORD (WORD: its first argument) and exits
# with the status in $tmp/status-WORD; it records the lock it runs under, and waits while
# $tmp/hold exists. With --no-run it names the fake test binary $tmp/bin/one-test, which
# fails at its first run when $tmp/fail-one exists and at every run when $tmp/fail-all does.
mkdir "$tmp/bin"
cat >"$tmp/bin/cargo" <<EOF
#!/bin/sh
case "\$*" in *--no-run*)
  echo '{"reason": "compiler-artifact", "target": {"name": "t"}, "executable": "$tmp/bin/one-test"}'; exit 0 ;;
esac
w=\$1
echo "\$w \${EVERYGRAPH_LOCK_HELD:-none} \${EVERYGRAPH_TIER:-none}" >>"$tmp/ran"
for _ in \$(seq 600); do [ -e "$tmp/hold" ] || break; sleep 0.1; done
cat "$tmp/say-\$w" 2>/dev/null
exit \$(cat "$tmp/status-\$w" 2>/dev/null || echo 0)
EOF
cat >"$tmp/bin/systemd-run" <<'EOF'
#!/bin/sh
while [ $# -gt 0 ]; do case $1 in --user | --scope | -q | --collect | --slice=*) shift ;; -p) shift 2 ;; *) break ;; esac; done
exec "$@"
EOF
cat >"$tmp/bin/one-test" <<EOF
#!/bin/sh
[ -e "$tmp/fail-all" ] && exit 101
[ -e "$tmp/fail-one" ] && mkdir "$tmp/failed-once" 2>/dev/null && exit 101
echo "test result: ok. 1 passed; 0 failed"
EOF
chmod +x "$tmp/bin/cargo" "$tmp/bin/systemd-run" "$tmp/bin/one-test"
export PATH=$tmp/bin:$PATH EVERYGRAPH_LONGRUN=$tmp/lr EVERYGRAPH_LOCK_DIR=$tmp
lr=tools/longrun.sh
results() { sed -E 's/^[^ ]+ [^ ]+ //; s/ wall=[0-9]+s log=.*//' "$tmp/lr/results.txt" | paste -sd'|'; }

expect "a job that is not in the list is refused" 2 "$($lr add bogus >/dev/null 2>&1; echo $?)"
expect "fuzz takes a number of seconds" 2 "$($lr add fuzz text soon >/dev/null 2>&1; echo $?)"
$lr add tier nightly >/dev/null
$lr add sizes >/dev/null
$lr add fuzz text 5 >/dev/null
expect "the queue holds the jobs in order" "tier nightly|sizes|fuzz text 5" "$(paste -sd'|' "$tmp/lr/queue")"
echo "not a job" >>"$tmp/lr/queue"

# The runner waits while another long run holds the class.
echo '     Summary [   1.000s] 3 tests run: 3 passed, 0 skipped' >"$tmp/say-nextest"
printf 'test result: FAILED. 2 passed; 1 failed; 0 ignored\ntest result: ok. 0 passed; 0 failed; 0 ignored\n' >"$tmp/say-test"
echo 101 >"$tmp/status-test"
exec 7>>"$tmp/everygraph-long.lock"
flock -n 7
$lr run >"$tmp/runner.out" 2>&1 7>&- & pids+=($!)
await "$tmp/runner.out" "waits for the host's long lock"
expect "no job runs while the class is held" "" "$(cat "$tmp/ran" 2>/dev/null)"
exec 7>&-
wait "${pids[@]}"; pids=()
expect "one result line per job, each counted from what it ran" \
  "tier nightly: ok tests=3 passed=3 exit=0|sizes: failed tests=3 failed=1 exit=101|fuzz text 5: failed runs=100 exit=1|not a job: refused, not a job" \
  "$(results)"
expect "each job ran holding the class long, the tier set" "nextest long nightly,test long none" "$(paste -sd, "$tmp/ran")"
expect "the queue is empty" "" "$(cat "$tmp/lr/queue")"

# A job stays in the queue while it runs.
: >"$tmp/lr/results.txt"; : >"$tmp/ran"; touch "$tmp/hold"
$lr add tier pr >/dev/null
$lr run >/dev/null 2>&1 & pids+=($!)
await "$tmp/ran" "nextest"
expect "the running job is still in the queue" "tier pr" "$(cat "$tmp/lr/queue")"
rm "$tmp/hold"
wait "${pids[@]}"; pids=()
expect "and leaves it with its result line" " tier pr: ok" "$(cat "$tmp/lr/queue") $(results | cut -d' ' -f1-3)"

# Exit 0 with nothing run is `empty`; a non-zero exit with nothing run is `failed`.
: >"$tmp/lr/results.txt"
echo '     Summary [   0.000s] 0 tests run: 0 passed, 0 skipped' >"$tmp/say-nextest"
$lr add tier pr >/dev/null
$lr run >/dev/null 2>&1
: >"$tmp/say-nextest"; echo 2 >"$tmp/status-nextest"
$lr add tier pr >/dev/null
$lr run >/dev/null 2>&1
expect "a job that ran no test is empty, or failed when it exits non-zero" \
  "tier pr: empty tests=0 passed=0 exit=0|tier pr: failed tests=0 exit=2" "$(results)"

# repeat: failed when one run fails, and when all do.
: >"$tmp/lr/results.txt"
$lr add repeat p t one 4 >/dev/null
$lr run >/dev/null 2>&1
touch "$tmp/fail-one"; $lr add repeat p t one 4 >/dev/null
$lr run >/dev/null 2>&1
touch "$tmp/fail-all"; $lr add repeat p t one 4 >/dev/null
$lr run >/dev/null 2>&1
expect "repeat: ok when every run passes, failed when one or all fail" \
  "repeat p t one 4: ok tests=4 failed=0 exit=0|repeat p t one 4: failed tests=3 failed=1 exit=1|repeat p t one 4: failed tests=0 failed=4 exit=1" \
  "$(results)"

# A job on another ref of origin; list shows the last results.
git switch -q -c side; echo side >side.txt; git add side.txt; git commit -q -m side; git push -q origin side
: >"$tmp/lr/results.txt"
$lr add @side sizes >/dev/null
$lr run >/dev/null 2>&1
expect "@REF runs on origin's REF" "$(git rev-parse --short side) @side sizes" \
  "$(cut -d' ' -f2-4 "$tmp/lr/results.txt" | sed 's/:$//')"
expect "list says what runs, the queue and the last results" "running: nothing|queue:|last results:" \
  "$($lr list | grep -v '^  ' | paste -sd'|')"

# A runner started from a worktree goes on when the worktree is removed.
: >"$tmp/lr/results.txt"; : >"$tmp/ran"; rm -f "$tmp"/status-*
echo '     Summary [   1.000s] 3 tests run: 3 passed, 0 skipped' >"$tmp/say-nextest"
git worktree add -q --detach "$tmp/lane" dev
touch "$tmp/hold"
$lr add tier pr >/dev/null
$lr add tier nightly >/dev/null
"$tmp/lane/tools/longrun.sh" start >/dev/null
await "$tmp/ran" "nextest"
git worktree remove --force "$tmp/lane"
rm "$tmp/hold"
await "$tmp/lr/results.txt" "tier nightly"
expect "a runner outlives the worktree that started it" \
  "tier pr: ok tests=3 passed=3 exit=0|tier nightly: ok tests=3 passed=3 exit=0" "$(results)"
flock "$tmp/lr/runner.lock" true

# mutants diff last: the diff since the last `mutants diff` on dev that tested its mutants.
: >"$tmp/lr/results.txt"
git switch -q dev
$lr add mutants diff last >/dev/null
$lr run >/dev/null 2>&1
first=$(git rev-parse --short HEAD)
$lr add mutants diff "$first" >/dev/null
$lr run >/dev/null 2>&1
echo two >two.txt; git add two.txt; git commit -q -m two; git push -q origin dev
echo 101 >"$tmp/status-mutants"; $lr add mutants diff last >/dev/null
$lr run >/dev/null 2>&1
echo 2 >"$tmp/status-mutants"; $lr add mutants diff last >/dev/null
$lr run >/dev/null 2>&1
$lr add mutants diff last >/dev/null
$lr run >/dev/null 2>&1
m="mutants=2 caught=2 missed=0 timeout=0 unviable=0"
expect "mutants diff last: failed with no earlier run, then counted from what ran" \
  "mutants diff last: failed mutants=0 caught=0 missed=0 timeout=0 unviable=0 exit=1|mutants diff $first: ok $m exit=0|mutants diff last: failed $m exit=101|mutants diff last: failed $m exit=2|mutants diff last: failed $m exit=2" \
  "$(results)"
expect "a run that did not test its mutants is no base; one with missed mutants is" \
  "$first $first $first $(git rev-parse --short HEAD)" "$(paste -sd' ' "$tmp/bases")"

# matrix: release builds, then the subset with --check; its rows under matrix/.
: >"$tmp/lr/results.txt"; : >"$tmp/ran"
$lr add matrix validation --ops pagerank >/dev/null
$lr run >/dev/null 2>&1
echo 1 >"$tmp/status-matrix"; $lr add matrix validation >/dev/null
$lr run >/dev/null 2>&1
expect "matrix: its cells counted; a broken guarantee fails" \
  "matrix validation --ops pagerank: ok cells=2 skipped=1 absent=0|matrix validation: failed cells=2 skipped=1 absent=0" \
  "$(results | sed -E 's/ rows=[^ |]+//g; s/ exit=[0-9]+//g')"
expect "the matrix job builds first" "build long none,build long none" "$(paste -sd, "$tmp/ran")"
expect "its arguments, and its rows under the queue's matrix/" "run validation --check 1" \
  "$(head -n 1 "$tmp/matrix-args") $(sed -n 2p "$tmp/matrix-args" | grep -c "^$tmp/lr/matrix/.*-validation\.jsonl$")"

echo "test_longrun: $fails failed"
[ $fails = 0 ]
