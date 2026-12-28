# Roadmap

What is built, and in which order. The issues on GitHub hold the work and its details:
`tools/status.py --ready` lists those whose dependencies are closed. The reasons for the
design are in `docs/research/review-2026-12/REPORT.md` (§ 6 the target architecture, § 8
validation).

## Goals

1. **Version 0.1, when the product is really usable.** A file becomes a graph; every
   operation, communities included, runs inside a memory budget; the map opens in a
   browser; the command line and the Python package install on Linux, macOS and Windows.
   The user configures nothing: `eg.read(...)`, `g.pagerank()`, `g.communities()`,
   `g.map().show()`; a budget only if they want another one.
2. **The full LDBC Graphalytics suite on one machine:** all six algorithms on every
   official dataset up to graph500-30 (447 M nodes, 17 B edges), which does not fit in
   this machine's memory.
3. **The target scale:** graphs of billions of nodes and hundreds of billions of edges on
   one workstation with 64–128 GB of RAM and 1–2 TB of disk (REPORT § 6.12).

## How work is accepted

- **No numeric targets.** A milestone is accepted on guarantees and recorded comparisons
  (REPORT § 8.2):
  - no OOM: every refusal names a smallest budget, and that budget then runs;
  - the same bits for deterministic operations on every machine, budget and thread count;
  - memory estimates monotone in the budget; a view never needs more than its parent;
  - recorded in every cell of the validation matrix: regret against the best measured
    plan, steps across budgets, and the gap to the best known implementation, like for
    like, with the form of the graph that each row ran on.
- **A piece is finished** when its issue says, with the proof, which of these it is: near
  the limit (the least that the hardware and the problem allow); limited by a promise
  (which one, and its price); not worth it (why). A piece that can still be improved is
  not finished, and its issue says by how much and how. Work on it also stops when the
  attempts give no gain that a user notices. A figure written as a goal is indicative: the
  measure is the distance from the limit.
- **A gain is protected.** The theme that brings it adds its case to the nightly gate
  (`bench/specs/gate.toml`), or a count that the load does not change (instructions,
  rounds, entries read). The gate runs small graphs on 4 cores, so a gain at 16 threads
  needs a count.
- **The common piece first.** An improvement that serves many operations goes before one
  that serves one. What a faster program does enters if it fits an engine that is general,
  exact, deterministic and inside its budget; else its issue says why not.
