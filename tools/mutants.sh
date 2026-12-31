#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Mutation testing with cargo-mutants (CONTRIBUTING.md, "Mutation testing"), on this host: it
# changes the code one small step at a time, and a mutant that no test fails on is a gap of the
# tests. The options shared by every run are in .cargo/mutants.toml. The version is 27.1.0:
# `cargo install cargo-mutants --version 27.1.0 --locked`.
#
#   tools/mutants.sh diff BASE             write the diff since BASE, of the crates in `scope`,
#                                          to target/mutants/pr.diff; print its mutant count
#   tools/mutants.sh pr SHARD              test the mutants of that diff (SHARD is k/n)
#   tools/mutants.sh crate PACKAGE [SHARD] test every mutant of PACKAGE
#   tools/mutants.sh file PACKAGE FILE...  test the mutants of FILE (a glob relative to the
#                                          repository) with PACKAGE's tests: a check that a
#                                          rewritten test still kills its file's mutants
#   tools/mutants.sh report [TITLE]        Markdown summary of the last run, for a PR
#
# Each run tests only the mutated crate's own tests, on a copy of the checkout, and builds
# in target/mutants/build, whatever CARGO_TARGET_DIR says. Exit status of `pr` and `crate`:
# that of cargo-mutants (2: missed mutants, 3: timeouts).
#
# A run gives way to every other work of the host: it has the CPU weight `idle`, under a hard
# memory limit of $EVERYGRAPH_MUTANTS_MEMORY (default 12G; in the long-run queue the job's).
# A busy host makes it slow, and more mutants time out; the caught and the missed stay so, but
# for a test that measures time. No test is killed for its time (the nextest profile `mutants`),
# and the limit of a mutant is long (.cargo/mutants.toml). The first build and tests, without a
# mutant, have $EVERYGRAPH_MUTANTS_FIRST_S seconds (default 14400).
# A mutant that times out is neither caught nor missed, and is listed apart: an endless loop, or a
# host that left the run too little time. Test it again on a quiet host.
#
# When: the mutants of changed lines, by the long-run queue (`mutants diff last`), when no other job
# waits; all those of a crate once before each version, a crate at a time. No pull request waits.
#
# Where: the crates in which an error is silent (`scope` below). The kernels, the communities and
# the queries have no run of a whole crate: their faults are mostly changed algorithms and
# overflows, which no mutant stands for, and the oracle checks them.
#
# The fast tests of a crate run first, and the first that fails ends the run of its mutant: the slow
# ones, named in the profile `mutants` of .config/nextest.toml, run only for a mutant that the fast
# ones miss. A new test of 10 s or more joins that list. A mutant that only a doc test or a test of
# another crate would catch is listed as missed.
#
# Capacity arithmetic is mutated (`skip_calls_defaults = false`), since a wrong capacity breaks the
# promise on memory. What kills those mutants is a test in the same crate that compares the ledger
# with a counting allocator: `tests/heap.rs` of the core, format, kernels, community and map, and
# ingest's `tests/heap_peak/`.

set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
work="$root/target/mutants"
out="$work/mutants.out"

# The code whose mutants a diff has: the crates where an error is silent. In the core only the
# memory accounting: the rest of the core is checked by Miri,
# ThreadSanitizer and i686 runs.
scope=(
    crates/everygraph-core/src/memory.rs
    crates/everygraph-core/src/memory/
    crates/everygraph-io/src/
    crates/everygraph-format/src/
    crates/everygraph-ingest/src/
    crates/everygraph-engine/src/
    crates/everygraph-map/src/egmap/
    crates/everygraph-map/src/builder/given.rs
    crates/everygraph-map/src/builder/layers.rs
)

