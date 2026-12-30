# The final code of the second pull request: the same bits as #1208 on ordinary graphs, then the three qualities.
. $EVERYGRAPH_SCRATCH/lane455/env.sh
B="$W/tools/bound.sh --weight idle"
S="karate w-karate ego-facebook planted-20x100-80-8 synth-bipartite-300x200 nested-sbm-0.2 nested-sbm-0.4 nested-sbm-0.6 nested-sbm-0.7 lfr-0.2 lfr-0.4 lfr-0.6 lfr-0.7 soc-epinions1"
M="com-youtube web-google roadnet-ca wiki-clickstream"
t() { $B $1 python3 $L/trial.py $L/bench-8 $L/$2.jsonl --graphs $3 --threads $4 --count --limit 5400 --seeds $5 --variants "low=--quality low" "normal=" "high=--quality high"; }
t 8G e-small "$S" 1 101:122
t 8G e-mid "$M" 8 101:122
t 14G e-large "cit-patents com-livejournal dblp-author-paper" 8 101:106
t 24G e-large "com-orkut europe-osm" 8 101:106
