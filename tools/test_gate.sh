#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Tests of tools/gate.sh with a fake `cargo` on the PATH and lock files of their own. The
# host lock's class `gate`: two gates at once run their nextest step one after the other,
# the second says that it waits and for how long; `fast` takes no lock. The class `long`:
# a mutant run waits only for another long run, and a gate's test step and a mutant run
# go at once, each on every core. While a measurement of time has the cores, a gate stays on
# its half, and no measurement starts while a gate runs. At idle weight neither a gate nor a
# suite starts. The lanes: steps of two lanes run at once,
# and the messages, the log, the failed and the skipped lists keep the order of the list,
# also when two steps fail at once. `changed`: the tests of the changed packages and of
# their dependents, built first without the lock, and the oracle's seeded half only when a
# package it builds changed, in a scratch repository. `merge` on a tree that `changed`
# passed: without the tests of the packages that it ran, and no others. `merge` again on the
# same tree: only the steps that failed or did not end. Documents only: their
# checks and the tests that read them. The viewer's steps and
# the tests of the tools: only when the branch reaches what they read.
#
#   tools/test_gate.sh
set -euo pipefail
unset CI RUSTC_WRAPPER "${!EVERYGRAPH_@}"  # what the gate, CI or a person sets is not the test's
# This test may run inside a gate step; its gates take their own lock file and logs.
# The host lock is off under CI; these tests check it everywhere.
src=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/test-gate.XXXXXX")
pids=()
# shellcheck disable=SC2317  # called by the trap
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT
fails=0
expect() {  # expect NAME WANTED ACTUAL
  if [ "$2" = "$3" ]; then echo "ok: $1"; else echo "FAIL: $1: wanted [$2], got [$3]"; fails=$((fails + 1)); fi
}
# Waits, at most 60 s, until the file $1 holds the line pattern $2.
await() {
  local _
  for _ in $(seq 600); do grep -q "$2" "$1" 2>/dev/null && return 0; sleep 0.1; done
  echo "FAIL: no [$2] in $1 after 60 s"; cat "$1" 2>/dev/null; exit 1
}

# The fake test step: says it started and on which CPUs, waits for its release file (60 s
# at most), ends.
mkdir -p "$tmp/bin"
cat >"$tmp/bin/cargo" <<EOF
#!/bin/sh
echo "start \$FAKE" >>"$tmp/steps"
taskset -pc \$\$ | sed 's/.*: //' >"$tmp/cpus-\$FAKE"
sed -n 's/^SigIgn:[[:space:]]*//p' /proc/\$\$/status >"$tmp/sigign-\$FAKE"
for _ in \$(seq 600); do [ -e "$tmp/release-\$FAKE" ] && break; sleep 0.1; done
echo "end \$FAKE" >>"$tmp/steps"
EOF
cp "$tmp/bin/cargo" "$tmp/bin/rustfmt"
chmod +x "$tmp/bin/cargo" "$tmp/bin/rustfmt"
export PATH=$tmp/bin:$PATH EVERYGRAPH_LOCK_DIR=$tmp
: >"$tmp/steps"
gate() {  # gate ID ARGS...: tools/gate.sh ARGS... with its stderr in $tmp/err-ID
  local id=$1; shift
  FAKE=$id EVERYGRAPH_GATE_LOG=$tmp/log-$id "$src/tools/gate.sh" "$@" 2>"$tmp/err-$id" | tail -n 1 |
    sed 's/ log=.*//; s/ [0-9a-f]\{7,\}//'
}

gate a full --only nextest >"$tmp/out-a" & pids+=($!)
await "$tmp/steps" "start a"
gate b full --only nextest >"$tmp/out-b" & pids+=($!)
await "$tmp/err-b" "waits for the host's gate lock"
expect "the second gate waits while the first runs its test step" "start a" "$(cat "$tmp/steps")"
expect "the waiting gate names the holder" 1 \
  "$(grep -c "held by pid [0-9]*, step nextest of the gate in $src" "$tmp/err-b")"
touch "$tmp/release-a" "$tmp/release-b"
wait "${pids[@]}"; pids=()
expect "the test steps ran one after the other" "start a,end a,start b,end b" \
  "$(paste -sd, "$tmp/steps")"
expect "both gates are green" "gate: green full,gate: green full" \
  "$(cat "$tmp/out-a" "$tmp/out-b" | paste -sd,)"
expect "the second gate says how long it waited" 1 \
  "$(grep -c "nextest waited [0-9]* s for the host's gate lock" "$tmp/err-b")"
expect "and so does its log, with the time of the step" 1 \
  "$(grep -cE '^\[gate\] nextest ok \([0-9]+ s, after [0-9]+ s for the lock\)$' "$tmp/log-b")"
expect "the first gate did not wait" 0 "$(grep -c wait "$tmp/err-a" || true)"

# While another gate holds the class: `fast` runs without it; a test step gives up after
# $EVERYGRAPH_LOCK_WAIT_S seconds.
: >"$tmp/steps"
touch "$tmp/release-c" "$tmp/release-d"
exec 7>>"$tmp/everygraph-gate.lock"
flock -n 7
expect "fast takes no lock" "gate: green fast" \
  "$(EVERYGRAPH_LOCK_WAIT_S=0 gate c fast --only fmt)"
expect "a test step fails when the lock stays taken" "gate: red full failed=nextest" \
  "$(EVERYGRAPH_LOCK_WAIT_S=1 gate d full --only nextest || true)"
expect "and does not run" 0 "$(grep -c "start d" "$tmp/steps" || true)"
expect "the build of the tests runs without the lock, their run waits for it" \
  "gate: red full failed=nextest 1" \
  "$(EVERYGRAPH_LOCK_WAIT_S=1 gate d full --only nextest-build,nextest || true) $(grep -c "start d" "$tmp/steps")"
exec 7>&-

