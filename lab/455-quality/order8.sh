# The order of the visits: the blocks in a drawn order against the order of the ids, in both modes, interleaved.
. $EVERYGRAPH_SCRATCH/lane455/env.sh
while [ ! -s $L/final8.done ]; do sleep 5; done
B="$W/tools/bound.sh --weight idle"
S="karate w-karate ego-facebook planted-20x100-80-8 synth-bipartite-300x200 nested-sbm-0.2 nested-sbm-0.4 nested-sbm-0.6 nested-sbm-0.7 lfr-0.2 lfr-0.4 lfr-0.6 lfr-0.7 soc-epinions1"
M="com-youtube web-google roadnet-ca wiki-clickstream"
t() { $B $1 python3 $L/trial.py $L/bench-o $L/$2.jsonl --graphs $3 --threads $4 --count --limit 5400 --seeds $5 --variants "b=--order 0" "i=--order 1" "bf=--mode fast --order 0" "if=--mode fast --order 1"; }
t 8G o-small "$S" 8 101:122
t 8G o-mid "$M" 8 101:108
t 14G o-large "cit-patents com-livejournal dblp-author-paper" 8 101:104
t 24G o-large "com-orkut europe-osm" 8 101:104
