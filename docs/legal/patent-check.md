# Freedom to operate: tile-pyramid graph maps

Research date 2026-11-25 (web research by a subagent; not independently re-verified
except where stated). Not legal advice, and not a professional freedom-to-operate search.

## Uncharted Software — the concern that prompted this check

The "patent pending" notice referred to **US 2017/0323028 A1** (application 15/146,407,
"System and method for large scale information processing using data visualization for
multi-scale communities", filed 2016-05-04, inventors Jonker and Langevin). Its claims
describe almost exactly the pipeline planned here: hierarchical communities, layout sized
by node count and spaced by relationship strength, each level assigned to a level of a
tile hierarchy, tiles served to a viewer.

According to Google Patents (<https://patents.google.com/patent/US20170323028A1/en>) it
received a final rejection on 2019-05-21 and was **abandoned on 2019-11-25** for failure
to respond; no continuation and no foreign family members are listed. This was not
confirmed in USPTO Patent Center, CIPO or Espacenet.

Consequences, as facts: an abandoned application grants no rights; the published
application (2017-11-09) and Uncharted's own workshop paper (IEEE VIS, October 2015) are
prior art against later filings by anyone. Uncharted's code is archived: `aperture-tiles`
(MIT, which has no express patent grant) and `salt-core` (Apache-2.0, which has one).

## Granted patents with elements close to the design

| Patent | Owner | What the independent claims require (summarised) | Present in our design? |
|---|---|---|---|
| US 9,299,176 B2 "Visualizing large graphs" (filed 2013-11-19; read again on Google Patents on 2026-12-26: active, adjusted expiry 2034-02-05, fee of the 8th year paid on 2023-06-19; family: WO 2015/077188 A1, no European patent listed) | Microsoft (GraphMaps) | Claims 1, 4 and 14, each with both: zoom levels assigned to the vertices "deemed to be the most important, in hierarchical order", until at least one region has "a prescribed maximum number of vertices"; and zoom levels assigned to rails. A rail is a curve segment "that represents an edge or a set of edges passing through it" (1), or "either a graph edge or a combination of portions of different graph edges" (4, 14) | Vertices: a node shows by its size on the screen; there is no maximum number of nodes for a region or a tile. A region that is closed has as its label the names of at most three of its most connected members (ADR 0043). Edges: each link or band is one curve of its own, with a zoom from which it shows, computed by the viewer and not in the file (ADR 0040). |
| US 11,030,249 B2 and continuation US 11,748,412 B2 (provisional 2018-10-01; estimated expiry about 2039) | Palo Alto Networks | A tree of levels of tiles over data points, with a maximum number of points per tile tied to a client resource; a manifest giving the number of points in each tile, sent to the client; tile requests chosen from the manifest | A tile pyramid with an index in one file: yes in kind (PMTiles). Per-tile caps: none; a tile holds what has the least size on the screen, and a payload has at most 1 MiB (ADR 0043). A manifest of per-tile point counts sent to the client, levels chosen from client resources, sampling ratios: not in the design. Not specific to graphs. |
| US 8,823,709 B2 (provisional 2007-11-01; estimated expiry about 2031) | eBay | Nodes that are search queries on a host site, clusters of search results, image tiles per zoom level | No: data tiles, and nodes are not search queries. |

The maintenance fees of the other two are unverified. Also noted, less close: US 12,335,118
(IIIT Hyderabad, spiral layouts), US 10,192,000 (Walmart, query-driven subgraph display).
No graph-tiling patents were found for Graphistry, Kineviz, Linkurious, Cambridge
Intelligence, Palantir, Tableau, Google or IBM, but that was a web search, not a database
search by assignee; several inventor queries failed.

## Prior art before 2016

Multiscale and hierarchical graph views: Auber et al. 2003; ASK-GraphView (Abello, van Ham,
Krishnan 2006, recursive clustering browsed top-down, 16 M edges); TopoLayout, Grouse,
GrouseFlocks (Archambault et al. 2007–2008); Balzer and Deussen 2007. Tiled multi-scale
views: ZAME (Elmqvist et al. 2008); the eBay filing published 2009; GraphMaps (Nachmanson
et al. 2015). Graphs as maps: GMap (Gansner, Hu, Kobourov 2009–2010). Multilevel layout:
Hu 2005, OpenOrd 2011. Nested layouts: circle packing (Wang et al. 2006), treemaps (1991).
Tile pyramids for maps: OSGeo TMS 2006. Uncharted's own code commits 2014–2015.

Recent and very close in spirit, as both competition and prior art: Nachmanson and Chen,
"Browsing Large Graphs with Tile Pyramids and Sleeve Routing in the Browser"
(arXiv 2605.17498, May 2026; MSAGLJS, MIT).

## Questions for a professional

This note gathers facts, and decides no form of the product: what the map shows is chosen on
its merit (`docs/DESIGN.md` § 4). The owner takes these questions to a patent attorney when they
choose to (#122):

- Has 15/146,407 any living relative, or can it be revived?
- What are the status and the European counterparts of US 9,299,176 and of US 11,030,249 and
  11,748,412?
- How do "a prescribed maximum number of vertices", "rails", "manifest" and "client resource"
  read against `docs/spec/egmap.md`? In particular, how does the claim's pair of elements read
  when each link has a zoom and no vertex has one by importance?