# The class `long`: a mutant run waits for another long run and gives up, ... It is a copy: a
# mutant run empties the build directory of its checkout, where a true one may be at work.
mkdir -p "$tmp/mutants/tools"
cp "$src/tools/mutants.sh" "$src/tools/host_lock.sh" "$src/tools/bound.sh" "$tmp/mutants/tools/"
: >"$tmp/steps"
exec 7>>"$tmp/everygraph-long.lock"
flock -n 7
EVERYGRAPH_LOCK_WAIT_S=1 "$tmp/mutants/tools/mutants.sh" crate x >/dev/null 2>"$tmp/err-m" && status=0 || status=$?
expect "tools/mutants.sh takes the class long, says that it waits, and gives up" \
  "75 1 1 0" "$status $(grep -c "^\[mutants\] crate waits for the host's long lock $tmp/everygraph-long.lock" "$tmp/err-m") \
$(grep -c "^\[mutants\] crate: the host's long lock is still taken after" "$tmp/err-m") \
$(grep -c "start" "$tmp/steps" || true)"
# ... a gate goes on while a long run holds its class ...
touch "$tmp/release-e"
expect "a gate's test step runs while a long run holds the class long" "gate: green full" \
  "$(EVERYGRAPH_LOCK_WAIT_S=1 gate e full --only nextest)"
exec 7>&-
# ... and a mutant run and a gate's test step run at once, each on every core.
: >"$tmp/steps"
(FAKE=m "$tmp/mutants/tools/mutants.sh" crate x >/dev/null 2>"$tmp/err-m") & pids+=($!)
await "$tmp/steps" "start m"
gate f full --only nextest >"$tmp/out-f" & pids+=($!)
await "$tmp/steps" "start f"
expect "the mutant run and the gate's test step both run" "start f,start m" "$(sort "$tmp/steps" | paste -sd,)"
touch "$tmp/release-m" "$tmp/release-f"
wait "${pids[@]}"; pids=()
expect "both end, the gate green" "end f,end m gate: green full" \
  "$(grep end "$tmp/steps" | sort | paste -sd,) $(cat "$tmp/out-f")"
. "$src/tools/host_lock.sh"
expect "both on every core" "$(taskset -pc $$ | sed 's/.*: //') $(taskset -pc $$ | sed 's/.*: //')" \
  "$(cat "$tmp/cpus-f") $(cat "$tmp/cpus-m")"
timing() { (time_cores && echo free || echo taken); }  # whether a measurement could start
if [ "$(lscpu -p=CORE | grep -v '^#' | sort -u | wc -l)" -gt 1 ]; then
  cpus() { taskset -c "$1" sh -c 'taskset -pc $$' | sed 's/.*: //'; }
  expect "the halves are disjoint and hold every CPU" "$(lscpu -p=CPU | grep -v '^#' | sort -n | paste -sd,)" \
    "$(printf '%s,%s' "$(host_half gate)" "$(host_half long)" | tr , '\n' | sort -n | paste -sd,)"
  half=$(cpus "$(host_half gate)")
  touch "$tmp/release-t"
  expect "no gate: a measurement of time may start" free "$(timing)"
  time_cores
  for mode in "full --only nextest" "fast --only fmt"; do
    # shellcheck disable=SC2086  # words of a command
    gate t $mode >/dev/null
    expect "while a measurement has the cores, \`$mode\` runs on the half of the gates" "$half" "$(cat "$tmp/cpus-t")"
  done
  exec 6>&-
  echo $$ >"$tmp/everygraph-time.first"
  gate t full --only nextest >/dev/null
  expect "and while one waits as first" "$half" "$(cat "$tmp/cpus-t")"
  echo 999999999 >"$tmp/everygraph-time.first"
  gate t full --only nextest >/dev/null
  expect "not for one that is gone" "$(taskset -pc $$ | sed 's/.*: //')" "$(cat "$tmp/cpus-t")"
  rm "$tmp/everygraph-time.first"
fi
: >"$tmp/steps"
gate u fast --only fmt >/dev/null & pids+=($!)
await "$tmp/steps" "start u"
expect "while a gate runs, also without the lock, no measurement starts" taken "$(timing)"
touch "$tmp/release-u"; wait "${pids[@]}"; pids=()
expect "once it has ended, one may" free "$(timing)"
for class in gate long; do
  exec 7>>"$tmp/everygraph-$class.lock"; flock -n 7
  expect "nor while the class $class is held by what knows no cores lock" taken "$(timing)"
  exec 7>&-
done

# A gate started from a shell that ignores SIGINT (a background job) runs its steps with
# SIGINT at its default: the Python package's Ctrl-C tests need it.
touch "$tmp/release-s"
(trap '' INT; gate s full --only nextest >/dev/null)
expect "a step gets SIGINT back when the gate's shell ignores it" 0 "$((0x$(cat "$tmp/sigign-s") & 2))"

# Without $EVERYGRAPH_GATE_LOG, the log is a new file of $EVERYGRAPH_GATE_LOGS, which keeps
# the last 20.
mkdir "$tmp/logs"
for i in $(seq 25); do touch -d "-$i hours" "$tmp/logs/old-$i.log"; done
out=$(FAKE=c EVERYGRAPH_GATE_LOGS=$tmp/logs "$src/tools/gate.sh" fast --only fmt 2>/dev/null | tail -n 1)
expect "the new log is in the directory" "$tmp/logs" "$(dirname "${out##* log=}")"
expect "which keeps the last 20" "20 old-19.log" \
  "$(find "$tmp/logs" -name '*.log' | wc -l) $(find "$tmp/logs" -name 'old-*.log' -printf '%f\n' | sort -t- -k2 -n | tail -n 1)"

# The lanes. clippy-windows (lane platforms) ends only once clippy (lane lint) has started,
# and clippy only once clippy-windows has ended (60 s at most each): clippy ends last but
# comes first in the list. deny comes after clippy in lane lint; the fake gcc has no
# 32-bit C runtime, so i686-core is skipped. The fake cargo fails when its step is in $FAIL.
mkdir -p "$tmp/lanes"
cat >"$tmp/lanes/cargo" <<EOF
#!/bin/sh
case "\$*" in *windows*) k=clippy-windows ;; *--manifest-path*) k=nested ;; clippy*) k=clippy ;; *) k=\$1 ;; esac
echo "start \$k" >>"$tmp/steps"
case \$k in clippy) after="end clippy-windows" ;; clippy-windows) after="start clippy" ;; *) after="" ;; esac
if [ -n "\$after" ]; then
  for _ in \$(seq 600); do grep -qx "\$after" "$tmp/steps" && break; sleep 0.1; done
