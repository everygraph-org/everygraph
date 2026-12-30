L=$EVERYGRAPH_SCRATCH/lane455; B=$EVERYGRAPH_SCRATCH/wt-455-the-default-and-the-quality-mode/tools/bound.sh
f="--stop first:0.1 --levels 60"; c="$f --refine connected"
V=("1=--levels 60" "c2pi=$c --iterations 2 --prolong 1 --but-last 1" "c3pi=$c --iterations 3 --prolong 1 --but-last 1" "g2pi=$f --iterations 2 --prolong 1 --but-last 1")
exec $B 14G python3 $L/trial.py $L/bench-4 $L/$2.jsonl --graphs $1 --threads ${3:-8} --count --seeds 11:18 --variants "${V[@]}"
