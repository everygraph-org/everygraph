# The three graphs under 100 M edges that the large run gave 7 seeds: the other 14, after com-friendster.
. $EVERYGRAPH_SCRATCH/lane455/env.sh
while kill -0 616895 2>/dev/null; do sleep 5; done
exec bash $L/last.sh l-large 14 31:52 12G "cit-patents com-livejournal dblp-author-paper"