fi
echo "end \$k" >>"$tmp/steps"
case " \$FAIL " in *" \$k "*) echo "\$k fails"; exit 1 ;; esac
EOF
printf '#!/bin/sh\necho crtn.o\n' >"$tmp/lanes/gcc"
chmod +x "$tmp/lanes/cargo" "$tmp/lanes/gcc"
lanes() {  # lanes ID FAIL: four steps of three lanes, the steps in FAIL failing
  : >"$tmp/steps"
  PATH=$tmp/lanes:$PATH FAIL=$2 gate "$1" full --only clippy,deny,clippy-windows,i686-core || true
}
messages() { grep -oE '^\[gate\] [a-z0-9-]+ (ok|FAILED|skipped)' "$tmp/err-$1" | cut -d' ' -f2,3 | paste -sd,; }
expect "a green run with a skipped step" "gate: green full skipped=i686-core" "$(lanes e "")"
expect "the steps of two lanes run at once" "start clippy,start clippy-windows" \
  "$(grep -v deny "$tmp/steps" | head -n 2 | sort | paste -sd,)"
expect "the messages keep the order of the list" "clippy ok,deny ok,clippy-windows ok,i686-core skipped" \
  "$(messages e)"
expect "the log keeps the order of the list" "clippy,deny,clippy-windows" \
  "$(grep -oE '^=== [a-z0-9-]+' "$tmp/log-e" | cut -c5- | paste -sd,)"
expect "a failed step is named" "gate: red full failed=clippy-windows skipped=i686-core" \
  "$(lanes f clippy-windows)"
expect "with its output" 1 "$(grep -c '^    clippy-windows fails$' "$tmp/err-f")"
expect "two steps that fail at once are both named, in the order of the list" \
  "gate: red full failed=clippy,clippy-windows skipped=i686-core" "$(lanes g "clippy clippy-windows")"
expect "a lane goes on after its failed step" "clippy FAILED,deny ok,clippy-windows FAILED,i686-core skipped" \
  "$(messages g)"
expect "the count" 1 "$(grep -c '^\[gate\] full: 1 passed, 2 failed, 1 skipped$' "$tmp/err-g")"
: >"$tmp/steps"
PATH=$tmp/lanes:$PATH gate h merge --only deny,nextest,release >/dev/null
expect "merge runs the steps of fast and merge, not those of full" "deny ok,nextest ok" "$(messages h)"
PATH=$tmp/lanes:$PATH gate i full --only miri-io-allocation >/dev/null
expect "--only runs a step of --miri without the flag" "miri-io-allocation ok" "$(messages i)"
PATH=$tmp/lanes:$PATH gate j full --only nested,deny >/dev/null
expect "--only takes a job's name for its steps" "deny ok,nested-crates ok" "$(messages j)"
PATH=$tmp/lanes:$PATH gate j full --only build >/dev/null || true
expect "also when a step has two" "nextest-build ok,nextest ok,test-names FAILED" "$(messages j)"
: >"$tmp/steps"
for names in no-such-step deny,no-such-step; do
  rc=0; PATH=$tmp/lanes:$PATH gate k merge --only "$names" >"$tmp/out-k" || rc=$?
  expect "--only $names is refused before anything runs" \
    '2 gate: --only names no step or job: "no-such-step" (tools/gate.sh list), 0 steps' \
    "$rc $(cat "$tmp/err-k" "$tmp/out-k"), $(grep -c . "$tmp/steps" || true) steps"
done

# `changed`, in a scratch repository: package b depends on a, d names a file of a
# (#[path]), c depends on nothing. The fake cargo gives that metadata and records the
# arguments of nextest.
repo=$tmp/repo
mkdir -p "$repo/tools" "$repo/crates/a" "$repo/crates/b" "$repo/crates/c" "$repo/crates/d" "$repo/crates/e" \
  "$repo/crates/everygraph-oracle" "$repo/docs" \
  "$repo/design" "$repo/oracle" "$repo/viewer" "$tmp/changed"
# shellcheck disable=SC2016  # expands in the fake script
printf '#!/bin/sh\necho "$ORACLE_PART" >>"%s/seeded"\n' "$tmp" >"$repo/oracle/run-ci.sh"
chmod +x "$repo/oracle/run-ci.sh"
cp "$src/tools/gate.sh" "$src/tools/host_lock.sh" "$src/tools/changed_crates.py" "$src/tools/green_tree.sh" "$src/tools/nightly-toolchain" \
  "$repo/tools/"
for c in a b c d e everygraph-oracle; do echo "$c" >"$repo/crates/$c/lib.rs"; done
echo '#[path = "../a/lib.rs"]' >"$repo/crates/d/heap.rs"
echo base >"$repo/docs/x.md"; echo base >"$repo/design/x.md"
# shellcheck disable=SC2016  # expands in the fake script
printf '#!/bin/sh\n[ "$1" = xvfb ] || echo "check $*" >>"%s/viewer"\n[ "$1" != xvfb ] || [ -e "%s/display" ]\n' \
  "$tmp" "$tmp" >"$repo/viewer/check.sh"
chmod +x "$repo/viewer/check.sh"
package() { printf '{"name": "%s", "manifest_path": "%s/crates/%s/Cargo.toml", "dependencies": [%s]}' "$1" "$repo" "$1" "$2"; }
cat >"$tmp/changed/cargo" <<EOF
#!/bin/sh
case \$1 in
  metadata) echo '{"packages": [$(package a ""), $(package b '{"name": "a"}, {"name": "serde"}'), $(package c ""), $(package d ""), $(package e ""), $(package everygraph-oracle '{"name": "e", "kind": "dev"}')]}' ;;
  nextest) shift 2; echo "\${EVERYGRAPH_TIER:-none} \$*" >>"$tmp/nextest"; [ ! -e "$tmp/tests-fail" ] ;;
