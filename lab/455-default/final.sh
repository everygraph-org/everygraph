# The finalists on seeds that no choice has seen (21 to 27).
L=$EVERYGRAPH_SCRATCH/lane455; B=$EVERYGRAPH_SCRATCH/wt-455-the-default-and-the-quality-mode/tools/bound.sh
f="--stop first:0.1 --levels 60"; c="$f --refine connected"; r="$f --refine random"
V=("0=" "3 L10=--iterations 3" "3=--levels 60 --iterations 3" "3 first.1=$f --iterations 3" "p2 first.1=$f --iterations 2 --prolong 1" "r3 first.1=$r --iterations 3" "pr2 first.1=$r --iterations 2 --prolong 1" "c3=$c --iterations 3" "c2p=$c --iterations 2 --prolong 1" "c2p.5=--levels 60 --refine connected --stop first:0.5 --iterations 2 --prolong 1")
exec $B ${4:-14G} python3 $L/trial.py $L/bench-4 $L/f-$2.jsonl --graphs $1 --threads $3 --count --seeds 21:28 --variants "${V[@]}"
