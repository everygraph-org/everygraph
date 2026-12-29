#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Does on a clean Linux or macOS what the page of the release says (tools/programs.py):
# checks the archive, unpacks it and starts the program, by the page's own lines. Then a
# damaged archive must fail the same check, and the program makes a graph from a small
# table and writes two results as CSV. It needs no Python and nothing that is not on the
# system; `wheels.yml` runs it, with the programs in programs/ and the lines in trial/.
#
#   sh tools/try_program.sh PLATFORM OUT
#
# On macOS the archive first gets the mark that a browser gives it.
set -eu
platform=$1
mkdir -p "$2"
out=$(cd "$2" && pwd)
root=$PWD
lines=$root/trial/$platform
check=$(head -n 1 "$lines")

work=$(mktemp -d)
cd "$work"
cp "$root"/programs/* .
if [ "$(uname)" = Darwin ]; then
  for file in *; do
    xattr -w com.apple.quarantine "0083;$(printf %x "$(date +%s)");Safari;$(uuidgen)" "$file"
  done
fi

set -x
# shellcheck disable=SC1090  # the lines of the page; they end in the program's directory
. "$lines"
ls -l
./everygraph ingest "$root/trial/small.csv" --out "$work/small.eg"
./everygraph run pagerank "$work/small.eg" --out "$out/pagerank.csv"
./everygraph run components "$work/small.eg" --out "$out/components.csv"

cd "$work"
for file in everygraph-*.tar.gz; do printf x >> "$file"; done
if sh -c "$check"; then
  echo "FAILED: the check passes a damaged archive" >&2
  exit 1
fi