esac
EOF
chmod +x "$tmp/changed/cargo"
(
  cd "$repo"
  git init -q -b dev
  git add -A
  git -c user.name=test -c user.email=test@example.org commit -q -m base
  git update-ref refs/remotes/origin/dev HEAD
)
changed() {  # changed ID [--again]: tools/gate.sh changed in the scratch repository; prints its verdict
  : >"$tmp/nextest"; : >"$tmp/seeded"
  (cd "$repo" && PATH=$tmp/changed:$PATH EVERYGRAPH_GATE_LOG=$tmp/log-$1 tools/gate.sh changed "${@:2}" 2>"$tmp/err-$1") |
    tail -n 1 | sed 's/ log=.*//; s/ [0-9a-f]\{7,\}//'
}
echo new >>"$repo/design/x.md"; echo new >"$repo/viewer/x.ts"
expect "no package changed: the steps are skipped" "gate: green changed skipped=changed-build,changed, " \
  "$(changed k), $(cat "$tmp/nextest")"
echo new >>"$repo/crates/a/lib.rs"
abd="package(=a) | package(=b) | package(=d)"
expect "a changed package and its dependents, by Cargo.toml and by #[path], at tier pr, built, then run" \
  "gate: green changed, pr --locked --no-run --workspace -E $abd|pr --locked --no-tests=fail --workspace -E $abd" \
  "$(changed l), $(paste -sd'|' "$tmp/nextest")"
git -C "$repo" checkout -q crates/a/lib.rs
echo new >"$repo/crates/c/new.rs"
expect "a new file counts" "pr --locked --no-tests=fail --workspace -E package(=c)" "$(changed m >/dev/null; tail -n 1 "$tmp/nextest")"
echo new >>"$repo/docs/x.md"
expect "a document that no test reads adds no package" "pr --locked --no-tests=fail --workspace -E package(=c)" \
  "$(changed n1 >/dev/null; tail -n 1 "$tmp/nextest")"
echo new >"$repo/deny.toml"
expect "a file outside every package: the workspace" "pr --locked --no-tests=fail --workspace" \
  "$(changed n >/dev/null; tail -n 1 "$tmp/nextest")"
expect "nothing the seeded half builds changed: no seeded bugs" "" "$(cat "$tmp/seeded")"
echo new >"$repo/crates/e/new.rs"
expect "a package the seeded half builds changed: the seeded half too" "gate: green changed seeded" \
  "$(changed o) $(cat "$tmp/seeded")"

# A branch of tools/start.sh has one whole run of `changed`, green or red; --again asks for one more.
starts=$repo/.git/everygraph-starts
mkdir -p "$starts"; echo "issue 1" >"$starts/dev"
changed p0 --only docs-adrs >/dev/null
expect "a run of one step is not the run of a started branch" 0 "$(grep -c '^changed ' "$starts/dev")"
expect "a started branch has its run" "gate: green changed" "$(changed p1)"
expect "and it is in its record" 1 "$(grep -c '^changed green [0-9a-f]* /' "$starts/dev")"
expect "a second one stops before any test, and says what to run" " 1" \
  "$(changed p2)$(cat "$tmp/nextest") $(grep -c 'has had its run: changed green .* by name .*--again' "$tmp/err-p2")"
expect "--again runs it" "gate: green changed 2" "$(changed p3 --again) $(grep -c '^changed ' "$starts/dev")"
expect "some steps by name are not refused" "gate: green changed 2" "$(changed p4 --only docs-adrs) $(grep -c '^changed ' "$starts/dev")"
rm -r "$starts"

# `merge` leaves out the tests of the packages that `changed` ran and passed on this tree.
# Its other steps fail here; what the step `nextest` got is what counts.
commit_all() { git -C "$repo" add -A; git -C "$repo" -c user.name=test -c user.email=test@example.org commit -q -m "$1"; }
merged() {  # merged ID [NAME=VALUE...]: the arguments of nextest in a whole `merge`
  local id=$1; shift; : >"$tmp/nextest"
  (cd "$repo" && env "$@" PATH="$tmp/changed:$PATH" EVERYGRAPH_GATE_LOG="$tmp/log-$id" tools/gate.sh merge >/dev/null 2>"$tmp/err-$id") || true
  paste -sd'|' "$tmp/nextest"
}
marks=$repo/.git/everygraph-green-trees
all="none --workspace --locked --no-run|none --locked --workspace"
rest="none --workspace --locked --no-run|none --locked --workspace --no-tests=pass -E not (package(=c))"
git -C "$repo" switch -q -c lane; git -C "$repo" clean -fdq; git -C "$repo" checkout -q .
echo new >"$repo/crates/c/new.rs"
changed s1 >/dev/null
expect "a green \`changed\` on a tree with a new file leaves no mark" no "$([ -s "$marks" ] && echo yes || echo no)"
commit_all c
touch "$tmp/tests-fail"
expect "a red one neither" "gate: red changed failed=changed-build,changed no" "$(changed s2) $([ -s "$marks" ] && echo yes || echo no)"
rm "$tmp/tests-fail"
for v in NEXTEST_PROFILE=queue NEXTEST_RETRIES=2 NEXTEST_NO_TESTS=pass RUSTUP_TOOLCHAIN=nightly RUSTFLAGS=-Cdebug-assertions=off CARGO_PROFILE_DEV_OPT_LEVEL=3; do
  expect "nor one with ${v%%=*} set: its tests ran in another way" "gate: green changed no" \
    "$(export "${v?}"; changed s2 | tail -n 1) $([ -s "$marks" ] && echo yes || echo no)"
