---
title: A thrashing run is stopped with a refusal that names what works
milestone: F2 · Engine on every machine
labels: type:feature, area:engine, P1, risk:medium, size:M, lab-evidence
---
**Goal.** A run in the mapped regime that re-reads the graph many times over, because the page cache keeps too little of it, does not slow to a crawl. It stops with a refusal that names what would work. It does not change its regime while it goes (ADR 0035, decision 9).

**Context**
- The tracer ran 460–648 s while thrashing before it was killed (`bench/results/tracer/20261125T122609Z-3e764d115d86.jsonl`, rows 9, 11–12). Cliff C18: thrashing is never refused (`docs/research/review-2026-12/audit/cliffs.md`).
- The cgroup monitor, its stop and the threshold come from {{#f2-21-cgroup-monitor}}.
- The replay of #566 (2026-12-06) gives the first thresholds: file refaults past the data size at 65.6 s and pressure `full` past 10 s at 81.3 s, against an OOM kill at 559.8 s (comment on #566).
- At plan time, a mapped plan counts room for the file pages its scan needs ({{#f2-57-reserve-counts-what-the-plan-holds}}), so the refusal here is for a page cache that shrinks under the run, not for a plan that thrashes by design.
- The stop is a run fact (REPORT § 6.8 step 3; {{#f1-02-result-model}}).

**Design.** The monitor reads the run's file refaults (`memory.stat` `workingset_refault_file` of the process's cgroup, or read bytes from `/proc/self/io` against the bytes a pass needs). When a pass re-reads more than the data it needs by the monitor's threshold, the monitor raises the run's stop, and the run ends with a refusal that names a larger budget, or the stream where the operation has one. macOS and Windows have no monitor (ADR 0035, decision 6), so a run there is not watched for thrashing.

**Acceptance criteria**
- [ ] Friendster PageRank mapped under a hard limit far below its working set stops within two passes with the refusal and "Nothing was changed."; the way it names then runs, with the hashes of the in-memory run.
- [ ] A run that does not thrash is never stopped: the corpus and the no-OOM matrix ({{#m3-10-no-oom-ci}}) pass unchanged.
- [ ] The stop is recorded in provenance; the refusal's words follow a preview (`CLAUDE.md` § 8).
- [ ] The refusal's threshold tells a scan that re-reads (a defect) from k-core below its lists, which re-reads by design until f2-15's reads land (ADR 0035 decision 9 as amended by PR #906: no plan counts room for file pages)
- [ ] The stop rule: a test in a scope with a hard limit runs a process, alone in its group, that holds kernel memory beyond its reserve (it reads a cold file through a map that its reserve does not count); the monitor stops it with the refusal before the kernel kills it. With a second process in the group, or with no hard limit, the rule is off. No run of the no-OOM suite or of the validation matrix is stopped by it. The refusal's words follow a preview (`CLAUDE.md` § 8) (from {{#f2-21-cgroup-monitor}}, 2026-12-24)

**Depends on** {{#f2-21-cgroup-monitor}}, {{#f1-02-result-model}}, {{#f2-44-progress-and-stop-checks}}
