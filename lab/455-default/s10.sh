L=$EVERYGRAPH_SCRATCH/lane455; B=$EVERYGRAPH_SCRATCH/wt-455-the-default-and-the-quality-mode/tools/bound.sh
f="--stop first:0.1 --levels 60"; c="$f --refine connected"
if [ $1 = mid ]; then V=("1=--levels 60" "c2p=$c --iterations 2 --prolong 1" "c2pf=$c --iterations 2 --prolong 1 --flat 1" "c2plf=$c --iterations 2 --prolong last --flat 1" "c3=$c --iterations 3" "c3.5=--levels 60 --refine connected --iterations 3 --stop first:0.5" "c2p.5=--levels 60 --refine connected --iterations 2 --prolong 1 --stop first:0.5")
else V=("0=" "3 first.1=$f --iterations 3" "c2=$c --iterations 2" "c3=$c --iterations 3" "c2plf=$c --iterations 2 --prolong last --flat 1" "c2pl=$c --iterations 2 --prolong last" "c2p=$c --iterations 2 --prolong 1"); fi
exec $B 14G python3 $L/trial.py $L/bench-3 $L/$3.jsonl --graphs $2 --threads ${4:-8} --count --seeds 11:18 --variants "${V[@]}"
