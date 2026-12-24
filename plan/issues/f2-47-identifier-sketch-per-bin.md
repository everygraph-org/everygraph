---
title: The identifiers checkpoint names a budget close to what the dictionary needs
milestone: F2 · Engine on every machine
labels: type:feature, area:ingest, P1, risk:medium, size:M
---
**Goal.** At the ingest's identifiers checkpoint, the budget named is close to what the dictionary needs, not several times it: for a few long identifiers, for ranges of identifiers and for identifiers read many times.

**Context.** The identifiers checkpoint ({{#f1-39-ingest-holds-what-it-plans}}, PR #744) counts the distinct identifiers with one k-minimum-values sketch (4,096 smallest hashes, with their lengths) and bounds each length bin from what it kept. A bin with few kept keys gets a wide bound, so a rare class of long identifiers is counted far above its size: with 1 in 700 identifiers of 60,000 bytes the named budget is +83 % read twice and +315 % read 16 times over the exact plan (131 MB and 268 MB named against about 58 MB needed); a class at 1.5 % of the identifiers holding most bytes is still counted 1.86–1.97 times. Keys of ordinary lengths pay about +5 % at the median. The review of round 3 found the trigger is any length bin with fewer than about 200 keys kept. The budget named works (a typed refusal, then a build that completes), so this is cost, not correctness.

**Design.** A sketch per length bin (about 72 KiB per worker, proposed in PR #744), or a second pass over the long keys only, so each bin's bound rests on enough kept keys; the plan stays monotone in its inputs and in room.

**Acceptance criteria**
- [ ] On the rare-long families of PR #744's tests (1 in 100 to 1 in 20,000 identifiers of 300 B to 65,536 B, read 2 to 16 times), the budget named at the identifiers checkpoint is within a small stated factor of the smallest budget that completes (a table in the PR)
- [ ] The honest-input tests of PR #744 still complete at the first budget named, with no replan
- [ ] The memory per worker for the sketch is reserved and its cost in the plan stated
- [ ] The budget named at the identifiers checkpoint is exact for ranges of 2 to 96 identifiers: the count read fills the set in a mode where a full table marks itself instead of making its bitmap (260 B a range, 17 MB at the most), so `bytes_holding` is exact; `bytes_at_most` only when the tables themselves are refused (today 2,000,000 identifiers 1,000 apart are told 224 MB, the least is about 65 to 70 MB; review of PR #759) — PR #775 counts a refused set in tables; at the admitted least the ledger holds neither the set nor its tables, so the count needs passes over windows of ranges, or the tables in the plan before the read (from {{#f1-39-ingest-holds-what-it-plans}})
- [ ] `Collected::sure` counts each identifier once, not as often as it is read: a build planned again with many repeated identifiers is told the budget it needs (PR #759) — the count must follow from the input alone: a count per table follows the budget or the threads and moved the named budget by 66 B from run to run (PR #775) (from {{#f1-39-ingest-holds-what-it-plans}})
- [ ] The dictionary records the byte length of its longest key in its header (the header, writer, reader and section table are in everygraph-ingest, the decision in ADR 0008: the ingest lane's, PR #922's lane) (16 zero bytes there today, which readers built before require to be zero: a format decision first, keep version 1 with the reserved bytes' rule relaxed or bump the version), so a plan reads it instead of scanning every key (`Nodes::longest` of the CLI since PR #881 scans them: 88 ms on ptwiki, seconds on a large text graph) (from {{#f2-52-ingest-buffers-reserved}}, 2026-12-24)

**Depends on** {{#f2-41-dictionary-leftovers}}
