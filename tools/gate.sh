#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The local gate: the Linux x86_64 checks of CI's `ci-ok`, in one list.
#
#   tools/gate.sh fast        fmt, the commands of the lint job, the Windows-target clippy,
#                             the nested crates, the host-path check: before every push
#                             (tools/hooks/pre-push)
#   tools/gate.sh changed     the tests (nextest, EVERYGRAPH_TIER=pr) of the packages that
#                             differ from origin/dev ($EVERYGRAPH_BASE) and of those that
#                             depend on them (tools/changed_crates.py), built as `merge`
#                             builds them, with the features of the whole workspace; and the
#                             oracle's seeded half (about 200 s) when what it builds differs
#                             (tools/changed_crates.py --oracle). A branch of tools/start.sh has
#                             it once: a second time needs --again, because the tests that
#                             failed run by name, and `merge` runs what has no green mark
#   tools/gate.sh merge [--again] [--miri] [--oracle] [--seeded] [--only NAME[,NAME...]]
#                             `fast` and the steps that catch a broken build or a wrong
#                             result: the tests, the doctests, the golden transcripts, the
#                             Python package and readers; and, when what they read
#                             differs, the tests of these tools, the canary (the compiler,
#                             tools/lints.toml), the viewer's checks and the readers of a
#                             graph file and of a map file on the fuzz corpora.
#                             Run it on the result of a merge, with --oracle and --seeded
#                             when the change reaches what that half builds. On a tree that
#                             `changed` passed, `nextest` leaves out the packages whose tests
#                             that run ran (tools/green_tree.sh tested). Run again on the same
#                             tree, it repeats only the steps that failed or did not end
#                             (nextest with its build);
#                             --again repeats all.
#                             When only documents differ from origin/dev ($EVERYGRAPH_BASE),
#                             `merge` and `changed` run the document checks and the tests that
#                             read a document that differs (tools/changed_crates.py
#                             --documents), and `merge` the viewer's checks and
#                             `fuzz-readers` when their conditions name one.
#   tools/gate.sh full [--miri] [--oracle] [--seeded] [--only NAME[,NAME...]]
#                             `merge` and every other Linux x86_64 check of `ci-ok` and of
#                             docs.yml (release build, i686 and wasm targets, the canary,
#                             fuzz corpora, docs checks), which hosted CI runs on every push
#                             to dev. --only runs only the steps named, or those of the
#                             jobs named, those of --miri, --oracle and --seeded included.
#   tools/gate.sh list        the steps, one `TIER JOB NAME COMMAND` per line
#
# Each step names its jobs; hosted CI (.github/workflows/ci.yml) runs the steps on clean
# runners with `full --only`, a few jobs of steps per runner. `--miri` adds the jobs
# sanitizers and miri-core, `--oracle` the oracle's corpus half (step `oracle-corpus`),
# `--seeded` its seeded half (`oracle-seeded`). GitHub alone runs macOS, Windows, Linux
# aarch64 and the no-OOM nightly sizes. Run a gate under a hard memory limit:
#
#   tools/bound.sh 16G tools/gate.sh merge
#
# A green `merge` or `full` run of every step on a work tree with no change against HEAD
# records its tree with tools/green_tree.sh (flags `merge` or `merge+full`, then `+miri`,
# `+oracle`, `+seeded`): a merge need not run the gate on that tree again. A green `changed`
# records the packages whose tests it ran. Nothing is recorded when $EVERYGRAPH_BASE is no
# commit of origin/dev, or when a variable gives the tests another compiler, other flags or
# other time limits (`other_ways`): a job of the queue, with its long limits, leaves no mark.
#
# A gate uses every core, and half of them while a measurement of time runs
# (tools/host_lock.sh). A long run (a mutant run, the nightly sizes) gets what it leaves. The
# test steps of `merge`, `full` and `changed` that use every core (nextest, the doctests)
# take the lock of the class `gate`, which every gate of this user takes, from any worktree: gates at
# once take turns. The nextest steps (`changed`, `nextest`) come after a step that builds
# their tests without the lock (`--no-run`, the same profile, features and target
# directory), so the lock holds only the run. `fast` does not take it. The
# oracle and the Python package do not take it: they use a few cores at a time, and other
# steps fill the rest. Inside a long run (EVERYGRAPH_HOST_CLASS=long) the gate takes the
# class `long` instead.
#
# The steps run in lanes: the steps of one lane one after the other, in the order of the
# list, and the lanes at once. A step's lane is its first job, except lane `tests`. It
# holds the steps that run binaries and examples of the shared target directory (nextest,
# the doctests, the fuzz comparisons), because a build with other features writes the
# same paths, and the Miri runs, which use every core. The oracle, and the readers with the
# Python package, build in a target directory of their own for the same reason, so that
# they do not wait for nextest; the viewer takes its fixtures from that of the readers.
# `fuzz-readers` is with them in `merge`. In `full` it takes its turn with the comparisons,
# whose builds it uses: the few cores of a CI runner have no room for one lane more. The
# oracle's two parts, as CI splits them, have a lane each. The fuzz replay builds in one of
# its own too: it shares no build with the other steps, and so does not wait for their cargo
# locks.
# Every cargo of the gate takes its jobs from one jobserver of $CARGO_BUILD_JOBS tokens
# (default and most: one per core it may use), so steps at once compile on no more cores
# than one step alone.
# With $EVERYGRAPH_GATE_EVERY_TEST set, as .github/actions/gate sets it, the step `nextest` of
# `merge` and `full` runs every test after one has failed.
# The messages and the log keep the order of the list: the lines of a step come once it
# and every step before it have ended.
#
# The log is $EVERYGRAPH_GATE_LOG, or a new file in $EVERYGRAPH_GATE_LOGS (default:
# everygraph-gate-logs in the common git directory), which keeps the last 20. The last
# line of the output is
#   gate: green|red MODE COMMIT [failed=A,B] [skipped=C] log=PATH
# The log has each step's output, then its time and its wait for the lock.
#
# What the steps do that their names do not say:
# - **The core is linted four times** on purpose, once for each configuration: with and
#   without `parallel`, 64-bit and 32-bit. The native i686 tests need the 32-bit C runtime
#   (`gcc-multilib`). Without it they are skipped, and the Miri run on i686 stands for them.
# - **Miri** runs only the tests that reach `unsafe` code, on the nightly of
#   `tools/nightly-toolchain`. Those of the adjacency codec run on a sample (`cfg!(miri)`),
#   with the scalar decoder and then the SSSE3 one. Those of the core skip the tests named
#   `*full_size`.
#   The runs on rayon's pool need `-Zmiri-tree-borrows -Zmiri-ignore-leaks`: rayon's
#   dependencies break the stricter defaults, our code does not.
# - **A test added to a binary that Miri runs** is timed first, alone, with the flags of its
#   step in `tools/gate.sh`, and the pull request gives the time:
#
#       NEXTEST_PROFILE=miri-local cargo "+$(cat tools/nightly-toolchain)" miri nextest run \
#           -p CRATE --test BINARY -E 'test(=NAME)'
#
#   More than a minute here asks for a smaller size under Miri, unless only that size
#   reaches its `unsafe` code. A runner takes 2 to 3 times as long, and has 65 minutes for
#   all its binaries.
# - **A red test ends the run of nextest here,** and the next run shows the others. On a hosted
#   runner, where a run is long to wait for, every test runs and the end of the log has all that failed
#   (`EVERYGRAPH_GATE_EVERY_TEST`, set in `.github/actions/gate`).
# - **A test that a tool names** must exist (`tools/check_test_names.py`): rename it in both.
set -euo pipefail
cd "$(dirname "$0")/.."

