# Where the reference libraries disagree

[`docs/spec/graph-semantics.md`](../docs/spec/graph-semantics.md) defines what every
operation of Everygraph answers, with the reasons. This page records what NetworkX 3.7 and
python-igraph 1.0.0 answer where they differ from each other or from Everygraph, and what the
oracle does so that the answers can be compared. On a simple undirected graph all of them,
and scipy 1.18.1, agree. They part ways on self-loops, repeated pairs, direction and
degenerate inputs.

Every value is in [`semantics/probe.json`](semantics/probe.json), which `uv run oracle-ref
probe --write` writes. The probe gives each library the raw graph, a multigraph, so that its
own conventions show. The column of Everygraph is the answer that every kernel is checked
against. `uv run oracle-ref probe --check` fails when an upgrade of a library changes a value.

## Self-loops

The graph is the triangle 0-1-2 with a loop at 0, loops kept, unless the row says another. By
default Everygraph drops the loops, and the libraries have no such option.

| Case | NetworkX | igraph | Everygraph | Why |
|---|---|---|---|---|
| degree | [4, 2, 2] | [4, 2, 2] | [4, 2, 2] | A loop adds 2 to the undirected degree, and 1 to each of the out- and in-degree |
| degree, loops dropped | no option | no option | [2, 2, 2] | The default |
| core numbers, loops kept | refuses | [2, 2, 2] | [2, 2, 2] | Loops are ignored |
| core numbers, a loop at 0 and an isolated node 1 | refuses | [2, 0] | [0, 0] | igraph counts the 2 of the loop in the degree |
| core numbers, edge 0-1 with a loop at each end | refuses | [3, 3] | [1, 1] | The same |
| PageRank, undirected, loops kept | [0.416, 0.292, 0.292] | [0.475, 0.2625, 0.2625] | [0.475, 0.2625, 0.2625] | A loop is `2w` on the diagonal, as in the degree. NetworkX puts `w` there |
| PageRank, weighted, loop of weight 3 | [0.519, 0.240, 0.240] | [38/63, 25/126, 25/126] | [38/63, 25/126, 25/126] | The same |
| PageRank, directed (3-cycle and a loop at 0) | [0.480, 0.254, 0.266] | same | same | A directed loop is `w` on the diagonal |
| triangles | [1, 1, 1] | [1, 1, 1] | [1, 1, 1] | All ignore loops |
| clustering | [1, 1, 1] | [1, 1, 1] | [1, 1, 1] | The neighbours of a node do not include it |
| clustering, with a pendant 2-3 | [1, 1, 0.333, 0] | same | same | The same |
| transitivity | 1 | 1 | 1 | The same |
| transitivity, with a pendant 2-3 | 0.6 | 0.6 | 0.6 | The same |
| modularity, partition {0,1} {2} | −0.125 | −0.125 | −0.125 | A loop is a pair inside its community, and `2w` in the strength |
| modularity, weighted, loop of weight 3 | −1/18 | −1/18 | −1/18 | The same |
| modularity, directed (3-cycle and a loop at 0) | −0.125 (directed formula) | −0.125 | −0.125 | On the undirected projection |

## Repeated pairs

The graph is the triangle 0-1-2 with a pendant 2-3, and the pair 0-1 given twice. Everygraph
analyses a pair once, whatever its multiplicity.

| Case | NetworkX | igraph | Everygraph | Why |
|---|---|---|---|---|
| degree | [3, 3, 3, 1] | [3, 3, 3, 1] | [2, 2, 3, 1] | Distinct neighbours |
| core numbers | refuses | [2, 2, 2, 1] | [2, 2, 2, 1] | |
| triangles | [1, 1, 1, 0] | [1, 1, 1, 0] | [1, 1, 1, 0] | |
| clustering | refuses | [1, 1, 0.333, 0] | [1, 1, 0.333, 0] | igraph ignores the multiplicity too |
| transitivity | refuses | 0.6 | 0.6 | |
| PageRank | [0.2857, 0.2857, 0.3047, 0.1238] | same | [0.2459, 0.2459, 0.3667, 0.1414] | The libraries take the multiplicity as a weight |
| PageRank, weighted | as above | as above | [0.2857, 0.2857, 0.3047, 0.1238] | The weight of a pair is the sum of its rows, or their number without a weight column |
| modularity, partition {0,1} {2,3} | 0.08 | 0.08 | 0.0 | Unweighted, on the pairs |
| weighted distance from 0, weights 5 and 1 on the two rows of 0-1 | [0, 1, 1, 2] | [0, 1, 1, 2] | [0, 1, 1, 2] | A path takes the smallest cost of a pair |

