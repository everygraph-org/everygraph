# Roadmap

What is built, and in which order. The issues on GitHub hold the work and its details. What
the product is for is in [DESIGN.md](DESIGN.md).

## Goals

1. **Version 0.1, when the product is really usable:** open, ask and see, with the two
   guarantees ([DESIGN.md](DESIGN.md) § 1), installed with one command on Linux, macOS and
   Windows. The user configures nothing: `eg.read(...)`, `g.pagerank()`,
   `g.communities()`, `g.map().show()`; a budget only if they want another one.
2. **The full LDBC Graphalytics suite on one machine:** all six algorithms on every
   official dataset up to graph500-30 (447 M nodes, 17 B edges), which does not fit in
   this machine's memory.
3. **The target scale:** graphs of billions of nodes and hundreds of billions of edges on
   one workstation with 64–128 GB of RAM and 1–2 TB of disk.

## How work is accepted

- **No numeric targets.** A milestone is accepted on guarantees and recorded comparisons:
  - no OOM: every refusal names a budget that works, the smallest where it is known before
    the work, and that budget then runs;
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
  them.
- **Every graph, every machine.** No default rests on a few graphs or on this host. The
  validation matrix (graph families × sizes × budgets × machine shapes:
  [ADR 0030](adr/0030-validation-matrix.md)) gates every default.
- **Production systems first, papers second,** as the source of design ideas.
- **Existing code meets the design first,** before new features build on it. When the
  design changes, old code is reworked, merged or deleted.
- **Every milestone ends with** its close issue, which holds its exit, a trial of the product as
  a user has it, and its report.

## A release and a freeze

