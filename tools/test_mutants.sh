#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Test of tools/mutants.sh with a stub `cargo`: a run builds in a directory of its own, and
# an empty one. A mutated crate left in a build directory that others use is fresh to cargo,
# because the true source is older: the next build there takes it as it is.
#
#   tools/test_mutants.sh
set -euo pipefail
src=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/test-mutants.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
fails=0
expect() {  # expect NAME WANTED ACTUAL
  if [ "$2" = "$3" ]; then echo "ok: $1"; else echo "FAIL: $1: wanted [$2], got [$3]"; fails=$((fails + 1)); fi
}

mkdir -p "$tmp/repo/tools" "$tmp/bin" "$tmp/shared"
cp "$src/tools/mutants.sh" "$src/tools/host_lock.sh" "$tmp/repo/tools/"
cat >"$tmp/bin/cargo" <<'EOF'
#!/usr/bin/env bash
echo "$CARGO_TARGET_DIR: $(ls -A "$CARGO_TARGET_DIR" 2>/dev/null | wc -l)" >>"$STUB"
mkdir -p "$CARGO_TARGET_DIR"; touch "$CARGO_TARGET_DIR/mutated"
EOF
chmod +x "$tmp/bin/cargo"
export PATH="$tmp/bin:$PATH" STUB="$tmp/builds" EVERYGRAPH_LOCK_DIR="$tmp"
own=$tmp/repo/target/mutants/build
run() { : >"$STUB"; "$tmp/repo/tools/mutants.sh" "$@" >/dev/null; cat "$STUB"; }

expect "a caller's build directory is not used" "$own: 0" "$(CARGO_TARGET_DIR=$tmp/shared run crate a)"
expect "nothing is left in it" "" "$(ls -A "$tmp/shared")"
expect "a run starts from an empty directory" "$own: 0" "$(unset CARGO_TARGET_DIR; run file a b.rs)"

[ "$fails" = 0 ] || { echo "$fails failed"; exit 1; }