## Direction

The graph is the 3-cycle 0→1→2→0 with the arcs 0→2 and 3→0, unless the row says another. What
ignores direction in Everygraph runs on one undirected projection, in which a reciprocal pair
is one edge, so the numbers that a user sees on one graph agree with each other.

| Case | NetworkX | igraph | Everygraph | Why |
|---|---|---|---|---|
| degree | [4, 2, 3, 1] | [4, 2, 3, 1] | [3, 2, 2, 1] | Distinct neighbours in either direction. The libraries add the in- and the out-degree |
| core numbers | [2, 2, 2, 1] | [2, 2, 2, 1] | [2, 2, 2, 1] | |
| core numbers, only the arcs 0→1 and 1→0 | [2, 2] | [2, 2] | [1, 1] | In the libraries a reciprocal pair alone is a 2-core |
| triangles | refuses | [1, 1, 1, 0] | [1, 1, 1, 0] | |
| clustering | [0.2, 1, 0.5, 0] | [0.333, 1, 1, 0] | [0.333, 1, 1, 0] | NetworkX has Fagiolo's directed clustering |
| transitivity | 0.5 | 0.6 | 0.6 | |
| modularity, two directed 3-cycles joined by 0→3 | 0.3673 | 0.3673 | 0.3571 | The libraries use the directed formula |
| BFS from 2 on 0→1→2 | [–, –, 0] | [∞, ∞, 0] | [–, –, 0] | Out-edges; an unreachable node has no value (`null`) |
| PageRank with dangling nodes (0→1→2, node 3 isolated) | [0.1557, 0.2880, 0.4005, 0.1557] | same | same | All spread the dangling mass uniformly |

## Degenerate inputs

Everygraph never answers NaN for a ratio that is not defined.

| Case | NetworkX | igraph | Everygraph |
|---|---|---|---|
| clustering, degree < 2 (one edge and an isolated node) | 0 | NaN by default, 0 with `mode="zero"` | 0 |
| transitivity, no triple | 0 | NaN | 0 |
| modularity, no edges | 0 | NaN | 0 |
| PageRank of the graph with no nodes | empty | empty | empty |

## PageRank convergence

The oracle compares every PageRank with the **fixed point**. A kernel may stop by any rule, if
its answer is within the tolerance ([README](README.md#tolerances)).

- **igraph** solves the linear system directly (PRPACK).
- **NetworkX** stops when the L1 change between two iterates is below `n · tol`, so its answer
  gets less accurate as the graph grows. With the default `tol = 1e-6`, it is up to 8·10⁻⁶ away
  from PRPACK on a random directed graph of 3,000 nodes, and above 2·10⁶ nodes it stops after
  one iteration. With a fixed `tol = 1e-15` it was 2.5·10⁻⁸ away on some nodes of a power-law
  graph of 20,000 nodes, more than the tolerance. So the oracle uses `tol = 1e-14 / n`, where
  the distance is 1.7·10⁻¹¹.
- **The in-process reference** iterates until the initial error has shrunk by 10⁻¹⁷: 241
  iterations at damping 0.85.

## Adjustments to the libraries

The runners map these conventions to those of Everygraph before they compare. Each is in
`ADJUSTMENTS` of `src/everygraph_oracle_ref/refs.py` and is copied into every
`reference.json`:

- NetworkX gets an undirected kept loop with weight `2w` (2 when unweighted) for PageRank and
  eigenvector centrality.
- Loops are removed before core numbers, clustering and transitivity.
- igraph's local transitivity runs with `mode="zero"`; its NaN transitivity and NaN modularity
  become 0.
- igraph's eigenvector centrality is rescaled to unit L2 norm.
- NetworkX's PageRank runs with `tol = 1e-14 / n` and `max_iter = 20000`. Where rounding keeps
  it from converging (a star with 2^16 leaves) it runs again with `1e-12 / n`, then `1e-10 / n`.
  The comparison with igraph and the in-process reference decides whether that is enough.
