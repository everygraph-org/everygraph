. $EVERYGRAPH_SCRATCH/lane455/env.sh
for t in dev new; do cd $L/$t-tree; $W/tools/bound.sh --weight idle 12G cargo test -p everygraph-map --test all zz_cross --target-dir $L/$t-target -- --nocapture 2>&1 | grep -E "^ROW|^error|panicked" -A3 > $L/cross-$t.log; done
