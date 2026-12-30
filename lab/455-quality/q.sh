# The trials of the second pull request, after the rest of the last check.
. $EVERYGRAPH_SCRATCH/lane455/env.sh
while pgrep -f lane455/rest.sh > /dev/null; do sleep 20; done
B="$W/tools/bound.sh --weight idle"
S="karate ego-facebook planted-20x100-80-8 nested-sbm-0.4 lfr-0.2 lfr-0.4 lfr-0.7 soc-epinions1 synth-bipartite-300x200"
t() { $B 14G python3 $L/trial.py $L/$1 $L/$2.jsonl --graphs $3 --threads 8 --count --limit 5400 --seeds $4 --variants "${V[@]}"; }
# Joint moves: how often a run ends below single nodes, by resolution.
for g in 1 1.834 5 20 100; do
  V=("j0-$g=--gamma $g --joint 0" "j1-$g=--gamma $g --joint 1" "j2-$g=--gamma $g --joint 2" "j3-$g=--gamma $g --joint 3")
  t bench-q1 q-joint "star-10 star-100 star-1000 path-300 grid-30 $S" 11:32
  t bench-q1 q-joint "com-youtube web-google roadnet-ca" 11:18
done
# The order of the visits, in both modes.
V=("b=--order 0" "i=--order 1" "bf=--mode fast --order 0" "if=--mode fast --order 1")
t bench-q1 q-order "$S com-youtube web-google roadnet-ca wiki-clickstream" 11:32
t bench-q1 q-order "cit-patents com-livejournal dblp-author-paper" 11:18
