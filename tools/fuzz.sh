#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The fuzz targets (CONTRIBUTING.md, "Fuzzing"), as CI runs them.
#
#   tools/fuzz.sh list                    the targets, as CRATE/TARGET
#   tools/fuzz.sh replay [TARGET...]      run each corpus once (seconds)
#   tools/fuzz.sh run TARGET SECONDS      fuzz TARGET, adding what it finds to its corpus
#   tools/fuzz.sh merge TARGET            keep only the new inputs of TARGET's corpus (the
#                                         files git does not track) that add coverage
#                                         over the committed ones
#   tools/fuzz.sh compare [TARGET...]     replay each corpus in a release build and in a
#                                         build with overflow checks; the digests of
#                                         every input must be equal (any toolchain)
#   tools/fuzz.sh miri TARGET             replay TARGET's corpus under Miri
#   tools/fuzz.sh canary SECONDS          fuzz `adjacency`, built with its planted bug
#                                         (`--cfg everygraph_canary`), from an empty
#                                         corpus; fails unless it finds the bug, and
#                                         prints the seconds it took
#
# TARGET is a name from `list` (adjacency, container, columns, hierarchy, egmap, text,
# parquet, ids, stats).
# The toolchain is the pinned nightly of tools/nightly-toolchain unless FUZZ_TOOLCHAIN
# says otherwise; `compare` uses the default toolchain. Every libFuzzer run refuses a
# single allocation above 64 MiB, so that a size an input declares (a zstd window) never
# turns into memory, and an input that runs for more than 10 seconds. The targets also
# bound, for each input, the work that they count and the heap that they hold beside their
# ledger, by `a x input length + b`, set for each target from its format (tools/fuzz-harness).
#
# A target is a module of `src/` in the `fuzz/` package of its crate, outside the workspace, with
# its libFuzzer binary in `fuzz_targets/` and its corpus in `fuzz/corpus/TARGET`. `run`, `merge`
# and `canary` need `cargo-fuzz`. `replay` is what each CI run does; fuzz.yml fuzzes each target an
# hour a night. tools/check_fuzz_readers.py gives the files to the Rust and the Python readers, and
# the map files to that of the viewer: they must agree.
#
# Code that writes has a sweep of faults in place of a target: `everygraph_io::faults` (feature
# `faults`) fails the k-th operation of any source or sink, and a test runs the work for every k
# (crates/everygraph-format/tests/all/faults.rs).

set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
toolchain="${FUZZ_TOOLCHAIN:-$(cat "$root/tools/nightly-toolchain")}"
targets=(everygraph-format/adjacency everygraph-format/container everygraph-format/columns everygraph-format/hierarchy everygraph-format/egmap everygraph-ingest/text everygraph-ingest/parquet everygraph-ingest/ids everygraph-engine/stats)

# The libFuzzer options of a target. A container needs its two header blocks and a
# table of contents at 8192 or beyond, so a whole file has at least 12,288 bytes.
limits() {
    local len=8192
    [ "$1" = container ] && len=65536
    [ "$1" = hierarchy ] && len=65536
    # A map's tile data starts at byte 16384, after its first 16 KiB.
    [ "$1" = egmap ] && len=65536
    # Files of production writers are tens of kilobytes.
    [ "$1" = parquet ] && len=65536
    echo "-malloc_limit_mb=64 -rss_limit_mb=2048 -timeout=10 -max_len=$len"
}

# The build options of a target whose inputs a run changes. libFuzzer watches the operands
# of each comparison, to find the bytes of the input that it could change. An input of
# `stats` only chooses a graph and a call, and its bytes meet no comparison of the engine:
# there the watching is four fifths of the time and finds nothing.
watched() {
    [ "$1" != stats ] || echo "--no-trace-compares"
}

crate_of() {
    for t in "${targets[@]}"; do
        if [ "${t#*/}" = "$1" ]; then
            echo "${t%/*}"
            return
        fi
    done
    echo "unknown fuzz target: $1 (tools/fuzz.sh list)" >&2
    exit 2
}

fuzz() {
    local target="$1"
    shift
    local dir
    dir="$root/crates/$(crate_of "$target")"
    mkdir -p "$dir/fuzz/corpus/$target"
    (cd "$dir" && cargo "+$toolchain" fuzz "$@")
}