done
expect "no mark: every test" "$all" "$(merged s3)"
changed s4 >/dev/null
expect "the mark names the packages that ran" "$(git -C "$repo" rev-parse 'HEAD^{tree}') tests=c" "$(grep -vE ' (step|red)=' "$marks")"
expect "it is no green merge" 1 "$(cd "$repo" && tools/green_tree.sh has "$(git rev-parse 'HEAD^{tree}')" merge; echo $?)"
expect "on its tree, \`merge\` builds every test and leaves out those that ran" "$rest" "$(merged s5)"
expect "and says so" 1 "$(grep -c 'nextest leaves out what .* passed on this tree: c$' "$tmp/err-s5")"
expect "and leaves out no other step" "$(grep -oE '^\[gate\] [a-z0-9-]+ (ok|FAILED)' "$tmp/err-s3")" \
  "$(grep -oE '^\[gate\] [a-z0-9-]+ (ok|FAILED)' "$tmp/err-s5")"
expect "a red test hides no other where that is asked for" "${rest/--no-tests/--no-fail-fast --no-tests}" \
  "$(merged s6 EVERYGRAPH_GATE_EVERY_TEST=1)"
expect "with other time limits: all run" "$all" "$(merged s6 NEXTEST_PROFILE=queue)"
expect "at another tier the tests are others: all run" "${all//none/nightly}" "$(merged s6 EVERYGRAPH_TIER=nightly)"
echo more >>"$repo/crates/c/new.rs"
expect "with a change that is not in the tree: all run" "$all" "$(merged s7)"
commit_all more
expect "on another tree: all run" "$all" "$(merged s8)"
echo new >>"$repo/deny.toml"; commit_all lock
changed s9 >/dev/null
expect "when \`changed\` ran the workspace: built, not run again" "none --workspace --locked --no-run" "$(merged s10)"
expect "and listed as skipped" 1 "$(grep -c '^\[gate\] nextest skipped: .changed. passed every test on this tree$' "$tmp/err-s10")"

# Only documents differ: the document checks and the tests that read a document that differs.
# The tests of the tools run in `merge` when what they read differs, or nothing does.
tool_tests=$(sed -nE 's/^s merge [a-z]+ ([a-z-]+) if:tools_changed .*/\1/p' "$src/tools/gate.sh")
tools_of() { grep -cE "^\[gate\] ($(paste -sd'|' <<<"$tool_tests")) (ok|FAILED)" "$tmp/err-$1" || true; }
expect "a change of a crate alone runs no test of the tools" 0 "$(tools_of s3)"
steps_of() {  # but the tests of the tools
  grep -oE '^\[gate\] [a-z0-9-]+ (ok|FAILED|skipped)' "$tmp/err-$1" | cut -d' ' -f2 | grep -vxF "$tool_tests" | paste -sd,
}
doc_steps=$("$src/tools/gate.sh" list | awk '$1 == "merge" && $2 == "docs" { print $3 }' | grep -vxF "$tool_tests" | paste -sd,)
readers="(package(=everygraph-cli) & binary(=all) & test(/^commands::/)) | (package(=everygraph-host) & binary(=all) & test(/^render::/))"
mkdir "$repo/docs/tools"
git -C "$repo" switch -q -c words dev; echo new >>"$repo/docs/x.md"; echo rule >"$repo/RULES.md"; commit_all words
expect "a document that no test reads: no test in \`merge\`" "" "$(merged w1)"
expect "but its checks, and the host paths" "host-paths,$doc_steps,nextest-build,nextest" "$(steps_of w1)"
expect "and no test of the tools" 0 "$(tools_of w1)"
expect "and in \`changed\` too" " host-paths,$doc_steps,changed-build,changed" "$(changed w2 >/dev/null; cat "$tmp/nextest") $(steps_of w2)"
# shellcheck disable=SC2016  # Markdown, not a command
printf 'Text.\n```json\n{"$schema": 1}\n```\n' >"$repo/docs/ux-contract.md"; commit_all contract
expect "a contract with a new schema: every test" "$all" "$(merged w3)"
git -C "$repo" update-ref refs/remotes/origin/dev HEAD
echo More. >>"$repo/docs/ux-contract.md"; commit_all text
expect "a contract with the same schemas: the tests that read its text" \
  "none --workspace --locked --no-run|none --locked --workspace -E $readers" "$(merged w4)"
expect "in \`changed\` too" "pr --locked --no-run --workspace -E $readers|pr --locked --no-tests=fail --workspace -E $readers" \
  "$(changed w5 >/dev/null; paste -sd'|' "$tmp/nextest")"
