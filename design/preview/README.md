# Design previews — the approved design

Everything here is a **mockup with invented data**. Nothing is a measurement.

The owner approved these previews on 2026-11-25. In every **Choice** the option marked ★
is the decision ([`../DECISIONS.md`](../DECISIONS.md), "All remaining preview choices").
A later row of `DECISIONS.md` wins over this page where the two differ.
[`style/`](style/README.md) is the approved style; the pages of the earlier rounds
(`brand/`, `brand2/`, the unstyled `viewer/`) and every screenshot are on the branch
`design-previews-archive`.

| Preview | What it settles |
|---|---|
| **[0. The chosen style, in detail](style/README.md)** | **the whole look, everywhere it will be used — start here** |
| [1. The map viewer](#1-the-map-viewer) | look, layout and interaction of the product's main screen |
| [2. Visual identity](#2-visual-identity) | mark, colours, type |
| [3. Python API](api.md) | how the code reads, what it prints |
| [4. Command line](cli.md) | messages, estimates, tone |
| [5. Notebook](#5-notebook) | rich output inside Jupyter |
| [6. Other choices](choices.md) | defaults, vocabulary, files, project |
| [7. The text of `explain`](explain.md) | stages, holders, the regime, the refusal's two budgets — approved 2026-12-05; § 10 approved 2026-12-06; § 10.18, a direct read that the budget asks for: for the owner's eye |
| [8. Refusals and ways forward](refusals.md) | eight cases the contract does not draw yet: a run past its plan, a read refused after its plan, the ways of `EVERYGRAPH_MEMORY`, two drives, `info`'s identifiers, a way after a long call, a run that counts twice — approved 2026-12-09, the last decided 2026-12-26 (the ★ forms) |
| [9. Two frictions of the command line](friction.md) | the order of `run bfs`'s arguments, and a process above its budget as the system counts it — approved 2026-12-09 |
| [10. The map from the command line and Python](map.md) | region names, layers, the smallest group of a summary map, what an export prints, `open` without a map, the embed — approved 2026-12-09 (the ★ forms) |
| [11. Viewer states not drawn yet](style/map-states.html) | the focus context for a magnified screen, the map for the keyboard and a screen reader, the states with no map to draw — approved 2026-12-09 (the A forms) |
| [12. The new operations](operations.md) | the parameters and the edges of `distances`, `reach` and `eigenvector`, the rows of `--top N`, five small cases of a plan and a refusal — decided 2026-12-25 (the ★ forms) |
| [13. Two types of node in one table](node-types.md) | the line that says how the nodes were read, the option `--node-types`, how a node of a type is named and shown — decided 2026-12-25 (the ★ forms) |
| [14. What a new user met](first-use.md) | identifiers that start with a zero, two formats that are refused, what is said before a run (an output, a result that is not kept, a file read many times), seven lines with wrong words — decided 2026-12-25 (the ★ forms) |
| [15. The data of a new user](own-data.md) | a column by its position, rows that are not valid, times that are numbers, comments, files that are no table of edges, data in memory in Python, a file of another version — decided 2026-12-26 (the ★ forms) |
| [16. Loops, the size of a node, the smallest graphs](style/small-graphs.html) | a node linked to itself, the largest node, rings that say nothing, graphs of 0, 1 and 2 nodes — approved 2026-12-26 (the A forms) |
| [17. The links of a map](style/links.html) | the decided rule and look (ADR 0040) on real maps: a large map at rest and under the pointer, the hardest view, open regions, a direction, a hub, small and dense graphs, light, print, more contrast — before the code of #73 |

---

## 1. The map viewer

**Try it:** [`style/viewer.html`](style/viewer.html) is the approved viewer, in the
approved style. Clone the repository and open it in a browser. Wheel to zoom, click to
select, `/` to search, and the **Preview options** popover shows the other states. All
states are in the URL, so a view can be bookmarked. The screenshots below are of the
first, unstyled mockup, which had a switch for every alternative.

### First open: it says what it will do before doing it

| Drop a file | Plan | Progress |
|---|---|---|
| ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/01-first-open.webp?raw=true) | ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/02-preflight.webp?raw=true) | ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/03-progress.webp?raw=true) |

> **V1 — the plan card.** ★ As shown: what was detected, what will happen, memory and
> disk against what the machine has, then Start. Alternative: start immediately and
> show the same information while running. The screenshot predates the review of
> 2026-12: the plan no longer predicts a time (`docs/ux-contract.md` P-19); time appears
> only as measured, while and after the work runs. `style/viewer.html` shows the card as
> it is now.

### The map style — the biggest question of taste

| | Dark | Light |
|---|---|---|
| **A · Bubbles** | ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/04-overview-bubbles-dark.webp?raw=true) | ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/06-overview-bubbles-light.webp?raw=true) |
| **B · Cells** | ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/05-overview-cells-dark.webp?raw=true) | ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/07-overview-cells-light.webp?raw=true) |

