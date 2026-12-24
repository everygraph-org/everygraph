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
- [ ] A job stopped at its time limit opens or updates the reporter issue of its workflow, in `ci.yml`, `determinism.yml`, `fuzz.yml` and `matrix.yml`; a run cancelled by a newer one does not
- [ ] Shown on a test run of the selection on the jobs of run 48086953994 and of one superseded push run
- [ ] A push run that a newer push cancelled opens no reporter issue (#950: `ci-ok` fails when a job it needs is cancelled, and the job `run` reported it)

**Depends on** nothing.
