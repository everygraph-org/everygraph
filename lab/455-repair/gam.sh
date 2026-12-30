cd $W
while pgrep -f "lane455/new.sh" >/dev/null; do sleep 5; done
S="karate w-karate ego-facebook planted-20x100-80-8 synth-bipartite-300x200 nested-sbm-0.2 nested-sbm-0.4 nested-sbm-0.6 nested-sbm-0.7 lfr-0.2 lfr-0.4 lfr-0.6 lfr-0.7 soc-epinions1 com-youtube web-google roadnet-ca wiki-clickstream"
tools/bound.sh --weight idle 12G python3 $L/trial.py $L/bench-7 $L/n-gamma.jsonl --graphs $S --variants "now-1.834=--gamma 1.834" "now-5=--gamma 5" "now-20=--gamma 20" "now-100=--gamma 100" --seeds 61:68 --threads 6
echo end
