---
title: The Storage lane's crates hold no open finding that F2's exit needs
milestone: F2 · Engine on every machine
labels: type:feature, area:foundations, P1, risk:low, size:M
---
**Goal.** One place for the findings on the crates of the Storage lane (`docs/ROADMAP.md`, "F2's lanes") that F2's exit needs (`CLAUDE.md` § 2): a lane on these crates takes the ready boxes here into its next block. A bug goes to the issue it concerns first; when it lands here, this issue carries the label `correctness` while it holds it.

**Crates.** `everygraph-io`, `everygraph-core` and `everygraph-format`.

**Acceptance criteria**
- [x] `container::a_second_writer_is_refused_while_the_first_lives_and_not_after_kill_9` (everygraph-io) failed once in the merge gate of PR #939 (a documents-only batch, 2026-12-09 23:35, the holder assertion after the refusal): the refusal said "another process is writing" while `/proc/locks` then listed the file by its own device and inode, so the holder lookup at refusal time missed a lock it should name, or the test reads a later state; the message names the holder whenever `/proc/locks` lists it, shown by a 1,000-run loop clean — done: PR #930: 0a1cd1388. Cause: the kernel walks its list of locks again at each read of `/proc/locks` from where the last read ended, and `read_to_string` reads it in small first pieces from 32 bytes: a lock released between two reads shifted the walk past the holder's line. Now pieces of 16 KiB, and a holder not found is looked for again (4 times at most). Loop of the test, 1000 runs each, beside three processes that take and release flocks on 200 files (`/proc/locks` about 20 KB): the binary before 0a1cd1388 failed 9, the head none

**Depends on** nothing.
