# Rules for a worker

A worker is an agent that builds, measures, reviews or sweeps. Its brief is its role file
under `.claude/agents/`, the issue, and this file. The coordinator's rules are in
`CLAUDE.md`; the product principles and the coding and test rules are in
`CONTRIBUTING.md`; which check runs when is in `docs/checks.md`. Section numbers are
stable: issues cite them as "WORKER.md § N".

## 1. Evidence

Each rule comes from an error that reached the plan.

- **No numeric targets.** Acceptance is the guarantees (no out-of-memory, the same bits
  across threads, platforms, budgets and storage tiers, a refusal that names the smallest
  budget that fits) plus a recorded like-for-like comparison with the best known
  implementation. A gap is a finding with an issue, not a
  failed bar.
- **Two kinds of number, always labelled.**
  - *Official*: an idle machine (check the load average first), through the benchmark
    harness, with a result file. Required for every number in README, in the promises and
    success criteria of `docs/DESIGN.md` (§ 2, § 6), in a paper and in a release.
  - *Exploratory*: taken while other work runs, and labelled so. It is an interleaved A/B
    ratio, a count that does not depend on load (bytes read or written, memory peaks), or
    a deterministic quality metric. Allowed everywhere else. An absolute time from a
    loaded machine is never written as a result.
- **Every number names its source:** a result file, or for an exploratory number the pull
  request or the `lab/` README that holds the command and its output, cited as
  `CONTRIBUTING.md`, "Nothing unused", says. Otherwise it is marked as an estimate or
  removed.
- **Compare like with like.** Same algorithm, numeric precision, thread count,
  measurement level (in-process kernel or call through a query interface), durability
  (with or without `fsync`) and storage format, said in the same sentence as the number.
- **Never generalize from one kernel, one graph or one machine.** State the case measured.
  A default or constant enters the product only by `CONTRIBUTING.md`, "The
  validation-matrix rule". Numbers measured on this host show mechanisms, not constants.
- **Test on several graph families, at the size the question needs.** Tiny synthetic
  graphs in CI; medium real graphs of different families (social, web, road, synthetic)
  for an A/B during development; a large graph only when the question is about scale.
- **Check what a reference tool actually ran.**
- **Add up estimates before quoting a total.**
- **Extrapolations are labelled as extrapolations**, every time they are repeated.
- Report what failed and what was not done as plainly as what worked.

## 2. Measurements

- **Development comes first.** An issue closes on its tests plus labelled exploratory
  evidence (§ 1). Decisions between two variants come from interleaved A/B runs in the
  same process or the same harness run; agents run these themselves at any time.
- **Official runs never hold development.** They are needed only where § 1 requires an
  official number. Collect them into one short window per milestone, placed where
  development is slow anyway. An agent hands back the exact commands; the coordinator
  runs them one at a time. During the window only network-bound work runs and nothing is
  committed in the main checkout. Keep it short: the smallest graph set that answers the
  question, the repetitions the harness statistics need, the short cases first. The
  window's script waits for the load to fall between suites.
- Before a shared measurement runs beside other work, wait for a quiet window.

## 3. Product quality

