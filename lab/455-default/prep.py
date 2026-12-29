"""The CSR of the graphs of the quality protocol, by its own readers, without graph.eg."""
import json, os, sys
from pathlib import Path
from everygraph_oracle_ref.quality import graphs
from everygraph_oracle_ref.quality.csr import Csr
work = Path(os.environ["EVERYGRAPH_SCRATCH"]) / "lane455/graphs"
for name in sys.argv[1:]:
    d = work / name
    if (d / "meta.json").exists():
        continue
    d.mkdir(parents=True, exist_ok=True)
    of = graphs.source(name)
    meta = of.write(graphs.Files(Path(os.environ["EVERYGRAPH_DATA"]), d, work, Path("none"))) or {}
    graphs._read(d / "edges.tsv", of.weighted, d)
    (d / "edges.tsv").unlink()
    g = Csr.load(d)
    meta |= {"name": name, "family": of.family, "nodes": g.n, "pairs": sum(len(u) for u, _, _ in g.pairs())}
    (d / "meta.json").write_text(json.dumps(meta) + "\n")
    print(meta, flush=True)
