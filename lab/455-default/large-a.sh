L=$EVERYGRAPH_SCRATCH/lane455; B=$EVERYGRAPH_SCRATCH/wt-455-the-default-and-the-quality-mode/tools/bound.sh
V=("0=" "c2p.5=--levels 60 --refine connected --stop first:0.5 --iterations 2 --prolong 1" "c2p=--levels 60 --refine connected --stop first:0.1 --iterations 2 --prolong 1" "c3=--levels 60 --refine connected --stop first:0.1 --iterations 3" "pr2 first.1=--levels 60 --refine random --stop first:0.1 --iterations 2 --prolong 1")
exec $B 14G python3 $L/trial.py $L/bench-4 $L/f-$2.jsonl --graphs $1 --threads 6 --count --seeds 11:18 --variants "${V[@]}"