# A run holds the host lock's class `long` (tools/host_lock.sh): mutant runs take turns,
# and a gate goes on beside them.
mutants() {
    mkdir -p "$work"
    if command -v flock >/dev/null; then
        # shellcheck source=tools/host_lock.sh
        . "$root/tools/host_lock.sh"
        take_host_lock long "[mutants] $mode" "tools/mutants.sh $mode" || exit 75
    fi
    # Each mutant's tests get a share of the cores: else N mutants at once each run tests
    # on every core.
    if [ -z "${RUST_TEST_THREADS:-}" ]; then
        local jobs=1 prev=""
        for a in "$@"; do
            case "$prev" in -j|--jobs) jobs=$a ;; esac
            case "$a" in -j[0-9]*) jobs=${a#-j} ;; --jobs=*) jobs=${a#--jobs=} ;; esac
            prev=$a
        done
        local share=$(( $(nproc) / jobs )); [ "$share" -ge 1 ] || share=1
        export RUST_TEST_THREADS=$share NEXTEST_TEST_THREADS=$share
    fi
    # A run leaves its last mutant's build behind. In a shared build directory cargo takes
    # it as fresh, because the true source is older, and later tests run on the mutant.
    rm -rf "$work/build"
    # The build of a mutant is of no use to anyone else: it does without the shared cache.
    local run=(env -u RUSTC_WRAPPER)
    [ "${EVERYGRAPH_LOCK_HELD:-}" = long ] ||
        run=("$root/tools/bound.sh" --weight idle "${EVERYGRAPH_MUTANTS_MEMORY:-12G}" "${run[@]}")
    local pid first=${EVERYGRAPH_MUTANTS_FIRST_S:-14400}
    touch "$work/started"
    (
        cd "$root"
        pid=$BASHPID  # that of cargo-mutants after the `exec`
        first_run "$pid" "$first" >/dev/null &
        CARGO_TARGET_DIR="$work/build" NEXTEST_PROFILE=mutants exec "${run[@]}" cargo mutants --output "$work" "$@"
    ) 8>&-
}

# first_run PID SECONDS: stops the run PID when its build and tests without a mutant have not
# ended after SECONDS. cargo-mutants has no limit for them, and writes outcomes.json at their
# end.
first_run() {
    local pid=$1 end=$((SECONDS + $2)) step=10
    [ "$2" -ge 60 ] || step=1
    while kill -0 "$pid" 2>/dev/null && ! [ "$out/outcomes.json" -nt "$work/started" ]; do
        if [ "$SECONDS" -ge "$end" ]; then
            echo "[mutants] the code without a mutant has not passed its tests after $2 s: stopped" >&2
            kill "$pid"; return
        fi
        sleep "$step"
    done
}

count() {
    python3 -c 'import json, sys; print(len(json.load(open(sys.argv[1]))))' "$1"
}

mode=${1:-}
case "$mode" in
    diff)
        [ $# -eq 2 ] || { echo "usage: tools/mutants.sh diff BASE" >&2; exit 2; }
        mkdir -p "$work"
        (cd "$root" && git diff "$2" HEAD -- "${scope[@]}") > "$work/pr.diff"
        if [ -s "$work/pr.diff" ]; then
            (cd "$root" && cargo mutants --list --workspace --in-diff "$work/pr.diff") | wc -l
        else
            echo 0
        fi
        ;;
    pr)
        [ $# -eq 2 ] || { echo "usage: tools/mutants.sh pr k/n" >&2; exit 2; }
        mutants --workspace --in-diff "$work/pr.diff" --shard "$2"
        ;;
    crate)
        [ $# -eq 2 ] || [ $# -eq 3 ] || { echo "usage: tools/mutants.sh crate PACKAGE [k/n]" >&2; exit 2; }
        mutants --package "$2" ${3:+--shard "$3"}
        ;;
    file)
        [ $# -ge 3 ] || { echo "usage: tools/mutants.sh file PACKAGE FILE..." >&2; exit 2; }
        package=$2; shift 2
        files=(); for f in "$@"; do files+=(--file "$f"); done
        mutants --package "$package" "${files[@]}"
        ;;
    report)
        title="${2:-cargo-mutants}"
        [ -f "$out/mutants.json" ] || { echo "### $title"$'\n\n'"No run: cargo-mutants did not start."; exit 0; }
        n() { if [ -f "$out/$1.txt" ]; then wc -l < "$out/$1.txt" | tr -d ' '; else echo 0; fi; }
        total="$(count "$out/mutants.json")"
        tested=$(( $(n caught) + $(n missed) + $(n timeout) + $(n unviable) ))
        echo "### $title"
        echo
        echo "$tested of $total mutants tested: $(n caught) caught, $(n missed) missed, $(n timeout) timed out, $(n unviable) unviable."
        [ "$tested" -lt "$total" ] && echo "The run stopped before the end (time box); the rest were not tested."
        if [ "$(n missed)" -gt 0 ]; then
            echo
            echo "Missed: no test failed with this change. Each is a test gap to close or explain (advisory)."
            echo
            echo '```'
            cat "$out/missed.txt"
            echo '```'
        fi
        if [ "$(n timeout)" -gt 0 ]; then
            echo
            echo "Timed out: neither caught nor missed. The mutant makes a loop endless, or a busy host left it too little time: test it again on a quiet one (\`tools/mutants.sh file\`)."
            echo
            echo '```'
            cat "$out/timeout.txt"
            echo '```'
        fi
        ;;
    *)
        sed -n '4,16p' "$0" | sed 's/^# \{0,1\}//' >&2
        exit 2
        ;;
esac
