set -e
cd $W
S="karate w-karate ego-facebook planted-20x100-80-8 synth-bipartite-300x200 nested-sbm-0.2 nested-sbm-0.4 nested-sbm-0.6 nested-sbm-0.7 lfr-0.2 lfr-0.4 lfr-0.6 lfr-0.7 soc-epinions1"
M="com-youtube web-google roadnet-ca wiki-clickstream"
T="tools/bound.sh --weight idle"
pids=
for v in 6 7; do
 $T 4G python3 $L/trial.py $L/bench-$v $L/n-small-$v.jsonl --graphs $S --variants "$v=" --seeds 101:122 --threads 1 --count & pids="$pids $!"
done; wait $pids; pids=
$T 8G python3 $L/trial.py $L/bench-7 $L/n-karate.jsonl --graphs karate --variants "7=" --seeds 1000:2000 --threads 1 & pids="$!"
for v in 6 7; do
 $T 8G python3 $L/trial.py $L/bench-$v $L/n-mid-$v.jsonl --graphs $M --variants "$v=" --seeds 101:122 --threads 3 --count & pids="$pids $!"
done; wait $pids
$T 24G python3 $L/trial.py $L/bench-7 $L/n-osm.jsonl --graphs europe-osm --variants "7=" "fast=--mode fast" --seeds 101:104 --threads 8
echo all
