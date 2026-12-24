---
title: The command line's --json names the system a run ran on, with the kernel's figures at its start
milestone: F2 · Engine on every machine
labels: type:feature, area:cli, P1, risk:low, size:S
---
**Goal.** A user's report of a run says what ran, as a matrix cell does (ADR 0035, decision 8).

**Context**
- PR #876 ({{#f2-48-reports-say-what-ran}}) made a matrix cell record its system (the kernel's release, the file systems of the data and the scratch, the page size, the cgroup version, the limit, whether the process is alone in its group) in `everygraph-bench`'s matrix module. The command line, which the bench cannot be a dependency of, records none of it.

**Acceptance criteria**
- [x] The system record moves to a crate the command line uses (`everygraph-io`), and the bench takes it from there: one record, no copy — done: PR #917, `everygraph_io::System::probe`, the bench takes it through `everygraph_host::system_json`
- [x] The command line's `--json` run facts hold the system and the kernel's figures at the start of the run; a test reads them — done: PR #917, `meta.run.system`, `meta.run.kernel_start`, ingest's `run.system`; `system::tests::the_system_is_read_from_its_roots`

**Depends on** nothing.
