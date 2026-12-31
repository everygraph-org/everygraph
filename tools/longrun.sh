#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The long-run queue of this host: the checks too slow for a gate and the measurements of
# time, one job at a time, at any hour.
#
#   tools/longrun.sh add [--now] [@REF] JOB...
#                                        append a job to the queue; --now: a measurement that
#                                        a decision waits for (below)
#   tools/longrun.sh start               start the runner, detached, unless one runs; it is
#                                        the main checkout's, whatever worktree starts it
#   tools/longrun.sh run                 the runner: runs the queue's jobs until it is empty
#   tools/longrun.sh list                the running job, the queue, the last results
#
# A job runs on origin/dev as fetched when it starts, or on origin's REF. Jobs:
#
#   sizes                      the no-OOM nightly sizes (memtest's ignored tests, release)
#   growth                     how the instructions of each operation grow with the graph
#                              (everygraph-bench growth, release)
#   fuzz TARGET [SECONDS]      tools/fuzz.sh run (default 1800 s); a find is copied to finds/.
#                              Only to reproduce a find: fuzz.yml fuzzes each target nightly
#   mutants crate PACKAGE [k/n]  tools/mutants.sh crate
#   mutants diff BASE          the mutants of the diff since BASE in the crates where an error
#                              is silent (the scope in tools/mutants.sh); BASE `last`
#                              is the commit of the last `mutants diff` on dev that tested
#                              its mutants (ok, empty, or failed with missed or timed-out
#                              mutants)
#   matrix SUBSET [ARGS...]    tools/matrix.py run SUBSET --check ARGS on release builds;
#                              the rows go to matrix/<date>-SUBSET.jsonl
#   tier TIER [ARGS...]        cargo nextest run --workspace at EVERYGRAPH_TIER=TIER
#   gate ARGS...               tools/gate.sh ARGS, for example `gate full --miri`, or
#                              `gate merge --only oracle-seeded` (the oracle's seeded half)
#   repeat PACKAGE TEST NAME N  N runs of test NAME of test binary TEST of PACKAGE
#                              (release), as many at once as there are CPUs
#   time COMMAND...            a measurement of time: a command, run in the worktree
#
# When each is due is `CADENCE` in tools/status.py, which prints it. `matrix validation --shapes host
# --limit 32G --jobs 8` and `tier release` run weekly, when nobody works on the machine, because they
# need its memory. The others run at any hour: `growth` (here, because a hosted runner has no counter
# of instructions), `gate merge --only oracle-seeded`, the planner's builds whole, `sizes`, and, after
# a change of the planner, of memory accounting or of a kernel, `matrix validation --shapes host
# --limit 32G --ops OP...` on what it reaches. One queued job covers every merge before it starts. A
# matrix job is green on memory when no run is killed, no process passes its budget, and every
# tight-limit run completes. A missed mutant or a broken guarantee becomes a box that day.
#
# A job that measures no time gives way to all other work: it has the CPU weight `idle`
# (tools/bound.sh), so it gets what the gates leave of the cores, and its tests get long time
# limits (the nextest profile `queue`).
#
# A measurement of time (`time`, and a `matrix` subset whose kind in bench/matrix.toml is not
# `thresholds`) goes first in the queue, and has the half `long` of the cores for itself
# (tools/host_lock.sh). It starts by itself when nobody works: no gate runs, and between ten looks
# $EVERYGRAPH_LONGRUN_POLL seconds apart (default 60) no command but a shell with its directory
# in a worktree beside the main checkout uses processor time, nor its children. Until then the
# other jobs run, and with none of them the runner looks again. With --now it waits only for
# what holds the cores: a mutant run started by hand, then the gates that run already. Those
# that start later stay on the other half.
#
# The queue keeps the words of a job, not their quotes: a word with a space in it, or an empty
# one, is refused. Put such a command in a script.
#
# A runner that is stopped (SIGTERM, SIGINT) stops its job, which stays in the queue.
#
# Each job holds the class `long` (scripts inside it do not take it again) and runs under
# tools/bound.sh with a limit of $EVERYGRAPH_LONGRUN_MEMORY (default 24G), and at most
# $EVERYGRAPH_LONGRUN_TIMEOUT seconds (default 43200). Each ends with one line of
# results.txt:
#
#   DATE COMMIT JOB...: ok|failed|empty EVIDENCE exit=N wall=Ns log=PATH
#
# `ok` is exit 0 with evidence that the job ran something: tests=, runs=, mutants=, steps=,
# cases= or lines= (of the output of a `time` job) above zero. `empty` is exit 0 without it:
# the job counts as not run. `failed` is any other exit (a failed test or run, a fuzz find, a
# missed mutant, mutants of which none was tested, a build error, an operation that grows too
# fast). The log of a mutant job ends with its missed mutants, each with its file and line,
# and, apart, those that timed out. A job stays in the queue
# until its line is written, so a runner that dies leaves it for the next one.
#
# `ok` for a matrix job is exit 0 with cells= above zero; `failed` includes a broken
# guarantee outside the known list of bench/matrix.toml (--check). A matrix job's cells
# run in systemd-run scopes of their own (tools/matrix.py), outside the job's MemoryMax:
# their memory is the job's --limit.
#
# The directory is $EVERYGRAPH_LONGRUN (default `longrun` in $EVERYGRAPH_SCRATCH, by
# default the `scratch` beside $EVERYGRAPH_DATA): the queue (one job per line), results.txt,
# logs/, finds/, matrix/ (the matrix rows), the worktree wt/, the target directory target/
# and tmp/.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD

