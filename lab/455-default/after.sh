# com-friendster, the candidate only, after the large graphs: alone among my runs, on 16 threads, under 48 GiB.
. $EVERYGRAPH_SCRATCH/lane455/env.sh
while pgrep -f "trial.py $L/bench-4 $L/l-large.jsonl" > /dev/null; do sleep 5; done
exec tools/bound.sh 48G python3 $L/trial.py $L/bench-4 $L/l-friendster.jsonl --graphs com-friendster --threads 16 --count --seeds 31:32 --limit 5400 --variants "c3=--levels 60 --refine connected --stop first:0.1 --iterations 3"