> **V2 — map style.**
> ★ **Bubbles by default, Cells as a second view.** Bubbles show size exactly, nesting
> shows the hierarchy, and a parent can be clicked in the gaps. They waste space.
> **Cells by default.** They fill the screen and look like a real map (the light version
> is the most attractive image here), but area is only approximate, a map-like view
> invites readers to apply the rules of real maps, and deep inside one region everything
> is one hue. (The reason first given here, that a shared border reads as "related", is
> not supported: the one test found was not significant, on two trials; r10-users M2.)
> **Only one of the two**, to halve the work.

> **V3 — default theme.** ★ Dark for the viewer, light for exported images. Or: follow
> the operating system. Or: light everywhere.

> **V4 — colour of regions.** ★ **A hue family per top-level region**, from
> `regions.parent`: everything inside a top-level region keeps its hue, lighter or darker
> with depth, so the same hue means "inside the same top-level region". Nine hues are
> reused only by regions that do not touch; names and borders carry identity; aggregates
> are grey. Readers take the same colour to mean "related" (one study of 2006, 48 people:
> 6.8 on a 9-point scale). Decided on 2026-11-30 after the design review
> (`design/DECISIONS.md`); `style/data.html` § 2 measures it.

### Zooming in, selecting, inspecting

| A region and its numbers | One address and its real links |
|---|---|
| ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/08-region-selection.webp?raw=true) | ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/09-node-connections.webp?raw=true) |

> **V5 — the panel.** ★ As shown: what kind of thing it is, exact counts, ranked strongest
> connections with exact weights, then actions. Tell me what you would want first that is
> not there (for an address: balance over time? labels? first and last activity?).

> **V6 — labels on the map.** ★ Names with counts; unnamed regions show the count only.
> Alternative: names only ([screenshot](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/21-labels-names-only.webp?raw=true)).
> Note: real graphs will have far fewer readable names than this mockup.

> **V7 — density.** ★ [Comfortable](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/20b-density-comfortable.webp?raw=true) by default,
> [compact](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/20-density-compact.webp?raw=true) as a preference.

### Links — when to draw them

| Only for the selection | Strongest always | Bundled along the hierarchy |
|---|---|---|
| ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/17-links-on-selection.webp?raw=true) | ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/18-links-strongest.webp?raw=true) | ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/19-links-bundled.webp?raw=true) |

> **V8 — links.** ★ **Only for the selection** by default, with exact numbers beside
> them; "strongest always" as an optional layer; drop "bundled" (it is the fog the lab
> warned about). Alternative: strongest links always on. *Replaced on 2026-12-26: links at
> every zoom, by the room on the screen (ADR 0040).*

### Regions that are not communities

| A subdivision made for readability | Many small communities shown as one |
|---|---|
| ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/22-subdivision.webp?raw=true) | ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/23-aggregate.webp?raw=true) |

> **V9 — honesty about artefacts.** ★ As shown: hatched and labelled differently, so the
> map never presents its own bookkeeping as a finding. Alternative: hide the distinction
> for a cleaner picture.

### Search, paths, time

| Search and fly to | Path through a hub | Same path, avoiding hubs |
|---|---|---|
| ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/10b-search-address.webp?raw=true) | ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/11-path-through-hub.webp?raw=true) | ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/12-path-avoiding-hubs.webp?raw=true) |

| A time window | Colour by a label | Share |
|---|---|---|
| ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/13-time-window.webp?raw=true) | ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/14-colour-by-label.webp?raw=true) | ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/15-share-dialog.webp?raw=true) |

> **V10 — "avoid hubs" in paths.** ★ Off by default with a visible toggle. Alternative:
> on by default (paths through an exchange are rarely the interesting ones).

> **V11 — time.** ★ A strip that opens on demand; the layout stays fixed and numbers
> change. Alternative: always visible when the graph has timestamps.

### What am I looking at

![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/16-about-this-map.webp?raw=true)

