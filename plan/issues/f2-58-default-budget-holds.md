---
title: The default budget holds on measured runs on Linux, macOS and Windows
milestone: F2 · Engine on every machine
labels: type:experiment, area:engine, P0, risk:medium, size:L
---
**Goal.** The default budget, which most runs use, is measured on the three platforms: no run at the default is killed or swaps, and the default leaves the other processes enough. Its share and its reserve are kept, or changed, by the result. Split out of {{#f2-42-planner-evidence}} on 2026-12-08 and raised to P0 (ADR 0035): the guarantee at a budget the user gives is checked at the planner's thresholds, and the default is checked by nothing yet.

**Context**
- The default budget is `min(share × limit, available at run start − reserve)` (ADR 0031, `docs/ux-contract.md` P-11, `everygraph_core::memory::system`). The share (four fifths, DuckDB's default) and the reserve taken off what is available are placeholders until these cells run.
- The matrix's fixes come first ({{#f2-48-reports-say-what-ran}}): a cell must say what ran, on which system.
- The macOS memory test came from {{#f2-48-reports-say-what-ran}} (2026-12-08): the figure the default is taken from on macOS.

**Acceptance criteria**
- [ ] Default budget cells on Linux, macOS and Windows: runs at the planner's default with other memory held by a second process at run start; no OOM, the default leaves the other processes enough, and on macOS the process's peak against what the query called available. The share and the reserve are kept, or changed, by the result
- [ ] The memory query runs on the Linux, macOS and Windows GitHub runners and the default budget there follows the rule (a CI job; a Windows test inside a job object with a memory limit). What the Windows figures cannot say (a job-wide limit leaves the limit less the job's peak commit; a limit on an outer job is not read) is stated in ADR 0031 and is not worked around
- [ ] Under a container limit of B, `--memory B` is accepted: today the machine figure read inside the container (230 MB under a 233.6 MB limit) refuses a budget equal to the limit as more than the machine has (PR #788)
- [ ] The memory free beside the run (M of ADR 0031 step 2) takes off only the bytes the ledger reserved and has not allocated: `elsewhere` (`planner/request.rs`) is taken from `MemAvailable` and from what a limit leaves, which already leave out what the ledger holds resident, so it counts them twice and can choose a stream where the map fits (review of PR #625, NIT-3; from {{#f1-36-planner-v2-leftovers}}); a test with resident ledger bytes
- [ ] `memory_query::the_macos_figures_are_those_of_sysctl_and_vm_stat` holds on the hosted macOS runner: on run 48003130493 the probe read the same 3,627,679,744 B ten times while `vm_stat` moved between 3.54 and 3.56 GB, 63–89 MB away, beyond the 32 MiB slack (passed on the next run); find whether the probe's figure is cached or coarse, then fix the probe or the test (#822; moved from {{#f2-48-reports-say-what-ran}})
- [ ] The default budget takes the process's reserve once or twice, decided by these runs: ADR 0031 takes the reserve off what is available and every plan's peak holds its own, so `run`, `info`, `export` and `verify` take it twice today (moved from {{#f2-49-refusal-words}}, PR #870)
- [ ] Where the system reports no memory figure, `ingest` follows the engine's default budget once its cut can take the exact smallest budget it counts (today `NO_FIGURE_BUDGET` in `cli/src/plan.rs`: the least before the cut is refused at the cut, review of PR #870); whether the default takes the reserve once or twice is {{#f2-58-default-budget-holds}}'s (ADR 0031) — `info`, `export` and `verify` take `NO_LIMIT` since PR #870 (`machine::tests::with_no_memory_figure_the_default_is_no_limit`) (from {{#f2-49-refusal-words}}, 2026-12-24)

**Depends on** {{#f1-09-validation-matrix}}, {{#f2-48-reports-say-what-ran}}