- **An idea that was not tried is not lost.** Who closes a theme writes each road that
  looked good and was not tried in the issue "Ideas not tried" of its area (milestone
  Research, label `later`: #1048, #1055, #1056, #1057, #1058): the idea, why it may pay,
  the trial that decides it, and when to look at it again. Each milestone's close reads
  them (`docs/close.md`, step 10).
- **Every graph, every machine.** No default rests on a few graphs or on this host. The
  validation matrix (graph families × sizes × budgets × machine shapes, REPORT § 8.1, § 8.3)
  gates every default.
- **Production systems first, papers second,** as the source of design ideas.
- **Existing code meets the design first,** before new features build on it. When the
  design changes, old code is reworked, merged or deleted.
- **Every milestone ends with** its close issue, done as the steps of `docs/close.md`,
  and a report in `docs/reports/`.

## A release and a freeze

They are two acts (the owner, 2026-12-26; `design/DECISIONS.md`). A version that people
can install comes out when it is useful, and freezes nothing: any later version may change
a name, a result or a format, and its notes say what changed. **The freeze** is one act
that the owner asks for: the formats (#273) and the public names (#465). No issue and no
milestone waits for it.

Until then the repository has one state of each format, the last. A file of another version
is refused with "build it again" (#1023), and no reader of an earlier form stays in the
code. So a change of the bytes needs no reason but its worth, and is never hurried by a
date.

## The order

- **Data, Memory, Speed, Questions, Groups and Map go on together,** three or four themes
  at once, each on its own crates ("The queues"). Speed does not come after the rest: what
  serves every operation goes first.
- **There are two public steps, both when the owner says so.** The engine can be installed
  (#1045) from the close of Data; nothing waits for it. Version 0.1 (#105) comes when the
  milestones from Data to Product are finished, with the public measurements (#100).
- **After 0.1** come the rest of Proof, then Insight, Live, Scale, Growth, Reach and
  Catalog. They are independent of each other but for the dependencies in the issues. The
  first algorithms of Catalog (#1128, #52, #489) start when their crate is free, also
  before 0.1, and come out as `experimental`; 0.1 does not wait for them.
- **A bug goes first on its crate** when it gives a wrong result, loses data or breaks the
  memory guarantee, wherever its box is.
- **The package is tried again after each group of merged themes,** as it is installed and
  by the profiles of #450. Each defect is a box with its priority.

## Milestones

A milestone is what a person gets. A theme is a row: one pull request, or a few on the
same code, finished with its edge cases, its tests and its review. The rows are in their
order. The close of a milestone (`docs/close.md`) also holds the findings that its exit
needs and that no theme holds.

### Data: any data becomes a graph, and comes back out

**Exit:** the trial by profiles, from the installed package, on three systems, has no open
defect. Close: #1131.

| What a user gets | Issues |
|---|---|
| Each list of neighbours is found and read at once | #1049 |
| An export that reads back as the same graph, the right rows, no file written over its input, a graph file left as it was | #837, #1024 |
| What a run reads and counts, said before and while it runs | #1021 |
| One door for every input: columns | #1050 |
| An honest ingest: the disk that it takes, true figures, the input's name, the file's version | #1022, #1023 |
| Parquet, whole: files, datasets, tables of nodes | #33 |
| Data in memory becomes a graph, in Python | #1025 |
| A graph is opened by one plan, and refused once | #874 |
| More than one kind of node | #984 |
| The columns of the edges, whole | #839 |
| Results leave fast and without a copy | #83 |
| To and from the other tools and formats | #85 |
| Input that is compressed or piped | #1112 |
| The package, tried by profiles on three systems | #450, #852 |

### Memory: any size, inside the memory given

**Exit:** each operation of the registry, on each family of the matrix, with less memory
than its data and on three systems, ends with the same bits and holds what it asked.
Close: #1132.

| What a user gets | Issues |
|---|---|
| What is planned is what is taken | #298, #835 |
| A run that stops says why, stops soon, and stops before the system kills it | #1028 |
| Directed graphs from disk | #435 |
| Only the part of a list that is needed is read | #585 |
| Operations by levels from disk: BFS, SSSP, k-core | #448 |
| Memory that is free is used, and given back | #434 |
| Triangles from disk | #472 |
| Builds with many identifiers and large sections inside the budget | #752 |
| Plans and refusals in clear words | #1027 |
| The two guarantees, no OOM and the same bits, proved on every machine | #53, #54 |
| The whole validation matrix | #525 |
| Tests that catch each change | #621 |
| The same core on every target | #442, #613 |

### Speed: near what the machine allows

**Exit:** each piece of the engine has its class with its proof ("How work is accepted"),
from one quiet window on the closing commit. Close: #451.

| What a user gets | Issues |
|---|---|
| An ingest with no step on one thread | #439 |
| Less disk while a graph is built | #1029 |
| Fast scans: PageRank and all that reads the whole graph | #438 |
| Fast rounds: BFS, SSSP, k-core | #670 |
| Fast components, strong components and triangles | #838 |
| The right number of threads, and memory near them | #1054 |
| A run that adapts to what it measures, if the experiment shows a gain | #447 |
| The best representation for each kind of graph, web graphs included | #834, #720 |

### Questions: nodes, paths, parts

**Exit:** the stories of `docs/api-sketch.md` § 1 that need no map run from the command
line and from Python. Close: #1133.

| What a user gets | Issues |
|---|---|
| Every kernel that is written, from one declaration | #440, #641 |
| A node, its edges and neighbours, and how alike two nodes are | #840 |
| How two nodes are connected | #1043 |
| A part of a graph, which every operation takes | #1037 |
| Label propagation | #65 |

### Groups: communities, their hierarchy, and how far to trust them

**Exit:** the communities of Friendster, with less memory than they need in RAM and the
same bits; quality compared on six graph families. Close: #457.

| What a user gets | Issues |
|---|---|
| The choice of the method for groups from disk, by a trial that goes early in the long queue | #1134 |
| Weights and repeated pairs in the hierarchy | #302 |
| Groups kept in the file and read level by level | #281, #1059 |
| Quality that is measured, and a quality mode | #61, #455 |
| How strong each group is | #456 |
| Groups and their tree, fast | #259, #1052 |
| Groups of a graph larger than the memory | #60 |

### Map: see, explore and share any graph

**Exit:** the map of a graph of 10^9 edges, built under a budget, opens from a static
address; a small graph looks like what it is. Close: #462.

The first map that a person sees comes first (the first four rows). It is the product and
not a prototype: the number of its functions is limited, never their quality. Then one
function at a time, each for any graph.

| What a user gets | Issues |
|---|---|
| A small graph that looks like what it is | #1047 |
| A map that says what was not computed, and neighbours with two colours | #1124 |
| Links at every zoom | #73 |
| `map` and `open` on the command line | #722 |
| Selection and panel: a node, a region, buttons and keys | #72 |
| A node found by its name; the last choices of the format, made after real maps were opened | #459, #70 |
| Layers, names, colours, sizes, the user's own groups | #1031, #1126 |
| Search, colours and the figure of a view, in the viewer | #1129 |
| A link as an object, with its type and amount | #1061 |
| A measure explored: distribution, ranked list, nodes hidden or sized by value | #1127 |
| The viewer inside another page, with any file | #1032 |
| The map in Python and in a notebook | #1033, #76 |
| A selection as code | #1039 |
| The whole map planned as one, proved on Friendster | #1034 |
| A map that is shared: the export and its summary | #75, #196 |
| An honest map: weak groups, captions, distance | #78 |
| A figure without a browser | #1062 |
| A map for everyone, on any machine: keyboard, screen reader, speed | #197, #77 |
| A selection laid out by its own links, if its test says yes | #312 |
| A faster layout | #1053 |

### Product: install, learn, trust; version 0.1

**Exit:** version 0.1, by the criteria below. Its close, #468, checks the release
candidate, before the release.

| What a user gets | Issues |
|---|---|
| Python, whole: configuration, plan, information | #464 |
| The command line, whole: doctor, completions, events | #247, #292 |
| One Rust interface | #723 |
| Packages and programs to download, from one workflow | #1045, #1125 |
| The documentation | #99 |
| The site, its gallery and the first showcase | #1064, #101 |
| The acceptance, on every machine and from end to end | #467 |
| The release | #105 |

**Version 0.1 is accepted when:**

- Data, Memory, Speed, Questions, Groups and Map are closed.
- The guarantees hold in every cell of the validation subset, on this host restricted and
  on the GitHub runners (Linux, macOS, Windows).
- It works end to end: a file becomes a graph; every 0.1 operation runs inside a budget,
  also on a graph of more than 2^27 nodes; communities run on Friendster under a budget
  smaller than in RAM; the map of a 10^9-edge graph is built under a budget and opens
  from a static URL.
- `pip install` works on Linux, macOS and Windows; the CLI and Python list the same
  operations from one registry.
- The oracle's certificates catch known wrong outputs; the paired-round gate runs on
  benchmark changes.
- Every kernel has an official like-for-like comparison with the best known
  implementation (#100), and every gap is recorded with its cause and an issue.
- The last simplification pass found no unused or duplicated code.

### Proof: measured in public, against the best

**Exit:** the report, the official Graphalytics runs and the paper stand on records of
`everygraph-bench` ([ADR 0036](adr/0036-repositories.md)). Close: #724.

| What a user gets | Issues |
|---|---|
| The public measurements, once the speed themes are finished; 0.1 waits for this row only | #100 |
| A kit to run the tables again; figures and viewers compared | #1030, #1063 |
| Graphalytics: every algorithm on every dataset, by the official rules, failures reported | #470, #471, #209 |
| The paper | #104 |

### After 0.1

| Milestone | What a user gets, in order | Exit |
|---|---|---|
| **Insight** (close: #485) | Time: windows, intervals, buckets (#94). All the paths (#91). Views that are kept (#93). Questions on a graph larger than the memory (#92). The profile of a graph (#183). SQL (#95). Groups that follow the direction (#1036). Two groupings compared (#64). The tutorials (#88) | the ten stories run from a notebook |
| **Live** | The viewer talks to the engine (#74). Overlays, filters and time (#79). Notes and history (#484). Other forms: matrix, icicle, given positions (#504, #985). A piece of the map for the small-graph tools (#466). Two more showcases (#102, #103) | each story runs from a notebook with the live map |
| **Scale** | An ingest of 10^11 edges (#500). The form of the node state on disk, by experiment (#477). More than 2^32 nodes (#114). Node state on disk (#501). A long run that goes on from where it stopped (#727). A smaller file (#173, #179). Large servers and the 2012 web (#309, #310). Rounds, groups and map past 10^10 edges (#725) | a graph above 2^32 nodes and one of 10^11 edges run PageRank and components under a budget |
| **Growth** | Add to a graph, and merge (#111). Results after an append (#497). Groups and places that stay stable (#478) | any order of merges gives the same bits |
| **Reach** | NetworkX calls Everygraph (#86). The browser, with nothing installed (#108). Agents ask the graph (#109). A query language (#110). The tools of a field (#116). A desktop application (#113) | each way in is derived from the registry |
| **Catalog** | HITS and Katz (#1128). Closeness and betweenness (#52). Forest, bridges, cut nodes (#489). Generators (#488). Diameter and neighbourhood function (#492). Order, cycles, cliques, k-truss (#491). Colouring and matching (#490). Projection from tables (#495). Flow and cut (#494) | each with counted work, an oracle relation and a certificate |

A milestone without a close issue gets one when its work starts, and its issues are
studied again then.

**Project** and **Research** have no place in the order. Project holds governance and
funding (#115), the owner's freeze (#273, #465) and the lists of polish and test work.
Research holds tracks that may end with "not worth it" (REPORT § 9.5): each ends with a
written go or no-go.

## The queues

A crate has one owner at a time (`tools/start.sh`), so the order on a crate is its queue.
What a theme needs from another queue is in the `Depends on` line of its issue. The numbers
are the issues of the themes above; `·` parts two themes.

| Queue | Crates | Themes in order |
|---|---|---|
| Lists and kernels | `everygraph-format`, `everygraph-kernels` | #1049 · #438 · #670 · #585 · #435 · #65 · #448 · #434 · #472 · #447. When a file is free: #838, then #1128, #52, #489 |
| Engine and entry points | `everygraph-engine`, `everygraph-host`, `everygraph-cli`, `everygraph-py`, `everygraph-query` | #837 and #1024 · #1021 · #874 · #298 and #835 · #440 and #641 · #840 · #1043 · #1028 · #1037 · #1027 · #464 · #247 and #292 · #723. On the planner, after #298: #1054 |
| Entry points of the map | the same crates, between two themes of the queue above | #722 · #1033 and #76 · #1039 |
| Ingest | `everygraph-ingest` | #1050 · #1022 and #1023 · #33 · #1025 · #439 · #984 · #839 · #752 · #1029 · #1112. When Python is free: #83, #85 |
| Groups | `everygraph-community`; the oracle | #1134 in the long queue · #302 · #281 and #1059 · #259 and #1052 · #60. Beside them, on the oracle: #61 and #455 · #456 |
| Map | `everygraph-map` | #1047 · #1124 · #459 and #70 · #1031 and #1126 · #1034 · #75 and #196 · #1062 · #1053 |
| Viewer | `viewer/` | #73 · #72 · #1032 · #1129 · #1061 · #1127 · #197 and #77 · #78 · #312 |
| Proof and release | `bench/`, the workflows, `docs/` | #525 · #834 and #720 · #450 and #852 · #621 · #53 and #54 · #442 and #613 · #1045 and #1125 · #99 · #1064 and #101 · #467 · #100 · #105 |

**The longest chains to 0.1:**

- the map: #1047, #1124 and #302 ─► #722 ─► #1033, with #1031 ─► #75, with #1032 and
  #196 ─► #462;
- a person's own data: #1050 ─► #33 ─► #1025 ─► #450 ─► #1131;
- groups larger than the memory: #1021 ─► #434, with #1134 ─► #60 ─► #457;
- the release: #75 and #60 ─► #467; #451, #457 and #472 ─► #100; both, with the six
  closes ─► #468 ─► #105.

No item on them waits for people or hardware that this host does not have, except the
registry credentials of the release, which need the owner's logins. Studies with people
and runs on other hardware are advisable after 0.1, never a gate (`design/DECISIONS.md`,
"Usability, accessibility and hardware checks"). Machine shapes beyond this host come from
free GitHub runners.

## The risks that decide the plan

1. **Out-of-core deterministic Leiden.** About 70% of its level-0 bytes come from
   refinement draws, and the remedy has no run yet (r3 E1 decides the schedule). The
   escape hatch is a seeded relabelled working copy (lab: 1.28× and 1.43× of in RAM at 8
   and 4 GiB; FINDINGS § M1-02).
2. **The planner without a time model.** Planner v2 decides by declared memory and the
   obvious choice; the resident share fills the leftover budget unless rates measured in
   the run show it gains nothing. If the matrix shows regret, the research track
   #476 (cost model) asks what would remove it.
3. **Operations by levels, from disk.** The choice per level, by bytes, of the lists to
   read comes from papers (FlashGraph, Graphene, GridGraph), not from a production engine.
   Without it, BFS, SSSP and k-core run on a graph of high diameter that does not fit, and
   say that they are slow (#448).
4. **The map is the longest chain.** Its tiles and its viewer are on crates that no other
   queue holds.
5. **Generality.** Almost every ratio so far comes from four social graphs and one host.
   The validation matrix, with web, road, bipartite, citation and synthetic graphs and
   the GitHub runners, is the answer.
6. **One maintainer.** Answered by scope discipline and by the funding and governance
   work of #115 (sustainability).