usage() { echo "usage: tools/gate.sh fast | changed [--again] | merge [--again] | full [--miri] [--oracle] [--seeded] [--only NAME[,NAME...]] | list" >&2; exit 2; }
mode=${1:-}; [ $# -gt 0 ] && shift
case $mode in fast | changed | merge | full | list) ;; *) usage ;; esac
miri=0 oracle=0 seeded=0 again=0 only=""
while [ $# -gt 0 ]; do
  case $1 in
    --miri) miri=1 ;; --oracle) oracle=1 ;; --seeded) seeded=1 ;; --again) again=1 ;;
    --only) [ $# -gt 1 ] || usage; only=$2; shift ;;
    *) usage ;;
  esac
  shift
done
[ $again = 0 ] || [ "$mode" = changed ] || [ "$mode" = merge ] || usage
# A name of --only that is no step and no job would select nothing, and the gate be green.
if [ -n "$only" ] && [ "$mode" != list ]; then
  unknown=$(tools/gate.sh list | awk -v only="$only" '
    { known[$3] = 1; n = split($2, jobs, ","); for (i = 1; i <= n; i++) known[jobs[i]] = 1 }
    END { n = split(only, names, ","); for (i = 1; i <= n; i++) if (!(names[i] in known)) print "\"" names[i] "\"" }')
  if [ -n "$unknown" ]; then
    echo "gate: --only names no step or job: ${unknown//$'\n'/, } (tools/gate.sh list)" >&2; exit 2
  fi
fi
# The record of tools/start.sh keeps the run of `changed` that its branch has had.
start=$(git rev-parse --path-format=absolute --git-common-dir)/everygraph-starts/$(git branch --show-current)
if [ "$mode" = changed ] && [ -z "$only" ] && [ $again = 0 ] && [ -f "$start" ] && had=$(grep '^changed ' "$start"); then
  echo "gate: this branch has had its run: ${had##*$'\n'}. Run by name the tests that failed or that you changed, and \`fast\`: \`merge\` runs the rest (--again: the whole run once more)" >&2
  exit 3
fi
# shellcheck source=tools/host_lock.sh
. tools/host_lock.sh
class=${EVERYGRAPH_HOST_CLASS:-gate}
[ "$mode" = list ] || [ "$class" != gate ] || gate_cores
if [ "$mode" = merge ] && [ "$class" = gate ]; then
  echo $$ >"$host_first"
  export EVERYGRAPH_GATE_FIRST=$$
fi
# The clean tree of this run, for tools/green_tree.sh; nothing when only some steps run.
tree=""
[ "$mode" = fast ] || [ "$mode" = list ] || [ -n "$only" ] || tree=$(tools/green_tree.sh tree)
other_ways=$(compgen -e | grep -E '^(NEXTEST_(PROFILE|RETRIES|FLAKY_RESULT|NO_TESTS)|PROPTEST_.+|RUSTUP_TOOLCHAIN|RUSTC|CARGO_PROFILE_.+|(CARGO_(ENCODED|BUILD|TARGET_.+)_)?RUSTFLAGS)$' | paste -sd, || true)
if [ -n "$tree" ] && [ -n "$other_ways" ]; then
  echo "[gate] neither records its tree nor reads its marks: set are $other_ways" >&2
  tree=""
fi
base=${EVERYGRAPH_BASE:-origin/dev}
# packages_of NAME...: the nextest filter of these packages.
packages_of() { local out; out=$(printf ' | package(=%s)' "$@"); echo "${out# | }"; }
# Whether only documents differ, and the filter of the tests that read them.
documents=0 readers=""
if [ -z "$only" ] && { [ "$mode" = changed ] || [ "$mode" = merge ]; }; then
  readers=$(python3 tools/changed_crates.py --documents "$base")
  [ -z "$readers" ] || { documents=1; readers=${readers#documents}; readers=${readers#$'\n'}; }
fi
# The packages whose tests the step `changed` runs (`--workspace`: every one), and its
# arguments. The whole workspace is built also for a few of them: with `-p`, cargo would build
# them with fewer features than `merge` does, and other tests would pass.
packages=() changed=(--workspace)
if [ $documents = 1 ]; then
  changed+=(-E "$readers")
elif [ "$mode" = changed ]; then
  names=$(python3 tools/changed_crates.py "$base")
  [ -z "$names" ] || mapfile -t packages <<<"$names"
  [ "${packages[*]}" = --workspace ] || [ ${#packages[@]} = 0 ] || changed+=(-E "$(packages_of "${packages[@]}")")
fi
# The packages whose tests `changed` passed on this very tree, and the arguments of the step
# `nextest` without them. At another tier than that of `changed` their tests are others.
tested=() nextest=(--workspace)
[ -z "$readers" ] || nextest+=(-E "$readers")
[ -z "${EVERYGRAPH_GATE_EVERY_TEST:-}" ] || nextest+=(--no-fail-fast)
if [ $documents = 0 ] && [ "$mode" = merge ] && [ -n "$tree" ] && [ "${EVERYGRAPH_TIER:-pr}" = pr ]; then
  mapfile -t tested < <(tools/green_tree.sh tested "$tree")
  if [ ${#tested[@]} -gt 0 ] && [[ " ${tested[*]} " != *" --workspace "* ]]; then
    echo "[gate] nextest leaves out what \`changed\` passed on this tree: ${tested[*]}" >&2
    nextest+=(--no-tests=pass -E "not ($(packages_of "${tested[@]}"))")
  fi
fi

# A condition of a step: status 0 and no output runs it. A reason on the output skips it
# and lists it as skipped; a failure with no output leaves it out as not needed.
i686_libc() {
  [ "$(gcc -m32 -print-file-name=crtn.o 2>/dev/null)" != crtn.o ] ||
    echo "no 32-bit C runtime (gcc-multilib)"
}
# Whether the run has tests: all but a change of documents that no test reads.
some_test() { [ $documents = 0 ] || [ -n "$readers" ] || echo "no test reads what differs from $base"; }
changed_crate() { [ $documents = 0 ] || { some_test; return; }; [ ${#packages[@]} -gt 0 ] || echo "no package differs from $base"; }
untested() { [ $documents = 0 ] || { some_test; return; }; [[ " ${tested[*]} " != *" --workspace "* ]] || echo "\`changed\` passed every test on this tree"; }
# In `changed`, the seeded bugs run only when what they build differs.
seeded_changed() {
  [ "$mode" = changed ] || return 0
  [[ $'\n'$(python3 tools/changed_crates.py --oracle "$base")$'\n' == *$'\nseeded\n'* ]]
}

# differs PATH...: whether the work tree differs from the merge base with dev under a PATH. Also
# true when nothing differs at all (a gate on dev itself), or when git cannot tell.
fork=$(git merge-base "$base" HEAD 2>/dev/null || true)
touched() { ! git diff --quiet "$fork" -- "$@" || [ -n "$(git ls-files --others --exclude-standard -- "$@")" ]; }
differs() { touched "$@" || ! touched .; }

# In `merge`, what has a condition below runs only when what it reads differs: the canary, the
# lints it probes or the compiler; the checks of the viewer; the readers of a graph file
# and of a map file on the fuzz corpora; the tests of the tools.
canary_changed() { [ "$mode" = full ] || differs rust-toolchain.toml tools/lints.toml; }
viewer_changed() {
  [ "$mode" = full ] || differs viewer design/system crates/everygraph-map crates/everygraph-host/src/phases crates/everygraph-host/src/serve docs/spec/egmap.md tools/egmap.py
}
corpora_changed() {
  [ "$mode" = full ] || differs crates/everygraph-map crates/everygraph-format crates/everygraph-io/examples \
    viewer/src/format viewer/src/source viewer/tests/corpus.ts viewer/tests/unit/{agrees.ts,expected.ts,expected.py} \
    tools/egmap.py tools/eg_container.py tools/check_fuzz_readers.py tools/fuzz-harness docs/spec/egmap.md
}
tools_changed() {
  [ "$mode" = full ] || differs tools docs/tools bench/references .config .github
}
viewer_display() { viewer_changed && { viewer/check.sh xvfb >/dev/null || echo "no Xvfb (viewer/check.sh)"; }; }

pass=0 failed=() skipped=()
lanes=() lane_pids=()
if [ "$mode" != list ]; then
  log=${EVERYGRAPH_GATE_LOG:-}
  if [ -z "$log" ]; then
    logs=${EVERYGRAPH_GATE_LOGS:-$(git rev-parse --path-format=absolute --git-common-dir)/everygraph-gate-logs}
    mkdir -p "$logs"
    find "$logs" -maxdepth 1 -name '*.log' -printf '%T@ %p\n' | sort -rn | tail -n +20 | cut -d' ' -f2- |
      xargs -r rm -f
    # The step files of a gate that was killed.
    find "$logs" -mindepth 1 -maxdepth 1 -type d -mmin +1440 -exec rm -rf {} +
    log=$logs/$(date +%Y%m%dT%H%M%S)-$$.log
  fi
  mkdir -p "$(dirname "$log")"; : >"$log"
  # Each step's output, message and status, as NAME.log, NAME.msg and NAME.status.
  dir=$(mktemp -d "$log.XXXXXX")
  # shellcheck disable=SC2317  # called by the trap
  stop() {
    local p; for p in "${lane_pids[@]}"; do kill -- "-$p" 2>/dev/null || true; done; rm -rf "$dir"
    [ "$(cat "$host_first" 2>/dev/null)" != $$ ] || rm -f "$host_first"
  }
  trap stop EXIT
  trap 'exit 130' INT TERM
  # The jobserver: cargo and rustc take a token for each job past their first.
  jobs=$(nproc)
  [[ ${CARGO_BUILD_JOBS:-} =~ ^[1-9][0-9]*$ ]] && [ "$CARGO_BUILD_JOBS" -lt "$jobs" ] && jobs=$CARGO_BUILD_JOBS
  export CARGO_BUILD_JOBS=$jobs
  mkfifo "$dir/jobserver"; exec 7<>"$dir/jobserver"
  head -c $((jobs - 1)) /dev/zero | tr '\0' + >&7
  export MAKEFLAGS="-j$jobs --jobserver-auth=fifo:$dir/jobserver"
fi

# run_step NAME LOCKED COMMAND...: runs the step and writes its files, NAME.status last.
run_step() {
  # SIGINT back to its default: a gate started from a background shell ignores it, and the
  # Python package's Ctrl-C tests then fail.
  local name=$1 lock=$2 t0=$SECONDS time waited="" status=0 taken=0 mark env=(env --default-signal=INT); shift 2
  # A step under the lock does not take it again (a nested flock deadlocks), and its
  # children do not inherit it: a daemon it starts (the sccache server) would keep it.
  if [ "$lock" = 1 ]; then
    if ! take_host_lock "$class" "[gate] $name" "step $name of the gate"; then
      echo "[gate] $name FAILED: no $class lock" >"$dir/$name.msg"; echo 1 >"$dir/$name.status"
      return 0
    fi
    taken=$host_lock_taken
    [ "$taken" = 0 ] || { env+=(EVERYGRAPH_LOCK_HELD="$class"); waited=", after $((SECONDS - t0)) s for the lock"; }
  fi
  t0=$SECONDS
  "${env[@]}" "$@" 6>&- 7>&- 8>&- </dev/null >"$dir/$name.out" 2>&1 || status=$?
  [ "$taken" = 0 ] || exec 8>&-
  time="$((SECONDS - t0)) s$waited"
  if [ $status = 0 ]; then
    echo "[gate] $name ok ($time)"
    # The slow tests that nextest lists at the end of a Miri run, with their times.
    grep -E '^ +SLOW \[ *[0-9]' "$dir/$name.out" | sed 's/^ */    /' || true
  else
    echo "[gate] $name FAILED ($time): $*"
    tail -n 40 "$dir/$name.out" | sed 's/^/    /'
  fi >"$dir/$name.msg"
  { echo "=== $name: $*"; cat "$dir/$name.out"; head -n 1 "$dir/$name.msg"; } >"$dir/$name.log"
  if [ -n "$steps_key" ]; then
    mark=step; [ $status = 0 ] || mark=red
    tools/green_tree.sh record "$tree" "$mark=$steps_key:$name" || true
  fi
  echo $status >"$dir/$name.status"
}

# s TIER JOB[,JOB] NAME [if:CONDITION] [locked] COMMAND...
# Phase `list` prints the step, `plan` picks the steps of the run, `run` runs those of
# lane $run_lane.
s() {
  local tier=$1 job=$2 name=$3 cond="" why lock=0 lane; shift 3
  if [[ $1 == if:* ]]; then cond=${1#if:}; shift; fi
  if [ "$1" = locked ]; then lock=1; shift; fi
  case $job in
    fuzz-release) lane=tests; [ "$name:$mode" != fuzz-readers:merge ] || lane=readers ;;
    test,build | gate,test | doctests | sanitizers | miri-core) lane=tests ;;
    oracle) lane=$name ;;
    i686-engine) lane=i686 ;;
    *) lane=${job%%,*} ;;
  esac
  case $phase in
    list) printf '%s %s %s' "$tier" "$job" "$name"; printf ' %q' "$@"; echo; return ;;
    run) [ "$lane" = "$run_lane" ] && [ -n "${chosen[$name]:-}" ] || return 0
      run_step "$name" $lock "$@"; return ;;
  esac
  if [ $documents = 1 ]; then
    case $tier,$job,$name in
      changed,* | *,docs,* | *,viewer,* | *,fuzz-readers | *,host-paths | *,nextest-build | *,nextest | oracle,* | seeded,* | miri,*) ;;
      *) return 0 ;;
    esac
    [ "$mode" = merge ] || case $name in nextest* | viewer* | fuzz-readers) return 0 ;; esac
  elif [ "$mode" = changed ] && [ "$tier" != changed ] && [ "$tier" != seeded ]; then
    return 0
  fi
  case $tier in
    fast) ;; changed) [ "$mode" = changed ] || return 0 ;;
    merge) [ $documents = 1 ] || [ "$mode" = merge ] || [ "$mode" = full ] || return 0 ;;
    full) [ "$mode" = full ] || return 0 ;;
    miri) [ $miri = 1 ] || [ -n "$only" ] || return 0 ;;
    oracle) [ $oracle = 1 ] || [ -n "$only" ] || return 0 ;;
    seeded) [ "$mode" = changed ] || [ $seeded = 1 ] || [ -n "$only" ] || return 0 ;;
  esac
  if [ -n "$only" ]; then
    local wanted=0 word; for word in "$name" ${job//,/ }; do [[ ",$only," != *",$word,"* ]] || wanted=1; done
    [ $wanted = 1 ] || return 0
  fi
  if [ -n "$cond" ]; then
    local run=1; why=$($cond) || run=0
    if [ -n "$why" ]; then
      order+=("$name"); plan+="$name skipped: $why"$'\n'; echo "[gate] $name skipped: $why" >"$dir/$name.msg"; echo skip >"$dir/$name.status"
      return 0
    fi
    [ $run = 1 ] || return 0
  fi
  order+=("$name"); plan+="$name: $*"$'\n'; chosen[$name]=1; lane_of[$name]=$lane
  [[ " ${lanes[*]} " == *" $lane "* ]] || lanes+=("$lane")
}