usage() { sed -n '7,37p' "$root/tools/longrun.sh" | sed 's/^# \{0,1\}//' >&2; exit 2; }
dir=${EVERYGRAPH_LONGRUN:-}
if [ -z "$dir" ]; then
  dir=${EVERYGRAPH_SCRATCH:-$(dirname "${EVERYGRAPH_DATA:?set EVERYGRAPH_LONGRUN, EVERYGRAPH_SCRATCH or EVERYGRAPH_DATA}")/scratch}/longrun
fi
mkdir -p "$dir/logs" "$dir/finds" "$dir/matrix" "$dir/tmp"
queue=$dir/queue results=$dir/results.txt
touch "$queue" "$results"

# check JOB...: status 0 when the job's words are a job of the list above.
check() {
  case "${1:-} $#" in
    "sizes 1" | "growth 1" | "fuzz 2" | "fuzz 3" | "mutants 3" | "mutants 4" | "repeat 5") ;;
    tier\ * | gate\ * | matrix\ * | time\ *) [ $# -ge 2 ] ;;
    *) return 1 ;;
  esac
  case $1 in
    fuzz) [ $# = 2 ] || [[ $3 =~ ^[1-9][0-9]*$ ]] ;;
    mutants) [ "$2 $#" = "diff 3" ] || [ "$2" = crate ] ;;
    repeat) [[ $5 =~ ^[1-9][0-9]*$ ]] ;;
  esac
}

# timed JOB...: status 0 when the job measures time. A subset that this checkout does not
# know counts as one: it waits for a quiet host, where it does no harm.
timed() {
  case $1 in
    time) ;;
    matrix) python3 -I - "$root/bench/matrix.toml" "$2" <<'PY'
import sys, tomllib
kinds = {s["name"]: s.get("kind") for s in tomllib.load(open(sys.argv[1], "rb"))["subset"]}
sys.exit(kinds.get(sys.argv[2]) == "thresholds")
PY
      ;;
    *) return 1 ;;
  esac
}

