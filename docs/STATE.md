# State of the project

Read this first. It says where the project is now; it is not a journal: what was merged
is in `git log`. Replace what is no longer true, in at most one commit per tick.

## Where we are (2026-12-24)

- **Repository** `everygraph-org/everygraph` (public; moved from the owner's account on
  2026-12-09, the old URL redirects). `dev` is the fast default branch;
  `main` is the verified branch (`CLAUDE.md` § 2).
- **F1 is closed** (#429, #417): the report is `docs/reports/F1.md`. **F2 is running**,
  planned again on 2026-12-24: seven lanes of whole themes and the order of their blocks
  are in `docs/ROADMAP.md`, "F2's lanes"; `python3 plan/next.py` lists the ready issues,
  correctness first.
- **Plan** in waves: issues labelled `later` are frozen until their milestone's close;
  ideas go to `plan/LATER.md`.
- **Rules:** `CLAUDE.md` (coordinator, and § 1 says where every other rule lives),
  `docs/WORKER.md` (workers), `CONTRIBUTING.md` (product and code), `docs/checks.md`
  (which check runs when), `.claude/agents/` (roles: implementer, reviewer, experimenter,
  sweeper).
- **This host's work area** is `~/everygraph-work/` (`data/`, `scratch/`, `merge-wt/`,
  `library/`), named in `.env.local` and the user settings.

## In flight

- **In review, one fix round each:** PR #955 (`f2-66`: the no-OOM suite counts the freed
  blocks that the page backend keeps) and PR #956 (`f2-52`, #953: what decompresses an input
  is reserved). Their remote branches keep seven commits whose messages credit an assistant
  until the owner replaces them (a forced push, which the coordinator does not do); the
  clean commits are the local branches of the same names. PR #954 (the oracle's golden
  files) waits for the nightly suite on its branch.
- **Building** (`tools/start.sh --list` has the crates and locks): PR #957 (`f2-30`: the
  engine, the critical path) and PR #958 (`f2-59`: the time of builds, tests and CI, with
  Rust 1.101.0 pinned everywhere; it merges after #955 and #956, which hold the two lints
  that turn GitHub's lint red since 2026-12-22).
- **No new lane starts** before these are merged and the rules and the plan are in their
  new form ("Next", 5).
- **The memory model is closed** (ADR 0035 as amended by #949; `design/DECISIONS.md`,
  2026-12-10): the engine's ledger is exact; the reserve has the fixed part and two
  kernel terms (the page tables, the page cache's index by read mode with the session's
  `left`); a kind of kernel memory gets a term only when it grows with the data and has
  killed a run, at its budget or under its tight limit. The matrix decides by no OOM, the
  process within its budget, and a tight-limit second run of each cold cell of the
  planner's choice; refusals, forced in-memory, other thread counts and default cells run
  warm. No per-term check is left.
- **The safety runs of 2026-12-10, on dev at 99b8fab99:** `tier release` ok (1,445 of
  1,445: f2-59's timeout tests fixed); the `validation` subset green by the new rule in
  its three parts (builds 103 cells with no kill: the slab heap of #930 ended the
  dblp-author-paper and osm-italy kills; PageRank and components 538; k-core 273).
  `sizes` red (below). No session ran between 2026-12-10 and 2026-12-24, so
  the weekly host runs after 2026-12-10 did not run; GitHub's nightly runs did.
- **Red on 2026-12-24, each a box:**
  - `sizes` here and GitHub's no-OOM sizes every night (#914): six cases hold 33 to 95 MB
    beyond their ledger, inside their budget: `f2-66`, the io and memtest lane.
  - Oracle's nightly suite (#952): the golden files' reader does not know the DIMACS file
    of `usa-road-d-ny`, a tier-1 graph with no golden file; a tools pull request of the
    coordinator.
  - Fuzz, the text reader (#953): 84 MB held on 1,072 bytes: `f2-52`, the ingest lane.
  - The determinism grid's large test stops at 600 s on slow runners (#899): `f2-59`.
  - #892, #926, #950 and #951 are closed: the push run of f7d6a17df passed every job.

## Next

1. **The lanes** go block by block as `docs/ROADMAP.md`, "F2's lanes", says. After 5: Packages (`m6-02`, after `f2-59` gives back `ci-yml`), Command line block 1
   (`f2-53` with `f2-49`), Storage blocks 2 and 3 (after `f2-66`), F4's Map lane (`f4-03`)
   and Viewer lane (`m5-05`), and `f2-26` after `f2-30`.
2. **The pre-release goes out before F2 ends:** `f2-98` waits for `f2-07` with `f2-44`,
   `f2-41`, `m2-06`, `m6-02` and the four issues labelled `correctness` (`f2-66`, `f2-52`,
   `f2-13`, `f2-61`).
3. **Previews to prepare:** the names of SSSP and multi-source BFS (`f2-07`), R2's variant
   for an input that hardly compresses (`f2-49`), explain's words for an elastic holder
   (`f2-53`).
4. **The viewer is general** (the owner, 2026-12-24): a diagnostic tool for any graph, not
   for one use such as following payments. The engine, its runs under stress and its speed
   come first; then the map's base, then one feature at a time. Before `m4-07` and `f4-03`
   are built, five decisions of the study of 2026-12-24 go to `docs/spec/egmap.md`: named,
   directed and exact measures; regions from any grouping; the kind of layout; the view a
   map shows; layers from outside. The `map` command (`f4-04`) comes before the freeze
   (`f4-01`).
5. **The way of working,** when the lanes above are merged and before new ones start: the
   rules shorter, with the owner's decisions of 2026-12-24 (Opus 5.6 does every lane, plan
   and review, Fable only what Opus has failed; a pull request is a whole theme); the issues
   only on GitHub, without the copy in `plan/issues/`; with them the sweep, which is due.
   A fresh session follows.
6. **Scratch:** `m3-12-reference-runs` (112 G) stays for F2's official window, and
   `audit/ingest-partial` for `f2-59`; the rest was deleted on 2026-12-24.

## Announced, to be done in a later session

- The pre-release (`f2-98`): on TestPyPI first, then on PyPI and crates.io, when the issues
  it waits for close (announced on 2026-12-24).
- New repositories of `everygraph-org` (ADR 0036): `everygraph-bench` and the private
  `everygraph-research` at the F2 close. `everygraph-site` exists (private, 2026-12-09).

## Waiting on the owner's hands

- A TestPyPI project with its trusted publisher (`m6-02` says exactly what to set).
- The site at everygraph.org (repository `everygraph-site`): import it in Vercel, add the
  domain and its DNS records, then answer PyPI's request for the organization's URL.

- Accounts with 2FA on PyPI, crates.io and npm, and trusted publishers, at the first
  release (the names are reserved as 0.0.0 placeholders).
- A trademark professional (#122).
- The registries' organizations: npm `@everygraph` created and the PyPI Organization
  `everygraph` requested (2026-12-09; PyPI approves by hand). At the first release:
  `everygraph` into each, the crates.io team, trusted publishers (f5-07).
- REPORT § 10: multi-socket servers for a day, a run script on the owner's laptop, a slow
  drive, the colour rule of the map (preview first), RAPL access, a second release-rights
  holder (D-20).
