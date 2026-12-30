L=$EVERYGRAPH_SCRATCH/lane455; B=$EVERYGRAPH_SCRATCH/wt-455-the-default-and-the-quality-mode/tools/bound.sh
c="--stop first:0.1 --levels 60"
V=("0=" "1=--levels 60" "3=--iterations 3 --levels 60" "3 first.1=$c --iterations 3" "p first.1=$c --prolong 1" "2 first.1=$c --iterations 2" "c2=$c --refine connected --iterations 2" "c3=$c --refine connected --iterations 3" "c2pl=$c --refine connected --iterations 2 --prolong last" "c2p=$c --refine connected --iterations 2 --prolong 1")
exec $B 14G python3 $L/trial.py $L/bench-2 $L/s8-$1.jsonl --graphs $2 --threads 8 --count --seeds 11:18 --variants "${V[@]}"
