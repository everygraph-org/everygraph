#!/usr/bin/env bash
# com-friendster with the default of now: Q, instructions, peak, levels, communities. 8 threads, 48 GiB, idle weight.
. $EVERYGRAPH_SCRATCH/lane455/env.sh
exec tools/bound.sh --weight idle 48G python3 $L/trial.py $L/bench-4 $L/l-friendster.jsonl --graphs com-friendster --threads 8 --count --seeds 31:32 --limit 21600 --variants "c3=--levels 60 --refine connected --stop first:0.1 --iterations 3"