every=$(wc -l <<<"$tool_tests")
for f in crates/c/lib.rs tools/x.sh docs/tools/x.py bench/references/x.py .github/x.yml viewer/x.ts README.md .config/nextest.toml oracle/x.md; do
  git -C "$repo" switch -q -C one words; mkdir -p "$(dirname "$repo/$f")"; echo new >>"$repo/$f"; commit_all one
  expect "with $f, every step runs" "$all $(steps_of s3)" "$(merged w6) $(steps_of w6 | sed s/,viewer-chromium,viewer-firefox//)"
  case $f in tools/* | docs/tools/* | bench/references/* | .config/* | .github/*) wanted=$every ;; *) wanted=0 ;; esac
  expect "with $f, $wanted tests of the tools" "$wanted" "$(tools_of w6)"
done
# The readers on the fuzz corpora: when the change reaches one of them, the corpora or the check.
for f in crates/everygraph-map/src/x.rs crates/everygraph-format/{src/x.rs,fuzz/corpus/egmap/x} crates/everygraph-io/examples/x.rs \
  viewer/src/{format,source}/x.ts viewer/tests/corpus.ts viewer/tests/unit/{agrees.ts,expected.ts,expected.py} \
  tools/{egmap,eg_container,check_fuzz_readers}.py tools/fuzz-harness/src/x.rs docs/spec/egmap.md crates/everygraph-engine/src/x.rs; do
  git -C "$repo" switch -q -C one words; mkdir -p "$(dirname "$repo/$f")"; echo new >>"$repo/$f"; commit_all one
  case $f in crates/everygraph-engine/*) wanted=0 ;; *) wanted=1 ;; esac
  expect "with $f, $wanted run of the readers on the fuzz corpora" "$wanted" \
    "$(merged w6 >/dev/null; steps_of w6 | tr , '\n' | grep -cx fuzz-readers || true)"
done
git -C "$repo" update-ref refs/remotes/origin/dev HEAD
expect "nothing differs from dev: every step runs, the viewer's, the canary and the tests of the tools too" \
  "$all $(steps_of s3 | sed s/,egmap-readers,/,egmap-readers,fuzz-readers,/),viewer-chromium,viewer-firefox,canary $every" "$(merged w7) $(steps_of w7) $(tools_of w7)"
echo new >"$repo/tools/new.sh"
expect "a new file that is in no commit counts" "$every" "$(merged w7 >/dev/null; tools_of w7)"
rm "$repo/tools/new.sh"
git -C "$repo" switch -q -C one words
# A green run of the document checks says nothing of a base that dev does not have.
mkdir -p "$repo/docs/tools"
for t in $("$src/tools/gate.sh" list | awk '$1 == "merge" && $2 == "docs"' | grep -oE '[a-z/]+/[a-z_]+\.py') tools/check_host_paths.py; do
  mkdir -p "$(dirname "$repo/$t")"; : >"$repo/$t"
done
commit_all checks; checks=$(git -C "$repo" rev-parse HEAD)
echo new >>"$repo/docs/x.md"; commit_all words
green() { (cd "$repo" && tools/green_tree.sh has "$(git rev-parse 'HEAD^{tree}')" merge && echo green || echo no); }
merged w8 EVERYGRAPH_BASE="$checks" >/dev/null
expect "green against a base that is not in dev: the tree is not recorded" "0 no" \
  "$(grep -c FAILED "$tmp/err-w8") $(green)"
git -C "$repo" update-ref refs/remotes/origin/dev "$checks"
merged w9 >/dev/null
expect "green against dev: it is" "0 green" "$(grep -c FAILED "$tmp/err-w9") $(green)"
git -C "$repo" switch -q -C dev "$(git -C "$repo" rev-list --max-parents=0 dev)"
git -C "$repo" update-ref refs/remotes/origin/dev HEAD
echo new >>"$repo/docs/x.md"

# The viewer's steps, in the same repository: in `merge` only when the branch reaches what
# they read, the one in Firefox only with a display.
viewer() {  # viewer ID: tools/gate.sh merge --only viewer there; its verdict, then the runs
  : >"$tmp/viewer"
  (cd "$repo" && PATH=$tmp/changed:$PATH EVERYGRAPH_GATE_LOG=$tmp/log-$1 tools/gate.sh merge --only viewer 2>"$tmp/err-$1") |
    tail -n 1 | sed 's/ log=.*//; s/ [0-9a-f]\{7,\}//'
  paste -sd, "$tmp/viewer"
}
commit() { git -C "$repo" -c user.name=test -c user.email=test@example.org commit -q -m "$1" -- "$2"; }
commit docs docs/x.md
expect "a change that the viewer does not read: none of its steps" "gate: green merge " "$(viewer p | paste -sd' ')"
echo new >"$repo/viewer/x.ts"; git -C "$repo" add viewer/x.ts; commit viewer viewer/x.ts
expect "a change of the viewer: its checks, and Firefox skipped without a display" \
  "gate: green merge skipped=viewer-firefox check " "$(viewer q | paste -sd' ')"
touch "$tmp/display"
expect "and in Firefox with one" "gate: green merge check ,check firefox" "$(viewer r | paste -sd' ')"

# `merge` run again on the same tree repeats what failed or did not end, and nothing else. In a
# repository where each step is a stub, which writes `start COMMAND` and `end COMMAND`; the one
# whose command holds the text of $tmp/fails fails, and that of $tmp/hangs waits.
again=$tmp/again
mkdir -p "$again/tools" "$again/crates/c" "$tmp/stub"
(cd "$repo/tools" && cp gate.sh host_lock.sh changed_crates.py green_tree.sh nightly-toolchain "$again/tools/")
cat >"$tmp/stub/ran" <<EOF
#!/bin/sh
echo "start \$*" >>"$tmp/ran"
case "\$*" in *"\$(cat "$tmp/hangs" 2>/dev/null || echo none)"*) sleep 600 ;; esac
case "\$*" in *"\$(cat "$tmp/fails" 2>/dev/null || echo none)"*) exit 1 ;; esac
echo "end \$*" >>"$tmp/ran"
EOF
cat >"$tmp/stub/cargo" <<EOF
#!/bin/sh
case \$1 in build | nextest) mkdir -p "\${CARGO_TARGET_DIR:-target}"; cat crates/c/lib.rs >"\${CARGO_TARGET_DIR:-target}/built" ;; esac
[ "\$1" != metadata ] || { echo '{"packages": [{"name": "c", "manifest_path": "$again/crates/c/Cargo.toml", "dependencies": []}]}'; exit; }
exec ran cargo "\$@"
EOF
printf '#!/bin/sh\nexec ran uv "$@"\n' >"$tmp/stub/uv"
for t in $("$src/tools/gate.sh" list | awk '$1 == "fast" || $1 == "merge" || $1 == "oracle"' | grep -oE '[a-z/]+/[a-z_-]+\.(py|sh)' | sort -u); do
  [ ! -e "$again/$t" ] || continue
  mkdir -p "$(dirname "$again/$t")"
  # shellcheck disable=SC2016  # expands in the stub
  case $t in
    *.py) printf 'import os, sys\nos.execvp("ran", ["ran", *sys.argv])\n' >"$again/$t" ;;
    *) printf '#!/bin/sh\nexec ran "$0" "$@"\n' >"$again/$t"; chmod +x "$again/$t" ;;
  esac