nightly=$(cat tools/nightly-toolchain)
tree_borrows="-Zmiri-tree-borrows -Zmiri-ignore-leaks"
# A test under Miri fails after 8 minutes here, after 20 on a CI runner and in the long-run
# queue, which are slower (.config/nextest.toml).
miri_profile="miri-local"
if [ "${CI:-}" = true ] || [ "$class" != gate ]; then miri_profile="default-miri"; fi
target=${CARGO_TARGET_DIR:-$PWD/target}
# A step builds what it reads, or takes it from a build that it asks cargo for: the step before
# it may be left out, and another tree may have built in the same directory since.
steps() {
s fast lint fmt tools/check_fmt.sh
s fast lint clippy cargo clippy --workspace --all-targets --locked -- -D warnings
# The workspace turns on every feature of this crate, so code that only one of them uses is no
# dead code there.
s fast lint clippy-community cargo clippy -p everygraph-community --all-targets --locked -- -D warnings
s fast lint clippy-core-nodefault cargo clippy -p everygraph-core --no-default-features --all-targets --locked -- -D warnings
s fast lint clippy-core-i686 cargo clippy -p everygraph-core --target i686-unknown-linux-gnu --all-targets --locked -- -D warnings
s fast lint clippy-core-i686-nodefault cargo clippy -p everygraph-core --target i686-unknown-linux-gnu --no-default-features --all-targets --locked -- -D warnings
s fast lint clippy-format-i686 cargo clippy -p everygraph-format --target i686-unknown-linux-gnu --all-targets --locked -- -D warnings
s fast lint clippy-kernels-i686 cargo clippy -p everygraph-kernels --target i686-unknown-linux-gnu --all-targets --locked -- -D warnings
s fast lint clippy-engine-i686 cargo clippy -p everygraph-engine --target i686-unknown-linux-gnu --all-targets --locked -- -D warnings
s fast lint clippy-community-i686 cargo clippy -p everygraph-community --target i686-unknown-linux-gnu --all-targets --locked -- -D warnings
s fast lint clippy-map-i686 cargo clippy -p everygraph-map --target i686-unknown-linux-gnu --all-targets --locked -- -D warnings
s fast lint portability python3 tools/check_core_portability.py
s fast lint lint-lists python3 tools/lints.py --check
s fast lint deny cargo deny --locked check
# It reads the sources of the crates and of the viewer.
s fast lint changed-crates-test python3 tools/test_changed_crates.py
s fast lint host-paths python3 tools/check_host_paths.py
s fast lint unused-pub python3 tools/unused_pub.py
s fast lint toolchain tools/check_toolchain.sh
s fast lint machete cargo machete crates tools bench/references
s fast lint doc env RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
# The lint job's check that the nested lock files are current: check_nested_crates.sh
# builds each of them with --locked.
s fast nested nested-crates tools/check_nested_crates.sh
s fast platforms clippy-windows cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu --exclude everygraph-bench --locked -- -D warnings

s merge gate merge-test if:tools_changed tools/test_merge.sh
s merge gate start-test if:tools_changed tools/test_start.sh
s merge gate gate-test if:tools_changed tools/test_gate.sh
s merge gate bound-test if:tools_changed tools/test_bound.sh
s merge gate longrun-test if:tools_changed tools/test_longrun.sh
s merge gate mutants-test if:tools_changed tools/test_mutants.sh
s merge docs docs-adrs python3 docs/tools/check_adrs.py
s merge docs docs-drift python3 docs/tools/check_drift.py
s merge docs docs-drift-tests if:tools_changed python3 docs/tools/test_check_drift.py
s merge docs status-tests if:tools_changed python3 tools/test_status.py
s merge docs record-tests if:tools_changed python3 tools/test_record.py
s merge docs tables-tests if:tools_changed python3 bench/references/test_tables.py
s merge docs docs-api-sketch python3 docs/tools/check_api_sketch.py
s merge docs docs-graph-semantics python3 docs/tools/check_graph_semantics.py
s merge docs docs-transcripts python3 docs/tools/check_transcripts.py docs/ux-contract.md
s full docs docs-schemas uv run -q --no-project --with jsonschema==4.26.0 python3 docs/tools/check_schemas.py docs/ux-contract.md docs/api-sketch.md
s full docs design-build python3 design/system/tools/build.py --check
s full docs design-measure node design/system/tools/measure.mjs
s full docs design-widths node design/system/tools/widths.mjs --check
s full docs design-colours python3 design/system/tools/lint_colours.py
s changed gate,test changed-build if:changed_crate env EVERYGRAPH_TIER=pr \
  cargo nextest run --locked --no-run "${changed[@]}"
s changed gate,test changed if:changed_crate locked env EVERYGRAPH_TIER=pr \
  cargo nextest run --locked --no-tests=fail "${changed[@]}"
s merge test,build nextest-build if:some_test cargo nextest run --workspace --locked --no-run
s merge test,build nextest if:untested locked cargo nextest run --locked "${nextest[@]}"
s merge test,build test-names locked python3 tools/check_test_names.py
s merge doctests doctest locked cargo test --workspace --doc --locked
s merge doctests test-core-nodefault cargo test -p everygraph-core --no-default-features --locked
s full wasm wasm-core cargo build -p everygraph-core --target wasm32-unknown-unknown --no-default-features --locked
s full wasm wasm-ingest cargo build -p everygraph-ingest --target wasm32-unknown-unknown --locked
s full wasm clippy-format-wasm cargo clippy -p everygraph-format --target wasm32-unknown-unknown --locked -- -D warnings
s full wasm clippy-format-simd128 env RUSTFLAGS="-C target-feature=+simd128" CARGO_TARGET_DIR=target/wasm-simd128 \
  cargo clippy -p everygraph-format --target wasm32-unknown-unknown --locked -- -D warnings
s full wasm clippy-kernels-wasm cargo clippy -p everygraph-kernels --target wasm32-unknown-unknown --locked -- -D warnings
s full wasm clippy-engine-wasm cargo clippy -p everygraph-engine --target wasm32-unknown-unknown --locked -- -D warnings
s full wasm clippy-community-wasm cargo clippy -p everygraph-community --target wasm32-unknown-unknown --locked -- -D warnings
s full wasm clippy-map-wasm cargo clippy -p everygraph-map --target wasm32-unknown-unknown --locked -- -D warnings
s full wasm clippy-query-wasm cargo clippy -p everygraph-query --target wasm32-unknown-unknown --locked -- -D warnings
s full wasm wasm-toy python3 tools/check_wasm_toy.py
s full wasm wasm-codec python3 tools/check_wasm_codec.py
corpora_target=$target/readers; [ "$mode" != full ] || corpora_target=$target
s merge readers container env CARGO_TARGET_DIR="$target/readers" python3 tools/check_container_python.py
s merge readers adjacency-python env CARGO_TARGET_DIR="$target/readers" python3 tools/check_adjacency_python.py
s merge readers columns-python env CARGO_TARGET_DIR="$target/readers" uv run -q --script tools/check_columns_python.py
s merge readers egmap-readers env CARGO_TARGET_DIR="$target/readers" uv run -q --script tools/check_egmap_readers.py
s merge fuzz-release fuzz-readers if:corpora_changed env CARGO_TARGET_DIR="$corpora_target" python3 tools/check_fuzz_readers.py
s merge readers python-package env CARGO_TARGET_DIR="$target/readers" tools/check_python_package.sh
s merge viewer viewer-chromium if:viewer_changed env CARGO_TARGET_DIR="$target/readers" viewer/check.sh
s merge viewer viewer-firefox if:viewer_display env CARGO_TARGET_DIR="$target/readers" viewer/check.sh firefox
s merge canary canary if:canary_changed python3 tools/check_portability_canary.py
s full i686 i686-core if:i686_libc cargo test -p everygraph-core --target i686-unknown-linux-gnu --locked
s full i686 i686-core-nodefault if:i686_libc cargo test -p everygraph-core --target i686-unknown-linux-gnu --no-default-features --locked
s full i686 i686-format if:i686_libc cargo test -p everygraph-format --target i686-unknown-linux-gnu --locked
s full i686 i686-community if:i686_libc cargo test -p everygraph-community --target i686-unknown-linux-gnu --locked
# A job of its own: ci.yml does not run it on every push.
s full i686-engine i686-engine if:i686_libc cargo test -p everygraph-engine --target i686-unknown-linux-gnu --locked
s full i686 i686-map if:i686_libc cargo test -p everygraph-map --target i686-unknown-linux-gnu --locked
s full release release cargo build --workspace --release --locked
s full release list-cost python3 tools/check_list_cost.py
s full release ingest-cost python3 tools/check_ingest_cost.py
s full fuzz-replay fuzz-replay env CARGO_TARGET_DIR="$target/fuzz" tools/fuzz.sh replay
s full fuzz-release fuzz-compare-format tools/fuzz.sh compare adjacency container columns hierarchy egmap
s full fuzz-release fuzz-compare-ingest tools/fuzz.sh compare text parquet ids
s full fuzz-release fuzz-compare-engine tools/fuzz.sh compare stats

s miri sanitizers miri-io-allocation cargo "+$nightly" miri test -p everygraph-io --test allocation_failure --locked
s miri sanitizers miri-io-pages-lib cargo "+$nightly" miri test -p everygraph-io --lib --locked -- pages:: heap::
s miri sanitizers miri-io-pages cargo "+$nightly" miri test -p everygraph-io --test pages --locked
s miri sanitizers miri-io-page-blocks cargo "+$nightly" miri test -p everygraph-io --test page_blocks --locked
s miri sanitizers miri-codec-scalar env NEXTEST_PROFILE=$miri_profile cargo "+$nightly" miri nextest run -p everygraph-format --locked --lib --test adjacency -E 'binary(adjacency) | test(/^adjacency::/)'
s miri sanitizers miri-codec-ssse3 env NEXTEST_PROFILE=$miri_profile RUSTFLAGS="-C target-feature=+ssse3" cargo "+$nightly" miri nextest run -p everygraph-format --locked --lib --test adjacency -E 'binary(adjacency) | test(/^adjacency::/)'
s miri sanitizers miri-ingest-heap env NEXTEST_PROFILE=$miri_profile MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-disable-isolation -Zmiri-ignore-leaks" cargo "+$nightly" miri nextest run -p everygraph-ingest --test heap_peak --locked
s miri sanitizers miri-fill env NEXTEST_PROFILE=$miri_profile MIRIFLAGS="$tree_borrows" cargo "+$nightly" miri nextest run -p everygraph-core --test node_array --locked
s miri sanitizers miri-edge-map env NEXTEST_PROFILE=$miri_profile MIRIFLAGS="$tree_borrows" cargo "+$nightly" miri nextest run -p everygraph-kernels --lib --locked -E 'test(/^edge_map::/)'
s miri sanitizers miri-memtest env NEXTEST_PROFILE=$miri_profile MIRIFLAGS="$tree_borrows" cargo "+$nightly" miri nextest run -p everygraph-memtest --test counting --test readers --locked
s miri sanitizers kernels-doc-nightly cargo "+$nightly" test -p everygraph-kernels --doc --locked
s miri sanitizers tsan python3 tools/check_tsan.py
s miri miri-core miri-core-nodefault env NEXTEST_PROFILE=$miri_profile cargo "+$nightly" miri nextest run -p everygraph-core --no-default-features --locked -E 'not test(full_size)'
s miri miri-core miri-core-nodefault-doc cargo "+$nightly" miri test -p everygraph-core --no-default-features --locked --doc
s miri miri-core miri-core-i686 env NEXTEST_PROFILE=$miri_profile cargo "+$nightly" miri nextest run -p everygraph-core --no-default-features --target i686-unknown-linux-gnu --locked -E 'not test(full_size)'
s miri miri-core miri-core-i686-doc cargo "+$nightly" miri test -p everygraph-core --no-default-features --target i686-unknown-linux-gnu --locked --doc
s miri miri-core miri-core-rayon env NEXTEST_PROFILE=$miri_profile MIRIFLAGS="$tree_borrows" cargo "+$nightly" miri nextest run -p everygraph-core --locked -E 'not test(full_size)'
s miri miri-core miri-core-rayon-doc env MIRIFLAGS="$tree_borrows" cargo "+$nightly" miri test -p everygraph-core --locked --doc

s oracle oracle oracle-corpus env CARGO_TARGET_DIR="$target/oracle" ORACLE_PART=corpus oracle/run-ci.sh
s seeded oracle oracle-seeded if:seeded_changed env CARGO_TARGET_DIR="$target/oracle" \
  ORACLE_PART=seeded oracle/run-ci.sh
}

