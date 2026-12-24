# State of the project

Read this first. It says where the project is now; it is not a journal: what was merged
is in `git log`. Replace what is no longer true, in at most one commit per tick.

## Where we are (2026-12-24)

- **Repository** `everygraph-org/everygraph` (public; moved from the owner's account on
  2026-12-09, the old URL redirects). `dev` is the fast default branch;
  `main` is the verified branch (`CLAUDE.md` § 2).
- **F1 is closed** (#429, #417): the report is `docs/reports/F1.md`. **F2 is running**,
  planned again on 2026-12-24: seven lanes of whole themes and the order of their blocks
  are in `docs/ROADMAP.md`, "F2's lanes"; `tools/status.py --ready` lists the ready issues,
  correctness first.
- **The plan and the rules have a new form** (#963): the issues live only on GitHub and
  are cited by number (`docs/research/issue-names.md` has the old names);
  `tools/merge.sh` writes the record; `CLAUDE.md` says where each rule is.
- **This host's work area** is `~/everygraph-work/` (`data/`, `scratch/`, `merge-wt/`,
  `library/`), named in `.env.local` and the user settings.

## In flight

- **Merged on 2026-12-24:** #955 (#916 (freed small blocks): the no-OOM suite counts the
  freed blocks that the page backend keeps; its whole nightly test is green here), #956
  (#836 (ingest buffers), #953: what decompresses an input is reserved, and a zstd group
  is bounded), #959 (no commit credits an assistant), #958 (#866 (test suite time),
  #873: shorter builds and gates, Rust 1.101.0 pinned everywhere, a job stopped at its
  limit is reported), #954 (#952: the oracle's missing golden files).
- **Building** (`tools/start.sh --list` has the crates and locks): PR #957
  (#584 (representations by declaration): the engine, the critical path), PR #961 (#836
  with #702 (dictionary): the text reader's long search and the ingest boxes), and the
  oracle's nightly suite made shorter (#866).
- **No new lane starts** before these are merged.
- **The memory model is closed** (ADR 0035 as amended by #949; `design/DECISIONS.md`,
  2026-12-10): the engine's ledger is exact; the reserve has the fixed part and two
  kernel terms (the page tables, the page cache's index by read mode with the session's
  `left`); a kind of kernel memory gets a term only when it grows with the data and has
  killed a run, at its budget or under its tight limit. The matrix decides by no OOM,
  the process within its budget, and a tight-limit second run of each cold cell of the
  planner's choice; refusals, forced in-memory, other thread counts and default cells
  run warm. No per-term check is left.
- **The safety runs of 2026-12-10, on dev at 99b8fab99:** `tier release` ok (1,445 of
  1,445: #866's timeout tests fixed); the `validation` subset green by the new rule in
  its three parts (builds 103 cells with no kill: the slab heap of #930 ended the
  dblp-author-paper and osm-italy kills; PageRank and components 538; k-core 273).
  `sizes` red (below). No session ran between 2026-12-10 and 2026-12-24, so the weekly
  host runs after 2026-12-10 did not run; GitHub's nightly runs did.
- **Red on 2026-12-24, each fixed on `dev` and waiting for its check:** the no-OOM sizes
  (#914, by #955), the fuzz of the text reader (#953, by #956), the determinism grid's
  large test (#899) and the canary on Rust 1.101 (both by #958): GitHub's next night and
  the next `sizes` of the long-run queue confirm them. Oracle's nightly suite (#952) has
  its golden files, but one thread of it still ran after two hours of its limit of four:
  the reference's eigenvector never meets its stopping rule and runs a million
  iterations, a box of #866.

## Next

1. **The lanes** go block by block as `docs/ROADMAP.md`, "F2's lanes", says. After 5:
   Packages (#82, wheels), Command line block 1 (#837 (dogfood friction) with
   #833 (refusal words)), Storage blocks 2 and 3 (after #916 (freed small blocks)), F4's
   Map lane (#461, `.egmap` code to spec) and Viewer lane (#71, viewer core), and
   #569 (architecture review) after #584 (representations by declaration).
2. **The pre-release goes out before F2 ends:** #450 (pre-release) waits for
   #440 (kernels exposed) with #719 (progress and stop checks), #702 (dictionary),
   #33 (Parquet reader), #82 and the four issues labelled `correctness` (#916,
   #836 (ingest buffers), #446 (small untracked slopes), #874 (opening planned)).
3. **Previews to prepare:** the names of SSSP and multi-source BFS (#440), R2's variant
   for an input that hardly compresses (#833), explain's words for an elastic holder
   (#837).
4. **The viewer is general** (the owner, 2026-12-24): a diagnostic tool for any graph,
   not for one use such as following payments. The engine, its runs under stress and its
   speed come first; then the map's base, then one feature at a time. Before
   #63 (map hierarchy) and #461 are built, five decisions of the study of 2026-12-24 go
   to `docs/spec/egmap.md`: named, directed and exact measures; regions from any
   grouping; the kind of layout; the view a map shows; layers from outside. The `map`
   command (#722, map entry points) comes before the freeze (#459, `.egmap` freeze).
5. **The sweep** is due.
6. **Scratch:** the reference runs' directory (112 G) stays for F2's official window, and
   `audit/ingest-partial` for #866 (test suite time); the rest was deleted on
   2026-12-24.

## Announced, to be done in a later session

- The pre-release (#450): on TestPyPI first, then on PyPI and crates.io,
  when the issues it waits for close (announced on 2026-12-24).
- New repositories of `everygraph-org` (ADR 0036): `everygraph-bench` and the private
  `everygraph-research` at the F2 close. `everygraph-site` exists (private, 2026-12-09).

## Waiting on the owner's hands

- A TestPyPI project with its trusted publisher (#82 (wheels) says exactly what to set).
- The site at everygraph.org (repository `everygraph-site`): import it in Vercel, add
  the domain and its DNS records, then answer PyPI's request for the organization's URL.

- Accounts with 2FA on PyPI, crates.io and npm, and trusted publishers, at the first
  release (the names are reserved as 0.0.0 placeholders).
- A trademark professional (#122).
- The registries' organizations: npm `@everygraph` created and the PyPI Organization
  `everygraph` requested (2026-12-09; PyPI approves by hand). At the first release:
  `everygraph` into each, the crates.io team, trusted publishers (#841,
  organization repositories).
- REPORT § 10: multi-socket servers for a day, a run script on the owner's laptop, a
  slow drive, the colour rule of the map (preview first), RAPL access, a second
  release-rights holder (D-20).