> **V12 — the caption strip at the bottom of every view** ("182 of 280 sub-regions on
> screen · no links drawn until you select something · distance is not a measurement").
> It also says what position means at the level on screen: inside a parent, regions that
> exchange more tend to sit closer; between top-level regions, position means nothing
> (DESIGN D17).
> ★ Always visible, and always included in exported images. Alternative: shown on demand.

**What is faked and will be hard for real** (so the mockup does not promise too much):
readable names for every region; smooth label placement at 10⁵ regions; Cells derived
from a real layout; links to distant parts of the graph; counts that change with the time
window; path search with alternatives. Each is noted in issue #119.

---

## 2. Visual identity

Round 1 offered three directions. **Decided: the system of B with the mark of A.**

![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/b-01-identity-overview.webp?raw=true)

### Round 2 — five systems descended from "B's system + A's mark"

![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-01-systems-overview.webp?raw=true)

Each system is shown applied where it will live: a landing page, a terminal, a notebook
error card and the viewer around a map. These are the images to judge by.

| System | In context | Other theme | Everything |
|---|---|---|---|
| **1 · Datum** — B unchanged, the reference | [light](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-21-system-1-context.webp?raw=true) | [dark](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-31-system-1-dark.webp?raw=true) | [full](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-11-system-1.webp?raw=true) |
| **2 · Vernier** — a calmer instrument: warm paper, ink-blue accent, soft corners | [light](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-22-system-2-context.webp?raw=true) | [dark](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-32-system-2-dark.webp?raw=true) | [full](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-12-system-2.webp?raw=true) |
| **3 · Blueprint** — dark-first drafting sheet: ink blue, cyan lines, one yellow highlight | [dark](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-23-system-3-context.webp?raw=true) | [light](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-33-system-3-light.webp?raw=true) | [full](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-13-system-3.webp?raw=true) |
| **4 · Survey** — hairlines, a serif for headlines, muted sea blue | [light](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-24-system-4-context.webp?raw=true) | [dark](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-34-system-4-dark.webp?raw=true) | [full](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-14-system-4.webp?raw=true) |
| **5 · Plate** — black on white, colour only for data | [light](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-25-system-5-context.webp?raw=true) | [dark](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-35-system-5-dark.webp?raw=true) | [full](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-15-system-5.webp?raw=true) |

**Vernier, applied**

![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-22-system-2-context.webp?raw=true)

**Blueprint, applied**

![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/c-23-system-3-context.webp?raw=true)

What was measured: in Datum the orange accent is too close to the error red and, for some
colour-blind users, to the warning amber; the other systems fix this. Every data palette
keeps its ten colours apart under simulated protanopia and deuteranopia, none by a wide
margin; that is a measured floor, not a claim to be colour-blind safe. Heavy versions of the mark read as a target or an eye; thin and medium
weights read as nested contours.

> **I0 — which system?**
> ★ **Vernier**: keeps the instrument feel, fixes the measured colour problem, works in
> light and dark, and the dark map sits well in it.
> **Blueprint**: the most distinctive and the best home for the map, but it is dark-first
> and weakest on white (notebooks, papers).
> **A hybrid**: Vernier for documentation and notebooks, Blueprint's dark sheet for the
> viewer. **Survey**, **Datum unchanged**.

> **I0b — the mark.** ★ Two rings and a dot at medium weight ("Nest"), and the same
> inside a square for small sizes and icons ("Seal"). Alternative: three rings
> ("Strata"), which closes up below 32 px.

> **I0c — numbers.** ★ Monospace for every number (the instrument look you liked in B).
> Alternative: monospace only in tables and code.

> **I0d — fonts.** ★ Ship one open-licence family so it looks the same everywhere (Inter
> with JetBrains Mono, or IBM Plex Sans with Plex Mono). Alternative: whatever fonts the
> reader's system has, accepting differences.

> **I0e — "Plate" (black and white, colour only for data) as the style of exported
> figures**, whichever system wins? ★ Yes.

The landing page in the three round-1 directions:
[A](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/b-05-landing-A.webp?raw=true) · [B](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/b-06-landing-B.webp?raw=true) ·
[C](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/b-07-landing-C.webp?raw=true) · [B, second headline](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/b-08-landing-headline2.webp?raw=true)

> **I1 — headline.** ★ "Every graph, every size, every machine." Alternative: "Open the
> whole graph. See all of it."

> **I2 — numbers on the front page.** ★ None until the released software is measured;
> the mockup's dashed "lab prototype" boxes are placeholders. Alternative: show lab
> numbers with that label.

> **I3 — "When to use something else".** ★ Keep it and name the tools (Gephi, Neo4j,
> DuckDB…). Alternative: describe categories without names.

---

## 5. Notebook

| Styled cards | Plain text |
|---|---|
| ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/b-09-notebook-html.webp?raw=true) | ![](https://github.com/everygraph-org/everygraph/blob/design-previews-archive/design/preview/screens/b-10-notebook-text.webp?raw=true) |

> **N1 — rich output.** ★ Styled cards in notebooks, the same content as plain text in a
> terminal. Alternative: plain text everywhere. In 0.1 a map opens in the browser with
> `g.map().show()`; the map as a notebook widget comes in 0.2.

> **N2 — errors.** ★ The explanation first, the Python traceback folded away. Alternative:
> always show the traceback.

> **N3 — whose words.** ★ The user's ("addresses", "transfers", taken from the column
> names) in summaries, "nodes" and "edges" in the API. Alternative: always nodes/edges.

Note: some function names in the notebook and landing images were invented by the
mockup and differ from [`api.md`](api.md); the reference for names is now
[`docs/api-sketch.md`](../../docs/api-sketch.md). The notebook also shows communities
computed with the graph on disk; the lab has since done this (`docs/FINDINGS.md`
§ M1-02).

Screenshots for these pages live on the branch `design-previews-archive` (they are
linked from here by URL) so that `dev` stays small.