phase=$mode
[ "$mode" != list ] || { steps; exit 0; }
order=() plan="" steps_key="" before=0 green=()
declare -A chosen=() lane_of=() lane_pid=()
phase=plan; steps
# In `merge`, a step with a green mark on this tree is left out (tools/green_tree.sh). The key
# holds what the tree does not: the steps of this run with their commands, the commit of dev it
# is compared with, the variables that a build or a test reads, and the programs.
if [ "$mode" = merge ] && [ -n "$tree" ] && git merge-base --is-ancestor "$base" origin/dev; then
  variables=$(env | grep -E '^(TMPDIR|CI|CC|CXX|[A-Z]*FLAGS|(CARGO|RUST|NEXTEST|MIRI|RAYON|ORACLE|UV|PYTHON|PLAYWRIGHT|EVERYGRAPH)[A-Za-z0-9_]*)=' |
    grep -vE '^(MAKEFLAGS|CARGO_BUILD_JOBS|EVERYGRAPH_(GATE|MERGE|LOCK|CPU)_[A-Z_]*)=' | LC_ALL=C sort || true)
  # Not PATH, which a session may change: where it finds the compilers and the interpreters.
  programs=$(type -P cargo rustc cc gcc clang python3 uv node npm || true)
  steps_key=$(printf '%s\n' "$fork" "$variables" "$programs" "$plan" | sha256sum | cut -c1-16)
  [ $again = 1 ] || mapfile -t green < <(tools/green_tree.sh steps "$tree" "$steps_key")
  for name in "${green[@]}"; do
    [ -n "${chosen[$name]:-}" ] || continue
    # The step nextest builds its tests too, but holds the lock while it does.
    [ "$name" != nextest-build ] || [[ " ${green[*]} " == *" nextest "* ]] || continue
    unset "chosen[$name]"; before=$((before + 1))
    echo "[gate] $name ok (before, on this tree)" >"$dir/$name.msg"; echo 0 >"$dir/$name.status"
  done
