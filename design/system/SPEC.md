# The rules of the design system

`tokens.css` has the values. This file has what a value cannot say: when to use it, and why.
The pages in [`pages/`](pages/index.html) show each rule. When a page and this file differ,
this file is right and the page has a defect.

What a surface *says* has other owners: `docs/ux-contract.md` the words of the command line
and of Python, `docs/api-sketch.md` the names, `docs/spec/egmap.md` § 3 which parts of a map
are drawn at which zoom, and [`design/DECISIONS.md`](../DECISIONS.md) how the map behaves.

A rule with an issue number is designed and not used yet: that issue builds it.

## Character

A calm measuring instrument: a thing that you trust a number from. Warm paper, soft black,
one ink-blue accent, hairlines in place of boxes, almost no shadow, no gradient, and no
decoration that is not data. It is friendly by plain words and space, not by colour or round
shapes.

## The name

| Where | Form |
|---|---|
| Text, headings, titles | **Everygraph**: capital E, one word. Never EveryGraph, Every Graph, everyGraph, EVERYGRAPH |
| The wordmark | **everygraph**: lowercase, "every" in weight 400, "graph" in 600, no space |
| All that is typed: package, import, command, crates, repository, addresses | `everygraph`, lowercase: `pip install everygraph`, `everygraph-core`, `@everygraph/viewer` |
| The Python alias | `eg`, in code only; never "EG" in text |
| The files | `.eg`, a graph; `.egmap`, a map; lowercase |
| The parts of the product | plain nouns after the name: "the Everygraph viewer", "an Everygraph map". No part has a name of its own |

## The mark

- **The Nest** is two rings that are not concentric, and a dot: a region, a region in it, a
  node. In a box of 32 units: the outer ring at (16, 16) with radius 13, the inner ring at
  (18.5, 18) with radius 7, the dot at (20, 19.2) with radius 2.6. The rings are 2.4 thick, in
  the text colour. A thinner ring looks weak, a thicker one looks like a target. The dot has
  the accent.
- **The Seal** is the Nest cut out of a filled square, with corners of 3/32 of its side: for
  24 px and below, for a favicon, an avatar, an app icon. Its geometry is 87.5 % of the Nest.
- **The small Seal,** at 16 px and below, has one ring and the dot, both 3.6 units: the full
  drawing turns grey at that size.
- **Clear space:** the radius of the outer ring, on each side. **Smallest size:** the Nest
  20 px, the Seal 12 px.
- **In one colour:** the rings and the dot in the same ink.
- **Never:** turn it, add a third ring, give the rings the accent, put the dot outside the
  inner ring, add an effect.

`tools/build.py` has the geometry and writes `mark/`. The favicon is one SVG that follows
the theme of the system. The wordmark as outlines, its two lockups and the app icon are
#1064.

## Type

- **Inter** for all that is read. **JetBrains Mono** for each number, code, identifier, file
  name and key. Both come with the product, so that a map and a page look the same on every
  machine.
- Numbers are tabular, so that columns align. Monospace has no ligatures: `--`, `->` and `>=`
  stay as they are typed.
- Sentence case everywhere: buttons, headings, labels, menus. No capitals; the small line
  above a heading is no exception.
- The interface is 14 px. Long text is 16 px in a column of 720 px. The smallest text is
  12 px. A heading has weight 600, and tight tracking from 24 px up. Running text has two
  weights, 400 and 500 or 600.
- **A number and its unit:** the digits in monospace, a narrow no-break space (U+202F), the
  unit in the text face: `9.3 GB`. In a table the unit is in the header, in the text face.
- An exact number has thousands separators (`1,830,397,917`). A rounded one is for running
  text only, with "about".

## Colour

- **The accent means "you can press this" or "this is selected".** It is never a decoration
  and never a status.
- **A status** (ok, warn, err, info) always has an icon or a word. Colour never carries a
  meaning alone.
- **Data colours belong to data.** The interface never uses one, and no data colour equals
  the accent or a status colour. Code has its own colours for the same reason.
