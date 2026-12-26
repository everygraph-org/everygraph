# ADR 0039 — How a default or an option is chosen when graphs disagree

- **Status:** accepted
- **Decision:** § 4 in [DESIGN.md](../DESIGN.md#4-decisions), row D34
- **Date:** 2026-12-26

## Context

One product serves every graph, and a solution that helps one kind of graph often harms
another. A pull toward outside links makes a small graph clearer and costs neighbours on
com-livejournal (#1047); a gap code makes the links of a social graph smaller and those of
a road network larger (ADR 0040). `CONTRIBUTING.md` said how a constant is supported
(ADR 0030), and not what to do when no constant suits every graph. Without a rule each such
case ends as one more option, which passes the choice to a person who knows less than the
engine does.

## Decision

**When a solution helps one kind of graph and harms another, these are tried in order:**

1. **One solution that is good for both.** It is looked for first.
2. **The engine chooses,** when the gain is large: from a count of the graph, never from the
   name of its family. The run says what it chose.
3. **The smaller harm,** when the choice cannot be known before the work: the solution whose
   worst case loses least; of two equal ones, the simpler.
4. **An option,** only when it changes the meaning of the result or what the result promises,
   or when the user knows something that the engine cannot know: which memory and disk are
   theirs, which column is a weight, whether an answer must repeat to the bit.

An option that serves only to go faster is a defect of the engine: it is filed and not
documented.

**In the viewer** the same rule gives two kinds of setting. One that changes what the
picture means is in the URL, in the caption and in the export: the links (automatic, of the
selection, none), their order (amount or coupling), the measure, the least amount, the
direction. A taste is kept by the browser and never in the caption: the theme, the density,
the size of the text. What is neither is not offered: the curvature of a line, bundles,
opacity, the forces of a layout.

## Evidence

- The options of the command line and of Python (`docs/api-sketch.md` § 5.2) were read
  against rule 4 on 2026-12-26. `--memory`, `--threads` and `--temp-dir` say what the user
  alone knows. `--weight`, `--window`, `--edges`, `--nodes`, `--seed` and the parameters of
  an algorithm change the result. `--fast` gives up a promise, the same answer on every run.
  None serves only to go faster.
- Twenty tools that draw graphs were read for #73 the same day. Most offer settings of
  forces, curvature or bundling. That these confuse more than they help is a judgement: no
  session with users measured it.

## Consequences

- A pull request that adds an option says which part of rule 4 it meets; one that adds a
  choice by the engine names the count and the runs of the validation matrix (ADR 0030).
- A choice by the engine is visible: in the plan, in the run's facts, in the caption.
- ADR 0031 (the planner) and ADR 0032 (the registry) already follow it, and do not change.

## What would change our mind

- A choice that the engine makes from a count, wrong on a family where the user would have
  known better, and more than once: the count is changed first, and only then is an option
  considered.
- Users who ask again for one setting that is not offered, each with a graph that shows why.