# at_work: a line for each command that works in a worktree of the repository, with the
# processor time that it and its children, those that ended too, have used: its directory is
# there, and it is no shell (one may stay open for days) and not of the queue. The main checkout,
# the first of the list, is no place of work.
at_work() {
  git worktree list --porcelain | sed -n 's/^worktree //p' | tail -n +2 | grep -vxF "$wt" |
    python3 -I -c '
import os, sys
trees = [t.rstrip("\n") + "/" for t in sys.stdin]
used, name, start, children = {}, {}, {}, {}
for pid in filter(str.isdigit, os.listdir("/proc")):
    try:
        with open(f"/proc/{pid}/stat", errors="replace") as f:
            head, _, tail = f.read().rpartition(")")
    except OSError:
        continue
    f = tail.split()
    name[pid], start[pid] = head.partition("(")[2], f[19]
    used[pid] = sum(map(int, f[11:15]))  # utime, stime, cutime, cstime
    children.setdefault(f[1], []).append(pid)
def whole(pid):
    return used[pid] + sum(map(whole, children.get(pid, [])))
for pid in used:
    if name[pid] in ("bash", "sh", "dash", "zsh", "fish", "claude", "sccache") or name[pid].startswith("tmux"):
        continue
    try:
        cwd = os.readlink(f"/proc/{pid}/cwd") + "/"
    except OSError:
        continue
    if any(cwd.startswith(t) for t in trees):
        print(pid, start[pid], whole(pid))
'
}

# quiet: status 0 when no command at work uses processor time between any two of ten looks, $poll
# seconds apart. One that only waits, perhaps for ever, is not at work; between two commands of
# someone who works there is none for a while.
quiet() {
  local _ before now
  before=$(at_work)
  for _ in 2 3 4 5 6 7 8 9 10; do
    sleep "$poll" 9>&-
    now=$(at_work)
    # A new line is a command that used time, or one that started: at work once it has used some.
    [ -z "$(grep -vxF -e "$before" <<<"$now" | grep ' [1-9][0-9]*$')" ] || return 1
    before=$now
  done
}

# next: sets `line` to the line of the queue to run now, and `kind` to `time` or `work`; `line` is
# empty when each job that is left waits for a quiet host. Status 1 when the queue is empty. For
# a measurement that is due it holds the cores (time_cores) on return.
next() {
  local lines l words work="" have=0 busy=0
  line="" kind=work
  mapfile -t lines < <( (flock 5; cat "$queue") 5>>"$dir/queue.lock")
  for l in "${lines[@]}"; do
    [ -n "$l" ] || continue
    have=1
    read -ra words <<<"$l"
    [ "${words[0]}" != --now ] || words=("${words[@]:1}")
    [[ ${words[0]:-} != @* ]] || words=("${words[@]:1}")
    if ! check "${words[@]}" || ! timed "${words[@]}"; then work=${work:-$l}; continue; fi
    if [[ $l == "--now "* ]]; then
      echo "$$ nothing: $l waits for what holds the cores" >"$dir/running"
      until time_cores; do
        # The gates leave it a half only once no long run is in its way.
        # shellcheck disable=SC2154  # from tools/host_lock.sh
        if class_free long; then echo $$ >"$host_time_first"; else rm -f "$host_time_first"; fi
        sleep "$poll" 9>&-
      done
      rm -f "$host_time_first"
    else
      if [ "$busy" = 1 ] || ! quiet || ! time_cores; then busy=1; continue; fi
    fi
    line=$l kind=time
    return 0
  done
  line=$work
  [ $have = 1 ]
}

# result LINE TEXT: writes TEXT to results.txt and removes the first LINE from the queue.
result() {
  echo "$2" >>"$results"
  (
    flock 5
    # Not `-v`, which changes a backslash.
    job="$1" awk '!done && $0 == ENVIRON["job"] { done = 1; next } { print }' "$queue" >"$queue.new"
    mv "$queue.new" "$queue"
  ) 5>>"$dir/queue.lock"
}