- **Two themes,** each complete. The map is dark by default in the viewer. The rest follows
  the theme around it.
- **Contrast is measured.** Text has 4.5:1 on each surface where it may stand; the border of a
  control and an outline on the map have 3:1. `tools/measure.mjs` checks each pair, and
  `pages/foundations.html` shows the table.

### The data palette

Ten colours, `--d1` to `--d10`, the last one a neutral. In each theme the closest pair keeps
ΔE 15 for normal vision, and 6 for protanopia and for deuteranopia (it has 7.3). A pair
between 6 and 8 is allowed only with a second cue, so the ten always come with labels. A data
colour keeps ΔE 10 from the accent in the light theme and 8 in the dark one. From a status
colour it only differs (ΔE 2), because a status has an icon or a word.

The palette *passes simulated floors of colour-vision deficiency*. Never say "safe for
colour-blind people": a simulation is not a person.

A sequence (`--s1` to `--s7`) has equal steps of lightness. A diverging scale (`--v1` to
`--v7`) has a neutral middle and equal arms. A legend shows the classes as blocks, never as a
smooth gradient: a reader cannot find a value in a gradient.

**On the map a number has one of five steps** (`--m1` to `--m5`), the least one nearest to the canvas.
Each has 3:1 on the canvas and on paper, since a node is a mark of a few pixels, and two that follow
keep ΔE 8 for every simulated reader. The seven of the other sequence begin at 1.3:1, which a chart
can have beside its axis and a node cannot.

A palette chosen by eye was tried: two of its pairs looked the same to colour-blind readers,
and one colour was the accent. So a new palette comes from `tools/search-palette.mjs` and
passes `tools/measure.mjs`.

## Components

`pages/components.html` shows each one with its states.

- A control is 32 px high (28 small, 40 large), with corners of 3 px and a border of 1 px.
  The density is that of a tool, not of a marketing page.
- One primary button in a view. An action that destroys has the outline of the error colour,
  and asks in words.
- The focus is always visible: 2 px of accent, 2 px away.
- Only what floats has a shadow: a popover, a dialog, a menu, a toast.
- A bar of progress is ink, not accent: nobody presses it.
- **A selection has two forms, on purpose.** In a list or a table it is the soft accent. On
  the map it is a double ring in ink, because there each hue is data.
- Each component has its empty, loading and failed state, and "cut short" where a result can
  be. A result that was cut says so in its place.

## Motion

120 ms for a pointer or a press, 190 ms for a panel, a fade and a name on the map, 320 ms for
a flight across the map. One curve, `--ease`. Nothing bounces. For who asks for less motion
each change is at once.

## Words

- Plain, exact, unhurried. Say what happened, why, with the arithmetic when there is one, and
  what to do next. No exclamation mark, no "oops", no "simply", no praise of the product.
- An error is one sentence of what, one of why, then the ways out, ready to copy. The
  traceback comes after, folded where that is possible.
- A summary uses the nouns of the user's columns (addresses, transfers) when it knows them.
  The names of the API are "nodes" and "edges".
- **"Budget" means memory and nothing else.** A limit of a walk is `limit=` or `timeout=`.
- "Community" is what community detection finds. **The reader of a map finds "group"** for each
  circle that holds nodes, "link" for what joins two nodes, in every count too, and "joined" for
  what it does. "Region" and "edge" are words of the format, of the code, of the API and of these
  documents: on a road network a region would be a place. A sum has the name of its column.
- **"Links" are always the joined pairs of nodes,** each once however often it is in the data, in
  the bar, the panel and the line under the map. Where the main measure of a map is how often, its
  amounts are "events": a link that is in the data five times is one link with five events. A
  sentence about links that is counted by another measure says by which: "82 % of the links stay
  inside a group, by minutes". Where a part of the measure is no share, since some of it is or may
  be below 0 or all of it is 0, the parts, the bars and the numbers beside them are of the links.

## The map