They are two acts. A version that people can install comes out when it is useful, and freezes
nothing: any later version may change a name, a result or a format, and its notes say what
changed. **The freeze** is one act of its own: the formats (#273) and the public names (#465).
No issue and no milestone waits for it.

Until then the repository has one state of each format, the last. A file of another version
is refused with "build it again", and no reader of an earlier form stays in the
code. So a change of the bytes needs no reason but its worth, and is never hurried by a
date.

## The order

- **Data, Memory, Speed, Questions, Groups and Map go on together,** three or four themes
  at once, each on its own crates ("The queues"). Speed does not come after the rest: what
  serves every operation goes first.
- **There are two public steps.** The engine can be installed (#1045) when it shows the product:
  the questions on nodes (#840), the map from the command line (#722) and the default of the
  communities (#455) are in, the package passes the trial by profiles (#450), and then all the code
  and its tests were read again and written in their best form, with no feature in work (#1227).
  Version 0.1 (#105) comes when the milestones from Data to Product are finished, the public
  measurements (#100) among them.
- **After 0.1** come Proof, then Insight, Live, Scale, Growth, Reach and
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
order. The close of a milestone also holds the findings that its exit
needs and that no theme holds.

### Data: any data becomes a graph, and comes back out

**Exit:** the trial by profiles, from the installed package, on three systems, has no open
defect. Close: #1131.

| What a user gets | Issues |
|---|---|
| An export that reads back as the same graph, the right rows, no file written over its input, a graph file left as it was | #837 |
| An honest ingest: the disk that it takes, true figures, a budget that completes | #1022 |
| A table saved by a spreadsheet, in any country | #1142 |
| Data in memory becomes a graph, in Python | #1025 |
| A graph is opened by one plan, and refused once | #874 |
| More than one kind of node; an address in any case | #984 |
| A right table is read, or its refusal gives the command that reads it | #1216 |
| The columns of the edges and of the nodes, whole | #839 |
| JSON, Arrow and Excel files, as CSV; results in Excel | #1201 |
| The public web graphs, in the format of WebGraph | #720 |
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
| A build that is admitted ends: its plan and its run read one declaration | #1226 |
| Plans and refusals in clear words | #1027 |
| A run that stops says why, stops soon, and stops before the system kills it; nobody waits in silence | #1028 |
| Directed graphs from disk | #435 |
| Only the part of a list that is needed is read | #585 |
| Operations by levels from disk: BFS, k-core | #448 |
| Memory that is free is used, and given back | #434 |
| Triangles from disk | #472 |
| Builds with many identifiers inside the budget | #752 |
| The two guarantees, no OOM and the same bits, proved on every machine | #53, #54 |
| The whole validation matrix | #525 |
| Tests that catch each change; `unsafe` code that is checked | #621, #442 |

### Speed: near what the machine allows

**Exit:** each piece of the engine has its class with its proof ("How work is accepted"),
from one quiet window on the closing commit. Close: #451.

| What a user gets | Issues |
|---|---|
| Fast scans: PageRank and all that reads the whole graph | #438 |
| Fast rounds: BFS, SSSP, k-core | #670 |
| Fast components, strong components and triangles | #838 |
| An ingest with no step on one thread | #439 |
| Less disk while a graph is built | #1029 |
| The right number of threads, and memory near them | #1054 |
| The best representation for each kind of graph, web graphs included | #834 |

### Questions: nodes, paths, parts

**Exit:** the stories of `docs/api-sketch.md` § 1 that need neither a map nor communities
kept in the file run from the command line and from Python. Close: #1133.

| What a user gets | Issues |
|---|---|
| Every kernel that is written, from one declaration | #440, #641, #613 |
| A node, its edges and its neighbours | #840 |
| How two nodes are connected, within limits | #1043 |
| A part of a graph, a window of time included, which every operation takes | #1037 |
| What kind of graph this is, at a glance | #183 |

### Groups: communities, their hierarchy, and how far to trust them

**Exit:** the communities of Friendster, with less memory than they need in RAM and the
same bits; quality compared on six graph families. Close: #457.

What changes the communities of every graph comes before the communities are kept in
people's files, where it can.

| What a user gets | Issues |
|---|---|
| The choice of the method for groups from disk, by a trial that goes early in the long queue | #1134 |
| Groups of a graph larger than the memory | #60 |
| One form for every result that is kept | #1059 |
| Quality that is measured, a default at the level of the best tools, and a quality mode | #61, #455 |
| Groups kept in the file and read level by level | #281 |
| How strong each group is | #456 |
| What the members of a group have in common | #1197 |
| Groups and their tree, fast | #259, #1052 |

### Map: see, explore and share any graph

**Exit:** the map of a graph of 10^9 edges, built under a budget, opens from a static
address; a small graph looks like what it is. Close: #462.

The first map that a person sees comes first (the first three rows). It is the product and
not a prototype: the number of its functions is limited, never their quality. Then one
function at a time, each for any graph.

| What a user gets | Issues |
|---|---|
| A small graph that looks like what it is | #1047 |
| `map` and `open` on the command line | #722 |
| Selection and panel: a node, a region, buttons and keys | #72 |
| The whole map planned as one, proved on Friendster | #1034 |
| Layers, names, colours, sizes, the user's own groups | #1126 |
| A node found by its name; the last choices of the format, made after real maps were opened | #70, #459 |
| Search, colours and the figure of a view, in the viewer | #1129 |
| Links that stay readable on large real maps | #1145 |
| A link as an object, with its type and amount | #1061 |
| The map in Python and in a notebook | #1033, #76 |
| A selection as code, and the map of a part of the graph | #1039 |
| A measure explored: distribution, ranked list, nodes hidden or sized by value | #1127 |
| A map that is shared: the export and its summary | #75, #196 |
| An honest map: weak groups, captions, distance | #78 |
| A figure without a browser | #1062 |
| A map for everyone, on any machine: keyboard, screen reader, speed | #197, #77 |

### Product: install, learn, trust; version 0.1

**Exit:** version 0.1, by the criteria below. Its close, #468, checks the release
candidate, before the release.

| What a user gets | Issues |
|---|---|
| Code and tests that one would write today, read whole before anybody installs them | #1227 |
| The engine, to install before the rest is finished: the pre-release | #1045 |
| Python, whole: configuration, plan, information | #464 |
| The command line, whole: doctor, completions, events | #247 |
| One Rust interface, and an algorithm of one's own on it in a short program | #723, #1146 |
| An algorithm of one's own in Python, also on a graph larger than the memory | #1148 |
| Programs to download, for who wants no Python | #1125 |
| The documentation | #99 |
| The site, its gallery and the first showcase | #1064, #101 |
| The public measurements, once the speed themes are finished | #100 |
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
| A kit to run the tables again; figures and viewers compared | #1030, #1063 |
| Graphalytics: every algorithm on every dataset, by the official rules, failures reported | #65, #470, #209 |
| The paper | #104 |

### After 0.1

| Milestone | What a user gets, in order | Exit |
|---|---|---|
| **Insight** (close: #485) | A path where each step comes after the one before (#1198). Time: values by day or month, spans, the order of events (#94). All the paths (#91). Views that are kept (#93). Questions on a graph larger than the memory (#92). SQL (#95). A shape asked for in a small language, after a trial (#110). What changed between two dates or two files (#1199). Groups that follow the direction (#1036). Two groupings compared (#64). A piece of the map for the small-graph tools (#466). One page that says what a graph is (#1200). The tutorials (#88) | the ten stories run from a notebook |
| **Live** | The viewer talks to the engine (#74). A map from the positions in the data (#985). Overlays, filters and time (#79). Notes and history (#484). Other views: matrix and icicle (#504). Two more showcases (#102, #103) | each story runs from a notebook with the live map |
| **Scale** | An ingest of 10^11 edges (#500). The form of the node state on disk, by experiment (#477). More than 2^32 nodes (#114). Node state on disk (#501). A long run that goes on from where it stopped (#727). A smaller file (#173, #179). A faster layout (#1053). Large servers and the 2012 web (#309, #310). Rounds, groups and map past 10^10 edges (#725) | a graph above 2^32 nodes and one of 10^11 edges run PageRank and components under a budget |
| **Growth** | Add to a graph, and merge (#111). Results after an append (#497). Groups and places that stay stable (#478) | any order of merges gives the same bits |
| **Reach** | NetworkX calls Everygraph (#86). The browser, with nothing installed (#108). Agents ask the graph (#109). The files of other fields: roads, partitioners, knowledge graphs (#1144). The tools of a field (#116). A desktop application (#113) | each way in is derived from the registry |
| **Catalog** | How alike two nodes are (#1143). HITS and Katz (#1128). Closeness and betweenness (#52). Forest, bridges, cut nodes (#489). Generators (#488). Diameter and neighbourhood function (#492). Order, cycles, cliques, k-truss (#491). Projection from tables (#495). Flow and cut (#494). A row of numbers for each node (#1202). Colouring and matching (#490) | each with counted work, an oracle relation and a certificate |

A milestone without a close issue gets one when its work starts, and its issues are
studied again then.

**Project** and **Research** have no place in the order. Project holds governance and
funding (#115), the freeze (#273, #465) and the lists of polish and test work.
Research holds tracks that may end with "not worth it": each ends with a written go or
no-go.

## The queues

One theme at a time works on a crate, so the order on a crate is its queue.
What a theme needs from another queue is in the `Depends on` line of its issue. The numbers
are the issues of the themes above; `·` parts two themes.

**A pull request takes a block:** the ready boxes of one mechanism, from every issue that has
some. Its review, its gate and its runs cost the same for one issue or four. A block that is
too large for one review is cut by mechanism, not by issue. A box that changes no result, no
guarantee and nothing that a person meets (a test of code that is right, a constant to
measure, a sentence) is polish: it is done at once when its file is open and it takes minutes,
else it goes to #966, under its milestone, and all of them are done together before the close.
That is for what was there before: the lines that a pull request adds or changes leave no such box.
The blocks before the trial of the package (#450), beside the queues below:

| Block | Boxes of |
|---|---|
| A budget that is named always works; then the disk | #298, #874, #1022, #1027 |
| The memory of a build, declared once: after the disk, a stage or two at a time | #1226 |
| Text and identifiers; the layout of a text in one form, beside the row above | #1142, #984, #1216 |
| Columns and values, on both rows above | #839, and the bug of U+FFFD in #837 |
| Data in memory, in Python | #1025 |
| The questions on nodes, then the map from the command line | #840, #722 |
| The default of the communities | #455 |
| The trial on three systems | #450, #852 |

| Queue | Crates | Themes in order |
|---|---|---|
| Lists and kernels | `everygraph-format`, `everygraph-kernels` | #438 · #670 · #585 · #435 · #448 · #434 · #472. When a file is free: #838, #834, then #1128, #52, #489, #65 |
| Engine and entry points | `everygraph-engine`, `everygraph-host`, `everygraph-cli`, `everygraph-py`, `everygraph-query` | #837 · #874 · #298 and #835 · #1027 · #440, #641 and #613 · #840 · #1037 · #1043 · #1028 · #183 · #464 · #247 · #723 and #1146 · #1148. On the planner, after #298: #1054 |
| Entry points of the map | the same crates, between two themes of the queue above | #722 · #1033 · #1039 · #76 |
| Ingest | `everygraph-ingest` | #1022 · #1226, with #1216 beside it and its stage of the readers last · #839 · #1025 · #439 · #752 · #1029 · #1112 · #1201 · #720. When Python is free: #83, #85 |
| Groups | `everygraph-community`; the oracle | the early end of a level (the bug of #455) · #1134 in the long queue · #60 · #1059 · #281 · #1197 · #259 and #1052. Beside them, on the oracle: #61 and #455 · #456 |
| Map | `everygraph-map` | #1047 · #1034 · #1126 · #70 and #459 · #75 and #196 · #1062 |
| Viewer | `viewer/` | #72 · #1129 · #1145 · #1061 · #1127 · #197 and #77 · #78 |
| Proof and release | `bench/`, the workflows, `docs/` | #450 and #852 · #1227 · #1045 · #525 · #621 and #442 · #53 and #54 · #1125 · #99 · #467 · #100 · #1064 and #101 · #105 |

**The longest chains to 0.1:**

- the map: #1047 ─► #722 ─► #1033, with #75 and #196 ─► #462;
- a person's own data: #1025 ─► #450 ─► #1131;
- the pre-release: #1047 ─► #722, with #840, #455 and #450 ─► #1227 ─► #1045;
- groups larger than the memory: #434, with #1134 ─► #60 ─► #457;
- the release: #75 and #60 ─► #467; #451, #457 and #472 ─► #100; both, with the six
  closes ─► #468 ─► #105.

No item on them waits for people or hardware that the project does not have, except the
credentials of the registries. Studies with people and runs on other hardware are advised after
0.1, never a gate (`design/DECISIONS.md`, "Checks that need people or hardware"). The other
machine shapes come from the runners of GitHub.

## The risks that decide the plan

1. **Groups of a graph larger than the memory, with the same bits.** Local moving and refinement
   read the file about once each time. Most of what Leiden reads from the disk is now the build
   of its first smaller graph, and #60 builds it in one pass. If com-friendster does not follow
   the model (#1134), a working copy with the nodes in another order is the way out: slower, and
   known to work.
2. **The planner without a time model.** The planner decides by declared memory and the
   obvious choice, and the budget that is left over holds a part of the graph. If the matrix
   shows regret, the research tracks #447 (a rule by measured rates) and #476 (a cost model)
   ask what would remove it.
3. **Operations by levels, from disk.** The choice per level, by bytes, of the lists to
   read comes from papers (FlashGraph, Graphene, GridGraph), not from a production engine.
   Without it, BFS and k-core run on a graph of high diameter that does not fit, and
   say that they are slow (#448).
4. **The map is the longest chain.** Its tiles and its viewer are on crates that no other
   queue holds.
5. **Generality.** Most measurements come from few graphs and one computer. The validation
   matrix, with web, road, bipartite, citation and synthetic graphs and the GitHub runners, is
   the answer.
6. **One maintainer.** Answered by scope discipline and by the funding and governance
   work of #115 (sustainability).