# evidence KIND LOG: the job's evidence, as NAME=COUNT [more]; COUNT 0 when none.
evidence() {
  local log=$2
  case $1 in
    sizes) awk '/^test result:/ { p += $4; f += $6 } END { printf "tests=%d failed=%d", p + f, f }' "$log" ;;
    growth) sed -n 's/^growth: //p' "$log" | grep . || echo cases=0 ;;
    # libFuzzer's status lines start with the run count (#N); "Done N runs" ends only a
    # run that found nothing.
    fuzz) awk '/^#[0-9]+[ \t]/ { n = substr($1, 2) + 0; if (n > r) r = n }
      /^Done [0-9]+ runs/ { if ($2 > r) r = $2 } END { printf "runs=%d", r }' "$log" ;;
    tier) sed -nE 's/.* ([0-9]+) tests? run: ([0-9]+) passed.*/tests=\1 passed=\2/p' "$log" | tail -n 1 | grep . ||
      echo tests=0 ;;
    gate) sed -nE 's/^\[gate\] [a-z]+: ([0-9]+) passed, ([0-9]+) failed.*/\1 \2/p' "$log" | tail -n 1 |
      awk '{ printf "steps=%d failed=%d", $1 + $2, $2 } END { if (!NR) print "steps=0" }' ;;
    mutants) local out=$wt/target/mutants/mutants.out n k t=0 s=""
      for k in caught missed timeout unviable; do
        n=0; [ ! -f "$out/$k.txt" ] || n=$(wc -l <"$out/$k.txt")
        t=$((t + n)); s+=" $k=$n"
      done
      echo "mutants=$t$s" ;;
    time) echo "lines=$(grep -c . "$log" || true)" ;;
    repeat) echo "tests=$(grep -c '^pass$' "$log" || true) failed=$(grep -c '^fail$' "$log" || true)" ;;
    matrix) local rows k n s=""
      rows=$(sed -n 's/^matrix rows: //p' "$log" | tail -n 1)
      for k in cells:cell skipped:skipped absent:absent; do
        n=0; [ ! -f "$rows" ] || n=$(grep -c "^{\"kind\": \"${k#*:}\"" "$rows" || true)
        s+=" ${k%%:*}=$n"
      done
      echo "${s# } rows=${rows:-none}" ;;
  esac
}

# The job $@ in the worktree, its output on stdout: `tools/longrun.sh job WORKTREE JOB...`,
# inside the job's memory scope.
job() {
  cd "$1"
  local kind=$2; shift 2
  case $kind in
    sizes) cargo test --release -p everygraph-memtest --locked -- --ignored --test-threads 1 ;;
    growth)
      cargo build --release --locked -p everygraph-cli -p everygraph-bench
      "$CARGO_TARGET_DIR/release/everygraph-bench" growth --work "$TMPDIR" ;;
    fuzz) CARGO_TARGET_DIR=$CARGO_TARGET_DIR/fuzz tools/fuzz.sh run "$1" "${2:-1800}" ;;
    mutants)
      rm -rf target/mutants/mutants.out  # the evidence of an earlier run
      local status=0
      if [ "$1" = diff ]; then
        local base=$2
        if [ "$base" = last ]; then
          # The line is `DATE COMMIT mutants diff BASE: VERDICT ...`; a job on @REF has the
          # ref as its third word, a refused job `-` as its commit.
          base=$(awk '$3 == "mutants" && $4 == "diff" && $2 != "-" &&
            (/: (ok|empty) / || /: failed .* exit=[23] /) { c = $2 } END { print c }' "$results")
          [ -n "$base" ] || { echo "mutants diff last: no earlier mutants diff on dev; queue one with a BASE"; return 1; }
        fi
        local count; count=$(tools/mutants.sh diff "$base")
        echo "mutants of the diff since $base: $count"
        [ "$count" != 0 ] || return 0  # nothing to test: the job is `empty`
        tools/mutants.sh pr 0/1 || status=$?
      else
        tools/mutants.sh crate "$2" ${3:+"$3"} || status=$?
      fi
      # A run that tested nothing says nothing of the tests, whatever its exit.
      [ $status != 0 ] || [ -n "$(cat target/mutants/mutants.out/{caught,missed,timeout}.txt 2>/dev/null || true)" ] ||
        { echo "mutants $*: no mutant was tested"; status=1; }
      tools/mutants.sh report "mutants of $(git rev-parse --short HEAD)"
      return $status ;;
    time) "$@" ;;
    tier) EVERYGRAPH_TIER=$1 cargo nextest run --workspace --locked --no-fail-fast "${@:2}" ;;
    gate) tools/gate.sh "$@" ;;
    matrix)
      local rows; rows=$dir/matrix/$(date +%Y%m%dT%H%M%S)-$1.jsonl
      cargo build --release --locked -p everygraph-cli -p everygraph-bench
      echo "matrix rows: $rows"
      python3 -I tools/matrix.py run "$1" --check --out "$rows" "${@:2}" ;;
    repeat)
      local bin
      bin=$(cargo test --release --locked -p "$1" --test "$2" --no-run --message-format=json |
        jq -r --arg t "$2" 'select(.reason == "compiler-artifact" and .target.name == $t and .executable) | .executable' |
        tail -n 1)
      [ -x "$bin" ] || { echo "repeat: no test binary $2 of $1"; return 1; }
      # Each run is `pass` only when its output says that the one test passed; the job
      # fails when one run does.
      # shellcheck disable=SC2016  # the arguments expand in the inner shell
      seq "$4" | xargs -P "$(nproc)" -I{} sh -c '"$1" --exact "$2" 2>&1 | grep -q "^test result: ok. 1 passed" && echo pass || echo fail' \
        sh "$bin" "$3" | tee "$TMPDIR/repeat"
      ! grep -q '^fail$' "$TMPDIR/repeat" ;;
  esac
}