`docs/spec/egmap.md` § 3 has the rules that a program computes: from which zoom each thing
shows, the labels, the lines with their width and ink. This section has the look and its
reasons. `pages/data.html` shows it.

### Circles in circles

A region is a circle, and what it holds is inside it. Its area is the number of its nodes.
Circles show a size exactly and the nesting at a glance, and a parent can be pressed in the
gaps. The canvas is dark, the light one is for a light page and for paper.

*Not taken:* cells that share borders. They fill the screen, but their area is only near the
truth, and a picture like a country map makes people apply the rules of country maps.

### Outlines

| What | Outline |
|---|---|
| a region of the top level | 2 px |
| a region inside it | 1.5 px |
| an aggregate, a community whose nodes show, any circle under 9 px of radius | 1 px |
| a subdivision, from 9 px of radius | dashed, 4 on, 3 off |
| a subdivision under 9 px | whole, 1 px, with 4/7 of the ink |

One width for all would make each border look strong. Each outline has 3:1 on the canvas. A
small dashed circle has three to eight dashes, and thousands of them are noise: whole, with
the ink that the dashes would have, it is quiet and still no community.

A community always has its outline. A subdivision is there to keep a large region readable,
not to say that a group exists. So its outline goes when its nodes are drawn and its last
band has given way to links, and comes back under the pointer. A region of one node, or of
the whole graph, has none once its nodes are drawn: it would say nothing.

### Four kinds of area

A reader must always tell apart what was found and what was made for the picture:

- **a community or a group:** a whole outline;
- **a subdivision,** made to show what is inside: a dashed outline;
- **an aggregate,** many small regions shown as one, or the nodes with no edge: grey, hatched
  at 45°;
