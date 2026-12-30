. $EVERYGRAPH_SCRATCH/lane455/env.sh
F=$EVERYGRAPH_SCRATCH/lane1134/friendster2/budgets/stores/friendster
$W/tools/bound.sh --weight idle 8G python3 $L/io8.py $L/io10.jsonl com-friendster $EVERYGRAPH_DATA/export/friendster $F --source streamed --window 65536 --refined 1 --threads 8 --seed 101
echo end
