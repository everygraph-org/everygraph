# ADR 0039: how a default or an option is chosen when graphs disagree

- **Status:** accepted

## Context

One product serves every graph, and what helps one kind of graph often harms another. Without a
rule, each such case ends as one more option, which gives the choice to a person who knows less
than the engine.

## Decision

**When a solution helps one kind of graph and harms another, these are tried in order:**

1. **One solution that is good for both.** It is looked for first.
2. **The engine chooses,** when the gain is large: from a count of the graph, never from the
   name of its family. The run says what it chose.
3. **The smaller harm,** when the choice cannot be known before the work: the solution whose
   worst case loses least. Of two equal ones, the simpler.
4. **An option,** only when it changes the meaning of the result or what the result promises, or
   when the user knows something that the engine cannot know: which memory and disk are theirs,
   which column is a weight, if an answer must repeat to the bit.

An option that serves only to go faster is a defect of the engine: it gets an issue, not a line
in the documents.

**In the viewer** the same rule gives two kinds of setting. One that changes what the picture
means is in the address, in the caption and in an export: which links are shown, their order,
their direction, the measure, the least amount. A taste is kept by the browser and is never in
the caption: the theme, the density, the size of the text. What is neither is not offered: the
curve of a line, bundles, opacity, the forces of a layout.

## Why

- The options that exist pass the rule. `--memory`, `--threads` and `--temp-dir` say what only
  the user knows. `--weight`, `--window`, `--edges`, `--nodes`, `--seed` and the parameters of
  an algorithm change the result. `--fast` gives up a promise.
- Most tools that draw graphs offer settings of forces and curves. That these confuse more than
  they help is a judgement: no session with users measured it.

## Consequences

- A pull request that adds an option says which part of rule 4 it meets. One that adds a choice
  by the engine names the count, and the runs of the validation matrix
  ([ADR 0030](0030-validation-matrix.md)).
- A choice by the engine is visible: in the plan, in the facts of the run, in the caption.

## What would change it

- The engine chooses wrong from a count, more than once, where the user would have known better:
  the count is changed first, and only then is an option considered.
- A graph shows a case that neither the engine's choice nor the settings that exist can serve.
