#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Tests of tools/longrun.sh in a scratch repository with a local origin, a fake `cargo`,
# fake tools/fuzz.sh, tools/mutants.sh and tools/matrix.py, and a `systemd-run` that only
# runs its command: no network. The queue runs one job at a time, each holding the host
# lock's class `long`, each with one result line; a job stays in the queue until then. A
# job that exits 0 and shows no tests or runs is `empty`; any other exit is `failed`. A
# measurement of time goes first once nobody works, on its half of the cores; any other job
# gives way.
#
#   tools/test_longrun.sh
set -euo pipefail
unset CI RUSTC_WRAPPER "${!EVERYGRAPH_@}"  # what the gate, CI or a person sets is not the test's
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
mkdir tools bench .config
printf '[[subset]]\nname = "validation"\nkind = "thresholds"\n[[subset]]\nname = "timing"\n' >bench/matrix.toml
printf '[profile.queue]\n' >.config/nextest.toml
cp "$src/tools/longrun.sh" "$src/tools/host_lock.sh" "$src/tools/bound.sh" tools/
# The fake fuzz.sh: a find (status 1) after 100 runs. libFuzzer then prints no Done line.
printf '#!/bin/sh\nprintf "\\n#2\\tINITED cov: 5\\n#100\\tpulse  cov: 9\\n==1== ERROR: deadly signal\\n"\nexit 1\n' >tools/fuzz.sh
# The fake mutants.sh: `diff BASE` records BASE, and gives the count in $tmp/count-mutants or
# fails without one; `pr` writes two mutants to the list in $tmp/list-mutants and exits with
# the status in $tmp/status-mutants.
echo 2 >"$tmp/count-mutants"; echo caught >"$tmp/list-mutants"
cat >tools/mutants.sh <<EOF
#!/bin/sh
case \$1 in
  diff) echo "\$2" >>"$tmp/bases"; cat "$tmp/count-mutants" ;;
  report) echo "report of \$2: missed, then timed out" ;;
  pr) mkdir -p target/mutants/mutants.out; printf 'a\\nb\\n' >"target/mutants/mutants.out/\$(cat "$tmp/list-mutants").txt"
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
echo "\$w \${EVERYGRAPH_CPU_WEIGHT:-full} \${NEXTEST_PROFILE:-default}" >>"$tmp/how"
for _ in \$(seq 600); do [ -e "$tmp/hold" ] || break; sleep 0.1; done
cat "$tmp/say-\$w" 2>/dev/null
exit \$(cat "$tmp/status-\$w" 2>/dev/null || echo 0)
EOF
cat >"$tmp/bin/systemd-run" <<'EOF'
#!/bin/sh
while [ $# -gt 0 ]; do case $1 in --user | --scope | -q | --collect | --slice=*) shift ;; -p) shift 2 ;; *) break ;; esac; done
exec "$@"
EOF
# The compile server is the process whose pid is in $tmp/server; no slice is changed.
cat >"$tmp/bin/systemctl" <<EOF
#!/bin/sh
case "\$*" in *MainPID*) cat "$tmp/server" 2>/dev/null || echo 0 ;; esac
EOF
cat >"$tmp/bin/one-test" <<EOF
#!/bin/sh
[ -e "$tmp/fail-all" ] && exit 101
[ -e "$tmp/fail-one" ] && mkdir "$tmp/failed-once" 2>/dev/null && exit 101
echo "test result: ok. 1 passed; 0 failed"
EOF
cat >"$tmp/bin/measure" <<EOF
#!/bin/sh
if [ "\$1" = hang ]; then echo \$\$ >"$tmp/hangs"; exec sleep 600; fi
cpus() { taskset -pc \$1 | sed 's/.*: //'; }
echo "\$1 \${EVERYGRAPH_CPU_WEIGHT:-full} \$(cpus \$\$) \$(cpus \$(cat "$tmp/server"))" >>"$tmp/ran"
flock -s -n "$tmp/everygraph-cores.lock" true && echo "a gate could take every core" >>"$tmp/ran"
echo row
EOF
chmod +x "$tmp/bin/cargo" "$tmp/bin/systemd-run" "$tmp/bin/systemctl" "$tmp/bin/one-test" "$tmp/bin/measure"
export EVERYGRAPH_LONGRUN_POLL=0.05
export PATH=$tmp/bin:$PATH EVERYGRAPH_LONGRUN=$tmp/lr EVERYGRAPH_LOCK_DIR=$tmp
lr=tools/longrun.sh
results() { sed -E 's/^[^ ]+ [^ ]+ //; s/ wall=[0-9]+s log=.*//' "$tmp/lr/results.txt" | paste -sd'|'; }