fi
set -m  # each lane in a process group of its own, which stop() ends
for lane in "${lanes[@]}"; do
  (phase=run run_lane=$lane; steps) & lane_pids+=($!)
  lane_pid[$lane]=$!
done
set +m
# The steps' messages and logs in the order of the list, each once its step has ended.
for name in "${order[@]}"; do
  until [ -e "$dir/$name.status" ]; do
    p=${lane_pid[${lane_of[$name]}]}
    if ! [ -e "/proc/$p" ] || [[ $(cut -d' ' -f3 "/proc/$p/stat" 2>/dev/null) == Z ]]; then
      [ -e "$dir/$name.status" ] && break
      echo "[gate] $name FAILED: its lane ended before it" >"$dir/$name.msg"; echo 1 >"$dir/$name.status"
      break
    fi
    sleep 0.2
  done
  cat "$dir/$name.msg" >&2
  [ ! -e "$dir/$name.log" ] || cat "$dir/$name.log" >>"$log"
  case $(cat "$dir/$name.status") in
    0) pass=$((pass + 1)) ;; skip) skipped+=("$name") ;; *) failed+=("$name") ;;
  esac
done
wait "${lane_pids[@]}" || true
lane_pids=()
list() { local IFS=,; echo "$*"; }
verdict=green; [ ${#failed[@]} = 0 ] || verdict=red
[ $before = 0 ] || echo "[gate] $before of the steps passed on this tree before, and did not run (--again runs every step)" >&2
echo "[gate] $mode: $pass passed, ${#failed[@]} failed, ${#skipped[@]} skipped" >&2
# A run of a few steps, of documents alone, or whose tests were not built, is not that run.
if [ "$mode" = changed ] && [ -z "$only" ] && [ $documents = 0 ] && [ -f "$start" ] &&
  [[ " ${skipped[*]} " != *" changed "* && " ${failed[*]} " != *" changed-build "* ]]; then
  echo "changed $verdict $(git rev-parse --short HEAD) $log" >>"$start"
fi
if [ $verdict = green ] && [ -n "$tree" ] && [ "$mode" = changed ]; then
  [ ${#packages[@]} = 0 ] || tools/green_tree.sh record "$tree" "tests=$(list "${packages[@]}")"
elif [ $verdict = green ] && [ -n "$tree" ] && git merge-base --is-ancestor "$base" origin/dev; then
  flags=merge; [ "$mode" = merge ] || flags+=+full; [ $miri = 0 ] || flags+=+miri; [ $oracle = 0 ] || flags+=+oracle
  [ $seeded = 0 ] || flags+=+seeded
  tools/green_tree.sh record "$tree" "$flags"
fi
echo "gate: $verdict $mode $(git rev-parse --short HEAD)${failed[0]:+ failed=$(list "${failed[@]}")}${skipped[0]:+ skipped=$(list "${skipped[@]}")} log=$log"
[ $verdict = green ]