case ${1:-} in
  add)
    shift
    [ $# -gt 0 ] || usage
    words=("$@")
    [ "$1" != --now ] || words=("${words[@]:1}")
    [[ ${words[0]:-} != @* ]] || words=("${words[@]:1}")
    check "${words[@]}" || usage
    for w in "$@"; do
      [[ -n $w && $w != *[[:space:]]* ]] ||
        { echo "longrun: the queue does not keep the word \"$w\" whole: put the command in a script" >&2; exit 2; }
    done
    if [ "$1" = --now ] && ! timed "${words[@]}"; then
      echo "longrun: --now is for a measurement of time; $* measures none" >&2; exit 2
    fi
    (flock 5; echo "$*" >>"$queue") 5>>"$dir/queue.lock"
    echo "longrun: queued: $* ($(wc -l <"$queue") in the queue)" ;;
  start)
    [ $# = 1 ] || usage
    exec 9>>"$dir/runner.lock"
    flock -n 9 || { echo "longrun: a runner already runs ($(cat "$dir/running" 2>/dev/null || true))"; exit 0; }
    exec 9>&-
    # From the main checkout: the runner outlives the worktree that it is started from.
    main=$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")
    setsid nohup "$main/tools/longrun.sh" run >>"$dir/runner.log" 2>&1 </dev/null &
    echo "longrun: runner started, pid $!, log $dir/runner.log" ;;
  list)
    [ $# = 1 ] || usage
    if [ -s "$dir/running" ] && read -r pid _ <"$dir/running" && [ -e "/proc/$pid" ]; then
      echo "running: $(cut -d' ' -f2- "$dir/running")"
    else
      echo "running: nothing"
    fi
    echo "queue:"; sed 's/^/  /' "$queue"
    echo "last results:"; tail -n 10 "$results" | sed 's/^/  /' ;;
  run)
    [ $# = 1 ] || usage
    exec 9>>"$dir/runner.lock"
    flock -n 9 || { echo "longrun: a runner already runs"; exit 75; }
    # shellcheck source=tools/host_lock.sh
    . tools/host_lock.sh
    poll=${EVERYGRAPH_LONGRUN_POLL:-60}
    export EVERYGRAPH_HOST_CLASS=long CARGO_TARGET_DIR=$dir/target TMPDIR=$dir/tmp
    wt=$dir/wt
    [ -d "$wt" ] || git worktree add -q --detach "$wt" origin/dev
    trap 'rm -f "$dir/running"; [ "$(cat "$host_time_first" 2>/dev/null)" != $$ ] || rm -f "$host_time_first"' EXIT
    # stop: ends the running job, whose `timeout` passes the signal on to all that it started. Set
    # only while a job runs: bash runs a trap after the command in the foreground, and a wait
    # for the lock may take a day.
    # shellcheck disable=SC2317  # called by the trap
    stop() { kill "$running" 2>/dev/null || true; wait "$running" || true; [ "$kind" = work ] || server_cores all; exit 143; }
    while next; do
      if [ -z "$line" ]; then
        echo "$$ nothing: what is left waits until nobody works" >"$dir/running"
        sleep "$poll" 9>&-; continue
      fi
      read -ra words <<<"$line"
      [ "${words[0]}" != --now ] || words=("${words[@]:1}")
      shown=${line#--now }
      ref=origin/dev
      if [[ ${words[0]} == @* ]]; then ref=origin/${words[0]#@}; words=("${words[@]:1}"); fi
      if ! check "${words[@]}"; then result "$line" "$(date +%FT%T) - $shown: refused, not a job"; continue; fi
      git -C "$wt" fetch -q origin || echo "longrun: fetch failed; $ref as last fetched"
      if ! git -C "$wt" checkout -q -f --detach "$ref"; then
        result "$line" "$(date +%FT%T) - $shown: refused, no commit $ref"; continue
      fi
      commit=$(git -C "$wt" rev-parse --short HEAD)
      log=$dir/logs/$(date +%Y%m%dT%H%M%S)-${words[0]}.log
      echo "$$ $commit $line since $(date +%T)" >"$dir/running"
      EVERYGRAPH_LOCK_WAIT_S=${EVERYGRAPH_LOCK_WAIT_S:-86400} take_host_lock long "[longrun] ${words[0]}" "tools/longrun.sh: $line" ||
        { exec 6>&-; result "$line" "$(date +%FT%T) $commit $shown: failed no long lock exit=75 wall=0s"; continue; }
      t0=$SECONDS status=0
      mark=$dir/tmp/start; touch "$mark"
      # SIGINT back to its default: a runner started in the background ignores it, and the
      # Python package's Ctrl-C tests then fail.
      # A mutant or a test that the kernel kills for memory is one result of the job, which
      # goes on. Without the shared compile cache: its server compiles at the weight of the
      # gates, and on their half while a measurement runs.
      (
        bound=("$root/tools/bound.sh" --first)
        if [ "$kind" = time ]; then
          host_pin long; server_cores gate
        else
          bound+=(--weight idle)
          # A REF from before the profile has the time limits of its own.
          ! grep -qxF '[profile.queue]' "$wt/.config/nextest.toml" 2>/dev/null || export NEXTEST_PROFILE=queue
        fi
        EVERYGRAPH_LOCK_HELD=long exec "${bound[@]}" "${EVERYGRAPH_LONGRUN_MEMORY:-24G}" \
        env --default-signal=INT -u RUSTC_WRAPPER timeout -k 60 "${EVERYGRAPH_LONGRUN_TIMEOUT:-43200}" "$root/tools/longrun.sh" job "$wt" "${words[@]}"
      ) 6>&- 8>&- 9>&- </dev/null >"$log" 2>&1 & running=$!
      trap stop TERM INT
      wait "$running" || status=$?
      trap - TERM INT
      [ "$kind" = work ] || server_cores all
      exec 6>&-
      [ "$host_lock_taken" = 0 ] || exec 8>&-
      if [ "${words[0]}" = fuzz ]; then
        find "$wt"/crates/*/fuzz/artifacts -type f -newer "$mark" -exec cp {} "$dir/finds/" \; 2>/dev/null || true
      fi
      ev=$(evidence "${words[0]}" "$log")
      if [ $status != 0 ]; then verdict=failed
      elif [[ $ev =~ ^[a-z]+=[1-9] ]]; then verdict=ok
      else verdict=empty; fi
      result "$line" "$(date +%FT%T) $commit $shown: $verdict $ev exit=$status wall=$((SECONDS - t0))s log=$log"
      rm -f "$dir/running"
    done ;;
  job) shift; job "$@" ;;
  *) usage ;;
esac
