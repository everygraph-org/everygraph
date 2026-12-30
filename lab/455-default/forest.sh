L=$EVERYGRAPH_SCRATCH/lane455; B=$EVERYGRAPH_SCRATCH/wt-455-the-default-and-the-quality-mode/tools/bound.sh
x="--levels 60 --refine connected --stop first:0.5 --iterations 2 --prolong 1"
V=("0=" "x=$x" "x w1=$x --whole 1" "x w2=$x --whole 2" "x w3=$x --whole 3")
exec $B 8G python3 $L/trial.py $L/bench-5 $L/w-$2.jsonl --graphs $1 --threads $3 --count --seeds ${4:-21:28} --variants "${V[@]}"
