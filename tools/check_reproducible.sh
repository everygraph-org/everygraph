#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The double-build check of a release: two clean builds of a wheel, and so of the
# `everygraph` command in it, give the same bytes. The archives to download hold that same
# command (tools/programs.py). The build is that of `.github/workflows/wheels.yml`, so
# whoever checks out the commit of a release makes its bytes again with `build`: on Linux
# in the container that cibuildwheel pins (it needs Docker), on macOS and Windows with the
# linker of the same version.
#
#   tools/check_reproducible.sh build PLATFORM OUT   the wheel of PLATFORM, such as
#                                                    manylinux_x86_64, into OUT; run it in
#                                                    a checkout that is thrown away
#   tools/check_reproducible.sh compare A B          two such directories
#
# It uses no compiler wrapper: a cache hit would hide a difference. SOURCE_DATE_EPOCH, the
# time of the last commit, is the time of each file in the wheel.
set -euo pipefail
cd "$(dirname "$0")/.."

build() {
  local platform=$1 out=$2
  export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)} CIBW_TEST_SKIP='*'
  unset RUSTC_WRAPPER CARGO_BUILD_RUSTC_WRAPPER
  if [ -e target ] || [ -e "$out" ]; then
    echo "target/ or $out exists: this is no clean build" >&2
    exit 2
  fi
  uvx cibuildwheel==4.4.0 crates/everygraph-py --only "cp310-$platform" --output-dir "$out"
}

compare() {
  local a b
  a=$(ls "$1"/*.whl) b=$(ls "$2"/*.whl)
  echo "the command: $(unzip -p "$a" '*.data/scripts/*' | sha256sum | cut -d' ' -f1)"
  if cmp "$a" "$b"; then
    echo "same: $(sha256sum "$a")"
  else
    echo "FAILED: the two builds differ; the files of each that the other has not:" >&2
    diff <(unzip -v "$a") <(unzip -v "$b") >&2 || true
    return 1
  fi
}

case ${1:-} in
  build) build "${2:?platform}" "${3:?output directory}" ;;
  compare) compare "${2:?first build}" "${3:?second build}" ;;
  *) echo "usage: $0 build PLATFORM OUT | compare A B" >&2; exit 2 ;;
esac
