cd $W
for g in web-google com-youtube; do
 s=$L/$g.store; [ -f $s ] || $L/bench-7 encode --graph $L/graphs/$g --out $s >/dev/null
 for v in 4 7; do tools/bound.sh --weight idle 8G $L/bench-$v run --graph $L/graphs/$g --store $s --source streamed --window 65536 --threads 4 --seed 31 --reps 1 > $L/r-$g-$v.json; done
done
