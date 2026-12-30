# What is left of the last check, one run at a time, on 8 threads and only the time that no other wants.
. $EVERYGRAPH_SCRATCH/lane455/env.sh
B="$W/tools/bound.sh --weight idle"
V=("0=" "1=--levels 60" "c3=--levels 60 --refine connected --stop first:0.1 --iterations 3" "c2p.5=--levels 60 --refine connected --stop first:0.5 --iterations 2 --prolong 1")
t() { $B $1 python3 $L/trial.py $L/bench-4 $L/$2.jsonl --graphs $3 --threads 8 --count --limit 5400 --seeds $4 --variants "${V[@]}"; }
t 24G l-large europe-osm 37:38
t 12G l-large "cit-patents com-livejournal dblp-author-paper" 38:52
