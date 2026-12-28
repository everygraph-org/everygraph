#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Strong components in ms, for a quiet machine: Tarjan's algorithm on one thread, the product
# on one thread and on 16, on plain arrays and on the encoded lists of the file, and PASGAL
# and GBBS on 16 (the version of each: build.sh).
#
#   strong.sh REFS [ROUNDS]
#
# REFS is what `build.sh generic REFS REPO` fills: it is read alone. A round runs each program once in turn, 5 calls each; the default is 7 rounds. The
# graphs are web-google, sx-stackoverflow, and roadnet-ca with a quarter of its streets in one
# direction. Their graph files are in $EVERYGRAPH_DATA, whose `export` gets their out-lists.
# The rest, with the builds, is under $EVERYGRAPH_SCRATCH/strong.
#
# The output is a table: the median time of each program with the least and the most of its
# rounds, and its median ratio to Tarjan in the same round. The time of a program is the
# median of its 5 calls (of PASGAL the mean, which is what it prints). It ends with status 1 if
# the product and Tarjan differ. Nothing is pinned: a job of tools/longrun.sh has half of the
# cores, so 16 threads are then two on each of 8 cores, for every program.
set -euo pipefail
cd "$(dirname "$0")/../.."
[ $# -ge 1 ] || { sed -n '8p' "$0" | sed 's/^# *//' >&2; exit 2; }
refs=$(realpath "$1") rounds=${2:-7} threads=16
data=${EVERYGRAPH_DATA:?} work=${EVERYGRAPH_SCRATCH:?}/strong
mkdir -p "$work"
graphs="web-google roadnet-ca sx-stackoverflow"

# source_of NAME VARIABLE: the tree of a tool, of the commit that build.sh pins.
source_of() {
  echo "$refs/src/$1-$(sed -n "s/^.*\b$2=\([0-9a-f]\{40\}\).*/\1/p" bench/references/build.sh)"
}
pasgal=$(source_of PASGAL pasgal) parlay=$(source_of parlaylib pasgal_parlay)
[ -x "$work/pasgal_scc" ] || g++ -std=c++20 -O3 -mcx16 -pthread -I"$parlay/include" \
  -I"$pasgal/src" -I"$pasgal/external" "$pasgal/src/SCC/scc.cpp" -o "$work/pasgal_scc"
gbbs=$work/gbbs scc=benchmarks/StronglyConnectedComponents/RandomGreedyBGSS16
if [ ! -x "$gbbs/$scc/StronglyConnectedComponents" ]; then
  [ -d "$gbbs" ] || cp -r "$refs/generic/gbbs" "$gbbs"
  make -s -C "$gbbs/$scc" ROOTDIR="$gbbs/" >&2
fi
CARGO_TARGET_DIR=$work/target cargo build --release --locked \
  --manifest-path bench/references/eg-driver/Cargo.toml >&2
CARGO_TARGET_DIR=$work/target cargo run --release --locked -p everygraph-bench -- \
  --data "$data" export web-google-out sx-stackoverflow-out roadnet-ca >&2

# eg GRAPH KERNEL THREADS CALLS [ARGS...]: the driver's line.
eg() {
  local dir=$1-out args=()
  [ "$1" != roadnet-ca ] || { dir=$1 args=(--one-way true); }
  "$work/target/release/eg-driver" --graph "$data/export/$dir" --kernel "$2" --threads "$3" \
    --reps "$4" "${args[@]}" "${@:5}"
}
# ms GRAPH PROGRAM: the lines of a program to `GRAPH PROGRAM MS`.
ms() { awk -v g="$1" -v p="$2" '{ printf "%s %s %.3f\n", g, p, $1 * 1000 }' >>"$work/times"; }
seconds() { sed -E 's/.*"seconds": ([^,]*),.*/\1/' <<<"$1"; }

for g in $graphs; do eg "$g" tarjan 1 1 --adjacency "$work/$g.adj" >/dev/null; done
: >"$work/times"
for _ in $(seq "$rounds"); do
  for g in $graphs; do
    line=$(eg "$g" tarjan 1 5) hash=${line##*\"hash\": }
    seconds "$line" | ms "$g" tarjan
    for run in "arrays 1" "file 1" "arrays $threads" "file $threads"; do
      read -r form t <<<"$run"
      line=$(eg "$g" strong "$t" 5 --form "$form")
      [ "${line##*\"hash\": }" = "$hash" ] || { echo "$g: $form on $t threads differs from Tarjan" >&2; exit 1; }
      seconds "$line" | ms "$g" "everygraph-$form-t$t"
    done
    PARLAY_NUM_THREADS=$threads "$work/pasgal_scc" -i "$work/$g.adj" |
      awk '/^average scc cost/ { print $4 }' | ms "$g" "pasgal-t$threads"
    PARLAY_NUM_THREADS=$threads "$gbbs/$scc/StronglyConnectedComponents" -rounds 5 "$work/$g.adj" |
      awk '/^### Running Time/ { print $4 }' | sort -g | sed -n 3p | ms "$g" "gbbs-t$threads"
  done
done

echo "$(git rev-parse --short HEAD), $(date +%F), $rounds rounds, CPUs $(taskset -cp $$ | sed 's/.*: //'), load $(cut -d' ' -f1-3 /proc/loadavg)"
awk '
  function sorted(s, v,   n, i, j, t) {
    n = split(s, v, " ")
    for (i = 2; i <= n; i++) for (j = i; j > 1 && v[j] + 0 < v[j - 1] + 0; j--) { t = v[j]; v[j] = v[j - 1]; v[j - 1] = t }
    return n
  }
  { k = $1 " " $2; if (!(k in all)) order[++m] = k; all[k] = all[k] " " $3 }
  $2 == "tarjan" { base = $3 }
  { ratio[k] = ratio[k] " " $3 / base }
  END {
    print "| Graph | Program | ms | Over Tarjan |\n|---|---|--:|--:|"
    for (i = 1; i <= m; i++) {
      split(order[i], name, " "); n = sorted(all[order[i]], v); sorted(ratio[order[i]], r)
      printf "| %s | %s | %.1f [%.1f, %.1f] | %.3f |\n", name[1], name[2], v[int((n + 1) / 2)], v[1], v[n], r[int((n + 1) / 2)]
    }
  }' "$work/times"
