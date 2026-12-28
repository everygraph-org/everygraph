# ADR 0024: one visual system, Vernier, for every surface

- **Status:** accepted
- **Open:** #77, contrast and colours checked on the built viewer

## Context

Everygraph shows itself in a map viewer, documents, notebooks, a terminal and figures. Without
one system each of them drifts, and colours chosen by eye fail people who do not see all
colours.

## Decision

One system, Vernier: warm paper and soft black, one ink-blue accent, every number in a
fixed-width font, and the mark of two rings. The values are in `design/system/tokens.css`, and
the rules in `design/system/SPEC.md`. A surface that needs something else changes the rule there.

## Why

- **Contrast is computed, not judged.** Text reaches 4.5:1 on every surface where it is allowed,
  and the borders of controls 3:1.
- **Ten colours are the most that can be told apart.** They differ by ΔE 15 or more in normal
  vision, and by about 7.3 with the two common kinds of colour blindness. So a colour always has
  a label beside it.

## Consequences

- The viewer builds the tokens in, and no surface has a colour of its own.

## What would change it

- A token fails on the built viewer, or people confuse the colours of regions on real maps.
