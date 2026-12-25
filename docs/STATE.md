# State of the project

Read this first. It says where the project is now; it is not a journal: what was merged
is in `git log`. Replace what is no longer true, in at most one commit per tick.

## Where we are (2026-12-25)

- **Repository** `everygraph-org/everygraph` (public). `dev` is the fast default branch;
  `main` is the verified branch (`CLAUDE.md` § 2).
- **F1 is closed** (`docs/reports/F1.md`). **F2 is running**: its lanes and the order of
  their blocks are in `docs/ROADMAP.md`, "F2's lanes"; `tools/status.py --ready` lists the
  ready issues, bugs first. F3 and F4 run beside it where their crates are free.
- **The plan is only on GitHub**, cited by number (`docs/research/issue-names.md` has the
  old names). The rules, the role files and the merge scripts are new since #964: this is
  the first session that starts with them.
- **Finished in F2's lanes:** representations by declaration (#584), most
  of the freed small blocks (#916), a call's whole reserve held from its admission (#979),
  the page tables of the kept blocks counted (#988), the map tree with hard bounds and exact
  measures (#63), the reader and writer of the map file (#461), an admitted build that
  completes at its named budget (#978), the weight of a pair in every operation (#987),
  the graph's identity over the counts of its pairs (#996),
  what decompresses an input is reserved (#953), the text reader's long search and no
  refusal after the plan (#961), shorter tests and CI (#958), the oracle's nightly suite
  (#965, #971), the determinism grid (#899).
- **The memory model is closed** (ADR 0035 as amended by #949; `design/DECISIONS.md`,
  2026-12-10): the engine's ledger is exact; the reserve has the fixed part and two
  kernel terms (the page tables, the page cache's index by read mode with the session's
  `left`); a kind of kernel memory gets a term only when it grows with the data and has
  killed a run, at its budget or under its tight limit. The matrix decides by no OOM, the
  process within its budget, and a tight-limit second run of each cold cell of the
  planner's choice; refusals, forced in-memory, other thread counts and default cells run
  warm.
- **This host's work area** is `~/everygraph-work/` (`data/`, `scratch/`, `merge-wt/`,
  `library/`), named in `.env.local` and the user settings.

## In flight

- **The lanes,** each started by `tools/start.sh` (its `--list` says what each holds; the
  worktree is `wt-` and the branch's name, in the scratch space):
  - `440-every-existing-kernel-reaches-the-command` (#1003, in review): the critical path.
    The weight column on both surfaces, and #916's box on what an open graph leaves in the
    ledger. Its fix round takes three points of a user's trial too: `info` names what
    differs from the default call, a wrong column is named with those that exist, the
    screen says "weighted by COLUMN". The next pull request exposes the new operations (O1
    to O9, the matrix cells, #641); the third is #719.
  - `702-an-ingest-its-plan-admits-completes` (#1001, a draft): the most threads that fit,
    the unreserved readers deleted, the words of the weights' refusals. Then #33 with the
    rest of #836 and #632, then #984.
  - `67-layout-engine-hierarchy-constrained-deterministic-parallel` (#999, a draft): the
    layout of the map tree, as functions with their plan; the entry of the registry is a
    box of #933. Open: how empty the map looks (the nodes cover 2% of lj); images of the
    arms go to the owner's representative.
  - The Storage lane has no worktree now: its next theme is #566 with #442, when the host
    has room.
- **The window on Friendster,** about noon, between two jobs of the queue (the class
  `long`): the map tree under 32G, then its layout, then `verify --deep`. One file serves
  #67, #280 and #41.
- **The long-run queue** runs the mutants of the map tree (#981), until about 11:00 on
  2026-12-25, then `sizes` and the mutants of `everygraph-map`. A mutant that survives
  beyond the eight that #981 explains becomes a box of #941; `hierarchy/check.rs:73` (`&&`
  to `||`) is one. Those of the map's crate are a box of #944.
- **Waiting for GitHub:** a CI run on `dev` with a green `ci-ok`; `main` follows it at the
  next merge (`tools/promote.sh`). Each merge replaces the run that waits. A macOS job that
  finds no machine is cancelled and leaves `ci-ok` green: never run it again by hand,
  because the new attempt takes the place of the run that `main` could follow.

## Next

1. **The rest of #440,** the critical path, as above.
2. **Beside it,** each finished before the next on its files: Ingest, Storage and the map.
   After them the Command line's block 1 (#837 with #833: `export` writes one row for each
   stored edge, a correctness finding), when the engine lane frees the command line's
   files, and Storage's block 2 (#566 with #442, and the box left of #916 on blocks below
   a page).
3. **The forms that these need are decided** (#973): `design/preview/operations.md`, O1 to
   O9, and `design/preview/node-types.md`, K1 to K5, with their rows in
   `design/DECISIONS.md`. What the engine represents and what stays outside is ADR 0038.
4. **Ingest's memory:** Friendster builds with 4.42 GB in 256 s on 16 threads, and the
   end of the build sets that figure; its `.events` section written in parts would need
   about 1.6 GB (estimate; #439).
5. **The pre-release goes out before F2 ends** (#450), when the issues it waits for close.
6. **The viewer is general** (the owner, 2026-12-24): a diagnostic tool for any graph. The
   engine, its runs under stress and its speed come first; then the map's base, then one
   feature at a time. The order is decided: the `map` command (#722) once the tiles (#69)
   and the viewer's core (#71) are built, then the freeze (#459), then the export (#75).
7. **Scratch:** the reference runs' directory (112 G) stays for F2's official window,
   `audit/ingest-partial` for #866, and `plan-snapshot` (the issues before the plan moved
   to GitHub) until F2's close. The runner of the long-run queue was started from a
   worktree that is gone: `wt-461-egmap-reader-and-writer-brought-to` is a link to the
   main checkout for it. Remove the link once that runner has ended.

## Announced, to be done in a later session

- The pre-release (#450): on TestPyPI first, then on PyPI and crates.io,
  when the issues it waits for close (announced on 2026-12-24).
- New repositories of `everygraph-org` (ADR 0036): `everygraph-bench` and the private
  `everygraph-research` at the F2 close. `everygraph-site` exists (public).

## Waiting on the owner's hands

- **TestPyPI** (#82; the wheels are built and checked by `wheels.yml`, and the upload is
  off): on test.pypi.org a pending publisher (project `everygraph`, owner `everygraph-org`,
  repository `everygraph`, workflow `wheels.yml`, environment `testpypi`); on GitHub the
  environment `testpypi` and the variable `PUBLISH_TO_TESTPYPI` = `true`.
- **The domain everygraph.org:** the site is deployed at https://everygraph-site.vercel.app;
  the domain still shows the registrar's parking page until its DNS records name Vercel.
- Accounts with 2FA on PyPI, crates.io and npm, and trusted publishers, at the first
  release (the names are reserved as 0.0.0 placeholders).
- A trademark professional (#122).
- The registries' organizations: npm `@everygraph` created and the PyPI Organization
  `everygraph` requested (2026-12-09; PyPI approves by hand). At the first release:
  `everygraph` into each, the crates.io team, trusted publishers (#841).
- REPORT § 10: multi-socket servers for a day, a run script on the owner's laptop, a
  slow drive, the colour rule of the map (preview first), RAPL access, a second
  release-rights holder (D-20).