done
chmod +x "$tmp"/stub/*
in_again() { git -C "$again" -c user.name=test -c user.email=test@example.org "$@"; }
echo target/ >"$again/.gitignore"
in_again init -q -b dev; in_again add -A; in_again commit -q -m base; in_again update-ref refs/remotes/origin/dev HEAD
echo new >"$again/crates/c/lib.rs"; echo new >"$again/tools/x"; in_again add -A; in_again commit -q -m change
again_gate() { (cd "$again" && PATH=$tmp/stub:$PATH EVERYGRAPH_GATE_LOG=$tmp/log-again exec tools/gate.sh merge "$@" 2>"$tmp/err-again"); }
repeat() {  # repeat [NAME=VALUE...] [--OPTION...]: the verdict of `merge`, and how many steps ran
  : >"$tmp/ran"
  local v; v=$( (while [[ ${1:-} == *=* ]]; do export "${1?}"; shift; done; again_gate "$@") | tail -n 1 | sed 's/ log=.*//; s/ [0-9a-f]\{7,\}//')
  echo "$v $(grep -c ^start "$tmp/ran" || true)"
}
steps=$(PATH=$tmp/stub:$PATH "$src/tools/gate.sh" list | awk '($1 == "fast" || $1 == "merge") && $2 != "viewer" && $2 != "canary" && $3 != "fuzz-readers"' | wc -l)
echo check_container >"$tmp/fails"
expect "a red gate runs every step" "gate: red merge failed=container $steps" "$(repeat)"
in_again commit -q --amend -m "the same merge, made again"
expect "again on the same tree, in another commit: only the step that failed" "gate: red merge failed=container 1" "$(repeat)"
expect "it is that one" "start tools/check_container_python.py" "$(cat "$tmp/ran")"
expect "and it says how many it left out" 1 "$(grep -c "^\[gate\] $((steps - 1)) of the steps passed on this tree before" "$tmp/err-again")"
key=$(sed -n 's/.* red=\(.*\):container$/\1/p' "$again/.git/everygraph-green-trees" | tail -n 1)
left=$(grep -oE '^\[gate\] [a-z0-9-]+ ok \(before' "$tmp/err-again" | cut -d' ' -f2 | sort)
expect "each step left out has a green mark of its own" "$left" \
  "$(sed -n "s/^$(in_again rev-parse 'HEAD^{tree}') step=$key://p" "$again/.git/everygraph-green-trees" | sort -u)"
for other in EVERYGRAPH_TIER=nightly RUST_TEST_THREADS=1 NEXTEST_PROFILE=queue PROPTEST_CASES=1 CARGO_TARGET_DIR="$tmp/other"; do
  expect "with ${other%%=*} set, every step" "gate: red merge failed=container $steps" "$(repeat "$other")"
done
mkdir "$tmp/other-cc"; printf '#!/bin/sh\n' >"$tmp/other-cc/cc"; chmod +x "$tmp/other-cc/cc"
expect "with another compiler, every step" "gate: red merge failed=container $steps" "$(repeat PATH="$tmp/other-cc:$PATH")"
expect "with another list of steps, every step" "gate: red merge failed=container $((steps + 1))" "$(repeat --oracle)"
echo more >"$again/crates/c/new.rs"
expect "with a file that is in no commit, every step" "gate: red merge failed=container $steps" "$(repeat)"
expect "and again, since that leaves no mark" "gate: red merge failed=container $steps" "$(repeat)"
in_again add -A; in_again commit -q -m more; first=$(in_again rev-parse HEAD)
expect "on another tree, every step" "gate: red merge failed=container $steps" "$(repeat)"
beside=$(in_again commit-tree -p origin/dev -m beside "origin/dev^{tree}")
expect "against a base that is not in dev, every step" "gate: red merge failed=container $steps" "$(repeat EVERYGRAPH_BASE="$beside")"
expect "and again, since that leaves no mark either" "gate: red merge failed=container $steps" "$(repeat EVERYGRAPH_BASE="$beside")"
rm "$tmp/fails"
expect "the step repaired from outside: it alone runs, and the gate is green" "gate: green merge 1" "$(repeat)"
expect "and the tree is recorded green" 0 "$(cd "$again" && tools/green_tree.sh has "$(git rev-parse 'HEAD^{tree}')" merge; echo $?)"
expect "nothing is left to run" "gate: green merge 0" "$(repeat)"
echo check_container >"$tmp/fails"
expect "--again runs every step" "gate: red merge failed=container $steps" "$(repeat --again)"
rm "$tmp/fails"
expect "and a step that failed there has no green mark any more" "gate: green merge 1" "$(repeat)"
in_again update-ref refs/remotes/origin/dev "$(in_again commit-tree -p origin/dev -m dev "origin/dev^{tree}")"
in_again reset -q --hard "$(in_again commit-tree -p origin/dev -m again "$first^{tree}")"
expect "on another commit of dev, every step" "gate: green merge $steps" "$(repeat)"
# A gate that is stopped: clippy hangs, and what comes after it in its lane never starts.
echo last >"$again/crates/c/new.rs"; in_again commit -q -am last
echo "cargo clippy --workspace --all-targets --locked" >"$tmp/hangs"; : >"$tmp/ran"
lint=$("$src/tools/gate.sh" list | awk '$1 == "fast" && $2 == "lint"' | wc -l)
again_gate >/dev/null & stopped=$!; pids+=("$stopped")
tree=$(in_again rev-parse 'HEAD^{tree}')
for _ in $(seq 600); do
  [ "$(grep -c "^$tree step=" "$again/.git/everygraph-green-trees" || true)" != $((steps - lint + 1)) ] || break; sleep 0.1
done
kill "$stopped"; wait "$stopped" || true; pids=()
rm "$tmp/hangs"
expect "after a gate that was stopped, the steps that did not end" "gate: green merge $((lint - 1))" "$(repeat)"
expect "the one that hung is one of them" 1 "$(grep -c '^end cargo clippy --workspace --all-targets --locked' "$tmp/ran")"

