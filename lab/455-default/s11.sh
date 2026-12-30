L=$EVERYGRAPH_SCRATCH/lane455; B=$EVERYGRAPH_SCRATCH/wt-455-the-default-and-the-quality-mode/tools/bound.sh
f="--stop first:0.1 --levels 60"; c="$f --refine connected"; r="$f --refine random"
V=("1=--levels 60" "c3=$c --iterations 3" "c10=$c --iterations 10" "g10=$f --iterations 10" "r10=$r --iterations 10" "c5p=$c --iterations 5 --prolong 1" "c10p=$c --iterations 10 --prolong 1" "cc=$c --iterations converge" "rc=$r --iterations converge" "gc=$f --iterations converge" "c10s=$c --iterations 10 --split every")
exec $B 14G python3 $L/trial.py $L/bench-3 $L/$2.jsonl --graphs $1 --threads ${3:-8} --count --seeds 11:18 --variants "${V[@]}"