- **a weak split** (#78): its parts have a dashed outline over half the tint. When its parts
  are not drawn yet, a dashed line of 1 px stands 5 px inside its outline. The caption and the
  panel say it. A dash is the usual sign of "uncertain"; the lighter fill tells it from a
  subdivision. Dots were not readable on small circles. Today the caption and the panel say it,
  and no map has the numbers yet (#456).

### Fill

A region has 12 % of its colour while it is the last one drawn, 5 % while what it holds is
shown, and none when it covers the view: nested tints would colour the canvas.

### Region colours

- **A hue for each region of the top level, kept by all that is inside it.** People read the
  same colour as "related", so it has to be true.
- The name, the outline and the count say which region it is; the hue does not. An aggregate
  is grey, and so is what has no group: colour does not name what has no name.
- **Nine hues, `--d1` to `--d9`, so that two regions that touch do not look alike:** a colouring
  of the regions that touch, the most bound one first. It keeps the closest touching pair as far
  apart as it can, for the reader and the theme that part it worst, by ΔE 15 for normal vision and
  8 under each simulated deficiency where the map allows it. Two touch when less than the
  radius of the smaller one is between them: no third one of half its size has room there.
  That nine are enough is measured on five real maps and on random ones, not proved (ADR 0043).
  `pages/assets/region-family.js` is the reference; the builder writes its choice in the map
  (`docs/spec/egmap.md` § 3.2).
- **A region inside has the hue of its top region,** 7 % nearer to the dark canvas at each depth,
  at most 26 %, always with 3:1. On the light canvas the hues have no room for that. A hue that
  moved a little for each sibling would come near to that of a region beside it.

### Lines

- **Width is the amount,** on one scale for the whole map. **Ink is the strength inside the
  region.** With one grey for all, nobody saw which bands are strong nor where they end.
- A band has a halo of 1.5 px of the canvas. It passes under the discs that it only crosses,
  with a quarter of its ink there. The stronger band lies above.
- **At rest a band has nothing at its ends.** It says that two groups are joined, and how much.
  With a hundred of them the ends were all that one saw. A line between two nodes always has its
  ends.
- Under the pointer and in a selection a band from 2.5 px on ends in a dot. On a graph with
  directions an arrowhead takes the place of the dot, on each line between two nodes too: at the end
  that receives more, or at both ends when the smaller amount is at least half of the larger.
- **Under the pointer and in a selection** the lines of that thing are lit: they start at the
  ink that has 3:1 on the canvas (37 % on the dark one, 50 % on the light one). The other
  lines keep 30 % of theirs. With `prefers-contrast: more` each line starts at that ink.
- A weak line at rest is under 3:1 on purpose: its amount is also under the pointer, in the
  selection and in the panel.
- A node linked to itself has a small ring beside it.
- A path (#74) is a dashed line with arrowheads and numbered points.

### Names

- Inter 600 at 12 px, the count in monospace, a halo of the canvas around both. Fewer names, all
  readable: no text on the map is smaller.
- **One name for each region.** While what it holds is not drawn, the name is in the middle, with
  the count below. Then, from a radius of 60 px on, the two stand in one line on the highest point
  of the outline, 8 px from each other, or, where that has no room, inside at the top. A smaller
  circle keeps its name in the middle.
- **Behind a name is a box of the canvas:** it covers 80 % inside the region, where one still sees
  what is below, and all on the outline, which opens for the name. The name of a node below its
  disc has its halo alone. So each name and count has 4.5:1 over every hue.
- The size of a name never says anything. People read a large name as an important one.
- A name comes, goes or moves in 190 ms, in time and not by the zoom: a name that fades with
  the zoom is grey at rest. A picture has its names whole.

### Selection and pointer

Two rings of ink, 3 px and 7 px outside the outline: no hue, because each hue is data. Under
the pointer, one ring of 1 px, 2 px outside.

### The caption

A strip of one line under each map, always of the same height. It starts with "Distance is
not a measurement". What else it says is in `design/DECISIONS.md`, "The caption". An exported
picture has the whole caption.

## Terminal

`docs/ux-contract.md` § 2 owns the streams, the symbols, the grid and the six styles.
`pages/terminal.html` shows them. The reasons of the look:

- Everything reads without colour and without Unicode; both only help.
- The next command is bold, not blue: the blue of a usual dark terminal has 2.2:1.
- The background is the person's. So the product uses the named colours of the terminal,
  and never a colour of `tokens.css`.

## Notebook

Cards for each object, with the facts and the order of its text form (#76).
`pages/notebook.html` shows them. A card has one hairline, corners of 6 px, no shadow, and is
at most 800 px wide; only the map takes the whole width. It follows the theme of the notebook,
never that of the system. The canvas of the map stays dark. The traceback is folded.

## Figures and exported pages

`pages/export.html` shows them. #1062 makes the figures, #75 the shared page and its image. The
embed is the viewer in another page.

- **A figure** has white paper, black ink (`--print-paper`, `--print-ink`) and data colours.
  No control, no accent. The caption and a scale of counts are inside it, because a figure is
  copied without its page.
- The lines have the widths of the screen, and an ink of 35 to 100 % of black: a thin pale
  line may not print.
- At 85 mm a region has a letter, and a key gives its name and count. The smallest type is
  6 pt, the thinnest line 0.375 pt.
- Everything with a meaning survives a grey printer.
- **A chart** has one measure and one axis. A series has the colour of its region, its own
  line style and marker, and its label at the end of the line. The exact table comes with it.
- **An embed** has a hairline frame, a title bar and the caption. **A shared page** opens with
  "About this map".

## The site and the README

`pages/web.html` shows the site (#1064) and the documentation (#99).

- The headline is "Every graph, every size, every machine."
- **No number of performance on the site or in the README** until the released software is
  measured. A marked empty place is better than a number that nobody can reproduce. The
  measured results of today are in `bench/results/README.md`, with their machine.
- "When to use something else" is a part of the front page, as large as the promises.
- The README has four badges: the checks, the licence, the oldest Rust, the status. Who
  arrives asks first whether it builds. Only the first has a colour, because it says pass or
  fail.
- The social card has the mark, the headline, one sentence and a piece of a map with no
  counts: a card travels without its context, and those counts are invented.