# Tree A with nextest and the viewer red, then B, which builds in the same directories, then A: the
# green steps are left out, and the two read what A builds.
cat >"$again/viewer/check.sh" <<EOF
#!/bin/sh
[ "\$1" != xvfb ] || exit 1
cargo build --package c
echo "viewer reads \$(cat "\$CARGO_TARGET_DIR/built")" >>"$tmp/ran"
[ ! -e "$tmp/fails" ]
EOF
cat >"$tmp/stub/cargo-nextest" <<EOF
#!/bin/sh
ran cargo "\$@"
case "\$*" in *--no-run*) exit ;; esac
echo "nextest reads \$(cat target/built)" >>"$tmp/ran"
[ ! -e "$tmp/fails" ]
EOF
chmod +x "$tmp/stub/cargo-nextest"
# shellcheck disable=SC2016  # expands in the stub
sed -i 's/^exec ran/[ "$1" != nextest ] || exec cargo-nextest "$@"\n&/' "$tmp/stub/cargo"
echo A >"$again/crates/c/lib.rs"; in_again add -A; in_again commit -q -m A; a=$(in_again rev-parse HEAD)
echo nothing >"$tmp/fails"
expect "tree A" "gate: red merge failed=nextest,viewer-chromium skipped=viewer-firefox" "$(repeat | sed 's/ [0-9]*$//')"
echo B >"$again/crates/c/lib.rs"; in_again commit -q -am B; rm "$tmp/fails"
expect "tree B" "gate: green merge skipped=viewer-firefox" "$(repeat | sed 's/ [0-9]*$//')"
in_again checkout -q "$a"
expect "both directories hold what B built" "B B" "$(cat "$again/target/built" "$again/target/readers/built" | paste -sd' ')"
expect "tree A again: the tests with their build, and the viewer" "gate: green merge skipped=viewer-firefox 3" "$(repeat)"
expect "they read what A builds" "nextest reads A,viewer reads A" "$(grep ' reads ' "$tmp/ran" | sort | paste -sd,)"

# shellcheck disable=SC2016  # the line itself
expect "each test of a tool drops the variables of who runs it" "" \
  "$(cd "$src" && grep -LF 'unset CI RUSTC_WRAPPER "${!EVERYGRAPH_@}"' tools/test_*.sh)"

# A merge gate goes first: a step of another gate waits while the merge gate lives.
first_dir=$(mktemp -d "$tmp/first.XXXXXX")
sleep 600 & merge_pid=$!; pids+=("$merge_pid")
echo "$merge_pid" >"$first_dir/everygraph-gate.first"
take() {  # take FIRST: takes the lock as a step of the gate FIRST does, and says so
  EVERYGRAPH_LOCK_DIR=$first_dir EVERYGRAPH_GATE_FIRST=$1 EVERYGRAPH_LOCK_HELD="" \
    bash -c '. tools/host_lock.sh; take_host_lock gate "[t]" "a step" && echo taken' 2>&1
}
take "" >"$tmp/other-step" & other=$!; pids+=("$other")
await "$tmp/other-step" "lets the merge gate (pid $merge_pid) go first"
expect "the merge gate's own steps do not wait" "taken" "$(take "$merge_pid")"
expect "a step of another gate waits for a live merge gate" 0 "$(grep -c taken "$tmp/other-step" || true)"
kill "$merge_pid"; wait "$other"; pids=()
expect "and takes the lock after it" "taken" "$(tail -n 1 "$tmp/other-step")"

# A suite run by hand is built at once, and runs in its turn with the gates.
mkdir "$tmp/suite"
cat >"$tmp/suite/cargo" <<EOF
#!/usr/bin/env bash
flock -n "$first_dir/everygraph-gate.lock" true && free=free || free=taken
echo "\$free \${EVERYGRAPH_LOCK_HELD:-none} \$*" >>"$tmp/suite/ran"
case "\$*" in
  *--no-run*) ;;
  *hang*) trap 'sleep 1; echo ended >>"$tmp/suite/ran"; exit 143' TERM; echo \$\$ >"$tmp/suite/pid"; while :; do sleep 0.2; done ;;
  *) exit 3 ;;
esac
EOF
chmod +x "$tmp/suite/cargo"
suite() { env -u EVERYGRAPH_HOST_CLASS -u EVERYGRAPH_LOCK_HELD -u EVERYGRAPH_GATE_FIRST PATH="$tmp/suite:$PATH" \
  EVERYGRAPH_LOCK_DIR="$first_dir" "$@" tools/suite.sh -p a --no-fail-fast -- b 2>/dev/null || echo "status $?"; }
wait "$merge_pid" 2>/dev/null || true
expect "a suite takes the lock of the gates for its run, not for its build, and gives its status" \
  "status 3 free none nextest run --no-run -p a -- b|taken gate nextest run -p a --no-fail-fast -- b" "$(suite) $(paste -sd'|' "$tmp/suite/ran")"
rm "$tmp/suite/ran"
exec 5>>"$first_dir/everygraph-gate.lock"; flock 5
expect "it does not run while a gate has the lock" "status 75 taken none nextest run --no-run -p a -- b" \
  "$(suite EVERYGRAPH_LOCK_WAIT_S=1) $(paste -sd'|' "$tmp/suite/ran")"
exec 5>&-
rm "$tmp/suite/ran"
expect "at idle weight nothing is built and nothing runs" "status 2 nothing" \
  "$(suite EVERYGRAPH_CPU_WEIGHT=idle) $(cat "$tmp/suite/ran" 2>/dev/null || echo nothing)"
expect "nor does a gate, which says why" "status 2 1" "$(status=0
  EVERYGRAPH_CPU_WEIGHT=idle EVERYGRAPH_LOCK_DIR="$first_dir" tools/gate.sh fast >/dev/null 2>"$tmp/idle" || status=$?
  echo "status $status $(grep -c 'does not run at idle weight' "$tmp/idle")")"
rm -f "$tmp/suite/ran"
(exec env -u EVERYGRAPH_HOST_CLASS -u EVERYGRAPH_LOCK_HELD -u EVERYGRAPH_GATE_FIRST PATH="$tmp/suite:$PATH" \
  EVERYGRAPH_LOCK_DIR="$first_dir" tools/suite.sh -p hang >/dev/null 2>&1) & stopped=$!
await "$tmp/suite/pid" .
kill "$stopped"; flock -w 60 "$first_dir/everygraph-gate.lock" echo free >>"$tmp/suite/ran"; wait "$stopped" || true
expect "a suite that is stopped ends its tests, and then gives the lock back" "ended|free" \
  "$(sed 1,2d "$tmp/suite/ran" | paste -sd'|')"

if [ $fails = 0 ]; then echo "test_gate: all passed"; else echo "test_gate: $fails failed"; exit 1; fi