expect "a job that is not in the list is refused" 2 "$($lr add bogus >/dev/null 2>&1; echo $?)"
expect "fuzz takes a number of seconds" 2 "$($lr add fuzz text soon >/dev/null 2>&1; echo $?)"
expect "a word that the queue would split is refused" 2 "$($lr add time sh -c 'echo first; exit 3' >/dev/null 2>&1; echo $?)"
expect "and an empty one" 2 "$($lr add time measure '' >/dev/null 2>&1; echo $?)"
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
expect "each gives way, with the long time limits" "nextest idle queue,test idle queue" "$(paste -sd, "$tmp/how")"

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

# A run whose mutants were all left untested is a failure, and so is a diff that cannot be
# counted; a diff without a mutant is nothing to run.
: >"$tmp/lr/results.txt"; echo 0 >"$tmp/status-mutants"
mutants() { $lr add mutants diff "$first" >/dev/null; $lr run >/dev/null 2>&1; }
echo unviable >"$tmp/list-mutants"; mutants
echo 0 >"$tmp/count-mutants"; mutants
rm "$tmp/count-mutants"; mutants
n="caught=0 missed=0 timeout=0"
expect "a mutant run that tested nothing fails, but for a diff without a mutant" \
  "mutants diff $first: failed mutants=2 $n unviable=2 exit=1|mutants diff $first: empty mutants=0 $n unviable=0 exit=0|mutants diff $first: failed mutants=0 $n unviable=0 exit=1" \
  "$(results)"
echo 2 >"$tmp/count-mutants"; echo caught >"$tmp/list-mutants"; mutants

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

# growth: release builds, then the check; its last line is the evidence.
: >"$tmp/lr/results.txt"; : >"$tmp/ran"; mkdir -p "$tmp/lr/target/release"
printf '#!/bin/sh\n[ "$1 $2 $3" = "growth --work %s" ] || exit 2\necho "chain kcore FAILED"\necho "growth: cases=30 failed=1"\nexit 1\n' \
  "$tmp/lr/tmp" >"$tmp/lr/target/release/everygraph-bench"
chmod +x "$tmp/lr/target/release/everygraph-bench"
$lr add growth >/dev/null
$lr run >/dev/null 2>&1
expect "growth: builds first, its cases counted; one that grows too fast fails" \
  "build long none growth: failed cases=30 failed=1 exit=1" "$(cat "$tmp/ran") $(results)"

# A mutant job's log ends with its lists.
expect "the log of a mutant job ends with its report" "report of mutants of $(git rev-parse --short HEAD): missed, then timed out" \
  "$(tail -n 1 "$(find "$tmp/lr/logs" -name '*mutants.log' | sort | tail -n 1)")"

# A measurement of time goes first, on its half, with the compile server on the other, and
# holds the cores; an earlier job that measures none runs after it.
. tools/host_lock.sh
cpus() { taskset -c "$1" sh -c 'taskset -pc $$' | sed 's/.*: //'; }
sleep 600 & pids+=($!); echo $! >"$tmp/server"
expect "--now is for a measurement of time" 2 "$($lr add --now sizes >/dev/null 2>&1; echo $?)"
: >"$tmp/lr/results.txt"; : >"$tmp/ran"; rm -f "$tmp"/status-* "$tmp"/say-*
order() { results | tr '|' '\n' | cut -d: -f1 | paste -sd'|'; }
$lr add tier pr >/dev/null
$lr add time measure one >/dev/null
$lr add matrix timing >/dev/null
$lr add matrix validation >/dev/null
$lr run >/dev/null 2>&1
expect "measurements of time go first, those that measure none after them, in order" \
  "time measure one|matrix timing|tier pr|matrix validation" "$(order)"
expect "a measurement has its half, the full weight and the cores; the compile server the other half" \
  "one full $(cpus "$(host_half long)") $(cpus "$(host_half gate)")" "$(head -n 2 "$tmp/ran" | grep -v build)"
expect "after it the server has every core again" "$(cpus "$(host_half gate),$(host_half long)")" \
  "$(taskset -pc "$(cat "$tmp/server")" | sed 's/.*: //')"
expect "its evidence is its output" "ok lines=1 exit=0" "$(results | cut -d'|' -f1 | cut -d' ' -f4-)"

# While someone works in a worktree, it waits and the others run.
# The command at work waits longer than one look between two bursts of work.
burst='import time
while True:
    t = time.process_time()
    while time.process_time() - t < 0.05: pass
    time.sleep(0.5)'
