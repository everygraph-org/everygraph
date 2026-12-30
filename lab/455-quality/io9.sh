. $EVERYGRAPH_SCRATCH/lane455/env.sh
while ! grep -q "^end" $L/io8.log; do sleep 3; done
for g in web-google com-youtube; do
 $W/tools/bound.sh --weight idle 8G python3 $L/io8.py $L/io8.jsonl $g $L/graphs/$g $L/$g.store --source streamed --window 65536 --threads 4 --seed 101
done
echo end9