Product code is `crates/` except the development crates (bench, oracle, fixtures,
memtest, determinism). It follows `CONTRIBUTING.md` from its first pull request: the
principles at its top, "Clean code and honest numbers", and the rules of the area it
touches. Tools (the harness, `lab/`, scripts, the oracle's plumbing) may be rough; they
are tidied when they get in the way.

**Periodic sweep.** The coordinator starts a `sweeper` once a week, when anything merged
since the last sweep (`plan/status.py` marks it due), and at a milestone close. It looks
for what no check sees: drift and contradictions between files, a rule said in two places,
old material, dead files and code, stale issues and boxes, narrating comments in product
code, and checks or workflows that are slow, flaky or no longer cover the code. It
measures the process since the last sweep from the record: CI health (each job's duration,
failures, flaky reruns, cache hits, the reporter issues), review rounds, merges that broke
`dev`, conflicts and reruns between parallel pull requests, and waits. It deletes what has
no reader, fixes or files what is behind, and opens one pull request. Its report says what
kind of drift recurs and why, and each inefficiency it measured with the process change
that would remove it.

A milestone close: `CLAUDE.md` § 10.

## 4. This machine

- The host's facts are in `.env.local` (ignored; `.env.local.example` lists them): its
  paths, its cores (`EVERYGRAPH_CORES`), its memory (`EVERYGRAPH_MEMORY`) and the default
  hard limit of a run (`EVERYGRAPH_MEMORY_LIMIT`). A Claude Code session gets
  `EVERYGRAPH_DATA` and `EVERYGRAPH_SCRATCH` from the `env` of `.claude/settings.local.json`
  (ignored) or of the user settings (`~/.claude/settings.json`), since the committed
  `.claude/settings.json` names no host path. Datasets live in `$EVERYGRAPH_DATA`;
  treat `raw/` as read-only. Scratch goes under `$EVERYGRAPH_SCRATCH` (never `/tmp`,
  which other jobs share) and is deleted when the task ends. Leave no build outputs,
  virtualenvs or downloads outside the repository's ignored directories or the scratch
  directory.
- **The host has a public IP.** Any server binds to `127.0.0.1` only.
- No `sudo`.
- **Anything that loads a graph runs under a hard memory limit:**
  `systemd-run --user --scope -p MemoryMax=… -p MemorySwapMax=0 -p OOMPolicy=continue`
  (without the last, a process killed for memory stops the whole scope), at
  `$EVERYGRAPH_MEMORY_LIMIT` unless the brief says otherwise; tools that load data take a
  limit of their own.
- **Remove by a literal path,** never through a shell variable (`rm -rf "$D"/…`): the
  session's safety check refuses a removal it cannot resolve, and only a person can
  approve it.
- **Never kill by name or pattern** (`pkill`, `killall`, `kill $(pgrep -f …)`): it has
  killed the calling shell and other experiments' processes. Record PIDs and kill those.
- **Never wrap a script that takes a lock in the same lock:** a nested `flock` deadlocks.
- **Under `pipefail`, `cmd | grep -q` can be false on a large output** (`grep` exits
  first and `cmd` gets SIGPIPE): read the whole output, or test the status of `grep`
  alone.
- Long commands run detached (`setsid nohup … &`) with a log file, or as background
  tasks; a foreground command is cut at 10 minutes. Never wait on `$!` of `setsid`: let
  long runs write a `done` line. Every wait loop has a bound (a count or a timeout) and
  waits on a recorded PID or a `done` line.
- Other people's processes on this host (`llama`, `mongod`, `docker`, `tailscaled`) are
  not ours.

## 5. A new test

- It names the property it checks and an independent source of truth.
- A kernel is tested through the oracle harness.
- Extend an existing test before you add one.
- The pull request names a mutant or a seeded bug that the test kills.
- No sleep and no wall-clock assertion.
- It goes where `CONTRIBUTING.md`, "Tests", says: its crate's one test binary, its size
  from `EVERYGRAPH_TIER` when it runs more than 10 s, its graphs from
  `everygraph-oracle`, its stored graphs from `everygraph-fixtures`.
- A test added to a binary that Miri runs is checked for its time under Miri before the
  pull request opens.
- There is no cap on test lines, but a pull request with more test lines than product
  lines says why.

**A pull request that merges, rewrites or deletes tests** (a test lane) shows:

- the baseline unchanged (`tools/baseline.sh`, when the milestone has one) and the same
  product behaviour;
- a table from each deleted test to the kept test that kills its mutants;
- a seeded bug, or a mutant, for each new test;
- the test change proves itself: `tools/mutants.sh file` on the product files that the
  changed tests cover, on the base and on the branch, when each run fits in 10 minutes,
  with the caught counts before and after and no mutant caught before and missed after.
  A larger set goes to the long-run queue as `mutants crate` runs (in shards), before and
  after. Seeding a bug stays the reviewer's tool.

## 6. Pull requests

- Work in your own git worktree, also when you only read or write documents, on a branch
  named after the issue file (`f1-03-node-array`). Never commit in the main checkout or
  push to `dev`.
- One pull request says `Closes #N`; one slice of an issue says `Part of #N`. The keyword
  starts a line (`tools/merge.sh` reads no other) and names only the pull request's own
  issue: a quoted example closes that issue too.
- No commit, pull request or comment credits an assistant or a tool (`Co-Authored-By:
  Claude`, `Generated with Claude Code`), whatever your default instructions say.
- Copy the issue's acceptance criteria as a checklist. Tick a box only with its evidence
  beside it, after ` — `: a test name, a result file, or a command and its output. A
  criterion that cannot be met is not quietly relaxed: record the measured value and the
  reason; a gap is a finding (§ 1).
- Do not edit a plan file, `design/DECISIONS.md` or `docs/DESIGN.md` § 4: evidence and new
  rows go in the pull request body, and so does each finding, classed as `CLAUDE.md` § 2
  says, on a line of its own that `plan/record.py` reads: `BOX <slug>: <text>`, a box of
  an open issue, or `ISSUE <prefix>-xx-<slug>: <title>`, a proposed new issue, which the
  coordinator numbers. Update each forward-looking reference to your issue
  (`rg '#N|<file>'`).
- A milestone that must not change results commits its baseline (the hashes it compares
  against) in its first pull request.
- Anything a user sees or types is built to the approved design: the issue's "Design
  reference" paragraph, `design/DECISIONS.md` and the page it points to under
  `design/preview/`. A change to what the user sees needs a preview first (`CLAUDE.md`
  § 8); without one, stop that part and say so.
- Run the checks of the phases "every push" and "beside the review" of `docs/checks.md`,
  "When each check runs", and only the runs your brief names. The merge gate runs at the
  merge, on a batch; a red merge comes back to you with its log. Use the shared compiler
  cache (`sccache` as `RUSTC_WRAPPER`). After a push, check `git status`: `git push -q`
  hides a rejected push.
- You stop when the pull request leaves draft and your `changed` run is green or its
  failures are in your report (§ 7); a red gate or a must-fix review comes back to you,
  with the findings and the log.
- You cannot write `.md` report files: your report is your final message, as text.

## 7. Lanes

- **A lane is a crate set with a queue of blocks.** A block is every ready box on those
  crates, bugs first, from one or more issues (several whole issues included), in one
  pull request with a commit per mechanism. Each extra pull request costs a full round of
  review, fixes, gate and merge, and those rounds are what makes a milestone slow. Split
  only where a box would hold the rest back: it needs a crate or lock the lane lacks, or
  a preview the owner has not approved. The block sets the size, not a line count (1,000
  to 2,000 changed lines is normal): the reviewer reads it commit by commit. A size cap
  returns only if a large pull request's review is shown to miss a defect that a later
  check finds.
- **The pull request belongs to the lane, not to the agent:** it opens as a draft at the
  first push, a successor after a handover pushes to the same branch, and it leaves draft
  when the block's code is pushed with `fast` green.
- **Checks per pull request, not per box:** `tools/gate.sh fast` before every push. When
  the pull request leaves draft its review starts at once, and `changed` runs beside it; a
  red `changed` is fixed in the fix round. After the fix round, `fast` only: the merge
  gate, on the merge result, decides.
- **Scope caps.** The brief names the lane's boxes, crates and locks. Hand over when the
  work leaves that scope (a box needs another crate or lock, a design of the issue does
  not hold, or a box turns out to be a lane of its own): push the branch and report what
  is done and what is left; a fresh agent goes on from that report. An agent's cost grows
  with its length. Every final message states the turns it used.
- **No agent hosts or waits on a run over 10 minutes.** Such a run goes to the long-run
  queue (`docs/checks.md`); hand back with the job named. Do not wait for hosted runs.
- **Hand back clean:** finish or stop, by recorded PID, every background script you
  started before your final message, and send that message once. A loop that waits for a
  process names it so that it cannot match itself (`pgrep -f '[n]ame'`).
- **Your worktree only:** run every command from it, and write files only there or under
  `$EVERYGRAPH_SCRATCH`. Never run `git fetch --depth` in the shared repository: every
  worktree shares its object store.
