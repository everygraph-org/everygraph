# last.sh OUT THREADS SEEDS LIMIT GRAPHS: the last check, on seeds that nothing has used.
L=$EVERYGRAPH_SCRATCH/lane455; B=$EVERYGRAPH_SCRATCH/wt-455-the-default-and-the-quality-mode/tools/bound.sh
V=("0=" "1=--levels 60" "c3=--levels 60 --refine connected --stop first:0.1 --iterations 3" "c2p.5=--levels 60 --refine connected --stop first:0.5 --iterations 2 --prolong 1")
exec $B $4 python3 $L/trial.py $L/bench-4 $L/$1.jsonl --graphs $5 --threads $2 --count --seeds $3 --variants "${V[@]}"
