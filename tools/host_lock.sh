# shellcheck shell=bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The host's lock, sourced by tools/gate.sh and tools/mutants.sh. It has two classes, each
# a flock(1) on a file of its own and each on its own half of the cores:
#
#   gate   the test steps of the gates (tools/gate.sh merge, full and changed, from any
#          worktree): they take turns
#   long   the long runs (tools/mutants.sh, and what sets EVERYGRAPH_HOST_CLASS=long):
#          they take turns
#
# A gate and a long run go at once, so a mutant run never holds up a merge. host_pin puts
# the calling shell, and so all it starts, on its class's half of the cores: cargo's jobs,
# the test threads of nextest and libtest and Rayon's pools all follow the CPUs a process
# may use. The halves are whole cores (lscpu), the lower core numbers for `gate`. Under CI
# (CI=true) nothing is pinned.
#
# A script run inside a long run, which sets EVERYGRAPH_HOST_CLASS=long and
# EVERYGRAPH_LOCK_HELD=long, takes the class `long` and does not take its lock again: a
# nested flock deadlocks.
#
# The files are everygraph-gate.lock and everygraph-long.lock in $EVERYGRAPH_LOCK_DIR
# (default $XDG_RUNTIME_DIR, else the common git directory). A run waits for its class at
# most $EVERYGRAPH_LOCK_WAIT_S seconds (default 10800) and says that it waits and for how
# long. Its holder writes who it is into the file.

host_lock_dir=${EVERYGRAPH_LOCK_DIR:-${XDG_RUNTIME_DIR:-$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --path-format=absolute --git-common-dir)}}

# host_half CLASS: the CPUs of the class's half of the cores, as a taskset(1) list. Only
# the CPUs that the cgroup's cpuset allows count (all when there is none). Not those of
# the process's affinity: a gate pinned to its half may start a long run.
host_half() {
  local allowed=""
  allowed=$(cat "/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup 2>/dev/null)/cpuset.cpus.effective" 2>/dev/null) || true
  lscpu -p=CPU,CORE | awk -F, -v class="$1" -v allowed="$allowed" '
    BEGIN {
      k = split(allowed, parts, ",")
      for (i = 1; i <= k; i++) {
        if (split(parts[i], r, "-") == 1) r[2] = r[1]
        for (c = r[1] + 0; c <= r[2] + 0; c++) ok[c] = 1
      }
    }
    /^#/ { next }
    k && !(($1 + 0) in ok) { next }
    { cpu[NR] = $1; core[NR] = $2; if (!($2 in seen)) { seen[$2] = 1; cores[++n] = $2 } }
    END {
      # The cores in order, the first half (at least one) for `gate`, the rest for `long`.
      for (i = 1; i <= n; i++) for (j = i + 1; j <= n; j++)
        if (cores[j] < cores[i]) { t = cores[i]; cores[i] = cores[j]; cores[j] = t }
      half = int(n / 2); if (half < 1) half = 1
      for (i = 1; i <= n; i++) mine[cores[i]] = n == 1 || (class == "gate") == (i <= half)
      out = ""
      for (k = 1; k <= NR; k++) if ((k in core) && mine[core[k]]) out = out (out == "" ? "" : ",") cpu[k]
      print out
    }'
}

# host_pin CLASS: the calling shell and what it starts run on the class's half, and
# $CARGO_BUILD_JOBS is at most its CPUs. Nothing under CI or without taskset and lscpu.
host_pin() {
  [ "${CI:-}" != true ] && command -v taskset >/dev/null && command -v lscpu >/dev/null || return 0
  taskset -cp "$(host_half "$1")" $$ >/dev/null
  local n; n=$(nproc)
  if ! [[ ${CARGO_BUILD_JOBS:-} =~ ^[1-9][0-9]*$ ]] || [ "$CARGO_BUILD_JOBS" -gt "$n" ]; then
    export CARGO_BUILD_JOBS=$n
  fi
}

# A merge gate goes first in the class `gate`: `tools/gate.sh merge` writes its pid into
# everygraph-gate.first while it runs, and a step of another gate waits before it takes
# the lock while that process lives, at most $EVERYGRAPH_LOCK_WAIT_S seconds. The merge
# gate's own steps (EVERYGRAPH_GATE_FIRST is its pid) do not wait.
host_first=$host_lock_dir/everygraph-gate.first
# wait_for_first PREFIX: returns once no other merge gate is first.
wait_for_first() {
  local p t0=$SECONDS said=0
  while p=$(cat "$host_first" 2>/dev/null) && [ -n "$p" ] && [ "$p" != "${EVERYGRAPH_GATE_FIRST:-}" ] &&
    kill -0 "$p" 2>/dev/null && [ $((SECONDS - t0)) -lt "${EVERYGRAPH_LOCK_WAIT_S:-10800}" ]; do
    [ $said = 1 ] || { echo "$1 lets the merge gate (pid $p) go first" >&2; said=1; }
    sleep 5
  done
}

# take_host_lock CLASS PREFIX HOLDER: takes the class's lock on descriptor 8 and sets
# host_lock_taken=1; status 1 when it stays taken. When the caller already holds the class
# (EVERYGRAPH_LOCK_HELD), takes nothing and sets host_lock_taken=0. Messages start with
# PREFIX; the file then says "held by pid P, HOLDER in DIR".
take_host_lock() {
  local class=$1 t0=$SECONDS file=$host_lock_dir/everygraph-$1.lock
  host_lock_taken=0
  [ "${EVERYGRAPH_LOCK_HELD:-}" != "$class" ] || return 0
  [ "$class" != gate ] || wait_for_first "$2"
  exec 8>>"$file"
  if ! flock -n 8; then
    echo "$2 waits for the host's $class lock $file ($(cat "$file" 2>/dev/null))" >&2
    if ! flock -w "${EVERYGRAPH_LOCK_WAIT_S:-10800}" 8; then
      exec 8>&-
      echo "$2: the host's $class lock is still taken after $((SECONDS - t0)) s" >&2
      return 1
    fi
    echo "$2 waited $((SECONDS - t0)) s for the host's $class lock" >&2
  fi
  echo "held by pid $$, $3 in $PWD, since $(date +%T)" >"$file"
  # shellcheck disable=SC2034  # read by the scripts that source this file
  host_lock_taken=1
}
