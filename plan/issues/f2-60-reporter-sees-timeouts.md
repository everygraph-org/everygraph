---
title: A job that hits its time limit opens a reporter issue like a failed one
milestone: F2 · Engine on every machine
labels: type:infra, area:foundations, P1, risk:low, size:S
---
**Goal.** Every scheduled job that does not pass is seen: `CONTRIBUTING.md`, "CI", rule 4.

**Context**
- The `report-failure` step of the workflows selects jobs whose conclusion is `failure` or `timed_out`, but the jobs API gives a job that hit its `timeout-minutes` the conclusion `cancelled`. In nightly run 48086953994 `gate (builds)` hung 18 minutes in apt and died at its 20-minute limit, and no issue opened (the sweep of PR #869, which also cut each apt try at 3 minutes).
- A run cancelled by a newer push is also `cancelled`: the step must tell the two apart (a job's own time limit against a cancelled run).

**Acceptance criteria**
- [x] A job stopped at its time limit opens or updates the reporter issue of its workflow, in `ci.yml`, `determinism.yml`, `fuzz.yml` and `matrix.yml`; a run cancelled by a newer one does not — done: PR #958: also `oracle.yml` and `docs.yml`. `.github/actions/report-failure/failed-jobs.sh` takes a `cancelled` job only when its annotation says that it passed the maximum execution time or that no runner took it, and one whose annotations it cannot read; a red run that no reporter covers is reported as `run`; the reporter jobs run on a `cancelled` result, not on a cancelled run
- [x] Shown on a test run of the selection on the jobs of run 48086953994 and of one superseded push run — done: PR #958: 48086953994 gives `gate (tests)`, `gate (builds)` and `ci-ok`; 48447607205 gives `gate (builds)` and `ci-ok`; the superseded run 47568521421 gives only `ci-ok`, which the action leaves out; the green run 48398509512 gives nothing. A job that never got a runner: 51314118122 gives the no-OOM sizes, `platforms (macos-15)` and `ci-ok`; 48367330595 gives `platforms (macos-15)`
- [x] A push run that a newer push cancelled opens no reporter issue (#950: `ci-ok` fails when a job it needs is cancelled, and the job `run` reported it) — done: PR #958: the same script. The cause of #950 was another one: `gate (builds)` stopped at its 20-minute limit in six runs (48086953994, 48436512816, 48438477301, 48447607205, 48621924974, 50787676906), which the split of i686 answers

**Depends on** nothing.