busy() {  # busy [PROGRAM ARG...]: a command at work in a worktree
  [ -e "$tmp/lane" ] || git worktree add -q --detach "$tmp/lane" dev
  [ $# != 0 ] || set -- python3 -c "$burst"
  (cd "$tmp/lane" && exec "$@") & worker=$!; pids+=("$worker")
  await "/proc/$worker/comm" python  # a shell is nobody at work
}
export EVERYGRAPH_LONGRUN_POLL=0.2
: >"$tmp/lr/results.txt"; : >"$tmp/ran"
echo '     Summary [   1.000s] 3 tests run: 3 passed, 0 skipped' >"$tmp/say-nextest"
busy
$lr add time measure two >/dev/null
$lr add tier pr >/dev/null
$lr run >/dev/null 2>&1 & runner=$!; pids+=("$runner")
await "$tmp/lr/results.txt" "tier pr"
await "$tmp/lr/running" "waits until nobody works"
expect "while someone works the others run, and the measurement waits" "tier pr" "$(order)"
expect "list says so" "running: nothing: what is left waits until nobody works" "$($lr list | head -n 1)"
kill "$worker"
wait "$runner" || true
expect "it starts by itself once nobody does" "tier pr|time measure two" "$(order)"

# A command that waits for a child at work elsewhere is at work; one that waits for ever is not.
: >"$tmp/lr/results.txt"; : >"$tmp/lr/running"
busy python3 -c 'import subprocess, sys
p = subprocess.Popen([sys.executable, "-c", sys.argv[1]], cwd="/")
print(p.pid, file=open(sys.argv[2], "w"), flush=True)
p.wait()' "$burst" "$tmp/child"
await "$tmp/child" "[0-9]"; pids+=("$(cat "$tmp/child")")
$lr add time measure child >/dev/null
$lr run >/dev/null 2>&1 & runner=$!; pids+=("$runner")
await "$tmp/lr/running" "waits until nobody works"
expect "a command is at work while its child is" "" "$(order)"
kill "$worker" "$(cat "$tmp/child")"
orphan=$(cd "$tmp/lane" && { sleep 600 >/dev/null 2>&1 & echo $!; }); pids+=("$orphan")
wait "$runner" || true
expect "an orphan that sleeps in a worktree holds no measurement" "time measure child, there" \
  "$(order), $([ -e "/proc/$orphan" ] && echo there)"
kill "$orphan"

# So it does while a gate runs; with --now it waits for that gate alone.
git worktree remove --force "$tmp/lane"; busy
: >"$tmp/lr/results.txt"; : >"$tmp/ran"
exec 7>>"$tmp/everygraph-cores.lock"; flock -s -n 7
$lr add tier pr >/dev/null
$lr add --now time measure three >/dev/null
$lr run >/dev/null 2>&1 7>&- & runner=$!; pids+=("$runner")
await "$tmp/everygraph-time.first" "$runner"
: >"$tmp/everygraph-time.first"; await "$tmp/everygraph-time.first" "$runner"  # it looked again
expect "--now waits for the gate that runs, before the other jobs" "" "$(cat "$tmp/ran")"
exec 7>&-
wait "$runner" || true
expect "and not for who works in a worktree" "time measure three|tier pr" "$(order)"
expect "the mark that it waits is gone" no "$([ -e "$tmp/everygraph-time.first" ] && echo yes || echo no)"

# While a mutant run started by hand holds the class `long`, --now takes no core from the gates.
: >"$tmp/lr/results.txt"
exec 7>>"$tmp/everygraph-long.lock"; flock -n 7
$lr add --now time measure four >/dev/null
$lr run >/dev/null 2>&1 7>&- & runner=$!; pids+=("$runner")
await "$tmp/lr/running" "what holds the cores"
echo 0 >"$tmp/everygraph-time.first"  # each look takes the mark away
for _ in $(seq 600); do [ -e "$tmp/everygraph-time.first" ] || break; sleep 0.1; done
expect "--now waits for a long run too, and leaves the gates every core until then" \
  "running: nothing: --now time measure four waits for what holds the cores, no" \
  "$($lr list | head -n 1), $([ -e "$tmp/everygraph-time.first" ] && echo yes || echo no)"
exec 7>&-
wait "$runner" || true
expect "it runs after it" "time measure four" "$(order)"

# A backslash does not keep a job in the queue.
: >"$tmp/lr/results.txt"
$lr add --now time printf 'a\tb\n' >/dev/null
timeout 120 $lr run >/dev/null 2>&1 || true
expect "a job with a backslash runs once and leaves the queue" "time printf a\\tb\\n; 0" "$(order | paste -sd';'); $(wc -l <"$tmp/lr/queue")"
: >"$tmp/lr/queue"

# A runner that is stopped stops its job, and the job stays in the queue.
: >"$tmp/lr/results.txt"
$lr add --now time measure hang >/dev/null
$lr run >/dev/null 2>&1 & runner=$!; pids+=("$runner")
await "$tmp/hangs" "[0-9]"; pids+=("$(cat "$tmp/hangs")")
kill "$runner"; wait "$runner" || true
expect "and gives the compile server every core again" "$(cpus "$(host_half gate),$(host_half long)")" \
  "$(taskset -pc "$(cat "$tmp/server")" | sed 's/.*: //')"
expect "a runner that is stopped stops its measurement, which stays in the queue" "ended|--now time measure hang||free" \
  "$([ -e "/proc/$(cat "$tmp/hangs")" ] && echo runs || echo ended)|$(cat "$tmp/lr/queue")|$(results)|$(flock -s -n "$tmp/everygraph-cores.lock" true && echo free)"

echo "test_longrun: $fails failed"
[ $fails = 0 ]
