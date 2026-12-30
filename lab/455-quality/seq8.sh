# In one row, at most 8 threads: the order on the small and the middle graphs, the three qualities and the order on the large ones, the references.
. $EVERYGRAPH_SCRATCH/lane455/env.sh
B="$W/tools/bound.sh --weight idle"
S="karate w-karate ego-facebook planted-20x100-80-8 synth-bipartite-300x200 nested-sbm-0.2 nested-sbm-0.4 nested-sbm-0.6 nested-sbm-0.7 lfr-0.2 lfr-0.4 lfr-0.6 lfr-0.7 soc-epinions1"
M="com-youtube web-google roadnet-ca wiki-clickstream"
o() { $B $1 python3 $L/trial.py $L/bench-o $L/$2.jsonl --graphs $3 --threads $4 --count --limit 5400 --seeds $5 --variants "b=--order 0" "i=--order 1" "bf=--mode fast --order 0" "if=--mode fast --order 1"; }
q() { $B $1 python3 $L/trial.py $L/bench-8 $L/e-large.jsonl --graphs $2 --threads 8 --count --limit 5400 --seeds $3 --variants "low=--quality low" "normal=" "high=--quality high"; }


while ! grep -q "^end" $L/io10.log; do sleep 5; done
o 14G o-large "com-livejournal" 8 101:106
q 14G "com-livejournal dblp-author-paper" 101:106
q 24G "com-orkut europe-osm" 101:106
o 24G o-large "com-orkut com-livejournal" 8 101:106
cd $W/oracle
for t in gve-leiden networkit-plm; do
  $B 24G .venv/bin/python $L/refs5.py com-orkut $EVERYGRAPH_DATA/export/orkut $t 7 8 $L/refs-more.jsonl
  $B 24G .venv/bin/python $L/refs5.py europe-osm $EVERYGRAPH_DATA/export/europe-osm $t 7 8 $L/refs-more.jsonl
done
cd $W
echo end
