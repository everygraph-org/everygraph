# Design decisions

The rules in force about what a person sees and types, by topic. Each rule has its reason. Most
rules live in the document that owns their subject, and are not here:

| Subject | Owner |
|---|---|
| The look: colours, type, marks, components, the map, the voice | [`system/SPEC.md`](system/SPEC.md) |
| Names of commands, options, methods and columns; the API; the selection model (§ 3.8) | `docs/api-sketch.md` |
| Texts of plans, progress, results, warnings and errors; the events | `docs/ux-contract.md` |
| What a graph is, and how a table becomes one | `docs/spec/graph-semantics.md` |
| What a map file holds, and what is drawn at which zoom | `docs/spec/egmap.md` |
| What the engine promises, and why it is built so | `docs/DESIGN.md`, `docs/adr/` |
| Ideas for what is not built | [`preview/`](preview/README.md) |

This document has the rest: how the map behaves, how the product is checked and what is not
planned.

**To change a rule, change its text here,** with the reason and what was not taken in a line. The
headings do not change: issues and code cite them. When the owner of a subject takes a rule,
it leaves this document in the same pull request. The history is in git.

---

# The map

What a line below calls "built" is in the viewer of this repository. The rest names its issue.

## What a position means

**Inside a region, regions that exchange more tend to sit closer. Between the regions of the top
level a position means nothing.** The map says it at each level, and its first words are always
"Distance is not a measurement". People read near as related by default, and the layout puts
the top regions about as far apart as random pairs.

The size of a region is the number of its nodes. The size of a name says nothing.

## Small graphs

A small graph is the first thing that a new user sees.

- **Circles in circles at every size, with no second method for small graphs.** Four local rules
  make the places serve the links (ADR 0017): more room between the circles; a group
  turned toward its links; a node drawn toward the links that leave; nodes with the same
  neighbours laid out as one. And a region with no groups is not cut into parts. On 18 small
  graphs the crossings are 0.31 of those before, and two force layouts (Fruchterman-Reingold) give
  0.45 and 1.00. The price: on some graphs the nodes cover less area, up to 61 % less on a
  caterpillar.
- **A node is at most 14 px in radius,** at the centre of its place. At full size the nodes of a
  small graph would cover its links.
- **Nodes with no edge share one grey hatched area,** with their count.
- **A graph with no node has a map:** it opens and says "This graph has no nodes." Every other
  operation on such a graph gives its usual result too.

## The page of the map

Built.

A person who opens the map of a graph that they do not know asks three things: what is this, where
am I, and what do I look at. The page answers them before any click.

- **One bar at the top:** the name of the map and its counts, the way from the whole map to where
  one is, and what changes the picture: the links (automatic, of the selection, none; also in the
  address, `#links=selection`), the search, the colour, and the button that saves a figure. Each
  step of the way flies there and leaves the selection as it is.
- **The view decides where one is, not the selection:** in each group that holds the middle of the
  view and fills at least 0.4 of its shorter side. Who sees the whole map is on the whole map,
  even when one group fills most of it. A long way keeps its first and its last two steps. A group
  often has the main node of the one around it: then the way gives its size in place of the same
  name. A step whose name is not read yet is `…` and goes to its group; no step of the view before
  stays. A summary has the way and the groups too.
- **A group that has a number or a hash for a name is `Group of 376496`** in the way and at the
  top of its panel: alone, the number reads as a node or as an amount. A name that people wrote
  stands as it is: `Whole map › Brasil`. In a list of groups the heading says it, and on the map
  the circle.