# The replay example of TARGET's package (`cargo run` arguments before `--`), on its
# corpus; prints `file digest length work heap` per input.
replay_example() {
    local target="$1"
    shift
    local dir
    dir="$root/crates/$(crate_of "$target")/fuzz"
    (cd "$dir" && RUSTFLAGS="${RUSTFLAGS:-} --cfg fuzzing" cargo "$@" --locked --quiet --example replay -- \
        "$target" "corpus/$target")
}

case "${1:-}" in
    list)
        printf '%s\n' "${targets[@]}"
        ;;
    replay)
        shift
        names=("$@")
        if [ ${#names[@]} -eq 0 ]; then
            for t in "${targets[@]}"; do names+=("${t#*/}"); done
        fi
        for target in "${names[@]}"; do
            echo "== replay $target"
            # A replay changes no input, so it watches no comparison (`watched`).
            # shellcheck disable=SC2046  # the options are words
            fuzz "$target" run --no-trace-compares "$target" "fuzz/corpus/$target" -- -runs=0 $(limits "$target")
        done
        ;;
    run)
        [ $# -eq 3 ] || { echo "usage: tools/fuzz.sh run TARGET SECONDS" >&2; exit 2; }
        # shellcheck disable=SC2046
        fuzz "$2" run $(watched "$2") "$2" "fuzz/corpus/$2" -- -max_total_time="$3" $(limits "$2")
        ;;
    compare)
        shift
        names=("$@")
        if [ ${#names[@]} -eq 0 ]; then
            for t in "${targets[@]}"; do names+=("${t#*/}"); done
        fi
        failed=0
        mkdir -p "$root/target"
        for target in "${names[@]}"; do
            echo "== compare $target"
            replay_example "$target" run --release | cut -d' ' -f1,2 >"$root/target/fuzz-release.txt" || failed=1
            replay_example "$target" run --profile checked | cut -d' ' -f1,2 >"$root/target/fuzz-checked.txt" || failed=1
            if ! diff "$root/target/fuzz-checked.txt" "$root/target/fuzz-release.txt"; then
                echo "$target: a release build and a build with overflow checks disagree (above: checked <, release >)"
                failed=1
            fi
        done
        exit $failed
        ;;
    miri)
        [ $# -eq 2 ] || { echo "usage: tools/fuzz.sh miri TARGET" >&2; exit 2; }
        # Isolation off: the replay reads the corpus directory.
        MIRIFLAGS="${MIRIFLAGS:-} -Zmiri-disable-isolation" replay_example "$2" "+$toolchain" miri run >/dev/null
        ;;
    canary)
        [ $# -eq 2 ] || { echo "usage: tools/fuzz.sh canary SECONDS" >&2; exit 2; }
        export RUSTFLAGS="--cfg everygraph_canary"
        fuzz adjacency build adjacency
        empty="$root/target/fuzz-canary"
        rm -rf "$empty" && mkdir -p "$empty"
        start=$(date +%s)
        # shellcheck disable=SC2046
        if fuzz adjacency run adjacency "$empty" -- -max_total_time="$2" $(limits adjacency) \
            2>&1 | tee "$empty.log" | tail -n 40; then
            echo "the planted bug was not found in $2 seconds"
            exit 1
        fi
        if ! grep -q "a round trip changed the lists" "$empty.log"; then
            echo "the run failed, but not on the planted bug (above)"
            exit 1
        fi
        echo "the planted bug was found in $(($(date +%s) - start)) seconds"
        ;;
    merge)
        [ $# -eq 2 ] || { echo "usage: tools/fuzz.sh merge TARGET" >&2; exit 2; }
        corpus="$root/crates/$(crate_of "$2")/fuzz/corpus/$2"
        new="$root/target/fuzz-new/$2"
        rm -rf "$new" && mkdir -p "$new"
        git -C "$corpus" ls-files --others -z . | (cd "$corpus" && xargs -0 -r mv -t "$new")
        # libFuzzer's merge adds to the first directory the inputs of the others that
        # reach coverage it does not have; without counters, coverage is the edges
        # reached, not how often, which would keep most inputs.
        # shellcheck disable=SC2046
        fuzz "$2" run $(watched "$2") "$2" "fuzz/corpus/$2" "$new" -- -merge=1 -use_counters=0 $(limits "$2")
        echo "$2: $(git -C "$corpus" ls-files --others . | wc -l) of $(find "$new" -type f | wc -l) new inputs add coverage"
        ;;
    *)
        sed -n '4,30p' "$0" | sed 's/^# \{0,1\}//'
        exit 2
        ;;
esac
