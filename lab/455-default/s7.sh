L=$EVERYGRAPH_SCRATCH/lane455; B=$EVERYGRAPH_SCRATCH/wt-455-the-default-and-the-quality-mode/tools/bound.sh
c="--stop first:0.1 --levels 60"
V=("1=--levels 60" "c2=$c --refine connected --iterations 2" "c3=$c --refine connected --iterations 3" "cp=$c --refine connected --prolong 1" "c2pl=$c --refine connected --iterations 2 --prolong last" "2pl=$c --iterations 2 --prolong last" "3pl=$c --iterations 3 --prolong last" "c2p=$c --refine connected --iterations 2 --prolong 1")
exec $B ${3:-12G} python3 $L/trial.py $L/bench-2 $L/s7-$1.jsonl --graphs $2 --threads ${4:-8} --count --seeds ${5:-11:18} --variants "${V[@]}"