- **One panel, always at the same place,** open from the start on a map wider than 720 px. It has
  one content for each thing that one looks at: the whole map, a group, a node, a link (#1061). Each
  starts with a sentence in plain words and goes on with the numbers.
- **Who closes the panel finds it closed** until they open it again. On a map of at most 720 px it
  lies over the map and opens by its button alone, which stands at the end of the caption's row: on
  the map it would hide a marker of the border. Opened by a selection it comes 0.4 s later, since at
  the first click of a double click it would move the map under the second.
- **With nothing selected** the panel says how much of the links stays inside the groups and lists
  the largest groups. Each row flies there. A list is the way in for who cannot read circles.
- **After a key the keyboard is at the heading of what came,** not on nothing and not on a button
  that it did not choose.
- **Three buttons in the bar: nearer, further, the whole graph.** On the map they would hide a name
  or a marker of the border.
- **A view at rest with no node and no centre of a group says "Nothing here"** and offers one way: the
  innermost group around it, or the whole map. It goes when something comes into view.
- **The panel says once how to read a line,** at the end of its first content: the width is the
  amount, on one scale for the whole map, and the ink the strength inside its group.
- **A group has no glyph on the map.** A meter of the links kept inside and a tick toward the
  strongest partner were designed: the room of a name in the file has no place for them, and nobody
  reads a share from a mark of 12 px. The panel says the share with a bar, and the partner is the
  first row of "Joined most to".
- **What the map does not draw is in the panel of the group around it,** with its count and "not
  drawn": a group that fills the one around it, or a circle of small groups inside another. To
  select it draws its rings. The way has it while it, or something in it, is selected: always, a
  chain of groups of almost one size would hide where one is.
- **How much is inside and how much is between** are amounts that add up to the whole, and each
  share is that of the amount beside it. The links in the circle of the small groups are apart:
  some of them join two groups, so they are not inside one.
- **The pairs of groups are listed by what is between them:** the number, the bar and the order
  are one measure, and the title is that measure. The circle of the small groups is not one group,
  so it is in no pair. Not taken: the order by coupling, what joins the two over the number
  expected at random with the same degrees. Groups that were found have fewer links between them
  than that, so no plain sentence such as "9 times more than by chance" is true, and beside the
  links the list looked out of order. Counted on the maps of web-google and roadNet-CA from the
  arrays of the file, as `links · 2 · all links / (degrees of one · degrees of the other)`: at
  most 0.026 and 0.071 of all 1,124 and 144 pairs of groups, and 0.026 and 0.060 for the first one
  of each list.
- **One name for each group,** that of its first main node. While what the circle holds is not
  drawn, the name is in the middle with the count below: `54,831 nodes` where there is room, since
  many names are numbers too, else `54,831`. When it is drawn and the circle has a radius of 60
  px, the two stand on the outline, at the top, in one line. Where a label there would meet
  another one or cover a node beside the group, it stands inside, at the top, or stays in the
  middle. Three names inside the circle covered what a person wanted to see.
- **A group without a name says `48,391 nodes`,** always with the word: `48,391` alone would read as
  the name of a node. The panel says once whose
  name a group has.
- **At rest a line between two groups has no arrowhead and no dot.** It says that they are joined,
  and how much. Which way is said of what one looks at. On a real map the ends of a hundred bands
  were the first thing that one saw, and nobody could follow them.
- **The reader finds one word, "group".** "Region" is the word of the format and of the code: on a
  road network it would be a place on the ground. In the same way it finds "links", and never edges.
  A test looks for the other words in what the page can say. No key of a path and no multiple of chance is on
  the page.
- **A circle of many small groups is counted by what it holds,** and says so: `2,731 small groups`
  over its nodes, or `2,731` over `groups` where there is less room. On one line the short form was
  as wide as the circle, which then said nothing at the first view of web-google.
- **What nobody computed is said, not guessed.** The first sentence of the panel ends with `The
  strength of the groups and of their splits was not computed.` until the numbers are there
  (#456). With them it says of the whole map, and of a group, whether its split is weak and how
  many bits describe the links with it and without. The caption says how many groups on the screen
  have a weak split.

## The selection

`docs/api-sketch.md` § 3.8 has the model: a selection is a list of clauses joined by "or". In the
viewer:

- **A click selects a region or a node; a click beside everything takes the selection away.** Its
  lines stay while the pointer moves, which then only puts a ring around what is under it. If the
  lines of the pointer took their place, a line would go as soon as one moved to its end.
- A double click goes nearer and leaves the selection as it was.
- A name drawn beside its region selects the region.
- **What is selected and lies outside the view has a marker on the border.**
- **What opens beside the map does not move what was in view:** the view is scaled into the free
  area. The view never jumps by itself: the hand keeps the control.
- **Shift+click adds a group or a node, or takes it away;** on empty space it does nothing. On the map
  Shift+Enter does the same with what has the focus.
- **The panel says the selection in words and counts it as one set of nodes:** what is in two clauses
  counts once. Each clause is a button that flies there, and has its own button to remove it, 24 px
  wide. What it is joined to is said of one thing alone, and the panel says so.
- An amount that the file cannot give exactly is not said, with the reason. It is never estimated.
- **Each change of the selection and each flight is one entry of the browser's history,** so Back
  undoes it. A pan, a zoom and a double click replace the current entry.
- **"Select the group around it" takes the next larger group,** and the sentence says where it began:
  "The group of X, 2 levels above node Y". Beside it "Show what is around it" and "Show what is
  beside it" move the view alone: a button says what it does. "More like this" was not taken: it
  promises likeness, and a larger group is not like a node.
- **Several are "2 groups" or "1 group and 3 nodes", and the sentence joins them by "and":** "The group
  of X and the group of Y". A person picked one and the other, while "or" is a word of a filter,
  which the address and Python keep. What keeps the common nodes alone says so in other words: "The
  group of X; of these, only those in the group of Y". What takes nodes away is "without".
- **A touch screen has all that a pointer has.** One finger moves, two zoom, a tap selects. What is
  selected has the tag that is under a pointer, and the panel has its links. Nothing is only under
  the pointer.

## The search

Built.

- **A field in the bar, and `/` from the map.** On a map of at most 1,120 px it is a lens, and opens
  over the bar. A map that has no name to search has no field: one that says "not found" of
  a name that stands on the map would be false.
- **It finds a group by a name that a user gave it, drawn or not, and a node by its identifier,**
  where the map file has the index of them. A group that has the name of its main node is found with that node. It asks each of the two
  for its hits and its total, and knows nothing else of them.
- **The same name comes first, then the names that begin so, then those that have it inside;** of
  equals the larger group. Upper and lower case are one. A node that gives its group a name says so:
  who looks for the group finds it there.
- **A node comes first as it is written.** The index has the identifiers by their bytes, so the same
  letters in lower case, in upper case and with a first capital come after it. The total counts them
  too, also where the list has no room for them. What only stands inside an identifier is not found:
  that would read all of them.
- **A space at an end of the text counts for a node** as long as an identifier has it there, and is left
  out where none has. A group is found without it.
- **Where the nodes cannot be read, the groups are still there,** and the sentence for it is beside
  them: a search that failed for one of the two has not failed for the other.
- **An identifier of more than 1,024 bytes ends with "…",** and is never the first as the same name:
  the map has no more of it, and another one may begin alike.
- **A hit says where it is and how large the group is that it opens,** so that two of one name are
  told apart before one goes there.
- **Eight rows and the exact total:** "Showing 8 of 214. More letters show fewer." No button for more:
  to type on is faster than to read a list.
- **The first hit is chosen already.** Enter selects it, flies there and gives the keyboard to the map.
  Shift+Enter adds it and leaves the field open for the next one. Esc goes back to the map.
- **No hit is a sentence that says what was searched.** An empty list reads as a fault.

## The colour

Built. `system/SPEC.md` has the colours.

- **One choice in the bar: the groups, a level below, or a layer of the file.** It changes what the
  picture means, so it is in the address, the caption and a figure. Light or dark is a taste, and is
  in none of them.
- **By a level, the groups of that level have the hues,** and all in one keeps its hue. No two that
  touch inside one group look alike. What is above the level is grey, and a group that is not split
  further keeps the hue that it has among its siblings. Inside one large group the colour of the top
  says nothing.
- **A node has the colour of its value, and a circle that of its nodes:** the mean of the numbers, or
  the kind of most of them. Not the sum: the size of the circle says already how many they are.
- **Numbers have at most five steps,** made of whole bins of the file, each with about as many nodes
  as the others. Steps of one width would put nearly all nodes of a skewed measure in the first one,
  and more than five would not all be seen on the canvas and told apart.
- **Nine kinds have a hue, those with the most nodes, and the others share the grey.** What has no
  value is hollow: grey would read as a kind.
- **The key is a part of the panel, and counts what one looks at:** the whole map, or what is selected.
  Not a card over the map, which would hide names and markers. Of a layer it is the first part: its
  counts are what one asked for. Of numbers it says the step that most nodes are in, beside the mean:
  the mean of a few large values and many small ones is that of no node.
- **The tag under the pointer says the value** while the map has the colour of a layer.

## The connections

Which lines the map draws is ADR 0040. In the panel, for what is selected:

- The total, each way in a graph with directions, and what it is joined to most: ten, then twenty
  more at a time. Each row goes there.
- **What no list of the file names is said and counted** (`not listed`): a sum that is short with
  nothing said would be a wrong one. A node with more than 262,144 links shows its degree and no
  line. Of a node's neighbours in one region of more than 262,145 members the 105 strongest are
  listed.
- **A link is a thing like a node** (#1061): it will be clicked, read, listed, and filtered by
  its least amount. On a map an edge counts as much as a node.

## The caption

**One line under the map, always of the same height.** A caption that grows moves the map.

- Its order: "Distance is not a measurement"; what is selected and how much joins it to the rest;
  what a label says, while one is in view (`a label: the main node of the group, then how many nodes
  it has`, or `the name of the group, or of its main node` where a user named them). Not "bold": a
  number has the font of numbers, which has no bold;
  what is too small to draw, or merged in a summary map; the lines, and how much they leave out;
  `loading`, or what could not be loaded; the nodes and the links. These two are the first that are
  cut, since the bar has them too.
- **While the whole map is too small for any line** it says so: `0 of 120 connected pairs drawn:
  zoom in to see them`, with what is left out and what is inside the closed groups. A phone on its
  side would show no line, and no word about the links.
- While the links of what is under the pointer are read, it stays as it was for up to 0.2 s, then
  says `loading`. Without the wait it flickers at each group that the pointer crosses.
- What does not fit is cut, and the whole line is in its tooltip. In place of that (#78), an (i)
  at the start and a "+N" at the end open the whole caption, and no line ends with a separator.
- It says a weak split when one is in view: "dashed and lighter = a weak split" (#78).
- An exported picture carries the whole caption, and it cannot be switched off.

## The keyboard and the screen reader

The full description and the table of the siblings are not built (#197).
`preview/map-states.html` draws them.

- **The arrows move the focus through the structure:** down into a region, up to its parent, sideways
  between siblings, the largest first, and after the regions the nodes. Home and End go to
  the first and the last sibling, as in every tree of the WAI-ARIA practices. Esc goes up, to the
  root. The view follows only when the focus would be outside it, or too small to see.
- **A mouse that moves leaves the focus where the keyboard brought it:** a hand on the desk took it
  away. A click takes over.
- **Enter selects what has the focus, and goes nearer when that is selected already.** Shift+Enter
  adds it or takes it away.
- **Shift+arrows pan; `+`, `-` and `0` zoom; `/` searches.** The single keys act only while the
  map has the focus, as WCAG 2.1.4 asks. Arrows that pan were not taken: nobody could then reach a
  region without seeing it.
- **The keyboard is never held in the map.** In a notebook Esc is also a key of JupyterLab: at the
  top level it leaves the map.
- A person who sees and uses the keyboard has the focus ring, and in the panel the siblings of the
  focused region as a table that can be sorted.
- **A tag beside the focus** says the name, the exact count and the position among the siblings.
  It follows the ring and never covers it. On a magnified screen the caption is out of view. The
  tag is also under the pointer and beside what is selected, where the map does not draw the name.
- Each move says what changed, in few words; `?` says the whole description.

## When there is no map to draw

**In place of the map, in its colours: a headline, one sentence of what to do, and one action
where there is one.** Not a banner over an empty map: that reads as a map of nothing.

- Each cause has its own words: a file that is no map, one that ends too early, one that breaks a
  rule (with the reader's reason), one of another version, a server that sends the whole file, one
  that does not answer within 30 seconds, an address that is none, a page opened from a folder,
  a fault of the page. "Cut short" for all of them would be false of most.
- After a file that was refused, the button that chooses one is there again.
- While a map opens, the page says "Loading the map…".
- **A link made on another map** keeps the map: a notice, and the whole map. So does a link to
  something that the map does not have.
- **A map that lost its graphics** keeps its place, its selection and its panel, says so, and is
  drawn again when the browser gives them back.

## Without a graphics card

- **The least is WebGL 2.** Without it the viewer draws nothing and says how to turn the
  acceleration on.
- **On a software renderer a map at rest is the same as on a graphics card:** every node and every
  name. Only while it moves it has half the resolution and the first 2,400 nodes, by importance. A
  fixed limit at rest makes the map false: with 600 nodes, roadNet-CA at zoom 9 shows 553 of the
  3,619 in view, and groups lose their shape. The 2,400 comes from an exploratory run (#77
  confirms it).
- A line above the map says it: "Drawing without graphics acceleration: the picture is coarser
  while it moves." It has its own room, so it hides no name.

## Views beside the map

None is built. Each one gets a page in `preview/` first.

- **A local view of a node's surroundings, laid out by its own links** (#312): the first to come.
  The places of the map follow the groups, and a tree or a small neighbourhood reads better by its
  links. A test decides if it is worth it.
- **A histogram of a measure for the selection,** with a brush that becomes a clause (#1127).
- **The matrix of a region's parts, and an icicle of the region tree** (#504). The icicle is the
  tree that a screen reader walks (#197).
- **Two partitions side by side**: a table first, and a picture if a trial says yes (#64).
- **Each node where the data says:** airports, roads, an embedding (#985). A road network without its
  geography looks wrong to everybody. A trial decides the form: what a region is, what a tile leaves
  out, which keys say the axes. To move groups by hand stays out: a place on the map says who is near
  whom.
- No raster of the density of edges: no evidence of its value.

## Figures

**The viewer saves the view as PNG and as SVG,** by one button in the bar: its groups, names
and counts, its selection, the whole caption, the key of the colour and a scale of counts. It is black
on white in a dark viewer too. Not a picture of the screen: that would carry the theme and leave out
the caption. An SVG keeps its text as text, with the widths of the page. The credit of the data is the
last part of the caption, since a figure goes without its page.

- **The scale is of the groups that one looks at,** and names them: "Size of the groups at the top", or
  in the group that holds the middle of the view. The areas are as the nodes only among groups that are
  beside each other. A file whose areas are not has no scale.
- **What the panel would say is said without it:** "the other 320,365 not drawn", not "the panel lists
  them".

**The command line and Python write a map as SVG or PNG, without a browser** (#1062): dark,
light or for print, with the caption, by the viewer's own rules of drawing, and the same bytes at
each run. Papers and scripts have no browser. Its page in `preview/` comes first.

---

# The address of a map that is served

`everygraph open` and `m.show()` serve a map at `http://127.0.0.1:7461/SECRET/`: 128 random bits,
others at each start (M11 of [`preview/map.md`](preview/map.md)).

- **Why:** 127.0.0.1 is one place for all who use a computer, and a server that people reach with
  `ssh -L` has several. A map has every identifier of its graph.
- **All that is not under the secret is one 404,** also the root: the answer does not say that there
  is a map.
- **In the path,** not after a `?` as in Jupyter, and not in a cookie: the page asks for the map
  beside itself, so its code knows nothing of the secret. The page sends no `Referer`, so a link out
  of it does not say the address.
- **The browser is started with another address, which leads to the page once** and is then a 404 too:
  on Linux the other users of a computer can list the arguments of a program, and may ask before the
  browser does. So the address leads only a program of the user who started the server, by the owner
  of its socket as the system says it. Another user gets the 404, and does not use the address up.
  On macOS the browser gets it through the input of `osascript`, which nobody can list; on Windows no
  user reads the arguments of another's programs.
- **Where the system does not say whose program asks, no browser is started,** and the address is
  printed as over SSH: a table of the sockets that is hidden, and the Linux of Windows, whose browser
  comes through a program of root.
- **Not a file that leads there,** as in Jupyter: a browser that sees no temporary files, as the
  packaged ones of some systems, cannot read it, and the server would have to take a request that
  comes from another site.
- **The address has a line of its own,** for it is 55 characters long.

# What a call does to the graph's file

- **A result is kept in the graph's file, and that is the default.** Who asks twice waits once.
  `--no-keep` (`keep=False`) is for a file that must not change because somebody asked a
  question. Not a setting of the graph or of the environment: a file would then change or not by
  something that the command does not show.
- **`--recompute` (`recompute=True`) computes a kept result again** and puts it in the place of
  the one there. The word says what happens. Not `--force`, which says nothing of what it forces,
  and not `--no-cache`: the result is part of the file and no cache.
- **`compact --drop-results` makes the graph alone,** to give away. It is an option of `compact`,
  which writes a copy already, and not of `export`, whose output is a table of edges.

---

# How good the communities are

**A person who wants better communities, or an answer sooner, types a word: `--quality high` or
`--quality low`** (#455). The number of iterations of Leiden says nothing to who wants good groups,
so it is no parameter: what stands behind a word can change with what we measure. The plan of
`high` says how long it takes beside the default. `--fast` is another thing: sooner, and not
repeatable. Not taken:

- a flag `--thorough` beside `--iterations`: a call could give both, and one would have to lose;
- `--effort`: it says what the machine does, not what the person gets;
- `best`, for `high`: nobody can promise the best.

---

# How a table is read

What the file decides is said, and what it does not decide is refused or said with the option for
the opposite. The page is D11 of `preview/own-data.md`.

- **The summary always has a line `header`.** A first line read as a row, or a first row read as
  names, is one node less or two more, and no figure shows it. The option for the opposite is
  under it only where the words of the file do not decide: a note that is always there is not
  read.
- **An end of the first line that is an end again makes it a row, before its other columns are
  looked at.** In `anna,bruno,12 / bruno,carla,7` the ends say more than a third column.
- **A weight written `1.500` in every row is refused, and not read as one of the two.** A sum
  that is 1,000 times too small looks like a sum. One value that decides, `1.234,56` or `12.5`,
  decides for the column.
- **A date in the form of a country is refused with the formats that read it,** both when both
  do. The engine never takes the more frequent one.
- **Where two marks can separate a table, one is taken only by a sign that it alone has, and else
  the file is refused with every one of them,** and what the columns are by each. A program that
  separates with semicolons writes `Surname, Name` and `Date, Time` without quotes, and by the comma
  the graph has as many rows, of halves of names. So one name of a pair, or `time`, is no sign, nor
  that one mark gives every line as many columns: one malformed row would choose it. A refusal
  costs one more command, a wrong graph the trust of its reader.
- **The signs have two strengths.** Two of a kind that disagree are a refusal, and a weak one never
  speaks against a strong one. That a first line has one mark alone is weak: a title has a comma
  too, and `anna bruno 1,50` has one in its amount. Without it, though, a list of payments with a
  comma in one note was refused, and that is what a bank writes most.
- **No mark separates inside a bracket that is open where an end of an edge would close.** NetworkX
  writes `1 2 {'weight': 3, 'year': 2020}`, whose commas are as regular as those of a table. A
  bracket decides it for names as for integers, and for a `;` in the text of an attribute. A text in
  quotes is the same. Where blanks are inside brackets too, `(1, 2)`, no separator helps, so the
  refusal says to take the brackets off, or to put the names in quotes.
- **A line that a person prints is refused with its option, and not guessed.** `0 -> 1` made the arrow
  a node that everything is joined to, and `0: 1` made two nodes of one. An arrow is seldom a node and a
  colon seldom of a name, but both are in some tables, and the option costs one more command. No
  separator of two characters, `--separator "->"`: the pair of columns reads the usual form. A comma
  in place of the arrow reads the others, where only the two names are around it, and the way says so.
- **A share, a time of the day and a bound are seldom nodes,** as a number with a fraction is: `10, 92%,
  u7` made a node of each share. A column of them is an end only where the option says so.
- **An option of a refusal is tried before it is shown.** Each table that a file may be has one form in
  the program, with the options that ask for it and what is true of the file then; the note, the refusal
  and the option come from it. Options that were written case by case led to a second refusal.
- **Four options at most, and how many more.** Nobody reads ten. The first two columns come early among
  them, since that is what a person tries first.
- **Some forms of a table stay wrong, and the specification lists them.** `anna bruno a,b` has the
  form of `Anna Rossi,Bruno Verdi`: to refuse both would refuse a table that people have.
- **A backslash in a file of nodes is never one of two nodes in silence.** A piped table is read
  back as it was written. Where another program may have written the file, and the graph has a node
  for each reading, it is refused, with what the escapes are. One row that no pipe writes is
  enough to say so of all the others.
- **A name that may mean two columns is refused, with the position of each.** To read the first of them
  gives a graph of the wrong column, and nothing says it. In a folder of files a column is the one of
  that name in each, also where its position was given: two programs write the same columns in two orders.
- **A name that is not UTF-8 is written `\xff` where a person or a pipe reads it, and is refused in a
  table.** A table has text alone, so two such names could become one. The refusal says what converts the
  input, and says `if they are in CP1252`: the bytes do not say which encoding they have. `run` and
  `query` do not refuse it yet with `--out` and with `--json` (#837).
- **Numbered rows without a sign of their program are read with a warning.** `write.table(quote=FALSE)`
  of R is common, and a last name that is missing (`source,target` over `1,2,1217567877`) is seldom: a
  refusal would take the first from many, and silence would give the second a wrong graph. So the read
  says what it took the first column for, with the command of the other table. It is the only form that
  is read with two answers left: a warning for each likely guess would not be read.
- **Names that leave one column out are read by the rule of R.** `write.table` and `to_string()`
  number their rows and give that column no name, and R and pandas write most of the tables that
  people have. Rows that do not count up are refused: a weight without a name has the same form.
  To pass over the line of the names is not offered, for it makes the names of the rows a node.
- **A column without a name is passed over only in the forms of a closed list.** The first column
  that counts from 0 or 1, as pandas writes its index; the first column that R wrote, in quotes;
  a column with no value. Every other table that has one before an end is refused with the pairs
  as options, and two columns that are all that is left are the ends. Each sign of what a column
  holds (fractions, dates, whole numbers without a repeat before two ends of text) gave a wrong
  graph with nothing said for a table that people have: `Diagnoses,,patients` over codes with a
  point. A refusal with a command that works costs a person ten seconds. So the index of a table
  that was sorted, and an index of times, are refused, with the pair after it as the first option.
- **A column that has a name is never passed over for what it holds.** Codes with a point
  (`250.00`) and dates are nodes in real tables of pairs, and the index that `to_csv()` writes
  before them must not change the graph.
- **The condition of an option names every column without a name that it counts on** (`if column
  2 has nodes and column 1 has none`), also a first column that the list passes over: a condition
  that is true must never give a wrong graph.
- **An end that only its place says is refused where one value of it is a number with a fraction or a
  date, or where its name is one such as `id` or `rating`, or `user_type` beside `user`.**
  `user,score,item` was read from the user to the score, with nothing said. The readers of the
  weights and of the times say what is a number or a date: a second list of forms would not be
  theirs. But a reader is asked for a column that somebody called a weight, and here nobody did: so a
  number with a letter (`12e4567`, a hash of git) counts only beside numbers alone, and the letters of a
  whole amount are looked up in ISO 4217. Without that list either `EUR 5` or `CSE 101` would be wrong.
  Codes with a point are nodes in some tables, so the column is not passed over either: the refusal has
  both options. Integers under any other name are read, for nothing tells them from nodes, and the
  summary says how to choose.
- **`10.0` is 10 in both columns or in none.** The source and the target name the same nodes, and
  the decision of one column alone made two nodes of one.
- **A title is refused, and not passed over.** Whether the lines above a table matter is for its
  owner to say; the refusal has the number of them.
- **The result shows the sum and the range of the weight.** They are what a person knows of such a
  table before it is read. The mark that the numbers were read by is not enough: who does not
  doubt it does not look.
- **The graph says how it was read, not only the summary.** A script prints no summary, and the
  graph is what stays.
- **Names that say a direction are in English.** In another language two words are as often the
  two sides of one tie; the line of the direction has the option.
- **`--header yes|no`, one option with a value,** and not `--no-header`: the opposite has a name.

---

# Two types of node in one table

- **One option names both, `--node-types user,film`.** The names are needed anyway, to name a node
  and to show it. Not `--bipartite`: it says what the graph is, not what the identifiers mean, and
  has no place for the names. Not `--source-ids` and `--target-ids`: two options where one is
  enough. Not `--kinds`: `kind` is already what a region of a map is.
- **A name is any text but `:` and `,`,** `Film noir` and `Città` too: these two part it from an
  identifier and from the other name. A shell needs quotes for a blank, and a command that is printed
  has them.
- **One set is the default, and the summary says so,** with the option in its words. Two types are
  never guessed, but where the file declares them (`% bip`).
- **`film:1` where the type is needed, `1` where it is not.** `user:alice` where only `alice` exists
  adds a word for nothing. An identifier that two types have is refused with both. Not an option
  `--node-type` for the node of a call: a file of nodes needs the form anyway.
- **A result has a column of the type before each column of identifiers.** Not one text column,
  `film:1`: it joins with nothing. Not a column for each type: the columns of a result would change
  with the graph.
- **What goes out can come back.** The column `node_type` of a table is read with its column `node`.
- **`--top 10 --node-type film` shows the rows of one type.** The calculation is of the whole graph, and
  `--out` writes all of it. Not `--top film:10`: it looks like the name of a node.

---

# A column that gives the type of each row

- **Two options that name columns, `--source-type` and `--target-type`,** as `--source` and `--weight`
  do. Not one option for both columns: every other column of a table has an option of its own.
- **The table that `export` writes needs no option.** `source_type` right before `source` is its type,
  and so is `from_type` before `from`; both ends have one, or the columns are not types.
- **The plan names the columns, and the summary the types:** the names are known once the rows are
  read.
- **More than 64 types are refused:** a column with so many values names nodes and not types, and each
  type costs one read of the table.
- **`--no-types` (`types=False`) reads the nodes as one set, whatever the file says of their types:**
  the columns before the ends, the groups of a header, the line `% bip`. A table with a type missing in
  some rows had no other way than to lose the rows. Its note says that a name that two types have is
  then one node. Not `--one-set`: it is the opposite of the options that name the types, as
  `--no-comments` is of the comments. Not an empty type as a type of its own: nobody can name it.

---

# Words for no value

- **`NA` at an end is a node only among codes of its form,** as Namibia is beside `ZA` and `BW`; the
  end of the ingest says how many there are and the option that leaves them out. Among numbers or
  names its row is not valid, and the refusal has a way for each meaning. A graph with a node `NA` that
  joins all the rows with nothing in them is wrong, and nothing in it shows that.
- **`--missing VALUE` (`missing="NA"`) says that such a cell is empty,** as pandas has `na_values` and R
  `na.strings`, in every column that is read, in a text and in Parquet. A column of numbers there has
  the value as a number, for a table with 999 for none would else be two graphs, one of them with a
  node 999 that joins everything.
- **It takes several values,** `--missing NA --missing=-`, `missing=["NA", "-"]`: a table joined from two
  sources has the word of each. They are kept in one order, whatever the one that they are given in, so
  the same set finds the graph that it made. The end says how many cells had each, also when none had: a
  wrong letter in one of two would else pass in silence, and the file would look right. Not an option
  for the opposite: `--ids string` is that already, "each one as it is written".
- **`--skip-invalid` never makes a graph of no row:** the file is refused with what is wrong in its rows.
- **An option that is printed was tried, and says what it leaves out.** A refusal with fewer options is
  better than one with an option that fails, or that loses rows with nothing said: a person who runs the
  second does not come back to compare. So `--skip-invalid` is in the option itself, with the number of the
  rows, and is never offered where no row is left.
- **A line that only draws a rule is passed over, and said.** It is the one form of line that is no row in
  any table that we know, and what it made was an edge between two names of dashes. A rule in quotes is a
  value, and the strands of DNA, `++` and `--`, are rows.
- **`EGFR,MYC` over `TP53,BRCA1` is a header by a guess.** The digits below it are a sign, and no proof: the
  note has the other reading.

---

# What a command says of memory and of the disk

The words are in `docs/ux-contract.md` § 3, P-3 and P-5.

- **The `needs` line of an ingest says what its input shows, with `about`:** `peak about 720 MB`.
  The question is whether it fits beside the other programs, and the budget, 10.3 GB for a file of
  233 MB, does not answer it. The run can pass the figure, so it must not read as a promise. A
  build that takes all of its budget says the budget, with no `about`, and the plan document says
  in `basis` which of the two it is. Not both figures: the budget is two lines above.
- **A short operation prints no phases,** an ingest neither: they are over before they are read.
  `--progress plain` asks for them, for every command and however short its work is. Not an option
  of its own, and not `ingest` alone.
- **The files of a build have their `about` too, and those of a compressed input are a guess:** the
  line says so, and comes again once the input is decompressed. A guess that reads like a
  measurement is believed.
- **A file that its disk surely cannot take is refused before the work, and one that it may not take
  is a warning.** Surely: the bytes that are written whatever the rest of the input is. An estimate
  can be well above the truth, and a refusal for it would stop work that fits.
- **An answer that is there is written,** though its disk may have no room for it. It took the time,
  and what is refused then is lost. The disk that fills says so itself.
- **Two files on one disk have one figure.** With a figure each, a person adds them, and gets more
  than the disk needs: the scratch is given back while the graph grows.
- **A disk that compresses its files warns, and refuses nothing.** How much it compresses, nobody
  knows before the bytes are there.
- **A disk that fills during the work is a refusal too,** with status 4 and `eg.InsufficientDisk`,
  as before the work. A script tells by one status that there was no room, and the way forward names
  the one thing that is wrong. Not the error of the system with status 1, whose way forward was to
  check whether the directory exists. Standard output keeps its status 1: the command did not
  choose that file.
- **An ingest checks its disks before it reads, and again once it has counted,** each time with the
  same words. The least refuses, and what is likely warns. Not the high end: for text identifiers it
  is far above the truth, and a warning that comes with every table of names is soon not read. More
  memory is not among the ways, though it can take away the scratch of the lists: the plain
  copy and the identifiers are written with any budget. When an ingest stops at a later check, the
  way is the room that is missing, and not another directory, which has none of the work that is
  kept.
- **An ingest that has read its identifiers is refused only for what it has counted.** What its sample
  shows of the lists refuses nothing there, for it stopped work that fits. It names two budgets, as a
  run with a count ahead does: first the one that is enough whatever the lists are, then the least to
  go on with. While a type of node is still to be read, the least stands alone. The words are in
  [`preview/refusals.md`](preview/refusals.md) R20.
- **`reading` and `checking` count bytes, `identifiers` its identifiers.** Blocks are a size of the
  program, and one section of a file may be nine tenths of it: a count of sections stands still at
  4 % for most of the time.

---

# What `degrees` counts

The preview is [`preview/operations.md`](preview/operations.md) O9.

- **Each direction stands by itself, and three things have three words:** `degree` is distinct
  neighbours, `edges` is each edge, `weight` is the sum of the weight column. `in_` is what comes to
  the node, `out_` what leaves it. The sum of both directions, `weighted` before, is no column: a
  person took it for what a node received.
- **A column is there only when the graph has what it counts:** no `edges` where no edge repeats, no
  `weight` without one.
- Not `in_neighbors` for `in_degree`: `degree` is the word of every other tool, of `top` and of the
  filters, and a kept loop adds 2 to it. Not the name of the weight column (`in_value`): the names
  would change with the data.
- **The first rows are those that receive most:** by weight, else by edges, else by neighbours.
  `--by COLUMN` ranks by another one.
- **No graph file keeps this result.** Its columns follow from what the file holds, and one pass
  over the lists and the weights gives them again.
- **A terminal and a `--json` document show the first rows of a result, not the first nodes of the
  graph,** for every operation and query, with a column `rank`. A document has ten rows without
  `--top`, as the terminal has: ten rows that only happen to be first in the graph answer nothing, and
  the same call gives a person and a script the same ones. A script that wants every row takes a pipe
  or `--out`, which have the order of the graph.
- **A table wider than 80 columns leaves columns out and names them under it.** The one that ranks
  stays.

---

# The page of a release

`.github/release.md` is its text; [`preview/release.md`](preview/release.md) has the choices.

- **An archive is named for a person: the system, then the machine** (`linux-x86_64`,
  `macos-arm64`, `windows-x86_64`), with the version. Not the triple of the compiler
  (`x86_64-unknown-linux-gnu`): who has no Rust does not know it.
- **The page gives one block of lines for each system:** check, unpack, start. The workflow runs
  those lines on a clean machine, so they work as they are written.
- **It says what the system shows for a program that is not signed,** and how to go on, before the
  person meets it (ADR 0045).

---

# How the product is checked

## Checks that need people or hardware

**No release waits for people or hardware that the project does not have.** Before each one, set
tasks are done on the built viewer, driven with Playwright through the pointer, the keyboard and
the accessibility tree. A session records success, steps, time and errors, with Nielsen's ten
heuristics and axe-core.

- **Such a session finds problems; it proves nothing about people.** A success rate needs a study
  with at least 20 people for a task, and "usable with a screen reader" a session with people who
  use one. Both are advised, and what was not done is said.
- Software rendering stands for the weakest graphics, a desktop card for the strongest, and the
  throttling of Chromium for what is between.

---

# Not planned

- **A layout on the graphics card.** The layout takes 3.3 s on com-livejournal (ADR 0017). A
  second one would have to give the same bits, or never be stored.
- **Noise in an export for privacy.** It breaks the promise of the same bits for the same
  question. A summary map merges small groups instead (#196).
- **Values passed beside a filter** (bound parameters). A filter is a text, which is enough for
  the ten stories of `docs/api-sketch.md`.
